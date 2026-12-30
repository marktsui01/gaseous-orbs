import { componentStatsSummary, escHtml, isPhoneLayout } from "./api.js";
import { openBattle3d } from "./battle3d/launch.js";
import { CANVAS_THEMES, empireColor, getActiveTheme } from "./starmap.js";

const STARBASE_HULLS = new Set([
  "OrbitalFort",
  "SpaceDock",
  "OrbitalStarbase",
  "UltraStation",
  "DeathStar",
]);

const CAPITAL_HULLS = new Set(["Battleship", "Dreadnought", "Nubian", "Galleon"]);
const CRUISER_HULLS = new Set(["Cruiser", "BattleCruiser", "Rogue", "MetaMorph"]);
const BOMBER_HULLS = new Set(["Bomber", "B17Bomber", "B52Bomber", "StealthBomber"]);
const ESCORT_HULLS = new Set(["Destroyer", "Frigate", "Privateer", "Scout"]);

export function classifyHullVisual(hullId, catalog = null) {
  const hullSpec = catalog?.hulls?.find((h) => h.id === hullId);
  if (hullSpec?.is_starbase || STARBASE_HULLS.has(hullId)) return "starbase";
  if (CAPITAL_HULLS.has(hullId)) return "capital";
  if (CRUISER_HULLS.has(hullId)) return "cruiser";
  if (BOMBER_HULLS.has(hullId)) return "bomber";
  if (ESCORT_HULLS.has(hullId)) return "escort";
  return "utility";
}

export function computeStackWeaponRanges(design, catalog = null) {
  const compMap = new Map((catalog?.components || []).map((c) => [c.id, c]));
  const sbBonus = classifyHullVisual(design?.hull, catalog) === "starbase" ? 1 : 0;
  let beamRange = 0;
  let torpRange = 0;
  let hasBeam = false;
  let hasTorp = false;

  for (const sl of design?.slots || []) {
    if (!sl?.component || !sl.count) continue;
    const comp = compMap.get(sl.component);
    const kind = comp?.kind;
    if (!kind) continue;
    if (kind.Beam) {
      hasBeam = true;
      beamRange = Math.max(beamRange, Number(kind.Beam.range || 0) + sbBonus);
    } else if (kind.Torpedo) {
      hasTorp = true;
      torpRange = Math.max(torpRange, Number(kind.Torpedo.range || 0) + sbBonus);
    }
  }

  const hasWeapons = hasBeam || hasTorp;
  const maxRange = hasWeapons ? Math.max(hasBeam ? beamRange : 0, hasTorp ? torpRange : 0) : 0;
  const parts = [];
  if (hasTorp) parts.push(`R${torpRange} Torp`);
  if (hasBeam) parts.push(`R${beamRange} Beam`);
  const rangeLabel = parts.length ? parts.join(" • ") : "Unarmed";
  return { maxRange, beamRange, torpRange, hasBeam, hasTorp, hasWeapons, rangeLabel };
}

export function findRoundJumpFrame(frames, curIdx, delta) {
  if (!frames || !frames.length) return 0;
  const maxIdx = frames.length - 1;
  const cur = Math.max(0, Math.min(maxIdx, curIdx));
  if (delta > 0) {
    for (let i = cur + 1; i < frames.length; i++) {
      if (frames[i].evKind === "round") return i;
    }
    return maxIdx;
  }
  if (delta < 0) {
    let curRoundIdx = -1;
    for (let i = cur; i >= 0; i--) {
      if (frames[i].evKind === "round") {
        curRoundIdx = i;
        break;
      }
    }
    if (curRoundIdx !== -1 && cur > curRoundIdx) {
      return curRoundIdx;
    }
    if (curRoundIdx > 0) {
      for (let i = curRoundIdx - 1; i >= 0; i--) {
        if (frames[i].evKind === "round") return i;
      }
    }
    return 0;
  }
  return cur;
}

function cloneStacksMap(map) {
  const next = new Map();
  for (const [k, v] of map.entries()) {
    next.set(k, { ...v, trail: [...(v.trail || [])] });
  }
  return next;
}

function applyRsRegenToStacks(stacksMap) {
  for (const st of stacksMap.values()) {
    // RS (Regenerating Shields): +10% of surviving ships' max shields at end of each round.
    if (st.count > 0 && !st.disengaged && st.has_shield_regen) {
      const capShd = st.shields_per_ship * st.count;
      if (capShd > st.shields) {
        const regen = Math.max(1, Math.floor(capShd / 10));
        st.shields = Math.min(capShd, st.shields + regen);
      }
    }
  }
}

export function buildReplayFrames(replay, catalog = null) {
  const initial = new Map();
  for (const s of replay.initial_stacks || []) {
    const shdPerShip =
      s.shields_per_ship || (s.count > 0 ? Math.round((s.max_shields || 0) / s.count) : 0);
    const dx = 4.5 - s.start_x;
    const dy = 4.5 - s.start_y;
    const initFacing =
      dx !== 0 || dy !== 0
        ? Math.atan2(dx, -dy)
        : s.start_x >= 5
          ? -Math.PI / 2
          : Math.PI / 2;
    initial.set(s.stack_id, {
      stack_id: s.stack_id,
      empire_id: s.empire_id,
      design: s.design,
      count: s.count,
      initial_count: s.count,
      x: s.start_x,
      y: s.start_y,
      prev_x: s.start_x,
      prev_y: s.start_y,
      trail: [],
      facing: initFacing,
      shields: s.max_shields,
      max_shields: s.max_shields,
      shields_per_ship: shdPerShip,
      has_shield_regen: Boolean(s.has_shield_regen),
      armor: s.max_armor,
      max_armor: s.max_armor,
      battle_speed: s.battle_speed,
      disengaged: false,
      kills_scored: 0,
      dmg_dealt: 0,
      dmg_taken: 0,
      destroyed_round: null,
      disengaged_round: null,
      hull_visual: classifyHullVisual(s.design?.hull, catalog),
    });
  }

  const stackTag = (map, sid) => {
    const st = map.get(sid);
    const dName = st?.design?.name;
    return dName ? `#${sid} [${dName}]` : `#${sid}`;
  };

  const frames = [
    {
      idx: 0,
      round: 0,
      evKind: "deploy",
      hasKills: false,
      stacks: initial,
      action: null,
      text: "Deployment — battle ready",
    },
  ];

  let round = 0;
  let cur = initial;
  const fmtDmg = (shd, arm) => {
    const parts = [];
    if (shd > 0) parts.push(`-${shd}shd`);
    if (arm > 0) parts.push(`-${arm}arm`);
    return parts.length ? parts.join(" ") : "0 dmg";
  };
  const fmtDmgLog = (shd, arm) => {
    const parts = [];
    if (shd > 0) parts.push(`shd -${shd}`);
    if (arm > 0) parts.push(`arm -${arm}`);
    return parts.length ? parts.join(", ") : "no dmg";
  };

  for (let i = 0; i < (replay.events || []).length; i++) {
    const ev = replay.events[i];
    const next = cloneStacksMap(cur);
    let action = null;
    let text = "";
    let evKind = "other";
    let hasKills = false;

    if (ev.RoundStart) {
      evKind = "round";
      round = ev.RoundStart.round;
      for (const st of next.values()) {
        st.trail = [];
      }
      if (round > 1) applyRsRegenToStacks(next);
      text = `--- Round ${round} ---`;
    } else if (ev.Move) {
      evKind = "move";
      const { stack_id, to_x, to_y } = ev.Move;
      const st = next.get(stack_id);
      if (st) {
        const px = st.x;
        const py = st.y;
        st.prev_x = px;
        st.prev_y = py;
        st.trail.push({ x: px, y: py });
        if (st.trail.length > 4) st.trail.shift();
        st.x = to_x;
        st.y = to_y;
        const dx = to_x - px;
        const dy = to_y - py;
        if (dx !== 0 || dy !== 0) {
          st.facing = Math.atan2(dx, -dy);
        }
        action = {
          kind: "move",
          stackId: stack_id,
          empireId: st.empire_id,
          fromX: px,
          fromY: py,
          toX: to_x,
          toY: to_y,
        };
      }
      text = `Move ${stackTag(next, stack_id)} -> (${to_x}, ${to_y})`;
    } else if (ev.FireBeam) {
      evKind = "beam";
      const { attacker, target, weapon_name, shield_dmg, armor_dmg, kills } = ev.FireBeam;
      const a = next.get(attacker);
      const t = next.get(target);
      hasKills = kills > 0;
      const totalDmg = (shield_dmg || 0) + (armor_dmg || 0);
      if (a) {
        a.kills_scored += kills || 0;
        a.dmg_dealt += totalDmg;
        if (t && (t.x !== a.x || t.y !== a.y)) {
          a.facing = Math.atan2(t.x - a.x, -(t.y - a.y));
        }
      }
      if (t) {
        t.dmg_taken += totalDmg;
        t.shields = Math.max(0, t.shields - shield_dmg);
        t.armor = Math.max(0, t.armor - armor_dmg);
        t.count = Math.max(0, t.count - kills);
        if (t.count === 0) {
          t.shields = 0;
          if (t.destroyed_round === null) t.destroyed_round = round;
        }
      }
      if (a && t) {
        action = {
          kind: "beam",
          attackerId: attacker,
          targetId: target,
          attackerEmpire: a.empire_id,
          targetEmpire: t.empire_id,
          fromX: a.x,
          fromY: a.y,
          toX: t.x,
          toY: t.y,
          weaponName: weapon_name,
          shieldDmg: shield_dmg,
          armorDmg: armor_dmg,
          kills,
          label: `${fmtDmg(shield_dmg, armor_dmg)}${kills ? ` • ${kills} KILL!` : ""}`,
        };
      }
      text = `Beam ${stackTag(next, attacker)} -> ${stackTag(next, target)} [${weapon_name}]: ${fmtDmgLog(shield_dmg, armor_dmg)}, kills ${kills}`;
    } else if (ev.FireTorpedo) {
      evKind = "torp";
      const { attacker, target, weapon_name, shots, hits, shield_dmg, armor_dmg, kills } =
        ev.FireTorpedo;
      const a = next.get(attacker);
      const t = next.get(target);
      hasKills = kills > 0;
      const totalDmg = (shield_dmg || 0) + (armor_dmg || 0);
      if (a) {
        a.kills_scored += kills || 0;
        a.dmg_dealt += totalDmg;
        if (t && (t.x !== a.x || t.y !== a.y)) {
          a.facing = Math.atan2(t.x - a.x, -(t.y - a.y));
        }
      }
      if (t) {
        t.dmg_taken += totalDmg;
        t.shields = Math.max(0, t.shields - shield_dmg);
        t.armor = Math.max(0, t.armor - armor_dmg);
        t.count = Math.max(0, t.count - kills);
        if (t.count === 0) {
          t.shields = 0;
          if (t.destroyed_round === null) t.destroyed_round = round;
        }
      }
      if (a && t) {
        const dmgSuffix = kills
          ? ` • ${kills} KILL!`
          : hits === 0
            ? shield_dmg > 0
              ? ` MISS • -${shield_dmg}shd`
              : " MISS"
            : totalDmg > 0
              ? ` • ${fmtDmg(shield_dmg, armor_dmg)}`
              : "";
        action = {
          kind: "torp",
          attackerId: attacker,
          targetId: target,
          attackerEmpire: a.empire_id,
          targetEmpire: t.empire_id,
          fromX: a.x,
          fromY: a.y,
          toX: t.x,
          toY: t.y,
          weaponName: weapon_name,
          shots,
          hits,
          shieldDmg: shield_dmg,
          armorDmg: armor_dmg,
          kills,
          label: `${hits}/${shots} hit${hits === 1 ? "" : "s"}${dmgSuffix}`,
        };
      }
      text = `Torp ${stackTag(next, attacker)} -> ${stackTag(next, target)} [${weapon_name}]: ${hits}/${shots} hits, ${fmtDmgLog(shield_dmg, armor_dmg)}, kills ${kills}`;
    } else if (ev.Disengage) {
      evKind = "disengage";
      const { stack_id } = ev.Disengage;
      const st = next.get(stack_id);
      if (st) {
        st.disengaged = true;
        st.disengaged_round = round;
        action = {
          kind: "disengage",
          stackId: stack_id,
          empireId: st.empire_id,
          x: st.x,
          y: st.y,
          label: "WARP OUT",
        };
      }
      text = `Stack ${stackTag(next, stack_id)} disengaged from battle.`;
    } else if (ev.BattleEnd) {
      evKind = "end";
      applyRsRegenToStacks(next);
      const { winner_empire, salvage } = ev.BattleEnd;
      text = `Battle Over — Winner: ${winner_empire ? `Empire #${winner_empire}` : "Draw"} | Salvage I:${salvage.ironium} B:${salvage.boranium} G:${salvage.germanium}`;
    }

    frames.push({ idx: i + 1, round, evKind, hasKills, stacks: next, action, text });
    cur = next;
  }

  return frames;
}

function drawHullSilhouette(ctx, hullVisual, cx, cy, r, facing, fillColor, outlineColor, isCompact) {
  ctx.save();
  ctx.translate(cx, cy);
  if (hullVisual !== "starbase" && hullVisual !== "utility") {
    ctx.rotate(facing || 0);
  }
  ctx.fillStyle = fillColor;
  ctx.strokeStyle = outlineColor;
  ctx.lineWidth = isCompact ? 1.2 : 1.7;
  ctx.lineJoin = "round";

  if (hullVisual === "starbase") {
    // Armored octagon + inner dock ring + cardinal spokes
    ctx.beginPath();
    for (let i = 0; i < 8; i++) {
      const ang = (i * Math.PI) / 4 + Math.PI / 8;
      const px = Math.cos(ang) * r * 1.12;
      const py = Math.sin(ang) * r * 1.12;
      if (i === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    }
    ctx.closePath();
    ctx.fill();
    ctx.stroke();

    ctx.strokeStyle = outlineColor;
    ctx.lineWidth = isCompact ? 1 : 1.4;
    ctx.beginPath();
    ctx.arc(0, 0, r * 0.48, 0, Math.PI * 2);
    ctx.stroke();
    for (let i = 0; i < 4; i++) {
      const ang = (i * Math.PI) / 2;
      ctx.beginPath();
      ctx.moveTo(Math.cos(ang) * r * 0.48, Math.sin(ang) * r * 0.48);
      ctx.lineTo(Math.cos(ang) * r * 0.96, Math.sin(ang) * r * 0.96);
      ctx.stroke();
    }
  } else if (hullVisual === "capital") {
    // Heavy dreadnought spear-chevron with broad wings
    const s = r * 1.18;
    ctx.beginPath();
    ctx.moveTo(0, -s);
    ctx.lineTo(s * 0.42, -s * 0.25);
    ctx.lineTo(s * 0.98, s * 0.22);
    ctx.lineTo(s * 0.88, s * 0.68);
    ctx.lineTo(s * 0.34, s * 0.48);
    ctx.lineTo(0, s * 0.82);
    ctx.lineTo(-s * 0.34, s * 0.48);
    ctx.lineTo(-s * 0.88, s * 0.68);
    ctx.lineTo(-s * 0.98, s * 0.22);
    ctx.lineTo(-s * 0.42, -s * 0.25);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
    // Bridge glint
    ctx.fillStyle = "rgba(255, 255, 255, 0.28)";
    ctx.beginPath();
    ctx.moveTo(0, -s * 0.72);
    ctx.lineTo(s * 0.16, 0);
    ctx.lineTo(-s * 0.16, 0);
    ctx.closePath();
    ctx.fill();
  } else if (hullVisual === "cruiser") {
    // Twin-nacelle combat cruiser
    const s = r * 1.08;
    ctx.beginPath();
    ctx.moveTo(0, -s);
    ctx.lineTo(s * 0.34, -s * 0.1);
    ctx.lineTo(s * 0.86, s * 0.42);
    ctx.lineTo(s * 0.62, s * 0.82);
    ctx.lineTo(s * 0.24, s * 0.52);
    ctx.lineTo(0, s * 0.72);
    ctx.lineTo(-s * 0.24, s * 0.52);
    ctx.lineTo(-s * 0.62, s * 0.82);
    ctx.lineTo(-s * 0.86, s * 0.42);
    ctx.lineTo(-s * 0.34, -s * 0.1);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  } else if (hullVisual === "bomber") {
    // Swept flying-wing bomber
    const s = r * 1.06;
    ctx.beginPath();
    ctx.moveTo(0, -s * 0.65);
    ctx.lineTo(s * 1.05, s * 0.45);
    ctx.lineTo(s * 0.42, s * 0.62);
    ctx.lineTo(0, s * 0.32);
    ctx.lineTo(-s * 0.42, s * 0.62);
    ctx.lineTo(-s * 1.05, s * 0.45);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  } else if (hullVisual === "escort") {
    // Sharp interceptor dart
    const s = r * 0.96;
    ctx.beginPath();
    ctx.moveTo(0, -s);
    ctx.lineTo(s * 0.78, s * 0.76);
    ctx.lineTo(0, s * 0.38);
    ctx.lineTo(-s * 0.78, s * 0.76);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  } else {
    // Chamfered utility / freighter / miner hex hull
    const s = r * 0.92;
    ctx.beginPath();
    ctx.moveTo(-s * 0.55, -s * 0.75);
    ctx.lineTo(s * 0.55, -s * 0.75);
    ctx.lineTo(s * 0.95, 0);
    ctx.lineTo(s * 0.55, s * 0.75);
    ctx.lineTo(-s * 0.55, s * 0.75);
    ctx.lineTo(-s * 0.95, 0);
    ctx.closePath();
    ctx.fill();
    ctx.stroke();
  }

  ctx.restore();
}

export class VcrViewerController {
  constructor(bodyEl, { onError = null } = {}) {
    this.bodyEl = bodyEl;
    this.onError = onError;
    this.names = null;
    this.viewer3d = null; // the 3D viewer, while it is open
    this.replays = [];
    this.replayIdx = 0;
    this.frames = [];
    this.frameIdx = 0;
    this.selectedStackId = null;
    this.playing = false;
    this.speed = 1;
    this.timer = null;
    this.fxAnimId = null;
    this.fxPulse = 1;
    this.catalog = null;
    this.showRange = true;
    this.logFilter = "all";
    if (typeof window !== "undefined") {
      window.addEventListener("resize", () => {
        if (!this.frames.length) return;
        const canvas = this.bodyEl?.querySelector("#vcr-canvas");
        if (canvas && canvas.offsetParent !== null) {
          this.drawBoard();
        }
      });
    }
  }

  /** `names` maps empire ids to names, for the 3D viewer. */
  open(replays, startIdx = 0, catalog = null, names = null) {
    this.stop();
    this.names = names;
    this.replays = replays || [];
    this.replayIdx = Math.max(0, Math.min(startIdx, Math.max(0, this.replays.length - 1)));
    if (catalog) this.catalog = catalog;
    this.loadCurrentReplay();
    this.render();
  }

  stop() {
    this.viewer3d?.close();
    this.viewer3d = null;
    this.playing = false;
    this.fxPulse = 1;
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
    if (this.fxAnimId && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.fxAnimId);
      this.fxAnimId = null;
    }
  }

  /** Plays the current battle in the 3D viewer. */
  watch3d() {
    this.stop();
    this.updateStepUi();
    this.viewer3d = openBattle3d({
      battles: this.replays,
      index: this.replayIdx,
      catalog: this.catalog,
      names: this.names,
      onError: this.onError,
      onClose: (idx) => {
        this.viewer3d = null;
        if (idx !== this.replayIdx) {
          this.replayIdx = idx;
          this.loadCurrentReplay();
          this.render();
        }
        this.bodyEl.querySelector("#vcr-3d")?.focus();
      },
    });
  }

  loadCurrentReplay() {
    const replay = this.replays[this.replayIdx];
    this.frames = replay ? buildReplayFrames(replay, this.catalog) : [];
    this.frameIdx = 0;
    this.logFilter = "all";
    this.selectedStackId = replay?.initial_stacks?.[0]?.stack_id ?? null;
  }

  stepTo(idx, animateFx = true) {
    if (!this.frames.length) return;
    if (this.fxAnimId && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.fxAnimId);
      this.fxAnimId = null;
    }
    this.frameIdx = Math.max(0, Math.min(this.frames.length - 1, idx));
    const frame = this.frames[this.frameIdx];
    this.fxPulse = 1;
    this.drawBoard();
    this.updateStepUi();

    if (animateFx && frame?.action && typeof requestAnimationFrame === "function") {
      const startTs = typeof performance !== "undefined" ? performance.now() : Date.now();
      const tick = (now) => {
        const elapsed = (now ?? Date.now()) - startTs;
        if (elapsed >= 220) {
          this.fxPulse = 1;
          this.fxAnimId = null;
          this.drawBoard();
          return;
        }
        this.fxPulse = 1 + 0.35 * (1 - elapsed / 220);
        this.drawBoard();
        this.fxAnimId = requestAnimationFrame(tick);
      };
      this.fxAnimId = requestAnimationFrame(tick);
    }
  }

  isFrameVisible(frame) {
    if (!frame || this.logFilter === "all") return true;
    const kind = frame.evKind || "other";
    if (this.logFilter === "combat") {
      return kind === "beam" || kind === "torp" || kind === "disengage" || kind === "end";
    }
    if (this.logFilter === "kills") {
      return Boolean(frame.hasKills) || kind === "disengage" || kind === "end";
    }
    return true;
  }

  stepBy(delta) {
    if (!this.frames.length) return;
    this.stop();
    if (this.logFilter === "all") {
      this.stepTo(this.frameIdx + delta);
      return;
    }
    const dir = delta >= 0 ? 1 : -1;
    for (let i = this.frameIdx + dir; i >= 0 && i < this.frames.length; i += dir) {
      if (this.isFrameVisible(this.frames[i])) {
        this.stepTo(i);
        return;
      }
    }
  }

  jumpRound(delta) {
    this.stop();
    this.stepTo(findRoundJumpFrame(this.frames, this.frameIdx, delta));
  }

  toggleRange() {
    this.showRange = !this.showRange;
    const btn = this.bodyEl.querySelector("#vcr-toggle-range");
    if (btn) {
      btn.classList.toggle("active", this.showRange);
      btn.setAttribute("aria-pressed", String(this.showRange));
    }
    this.drawBoard();
  }

  setLogFilter(mode) {
    this.logFilter = mode === "combat" || mode === "kills" ? mode : "all";
    this.bodyEl.querySelectorAll("[data-vcr-log-filter]").forEach((btn) => {
      btn.classList.toggle("active", btn.dataset.vcrLogFilter === this.logFilter);
    });
    this.applyLogFilter();
    this.scrollActiveLogIntoView();
  }

  applyLogFilter() {
    const rows = [...this.bodyEl.querySelectorAll("[data-vcr-step]")];
    const rowVisible = new Map();
    for (const el of rows) {
      const kind = el.dataset.evKind || "other";
      const hasKills = el.dataset.hasKills === "1";
      let visible = true;
      if (this.logFilter === "combat") {
        visible = kind === "beam" || kind === "torp" || kind === "disengage" || kind === "end";
      } else if (this.logFilter === "kills") {
        visible = hasKills || kind === "disengage" || kind === "end";
      }
      rowVisible.set(el, visible);
    }
    // Hide orphan round headers that have no matching visible entries before the next round
    if (this.logFilter !== "all") {
      for (let i = 0; i < rows.length; i++) {
        const el = rows[i];
        if ((el.dataset.evKind || "") !== "round") continue;
        let hasChild = false;
        for (let j = i + 1; j < rows.length; j++) {
          const nextEl = rows[j];
          if ((nextEl.dataset.evKind || "") === "round") break;
          if (rowVisible.get(nextEl)) {
            hasChild = true;
            break;
          }
        }
        rowVisible.set(el, hasChild);
      }
    }
    for (const el of rows) {
      el.classList.toggle("hidden", !rowVisible.get(el));
    }
  }

  togglePlay() {
    if (!this.frames.length) return;
    if (this.playing) {
      this.stop();
      this.updateStepUi();
      return;
    }
    if (this.frameIdx >= this.frames.length - 1) {
      this.frameIdx = 0;
      this.drawBoard();
    }
    this.playing = true;
    const ms = Math.max(90, Math.round(480 / this.speed));
    this.timer = setInterval(() => {
      if (this.frameIdx >= this.frames.length - 1) {
        this.stop();
        this.updateStepUi();
        return;
      }
      this.stepTo(this.frameIdx + 1, false);
    }, ms);
    this.updateStepUi();
  }

  render() {
    if (!this.replays.length) {
      this.bodyEl.innerHTML = `<div class="panel-box muted">No battles recorded this turn. When hostile fleets or Starbases meet at the same coordinate, tactical VCR replays will appear here.</div>`;
      return;
    }

    const replay = this.replays[this.replayIdx];
    const replayOpts = this.replays
      .map((r, i) => {
        const loc = r.planet_name || `Deep Space (${Math.round(r.location_x)}, ${Math.round(r.location_y)})`;
        return `<option value="${i}" ${i === this.replayIdx ? "selected" : ""}>Year ${r.year} — ${escHtml(loc)}</option>`;
      })
      .join("");

    const winnerTxt = replay.winner_empire ? `Empire #${replay.winner_empire}` : "Draw / None";
    const winnerCol = replay.winner_empire ? empireColor(replay.winner_empire, getActiveTheme()) : null;
    const winnerBadge = winnerCol
      ? `<strong style="color:${winnerCol};">${escHtml(winnerTxt)}</strong>`
      : `<strong class="accent">${escHtml(winnerTxt)}</strong>`;
    const sal = replay.salvage || { ironium: 0, boranium: 0, germanium: 0 };

    this.bodyEl.innerHTML = `
      <div class="vcr-top-bar row-between">
        <div class="row-actions" style="min-width:0;">
          <label class="lbl">Battle</label>
          <select id="vcr-replay-select">${replayOpts}</select>
          ${this.catalog ? `<button id="vcr-3d" type="button" class="btn btn-primary btn-sm" title="Watch this battle as a 3D film">Watch in 3D</button>` : ""}
        </div>
        <div class="vcr-meta-strip">
          <span class="mono">Winner: ${winnerBadge} • Salvage: <span class="iron-color">I:${sal.ironium}</span> <span class="bor-color">B:${sal.boranium}</span> <span class="germ-color">G:${sal.germanium}</span></span>
          <span id="vcr-force-tally" class="vcr-force-tally"></span>
        </div>
      </div>

      <div class="vcr-layout">
        <div class="vcr-board-col">
          <canvas id="vcr-canvas" width="452" height="452"></canvas>
          <div class="vcr-controls-row">
            <button id="vcr-reset" class="btn btn-sm" title="Reset to Deployment (Home)">|◀</button>
            <button id="vcr-prev-round" class="btn btn-sm" title="Previous Round (Shift+← or [)">« Rd</button>
            <button id="vcr-prev" class="btn btn-sm" title="Previous Step (←)">◀</button>
            <button id="vcr-play" class="btn btn-primary btn-sm" title="Play / Pause (Space)">▶ Play</button>
            <button id="vcr-next" class="btn btn-sm" title="Next Step (→)">▶</button>
            <button id="vcr-next-round" class="btn btn-sm" title="Next Round (Shift+→ or ])">Rd »</button>
            <button id="vcr-toggle-range" class="btn btn-sm ${this.showRange ? "active" : ""}" aria-pressed="${this.showRange}" title="Toggle Selected Weapon Range Box (R)">Rng</button>
            <select id="vcr-speed" class="input-sm" title="Playback Speed">
              <option value="0.5" ${this.speed === 0.5 ? "selected" : ""}>0.5x</option>
              <option value="1" ${this.speed === 1 ? "selected" : ""}>1x</option>
              <option value="2" ${this.speed === 2 ? "selected" : ""}>2x</option>
              <option value="4" ${this.speed === 4 ? "selected" : ""}>4x</option>
            </select>
          </div>
          <div class="vcr-scrubber-row">
            <input id="vcr-scrubber" type="range" min="0" max="${Math.max(0, this.frames.length - 1)}" value="${this.frameIdx}" style="flex:1;" />
            <span id="vcr-step-label" class="mono muted"></span>
          </div>
        </div>

        <div class="vcr-side-col">
          <div id="vcr-roster" class="vcr-roster"></div>
          <div id="vcr-token-inspector" class="panel-box vcr-inspector-box"></div>
          <div class="panel-box vcr-log-box">
            <div class="row-between" style="margin-bottom:4px;gap:6px;">
              <h3 style="margin:0;">Combat Event Log</h3>
              <div class="vcr-log-filters">
                <button type="button" class="btn btn-sm ${this.logFilter === "all" ? "active" : ""}" data-vcr-log-filter="all">All</button>
                <button type="button" class="btn btn-sm ${this.logFilter === "combat" ? "active" : ""}" data-vcr-log-filter="combat">Fire</button>
                <button type="button" class="btn btn-sm ${this.logFilter === "kills" ? "active" : ""}" data-vcr-log-filter="kills">Kills</button>
              </div>
            </div>
            <div id="vcr-log-list" class="vcr-log">
              ${this.frames
                .map((f, idx) => {
                  const cls = [
                    "vcr-log-item",
                    `vcr-log-${f.evKind || "other"}`,
                    f.hasKills ? "vcr-log-kill" : "",
                  ]
                    .filter(Boolean)
                    .join(" ");
                  return `<div class="${cls}" data-vcr-step="${idx}" data-ev-kind="${f.evKind || "other"}" data-has-kills="${f.hasKills ? "1" : "0"}">${escHtml(f.text)}</div>`;
                })
                .join("")}
            </div>
          </div>
        </div>
      </div>
    `;

    this.bodyEl.querySelector("#vcr-replay-select")?.addEventListener("change", (e) => {
      e.target.blur();
      this.stop();
      this.replayIdx = Number(e.target.value);
      this.loadCurrentReplay();
      this.render();
    });
    this.bodyEl.querySelector("#vcr-3d")?.addEventListener("click", () => this.watch3d());
    this.bodyEl.querySelector("#vcr-reset")?.addEventListener("click", () => {
      this.stop();
      this.stepTo(0);
    });
    this.bodyEl.querySelector("#vcr-prev-round")?.addEventListener("click", () => this.jumpRound(-1));
    this.bodyEl.querySelector("#vcr-next-round")?.addEventListener("click", () => this.jumpRound(1));
    this.bodyEl.querySelector("#vcr-prev")?.addEventListener("click", () => this.stepBy(-1));
    this.bodyEl.querySelector("#vcr-next")?.addEventListener("click", () => this.stepBy(1));
    this.bodyEl.querySelector("#vcr-play")?.addEventListener("click", () => this.togglePlay());
    this.bodyEl.querySelector("#vcr-toggle-range")?.addEventListener("click", () => this.toggleRange());
    this.bodyEl.querySelector("#vcr-speed")?.addEventListener("change", (e) => {
      e.target.blur();
      this.speed = Number(e.target.value || 1);
      if (this.playing) {
        this.stop();
        this.togglePlay();
      }
    });
    this.bodyEl.querySelector("#vcr-scrubber")?.addEventListener("input", (e) => {
      this.stop();
      this.stepTo(Number(e.target.value), false);
    });
    this.bodyEl.querySelectorAll("[data-vcr-log-filter]").forEach((btn) =>
      btn.addEventListener("click", () => this.setLogFilter(btn.dataset.vcrLogFilter))
    );
    this.bodyEl.querySelectorAll("[data-vcr-step]").forEach((el) =>
      el.addEventListener("click", () => {
        this.stop();
        this.stepTo(Number(el.dataset.vcrStep));
      })
    );
    this.bodyEl.querySelector("#vcr-canvas")?.addEventListener("click", (e) => {
      const rect = e.target.getBoundingClientRect();
      const cell = rect.width / 10;
      const gx = Math.floor((e.clientX - rect.left) / cell);
      const gy = Math.floor((e.clientY - rect.top) / cell);
      const frame = this.frames[this.frameIdx];
      if (!frame) return;
      const candidates = [...frame.stacks.values()].filter(
        (st) => st.count > 0 && !st.disengaged && st.x === gx && st.y === gy
      );
      if (candidates.length > 0) {
        const curPos = candidates.findIndex((st) => st.stack_id === this.selectedStackId);
        const picked = candidates[(curPos + 1) % candidates.length];
        this.selectedStackId = picked.stack_id;
        this.drawBoard();
        this.updateStepUi();
      }
    });

    this.applyLogFilter();
    this.drawBoard();
    this.updateStepUi();
  }

  updateStepUi() {
    const frame = this.frames[this.frameIdx];
    if (!frame) return;
    const theme = getActiveTheme();

    const playBtn = this.bodyEl.querySelector("#vcr-play");
    if (playBtn) playBtn.textContent = this.playing ? "|| Pause" : "▶ Play";

    const scrubber = this.bodyEl.querySelector("#vcr-scrubber");
    if (scrubber) scrubber.value = String(this.frameIdx);

    const lbl = this.bodyEl.querySelector("#vcr-step-label");
    if (lbl) lbl.textContent = `Rd ${frame.round} • ${this.frameIdx}/${this.frames.length - 1}`;

    // Tally remaining ships per empire at current frame
    const tallyEl = this.bodyEl.querySelector("#vcr-force-tally");
    if (tallyEl) {
      const byEmp = new Map();
      for (const st of frame.stacks.values()) {
        const cur = byEmp.get(st.empire_id) || { alive: 0, init: 0 };
        cur.alive += st.count;
        cur.init += st.initial_count;
        byEmp.set(st.empire_id, cur);
      }
      tallyEl.innerHTML = [...byEmp.entries()]
        .sort((a, b) => a[0] - b[0])
        .map(([eid, counts]) => {
          const col = empireColor(eid, theme);
          return `<span class="vcr-tally-chip" style="border-color:${col};"><span class="vcr-dot" style="background:${col};"></span>Emp #${eid}: <strong>${counts.alive}</strong>/${counts.init}</span>`;
        })
        .join("");
    }

    // Update active class on log items (scroll runs after roster + inspector finalize container height)
    this.bodyEl.querySelectorAll("[data-vcr-step]").forEach((el) => {
      el.classList.toggle("active", Number(el.dataset.vcrStep) === this.frameIdx);
    });

    // Clickable Forces Roster
    const rosterEl = this.bodyEl.querySelector("#vcr-roster");
    if (rosterEl) {
      const prevSL = rosterEl.scrollLeft;
      const prevST = rosterEl.scrollTop;
      const sorted = [...frame.stacks.values()].sort(
        (a, b) => a.empire_id - b.empire_id || a.stack_id - b.stack_id
      );
      rosterEl.innerHTML = sorted
        .map((st) => {
          const col = empireColor(st.empire_id, theme);
          const isSel = st.stack_id === this.selectedStackId;
          const isDead = st.count <= 0;
          const isWarp = st.disengaged;
          const hpFrac =
            st.max_armor + st.max_shields > 0
              ? (st.armor + st.shields) / (st.max_armor + st.max_shields)
              : 0;
          const statusBadge = isDead
            ? `<span class="vcr-state-tag dead">DEAD</span>`
            : isWarp
              ? `<span class="vcr-state-tag warp">WARP</span>`
              : `<span class="mono">${st.count}/${st.initial_count}</span>`;
          return `<button type="button" class="vcr-roster-chip ${isSel ? "active" : ""} ${isDead ? "is-dead" : ""} ${isWarp ? "is-warp" : ""}" data-roster-sid="${st.stack_id}" style="--emp-col:${col};" title="#${st.stack_id} ${escHtml(st.design.name)} (${escHtml(st.design.hull)})">
            <span class="vcr-dot" style="background:${col};"></span>
            <span class="vcr-roster-name">#${st.stack_id} ${escHtml(st.design.name)}</span>
            ${statusBadge}
            <span class="vcr-mini-hp"><span style="width:${Math.round(Math.min(1, hpFrac) * 100)}%;background:${col};"></span></span>
          </button>`;
        })
        .join("");

      rosterEl.querySelectorAll("[data-roster-sid]").forEach((btn) =>
        btn.addEventListener("click", () => {
          this.selectedStackId = Number(btn.dataset.rosterSid);
          this.drawBoard();
          this.updateStepUi();
        })
      );
      rosterEl.scrollLeft = prevSL;
      rosterEl.scrollTop = prevST;
    }

    // Stack Inspector
    const insp = this.bodyEl.querySelector("#vcr-token-inspector");
    if (insp) {
      const st = frame.stacks.get(this.selectedStackId);
      if (!st) {
        insp.innerHTML = `<div class="muted">Click any stack on the grid or roster to inspect it.</div>`;
      } else {
        const col = empireColor(st.empire_id, theme);
        const ranges = computeStackWeaponRanges(st.design, this.catalog);
        const compLookup = new Map((this.catalog?.components || []).map((c) => [c.id, c]));
        const shdPct = st.max_shields > 0 ? Math.round((st.shields / st.max_shields) * 100) : 0;
        const armPct = st.max_armor > 0 ? Math.round((st.armor / st.max_armor) * 100) : 0;
        const posText =
          st.count <= 0
            ? `Destroyed Rd ${st.destroyed_round ?? "?"}`
            : st.disengaged
              ? `Disengaged Rd ${st.disengaged_round ?? "?"}`
              : `Pos (${st.x}, ${st.y})`;
        const slotsList = (st.design.slots || [])
          .filter((sl) => sl.count > 0 && sl.component)
          .map((sl) => {
            const comp = compLookup.get(sl.component);
            const sum = comp ? componentStatsSummary(comp) : "";
            return `<span class="vcr-comp-pill">${sl.count}x ${escHtml(comp?.name || sl.component)}${sum ? ` <span class="muted">(${escHtml(sum)})</span>` : ""}</span>`;
          })
          .join("");
        insp.innerHTML = `
          <div class="row-between" style="gap:6px;flex-wrap:wrap;">
            <strong>Stack #${st.stack_id}: ${escHtml(st.design.name)}</strong>
            <div class="row-actions" style="gap:6px;">
              ${st.kills_scored > 0 ? `<span class="badge badge-danger">${st.kills_scored} kill${st.kills_scored === 1 ? "" : "s"}</span>` : ""}
              <span class="badge" style="border-color:${col};color:${col};">Emp #${st.empire_id}</span>
            </div>
          </div>
          <div class="muted" style="margin:3px 0 5px;font-size:max(var(--fs-min), calc(12px * var(--fs-scale)));">
            ${escHtml(st.design.hull)} • ${escHtml(posText)} • Spd ${st.battle_speed.toFixed(2)} • ${escHtml(ranges.rangeLabel)}
            ${st.dmg_dealt > 0 ? ` • Dmg ${st.dmg_dealt}` : ""}
          </div>
          <div class="vcr-hp-grid mono">
            <div>Ships <strong>${st.count}/${st.initial_count}</strong></div>
            <div class="vcr-bar-cell">
              <span class="shd-color">Shd ${st.shields}/${st.max_shields}</span>
              <div class="vcr-bar-track"><div class="vcr-bar-fill shd" style="width:${shdPct}%"></div></div>
            </div>
            <div class="vcr-bar-cell">
              <span class="arm-color">Arm ${st.armor}/${st.max_armor}</span>
              <div class="vcr-bar-track"><div class="vcr-bar-fill arm" style="width:${armPct}%"></div></div>
            </div>
          </div>
          ${slotsList ? `<div class="vcr-comp-list">${slotsList}</div>` : ""}
        `;
      }
    }

    this.scrollActiveLogIntoView();
  }

  scrollActiveLogIntoView() {
    const logList = this.bodyEl.querySelector("#vcr-log-list");
    const activeRow = logList?.querySelector("[data-vcr-step].active:not(.hidden)");
    if (logList && activeRow) {
      const top = activeRow.offsetTop;
      const bottom = top + activeRow.offsetHeight;
      if (top < logList.scrollTop) {
        logList.scrollTop = Math.max(0, top - 4);
      } else if (bottom > logList.scrollTop + logList.clientHeight) {
        logList.scrollTop = Math.max(0, bottom - logList.clientHeight + 4);
      }
    }
  }

  drawBoard() {
    const canvas = this.bodyEl.querySelector("#vcr-canvas");
    if (!canvas || !this.frames.length) return;
    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const rectW = Math.round(canvas.getBoundingClientRect().width || 0);
    const cssSize = rectW >= 150 ? rectW : 452;
    const isMini = cssSize < 240;
    // A phone's board is small but gets the lettering of a big one, a little larger still
    const phone = isPhoneLayout();
    const compactBoard = cssSize < 340 && !phone;
    const px = phone ? 1.1 : 1;
    const targetW = Math.round(cssSize * dpr);
    const targetH = Math.round(cssSize * dpr);
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
    }
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const size = cssSize;
    const cell = size / 10;
    const frame = this.frames[this.frameIdx];

    const theme = getActiveTheme();
    const tc = CANVAS_THEMES[theme] || CANVAS_THEMES.soft;
    const isClassic = theme === "classic";

    ctx.clearRect(0, 0, size, size);

    // Subtle perimeter ring shading to highlight edge-kiting lanes
    ctx.fillStyle = isClassic ? "rgba(56, 189, 248, 0.03)" : "rgba(116, 179, 199, 0.035)";
    ctx.fillRect(0, 0, size, cell);
    ctx.fillRect(0, size - cell, size, cell);
    ctx.fillRect(0, cell, cell, size - cell * 2);
    ctx.fillRect(size - cell, cell, cell, size - cell * 2);

    // 10x10 tactical grid
    ctx.strokeStyle = tc.gridStroke;
    ctx.lineWidth = 1;
    for (let i = 0; i <= 10; i++) {
      const p = i * cell;
      ctx.beginPath();
      ctx.moveTo(p, 0);
      ctx.lineTo(p, size);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(0, p);
      ctx.lineTo(size, p);
      ctx.stroke();
    }

    ctx.fillStyle = tc.labelOther;
    ctx.font = isMini ? "8px monospace" : compactBoard ? "9px monospace" : `${11 * px}px monospace`;
    for (let i = 0; i < 10; i++) {
      ctx.fillText(String(i), i * cell + 2, isMini ? 8 : compactBoard ? 9.5 : 11.5);
      if (i > 0) ctx.fillText(String(i), 2, i * cell + (isMini ? 8.5 : compactBoard ? 10 : 12.5));
    }

    // Chebyshev weapon range box for selected living stack (including R0 point-blank weapons)
    const selectedStack = frame.stacks.get(this.selectedStackId);
    if (this.showRange && selectedStack && selectedStack.count > 0 && !selectedStack.disengaged) {
      const { maxRange, beamRange, torpRange, hasBeam, hasTorp, hasWeapons } =
        computeStackWeaponRanges(selectedStack.design, this.catalog);
      if (hasWeapons) {
        const minX = Math.max(0, selectedStack.x - maxRange);
        const maxX = Math.min(9, selectedStack.x + maxRange);
        const minY = Math.max(0, selectedStack.y - maxRange);
        const maxY = Math.min(9, selectedStack.y + maxRange);
        const rx = minX * cell;
        const ry = minY * cell;
        const rw = (maxX - minX + 1) * cell;
        const rh = (maxY - minY + 1) * cell;
        const torpPrimary = hasTorp && (!hasBeam || torpRange >= beamRange);
        const secAccentStroke = isClassic ? "rgba(56, 189, 248, 0.52)" : "rgba(110, 178, 224, 0.48)";
        const secTorpStroke = "rgba(226, 190, 108, 0.5)";

        ctx.save();
        ctx.fillStyle = torpPrimary ? "rgba(226, 190, 108, 0.08)" : "rgba(110, 178, 224, 0.08)";
        ctx.fillRect(rx, ry, rw, rh);
        ctx.strokeStyle = torpPrimary ? "rgba(226, 190, 108, 0.52)" : secAccentStroke;
        ctx.lineWidth = compactBoard ? 1 : 1.5;
        ctx.setLineDash([5, 4]);
        ctx.strokeRect(rx + 0.5, ry + 0.5, rw - 1, rh - 1);

        const hasSecondary = hasBeam && hasTorp;
        const secondaryRange = torpPrimary ? beamRange : torpRange;
        if (hasSecondary && secondaryRange !== maxRange) {
          const sx0 = Math.max(0, selectedStack.x - secondaryRange) * cell;
          const sy0 = Math.max(0, selectedStack.y - secondaryRange) * cell;
          const sx1 = (Math.min(9, selectedStack.x + secondaryRange) + 1) * cell;
          const sy1 = (Math.min(9, selectedStack.y + secondaryRange) + 1) * cell;
          ctx.strokeStyle = torpPrimary ? secAccentStroke : secTorpStroke;
          ctx.setLineDash([2, 3]);
          ctx.strokeRect(sx0 + 0.5, sy0 + 0.5, sx1 - sx0 - 1, sy1 - sy0 - 1);
        }
        ctx.setLineDash([]);

        if (!compactBoard) {
          const rTag = `R${maxRange} ${torpPrimary ? "Torp" : "Beam"}`;
          ctx.font = `bold ${10.5 * px}px monospace`;
          const tw = ctx.measureText(rTag).width + 8;
          const tagY = ry < 18 ? Math.max(18, ry + rh - 17) : ry + 2;
          const tagX = Math.max(2, Math.min(size - tw - 2, rx + rw - tw - 2));
          ctx.fillStyle = tc.rulerBoxBg;
          ctx.fillRect(tagX, tagY, tw, 15);
          ctx.fillStyle = torpPrimary ? tc.focus : tc.accent;
          ctx.fillText(rTag, tagX + 4, tagY + 11);
        }
        ctx.restore();
      }
    }

    // Per-round subtle movement trails & active move arrow
    ctx.save();
    for (const st of frame.stacks.values()) {
      if (st.count <= 0 || st.disengaged || !st.trail?.length) continue;
      const col = empireColor(st.empire_id, theme);
      ctx.strokeStyle = col;
      ctx.globalAlpha = 0.28;
      ctx.lineWidth = compactBoard ? 1 : 1.5;
      ctx.setLineDash([2, 3]);
      ctx.beginPath();
      st.trail.forEach((pt, idx) => {
        const tx = pt.x * cell + cell / 2;
        const ty = pt.y * cell + cell / 2;
        if (idx === 0) ctx.moveTo(tx, ty);
        else ctx.lineTo(tx, ty);
      });
      ctx.lineTo(st.x * cell + cell / 2, st.y * cell + cell / 2);
      ctx.stroke();
    }
    ctx.restore();

    if (frame.action?.kind === "move") {
      const a = frame.action;
      const col = empireColor(a.empireId, theme);
      const x1 = a.fromX * cell + cell / 2;
      const y1 = a.fromY * cell + cell / 2;
      const x2 = a.toX * cell + cell / 2;
      const y2 = a.toY * cell + cell / 2;
      const ang = Math.atan2(y2 - y1, x2 - x1);
      const head = isMini ? 5 : compactBoard ? 6 : 8;
      ctx.save();
      ctx.strokeStyle = col;
      ctx.fillStyle = col;
      ctx.globalAlpha = Math.min(1, 0.85 * this.fxPulse);
      ctx.lineWidth = isMini ? 1.6 : compactBoard ? 2 : 2.6;
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.stroke();
      if (Math.hypot(x2 - x1, y2 - y1) > 4) {
        ctx.beginPath();
        ctx.moveTo(x2, y2);
        ctx.lineTo(x2 - Math.cos(ang - 0.5) * head, y2 - Math.sin(ang - 0.5) * head);
        ctx.lineTo(x2 - Math.cos(ang + 0.5) * head, y2 - Math.sin(ang + 0.5) * head);
        ctx.closePath();
        ctx.fill();
      }
      ctx.restore();
    }

    // Current-round wreckage markers
    ctx.save();
    for (const st of frame.stacks.values()) {
      if (st.count > 0 || st.disengaged || st.destroyed_round !== frame.round) continue;
      const wx = st.x * cell + cell / 2;
      const wy = st.y * cell + cell / 2;
      const r = compactBoard ? 4 : 7;
      ctx.strokeStyle = "rgba(212, 112, 112, 0.55)";
      ctx.lineWidth = compactBoard ? 1.4 : 2;
      ctx.beginPath();
      ctx.moveTo(wx - r, wy - r);
      ctx.lineTo(wx + r, wy + r);
      ctx.moveTo(wx + r, wy - r);
      ctx.lineTo(wx - r, wy + r);
      ctx.stroke();
    }
    ctx.restore();

    // Group living stacks sharing same tile
    const byTile = new Map();
    for (const st of frame.stacks.values()) {
      if (st.count <= 0 || st.disengaged) continue;
      const key = `${st.x},${st.y}`;
      if (!byTile.has(key)) byTile.set(key, []);
      byTile.get(key).push(st);
    }

    const baseTokenR = Math.min(9.5, Math.max(4.4, cell * (phone ? 0.27 : 0.21)));
    const baseBarW = Math.min(26, Math.max(12, Math.round(cell * 0.58)));
    const barH = isMini ? 2.2 : compactBoard ? 3 : 4.5;
    const tagFont = isMini ? "bold 8px monospace" : compactBoard ? "bold 9px monospace" : `bold ${11.5 * px}px monospace`;
    const stackScreenPts = [];

    for (const group of byTile.values()) {
      const n = group.length;
      const subScale = n === 1 ? 1 : n <= 4 ? 0.72 : 0.56;
      const tokenR = baseTokenR * subScale;
      const barW = Math.round(baseBarW * (n >= 5 ? 0.72 : n >= 2 ? 0.85 : 1));
      group.forEach((st, idx) => {
        let offsetX = 0;
        let offsetY = 0;
        if (n === 2) {
          offsetX = (idx === 0 ? -0.22 : 0.22) * cell;
        } else if (n <= 4) {
          offsetX = (idx % 2 === 0 ? -0.21 : 0.21) * cell;
          offsetY = (idx < 2 ? -0.18 : 0.18) * cell;
        } else if (n <= 9) {
          const col = idx % 3;
          const row = Math.floor(idx / 3);
          offsetX = (col - 1) * 0.28 * cell;
          offsetY = (row - 1) * 0.27 * cell;
        } else {
          const ang = (idx / n) * Math.PI * 2;
          offsetX = Math.cos(ang) * 0.3 * cell;
          offsetY = Math.sin(ang) * 0.3 * cell;
        }
        const cx = st.x * cell + cell / 2 + offsetX;
        const cy = st.y * cell + cell / 2 + offsetY;
        stackScreenPts.push({ cx, cy });
        const selected = st.stack_id === this.selectedStackId;

        // Shield & Armor bars under stack
        const shdFrac = st.max_shields > 0 ? st.shields / st.max_shields : 0;
        const armFrac = st.max_armor > 0 ? st.armor / st.max_armor : 0;
        const barY1 = cy + tokenR * 0.88;
        const barY2 = barY1 + barH + 1;
        const barBot = barY2 + barH;

        if (selected) {
          ctx.save();
          ctx.strokeStyle = tc.focus;
          ctx.lineWidth = compactBoard ? 1.5 : 2;
          const pad = compactBoard ? 2.5 : 4;
          const halfW = Math.max(tokenR, barW / 2) + pad;
          const topY = cy - tokenR - pad;
          ctx.strokeRect(cx - halfW, topY, halfW * 2, barBot + pad - topY);
          ctx.restore();
        }

        const empCol = empireColor(st.empire_id, theme);
        const hullVis = st.hull_visual || classifyHullVisual(st.design.hull, this.catalog);
        drawHullSilhouette(ctx, hullVis, cx, cy, tokenR, st.facing, empCol, tc.fleetOutline, compactBoard);

        ctx.fillStyle = tc.minimapBg;
        ctx.fillRect(cx - barW / 2, barY1, barW, barH);
        ctx.fillRect(cx - barW / 2, barY2, barW, barH);
        ctx.fillStyle = tc.accent;
        ctx.fillRect(cx - barW / 2, barY1, barW * Math.min(1, shdFrac), barH);
        ctx.fillStyle = tc.pktWarn;
        ctx.fillRect(cx - barW / 2, barY2, barW * Math.min(1, armFrac), barH);

        const tag = n >= 5 ? `#${st.stack_id}` : `#${st.stack_id}×${st.count}`;
        const minTagY = st.y === 0 ? (isMini ? 15 : compactBoard ? 17 : 20) : isMini ? 8.5 : 10;
        const tagY = Math.max(minTagY, cy - tokenR - (compactBoard ? 2 : 4.5));
        ctx.save();
        ctx.font = tagFont;
        ctx.textAlign = "center";
        ctx.strokeStyle = tc.textStroke;
        ctx.lineWidth = compactBoard ? 2.2 : 3;
        ctx.strokeText(tag, cx, tagY);
        ctx.fillStyle = tc.popLabel;
        ctx.fillText(tag, cx, tagY);
        ctx.restore();
      });
    }

    // Active combat / disengage VFX
    if (frame.action && (frame.action.kind === "beam" || frame.action.kind === "torp")) {
      const a = frame.action;
      const sx1 = a.fromX * cell + cell / 2;
      const sy1 = a.fromY * cell + cell / 2;
      const sx2 = a.toX * cell + cell / 2;
      const sy2 = a.toY * cell + cell / 2;
      const dx = sx2 - sx1;
      const dy = sy2 - sy1;
      const dist = Math.hypot(dx, dy);
      const trim = dist > cell * 0.65 ? baseTokenR + 3 : 0;
      const ux = dist > 0.001 ? dx / dist : 0;
      const uy = dist > 0.001 ? dy / dist : 0;
      const x1 = sx1 + ux * trim;
      const y1 = sy1 + uy * trim;
      const x2 = sx2 - ux * trim;
      const y2 = sy2 - uy * trim;
      const alpha = this.fxPulse;

      ctx.save();
      if (a.kind === "beam") {
        // Dual-pass glowing laser beam + radial spark burst
        ctx.strokeStyle = isClassic ? "rgba(244, 63, 94, 0.34)" : "rgba(217, 115, 128, 0.34)";
        ctx.lineWidth = (compactBoard ? 4.5 : 7) * alpha;
        ctx.beginPath();
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2, y2);
        ctx.stroke();

        ctx.strokeStyle = isClassic ? "#fb7185" : "#f5a5b0";
        ctx.lineWidth = compactBoard ? 1.6 : 2.4;
        ctx.beginPath();
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2, y2);
        ctx.stroke();
      } else {
        // Fan of torpedo warhead tracks
        const ang = Math.atan2(y2 - y1, x2 - x1);
        const perpX = -Math.sin(ang);
        const perpY = Math.cos(ang);
        const offsets = compactBoard ? [-3, 0, 3] : [-6, 0, 6];
        ctx.strokeStyle = a.hits > 0 ? tc.focus : "rgba(154, 166, 184, 0.55)";
        ctx.lineWidth = compactBoard ? 1.2 : 1.7;
        ctx.setLineDash([5, 4]);
        for (const off of offsets) {
          ctx.beginPath();
          ctx.moveTo(x1, y1);
          ctx.quadraticCurveTo((x1 + x2) / 2 + perpX * off, (y1 + y2) / 2 + perpY * off, x2, y2);
          ctx.stroke();
        }
        ctx.setLineDash([]);
        if (a.hits > 0) {
          ctx.fillStyle = tc.focus;
          for (const frac of [0.68, 0.84]) {
            ctx.beginPath();
            ctx.arc(
              x1 + (x2 - x1) * frac,
              y1 + (y2 - y1) * frac,
              isMini ? 2 : 3.2,
              0,
              Math.PI * 2
            );
            ctx.fill();
          }
        }
      }

      // Impact flash & kill shockwave centered on target tile
      if (a.kind === "beam" || a.hits > 0) {
        const sparkR = (a.kills > 0 ? 15 : 10) * (isMini ? 0.55 : compactBoard ? 0.72 : 1) * alpha;
        ctx.strokeStyle = a.kills > 0 ? tc.danger : tc.focus;
        ctx.lineWidth = compactBoard ? 1.4 : 2;
        ctx.beginPath();
        ctx.arc(sx2, sy2, sparkR, 0, Math.PI * 2);
        ctx.stroke();

        for (let i = 0; i < 6; i++) {
          const sa = (i * Math.PI) / 3 + 0.3;
          ctx.beginPath();
          ctx.moveTo(sx2 + Math.cos(sa) * sparkR * 0.4, sy2 + Math.sin(sa) * sparkR * 0.4);
          ctx.lineTo(sx2 + Math.cos(sa) * sparkR * 1.15, sy2 + Math.sin(sa) * sparkR * 1.15);
          ctx.stroke();
        }
      }

      // Callout pill: try above/below midpoint and target offsets to minimize overlap with ships & coord row
      ctx.font = isMini ? "bold 9px monospace" : compactBoard ? "bold 10px monospace" : `bold ${12 * px}px monospace`;
      const tw = ctx.measureText(a.label).width + (compactBoard ? 8 : 12);
      const th = isMini ? 15 : compactBoard ? 17 : 20;
      const midX = (sx1 + sx2) / 2;
      const midY = (sy1 + sy2) / 2;
      const cands = [
        [midX - tw / 2, midY - th - (compactBoard ? 8 : 14)],
        [midX - tw / 2, midY + (compactBoard ? 8 : 14)],
        [sx2 - tw / 2, sy2 - th - cell * 0.42],
        [sx2 - tw / 2, sy2 + cell * 0.42],
      ];
      let bestBx = 4;
      let bestBy = 16;
      let bestPenalty = Infinity;
      const minTopClear = 15;
      for (const [cx0, cy0] of cands) {
        const clampedX = Math.max(4, Math.min(size - tw - 4, cx0));
        const clampedY = Math.max(minTopClear, Math.min(size - th - 4, cy0));
        let penalty = 0;
        for (const pt of stackScreenPts) {
          const pad = baseTokenR + 8;
          if (
            pt.cx >= clampedX - pad &&
            pt.cx <= clampedX + tw + pad &&
            pt.cy >= clampedY - pad &&
            pt.cy <= clampedY + th + pad
          ) {
            penalty += 100;
          }
        }
        // Slight penalty for sitting far off midpoint
        penalty += Math.abs(clampedX - cx0) * 0.05 + Math.abs(clampedY - cy0) * 0.05;
        if (penalty < bestPenalty) {
          bestPenalty = penalty;
          bestBx = clampedX;
          bestBy = clampedY;
        }
      }
      ctx.fillStyle = tc.rulerBoxBg;
      ctx.fillRect(bestBx, bestBy, tw, th);
      ctx.strokeStyle =
        a.kills > 0 ? tc.danger : isClassic ? "rgba(250, 204, 21, 0.65)" : "rgba(226, 190, 108, 0.65)";
      ctx.lineWidth = a.kills > 0 ? 1.5 : 1;
      ctx.strokeRect(bestBx, bestBy, tw, th);
      ctx.fillStyle = a.kills > 0 ? tc.danger : tc.pktLabel;
      ctx.fillText(a.label, bestBx + (compactBoard ? 4 : 6), bestBy + (isMini ? 11 : compactBoard ? 12.5 : 14));
      ctx.restore();
    } else if (frame.action?.kind === "disengage") {
      const a = frame.action;
      const wx = a.x * cell + cell / 2;
      const wy = a.y * cell + cell / 2;
      ctx.save();
      ctx.strokeStyle = tc.accent;
      ctx.lineWidth = compactBoard ? 1.5 : 2;
      ctx.setLineDash([4, 3]);
      ctx.beginPath();
      ctx.arc(wx, wy, (isMini ? 9 : compactBoard ? 12 : 17) * this.fxPulse, 0, Math.PI * 2);
      ctx.stroke();
      ctx.setLineDash([]);
      if (!isMini) {
        ctx.font = compactBoard ? "bold 9.5px monospace" : `bold ${11 * px}px monospace`;
        const tw = ctx.measureText(a.label).width + 10;
        const bx = Math.max(4, Math.min(size - tw - 4, wx - tw / 2));
        const by = Math.max(15, wy - (compactBoard ? 20 : 28));
        ctx.fillStyle = tc.rulerBoxBg;
        ctx.fillRect(bx, by, tw, 18);
        ctx.lineWidth = 1;
        ctx.strokeRect(bx, by, tw, 18);
        ctx.fillStyle = tc.accent;
        ctx.fillText(a.label, bx + 5, by + 13);
      }
      ctx.restore();
    }
  }
}
