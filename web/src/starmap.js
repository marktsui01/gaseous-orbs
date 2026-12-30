import {
  describeFleetMapStatus,
  effectiveFleetWaypoints,
  effectivePlanetRoute,
  escHtml,
  estimateLegFuel,
  fleetScannerCombinedRanges,
  fleetTotalMass,
  formatEnvSummary,
  formatScannedFleetMotion,
  isFleetIdle,
  isPatrolWaypoint,
  isTeammate,
  planetScannerCombinedRanges,
  resolveWaypointTarget,
  simulateFleetRouteFuel,
} from "./api.js";
import {
  ambiguousHits,
  clusterFleetEntries,
  FLEET_CLUSTER_RADIUS,
  mapLabelBudget,
  minefieldCaption,
  placeMapLabels,
  planetLabelRank,
  rimLabelBox,
  TOUCH_RADIUS,
} from "./map_touch.js";
import { fleetShipType, leadShipType, SHIP_TYPES, shipTypeLookup, traceShipIcon } from "./ship_icons.js";

const SOFT_EMPIRE_COLORS = {
  1: "#72b4d6",
  2: "#d97b7b",
  3: "#b890d9",
  4: "#d9b25f",
  5: "#d682aa",
  6: "#6ab88a",
  7: "#d89566",
  8: "#9cc46e",
  9: "#66bcc7",
  10: "#8d99d9",
  11: "#cc8cd6",
  12: "#dec066",
  13: "#68bfae",
  14: "#d99ea8",
  15: "#dba97d",
  16: "#9ecae0",
};

const EMPIRE_COLORS_CLASSIC = {
  1: "#38bdf8",
  2: "#f87171",
  3: "#c084fc",
  4: "#fbbf24",
  5: "#f472b6",
  6: "#34d399",
  7: "#fb923c",
  8: "#a3e635",
  9: "#22d3ee",
  10: "#818cf8",
  11: "#e879f9",
  12: "#facc15",
  13: "#2dd4bf",
  14: "#fda4af",
  15: "#fdba74",
  16: "#bae6fd",
};

export function getActiveTheme() {
  if (typeof document !== "undefined" && document.documentElement?.dataset?.theme) {
    return document.documentElement.dataset.theme;
  }
  return "soft";
}

/** Phones name only this many minefields at once, enemy and larger ones first. */
const MAX_MINE_CAPTIONS = 5;

export const CANVAS_THEMES = {
  soft: {
    spaceBg: "#12161e",
    minimapBg: "#141923",
    textStroke: "#12161e",
    boundsStroke: "rgba(116, 179, 199, 0.34)",
    gridStroke: "rgba(154, 166, 184, 0.12)",
    scanNormalColor: "#74b3c7",
    scanNormalAlpha: 0.065,
    scanNormalRimAlpha: 0.34,
    scanPenColor: "#8cc9dc",
    scanPenAlpha: 0.055,
    scanPenRimAlpha: 0.42,
    scanNormalStroke: "rgba(116, 179, 199, 0.42)",
    scanNormalFill: "rgba(116, 179, 199, 0.06)",
    scanPenStroke: "rgba(140, 201, 220, 0.54)",
    scanSdStroke: "rgba(116, 179, 199, 0.34)",
    mfColors: {
      Standard: "#d8a657",
      Heavy: "#d47070",
      SpeedTrap: "#b890d9",
    },
    routeStroke: "rgba(106, 184, 138, 0.32)",
    wpNormal: "rgba(114, 180, 214, 0.42)",
    wpDotNormal: "#72b4d6",
    focus: "#e2be6c",
    accent: "#74b3c7",
    danger: "#d47070",
    planetDense: "#6f7b8e",
    planetDefault: "#9aa6b8",
    planetSurveyed: "#c4cddb",
    labelOwned: "#e4e9f0",
    labelOther: "#cad3e0",
    minerals: ["#7aaed6", "#79be91", "#dec072"],
    popLabel: "#dde2ea",
    fleetOutline: "#12161e",
    idlePip: "#e6b450",
    pktLine: "rgba(216, 166, 87, 0.40)",
    pktWarn: "#d89566",
    pktSafe: "#d9ba62",
    pktLabel: "#e2c87d",
    rulerStroke: "#74b3c7",
    rulerBoxBg: "rgba(22, 27, 36, 0.94)",
    rulerBoxBorder: "rgba(116, 179, 199, 0.45)",
    rulerText: "#dde2ea",
    mmOwned: "#72b4d6",
    mmAlly: "#22d3ee",
    mmEnemy: "#d97b7b",
    mmHab: "#6ab887",
    mmTerra: "#d9ba62",
    mmHostile: "#687385",
    mmUnknown: "#495363",
    mmFleets: "#a9cee0",
    mmViewport: "#e2be6c",
  },
  warm: {
    spaceBg: "#161412",
    minimapBg: "#181512",
    textStroke: "#161412",
    boundsStroke: "rgba(130, 181, 168, 0.34)",
    gridStroke: "rgba(171, 162, 148, 0.12)",
    scanNormalColor: "#82b5a8",
    scanNormalAlpha: 0.065,
    scanNormalRimAlpha: 0.34,
    scanPenColor: "#9ac9bd",
    scanPenAlpha: 0.055,
    scanPenRimAlpha: 0.42,
    scanNormalStroke: "rgba(130, 181, 168, 0.42)",
    scanNormalFill: "rgba(130, 181, 168, 0.06)",
    scanPenStroke: "rgba(154, 201, 189, 0.54)",
    scanSdStroke: "rgba(130, 181, 168, 0.34)",
    mfColors: {
      Standard: "#d9a75c",
      Heavy: "#d47a72",
      SpeedTrap: "#b894cc",
    },
    routeStroke: "rgba(132, 184, 134, 0.32)",
    wpNormal: "rgba(127, 178, 191, 0.42)",
    wpDotNormal: "#7fb2bf",
    focus: "#e0bb6e",
    accent: "#82b5a8",
    danger: "#d47a72",
    planetDense: "#766f66",
    planetDefault: "#aba294",
    planetSurveyed: "#d0c8bc",
    labelOwned: "#eae5dc",
    labelOther: "#d2cabe",
    minerals: ["#82adc7", "#87bc8c", "#deb96c"],
    popLabel: "#e4dfd5",
    fleetOutline: "#161412",
    idlePip: "#e3b254",
    pktLine: "rgba(217, 167, 92, 0.40)",
    pktWarn: "#d89668",
    pktSafe: "#dbb763",
    pktLabel: "#e5c87e",
    rulerStroke: "#82b5a8",
    rulerBoxBg: "rgba(28, 24, 21, 0.94)",
    rulerBoxBorder: "rgba(130, 181, 168, 0.45)",
    rulerText: "#e4dfd5",
    mmOwned: "#7fb2bf",
    mmAlly: "#22d3ee",
    mmEnemy: "#d68078",
    mmHab: "#84b886",
    mmTerra: "#dbb763",
    mmHostile: "#6d665d",
    mmUnknown: "#514b44",
    mmFleets: "#b0d0d9",
    mmViewport: "#e0bb6e",
  },
  classic: {
    spaceBg: "#000000",
    minimapBg: "#060b14",
    textStroke: "#000000",
    boundsStroke: "rgba(86, 204, 242, 0.42)",
    gridStroke: "rgba(148, 163, 184, 0.18)",
    scanNormalColor: "#56ccf2",
    scanNormalAlpha: 0.075,
    scanNormalRimAlpha: 0.42,
    scanPenColor: "#22d3ee",
    scanPenAlpha: 0.065,
    scanPenRimAlpha: 0.50,
    scanNormalStroke: "rgba(86, 204, 242, 0.46)",
    scanNormalFill: "rgba(86, 204, 242, 0.07)",
    scanPenStroke: "rgba(34, 211, 238, 0.58)",
    scanSdStroke: "rgba(86, 204, 242, 0.36)",
    mfColors: {
      Standard: "#f59e0b",
      Heavy: "#ef4444",
      SpeedTrap: "#c084fc",
    },
    routeStroke: "rgba(52, 211, 153, 0.35)",
    wpNormal: "rgba(56, 189, 248, 0.45)",
    wpDotNormal: "#38bdf8",
    focus: "#facc15",
    accent: "#56ccf2",
    danger: "#f87171",
    planetDense: "#64748b",
    planetDefault: "#94a3b8",
    planetSurveyed: "#cbd5e1",
    labelOwned: "#ffffff",
    labelOther: "#e2e8f0",
    minerals: ["#60b8ff", "#5ee88d", "#fde047"],
    popLabel: "#f1f5f9",
    fleetOutline: "#080c14",
    idlePip: "#f59e0b",
    pktLine: "rgba(250, 204, 21, 0.45)",
    pktWarn: "#fb923c",
    pktSafe: "#facc15",
    pktLabel: "#fde047",
    rulerStroke: "#56ccf2",
    rulerBoxBg: "rgba(0, 0, 0, 0.92)",
    rulerBoxBorder: "rgba(86, 204, 242, 0.45)",
    rulerText: "#f8fafc",
    mmOwned: "#38bdf8",
    mmAlly: "#22d3ee",
    mmEnemy: "#ef4444",
    mmHab: "#22c55e",
    mmTerra: "#facc15",
    mmHostile: "#475569",
    mmUnknown: "#334155",
    mmFleets: "#bae6fd",
    mmViewport: "#facc15",
  },
};

export function empireColor(empId, theme = getActiveTheme()) {
  const table = theme === "classic" ? EMPIRE_COLORS_CLASSIC : SOFT_EMPIRE_COLORS;
  return table[empId] || (theme === "classic" ? "#94a3b8" : "#9aa6b8");
}

export function findMinefieldHits(minefields = [], worldX, worldY) {
  const hits = [];
  for (const mf of minefields) {
    const mines = Math.max(0, mf?.mines || 0);
    if (mines <= 0) continue;
    const d = Math.hypot((mf.x || 0) - worldX, (mf.y || 0) - worldY);
    if (d <= Math.sqrt(mines)) {
      hits.push({ mf, mines, d });
    }
  }
  hits.sort((a, b) => a.mines - b.mines || a.d - b.d || (a.mf.id ?? 0) - (b.mf.id ?? 0));
  return hits.map((entry) => entry.mf);
}

export function formatMinefieldTooltipHtml(minefields = [], empire = null, gameState = null) {
  const [mf, ...rest] = minefields;
  if (!mf) return "";
  const r = Math.sqrt(Math.max(0, mf.mines || 0)).toFixed(1);
  const isSdEmpire = empire?.race?.prt === "Sd";
  const isSdOwn = isSdEmpire && mf.owner === empire.id;
  const mfOwnerTxt =
    mf.owner === empire?.id
      ? "Yours"
      : isTeammate(gameState, mf.owner)
        ? `Ally (#${mf.owner})`
        : `Emp #${mf.owner}`;
  let html = `<strong>${escHtml(mf.mine_type)} Minefield #${mf.id}</strong>
        <div>Owner: ${mfOwnerTxt} • ${(mf.mines || 0).toLocaleString()} mines (r=${r} ly)</div>${
          isSdOwn ? `<div class="accent" style="font-size:12px;">SD Field Scanner: ${r} ly</div>` : ""
        }`;
  if (rest.length > 0) {
    const lines = rest
      .map((other) => {
        const or = Math.sqrt(Math.max(0, other.mines || 0)).toFixed(1);
        const otherSd = isSdEmpire && other.owner === empire.id;
        const otherOwnerTxt =
          other.owner === empire?.id
            ? "Yours"
            : isTeammate(gameState, other.owner)
              ? `Ally (#${other.owner})`
              : `Emp #${other.owner}`;
        return `<div><strong>${escHtml(other.mine_type)} #${other.id}</strong> • ${otherOwnerTxt} • ${(other.mines || 0).toLocaleString()} mines (r=${or} ly)${otherSd ? " • SD scan" : ""}</div>`;
      })
      .join("");
    html += `<div style="margin-top:5px;padding-top:4px;border-top:1px solid rgba(154,166,184,0.22);font-size:11.5px;"><div class="muted">Overlapping (${rest.length}):</div>${lines}</div>`;
  }
  return html;
}

export function planetHabVisual(
  hab,
  isHabOverlay = false,
  habAfterTerraform = null,
  theme = getActiveTheme()
) {
  const isClassic = theme === "classic";
  const raw = hab == null ? null : Number(hab);
  if (raw != null && raw <= 0) {
    const canTerra = habAfterTerraform != null && Number(habAfterTerraform) > 0;
    if (canTerra) {
      return {
        radius: isHabOverlay ? 5.2 : 4.5,
        color: isClassic ? "#facc15" : "#d9ba62",
        rim: isClassic ? "#fef08a" : "#ead89b",
        glow: isHabOverlay
          ? isClassic
            ? "rgba(250, 204, 21, 0.25)"
            : "rgba(217, 186, 98, 0.18)"
          : null,
      };
    }
    return {
      radius: isHabOverlay ? 3.8 : 3.2,
      color: isClassic ? "#ef4444" : "#c96e6e",
      rim: null,
      glow: null,
    };
  }
  const h = Math.max(0, Math.min(100, raw || 0));
  const norm = h / 100;
  let color = isClassic ? "#ef4444" : "#c96e6e";
  let rim = null;
  let glow = null;
  if (h >= 75) {
    color = isClassic ? "#22c55e" : "#6ab887";
    rim = isClassic ? "#bbf7d0" : "#b4dfc2";
    glow = isClassic ? "rgba(34, 197, 94, 0.34)" : "rgba(106, 184, 135, 0.20)";
  } else if (h >= 45) {
    color = isClassic ? "#4ade80" : "#83c497";
  } else if (h >= 25) {
    color = isClassic ? "#eab308" : "#d4b25c";
  } else if (h >= 1) {
    color = isClassic ? "#f97316" : "#d48e59";
  }
  const radius = isHabOverlay
    ? 3.0 + Math.pow(norm, 1.25) * 11.0
    : 2.8 + Math.pow(norm, 1.35) * 7.7;
  return { radius, color, rim, glow };
}

export const DEFAULT_MAP_LAYERS = {
  minefields: true,
  friendlyFleets: true,
  enemyFleets: true,
  patrolZones: true,
  idleFleets: true,
  shipTypes: true,
};

export function computeNormalizedBubbleRadius(value, maxValue, { minR = 6, maxR = 28 } = {}) {
  const val = Number(value) || 0;
  const maxVal = Number(maxValue) || 0;
  if (val <= 0 || maxVal <= 0) return 0;
  const norm = Math.sqrt(Math.max(0, Math.min(1, val / maxVal)));
  return minR + (maxR - minR) * norm;
}

export function formatCompactMass(kt) {
  const v = Math.max(0, Number(kt) || 0);
  if (v >= 10_000) return `${Math.round(v / 1000)}k kT`;
  if (v >= 1000) return `${(v / 1000).toFixed(1)}k kT`;
  return `${Math.round(v)} kT`;
}

export function formatCompactPop(pop) {
  const v = Math.max(0, Number(pop) || 0);
  if (v >= 1_000_000) return `${(v / 1_000_000).toFixed(1)}M`;
  return `${Math.round(v / 1000)}k`;
}

export function fleetDisplayMass(gameState, fleet, isOwned) {
  if (!fleet) return 0;
  if (isOwned) return Math.max(0, Number(fleetTotalMass(gameState, fleet)) || 0);
  return Math.max(0, Number(fleet.estimated_mass) || 0);
}

function drawNormalizedBubbleRing(ctx, sx, sy, radius, color, isMajor = false) {
  if (!radius || radius <= 0) return;
  ctx.save();
  ctx.fillStyle = color;
  ctx.globalAlpha = isMajor ? 0.22 : 0.16;
  ctx.beginPath();
  ctx.arc(sx, sy, radius, 0, Math.PI * 2);
  ctx.fill();
  ctx.strokeStyle = color;
  ctx.globalAlpha = isMajor ? 0.92 : 0.78;
  ctx.lineWidth = isMajor ? 2.1 : 1.4;
  ctx.beginPath();
  ctx.arc(sx, sy, radius, 0, Math.PI * 2);
  ctx.stroke();
  if (isMajor) {
    ctx.globalAlpha = 0.42;
    ctx.lineWidth = 1.2;
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    ctx.arc(sx, sy, radius + 4.5, 0, Math.PI * 2);
    ctx.stroke();
    ctx.setLineDash([]);
  }
  ctx.restore();
}

export class StarmapView {
  constructor(canvas, tooltipEl, coordsEl, handlers) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.tooltip = tooltipEl;
    this.coordsEl = coordsEl;
    this.handlers = handlers;

    this.gameState = null;
    this.selection = { type: null, id: null };
    this.inspectedScannedFleetId = null;
    this.scannerMode = "coverage";
    this.showScanners = true;
    this._scanCanvas = null;
    this._minePatterns = new Map();
    this.plotMode = false;
    this.rulerMode = false;
    this.overlayMode = "normal";
    this.layers = { ...DEFAULT_MAP_LAYERS };
    this.rulerStart = null;
    this.rulerEnd = null;
    this.rulerPinned = false;

    this.camX = 200;
    this.camY = 200;
    this.scale = 1.6;
    this.dragging = false;
    this.dragMoved = false;
    this.lastMouse = { x: 0, y: 0 };
    this.hoverItem = null;
    this.plotHoverTarget = null;
    this.touchState = null;
    this.lastTouchEndTime = 0;
    this.minimapCanvas = null;
    this.minimapDragging = false;
    // Phone rendering: larger marks and type, ranked labels, merged fleets (see setCompact)
    this.compact = false;
    this.compactTextScale = 1;
    // The player's own map sizes (see setMapSizes), 1 = as designed
    this.textSize = 1;
    this.iconSize = 1;
    this.shipTypes = null;
    // Screen px of the canvas covered by toolbars or the open sheet
    this.insets = { top: 0, right: 0, bottom: 0, left: 0 };

    this.bindEvents();
    this.resize();
  }

  setCompact(flag, textScale = 1) {
    if (this.compact === Boolean(flag) && this.compactTextScale === textScale) return;
    this.compact = Boolean(flag);
    this.compactTextScale = textScale;
    this.render();
  }

  /** How large names and markers are drawn. What a finger can hit stays the same. */
  setMapSizes({ text = 1, icons = 1 }) {
    this.textSize = text;
    this.iconSize = icons;
    this.render();
  }

  /** Parts and hulls, which tell what kind of ship a design is. */
  setCatalog(catalog) {
    this.shipTypes = shipTypeLookup(catalog);
    this.render();
  }

  /** What a fleet marker is drawn as; several fleets under one marker show the most important. */
  shipTypeOf(fleets) {
    if (!this.shipTypes || this.layers?.shipTypes === false) return "unknown";
    return leadShipType(fleets.map((f) => fleetShipType(this.gameState, f, this.shipTypes)));
  }

  setInsets(next = {}) {
    this.insets = { top: 0, right: 0, bottom: 0, left: 0, ...next };
  }

  /** Canvas text size: as given on desktop, at least 14px on phones unless the player picked small map text. */
  fontPx(px) {
    return (this.compact ? Math.max(14, Math.round(px * 1.15)) * this.compactTextScale : px) * this.textSize;
  }

  /** The part of the canvas nothing covers, in screen px. */
  clearArea(rect = this.canvas.getBoundingClientRect()) {
    const { top, right, bottom, left } = this.insets;
    return { x1: left, y1: top, x2: Math.max(left, rect.width - right), y2: Math.max(top, rect.height - bottom) };
  }

  fitScale(rect = this.canvas.getBoundingClientRect()) {
    const w = this.gameState?.view?.width || 400;
    const h = this.gameState?.view?.height || 400;
    const pad = this.compact ? 28 : 44;
    const area = this.clearArea(rect);
    return Math.max(0.12, Math.min(3.5, (area.x2 - area.x1 - pad) / w, (area.y2 - area.y1 - pad) / h));
  }

  /** How far the map is zoomed in, 1 being the whole galaxy; panels opening over it do not count. */
  zoomLevel(rect = this.canvas.getBoundingClientRect()) {
    const w = this.gameState?.view?.width || 400;
    const h = this.gameState?.view?.height || 400;
    return this.scale / Math.max(0.01, Math.min(rect.width / w, rect.height / h));
  }

  /** On phones, orders of fleets that are not selected are drawn only once zoomed in. */
  showsAllRoutes() {
    return !this.compact || this.zoomLevel() >= 1.7;
  }

  setMinimapCanvas(canvasEl) {
    this.minimapCanvas = canvasEl || null;
    if (!this.minimapCanvas) return;
    const panFromEvent = (ev) => {
      const view = this.gameState?.view;
      if (!view) return;
      const rect = this.minimapCanvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const nx = Math.max(0, Math.min(1, (ev.clientX - rect.left) / rect.width));
      const ny = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
      this.centerOn(nx * view.width, ny * view.height);
    };
    this.minimapCanvas.addEventListener("mousedown", (e) => {
      this.minimapDragging = true;
      panFromEvent(e);
    });
    window.addEventListener("mousemove", (e) => {
      if (this.minimapDragging) panFromEvent(e);
    });
    window.addEventListener("mouseup", () => {
      this.minimapDragging = false;
    });
    this.renderMinimap();
  }

  planetHitRadius(pr, owned, isHabOverlay) {
    const intel = pr.intel;
    if (isHabOverlay) {
      return pr.hab_now != null ? planetHabVisual(pr.hab_now, true, pr.hab_after_terraform).radius : 4.5;
    }
    if (owned) return 6.5;
    if (intel?.owner) return 5.8;
    if (pr.hab_now != null) return planetHabVisual(pr.hab_now, false, pr.hab_after_terraform).radius;
    return 5.0;
  }

  setState(gameState, selection) {
    const firstLoad = !this.gameState && Boolean(gameState);
    this.gameState = gameState;
    this.tooltip?.classList.add("hidden");
    if (selection) this.selection = selection;
    if (firstLoad) this.fitGalaxy();
    else this.render();
  }

  setSelection(selection) {
    this.selection = selection || { type: null, id: null };
    this.render();
  }

  setInspectedScannedFleet(id) {
    this.inspectedScannedFleetId = id ?? null;
    this.render();
  }

  setScannerMode(mode) {
    const valid = mode === "selected" || mode === "off" ? mode : "coverage";
    this.scannerMode = valid;
    this.showScanners = valid !== "off";
    this.render();
  }

  setShowScanners(flag) {
    this.setScannerMode(flag ? "coverage" : "off");
  }

  drawUnionScannerLayer(ctx, rect, circles, color, fillAlpha, rimAlpha, rimWidth = 1.25, rimDash = null) {
    if (!circles.length || typeof document === "undefined") return;
    const dpr = window.devicePixelRatio || 1;
    const pw = Math.max(1, Math.floor(rect.width * dpr));
    const ph = Math.max(1, Math.floor(rect.height * dpr));
    if (!this._scanCanvas) {
      this._scanCanvas = document.createElement("canvas");
    }
    if (this._scanCanvas.width !== pw || this._scanCanvas.height !== ph) {
      this._scanCanvas.width = pw;
      this._scanCanvas.height = ph;
    }
    const sctx = this._scanCanvas.getContext("2d");
    sctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const traceCircles = (deltaR) => {
      sctx.beginPath();
      for (let i = 0; i < circles.length; i++) {
        const c = circles[i];
        const r = Math.max(0.5, c.r + deltaR);
        sctx.moveTo(c.sx + r, c.sy);
        sctx.arc(c.sx, c.sy, r, 0, Math.PI * 2);
      }
    };

    // 1. Merged outer perimeter contour (no interior lines)
    if (rimAlpha > 0 && rimWidth > 0) {
      sctx.globalCompositeOperation = "source-over";
      sctx.clearRect(0, 0, rect.width, rect.height);
      if (rimDash) {
        sctx.strokeStyle = color;
        sctx.lineWidth = rimWidth * 2;
        sctx.setLineDash(rimDash);
        traceCircles(0);
        sctx.stroke();
        sctx.setLineDash([]);
      } else {
        sctx.fillStyle = color;
        traceCircles(rimWidth);
        sctx.fill();
      }

      sctx.globalCompositeOperation = "destination-out";
      traceCircles(0);
      sctx.fill();

      ctx.save();
      ctx.globalAlpha = rimAlpha;
      ctx.drawImage(this._scanCanvas, 0, 0, rect.width, rect.height);
      ctx.restore();
    }

    // 2. Smooth flat-union wash (zero opacity stacking on overlap)
    if (fillAlpha > 0) {
      sctx.globalCompositeOperation = "source-over";
      sctx.clearRect(0, 0, rect.width, rect.height);
      sctx.fillStyle = color;
      traceCircles(0);
      sctx.fill();

      ctx.save();
      ctx.globalAlpha = fillAlpha;
      ctx.drawImage(this._scanCanvas, 0, 0, rect.width, rect.height);
      ctx.restore();
    }

    sctx.globalCompositeOperation = "source-over";
  }

  getMineStipplePattern(ctx, theme, mineType, isHostile, tc) {
    const key = `${theme}:${mineType}:${isHostile ? "h" : "f"}${this.compact ? ":phone" : ""}`;
    const cached = this._minePatterns.get(key);
    if (cached) return cached;
    if (typeof document === "undefined") return null;

    const color = tc.mfColors?.[mineType] || tc.mfColors?.Standard || "#d8a657";
    if (this.compact) {
      const pattern = this.makeCompactMinePattern(ctx, mineType, isHostile, color);
      if (pattern) this._minePatterns.set(key, pattern);
      return pattern;
    }
    const size = isHostile ? 10 : 14;
    const tile = document.createElement("canvas");
    tile.width = size;
    tile.height = size;
    const tctx = tile.getContext("2d");

    tctx.fillStyle = color;
    tctx.globalAlpha = isHostile ? 0.06 : 0.03;
    tctx.fillRect(0, 0, size, size);

    tctx.globalAlpha = isHostile ? 0.65 : 0.40;
    const r = isHostile ? 1.35 : 1.15;
    const pts = isHostile
      ? [
          [2.5, 2.5],
          [7.5, 7.5],
        ]
      : [
          [3.5, 3.5],
          [10.5, 10.5],
        ];
    for (const [px, py] of pts) {
      tctx.beginPath();
      tctx.arc(px, py, r, 0, Math.PI * 2);
      tctx.fill();
    }

    const pattern = ctx.createPattern(tile, "repeat");
    if (pattern) this._minePatterns.set(key, pattern);
    return pattern;
  }

  /** Phone fill: a sharp, larger mark whose shape tells the mine type apart without colour. */
  makeCompactMinePattern(ctx, mineType, isHostile, color) {
    const dpr = Math.max(1, Math.round(window.devicePixelRatio || 1));
    const size = isHostile ? 13 : 17;
    const tile = document.createElement("canvas");
    tile.width = size * dpr;
    tile.height = size * dpr;
    const t = tile.getContext("2d");
    t.scale(dpr, dpr);
    t.fillStyle = color;
    t.strokeStyle = color;
    t.lineWidth = 1.5;
    t.lineCap = "round";
    t.globalAlpha = isHostile ? 0.14 : 0.07;
    t.fillRect(0, 0, size, size);
    t.globalAlpha = isHostile ? 0.85 : 0.6;
    for (const c of [size * 0.25, size * 0.75]) {
      t.beginPath();
      if (mineType === "Heavy") {
        t.moveTo(c - 2, c - 2);
        t.lineTo(c + 2, c + 2);
        t.moveTo(c + 2, c - 2);
        t.lineTo(c - 2, c + 2);
        t.stroke();
      } else if (mineType === "SpeedTrap") {
        t.moveTo(c - 1.5, c - 2.3);
        t.lineTo(c + 1.2, c);
        t.lineTo(c - 1.5, c + 2.3);
        t.stroke();
      } else {
        t.arc(c, c, 1.7, 0, Math.PI * 2);
        t.fill();
      }
    }
    const pattern = ctx.createPattern(tile, "repeat");
    pattern?.setTransform(new DOMMatrix().scale(1 / dpr));
    return pattern;
  }

  setPlotMode(flag) {
    if (flag && this.gameState?.spectator) {
      this.plotMode = false;
      this.plotHoverTarget = null;
      this.canvas.classList.remove("plotting");
      this.render();
      return;
    }
    this.plotMode = Boolean(flag);
    if (!this.plotMode) this.plotHoverTarget = null;
    if (this.plotMode) this.setRulerMode(false);
    this.canvas.classList.toggle("plotting", this.plotMode);
    this.render();
  }

  setRulerMode(flag) {
    this.rulerMode = Boolean(flag);
    if (!this.rulerMode) {
      this.rulerStart = null;
      this.rulerEnd = null;
    } else {
      this.plotMode = false;
      this.canvas.classList.remove("plotting");
    }
    this.canvas.classList.toggle("ruling", this.rulerMode);
    this.render();
  }

  setOverlayMode(mode) {
    this.overlayMode = mode || "normal";
    this.render();
  }

  setLayers(next = {}) {
    this.layers = { ...DEFAULT_MAP_LAYERS, ...next };
    const hk = this.hoverItem?.kind;
    if (
      (hk === "minefield" && this.layers.minefields === false) ||
      (hk === "owned_fleet" && this.layers.friendlyFleets === false) ||
      (hk === "scanned_fleet" && this.layers.enemyFleets === false)
    ) {
      this.hoverItem = null;
      this.tooltip?.classList.add("hidden");
    }
    this.render();
  }

  setLayer(key, visible) {
    if (!(key in DEFAULT_MAP_LAYERS)) return;
    this.setLayers({ ...this.layers, [key]: Boolean(visible) });
  }

  centerOn(wx, wy) {
    const rect = this.canvas.getBoundingClientRect();
    const area = this.clearArea(rect);
    this.camX = wx - ((area.x1 + area.x2) / 2 - rect.width / 2) / this.scale;
    this.camY = wy - ((area.y1 + area.y2) / 2 - rect.height / 2) / this.scale;
    this.centered = { x: this.camX, y: this.camY, scale: this.scale };
    this.render();
  }

  /** Pans only if the point is covered by a panel or too near the edge, and then no further than needed. */
  ensureVisible(wx, wy, margin = 56) {
    const p = this.worldToScreen(wx, wy);
    const rect = this.canvas.getBoundingClientRect();
    if (p.x < 0 || p.y < 0 || p.x > rect.width || p.y > rect.height) {
      this.centerOn(wx, wy);
      return;
    }
    const { x1, y1, x2, y2 } = this.clearArea(rect);
    const push = (at, from, to) => (to - from < margin * 2 ? (from + to) / 2 : Math.max(from + margin, Math.min(to - margin, at))) - at;
    const [dx, dy] = [push(p.x, x1, x2), push(p.y, y1, y2)];
    if (!dx && !dy) return;
    this.camX -= dx / this.scale;
    this.camY -= dy / this.scale;
    this.centered = { x: this.camX, y: this.camY, scale: this.scale };
    this.render();
  }

  /** Whether the whole galaxy is on show, as after Fit. */
  isFitted() {
    const area = this.clearArea();
    const p = this.worldToScreen((this.gameState?.view?.width || 400) / 2, (this.gameState?.view?.height || 400) / 2);
    const off = Math.hypot(p.x - (area.x1 + area.x2) / 2, p.y - (area.y1 + area.y2) / 2);
    return off < 2 && Math.abs(this.scale / this.fitScale() - 1) < 0.01;
  }

  /** Whether the map is still where the game last put it, not moved by hand since. */
  isWhereCentered() {
    const c = this.centered;
    return Boolean(c) && Math.hypot(c.x - this.camX, c.y - this.camY) * this.scale < 1 && c.scale === this.scale;
  }

  fitGalaxy() {
    const w = this.gameState?.view?.width || 400;
    const h = this.gameState?.view?.height || 400;
    const rect = this.canvas.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      this.scale = this.fitScale(rect);
      this.centerOn(w / 2, h / 2);
      return;
    }
    this.render();
  }

  zoomBy(factor, anchorSx = null, anchorSy = null) {
    const rect = this.canvas.getBoundingClientRect();
    const useAnchor = anchorSx != null && anchorSy != null && rect.width > 0 && rect.height > 0;
    const before = useAnchor ? this.screenToWorld(anchorSx, anchorSy) : null;
    this.scale = Math.max(0.12, Math.min(8.0, this.scale * factor));
    if (before) {
      const after = this.screenToWorld(anchorSx, anchorSy);
      this.camX += before.x - after.x;
      this.camY += before.y - after.y;
    }
    this.render();
  }

  /** For bars that come and go: the canvas changes size, but no star moves on the screen. */
  resizeInPlace() {
    const old = this.pageCenter;
    const rect = this.canvas.getBoundingClientRect();
    const dx = old ? (rect.left + rect.width / 2 - old.x) / this.scale : 0;
    const dy = old ? (rect.top + rect.height / 2 - old.y) / this.scale : 0;
    if (this.centered) {
      this.centered.x += dx;
      this.centered.y += dy;
    }
    this.camX += dx;
    this.camY += dy;
    this.resize();
  }

  resize() {
    const rect = this.canvas.getBoundingClientRect();
    this.pageCenter = { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
    const dpr = window.devicePixelRatio || 1;
    this.canvas.width = Math.max(1, Math.floor(rect.width * dpr));
    this.canvas.height = Math.max(1, Math.floor(rect.height * dpr));
    this.ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    this.render();
  }

  worldToScreen(wx, wy) {
    const rect = this.canvas.getBoundingClientRect();
    return {
      x: (wx - this.camX) * this.scale + rect.width / 2,
      y: (wy - this.camY) * this.scale + rect.height / 2,
    };
  }

  screenToWorld(sx, sy) {
    const rect = this.canvas.getBoundingClientRect();
    return {
      x: (sx - rect.width / 2) / this.scale + this.camX,
      y: (sy - rect.height / 2) / this.scale + this.camY,
    };
  }

  computeFleetScreenEntries() {
    if (!this.gameState?.view) return [];
    const { owned_fleets = [], scanned_fleets = [] } = this.gameState.view;
    const showEnemy = this.layers?.enemyFleets !== false;
    const showFriendly = this.layers?.friendlyFleets !== false;
    const visibleOwned = showFriendly
      ? owned_fleets
      : this.plotMode && this.selection.type === "fleet"
        ? owned_fleets.filter((fl) => fl.id === this.selection.id)
        : [];
    const visibleEnemy = showEnemy ? scanned_fleets : [];
    const entries = [];
    const countsByLoc = new Map();

    if (this.compact) {
      const atPlanet = new Set(
        (this.gameState.view.planet_reports || []).map((pr) => `${Math.round(pr.x)},${Math.round(pr.y)}`)
      );
      const pushCompact = (list, isOwned) => {
        for (const fl of list) {
          const sp = this.worldToScreen(fl.x, fl.y);
          const orbiting = atPlanet.has(`${Math.round(fl.x)},${Math.round(fl.y)}`);
          entries.push({
            fl,
            isOwned,
            sx: sp.x + (orbiting ? (isOwned ? 14 : -14) : 0),
            sy: sp.y - (orbiting ? 13 : 0),
            mass: fleetDisplayMass(this.gameState, fl, isOwned),
          });
        }
      };
      pushCompact(visibleEnemy, false);
      pushCompact(visibleOwned, true);
      return clusterFleetEntries(entries, {
        radius: FLEET_CLUSTER_RADIUS * Math.min(1, this.iconSize),
        isPinned: (e) =>
          e.isOwned
            ? this.selection.type === "fleet" && this.selection.id === e.fl.id
            : this.inspectedScannedFleetId === e.fl.id,
      });
    }

    const pushGroup = (list, isOwned) => {
      for (const fl of list) {
        const key = `${isOwned ? "O" : "S"}:${Math.round(fl.x * 2)},${Math.round(fl.y * 2)}`;
        const slot = countsByLoc.get(key) || 0;
        countsByLoc.set(key, slot + 1);
        const sp = this.worldToScreen(fl.x, fl.y);
        // Offset horizontally from planet center & fan stacked fleets clear of planet labels
        const sx = sp.x + (isOwned ? 11 : -11);
        const sy = sp.y - (isOwned ? 14 : 11) - slot * 11;
        const mass = fleetDisplayMass(this.gameState, fl, isOwned);
        entries.push({ fl, isOwned, sx, sy, mass });
      }
    };

    pushGroup(visibleEnemy, false);
    pushGroup(visibleOwned, true);
    return entries;
  }

  resolvePlotTarget(sx, sy, isTouch = false) {
    const view = this.gameState?.view;
    if (!view) return null;
    const ownedMap = new Map((view.owned_planets || []).map((p) => [p.id, p]));
    const isHabOverlay = this.overlayMode === "hab";
    let bestFleet = null;
    let bestFleetDist = isTouch ? 24 : 15;
    for (const entry of this.computeFleetScreenEntries()) {
      if (entry.isOwned && entry.fl.id === this.selection.id) continue;
      const d = Math.hypot(entry.sx - sx, entry.sy - sy);
      if (d <= bestFleetDist) {
        bestFleetDist = d;
        bestFleet = {
          kind: entry.isOwned ? "owned_fleet" : "scanned_fleet",
          item: entry.fl,
          sx: entry.sx,
          sy: entry.sy,
          dist: d,
        };
      }
    }
    let bestPlanet = null;
    let bestPlanetScore = Infinity;
    for (const pr of view.planet_reports) {
      const sp = this.worldToScreen(pr.x, pr.y);
      const r = this.planetHitRadius(pr, ownedMap.get(pr.id), isHabOverlay);
      const maxD = Math.max(isTouch ? 26 : 18, r + (isTouch ? 12 : 6));
      const d = Math.hypot(sp.x - sx, sp.y - sy);
      if (d <= maxD && d < bestPlanetScore) {
        bestPlanetScore = d;
        bestPlanet = { kind: "planet", item: pr, sx: sp.x, sy: sp.y, dist: d };
      }
    }
    let bestSpecial = null;
    let bestSpecialDist = isTouch ? 20 : 12;
    for (const tr of view.mystery_traders || []) {
      const sp = this.worldToScreen(tr.x, tr.y);
      const d = Math.hypot(sp.x - sx, sp.y - sy);
      if (d <= bestSpecialDist) {
        bestSpecialDist = d;
        bestSpecial = { kind: "mystery_trader", item: tr, sx: sp.x, sy: sp.y, dist: d };
      }
    }
    for (const wh of view.visible_wormholes || []) {
      const sp = this.worldToScreen(wh.x, wh.y);
      const d = Math.hypot(sp.x - sx, sp.y - sy);
      if (d <= bestSpecialDist) {
        bestSpecialDist = d;
        bestSpecial = { kind: "wormhole", item: wh, sx: sp.x, sy: sp.y, dist: d };
      }
    }
    for (const sal of view.visible_salvage || []) {
      const sp = this.worldToScreen(sal.x, sal.y);
      const d = Math.hypot(sp.x - sx, sp.y - sy);
      if (d <= bestSpecialDist) {
        bestSpecialDist = d;
        bestSpecial = { kind: "salvage", item: sal, sx: sp.x, sy: sp.y, dist: d };
      }
    }
    if (
      bestSpecial?.kind === "mystery_trader" &&
      (!bestFleet || bestSpecial.dist <= bestFleet.dist)
    ) {
      return bestSpecial;
    }
    const fleetIconHit = isTouch ? 18 : 11;
    if (
      bestFleet &&
      (!bestPlanet || bestFleet.dist <= fleetIconHit || bestFleet.dist <= bestPlanet.dist)
    ) {
      return bestFleet;
    }
    if (
      bestSpecial?.kind === "wormhole" &&
      (!bestPlanet || bestSpecial.dist <= bestPlanet.dist)
    ) {
      return bestSpecial;
    }
    if (bestPlanet) return bestPlanet;
    return bestSpecial;
  }

  findHit(sx, sy, isTouch = false) {
    if (!this.gameState?.view) return null;
    const {
      owned_planets = [],
      planet_reports = [],
      visible_packets = [],
      visible_minefields = [],
      visible_salvage = [],
      visible_wormholes = [],
      mystery_traders = [],
    } = this.gameState.view;
    const ownedMap = new Map(owned_planets.map((p) => [p.id, p]));
    const isHabOverlay = this.overlayMode === "hab";
    const isMassOverlay = this.overlayMode === "fleet_mass";
    const fleetEntries = this.computeFleetScreenEntries();
    const maxFleetMass = isMassOverlay
      ? Math.max(500, ...fleetEntries.map((e) => e.mass || 0))
      : 0;

    let bestFleet = null;
    let bestFleetMass = -1;
    let bestFleetDist = isTouch ? 22 : 11;
    for (const entry of fleetEntries) {
      const bubbleR = isMassOverlay
        ? computeNormalizedBubbleRadius(entry.mass, maxFleetMass, { minR: 7, maxR: 30 })
        : 0;
      const hitTol = isMassOverlay
        ? Math.min(22, Math.max(isTouch ? 22 : 11, bubbleR * 0.7))
        : isTouch
          ? 22
          : 11;
      const d = Math.hypot(entry.sx - sx, entry.sy - sy);
      if (d < hitTol) {
        const wins = isMassOverlay
          ? !bestFleet ||
            entry.mass > bestFleetMass ||
            (entry.mass === bestFleetMass && d < bestFleetDist)
          : d < bestFleetDist;
        if (wins) {
          bestFleetDist = Math.min(bestFleetDist, d);
          bestFleetMass = entry.mass;
          bestFleet = {
            kind: entry.isOwned ? "owned_fleet" : "scanned_fleet",
            item: entry.fl,
          };
        }
      }
    }

    let bestPlanet = null;
    let bestPlanetDist = Infinity;
    for (const pr of planet_reports) {
      const p = this.worldToScreen(pr.x, pr.y);
      const r = this.planetHitRadius(pr, ownedMap.get(pr.id), isHabOverlay);
      const maxD = Math.max(isTouch ? 24 : 12, r + (isTouch ? 10 : 5));
      const d = Math.hypot(p.x - sx, p.y - sy);
      if (d < maxD && d < bestPlanetDist) {
        bestPlanetDist = d;
        bestPlanet = { kind: "planet", item: pr };
      }
    }

    const trTol = isTouch ? 20 : 12;
    let bestTrader = null;
    let bestTraderDist = trTol;
    for (const tr of mystery_traders) {
      const p = this.worldToScreen(tr.x, tr.y);
      const d = Math.hypot(p.x - sx, p.y - sy);
      if (d < bestTraderDist) {
        bestTraderDist = d;
        bestTrader = { kind: "mystery_trader", item: tr };
      }
    }
    if (bestTrader && (!bestFleet || bestTraderDist <= bestFleetDist)) {
      return bestTrader;
    }

    if (bestFleet && (!bestPlanet || bestFleetDist < bestPlanetDist)) {
      return bestFleet;
    }
    if (bestPlanet) return bestPlanet;

    const whTol = isTouch ? 18 : 10;
    for (const wh of visible_wormholes) {
      const p = this.worldToScreen(wh.x, wh.y);
      if (Math.hypot(p.x - sx, p.y - sy) < whTol) {
        return { kind: "wormhole", item: wh };
      }
    }

    const pktTol = isTouch ? 18 : 9;
    for (const pkt of visible_packets) {
      const p = this.worldToScreen(pkt.x, pkt.y);
      if (Math.hypot(p.x - sx, p.y - sy) < pktTol) {
        return { kind: "packet", item: pkt };
      }
    }

    const salTol = isTouch ? 18 : 10;
    for (const sal of visible_salvage) {
      const p = this.worldToScreen(sal.x, sal.y);
      if (Math.hypot(p.x - sx, p.y - sy) < salTol) {
        return { kind: "salvage", item: sal };
      }
    }

    if (this.layers?.minefields !== false) {
      const world = this.screenToWorld(sx, sy);
      const mfHits = findMinefieldHits(visible_minefields, world.x, world.y);
      if (mfHits.length > 0) {
        return { kind: "minefield", item: mfHits[0], items: mfHits };
      }
    }
    return null;
  }

  /** Everything a fingertip at this point could have meant, nearest first. */
  touchHits(sx, sy, { forPlot = false } = {}) {
    const view = this.gameState?.view;
    if (!view) return [];
    const hits = [];
    const add = (kind, item, x, y, reach = TOUCH_RADIUS) => {
      const dist = Math.hypot(x - sx, y - sy);
      if (dist <= reach) hits.push({ kind, item, dist, sx: x, sy: y });
    };
    const addAt = (kind, list) => {
      for (const it of list || []) {
        const p = this.worldToScreen(it.x, it.y);
        add(kind, it, p.x, p.y);
      }
    };
    addAt("planet", view.planet_reports);
    for (const e of this.computeFleetScreenEntries()) {
      if (forPlot && e.isOwned && e.fl.id === this.selection.id) continue;
      add(e.isOwned ? "owned_fleet" : "scanned_fleet", e.fl, e.sx, e.sy);
    }
    addAt("mystery_trader", view.mystery_traders);
    addAt("wormhole", view.visible_wormholes);
    addAt("salvage", view.visible_salvage);
    if (!forPlot) addAt("packet", view.visible_packets);
    return ambiguousHits(hits);
  }

  handleTapAt(sx, sy, shiftKey = false, isTouch = false) {
    if (!this.gameState?.view) return;
    const world = this.screenToWorld(sx, sy);

    if (this.compact && isTouch && !this.rulerMode) {
      const forPlot = this.plotMode && !this.gameState.spectator && this.selection.type === "fleet";
      const act = (hit) => {
        if (forPlot) this.plotTo(hit, world);
        else this.selectHit(hit, sx, sy);
      };
      const hits = this.touchHits(sx, sy, { forPlot });
      if (hits.length > 1 && this.handlers.onChooseHit) {
        this.handlers.onChooseHit(hits, act, { forPlot });
        return;
      }
      act(hits[0] || (forPlot ? null : this.findHit(sx, sy, true)));
      return;
    }

    const hit = this.findHit(sx, sy, isTouch);

    if (this.rulerMode) {
      const snapHit = hit && hit.kind !== "minefield" && hit.kind !== "packet" ? hit : null;
      const rx = snapHit ? snapHit.item.x : world.x;
      const ry = snapHit ? snapHit.item.y : world.y;
      if (!this.rulerStart || this.rulerPinned) {
        this.rulerStart = { x: rx, y: ry };
        this.rulerEnd = { x: rx, y: ry };
        this.rulerPinned = false;
      } else {
        this.rulerEnd = { x: rx, y: ry };
        this.rulerPinned = true;
      }
      this.render();
      return;
    }

    if (!this.gameState?.spectator && (shiftKey || this.plotMode) && this.selection.type === "fleet") {
      this.plotTo(this.resolvePlotTarget(sx, sy, isTouch), world);
      return;
    }

    this.selectHit(hit);
  }

  /** Adds a waypoint for the selected fleet at what was hit, or at the bare map position. */
  plotTo(snapped, world) {
    if (snapped?.kind === "owned_fleet" || snapped?.kind === "scanned_fleet") {
      this.handlers.onPlotWaypoint?.(this.selection.id, {
        x: snapped.item.x,
        y: snapped.item.y,
        planet_id: null,
        target_fleet_id: snapped.item.id,
      });
      return;
    }
    if (snapped?.kind === "planet") {
      this.handlers.onPlotWaypoint?.(this.selection.id, {
        x: snapped.item.x,
        y: snapped.item.y,
        planet_id: snapped.item.id,
        target_fleet_id: null,
      });
      return;
    }
    if (snapped?.kind === "wormhole") {
      this.handlers.onPlotWaypoint?.(this.selection.id, {
        x: snapped.item.x,
        y: snapped.item.y,
        planet_id: null,
        target_fleet_id: null,
        task: "Wormhole",
      });
      return;
    }
    if (snapped?.kind === "mystery_trader") {
      this.handlers.onPlotWaypoint?.(this.selection.id, {
        x: snapped.item.x,
        y: snapped.item.y,
        planet_id: null,
        target_fleet_id: null,
        task: { InterceptTrader: { trader_id: snapped.item.id } },
      });
      return;
    }
    if (snapped?.kind === "salvage") {
      this.handlers.onPlotWaypoint?.(this.selection.id, {
        x: snapped.item.x,
        y: snapped.item.y,
        planet_id: null,
        target_fleet_id: null,
      });
      return;
    }
    const tx = Math.round(Math.max(0, Math.min(this.gameState.view.width, world.x)));
    const ty = Math.round(Math.max(0, Math.min(this.gameState.view.height, world.y)));
    this.handlers.onPlotWaypoint?.(this.selection.id, {
      x: tx,
      y: ty,
      planet_id: null,
      target_fleet_id: null,
    });
  }

  selectHit(hit, sx = null, sy = null) {
    if (!hit) return;
    if (hit.kind === "planet") {
      this.handlers.onSelectPlanet?.(hit.item.id);
    } else if (hit.kind === "owned_fleet") {
      this.handlers.onSelectFleet?.(hit.item.id);
    } else if (hit.kind === "scanned_fleet") {
      this.handlers.onInspectScannedFleet?.(hit.item);
    } else if (sx != null) {
      // Nothing to open, and phones have no hover: show the hover card instead
      this.updateTooltip(hit, sx, sy);
    }
  }

  bindEvents() {
    window.addEventListener("resize", () => this.resize());

    this.canvas.addEventListener("mousedown", (e) => {
      this.dragging = true;
      this.dragMoved = false;
      this.lastMouse = { x: e.offsetX, y: e.offsetY };
    });

    window.addEventListener("mouseup", () => {
      this.dragging = false;
    });

    this.canvas.addEventListener("mousemove", (e) => {
      const world = this.screenToWorld(e.offsetX, e.offsetY);
      if (this.coordsEl) {
        this.coordsEl.textContent = `(${Math.round(world.x)}, ${Math.round(world.y)})`;
      }

      if (this.dragging) {
        const dx = e.offsetX - this.lastMouse.x;
        const dy = e.offsetY - this.lastMouse.y;
        if (Math.hypot(dx, dy) > 2) this.dragMoved = true;
        this.camX -= dx / this.scale;
        this.camY -= dy / this.scale;
        this.lastMouse = { x: e.offsetX, y: e.offsetY };
        this.tooltip.classList.add("hidden");
        this.render();
        return;
      }

      const isPlottingFleet = this.plotMode && this.selection.type === "fleet";
      const prevSnapKey = this.plotHoverTarget ? `${this.plotHoverTarget.kind}:${this.plotHoverTarget.item.id}` : "";
      this.plotHoverTarget = isPlottingFleet ? this.resolvePlotTarget(e.offsetX, e.offsetY) : null;
      const nextSnapKey = this.plotHoverTarget ? `${this.plotHoverTarget.kind}:${this.plotHoverTarget.item.id}` : "";

      const hit = this.plotHoverTarget || this.findHit(e.offsetX, e.offsetY);
      this.hoverItem = hit;
      this.updateTooltip(hit, e.offsetX, e.offsetY);
      if (prevSnapKey !== nextSnapKey) {
        this.render();
      }
      if (this.rulerMode && this.rulerStart && !this.rulerPinned) {
        this.rulerEnd = { x: world.x, y: world.y };
        this.render();
      }
    });

    this.canvas.addEventListener("mouseleave", () => {
      this.tooltip.classList.add("hidden");
      if (this.plotHoverTarget) {
        this.plotHoverTarget = null;
        this.render();
      }
    });

    this.canvas.addEventListener("click", (e) => {
      if (Date.now() - this.lastTouchEndTime < 450) return;
      if (this.dragMoved) return;
      this.handleTapAt(e.offsetX, e.offsetY, e.shiftKey, false);
    });

    this.canvas.addEventListener(
      "touchstart",
      (e) => {
        if (!e.touches.length) return;
        e.preventDefault();
        this.tooltip.classList.add("hidden");
        const rect = this.canvas.getBoundingClientRect();
        if (e.touches.length === 1) {
          const sx = e.touches[0].clientX - rect.left;
          const sy = e.touches[0].clientY - rect.top;
          this.touchState = {
            mode: "pan",
            startX: sx,
            startY: sy,
            lastX: sx,
            lastY: sy,
            moved: false,
          };
        } else if (e.touches.length >= 2) {
          const x1 = e.touches[0].clientX - rect.left;
          const y1 = e.touches[0].clientY - rect.top;
          const x2 = e.touches[1].clientX - rect.left;
          const y2 = e.touches[1].clientY - rect.top;
          const midX = (x1 + x2) / 2;
          const midY = (y1 + y2) / 2;
          this.touchState = {
            mode: "pinch",
            startDist: Math.max(10, Math.hypot(x2 - x1, y2 - y1)),
            startScale: this.scale,
            worldMid: this.screenToWorld(midX, midY),
            moved: true,
          };
        }
      },
      { passive: false }
    );

    this.canvas.addEventListener(
      "touchmove",
      (e) => {
        if (!this.touchState || !e.touches.length) return;
        e.preventDefault();
        const rect = this.canvas.getBoundingClientRect();
        if (this.touchState.mode === "pinch" && e.touches.length >= 2) {
          const x1 = e.touches[0].clientX - rect.left;
          const y1 = e.touches[0].clientY - rect.top;
          const x2 = e.touches[1].clientX - rect.left;
          const y2 = e.touches[1].clientY - rect.top;
          const dist = Math.max(10, Math.hypot(x2 - x1, y2 - y1));
          const midX = (x1 + x2) / 2;
          const midY = (y1 + y2) / 2;
          const nextScale = Math.max(
            0.12,
            Math.min(8.0, this.touchState.startScale * (dist / this.touchState.startDist))
          );
          this.scale = nextScale;
          this.camX = this.touchState.worldMid.x - (midX - rect.width / 2) / nextScale;
          this.camY = this.touchState.worldMid.y - (midY - rect.height / 2) / nextScale;
          this.render();
          return;
        }
        if (this.touchState.mode === "pan" && e.touches.length === 1) {
          const sx = e.touches[0].clientX - rect.left;
          const sy = e.touches[0].clientY - rect.top;
          const dx = sx - this.touchState.lastX;
          const dy = sy - this.touchState.lastY;
          if (Math.hypot(sx - this.touchState.startX, sy - this.touchState.startY) > 8) {
            this.touchState.moved = true;
          }
          if (this.touchState.moved) {
            this.camX -= dx / this.scale;
            this.camY -= dy / this.scale;
            this.render();
          }
          this.touchState.lastX = sx;
          this.touchState.lastY = sy;
        }
      },
      { passive: false }
    );

    const endTouch = (e) => {
      if (!this.touchState) return;
      if (e.touches.length === 0) {
        this.lastTouchEndTime = Date.now();
        const st = this.touchState;
        this.touchState = null;
        if (st.mode === "pan" && !st.moved) {
          this.handleTapAt(st.lastX, st.lastY, false, true);
        }
      } else if (e.touches.length === 1 && this.touchState.mode === "pinch") {
        const rect = this.canvas.getBoundingClientRect();
        const sx = e.touches[0].clientX - rect.left;
        const sy = e.touches[0].clientY - rect.top;
        this.touchState = {
          mode: "pan",
          startX: sx,
          startY: sy,
          lastX: sx,
          lastY: sy,
          moved: true,
        };
      }
    };
    this.canvas.addEventListener("touchend", endTouch, { passive: true });
    this.canvas.addEventListener("touchcancel", () => {
      this.touchState = null;
    });

    this.canvas.addEventListener(
      "wheel",
      (e) => {
        e.preventDefault();
        const factor = e.deltaY < 0 ? 1.14 : 0.88;
        this.zoomBy(factor, e.offsetX, e.offsetY);
      },
      { passive: false }
    );
  }

  updateTooltip(hit, sx, sy) {
    if (!hit) {
      this.tooltip.classList.add("hidden");
      return;
    }
    let html = "";
    if (hit.kind === "planet") {
      const pr = hit.item;
      const intel = pr.intel;
      html = `<strong>${escHtml(pr.name)}</strong> <span class="muted">(${Math.round(pr.x)}, ${Math.round(pr.y)})</span>`;
      if (!intel) {
        html += `<div class="muted">Unexplored star</div>`;
      } else {
        const isAllyPlanet = Boolean(intel.owner && intel.owner !== this.gameState?.human_empire_id && isTeammate(this.gameState, intel.owner));
        const ownerTxt = intel.owner
          ? intel.owner === this.gameState?.human_empire_id
            ? `Yours (#${intel.owner})`
            : isAllyPlanet
              ? `Ally (#${intel.owner})`
              : `Empire #${intel.owner}`
          : "Unowned";
        const ageTxt = pr.in_scanner_range ? "Live scan" : `Seen Yr ${intel.last_seen_year}`;
        html += `<div>${escHtml(ownerTxt)} • <span class="muted">${escHtml(ageTxt)}</span></div>`;
        if (intel.owner) {
          const sbTxt = intel.has_starbase
            ? `<span class="badge ${isAllyPlanet || intel.owner === this.gameState?.human_empire_id ? "badge-info" : "badge-danger"}">Starbase</span>`
            : `<span class="muted">No SB</span>`;
          const defTxt = intel.defenses != null ? ` • Def: ${intel.defenses}` : "";
          html += `<div>${sbTxt}${defTxt}</div>`;
        }
        if (pr.hab_now != null) {
          const terraStr =
            pr.hab_after_terraform != null && pr.hab_after_terraform > pr.hab_now
              ? ` <span class="muted">(→ ${pr.hab_after_terraform}%)</span>`
              : "";
          const habCls = pr.hab_now > 0 ? "accent" : pr.hab_after_terraform > 0 ? "germ-color" : "badge-danger";
          html += `<div>Hab: <span class="${habCls}">${pr.hab_now}%</span>${terraStr}`;
          if (intel.is_orbital_colony && intel.estimated_pop == null) {
            html += ` • Pop: ??? (Orbital)`;
          } else if (intel.estimated_pop != null) {
            html += ` • Pop: ${intel.estimated_pop.toLocaleString()}`;
          }
          html += `</div>`;
        }
        if (intel.env) {
          html += `<div class="muted" style="font-size:12px;">${escHtml(formatEnvSummary(intel.env))}</div>`;
        }
        if (intel.concentrations) {
          const c = intel.concentrations;
          html += `<div class="mono"><span class="iron-color">I:${c.ironium}%</span> <span class="bor-color">B:${c.boranium}%</span> <span class="germ-color">G:${c.germanium}%</span></div>`;
        }
      }
    } else if (hit.kind === "packet") {
      const pkt = hit.item;
      const m = pkt.minerals || {};
      const dest = this.gameState?.view?.planet_reports?.find((p) => p.id === pkt.dest_planet_id);
      const pktOwnerTxt =
        pkt.owner === this.gameState?.human_empire_id
          ? "Yours"
          : isTeammate(this.gameState, pkt.owner)
            ? `Ally (#${pkt.owner})`
            : `Emp #${pkt.owner}`;
      html = `<strong>Mineral Packet #${pkt.id}</strong>
        <div>Owner: ${pktOwnerTxt} • W${pkt.warp} (safe W${pkt.safe_warp})</div>
        <div>Dest: ${escHtml(dest?.name || `#${pkt.dest_planet_id}`)}</div>
        <div class="mono"><span class="iron-color">I:${m.ironium || 0}</span> <span class="bor-color">B:${m.boranium || 0}</span> <span class="germ-color">G:${m.germanium || 0}</span> kT</div>`;
    } else if (hit.kind === "salvage") {
      const sal = hit.item;
      const m = sal.minerals || {};
      const total = (m.ironium || 0) + (m.boranium || 0) + (m.germanium || 0);
      html = `<strong>Salvage #${sal.id}</strong>
        <div class="mono"><span class="iron-color">I:${m.ironium || 0}</span> <span class="bor-color">B:${m.boranium || 0}</span> <span class="germ-color">G:${m.germanium || 0}</span> (${total} kT)</div>
        <div class="muted" style="font-size:11.5px;">Decays ~10%/yr (min 10 kT/mineral)</div>`;
    } else if (hit.kind === "mystery_trader") {
      const tr = hit.item;
      const tradedTxt = tr.you_traded ? "Already traded" : `Min ${tr.min_minerals} kT minerals`;
      html = `<strong>Mystery Trader #${tr.id}</strong>
        <div>Heading (${Math.round(tr.dest_x)}, ${Math.round(tr.dest_y)}) • W${tr.warp}</div>
        <div class="muted" style="font-size:11.5px;">${tradedTxt}</div>`;
    } else if (hit.kind === "wormhole") {
      const wh = hit.item;
      const destTxt = wh.dest_x != null && wh.dest_y != null
        ? `Dest: (${Math.round(wh.dest_x)}, ${Math.round(wh.dest_y)})`
        : "Destination unknown (traverse to map)";
      html = `<strong>Wormhole #${wh.wormhole_id}${wh.side}</strong>
        <div>Stability: ${escHtml(wh.stability)}</div>
        <div class="muted" style="font-size:11.5px;">${destTxt}</div>`;
    } else if (hit.kind === "minefield") {
      const mfList = hit.items?.length ? hit.items : [hit.item];
      html = formatMinefieldTooltipHtml(mfList, this.gameState?.view?.empire, this.gameState);
    } else {
      const fl = hit.item;
      const count = fl.total_ships ?? Object.values(fl.ships || {}).reduce((a, b) => a + b, 0);
      const flOwnerTxt =
        fl.owner === this.gameState?.human_empire_id
          ? `Yours (#${fl.owner})`
          : isTeammate(this.gameState, fl.owner)
            ? `Ally (#${fl.owner})`
            : `Empire #${fl.owner}`;
      const type = this.shipTypeOf([fl]);
      html = `<strong>${escHtml(fl.name)}</strong><div>${flOwnerTxt} • ${count} ship(s)${type === "unknown" ? "" : ` • ${SHIP_TYPES[type].label}`}</div>`;
      if (hit.kind === "owned_fleet") {
        const st = describeFleetMapStatus(this.gameState, fl);
        const stStyle =
          st.kind === "idle"
            ? "color:var(--warn-text);"
            : st.kind === "guard"
              ? "color:var(--ok-text);"
              : "";
        const stCls = st.kind === "idle" || st.kind === "guard" ? "" : "muted";
        html += `<div class="${stCls}" style="font-size:12px;${stStyle}">${escHtml(st.label)}</div>`;
      } else if (hit.kind === "scanned_fleet") {
        const motion = formatScannedFleetMotion(fl);
        html += `<div class="mono">${escHtml(motion.detailText)}</div>`;
      }
      const massKt =
        hit.kind === "scanned_fleet" ? fl.estimated_mass : fleetDisplayMass(this.gameState, fl, true);
      if (massKt > 0) {
        html += `<div class="muted">${hit.kind === "scanned_fleet" ? "Est. mass" : "Mass"}: ${Math.round(massKt).toLocaleString()} kT</div>`;
      }
    }
    if (this.plotMode && this.selection.type === "fleet") {
      if (hit.kind === "owned_fleet") {
        html += `<div class="accent" style="font-size:12.5px;margin-top:3px;">Click to Rendezvous (exact)</div>`;
      } else if (hit.kind === "scanned_fleet") {
        if (isTeammate(this.gameState, hit.item.owner)) {
          html += `<div class="accent" style="font-size:12.5px;margin-top:3px;">Click to Escort Ally Fleet</div>`;
        } else {
          html += `<div class="badge-danger" style="font-size:12.5px;margin-top:3px;border:none;background:none;padding:0;">Click to Intercept</div>`;
        }
      } else if (hit.kind === "planet") {
        html += `<div class="accent" style="font-size:12.5px;margin-top:3px;">Click to Plot to ${escHtml(hit.item.name)}</div>`;
      }
    }
    this.tooltip.innerHTML = html;
    this.tooltip.classList.remove("hidden");
    const tipW = this.tooltip.offsetWidth || 200;
    const tipH = this.tooltip.offsetHeight || 80;
    const paneW = this.canvas.clientWidth || 800;
    const paneH = this.canvas.clientHeight || 600;
    let left = sx + 14;
    let top = sy + 14;
    if (left + tipW > paneW - 8) left = sx - tipW - 14;
    if (top + tipH > paneH - 8) top = sy - tipH - 14;
    left = Math.max(8, Math.min(paneW - tipW - 8, left));
    top = Math.max(8, Math.min(paneH - tipH - 8, top));
    this.tooltip.style.left = `${left}px`;
    this.tooltip.style.top = `${top}px`;
  }

  render() {
    const ctx = this.ctx;
    const rect = this.canvas.getBoundingClientRect();
    ctx.clearRect(0, 0, rect.width, rect.height);
    if (!this.gameState?.view) return;

    const theme = getActiveTheme();
    const tc = CANVAS_THEMES[theme] || CANVAS_THEMES.soft;
    const view = this.gameState.view;
    const statsMap = this.gameState.design_stats || {};
    const humanId = this.gameState.human_empire_id;
    const topLeftW = this.screenToWorld(0, 0);
    const botRightW = this.screenToWorld(rect.width, rect.height);
    const viewMinX = Math.min(topLeftW.x, botRightW.x);
    const viewMaxX = Math.max(topLeftW.x, botRightW.x);
    const viewMinY = Math.min(topLeftW.y, botRightW.y);
    const viewMaxY = Math.max(topLeftW.y, botRightW.y);
    const inView = (wx, wy, padWorld = 24) =>
      wx >= viewMinX - padWorld &&
      wx <= viewMaxX + padWorld &&
      wy >= viewMinY - padWorld &&
      wy <= viewMaxY + padWorld;

    // Galaxy bounds & crisp coordinate grid
    const topLeft = this.worldToScreen(0, 0);
    const botRight = this.worldToScreen(view.width, view.height);
    ctx.strokeStyle = tc.boundsStroke;
    ctx.lineWidth = 1;
    ctx.strokeRect(
      topLeft.x,
      topLeft.y,
      botRight.x - topLeft.x,
      botRight.y - topLeft.y
    );

    const gridStep = view.width >= 1200 ? 200 : 100;
    ctx.strokeStyle = tc.gridStroke;
    for (let gx = gridStep; gx < view.width; gx += gridStep) {
      if (gx < viewMinX || gx > viewMaxX) continue;
      const a = this.worldToScreen(gx, 0);
      const b = this.worldToScreen(gx, view.height);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();
    }
    for (let gy = gridStep; gy < view.height; gy += gridStep) {
      if (gy < viewMinY || gy > viewMaxY) continue;
      const a = this.worldToScreen(0, gy);
      const b = this.worldToScreen(view.width, gy);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();
    }

    // Phones: captions drawn on the edges of scanner ranges and minefields, most important first
    const rimCaptions = [];

    // Scanner coverage: merged flat union (Coverage), single active unit (Selected), or Off
    // Skip global scanner circles in Omniscient spectator mode (switch to an Empire POV to view scanners).
    if (this.gameState?.spectator_omniscient) {
      // no-op
    } else if (this.scannerMode === "coverage") {
      const normalCircles = [];
      const penCircles = [];
      for (const p of view.owned_planets) {
        const { normal, pen } = planetScannerCombinedRanges(this.gameState, p);
        const reach = Math.max(normal, pen);
        if (reach <= 0 || !inView(p.x, p.y, reach + 10)) continue;
        const sp = this.worldToScreen(p.x, p.y);
        if (normal > 0) normalCircles.push({ sx: sp.x, sy: sp.y, r: normal * this.scale });
        if (pen > 0) penCircles.push({ sx: sp.x, sy: sp.y, r: pen * this.scale });
      }
      for (const fl of view.owned_fleets) {
        const { normal, pen } = fleetScannerCombinedRanges(this.gameState, fl);
        const reach = Math.max(normal, pen);
        if (reach <= 0 || !inView(fl.x, fl.y, reach + 10)) continue;
        const sp = this.worldToScreen(fl.x, fl.y);
        if (normal > 0) normalCircles.push({ sx: sp.x, sy: sp.y, r: normal * this.scale });
        if (pen > 0) penCircles.push({ sx: sp.x, sy: sp.y, r: pen * this.scale });
      }
      if (view.empire?.race?.prt === "Sd") {
        for (const mf of view.visible_minefields || []) {
          if (mf.owner !== view.empire.id) continue;
          const rWorld = Math.sqrt(Math.max(0, mf.mines || 0));
          if (rWorld <= 0 || !inView(mf.x, mf.y, rWorld + 10)) continue;
          const sp = this.worldToScreen(mf.x, mf.y);
          normalCircles.push({ sx: sp.x, sy: sp.y, r: rWorld * this.scale });
        }
      }
      if (view.empire?.race?.prt === "Pp") {
        for (const pkt of view.visible_packets || []) {
          if (pkt.owner !== view.empire.id) continue;
          const rWorld = Math.max(1, (pkt.warp || 1) * (pkt.warp || 1));
          if (!inView(pkt.x, pkt.y, rWorld + 10)) continue;
          const sp = this.worldToScreen(pkt.x, pkt.y);
          penCircles.push({ sx: sp.x, sy: sp.y, r: rWorld * this.scale });
        }
      }
      this.drawUnionScannerLayer(
        ctx,
        rect,
        normalCircles,
        tc.scanNormalColor,
        tc.scanNormalAlpha * (this.compact ? 1.5 : 1),
        this.compact ? 0.85 : tc.scanNormalRimAlpha,
        this.compact ? 2 : 1.25
      );
      this.drawUnionScannerLayer(
        ctx,
        rect,
        penCircles,
        tc.scanPenColor,
        tc.scanPenAlpha * (this.compact ? 1.5 : 1),
        this.compact ? 1 : tc.scanPenRimAlpha,
        this.compact ? 2.2 : 1.2,
        this.compact ? [9, 6] : null
      );
      if (this.compact) {
        rimCaptions.push({ text: "Pen scan", circles: penCircles, color: tc.scanPenColor });
        rimCaptions.push({ text: "Scan range", circles: normalCircles, color: tc.scanNormalColor });
      }
    } else if (this.scannerMode === "selected") {
      const drawSingleScanner = (x, y, normal, pen, softHover = false) => {
        const reach = Math.max(normal, pen);
        if (reach <= 0 || !inView(x, y, reach + 10)) return;
        const sp = this.worldToScreen(x, y);
        ctx.save();
        if (softHover) ctx.globalAlpha = 0.65;
        if (normal > 0) {
          ctx.strokeStyle = this.compact ? tc.scanNormalColor : tc.scanNormalStroke;
          ctx.fillStyle = tc.scanNormalFill;
          ctx.lineWidth = this.compact ? 2 : 1.3;
          ctx.setLineDash([]);
          ctx.beginPath();
          ctx.arc(sp.x, sp.y, normal * this.scale, 0, Math.PI * 2);
          ctx.fill();
          ctx.stroke();
        }
        if (pen > 0) {
          ctx.strokeStyle = this.compact ? tc.scanPenColor : tc.scanPenStroke;
          ctx.lineWidth = this.compact ? 2.2 : 1.3;
          ctx.setLineDash(this.compact ? [9, 6] : [4, 4]);
          ctx.beginPath();
          ctx.arc(sp.x, sp.y, pen * this.scale, 0, Math.PI * 2);
          ctx.stroke();
        }
        ctx.restore();
        if (this.compact && !softHover) {
          const at = (r) => [{ sx: sp.x, sy: sp.y, r: r * this.scale }];
          if (pen > 0) rimCaptions.push({ text: "Pen scan", circles: at(pen), color: tc.scanPenColor });
          if (normal > 0) rimCaptions.push({ text: "Scan range", circles: at(normal), color: tc.scanNormalColor });
        }
      };

      if (this.selection.type === "planet") {
        const selP = view.owned_planets.find((p) => p.id === this.selection.id);
        if (selP) {
          const { normal, pen } = planetScannerCombinedRanges(this.gameState, selP);
          drawSingleScanner(selP.x, selP.y, normal, pen, false);
        }
      } else if (this.selection.type === "fleet") {
        const selF = view.owned_fleets.find((f) => f.id === this.selection.id);
        if (selF) {
          const { normal, pen } = fleetScannerCombinedRanges(this.gameState, selF);
          drawSingleScanner(selF.x, selF.y, normal, pen, false);
        }
      }

      if (this.hoverItem?.kind === "planet") {
        const hovP = view.owned_planets.find((p) => p.id === this.hoverItem.item?.id);
        if (hovP && !(this.selection.type === "planet" && this.selection.id === hovP.id)) {
          const { normal, pen } = planetScannerCombinedRanges(this.gameState, hovP);
          drawSingleScanner(hovP.x, hovP.y, normal, pen, true);
        }
      } else if (this.hoverItem?.kind === "owned_fleet") {
        const hovF = view.owned_fleets.find((f) => f.id === this.hoverItem.item?.id);
        if (hovF && !(this.selection.type === "fleet" && this.selection.id === hovF.id)) {
          const { normal, pen } = fleetScannerCombinedRanges(this.gameState, hovF);
          drawSingleScanner(hovF.x, hovF.y, normal, pen, true);
        }
      } else if (
        this.layers?.minefields !== false &&
        this.hoverItem?.kind === "minefield" &&
        view.empire?.race?.prt === "Sd" &&
        this.hoverItem.item?.owner === view.empire.id
      ) {
        const mf = this.hoverItem.item;
        const rWorld = Math.sqrt(Math.max(0, mf.mines || 0));
        drawSingleScanner(mf.x, mf.y, rWorld, 0, true);
      }
    }

    // Visible minefields (classic stipple above scanners; friendly first, hostile on top; larger under smaller)
    if (this.layers?.minefields !== false) {
      const minefieldsOrdered = [...(view.visible_minefields || [])].sort(
        (a, b) =>
          Number(!isTeammate(this.gameState, a.owner)) - Number(!isTeammate(this.gameState, b.owner)) ||
          Math.max(0, b.mines || 0) - Math.max(0, a.mines || 0) ||
          (a.id ?? 0) - (b.id ?? 0)
      );
      for (const mf of minefieldsOrdered) {
        const rWorld = Math.sqrt(Math.max(0, mf.mines || 0));
        const rPx = rWorld * this.scale;
        if (rPx < 1 || !inView(mf.x, mf.y, rWorld + 10)) continue;
        const sp = this.worldToScreen(mf.x, mf.y);
        const isHostile = !isTeammate(this.gameState, mf.owner);
        const isAllyMf = mf.owner !== humanId && !isHostile;
        const isPrimaryHover = this.hoverItem?.kind === "minefield" && this.hoverItem.item?.id === mf.id;
        const mfColor = isAllyMf ? tc.mmAlly : tc.mfColors?.[mf.mine_type] || tc.mfColors?.Standard || "#d8a657";
        const pattern = this.getMineStipplePattern(ctx, theme, mf.mine_type, isHostile, tc);

        ctx.save();
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, rPx, 0, Math.PI * 2);
        if (pattern) {
          ctx.fillStyle = pattern;
          ctx.fill();
        } else {
          ctx.fillStyle = mfColor;
          ctx.globalAlpha = isHostile ? 0.10 : 0.05;
          ctx.fill();
        }
        ctx.strokeStyle = mfColor;
        ctx.globalAlpha = isPrimaryHover ? (isHostile ? 0.95 : 0.78) : (isHostile ? 0.78 : 0.45);
        ctx.lineWidth = isPrimaryHover ? (isHostile ? 2.1 : 1.65) : (isHostile ? 1.65 : 1.1);
        ctx.setLineDash(isHostile ? [7, 3] : [5, 5]);
        if (this.compact) {
          // Solid edge: a danger. Dashed edge: yours or an ally's.
          ctx.globalAlpha = isHostile ? 1 : 0.9;
          ctx.lineWidth = isHostile ? 2.6 : 2;
          ctx.setLineDash(isHostile ? [] : [7, 5]);
          if (rPx >= 18) {
            rimCaptions.push({
              text: minefieldCaption(this.gameState, mf),
              circles: [{ sx: sp.x, sy: sp.y, r: rPx }],
              color: this.gameState.spectator_omniscient
                ? empireColor(mf.owner, theme)
                : isAllyMf
                  ? tc.mmAlly
                  : isHostile
                    ? tc.mmEnemy
                    : tc.mmOwned,
              rank: (isHostile ? 1e9 : 0) + rPx,
              force: isHostile,
            });
          }
        }
        ctx.stroke();
        ctx.restore();
      }
    }

    const allRoutes = this.showsAllRoutes();
    // Planet Auto-Route lines with directional chevrons
    const reportsById = new Map(view.planet_reports.map((pr) => [pr.id, pr]));
    for (const p of view.owned_planets) {
      const targetId = effectivePlanetRoute(this.gameState, p);
      if (targetId == null || !allRoutes) continue;
      const dest = reportsById.get(targetId);
      if (!dest) continue;
      const a = this.worldToScreen(p.x, p.y);
      const b = this.worldToScreen(dest.x, dest.y);
      ctx.save();
      ctx.strokeStyle = tc.routeStroke;
      ctx.lineWidth = 1.2;
      ctx.setLineDash([3, 5]);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();

      const segLen = Math.hypot(b.x - a.x, b.y - a.y);
      if (segLen >= 26) {
        const ang = Math.atan2(b.y - a.y, b.x - a.x);
        const chevFracs = segLen >= 140 ? [0.36, 0.7] : [0.55];
        const wing = 5.5;
        ctx.setLineDash([]);
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        for (const t of chevFracs) {
          const cx = a.x + (b.x - a.x) * t;
          const cy = a.y + (b.y - a.y) * t;
          ctx.moveTo(cx - wing * Math.cos(ang - 0.52), cy - wing * Math.sin(ang - 0.52));
          ctx.lineTo(cx, cy);
          ctx.lineTo(cx - wing * Math.cos(ang + 0.52), cy - wing * Math.sin(ang + 0.52));
        }
        ctx.stroke();
      }
      ctx.restore();
    }

    const fleetEntries = this.computeFleetScreenEntries();
    const ownedEntryById = new Map();
    const scannedEntryById = new Map();
    for (const entry of fleetEntries) {
      if (entry.isOwned) ownedEntryById.set(entry.fl.id, entry);
      else scannedEntryById.set(entry.fl.id, entry);
    }

    // Waypoint routes for owned fleets
    const ownedFleetIds = new Set(view.owned_fleets.map((f) => f.id));
    const planetCoords = new Set(view.planet_reports.map((pr) => `${Math.round(pr.x)},${Math.round(pr.y)}`));
    const showFriendlyLayer = this.layers?.friendlyFleets !== false;
    const showPatrolLayer = this.layers?.patrolZones !== false;
    for (const fl of view.owned_fleets) {
      const wps = effectiveFleetWaypoints(this.gameState, fl);
      if (!wps.length) continue;
      const selected = this.selection.type === "fleet" && this.selection.id === fl.id;
      if (!showFriendlyLayer && !(this.plotMode && selected)) continue;
      if (!allRoutes && !selected) continue;
      const routeSim = selected ? simulateFleetRouteFuel(this.gameState, fl, wps) : null;
      const ownerEntry = ownedEntryById.get(fl.id) || null;
      ctx.save();
      ctx.lineWidth = selected ? 2 : 1.2;
      ctx.setLineDash([5, 4]);
      let lx = fl.x;
      let ly = fl.y;
      let prevScreen = ownerEntry ? { x: ownerEntry.sx, y: ownerEntry.sy } : this.worldToScreen(fl.x, fl.y);
      wps.forEach((wp, wpIdx) => {
        const legSim = routeSim?.legs?.[wpIdx];
        const gate = legSim?.gate;
        const liveTgt = resolveWaypointTarget(this.gameState, wp);
        const endPt = gate?.destPlanet || liveTgt;
        const isTargetWp = wp.target_fleet_id != null;
        const isOwnTarget = isTargetWp && ownedFleetIds.has(wp.target_fleet_id);
        const tgtEntry = isTargetWp
          ? ownedEntryById.get(wp.target_fleet_id) || scannedEntryById.get(wp.target_fleet_id) || null
          : null;
        const isAllyTarget = Boolean(
          isTargetWp && !isOwnTarget && tgtEntry && isTeammate(this.gameState, tgtEntry.fl.owner)
        );
        const isHostileInt = isTargetWp && !isOwnTarget && !isAllyTarget;
        const zeroNonTargetLeg =
          !isTargetWp && !legSim?.isStargate && Math.hypot(endPt.x - lx, endPt.y - ly) < 0.5;
        const pFrom = prevScreen;
        const pTo = zeroNonTargetLeg
          ? prevScreen
          : tgtEntry
            ? { x: tgtEntry.sx, y: tgtEntry.sy }
            : this.worldToScreen(endPt.x, endPt.y);
        const isDry = Boolean(legSim?.runsDry);
        const gateBad = Boolean(legSim?.isStargate && gate && (!gate.ok || gate.vanishes || gate.anyDesignCrushed));
        if (!zeroNonTargetLeg) {
          ctx.setLineDash(legSim?.isStargate ? [2, 3] : [5, 4]);
          ctx.strokeStyle = selected
            ? isDry || gateBad
              ? tc.pktWarn
              : isHostileInt
                ? tc.danger
                : isOwnTarget || legSim?.isStargate
                  ? tc.accent
                  : tc.focus
            : isHostileInt
              ? tc.danger
              : isOwnTarget
                ? tc.accent
                : tc.wpNormal;
          if (!selected && (isHostileInt || isOwnTarget)) {
            ctx.globalAlpha = isHostileInt ? 0.58 : 0.45;
          }
          ctx.beginPath();
          ctx.moveTo(pFrom.x, pFrom.y);
          ctx.lineTo(pTo.x, pTo.y);
          ctx.stroke();
          ctx.globalAlpha = 1;
        }
        lx = endPt.x;
        ly = endPt.y;
        prevScreen = pTo;
      });
      ctx.setLineDash([]);

      let prevX = fl.x;
      let prevY = fl.y;
      let cumYrs = 0;
      wps.forEach((wp, wpIdx) => {
        const legSim = routeSim?.legs?.[wpIdx];
        const gate = legSim?.gate;
        const liveTgt = resolveWaypointTarget(this.gameState, wp);
        const endPt = gate?.destPlanet || liveTgt;
        const isTargetWp = wp.target_fleet_id != null;
        const isOwnTarget = isTargetWp && ownedFleetIds.has(wp.target_fleet_id);
        const tgtEntry = isTargetWp
          ? ownedEntryById.get(wp.target_fleet_id) || scannedEntryById.get(wp.target_fleet_id) || null
          : null;
        const isAllyTarget = Boolean(
          isTargetWp && !isOwnTarget && tgtEntry && isTeammate(this.gameState, tgtEntry.fl.owner)
        );
        const isHostileInt = isTargetWp && !isOwnTarget && !isAllyTarget;
        const isPatrolInt = isHostileInt && isPatrolWaypoint(wps[wpIdx + 1]);
        const legDist = legSim?.legDist ?? Math.hypot(endPt.x - prevX, endPt.y - prevY);
        const pt = tgtEntry ? { x: tgtEntry.sx, y: tgtEntry.sy } : this.worldToScreen(endPt.x, endPt.y);
        const w = Math.max(1, wp.warp || 5);
        const legYrs = legSim?.etaYr ?? (legDist > 0.5 ? Math.ceil(Math.max(0, legDist - 0.05) / Math.max(1, w * w)) : 0);
        const legFuel = selected ? (legSim?.legFuel ?? estimateLegFuel(this.gameState, fl, legDist, w)) : 0;
        const isDry = Boolean(legSim?.runsDry);
        const gateBad = Boolean(legSim?.isStargate && gate && (!gate.ok || gate.vanishes || gate.anyDesignCrushed));
        cumYrs = legSim?.cumEtaYr ?? (cumYrs + legYrs);
        prevX = endPt.x;
        prevY = endPt.y;

        if (!(tgtEntry && isTargetWp) && (legDist >= 0.5 || legSim?.isStargate)) {
          ctx.fillStyle = selected
            ? isDry || gateBad
              ? tc.pktWarn
              : isHostileInt
                ? tc.danger
                : isOwnTarget || legSim?.isStargate
                  ? tc.accent
                  : tc.focus
            : isHostileInt
              ? tc.danger
              : isOwnTarget
                ? tc.accent
                : tc.wpDotNormal;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, 3, 0, Math.PI * 2);
          ctx.fill();
        }

        if (isTargetWp && tgtEntry) {
          if (selected) {
            ctx.save();
            ctx.strokeStyle = isHostileInt ? tc.danger : tc.accent;
            ctx.lineWidth = 1.8;
            ctx.setLineDash([4, 3]);
            ctx.beginPath();
            ctx.arc(tgtEntry.sx, tgtEntry.sy, 12, 0, Math.PI * 2);
            ctx.stroke();
            ctx.setLineDash([]);
            ctx.beginPath();
            ctx.moveTo(tgtEntry.sx, tgtEntry.sy - 15);
            ctx.lineTo(tgtEntry.sx, tgtEntry.sy - 9);
            ctx.moveTo(tgtEntry.sx, tgtEntry.sy + 9);
            ctx.lineTo(tgtEntry.sx, tgtEntry.sy + 15);
            ctx.moveTo(tgtEntry.sx - 15, tgtEntry.sy);
            ctx.lineTo(tgtEntry.sx - 9, tgtEntry.sy);
            ctx.moveTo(tgtEntry.sx + 9, tgtEntry.sy);
            ctx.lineTo(tgtEntry.sx + 15, tgtEntry.sy);
            ctx.stroke();
            ctx.restore();
          } else if (isHostileInt) {
            ctx.save();
            ctx.strokeStyle = tc.danger;
            ctx.globalAlpha = 0.58;
            ctx.lineWidth = 1.2;
            ctx.setLineDash([3, 3]);
            ctx.beginPath();
            ctx.arc(tgtEntry.sx, tgtEntry.sy, 9.5, 0, Math.PI * 2);
            ctx.stroke();
            ctx.restore();
          }
        }

        if (isPatrolWaypoint(wp) && (showPatrolLayer || selected)) {
          const pat = wp.task.Patrol;
          const radWorld = Math.max(0, Number(pat.radius) || 50);
          const radPx = radWorld * this.scale;
          if (radPx >= 2 && inView(wp.x, wp.y, radWorld + 10)) {
            const patCenter = this.worldToScreen(wp.x, wp.y);
            ctx.save();
            ctx.beginPath();
            ctx.arc(patCenter.x, patCenter.y, radPx, 0, Math.PI * 2);
            if (selected) {
              ctx.fillStyle = tc.focus;
              ctx.globalAlpha = 0.045;
              ctx.fill();
              ctx.strokeStyle = tc.focus;
              ctx.globalAlpha = 0.65;
              ctx.lineWidth = 1.4;
              ctx.setLineDash([6, 4]);
              ctx.stroke();
              ctx.setLineDash([]);
              const patLabel = `Patrol ${Math.round(radWorld)} ly • W${pat.warp || wp.warp || 6}`;
              ctx.font = `bold ${this.fontPx(11.5)}px monospace`;
              ctx.textAlign = "center";
              ctx.globalAlpha = 0.9;
              ctx.strokeStyle = tc.textStroke;
              ctx.lineWidth = 3;
              ctx.strokeText(patLabel, patCenter.x, patCenter.y - radPx - 5);
              ctx.fillStyle = tc.focus;
              ctx.fillText(patLabel, patCenter.x, patCenter.y - radPx - 5);
              ctx.textAlign = "left";
            } else {
              ctx.strokeStyle = tc.wpNormal;
              ctx.globalAlpha = 0.28;
              ctx.lineWidth = 1;
              ctx.setLineDash([4, 6]);
              ctx.stroke();
            }
            ctx.restore();
          }
        }
        if (selected && (legDist >= 0.5 || wp.target_fleet_id != null || legSim?.isStargate)) {
          ctx.font = `bold ${this.fontPx(12.5)}px monospace`;
          const targetKindLabel = isPatrolInt ? "PATROL INT" : isOwnTarget ? "RDV" : "INT";
          const etaTxt = wp.target_fleet_id
            ? `${targetKindLabel} #${wp.target_fleet_id} • ${cumYrs}yr (${legFuel}mg${isDry ? " DRY!" : ""})`
            : legSim?.isStargate
              ? `Gate • ${cumYrs}yr (0mg${gateBad ? " ERR!" : ""})`
              : `W${wp.warp} • ${cumYrs}yr (${legFuel}mg${isDry ? " DRY!" : ""})`;
          const atPlanet =
            wp.planet_id != null ||
            Boolean(gate?.destPlanet) ||
            planetCoords.has(`${Math.round(endPt.x)},${Math.round(endPt.y)}`);
          const txtW = ctx.measureText(etaTxt).width;
          const rawLx = tgtEntry ? pt.x + 14 : pt.x + 6;
          const lx = Math.max(8, Math.min(rect.width - txtW - 8, rawLx));
          const ly = tgtEntry
            ? Number(tgtEntry.fl?.heading_dy || 0) <= 0
              ? pt.y + 20
              : pt.y - 12
            : atPlanet
              ? pt.y + 18
              : pt.y - 6;
          ctx.strokeStyle = tc.textStroke;
          ctx.lineWidth = 3;
          ctx.lineJoin = "round";
          ctx.strokeText(etaTxt, lx, ly);
          ctx.fillStyle =
            isDry || gateBad
              ? tc.pktWarn
              : isHostileInt
                ? tc.danger
                : isAllyTarget
                  ? tc.mmAlly
                  : isOwnTarget
                    ? tc.accent
                    : tc.focus;
          ctx.fillText(etaTxt, lx, ly);
        }
      });
      ctx.restore();
    }

    // In Omniscient spectator mode, draw plotted waypoints for the currently inspected fleet
    if (this.gameState?.spectator_omniscient && this.gameState.omniscient?.fleets) {
      const targetFid =
        this.inspectedScannedFleetId ??
        (this.selection.type === "fleet" ? this.selection.id : null);
      const omniFleet =
        targetFid != null
          ? this.gameState.omniscient.fleets.find((f) => f.id === targetFid)
          : null;
      if (omniFleet && Array.isArray(omniFleet.waypoints) && omniFleet.waypoints.length > 0) {
        const startEntry = scannedEntryById.get(omniFleet.id);
        let prevScreen = startEntry
          ? { x: startEntry.sx, y: startEntry.sy }
          : this.worldToScreen(omniFleet.x, omniFleet.y);
        const col = empireColor(omniFleet.owner, theme);
        ctx.save();
        ctx.strokeStyle = col;
        ctx.lineWidth = 2;
        ctx.setLineDash([5, 4]);
        for (const wp of omniFleet.waypoints) {
          let ex = wp.x;
          let ey = wp.y;
          if (wp.target_fleet_id != null) {
            const tgt = scannedEntryById.get(wp.target_fleet_id);
            if (tgt) {
              ex = tgt.fl.x;
              ey = tgt.fl.y;
            }
          }
          const pt = this.worldToScreen(ex, ey);
          ctx.beginPath();
          ctx.moveTo(prevScreen.x, prevScreen.y);
          ctx.lineTo(pt.x, pt.y);
          ctx.stroke();
          ctx.setLineDash([]);
          ctx.fillStyle = col;
          ctx.beginPath();
          ctx.arc(pt.x, pt.y, 3.2, 0, Math.PI * 2);
          ctx.fill();
          ctx.setLineDash([5, 4]);
          prevScreen = pt;
        }
        ctx.restore();
      }
    }

    // Planets (frustum-culled + zoom LOD on dense sectors)
    const ownedMap = new Map(view.owned_planets.map((p) => [p.id, p]));
    const denseMap = view.planet_reports.length > 80;
    const padWorld = Math.max(25, 36 / Math.max(0.12, this.scale));
    const placedPlanetLabels = [];
    // Phones: collected while drawing, then placed together once every marker is known
    const labelRequests = [];
    const labelObstacles = [];
    const markScale = (this.compact ? (this.scale < 0.8 ? 1.25 : 1.5) : 1) * this.iconSize;
    const isMassOverlay = this.overlayMode === "fleet_mass";
    const isPopOverlay = this.overlayMode === "pop";
    let maxPop = 50_000;
    if (isPopOverlay) {
      for (const op of view.owned_planets) {
        if ((op.population || 0) > maxPop) maxPop = op.population;
      }
      for (const rep of view.planet_reports) {
        const ep = rep.intel?.estimated_pop || 0;
        if (ep > maxPop) maxPop = ep;
      }
    }
    for (const pr of view.planet_reports) {
      if (!inView(pr.x, pr.y, padWorld)) continue;
      const sp = this.worldToScreen(pr.x, pr.y);
      const intel = pr.intel;
      const owned = ownedMap.get(pr.id);
      const isAllyPlanet = Boolean(
        !this.gameState?.spectator_omniscient &&
          !owned &&
          intel?.owner &&
          isTeammate(this.gameState, intel.owner)
      );
      const popVal = owned ? owned.population : intel?.estimated_pop;
      const isSelectedPlanet = this.selection.type === "planet" && this.selection.id === pr.id;
      let color = !owned && !intel && denseMap && this.scale < 0.7 ? tc.planetDense : tc.planetDefault;
      let radius = !owned && !intel ? (this.scale < 0.55 ? 2.2 : this.scale < 0.85 ? 3.2 : 4.5) : 5.0;
      let habVis = null;
      let centerDotColor = null;

      ctx.save();
      if (isMassOverlay && !isSelectedPlanet) {
        ctx.globalAlpha = 0.48;
      } else if (isPopOverlay && !popVal && !isSelectedPlanet) {
        ctx.globalAlpha = 0.36;
      }

      const popR = isPopOverlay && popVal > 0
        ? computeNormalizedBubbleRadius(popVal, maxPop, { minR: 7, maxR: 26 })
        : 0;
      if (popR > 0) {
        const popColor = owned
          ? empireColor(humanId, theme)
          : intel?.owner
            ? empireColor(intel.owner, theme)
            : tc.popLabel;
        drawNormalizedBubbleRing(ctx, sp.x, sp.y, popR, popColor, popVal / maxPop >= 0.35);
      }

      if (this.overlayMode === "hab") {
        if (pr.hab_now != null) {
          habVis = planetHabVisual(pr.hab_now, true, pr.hab_after_terraform, theme);
          color = habVis.color;
          radius = habVis.radius;
          if (owned) centerDotColor = empireColor(humanId, theme);
          else if (intel?.owner) centerDotColor = empireColor(intel.owner, theme);
        } else if (intel) {
          color = tc.planetSurveyed;
          radius = 4.5;
        }
      } else if (owned) {
        color = empireColor(humanId, theme);
        radius = 6.5;
      } else if (isAllyPlanet) {
        color = tc.mmAlly;
        radius = 6.0;
      } else if (intel?.owner) {
        color = empireColor(intel.owner, theme);
        radius = 5.8;
      } else if (intel && pr.hab_now != null) {
        habVis = planetHabVisual(pr.hab_now, false, pr.hab_after_terraform, theme);
        color = habVis.color;
        radius = habVis.radius;
      } else if (intel) {
        color = tc.planetSurveyed;
        radius = 4.6;
      }

      radius *= markScale;

      if (this.selection.type === "planet" && this.selection.id === pr.id) {
        ctx.strokeStyle = tc.focus;
        ctx.lineWidth = 2 * markScale;
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, radius + 5, 0, Math.PI * 2);
        ctx.stroke();
      }

      if (habVis?.glow) {
        ctx.fillStyle = habVis.glow;
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, radius + 3.5, 0, Math.PI * 2);
        ctx.fill();
      }

      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.arc(sp.x, sp.y, radius, 0, Math.PI * 2);
      ctx.fill();

      if (habVis?.rim) {
        ctx.strokeStyle = habVis.rim;
        ctx.lineWidth = 1.3;
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, radius, 0, Math.PI * 2);
        ctx.stroke();
      }

      if (centerDotColor) {
        ctx.fillStyle = centerDotColor;
        ctx.strokeStyle = tc.textStroke;
        ctx.lineWidth = 1.2;
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, 3.2 * markScale, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
      }

      // Starbase halo ring
      if (owned?.starbase || intel?.has_starbase) {
        ctx.strokeStyle = tc.focus;
        ctx.lineWidth = 1.6;
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, radius + 2.5, 0, Math.PI * 2);
        ctx.stroke();
      }

      const showPlanetLabel =
        owned ||
        (intel && intel.owner) ||
        (this.selection.type === "planet" && this.selection.id === pr.id) ||
        (this.hoverItem?.kind === "planet" && this.hoverItem.item?.id === pr.id) ||
        (denseMap ? this.scale >= 0.78 : this.scale >= 1.1);
      if (this.compact) {
        const marked = owned || intel?.owner || isSelectedPlanet;
        if (marked) {
          labelObstacles.push({ x: sp.x - radius, y: sp.y - radius, w: radius * 2, h: radius * 2 });
        }
        const valueTxt =
          this.overlayMode === "hab" && pr.hab_now != null
            ? `${pr.hab_now}%`
            : isPopOverlay && popVal
              ? formatCompactPop(popVal)
              : "";
        const isValueView = this.overlayMode === "hab" || isPopOverlay;
        if (isSelectedPlanet || (isValueView ? valueTxt : !isMassOverlay)) {
          labelRequests.push({
            text: isValueView && !isSelectedPlanet ? valueTxt : [pr.name, valueTxt].filter(Boolean).join(" "),
            x: sp.x,
            y: sp.y,
            r: Math.max(radius, popR),
            rank:
              this.overlayMode === "hab" && !isSelectedPlanet
                ? pr.hab_now
                : planetLabelRank({ owned, intel, hab: pr.hab_now, selected: isSelectedPlanet }),
            force: isSelectedPlanet,
            color: owned ? tc.labelOwned : isAllyPlanet ? tc.mmAlly : intel?.owner ? empireColor(intel.owner, theme) : tc.labelOther,
          });
        }
      } else if (showPlanetLabel) {
        const labelTxt = isAllyPlanet ? `${pr.name} [Ally]` : pr.name;
        ctx.font = owned || isAllyPlanet ? `600 ${this.fontPx(13)}px sans-serif` : `${this.fontPx(12.5)}px sans-serif`;
        const labelW = ctx.measureText(labelTxt).width;
        const labelH = 14;
        const clampX = (rawX) => Math.max(8, Math.min(Math.max(8, rect.width - labelW - 8), rawX));
        const clampY = (rawY) => Math.max(18, Math.min(Math.max(18, rect.height - 10), rawY));
        const rightRaw = sp.x + radius + 5;
        const leftRaw = sp.x - radius - 5 - labelW;
        const rightFits = rightRaw + labelW <= rect.width - 8;
        const leftFits = leftRaw >= 8;
        const primaryX = rightFits || !leftFits ? rightRaw : leftRaw;
        const secondaryX = rightFits ? leftRaw : rightRaw;
        const candidates = [
          { x: clampX(primaryX), y: clampY(sp.y + 4) },
          { x: clampX(secondaryX), y: clampY(sp.y + 4) },
          { x: clampX(sp.x - labelW / 2), y: clampY(sp.y - radius - 5) },
          { x: clampX(sp.x - labelW / 2), y: clampY(sp.y + radius + 14) },
        ];
        const overlapsPlaced = (cand) => {
          const top = cand.y - labelH + 2;
          return placedPlanetLabels.some(
            (b) =>
              cand.x - 2 < b.x + b.w &&
              cand.x + labelW + 2 > b.x &&
              top - 2 < b.y + b.h &&
              top + labelH + 2 > b.y
          );
        };
        const chosen = candidates.find((c) => !overlapsPlaced(c)) || candidates[0];
        const lx = chosen.x;
        const ly = chosen.y;
        placedPlanetLabels.push({ x: lx, y: ly - labelH + 2, w: labelW, h: labelH });
        ctx.strokeStyle = tc.textStroke;
        ctx.lineWidth = 3;
        ctx.lineJoin = "round";
        ctx.strokeText(labelTxt, lx, ly);
        ctx.fillStyle = owned ? tc.labelOwned : isAllyPlanet ? tc.mmAlly : tc.labelOther;
        ctx.fillText(labelTxt, lx, ly);
      }

      // Data overlay visuals (Concentrations / Surface / Habitability / Population)
      if (this.overlayMode === "conc" || this.overlayMode === "surface") {
        const mins =
          this.overlayMode === "conc"
            ? owned?.concentrations || intel?.concentrations
            : owned?.surface || intel?.surface;
        if (mins) {
          const maxRef = this.overlayMode === "conc" ? 100 : 300;
          const colors = tc.minerals;
          const vals = [mins.ironium, mins.boranium, mins.germanium];
          vals.forEach((v, bi) => {
            const h = Math.max(1, Math.min(16, (v / maxRef) * 16));
            ctx.fillStyle = colors[bi];
            ctx.fillRect(sp.x - 6 + bi * 5, sp.y + radius + 3, 3.5, h);
          });
        }
      } else if (!this.compact && this.overlayMode === "hab" && pr.hab_now != null) {
        const hVal = pr.hab_now;
        const vis = planetHabVisual(hVal, true, pr.hab_after_terraform, theme);
        const ht = `${hVal}%`;
        ctx.save();
        ctx.font = `bold ${this.fontPx(11.5)}px monospace`;
        ctx.strokeStyle = tc.textStroke;
        ctx.lineWidth = 3;
        ctx.fillStyle = vis.rim || vis.color;
        if (this.scale < 1.1) {
          ctx.textAlign = "center";
          ctx.strokeText(ht, sp.x, sp.y + radius + 12);
          ctx.fillText(ht, sp.x, sp.y + radius + 12);
        } else {
          ctx.strokeText(ht, sp.x + radius + 5, sp.y + 18);
          ctx.fillText(ht, sp.x + radius + 5, sp.y + 18);
        }
        ctx.restore();
      } else if (!this.compact && isPopOverlay) {
        if (popVal) {
          const pt = formatCompactPop(popVal);
          const lblX = sp.x + Math.max(radius, popR) + 5;
          const lblY = showPlanetLabel ? sp.y + 18 : sp.y + 4;
          ctx.font = `bold ${this.fontPx(12)}px monospace`;
          ctx.strokeStyle = tc.textStroke;
          ctx.lineWidth = 3;
          ctx.strokeText(pt, lblX, lblY);
          ctx.fillStyle = tc.popLabel;
          ctx.fillText(pt, lblX, lblY);
        }
      }
      ctx.restore();
    }

    const maxFleetMass = isMassOverlay
      ? Math.max(500, ...fleetEntries.map((e) => e.mass || 0))
      : 0;

    // Scanned enemy velocity vectors (heading + projected 1-yr warp reach)
    for (const { fl, isOwned, sx: ox, sy: oy, lead } of fleetEntries) {
      if (isOwned || !(fl.warp > 0) || lead === false) continue;
      const hdx = Number(fl.heading_dx || 0);
      const hdy = Number(fl.heading_dy || 0);
      const hlen = Math.hypot(hdx, hdy);
      if (!Number.isFinite(hlen) || hlen < 0.01) continue;
      const ux = hdx / hlen;
      const uy = hdy / hlen;
      const projLy = fl.warp * fl.warp;
      const pxLen = Math.max(12, projLy * this.scale);
      const tx = ox + ux * pxLen;
      const ty = oy + uy * pxLen;
      const minX = Math.min(ox, tx);
      const maxX = Math.max(ox, tx);
      const minY = Math.min(oy, ty);
      const maxY = Math.max(oy, ty);
      if (maxX < -30 || minX > rect.width + 30 || maxY < -30 || minY > rect.height + 30) continue;

      const empCol =
        !this.gameState?.spectator_omniscient &&
        !isOwned &&
        isTeammate(this.gameState, fl.owner)
          ? tc.mmAlly
          : empireColor(fl.owner, theme);
      const isFocus =
        (this.hoverItem?.kind === "scanned_fleet" && this.hoverItem.item?.id === fl.id) ||
        this.inspectedScannedFleetId === fl.id;

      ctx.save();
      ctx.strokeStyle = empCol;
      ctx.lineWidth = isFocus ? 2.2 : 1.6;
      ctx.lineCap = "round";
      ctx.globalAlpha = isFocus ? 0.96 : 0.80;
      ctx.beginPath();
      ctx.moveTo(ox, oy);
      ctx.lineTo(tx, ty);
      const headLen = 6.5;
      const ang = Math.atan2(uy, ux);
      ctx.moveTo(tx, ty);
      ctx.lineTo(tx - headLen * Math.cos(ang - 0.52), ty - headLen * Math.sin(ang - 0.52));
      ctx.moveTo(tx, ty);
      ctx.lineTo(tx - headLen * Math.cos(ang + 0.52), ty - headLen * Math.sin(ang + 0.52));
      ctx.stroke();

      if ((this.compact ? this.zoomLevel(rect) >= 2.4 : this.scale >= 0.55) || isFocus) {
        const motion = formatScannedFleetMotion(fl);
        const vecTxt = isFocus ? motion.shortText : `W${fl.warp}`;
        ctx.font = `bold ${this.fontPx(11.5)}px monospace`;
        const lx = tx + ux * 7 + (ux < -0.35 ? -20 : 2);
        const ly = ty + uy * 7 + 4;
        ctx.globalAlpha = 0.96;
        ctx.strokeStyle = tc.textStroke;
        ctx.lineWidth = 3;
        ctx.lineJoin = "round";
        if (this.compact) {
          const px = this.fontPx(11.5);
          labelObstacles.push({ x: lx, y: ly - px, w: ctx.measureText(vecTxt).width, h: px * 1.2 });
        }
        ctx.strokeText(vecTxt, lx, ly);
        ctx.fillStyle = empCol;
        ctx.fillText(vecTxt, lx, ly);
      }
      ctx.restore();
    }

    // Owned & Scanned Fleets using the exact same screen positions as findHit()
    const visibleEntries = this.compact ? fleetEntries.filter((e) => e.lead) : fleetEntries;
    const drawFleetEntries = isMassOverlay
      ? [...visibleEntries].sort((a, b) => a.mass - b.mass || (a.fl.id ?? 0) - (b.fl.id ?? 0))
      : visibleEntries;

    // Throttle & de-overlap Fleet Mass labels in dense mid/late-game maps (heaviest & focused stacks win)
    const massLabelKeys = new Set();
    if (isMassOverlay && drawFleetEntries.length > 0) {
      const nFleets = drawFleetEntries.length;
      const minRatio =
        nFleets > 120
          ? this.scale >= 1.8
            ? 0.10
            : 0.28
          : nFleets > 50
            ? this.scale >= 1.5
              ? 0.10
              : 0.20
            : this.scale >= 0.95
              ? 0.0
              : 0.12;
      const occupiedBoxes = [];
      if (this.scale < 1.25) {
        for (const pr of view.planet_reports || []) {
          const sp = this.worldToScreen(pr.x, pr.y);
          if (sp.x < -30 || sp.x > rect.width + 30 || sp.y < -30 || sp.y > rect.height + 30) continue;
          const ownOrFocus =
            ownedMap.has(pr.id) ||
            (pr.intel && pr.intel.owner) ||
            (this.selection.type === "planet" && this.selection.id === pr.id);
          if (ownOrFocus) {
            occupiedBoxes.push({ x1: sp.x + 6, y1: sp.y - 9, x2: sp.x + 76, y2: sp.y + 7 });
          }
        }
      }
      const keyForEntry = (e) => `${e.isOwned ? "o" : "s"}:${e.fl.id}`;
      const isFocusEntry = (e) =>
        (e.isOwned && this.selection.type === "fleet" && this.selection.id === e.fl.id) ||
        (!e.isOwned && this.inspectedScannedFleetId === e.fl.id) ||
        (e.isOwned && this.hoverItem?.kind === "owned_fleet" && this.hoverItem.item?.id === e.fl.id) ||
        (!e.isOwned && this.hoverItem?.kind === "scanned_fleet" && this.hoverItem.item?.id === e.fl.id);
      const tryPlaceMassLabel = (entry, force) => {
        const mass = entry.mass || 0;
        if (mass <= 0) return;
        const ratio = maxFleetMass > 0 ? mass / maxFleetMass : 0;
        if (!force && ratio < minRatio) return;
        const bubbleR =
          (ratio >= 0.05 || force) && mass > 0
            ? computeNormalizedBubbleRadius(mass, maxFleetMass, { minR: 7, maxR: 30 })
            : 0;
        const lx = entry.sx + Math.max(7, bubbleR + 4);
        const ly = entry.sy + 4;
        const box = { x1: lx - 2, y1: ly - 10, x2: lx + 50, y2: ly + 3 };
        if (
          !force &&
          occupiedBoxes.some(
            (b) => !(box.x2 < b.x1 || box.x1 > b.x2 || box.y2 < b.y1 || box.y1 > b.y2)
          )
        ) {
          return;
        }
        occupiedBoxes.push(box);
        massLabelKeys.add(keyForEntry(entry));
      };
      for (let i = drawFleetEntries.length - 1; i >= 0; i--) {
        if (isFocusEntry(drawFleetEntries[i])) tryPlaceMassLabel(drawFleetEntries[i], true);
      }
      for (let i = drawFleetEntries.length - 1; i >= 0; i--) {
        const entry = drawFleetEntries[i];
        if (!massLabelKeys.has(keyForEntry(entry))) tryPlaceMassLabel(entry, false);
      }
    }

    for (const { fl, isOwned, sx: ox, sy: oy, mass, count = 1, members = [fl] } of drawFleetEntries) {
      if (ox < -32 || ox > rect.width + 32 || oy < -32 || oy > rect.height + 32) continue;
      const selected = isOwned && this.selection.type === "fleet" && this.selection.id === fl.id;
      const scannedSelected = !isOwned && this.inspectedScannedFleetId === fl.id;
      const hovered =
        (isOwned && this.hoverItem?.kind === "owned_fleet" && this.hoverItem.item?.id === fl.id) ||
        (!isOwned && this.hoverItem?.kind === "scanned_fleet" && this.hoverItem.item?.id === fl.id);
      const isFocus = selected || scannedSelected || hovered;
      const isAllyFleet =
        !this.gameState?.spectator_omniscient &&
        !isOwned &&
        isTeammate(this.gameState, fl.owner);
      const empCol = isAllyFleet ? tc.mmAlly : empireColor(fl.owner, theme);
      const ratio = isMassOverlay && maxFleetMass > 0 ? mass / maxFleetMass : 0;
      const bubbleR =
        isMassOverlay && (ratio >= 0.05 || isFocus) && mass > 0
          ? computeNormalizedBubbleRadius(mass, maxFleetMass, { minR: 7, maxR: 30 })
          : 0;

      ctx.save();
      if (isMassOverlay && ratio < 0.05 && !isFocus) {
        ctx.globalAlpha = 0.30;
      }
      if (bubbleR > 0) {
        drawNormalizedBubbleRing(ctx, ox, oy, bubbleR, empCol, ratio >= 0.35);
      }
      if (selected) {
        ctx.strokeStyle = tc.focus;
        ctx.lineWidth = 1.8;
        ctx.beginPath();
        ctx.arc(ox, oy, Math.max(9 * markScale, bubbleR + 2), 0, Math.PI * 2);
        ctx.stroke();
      } else if (scannedSelected) {
        ctx.strokeStyle = tc.focus;
        ctx.lineWidth = 1.6;
        ctx.setLineDash([3, 3]);
        ctx.beginPath();
        ctx.arc(ox, oy, Math.max(9 * markScale, bubbleR + 2), 0, Math.PI * 2);
        ctx.stroke();
        ctx.setLineDash([]);
      }
      const showIdleMarker =
        isOwned &&
        !this.gameState?.spectator_omniscient &&
        this.layers?.idleFleets !== false &&
        members.some((m) => isFleetIdle(this.gameState, m));
      traceShipIcon(ctx, this.shipTypeOf(members), ox, oy, 6 * markScale);
      if (showIdleMarker) {
        ctx.fillStyle = tc.spaceBg;
        ctx.fill();
        ctx.lineJoin = "round";
        ctx.strokeStyle = tc.fleetOutline;
        ctx.lineWidth = 3.2;
        ctx.stroke();
        ctx.strokeStyle = empCol;
        ctx.lineWidth = 1.8;
        ctx.stroke();
        ctx.beginPath();
        ctx.arc(ox + 4.5 * markScale, oy - 4.5 * markScale, 2.2 * markScale, 0, Math.PI * 2);
        ctx.fillStyle = tc.idlePip;
        ctx.fill();
        ctx.strokeStyle = tc.fleetOutline;
        ctx.lineWidth = 1;
        ctx.stroke();
      } else {
        ctx.fillStyle = empCol;
        ctx.fill();
        ctx.strokeStyle = tc.fleetOutline;
        ctx.lineWidth = 1;
        ctx.stroke();
      }
      if (this.compact) {
        const half = 7 * markScale;
        let w = half * 2;
        if (count > 1 && !isMassOverlay) {
          ctx.font = `bold ${this.fontPx(12)}px sans-serif`;
          ctx.strokeStyle = tc.textStroke;
          ctx.lineWidth = 3.5;
          ctx.lineJoin = "round";
          ctx.strokeText(String(count), ox + half + 2, oy + 4);
          ctx.fillStyle = empCol;
          ctx.fillText(String(count), ox + half + 2, oy + 4);
          w += ctx.measureText(String(count)).width + 2;
        }
        labelObstacles.push({ x: ox - half, y: oy - half, w, h: half * 2 });
      }
      if (isMassOverlay && massLabelKeys.has(`${isOwned ? "o" : "s"}:${fl.id}`)) {
        const massLabel = formatCompactMass(mass);
        const lx = ox + Math.max(7, bubbleR + 4);
        const ly = oy + 4;
        ctx.globalAlpha = ratio >= 0.05 || isFocus ? 0.95 : 0.7;
        ctx.font = `bold ${this.fontPx(ratio >= 0.35 ? 12 : 11)}px monospace`;
        ctx.strokeStyle = tc.textStroke;
        ctx.lineWidth = 3;
        ctx.lineJoin = "round";
        ctx.strokeText(massLabel, lx, ly);
        ctx.fillStyle = empCol;
        ctx.fillText(massLabel, lx, ly);
      }
      ctx.restore();
    }

    // Visible mineral packets + trajectories
    for (const pkt of view.visible_packets || []) {
      const sp = this.worldToScreen(pkt.x, pkt.y);
      const dest = reportsById.get(pkt.dest_planet_id);
      ctx.save();
      if (dest) {
        const dp = this.worldToScreen(dest.x, dest.y);
        ctx.strokeStyle = tc.pktLine;
        ctx.lineWidth = 1;
        ctx.setLineDash([2, 3]);
        ctx.beginPath();
        ctx.moveTo(sp.x, sp.y);
        ctx.lineTo(dp.x, dp.y);
        ctx.stroke();
        ctx.setLineDash([]);
      }
      ctx.fillStyle = pkt.warp > pkt.safe_warp ? tc.pktWarn : tc.pktSafe;
      ctx.beginPath();
      ctx.moveTo(sp.x, sp.y - 5);
      ctx.lineTo(sp.x + 5, sp.y);
      ctx.lineTo(sp.x, sp.y + 5);
      ctx.lineTo(sp.x - 5, sp.y);
      ctx.closePath();
      ctx.fill();
      ctx.strokeStyle = tc.fleetOutline;
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.font = `bold ${this.fontPx(12)}px monospace`;
      ctx.strokeStyle = tc.textStroke;
      ctx.lineWidth = 3;
      if (this.compact) {
        labelRequests.push({ text: `W${pkt.warp}`, x: sp.x, y: sp.y, r: 5, rank: 60_000, color: tc.pktLabel });
      } else {
        ctx.strokeText(`W${pkt.warp}`, sp.x + 7, sp.y + 4);
        ctx.fillStyle = tc.pktLabel;
        ctx.fillText(`W${pkt.warp}`, sp.x + 7, sp.y + 4);
      }
      ctx.restore();
    }

    // Visible deep-space salvage ("scrap") piles
    for (const sal of view.visible_salvage || []) {
      const m = sal.minerals || {};
      const total = (m.ironium || 0) + (m.boranium || 0) + (m.germanium || 0);
      if (total <= 0) continue;
      const sp = this.worldToScreen(sal.x, sal.y);
      ctx.save();
      ctx.strokeStyle = "#d9a441";
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.moveTo(sp.x, sp.y - 5.5);
      ctx.lineTo(sp.x + 5.5, sp.y);
      ctx.lineTo(sp.x, sp.y + 5.5);
      ctx.lineTo(sp.x - 5.5, sp.y);
      ctx.closePath();
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(sp.x - 3, sp.y - 3);
      ctx.lineTo(sp.x + 3, sp.y + 3);
      ctx.moveTo(sp.x + 3, sp.y - 3);
      ctx.lineTo(sp.x - 3, sp.y + 3);
      ctx.stroke();
      ctx.font = `bold ${this.fontPx(11)}px monospace`;
      ctx.strokeStyle = tc.textStroke;
      ctx.lineWidth = 3;
      const lbl = `${total}kT`;
      if (this.compact) {
        labelRequests.push({ text: lbl, x: sp.x, y: sp.y, r: 5, rank: 40_000, color: "#e8be6a" });
      } else {
        ctx.strokeText(lbl, sp.x + 7, sp.y + 4);
        ctx.fillStyle = "#e8be6a";
        ctx.fillText(lbl, sp.x + 7, sp.y + 4);
      }
      ctx.restore();
    }

    // Visible Wormhole endpoints & known traversed links
    const whStabShort = {
      RockSolid: "Rock Solid",
      Stable: "Stable",
      MostlyStable: "Mostly Stable",
      Average: "Average",
      SlightlyVolatile: "Slightly Volatile",
      Volatile: "Volatile",
    };
    const drawnWhLinks = new Set();
    for (const wh of view.visible_wormholes || []) {
      if (wh.dest_x != null && wh.dest_y != null && !drawnWhLinks.has(wh.wormhole_id)) {
        drawnWhLinks.add(wh.wormhole_id);
        const p1 = this.worldToScreen(wh.x, wh.y);
        const p2 = this.worldToScreen(wh.dest_x, wh.dest_y);
        ctx.save();
        ctx.strokeStyle = "rgba(192, 132, 252, 0.55)";
        ctx.lineWidth = 1.6;
        ctx.setLineDash([6, 5]);
        ctx.beginPath();
        ctx.moveTo(p1.x, p1.y);
        ctx.lineTo(p2.x, p2.y);
        ctx.stroke();
        ctx.restore();
      }
      const sp = this.worldToScreen(wh.x, wh.y);
      ctx.save();
      ctx.strokeStyle = wh.stability === "Volatile" ? "#f472b6" : "#c084fc";
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.arc(sp.x, sp.y, 7.5, 0, Math.PI * 2);
      ctx.stroke();
      ctx.strokeStyle = "rgba(216, 180, 254, 0.85)";
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.arc(sp.x, sp.y, 4, 0, Math.PI * 2);
      ctx.stroke();
      ctx.fillStyle = "#e9d5ff";
      ctx.beginPath();
      ctx.arc(sp.x, sp.y, 1.8, 0, Math.PI * 2);
      ctx.fill();
      ctx.font = `bold ${this.fontPx(10.5)}px monospace`;
      ctx.strokeStyle = tc.textStroke;
      ctx.lineWidth = 3;
      const whLbl = `WH (${whStabShort[wh.stability] || wh.stability})`;
      if (this.compact) {
        labelRequests.push({ text: "Wormhole", x: sp.x, y: sp.y, r: 8, rank: 200_000, color: "#d8b4fe" });
      } else {
        ctx.strokeText(whLbl, sp.x + 10, sp.y + 4);
        ctx.fillStyle = "#d8b4fe";
        ctx.fillText(whLbl, sp.x + 10, sp.y + 4);
      }
      ctx.restore();
    }

    // Mystery Traders (globally broadcast course + golden star icon)
    for (const tr of view.mystery_traders || []) {
      const sp = this.worldToScreen(tr.x, tr.y);
      const dp = this.worldToScreen(tr.dest_x, tr.dest_y);
      ctx.save();
      ctx.strokeStyle = "rgba(250, 204, 21, 0.45)";
      ctx.lineWidth = 1.5;
      ctx.setLineDash([5, 5]);
      ctx.beginPath();
      ctx.moveTo(sp.x, sp.y);
      ctx.lineTo(dp.x, dp.y);
      ctx.stroke();
      ctx.setLineDash([]);
      // Next-turn projected position tick
      const tdx = tr.dest_x - tr.x;
      const tdy = tr.dest_y - tr.y;
      const tdist = Math.hypot(tdx, tdy);
      const step = Math.pow(tr.warp || 7, 2);
      if (tdist > 0.5) {
        const nx = tdist <= step ? tr.dest_x : tr.x + (tdx / tdist) * step;
        const ny = tdist <= step ? tr.dest_y : tr.y + (tdy / tdist) * step;
        const np = this.worldToScreen(nx, ny);
        ctx.strokeStyle = "#fde047";
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.arc(np.x, np.y, 3.2, 0, Math.PI * 2);
        ctx.stroke();
      }
      // Trader icon
      ctx.fillStyle = "#facc15";
      ctx.strokeStyle = "#fef9c3";
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.moveTo(sp.x, sp.y - 8);
      ctx.lineTo(sp.x + 8, sp.y);
      ctx.lineTo(sp.x, sp.y + 8);
      ctx.lineTo(sp.x - 8, sp.y);
      ctx.closePath();
      ctx.fill();
      ctx.stroke();
      ctx.font = `bold ${this.fontPx(11)}px monospace`;
      ctx.strokeStyle = tc.textStroke;
      ctx.lineWidth = 3;
      const trLbl = `Mystery Trader W${tr.warp} (≥${tr.min_minerals}kT)`;
      if (this.compact) {
        labelRequests.push({ text: "Trader", x: sp.x, y: sp.y, r: 8, rank: 1e10, color: "#fde047" });
      } else {
        ctx.strokeText(trLbl, sp.x + 11, sp.y + 4);
        ctx.fillStyle = "#fde047";
        ctx.fillText(trLbl, sp.x + 11, sp.y + 4);
      }
      ctx.restore();
    }

    if (this.compact) {
      this.drawRimCaptions(rimCaptions, labelObstacles, rect, tc);
      this.drawPlacedLabels(labelRequests, labelObstacles, rect, tc);
    }

    // Plot-mode snap target reticle
    if (this.plotMode && this.selection.type === "fleet" && this.plotHoverTarget) {
      const tgt = this.plotHoverTarget;
      const isHostileTgt =
        tgt.kind === "scanned_fleet" && !isTeammate(this.gameState, tgt.item?.owner);
      ctx.save();
      ctx.strokeStyle = isHostileTgt ? tc.danger : tc.accent;
      ctx.lineWidth = 2;
      ctx.setLineDash([4, 3]);
      ctx.beginPath();
      ctx.arc(tgt.sx, tgt.sy, 14, 0, Math.PI * 2);
      ctx.stroke();
      ctx.restore();
    }

    // Distance Ruler overlay
    if (this.rulerMode && this.rulerStart && this.rulerEnd) {
      const a = this.worldToScreen(this.rulerStart.x, this.rulerStart.y);
      const b = this.worldToScreen(this.rulerEnd.x, this.rulerEnd.y);
      const dist = Math.hypot(this.rulerEnd.x - this.rulerStart.x, this.rulerEnd.y - this.rulerStart.y);
      ctx.save();
      ctx.strokeStyle = tc.rulerStroke;
      ctx.lineWidth = 1.8;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.stroke();
      ctx.setLineDash([]);
      const effDist = dist >= 0.5 ? Math.max(0, dist - 0.05) : 0;
      const label = `${dist.toFixed(1)} ly (W5:${Math.ceil(effDist / 25)}yr W7:${Math.ceil(effDist / 49)}yr W9:${Math.ceil(effDist / 81)}yr)`;
      ctx.font = `bold ${this.fontPx(12.5)}px monospace`;
      const tw = ctx.measureText(label).width + 12;
      const th = 20;
      const boxX = Math.max(8, Math.min(rect.width - tw - 8, (a.x + b.x) / 2 - tw / 2));
      const boxY = Math.max(54, Math.min(rect.height - 46, (a.y + b.y) / 2 - 22));
      ctx.fillStyle = tc.rulerBoxBg;
      ctx.fillRect(boxX, boxY, tw, th);
      ctx.strokeStyle = tc.rulerBoxBorder;
      ctx.lineWidth = 1;
      ctx.strokeRect(boxX, boxY, tw, th);
      ctx.fillStyle = tc.rulerText;
      ctx.fillText(label, boxX + 6, boxY + 14);
      ctx.restore();
    }

    this.renderMinimap();
  }

  /** Names scanner ranges and the most important minefields; adds the captions to `obstacles`. */
  drawRimCaptions(captions, obstacles, rect, tc) {
    const ctx = this.ctx;
    const fontPx = this.fontPx(11.5);
    const h = Math.round(fontPx * 1.25);
    const area = this.clearArea(rect);
    const bounds = { x1: area.x1 + 4, y1: area.y1 + 2, x2: area.x2 - 4, y2: area.y2 - 2 };
    const mines = captions.filter((c) => c.rank != null).sort((a, b) => b.rank - a.rank);
    const ranges = captions.filter((c) => c.rank == null);
    ctx.save();
    ctx.font = `italic 600 ${fontPx}px sans-serif`;
    ctx.textAlign = "center";
    ctx.strokeStyle = tc.textStroke;
    ctx.lineWidth = 5;
    ctx.lineJoin = "round";
    this.rimCaptions = [];
    // Obstacles gain each caption in turn, so the planet names placed next keep clear of them
    for (const cap of [...mines, ...ranges]) {
      if (cap.rank != null && this.rimCaptions.length >= MAX_MINE_CAPTIONS) continue;
      const avoid = cap.rank == null ? [] : mines.filter((m) => m !== cap).map((m) => m.circles[0]);
      const box = rimLabelBox(cap.circles, {
        w: ctx.measureText(cap.text).width + 6,
        h,
        bounds,
        obstacles,
        taken: this.rimCaptions,
        avoid,
        force: cap.force,
      });
      if (!box) continue;
      obstacles.push(box);
      this.rimCaptions.push({ text: cap.text, ...box });
      const x = box.x + box.w / 2;
      const y = box.y + h * 0.78;
      ctx.strokeText(cap.text, x, y);
      ctx.fillStyle = cap.color;
      ctx.fillText(cap.text, x, y);
    }
    ctx.restore();
  }

  drawPlacedLabels(requests, obstacles, rect, tc) {
    const ctx = this.ctx;
    const fontPx = this.fontPx(13);
    const area = this.clearArea(rect);
    ctx.save();
    ctx.font = `600 ${fontPx}px sans-serif`;
    const placed = placeMapLabels(
      requests.map((req) => ({ ...req, w: ctx.measureText(req.text).width })),
      {
        bounds: { x1: area.x1 + 4, y1: area.y1 + 2, x2: area.x2 - 4, y2: area.y2 - 2 },
        obstacles,
        budget: mapLabelBudget(area.x2 - area.x1, area.y2 - area.y1, fontPx),
        fontPx,
      }
    );
    ctx.strokeStyle = tc.textStroke;
    ctx.lineWidth = 4;
    ctx.lineJoin = "round";
    for (const lbl of placed) {
      ctx.strokeText(lbl.text, lbl.lx, lbl.ly);
      ctx.fillStyle = lbl.color;
      ctx.fillText(lbl.text, lbl.lx, lbl.ly);
    }
    ctx.restore();
    this.placedLabels = placed;
  }

  renderMinimap() {
    const mm = this.minimapCanvas;
    const view = this.gameState?.view;
    if (!mm || !view) return;
    const theme = getActiveTheme();
    const tc = CANVAS_THEMES[theme] || CANVAS_THEMES.soft;
    const mctx = mm.getContext("2d");
    const mw = mm.width;
    const mh = mm.height;
    mctx.clearRect(0, 0, mw, mh);
    mctx.fillStyle = tc.minimapBg;
    mctx.fillRect(0, 0, mw, mh);

    const sx = mw / Math.max(1, view.width);
    const sy = mh / Math.max(1, view.height);
    const ownedSet = new Set((view.owned_planets || []).map((p) => p.id));

    for (const pr of view.planet_reports || []) {
      if (ownedSet.has(pr.id)) {
        mctx.fillStyle = tc.mmOwned;
      } else if (pr.intel?.owner) {
        mctx.fillStyle = this.gameState?.spectator_omniscient
          ? empireColor(pr.intel.owner, theme)
          : isTeammate(this.gameState, pr.intel.owner)
            ? tc.mmAlly
            : tc.mmEnemy;
      } else if (pr.hab_now != null) {
        mctx.fillStyle = pr.hab_now > 0 ? tc.mmHab : pr.hab_after_terraform > 0 ? tc.mmTerra : tc.mmHostile;
      } else {
        mctx.fillStyle = tc.mmUnknown;
      }
      mctx.fillRect(pr.x * sx - 1, pr.y * sy - 1, 2.2, 2.2);
    }

    if (this.layers?.friendlyFleets !== false) {
      mctx.fillStyle = tc.mmFleets;
      for (const fl of view.owned_fleets || []) {
        mctx.fillRect(fl.x * sx - 1, fl.y * sy - 1, 1.8, 1.8);
      }
    }

    const rect = this.canvas.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      const tl = this.screenToWorld(0, 0);
      const br = this.screenToWorld(rect.width, rect.height);
      const vx = Math.max(0, Math.min(mw, tl.x * sx));
      const vy = Math.max(0, Math.min(mh, tl.y * sy));
      const vw = Math.max(4, Math.min(mw - vx, (br.x - tl.x) * sx));
      const vh = Math.max(4, Math.min(mh - vy, (br.y - tl.y) * sy));
      mctx.strokeStyle = tc.mmViewport;
      mctx.lineWidth = 1.2;
      mctx.strokeRect(vx, vy, vw, vh);
    }
  }
}
