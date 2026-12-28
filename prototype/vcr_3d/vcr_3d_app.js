/* 3D WebGL2 Battle VCR & Ship Hangar Application Controller.
 * Connects Ships3D, WebGLScene, AudioEngine, dual playback timeline,
 * 5 camera modes (Orbit / Action Chase / Focus Ship / 3D Hangar / Top-Down),
 * 2D HUD label overlay, Momentum Tug-of-War Ribbon & WebM recording.
 */
(function () {
  "use strict";

  const { Ships3D, WebGLScene, projectPoint, hexToRgb01 } = window.Vcr3D;
  const AudioEngine = window.VcrProto?.AudioEngine;

  const TILE = 1.45;
  const EMPIRE_COLORS = {
    1: "#38bdf8",
    2: "#fb7185",
    3: "#a78bfa",
    4: "#34d399",
    5: "#fbbf24",
    6: "#f472b6",
  };
  const HANGAR_SWATCHES = ["#38bdf8", "#fb7185", "#a78bfa", "#34d399", "#fbbf24", "#e2e8f0"];
  const HANGAR_HULLS = [
    { id: "Battleship", name: "Battleship — Imperial Wedge", engineTier: 3, hasJammer: true, defWeapon: "beam", defEngine: "ramscoop" },
    { id: "Dreadnought", name: "Dreadnought — Siege Leviathan", engineTier: 3, hasJammer: false, defWeapon: "torp", defEngine: "warp" },
    { id: "BattleCruiser", name: "BattleCruiser — Arrow-Wing", engineTier: 3, hasJammer: false, defWeapon: "sapper", defEngine: "pulsar" },
    { id: "UltraStation", name: "UltraStation — Aegis Citadel", engineTier: 3, hasJammer: true, hasStargate: true, hasMassDriver: true, defWeapon: "hybrid", defEngine: "ion" },
    { id: "OrbitalStarbase", name: "Orbital Starbase — Villa Mk2", engineTier: 2, hasJammer: false, hasStargate: true, hasMassDriver: true, defWeapon: "torp", defEngine: "ion" },
    { id: "Cruiser", name: "Cruiser — Strike Spearhead", engineTier: 3, hasJammer: false, defWeapon: "hybrid", defEngine: "warp" },
    { id: "Destroyer", name: "Destroyer — Twin-Mandible", engineTier: 2, hasJammer: false, defWeapon: "gatling", defEngine: "ion" },
    { id: "Frigate", name: "Frigate — Strike Wing", engineTier: 2, hasJammer: true, defWeapon: "gatling", defEngine: "ion" },
    { id: "Scout", name: "Scout — Needle Dart", engineTier: 1, hasJammer: false, defWeapon: "beam", defEngine: "ion" },
    { id: "B52Bomber", name: "B52 Bomber — Flying Wing", engineTier: 3, hasJammer: false, defWeapon: "torp", defEngine: "warp" },
    { id: "SuperFreighter", name: "Super Freighter — Cargo Barge", engineTier: 2, hasJammer: false, defWeapon: "beam", defEngine: "ion" },
    { id: "ColonyShip", name: "Colony Ship — Biodome", engineTier: 2, hasJammer: false, defWeapon: "beam", defEngine: "ion" },
  ];

  function empColor(eid) {
    return EMPIRE_COLORS[eid] || "#38bdf8";
  }
  function clamp(v, lo, hi) { return Math.max(lo, Math.min(hi, v)); }
  function lerp(a, b, t) { return a + (b - a) * t; }
  function lerpAngle(a, b, t) {
    const d = ((b - a + Math.PI * 3) % (Math.PI * 2)) - Math.PI;
    return a + d * t;
  }
  function easeInOut(t) { return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2; }
  function easeOut(t) { return 1 - Math.pow(1 - t, 3); }
  function escHtml(s) {
    return String(s ?? "").replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }
  function gridToWorld(gx, gy, wy = 0) {
    return [(gx - 4.5) * TILE, wy, (gy - 4.5) * TILE];
  }

  function classifyBeamStyle(name) {
    const n = String(name || "").toLowerCase();
    if (n.includes("sapper")) return "sapper";
    if (n.includes("gatling") || n.includes("mini gun") || n.includes("mutha")) return "gatling";
    if (n.includes("disruptor") || n.includes("phaser") || n.includes("blaster") || n.includes("pulverizer")) return "heavy";
    return "laser";
  }

  function beamColorRgb(style) {
    if (style === "sapper") return [0.65, 0.88, 1.0];
    if (style === "gatling") return [1.0, 0.80, 0.45];
    if (style === "heavy") return [1.0, 0.46, 0.24];
    return [1.0, 0.56, 0.36];
  }

  function planetPreset(name) {
    if (!name) return null;
    const n = String(name).toLowerCase();
    if (n.includes("rust") || n.includes("mars") || n.includes("beacon")) {
      return {
        x: 0, y: -7.2, z: -1.8, radius: 5.5,
        oceanCol: [0.46, 0.19, 0.10],
        landCol: [0.72, 0.36, 0.18],
        atmoCol: [0.98, 0.56, 0.24],
        cityCol: [1.0, 0.88, 0.52],
      };
    }
    if (n.includes("lambda") || n.includes("tauri") || n.includes("ice")) {
      return {
        x: 0, y: -7.2, z: -1.8, radius: 5.5,
        oceanCol: [0.06, 0.24, 0.38],
        landCol: [0.30, 0.62, 0.72],
        atmoCol: [0.40, 0.90, 1.0],
        cityCol: [0.65, 0.98, 0.82],
      };
    }
    return {
      x: 0, y: -7.2, z: -1.8, radius: 5.5,
      oceanCol: [0.05, 0.22, 0.48],
      landCol: [0.14, 0.50, 0.30],
      atmoCol: [0.24, 0.74, 1.0],
      cityCol: [1.0, 0.88, 0.48],
    };
  }

  /* ---------- Dynamic unlit line/quad helper ---------- */
  function pushLine(arr, p0, p1, r, g, b, a) {
    arr.push(p0[0], p0[1], p0[2], r, g, b, a, p1[0], p1[1], p1[2], r, g, b, a);
  }
  function pushQuad(arr, p0, p1, p2, p3, r, g, b, a) {
    arr.push(
      p0[0], p0[1], p0[2], r, g, b, a,
      p1[0], p1[1], p1[2], r, g, b, a,
      p2[0], p2[1], p2[2], r, g, b, a,
      p0[0], p0[1], p0[2], r, g, b, a,
      p2[0], p2[1], p2[2], r, g, b, a,
      p3[0], p3[1], p3[2], r, g, b, a
    );
  }
  /* Crossed volumetric 3D beam ribbon between p0 and p1 (looks thick from ANY camera angle!) */
  function pushVolumetricBeam(arr, p0, p1, halfW, r, g, b, a) {
    const dx = p1[0] - p0[0], dy = p1[1] - p0[1], dz = p1[2] - p0[2];
    const len = Math.hypot(dx, dy, dz) || 1;
    const fx = dx / len, fy = dy / len, fz = dz / len;
    const ref = Math.abs(fy) > 0.9 ? [1, 0, 0] : [0, 1, 0];
    let ux = ref[1] * fz - ref[2] * fy;
    let uy = ref[2] * fx - ref[0] * fz;
    let uz = ref[0] * fy - ref[1] * fx;
    const uL = Math.hypot(ux, uy, uz) || 1;
    ux = (ux / uL) * halfW; uy = (uy / uL) * halfW; uz = (uz / uL) * halfW;

    let vx = fy * uz - fz * uy;
    let vy = fz * ux - fx * uz;
    let vz = fx * uy - fy * ux;
    const vL = Math.hypot(vx, vy, vz) || 1;
    vx = (vx / vL) * halfW; vy = (vy / vL) * halfW; vz = (vz / vL) * halfW;

    pushQuad(arr,
      [p0[0] - ux, p0[1] - uy, p0[2] - uz], [p0[0] + ux, p0[1] + uy, p0[2] + uz],
      [p1[0] + ux, p1[1] + uy, p1[2] + uz], [p1[0] - ux, p1[1] - uy, p1[2] - uz], r, g, b, a);
    pushQuad(arr,
      [p0[0] - vx, p0[1] - vy, p0[2] - vz], [p0[0] + vx, p0[1] + vy, p0[2] + vz],
      [p1[0] + vx, p1[1] + vy, p1[2] + vz], [p1[0] - vx, p1[1] - vy, p1[2] - vz], r, g, b, a);
  }
  function pushRing3D(arr, cx, cy, cz, rad, segs, r, g, b, a) {
    for (let i = 0; i < segs; i++) {
      const a0 = (i / segs) * Math.PI * 2;
      const a1 = ((i + 1) / segs) * Math.PI * 2;
      pushLine(arr,
        [cx + Math.cos(a0) * rad, cy, cz + Math.sin(a0) * rad],
        [cx + Math.cos(a1) * rad, cy, cz + Math.sin(a1) * rad],
        r, g, b, a
      );
    }
  }
  function pushSparkStar(arr, cx, cy, cz, r, cr, cg, cb, a) {
    pushVolumetricBeam(arr, [cx - r, cy, cz], [cx + r, cy, cz], r * 0.16, cr, cg, cb, a);
    pushVolumetricBeam(arr, [cx, cy - r, cz], [cx, cy + r, cz], r * 0.16, cr, cg, cb, a);
    pushVolumetricBeam(arr, [cx, cy, cz - r], [cx, cy, cz + r], r * 0.16, cr, cg, cb, a);
  }
  function pushFireballDiscs(arr, cx, cy, cz, r, cr, cg, cb, a) {
    // 3 mutually orthogonal soft-edged volumetric plasma discs (alpha=a at center, 0.0 at outer rim!)
    const segs = 24;
    for (let i = 0; i < segs; i++) {
      const a0 = (i / segs) * Math.PI * 2;
      const a1 = ((i + 1) / segs) * Math.PI * 2;
      const c0 = Math.cos(a0) * r, s0 = Math.sin(a0) * r;
      const c1 = Math.cos(a1) * r, s1 = Math.sin(a1) * r;
      // XZ
      arr.push(
        cx, cy, cz, cr, cg, cb, a,
        cx + c0, cy, cz + s0, cr, cg, cb, 0,
        cx + c1, cy, cz + s1, cr, cg, cb, 0
      );
      // XY
      arr.push(
        cx, cy, cz, cr, cg, cb, a,
        cx + c0, cy + s0, cz, cr, cg, cb, 0,
        cx + c1, cy + s1, cz, cr, cg, cb, 0
      );
      // YZ
      arr.push(
        cx, cy, cz, cr, cg, cb, a,
        cx, cy + c0, cz + s0, cr, cg, cb, 0,
        cx, cy + c1, cz + s1, cr, cg, cb, 0
      );
    }
  }

  /* ==================== Battle Compiler ==================== */
  function cloneStacks(map) {
    const out = new Map();
    for (const [k, v] of map.entries()) out.set(k, { ...v });
    return out;
  }

  function applyRsRegen(map) {
    const regen = [];
    for (const st of map.values()) {
      if (st.count > 0 && !st.disengaged && st.has_shield_regen) {
        const cap = st.shields_per_ship * st.count;
        if (cap > st.shields) {
          const gain = Math.max(1, Math.floor(cap / 10));
          st.shields = Math.min(cap, st.shields + gain);
          regen.push(st.stack_id);
        }
      }
    }
    return regen;
  }

  function compileBattle(replay) {
    const profiles = new Map();
    const formations = new Map();
    const init = new Map();
    for (const s of replay.initial_stacks || []) {
      const prof = Ships3D.buildDesignVisualProfile(s.design, s.stack_id);
      profiles.set(s.stack_id, prof);
    }
    const scaleInfo = Ships3D.computeBattleScaleInfo(profiles);
    const battleScaleMul = scaleInfo.mul;
    const battleScaleTier = scaleInfo.tier;
    for (const s of replay.initial_stacks || []) {
      const prof = profiles.get(s.stack_id);
      formations.set(s.stack_id, Ships3D.buildFormation3D(prof, s.count, battleScaleMul));
      const dx = 4.5 - s.start_x;
      const dz = 4.5 - s.start_y;
      init.set(s.stack_id, {
        stack_id: s.stack_id,
        empire_id: s.empire_id,
        design: s.design,
        count: s.count,
        initial_count: s.count,
        x: s.start_x,
        y: s.start_y,
        yaw: Math.atan2(dx, dz),
        shields: s.max_shields,
        max_shields: s.max_shields,
        shields_per_ship: s.shields_per_ship || (s.count > 0 ? Math.round((s.max_shields || 0) / s.count) : 0),
        has_shield_regen: Boolean(s.has_shield_regen),
        armor: s.max_armor,
        max_armor: s.max_armor,
        battle_speed: Number(s.battle_speed || 0),
        disengaged: false,
        kills_scored: 0,
        destroyed_round: null,
      });
    }

    const frames = [{ idx: 0, round: 0, evKind: "deploy", hasKills: false, stacks: init, action: null, text: "Deployment — battle stations" }];
    let cur = init, round = 0;
    const events = replay.events || [];
    const tag = (m, sid) => {
      const st = m.get(sid);
      return st?.design?.name ? `#${sid} ${st.design.name}` : `#${sid}`;
    };

    for (let i = 0; i < events.length; i++) {
      const ev = events[i];
      const next = cloneStacks(cur);
      let evKind = "other", hasKills = false, action = null, text = "";
      if (ev.RoundStart) {
        evKind = "round";
        round = ev.RoundStart.round;
        const regen = round > 1 ? applyRsRegen(next) : [];
        action = { kind: "round", round, regen };
        text = `--- Round ${round}${regen.length ? " (RS regen)" : ""} ---`;
      } else if (ev.Move) {
        evKind = "move";
        const { stack_id, to_x, to_y } = ev.Move;
        const st = next.get(stack_id);
        if (st) {
          const fromX = st.x, fromY = st.y;
          st.x = to_x; st.y = to_y;
          if (to_x !== fromX || to_y !== fromY) st.yaw = Math.atan2(to_x - fromX, to_y - fromY);
          action = { kind: "move", stackId: stack_id, fromX, fromY, toX: to_x, toY: to_y };
        }
        text = `Move ${tag(next, stack_id)} → (${to_x}, ${to_y})`;
      } else if (ev.FireBeam) {
        evKind = "beam";
        const { attacker, target, weapon_name, shield_dmg, armor_dmg, kills } = ev.FireBeam;
        const a = next.get(attacker), t = next.get(target), prevT = cur.get(target);
        hasKills = (kills || 0) > 0;
        const prevShd = prevT ? prevT.shields : 0;
        const prevCnt = prevT ? prevT.count : 0;
        if (a) { a.kills_scored += kills || 0; if (t && (t.x !== a.x || t.y !== a.y)) a.yaw = Math.atan2(t.x - a.x, t.y - a.y); }
        let shieldBroke = false, stackWiped = false;
        if (t) {
          t.shields = Math.max(0, t.shields - (shield_dmg || 0));
          t.armor = Math.max(0, t.armor - (armor_dmg || 0));
          t.count = Math.max(0, t.count - (kills || 0));
          shieldBroke = prevShd > 0 && t.shields === 0;
          if (t.count === 0) { t.shields = 0; stackWiped = prevCnt > 0; t.destroyed_round = round; }
        }
        if (a && t) {
          action = {
            kind: "beam", beamStyle: classifyBeamStyle(weapon_name),
            attackerId: attacker, targetId: target, attackerEmpire: a.empire_id, targetEmpire: t.empire_id,
            fromX: a.x, fromY: a.y, toX: t.x, toY: t.y, weaponName: weapon_name,
            shieldDmg: shield_dmg || 0, armorDmg: armor_dmg || 0, kills: kills || 0,
            shieldBroke, stackWiped, targetHullClass: profiles.get(target)?.hullClass || "escort",
          };
        }
        text = `Beam ${tag(next, attacker)} → ${tag(next, target)} [${weapon_name}]: shd -${shield_dmg || 0}, arm -${armor_dmg || 0}${kills ? `, ${kills} KILL` : ""}`;
      } else if (ev.FireTorpedo) {
        evKind = "torp";
        const { attacker, target, weapon_name, shots, hits, shield_dmg, armor_dmg, kills } = ev.FireTorpedo;
        const a = next.get(attacker), t = next.get(target), prevT = cur.get(target);
        hasKills = (kills || 0) > 0;
        const prevShd = prevT ? prevT.shields : 0;
        const prevCnt = prevT ? prevT.count : 0;
        if (a) { a.kills_scored += kills || 0; if (t && (t.x !== a.x || t.y !== a.y)) a.yaw = Math.atan2(t.x - a.x, t.y - a.y); }
        let shieldBroke = false, stackWiped = false;
        if (t) {
          t.shields = Math.max(0, t.shields - (shield_dmg || 0));
          t.armor = Math.max(0, t.armor - (armor_dmg || 0));
          t.count = Math.max(0, t.count - (kills || 0));
          shieldBroke = prevShd > 0 && t.shields === 0;
          if (t.count === 0) { t.shields = 0; stackWiped = prevCnt > 0; t.destroyed_round = round; }
        }
        if (a && t) {
          action = {
            kind: "torp", attackerId: attacker, targetId: target, attackerEmpire: a.empire_id, targetEmpire: t.empire_id,
            fromX: a.x, fromY: a.y, toX: t.x, toY: t.y, weaponName: weapon_name,
            shots: shots || 0, hits: hits || 0, shieldDmg: shield_dmg || 0, armorDmg: armor_dmg || 0, kills: kills || 0,
            shieldBroke, stackWiped, targetHullClass: profiles.get(target)?.hullClass || "escort",
            targetHasJammer: Boolean(profiles.get(target)?.hasJammer),
          };
        }
        text = `Torp ${tag(next, attacker)} → ${tag(next, target)} [${weapon_name}]: ${hits}/${shots} hits, shd -${shield_dmg || 0}, arm -${armor_dmg || 0}${kills ? `, ${kills} KILL` : ""}`;
      } else if (ev.Disengage) {
        evKind = "disengage";
        const sid = ev.Disengage.stack_id;
        const st = next.get(sid);
        if (st) { st.disengaged = true; action = { kind: "disengage", stackId: sid, x: st.x, y: st.y, empireId: st.empire_id }; }
        text = `${tag(next, sid)} disengaged via Warp!`;
      } else if (ev.BattleEnd) {
        evKind = "end";
        applyRsRegen(next);
        action = { kind: "end", winner: ev.BattleEnd.winner_empire, salvage: ev.BattleEnd.salvage };
        text = `Battle Over — Winner: ${ev.BattleEnd.winner_empire ? `Empire #${ev.BattleEnd.winner_empire}` : "Draw"}`;
      }
      frames.push({ idx: i + 1, round, evKind, hasKills, stacks: next, action, text });
      cur = next;
    }

    // Choreography clips
    const clips = [];
    let cursor = 0.25, firstBlood = false, i = 1;
    while (i < frames.length) {
      const f = frames[i];
      if (f.evKind === "round") {
        const rf = [];
        let j = i + 1;
        while (j < frames.length && frames[j].evKind !== "round" && frames[j].evKind !== "end") rf.push(frames[j++]);
        const hasCombat = rf.some((r) => r.evKind === "beam" || r.evKind === "torp" || r.evKind === "disengage");
        clips.push({ kind: "round", frameIdx: f.idx, round: f.round, tStart: cursor, tEnd: cursor + 0.18, action: f.action });
        cursor += 0.1;
        let k = 0;
        while (k < rf.length) {
          if (rf[k].evKind === "move") {
            const dur = hasCombat ? 0.50 : 0.34;
            const ws = cursor;
            while (k < rf.length && rf[k].evKind === "move") {
              clips.push({ kind: "move", frameIdx: rf[k].idx, round: f.round, tStart: ws, tEnd: ws + dur, action: rf[k].action });
              k++;
            }
            cursor = ws + dur + 0.06;
          } else {
            const act = rf[k].action || {};
            const dur = act.kind === "torp" ? 0.96 : act.beamStyle === "heavy" ? 0.72 : 0.50;
            const imp = act.kind === "torp" ? 0.68 : act.beamStyle === "heavy" ? 0.32 : 0.2;
            let slowMoReason = null;
            if (act.kind === "beam" || act.kind === "torp") {
              if (act.stackWiped && act.targetHullClass === "starbase") slowMoReason = "STARBASE CRITICAL COLLAPSE";
              else if (!firstBlood && act.kills > 0) { firstBlood = true; slowMoReason = "FIRST BLOOD"; }
              else if (act.stackWiped && act.targetHullClass === "capital") slowMoReason = "CAPITAL DESTROYED";
              else if (act.kills >= 4) slowMoReason = `${act.kills}-SHIP BROADSIDE`;
            }
            clips.push({
              kind: act.kind || "other", frameIdx: rf[k].idx, round: f.round,
              tStart: cursor, tEnd: cursor + dur, impactTime: cursor + dur * imp, action: act, slowMoReason,
            });
            cursor += slowMoReason ? dur * 0.9 : act.kind === "torp" ? 0.38 : 0.30;
            k++;
          }
        }
        cursor = Math.max(cursor, clips.reduce((m, c) => Math.max(m, c.tEnd), 0)) + (hasCombat ? 0.2 : 0.08);
        i = j;
      } else if (f.evKind === "end") {
        clips.push({ kind: "end", frameIdx: f.idx, round: f.round, tStart: cursor, tEnd: cursor + 1.8, action: f.action });
        cursor += 1.8;
        i++;
      } else i++;
    }
    const totalDuration = Math.max(1.0, cursor);
    const empireIds = [...new Set((replay.initial_stacks || []).map((s) => s.empire_id))].sort((a, b) => a - b);
    const frameTimeMap = new Map([[0, 0]]);
    for (const c of clips) frameTimeMap.set(c.frameIdx, c.tStart);
    const momentumPoints = frames.map((fr) => {
      const totals = {};
      for (const eid of empireIds) totals[eid] = 0;
      for (const st of fr.stacks.values()) if (st.count > 0 && !st.disengaged) totals[st.empire_id] += st.shields + st.armor;
      const t = frameTimeMap.get(fr.idx);
      return { frameIdx: fr.idx, round: fr.round, hasKills: fr.hasKills, totals, tNorm: clamp((t ?? 0) / totalDuration, 0, 1) };
    });
    const roundTimes = [{ round: 0, time: 0, frameIdx: 0 }];
    for (const c of clips) if (c.kind === "round") roundTimes.push({ round: c.round, time: c.tStart, frameIdx: c.frameIdx });
    return { replay, profiles, formations, frames, clips, totalDuration, empireIds, frameTimeMap, momentumPoints, roundTimes, battleScaleMul, battleScaleTier };
  }

  /* ==================== Main App Controller ==================== */
  class Vcr3DApp {
    constructor() {
      this.glCanvas = document.getElementById("vcr-gl-canvas");
      this.hudCanvas = document.getElementById("vcr-hud-canvas");
      this.hudCtx = this.hudCanvas.getContext("2d");
      this.momCanvas = document.getElementById("vcr-momentum-canvas");
      this.momCtx = this.momCanvas.getContext("2d");
      this.scene = new WebGLScene(this.glCanvas);
      this.audio = AudioEngine ? new AudioEngine() : null;
      this.presets = window.VCR_PRESET_REPLAYS || [];

      this.playMode = "choreo";
      this.camMode = "holo"; // holo | chase | focus | hangar | top
      this.playing = false;
      this.speed = 1;
      this.simTime = 0;
      this.frameIdx = 0;
      this.selectedStackId = null;
      this.showRange = true;
      this.showHeatmap = false;
      this.showLabels = true;
      this.slowMoEnabled = true;
      this.logFilter = "all";

      // Orbit spherical camera angles (degrees) around lookTarget
      this.orbit = { yaw: -26, pitch: 44, dist: 16.5, tx: 0, ty: 0.4, tz: 0 };
      this.orbitGoal = { yaw: -26, pitch: 44, dist: 16.5, tx: 0, ty: 0.4, tz: 0 };
      this.eyeCur = [-7, 11, 14];
      this.tgtCur = [0, 0.3, 0];
      this.userOrbiting = false;
      this.drag = null;
      this.shakeMag = 0;

      // Hangar showroom state
      this.hangarHull = "Battleship";
      this.hangarWeapon = "beam";
      this.hangarEngine = "ramscoop";
      this.hangarColor = "#38bdf8";
      this.hangarFireTimer = 0;

      // Dynamic 3D VFX pools
      this.wrecks = [];
      this.crystals = [];
      this.shockwaves = [];
      this.shieldDomes = [];
      this.callouts = [];
      this.hitFlashes = new Map();
      this.triggeredClips = new Set();
      this.impactedClips = new Set();
      this.slowMoTimer = 0;
      this.slowMoLabel = "";
      this.worldTime = 0;
      this.lastTs = performance.now();
      this.uiAccum = 0;
      this.stepAccum = 0;
      this.lastHits = [];
      this.recorder = null;
      this.recChunks = [];
      this.isRecording = false;
      this.compCanvas = document.createElement("canvas");
      this.compCtx = this.compCanvas.getContext("2d");

      this._bindUi();
      this._resize();
      window.addEventListener("resize", () => this._resize());
      if (this.presets.length) {
        this.loadPreset(this.presets[0].id, false);
        this.setPlaying(true);
      }
      requestAnimationFrame((ts) => this._loop(ts));
    }

    _bindUi() {
      const ps = document.getElementById("preset-select");
      for (const p of this.presets) {
        const o = document.createElement("option");
        o.value = p.id; o.textContent = p.label;
        ps.appendChild(o);
      }
      ps.addEventListener("change", () => this.loadPreset(ps.value, true));

      const hs = document.getElementById("hangar-hull-select");
      for (const h of HANGAR_HULLS) {
        const o = document.createElement("option");
        o.value = h.id; o.textContent = h.name;
        hs.appendChild(o);
      }
      hs.addEventListener("change", () => {
        this.hangarHull = hs.value;
        const spec = HANGAR_HULLS.find((h) => h.id === hs.value);
        if (spec) {
          this.hangarWeapon = spec.defWeapon || "beam";
          this.hangarEngine = spec.defEngine || "ion";
          const ws = document.getElementById("hangar-weapon-select");
          const es = document.getElementById("hangar-engine-select");
          if (ws) ws.value = this.hangarWeapon;
          if (es) es.value = this.hangarEngine;
        }
      });
      const ws = document.getElementById("hangar-weapon-select");
      ws.value = this.hangarWeapon;
      ws.addEventListener("change", () => { this.hangarWeapon = ws.value; });
      const es = document.getElementById("hangar-engine-select");
      es.value = this.hangarEngine;
      es.addEventListener("change", () => { this.hangarEngine = es.value; });

      const swRow = document.getElementById("hangar-swatches");
      for (const col of HANGAR_SWATCHES) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "swatch" + (col === this.hangarColor ? " active" : "");
        b.style.background = col;
        b.title = col;
        b.addEventListener("click", () => {
          this.hangarColor = col;
          swRow.querySelectorAll(".swatch").forEach((el) => el.classList.toggle("active", el === b));
        });
        swRow.appendChild(b);
      }
      document.getElementById("btn-hangar-fire").addEventListener("click", () => {
        this.hangarFireTimer = 1.65;
        if (!this.audio) return;
        if (this.hangarWeapon === "torp") this.audio.torpSalvo(4.5, 12);
        else if (this.hangarWeapon === "gatling") this.audio.gatling(4.5);
        else if (this.hangarWeapon === "sapper") this.audio.sapper(4.5);
        else if (this.hangarWeapon === "hybrid") { this.audio.heavyBeam(4.5); this.audio.torpSalvo(4.5, 8); }
        else this.audio.heavyBeam(4.5);
      });

      document.querySelectorAll("[data-play-mode]").forEach((b) => b.addEventListener("click", () => this.setPlayMode(b.dataset.playMode)));
      document.querySelectorAll("[data-cam-mode]").forEach((b) => b.addEventListener("click", () => this.setCameraMode(b.dataset.camMode)));
      document.querySelectorAll("[data-speed]").forEach((b) => b.addEventListener("click", () => this.setSpeed(Number(b.dataset.speed))));
      document.querySelectorAll("[data-log-filter]").forEach((b) => b.addEventListener("click", () => this.setLogFilter(b.dataset.logFilter)));

      document.getElementById("btn-play").addEventListener("click", () => this.togglePlay());
      document.getElementById("btn-first").addEventListener("click", () => { this.setPlaying(false); this.playMode === "choreo" ? this.seekTime(0) : this.seekFrame(0); });
      document.getElementById("btn-last").addEventListener("click", () => { this.setPlaying(false); if (this.compiled) this.playMode === "choreo" ? this.seekTime(this.compiled.totalDuration) : this.seekFrame(this.compiled.frames.length - 1); });
      document.getElementById("btn-prev").addEventListener("click", () => this.stepBy(-1));
      document.getElementById("btn-next").addEventListener("click", () => this.stepBy(1));
      document.getElementById("btn-prev-rd").addEventListener("click", () => this.jumpRound(-1));
      document.getElementById("btn-next-rd").addEventListener("click", () => this.jumpRound(1));

      document.getElementById("btn-toggle-range").addEventListener("click", (e) => { this.showRange = !this.showRange; e.currentTarget.classList.toggle("active", this.showRange); });
      document.getElementById("btn-toggle-heat").addEventListener("click", (e) => { this.showHeatmap = !this.showHeatmap; e.currentTarget.classList.toggle("active", this.showHeatmap); });
      document.getElementById("btn-toggle-labels").addEventListener("click", (e) => { this.showLabels = !this.showLabels; e.currentTarget.classList.toggle("active", this.showLabels); });
      document.getElementById("btn-toggle-slowmo").addEventListener("click", (e) => { this.slowMoEnabled = !this.slowMoEnabled; e.currentTarget.classList.toggle("active", this.slowMoEnabled); });
      document.getElementById("btn-reset-cam").addEventListener("click", () => this.resetCamera());

      document.getElementById("btn-sound").addEventListener("click", (e) => {
        if (!this.audio) return;
        const on = !this.audio.enabled;
        this.audio.setEnabled(on);
        e.currentTarget.textContent = on ? "Sound: On" : "Sound: Off";
        e.currentTarget.classList.toggle("active", on);
        if (on) this.audio.shieldHit(4.5);
      });
      document.getElementById("btn-record").addEventListener("click", () => this.toggleRecording());

      const scrub = document.getElementById("vcr-scrubber");
      scrub.addEventListener("input", () => {
        if (!this.compiled) return;
        const f = Number(scrub.value) / 1000;
        if (this.playMode === "choreo") this.seekTime(f * this.compiled.totalDuration);
        else this.seekFrame(Math.round(f * (this.compiled.frames.length - 1)));
      });
      document.getElementById("momentum-wrap").addEventListener("click", (ev) => {
        if (!this.compiled) return;
        const r = ev.currentTarget.getBoundingClientRect();
        const f = clamp((ev.clientX - r.left) / Math.max(1, r.width), 0, 1);
        if (this.playMode === "choreo") this.seekTime(f * this.compiled.totalDuration);
        else this.seekFrame(Math.round(f * (this.compiled.frames.length - 1)));
      });

      this.glCanvas.addEventListener("pointerdown", (ev) => {
        this.drag = { x: ev.clientX, y: ev.clientY, yaw: this.orbitGoal.yaw, pitch: this.orbitGoal.pitch, moved: false };
        this.glCanvas.setPointerCapture(ev.pointerId);
      });
      this.glCanvas.addEventListener("pointermove", (ev) => {
        if (!this.drag) return;
        const dx = ev.clientX - this.drag.x, dy = ev.clientY - this.drag.y;
        if (Math.hypot(dx, dy) > 4) this.drag.moved = true;
        if (this.drag.moved) {
          this.userOrbiting = true;
          this.orbitGoal.yaw = this.drag.yaw - dx * 0.36;
          this.orbitGoal.pitch = clamp(this.drag.pitch + dy * 0.30, -25, 86);
        }
      });
      this.glCanvas.addEventListener("pointerup", (ev) => {
        if (!this.drag) return;
        const clicked = !this.drag.moved;
        this.drag = null;
        if (clicked && this.camMode !== "hangar") this._pickShip(ev);
      });
      this.glCanvas.addEventListener("dblclick", () => this.resetCamera());
      this.glCanvas.addEventListener("wheel", (ev) => {
        ev.preventDefault();
        const f = ev.deltaY > 0 ? 1.12 : 0.89;
        this.orbitGoal.dist = clamp(this.orbitGoal.dist * f, 1.8, 34.0);
      }, { passive: false });

      window.addEventListener("keydown", (ev) => {
        if (["TEXTAREA", "INPUT", "SELECT"].includes(ev.target.tagName)) return;
        if (ev.code === "Space") { ev.preventDefault(); this.togglePlay(); }
        else if (ev.key === "1") this.setCameraMode("holo");
        else if (ev.key === "2") this.setCameraMode("chase");
        else if (ev.key === "3") this.setCameraMode("focus");
        else if (ev.key === "4") this.setCameraMode("hangar");
        else if (ev.key === "5") this.setCameraMode("top");
        else if (ev.key === "ArrowRight") this.stepBy(1);
        else if (ev.key === "ArrowLeft") this.stepBy(-1);
      });

      const modal = document.getElementById("json-modal");
      document.getElementById("btn-open-json").addEventListener("click", () => { document.getElementById("json-error").textContent = ""; modal.classList.remove("hidden"); });
      document.getElementById("btn-close-json").addEventListener("click", () => modal.classList.add("hidden"));
      document.getElementById("btn-cancel-json").addEventListener("click", () => modal.classList.add("hidden"));
      document.getElementById("json-file").addEventListener("change", (ev) => {
        const f = ev.target.files?.[0];
        if (!f) return;
        const r = new FileReader();
        r.onload = () => { document.getElementById("json-input").value = String(r.result || ""); };
        r.readAsText(f);
      });
      document.getElementById("btn-apply-json").addEventListener("click", () => {
        try {
          const obj = JSON.parse(document.getElementById("json-input").value.trim());
          if (!Array.isArray(obj.initial_stacks) || !Array.isArray(obj.events)) throw new Error("Missing initial_stacks[] or events[]");
          this.loadPresetObj(obj, `Custom: ${obj.planet_name || "Deep Space"}`, "Loaded from custom JSON", true);
          modal.classList.add("hidden");
        } catch (err) {
          document.getElementById("json-error").textContent = err.message;
        }
      });
    }

    _resize() {
      const wrap = this.glCanvas.parentElement;
      const w = Math.max(320, wrap.clientWidth);
      const h = Math.max(240, wrap.clientHeight);
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      this.viewW = w; this.viewH = h; this.dpr = dpr;
      this.scene.resize(w, h, dpr);
      this.hudCanvas.width = Math.round(w * dpr);
      this.hudCanvas.height = Math.round(h * dpr);
      this.compCanvas.width = Math.round(w);
      this.compCanvas.height = Math.round(h);
      const mw = this.momCanvas.parentElement;
      if (mw) {
        this.momW = Math.max(120, mw.clientWidth);
        this.momH = Math.max(28, mw.clientHeight);
        this.momCanvas.width = Math.round(this.momW * dpr);
        this.momCanvas.height = Math.round(this.momH * dpr);
      }
      this._drawMomentum();
    }

    loadPreset(id, autoPlay = true) {
      const p = this.presets.find((x) => x.id === id) || this.presets[0];
      if (!p) return;
      document.getElementById("preset-select").value = p.id;
      this.loadPresetObj(p.replay, p.label, p.subtitle, autoPlay);
    }

    loadPresetObj(replay, label, sub, autoPlay) {
      this.compiled = compileBattle(replay);
      this.simTime = 0; this.frameIdx = 0;
      this.selectedStackId = replay.initial_stacks?.[0]?.stack_id ?? null;
      this._resetVfx();
      this.slowMoTimer = 0; this.shakeMag = 0;
      document.getElementById("battle-title").textContent = replay.planet_name
        ? `${replay.planet_name} • Year ${replay.year}`
        : `Deep Space (${Math.round(replay.location_x || 0)}, ${Math.round(replay.location_y || 0)}) • Year ${replay.year}`;
      const scaleTag = this.compiled.battleScaleMul > 1.01 ? ` • Auto-Scale ${this.compiled.battleScaleMul.toFixed(2)}× (${this.compiled.battleScaleTier})` : "";
      document.getElementById("battle-subtitle").textContent = (sub || label) + scaleTag;
      this.resetCamera();
      this._renderLogDom();
      this._syncUi();
      this.setPlaying(autoPlay);
    }

    getFocusDistForStack(stackId) {
      if (!this.compiled) return 4.0;
      const prof = this.compiled.profiles.get(stackId);
      if (!prof) return 4.0;
      const worldLen = (prof.approxLength || 2.0) * prof.baseScale * (this.compiled.battleScaleMul || 1.0);
      return clamp(worldLen * 2.9, 1.85, 6.2);
    }

    _resetVfx() {
      this.wrecks.length = 0; this.crystals.length = 0; this.shockwaves.length = 0;
      this.shieldDomes.length = 0; this.callouts.length = 0;
      this.hitFlashes.clear(); this.triggeredClips.clear(); this.impactedClips.clear();
    }

    setPlayMode(m) {
      this.playMode = m === "step" ? "step" : "choreo";
      document.querySelectorAll("[data-play-mode]").forEach((b) => b.classList.toggle("active", b.dataset.playMode === this.playMode));
      if (this.playMode === "choreo") this.seekTime(this.compiled?.frameTimeMap.get(this.frameIdx) ?? 0);
      else { this._rebuildCrystals(this.frameIdx); this._syncUi(); }
    }

    setCameraMode(m) {
      this.camMode = ["holo", "chase", "focus", "hangar", "top"].includes(m) ? m : "holo";
      this.userOrbiting = false;
      document.querySelectorAll("[data-cam-mode]").forEach((b) => b.classList.toggle("active", b.dataset.camMode === this.camMode));
      document.getElementById("hangar-bar").classList.toggle("hidden", this.camMode !== "hangar");
      const hint = document.querySelector(".hud-hint");
      if (hint) hint.classList.toggle("hidden", this.camMode === "hangar");
      this.resetCamera();
    }

    resetCamera() {
      this.userOrbiting = false;
      const isSmallSkirmish = (this.compiled?.battleScaleMul || 1) >= 1.65;
      if (this.camMode === "top") this.orbitGoal = { yaw: 0, pitch: 86, dist: isSmallSkirmish ? 16.5 : 19.5, tx: 0, ty: 0, tz: 0 };
      else if (this.camMode === "hangar") this.orbitGoal = { yaw: -38, pitch: 22, dist: 6.2, tx: 0, ty: 0.2, tz: 0 };
      else if (this.camMode === "focus") this.orbitGoal = { yaw: -34, pitch: 22, dist: this.getFocusDistForStack(this.selectedStackId), tx: 0, ty: 0.3, tz: 0 };
      else if (this.camMode === "chase") this.orbitGoal = { yaw: -45, pitch: 18, dist: isSmallSkirmish ? 4.4 : 5.8, tx: 0, ty: 0.3, tz: 0 };
      else this.orbitGoal = { yaw: -26, pitch: 44, dist: isSmallSkirmish ? 13.6 : 16.5, tx: 0, ty: 0.3, tz: 0 };
    }

    setSpeed(s) {
      this.speed = clamp(s, 0.25, 8);
      document.querySelectorAll("[data-speed]").forEach((b) => b.classList.toggle("active", Number(b.dataset.speed) === this.speed));
    }

    setLogFilter(m) {
      this.logFilter = m === "combat" || m === "kills" ? m : "all";
      document.querySelectorAll("[data-log-filter]").forEach((b) => b.classList.toggle("active", b.dataset.logFilter === this.logFilter));
      document.querySelectorAll("#log-list .log-row").forEach((el) => {
        const k = el.dataset.evKind, hk = el.dataset.hasKills === "1";
        let vis = true;
        if (this.logFilter === "combat") vis = k === "beam" || k === "torp" || k === "disengage" || k === "end";
        else if (this.logFilter === "kills") vis = hk || k === "disengage" || k === "end";
        el.classList.toggle("hidden", !vis);
      });
    }

    setPlaying(on) {
      this.playing = Boolean(on);
      if (this.playing && this.compiled) {
        if (this.playMode === "choreo" && this.simTime >= this.compiled.totalDuration - 0.05) this.seekTime(0);
        else if (this.playMode === "step" && this.frameIdx >= this.compiled.frames.length - 1) this.seekFrame(0);
      }
      document.getElementById("btn-play").textContent = this.playing ? "|| Pause" : "▶ Play";
    }
    togglePlay() { this.setPlaying(!this.playing); }
    stepBy(d) {
      if (!this.compiled) return;
      this.setPlaying(false);
      this.seekFrame(clamp(this.frameIdx + d, 0, this.compiled.frames.length - 1));
    }
    jumpRound(d) {
      if (!this.compiled) return;
      const curRd = this.compiled.frames[this.frameIdx]?.round ?? 0;
      const tgt = d > 0
        ? this.compiled.roundTimes.find((r) => r.round > curRd) || this.compiled.roundTimes[this.compiled.roundTimes.length - 1]
        : [...this.compiled.roundTimes].reverse().find((r) => r.round < curRd) || this.compiled.roundTimes[0];
      if (this.playMode === "choreo") this.seekTime(tgt.time);
      else this.seekFrame(tgt.frameIdx);
    }

    seekTime(sec) {
      if (!this.compiled) return;
      this.simTime = clamp(sec, 0, this.compiled.totalDuration);
      this._resetVfx();
      this.slowMoTimer = 0;
      let latest = 0;
      for (let i = 0; i < this.compiled.clips.length; i++) {
        const c = this.compiled.clips[i];
        if (c.tStart <= this.simTime) {
          this.triggeredClips.add(i);
          if (c.impactTime !== undefined && c.impactTime <= this.simTime) {
            this.impactedClips.add(i);
            latest = Math.max(latest, c.frameIdx);
          } else if (c.kind === "round" || c.kind === "end" || c.tEnd <= this.simTime) {
            latest = Math.max(latest, c.frameIdx);
          }
        }
      }
      this.frameIdx = latest;
      this._rebuildCrystals(this.frameIdx);
      this._syncUi();
    }

    seekFrame(idx) {
      if (!this.compiled) return;
      this.frameIdx = clamp(idx, 0, this.compiled.frames.length - 1);
      if (this.playMode === "choreo") this.simTime = this.compiled.frameTimeMap.get(this.frameIdx) ?? 0;
      this._resetVfx();
      this._rebuildCrystals(this.frameIdx);
      const fr = this.compiled.frames[this.frameIdx];
      if (fr?.action && (fr.action.kind === "beam" || fr.action.kind === "torp")) this._spawnImpact(fr.action, true);
      this._syncUi();
    }

    _rebuildCrystals(upto) {
      this.crystals.length = 0;
      for (let i = 1; i <= upto && i < this.compiled.frames.length; i++) {
        const act = this.compiled.frames[i].action;
        if (act?.kills > 0) this._spawnCrystals(act.toX, act.toY, act.kills, i);
      }
    }

    _spawnCrystals(gx, gy, kills, seed) {
      if (this.crystals.length > 26) return;
      const rng = Ships3D.mulberry32(seed * 7919 + 19);
      const cols = ["#38bdf8", "#34d399", "#fbbf24"];
      const n = Math.min(3, Math.max(1, kills));
      for (let i = 0; i < n; i++) {
        const [wx, wy, wz] = gridToWorld(gx + (rng() - 0.5) * 0.55, gy + (rng() - 0.5) * 0.55, 0.10 + rng() * 0.20);
        this.crystals.push({ kind: "crystal", x: wx, y: wy, z: wz, rx: rng() * 3, ry: rng() * 6, rz: rng() * 3, scale: 0.28 + rng() * 0.22, color: cols[i % 3], phase: rng() * 6.28 });
      }
    }

    _spawnImpact(act, silent = false) {
      const isSb = act.stackWiped && act.targetHullClass === "starbase";
      const [tx, ty, tz] = gridToWorld(act.toX, act.toY, 0.35);
      this.hitFlashes.set(act.targetId, 1.0);
      if (act.shieldDmg > 0 || act.shieldBroke) {
        this.shieldDomes.push({ gx: act.toX, gy: act.toY, life: 0, maxLife: act.shieldBroke ? 0.9 : 0.45, broke: Boolean(act.shieldBroke) });
        if (!silent && this.audio) this.audio.shieldHit(act.toX);
      }
      if (act.armorDmg > 0 && !silent && this.audio) this.audio.armorHit(act.toX);
      if (act.kills > 0) {
        this._spawnCrystals(act.toX, act.toY, act.kills, Math.round(this.simTime * 100) + act.targetId);
        const col = empColor(act.targetEmpire);
        const nW = isSb ? 26 : Math.min(12, act.kills * 2 + 2);
        for (let i = 0; i < nW && this.wrecks.length < 70; i++) {
          const ang = Math.random() * Math.PI * 2;
          const elev = (Math.random() - 0.3) * 1.1;
          const spd = (isSb ? 2.2 : 0.9) + Math.random() * (isSb ? 2.5 : 1.1);
          this.wrecks.push({
            kind: "wreck", x: tx, y: ty, z: tz,
            vx: Math.cos(ang) * spd, vy: Math.sin(elev) * spd * 0.55, vz: Math.sin(ang) * spd,
            rx: Math.random() * 6, ry: Math.random() * 6, rz: Math.random() * 6,
            vr: (Math.random() - 0.5) * 4.2,
            scale: (isSb ? 0.62 : 0.34) + Math.random() * (isSb ? 0.46 : 0.28),
            color: col, life: 0, maxLife: isSb ? 3.4 : 1.9,
          });
        }
        this.shockwaves.push({
          x: tx, y: 0.14, z: tz, r: 0.25, maxR: isSb ? 5.8 : act.targetHullClass === "capital" ? 2.6 : 1.4,
          color: isSb ? [1.0, 0.78, 0.28] : [1.0, 0.42, 0.45], secondary: [0.3, 0.86, 1.0],
          life: 0, maxLife: isSb ? 1.6 : 0.68, isPraxis: isSb,
        });
        this.shakeMag = Math.max(this.shakeMag, isSb ? 0.55 : act.targetHullClass === "capital" ? 0.28 : 0.14);
        if (!silent && this.audio) this.audio.kill(act.toX, act.targetHullClass);
      }
      if (this.callouts.length < 22) {
        let label = "", col = "#fde68a";
        if (act.kind === "torp" && act.hits === 0) { label = act.targetHasJammer ? "ECM JAMMED!" : "MISS"; col = act.targetHasJammer ? "#d8b4fe" : "#94a3b8"; }
        else if (act.kills > 0) { label = isSb ? "STARBASE DESTROYED!" : `-${act.kills} KILL${act.kills === 1 ? "" : "S"}`; col = isSb ? "#fef08a" : "#fda4af"; }
        else if (act.shieldBroke) { label = "SHIELDS SHATTERED!"; col = "#67e8f9"; }
        else if (act.shieldDmg + act.armorDmg > 0) { label = `-${act.shieldDmg + act.armorDmg}`; col = "#fdba74"; }
        if (label) this.callouts.push({ wx: tx, wy: ty + 0.9, wz: tz, text: label, color: col, big: isSb || act.kills >= 4, life: 0, maxLife: isSb ? 2.1 : 1.2 });
      }
    }

    _pickShip(ev) {
      const r = this.glCanvas.getBoundingClientRect();
      const px = ev.clientX - r.left, py = ev.clientY - r.top;
      let best = null, bestD = 36;
      for (const h of this.lastHits) {
        const d = Math.hypot(px - h.x, py - h.y);
        if (d < Math.max(22, h.r) && d < bestD) { bestD = d; best = h.stackId; }
      }
      if (best != null) {
        this.selectedStackId = best;
        if (this.camMode === "focus") this.orbitGoal.dist = this.getFocusDistForStack(best);
        this._syncUi();
      }
    }

    /* ---------- Video Clip Recording ---------- */
    toggleRecording() {
      if (this.isRecording) {
        this.recorder?.stop();
        this.recorder = null;
        this.isRecording = false;
        const b = document.getElementById("btn-record");
        b.textContent = "Record Clip";
        b.classList.remove("rec-active");
        return;
      }
      if (!window.MediaRecorder || !this.compCanvas.captureStream) return;
      const stream = this.compCanvas.captureStream(60);
      const track = this.audio?.getRecordStreamTrack();
      if (track && this.audio.enabled) stream.addTrack(track);
      const mime = MediaRecorder.isTypeSupported("video/webm;codecs=vp9") ? "video/webm;codecs=vp9" : "video/webm";
      const rec = new MediaRecorder(stream, { mimeType: mime, videoBitsPerSecond: 5_000_000 });
      this.recChunks = [];
      rec.ondataavailable = (e) => { if (e.data?.size > 0) this.recChunks.push(e.data); };
      rec.onstop = () => {
        const url = URL.createObjectURL(new Blob(this.recChunks, { type: "video/webm" }));
        const a = document.createElement("a");
        a.href = url; a.download = "gaseous_orbs_vcr_3d.webm";
        document.body.appendChild(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 4000);
      };
      rec.start(250);
      this.recorder = rec;
      this.isRecording = true;
      const b = document.getElementById("btn-record");
      b.textContent = "Stop Rec";
      b.classList.add("rec-active");
      if (!this.playing) this.setPlaying(true);
    }

    /* ---------- Main Loop ---------- */
    _loop(ts) {
      const dt = Math.min(0.05, Math.max(0.001, (ts - this.lastTs) / 1000));
      this.lastTs = ts;
      this.worldTime += dt;
      if (this.hangarFireTimer > 0) this.hangarFireTimer = Math.max(0, this.hangarFireTimer - dt);

      let tScale = this.speed;
      if (this.slowMoTimer > 0) {
        this.slowMoTimer = Math.max(0, this.slowMoTimer - dt);
        if (this.slowMoEnabled) tScale *= 0.32;
      }
      const bt = document.getElementById("bullet-time-banner");
      if (this.slowMoTimer > 0 && this.slowMoEnabled && this.camMode !== "hangar") {
        bt.textContent = `BULLET-TIME • ${this.slowMoLabel}`;
        bt.classList.add("show");
      } else bt.classList.remove("show");

      if (this.playing && this.compiled && this.camMode !== "hangar") {
        if (this.playMode === "choreo") {
          const prev = this.simTime;
          this.simTime = Math.min(this.compiled.totalDuration, this.simTime + dt * tScale);
          this._processTriggers(prev, this.simTime);
          if (this.simTime >= this.compiled.totalDuration) {
            this.frameIdx = this.compiled.frames.length - 1;
            this.setPlaying(false);
            if (this.isRecording) this.toggleRecording();
          }
        } else {
          this.stepAccum += dt * this.speed;
          if (this.stepAccum >= 0.72) {
            this.stepAccum = 0;
            if (this.frameIdx < this.compiled.frames.length - 1) this.seekFrame(this.frameIdx + 1);
            else this.setPlaying(false);
          }
        }
      }

      // Advance VFX
      for (let i = this.wrecks.length - 1; i >= 0; i--) {
        const w = this.wrecks[i]; w.life += dt;
        if (w.life >= w.maxLife) { this.wrecks.splice(i, 1); continue; }
        w.x += w.vx * dt; w.y += w.vy * dt; w.z += w.vz * dt;
        w.rx += w.vr * dt; w.ry += w.vr * 0.7 * dt;
        w.vx *= 0.985; w.vy *= 0.985; w.vz *= 0.985;
      }
      for (let i = this.shockwaves.length - 1; i >= 0; i--) {
        this.shockwaves[i].life += dt;
        if (this.shockwaves[i].life >= this.shockwaves[i].maxLife) this.shockwaves.splice(i, 1);
      }
      for (let i = this.shieldDomes.length - 1; i >= 0; i--) {
        this.shieldDomes[i].life += dt;
        if (this.shieldDomes[i].life >= this.shieldDomes[i].maxLife) this.shieldDomes.splice(i, 1);
      }
      for (let i = this.callouts.length - 1; i >= 0; i--) {
        this.callouts[i].life += dt;
        this.callouts[i].wy += dt * 0.95;
        if (this.callouts[i].life >= this.callouts[i].maxLife) this.callouts.splice(i, 1);
      }
      for (const [sid, v] of this.hitFlashes.entries()) {
        if (v - dt * 4.5 <= 0) this.hitFlashes.delete(sid); else this.hitFlashes.set(sid, v - dt * 4.5);
      }
      this.shakeMag *= Math.exp(-8.5 * dt);

      // Render 3D scene + 2D HUD overlay
      if (this.camMode === "hangar") this._renderHangar(dt);
      else if (this.compiled) this._renderBattle(dt);

      if (this.isRecording) {
        this.compCtx.drawImage(this.glCanvas, 0, 0, this.compCanvas.width, this.compCanvas.height);
        this.compCtx.drawImage(this.hudCanvas, 0, 0, this.compCanvas.width, this.compCanvas.height);
      }

      this.uiAccum += dt;
      if (this.uiAccum >= 0.085) { this.uiAccum = 0; this._syncUi(); }
      requestAnimationFrame((nts) => this._loop(nts));
    }

    _processTriggers(prevT, curT) {
      for (let i = 0; i < this.compiled.clips.length; i++) {
        const c = this.compiled.clips[i];
        if (!this.triggeredClips.has(i) && c.tStart > prevT - 0.001 && c.tStart <= curT) {
          this.triggeredClips.add(i);
          const a = c.action || {};
          if (c.kind === "beam" && this.audio) {
            if (a.beamStyle === "heavy") this.audio.heavyBeam(a.fromX);
            else if (a.beamStyle === "sapper") this.audio.sapper(a.fromX);
            else if (a.beamStyle === "gatling") this.audio.gatling(a.fromX);
            else this.audio.laser(a.fromX);
          } else if (c.kind === "torp" && this.audio) this.audio.torpSalvo(a.fromX, a.shots);
          else if (c.kind === "disengage" && this.audio) this.audio.warpOut(a.x);
          else if (c.kind === "round" && a.regen?.length && this.audio) this.audio.regen(4.5);
          if (c.kind === "round" || c.kind === "end") this.frameIdx = Math.max(this.frameIdx, c.frameIdx);
        }
        if (c.impactTime !== undefined && !this.impactedClips.has(i) && c.impactTime > prevT - 0.001 && c.impactTime <= curT) {
          this.impactedClips.add(i);
          this.frameIdx = Math.max(this.frameIdx, c.frameIdx);
          if (c.kind === "beam" || c.kind === "torp") {
            this._spawnImpact(c.action, false);
            if (c.slowMoReason && this.slowMoEnabled) {
              this.slowMoTimer = c.slowMoReason.includes("STARBASE") ? 0.95 : 0.45;
              this.slowMoLabel = c.slowMoReason;
            }
          }
        }
        if (c.kind === "move" && c.tEnd <= curT && c.frameIdx > this.frameIdx) this.frameIdx = c.frameIdx;
      }
    }

    _orbitToEye(o) {
      const yawR = (o.yaw * Math.PI) / 180;
      const pitchR = (clamp(o.pitch, -30, 87) * Math.PI) / 180;
      const cp = Math.cos(pitchR);
      return [
        o.tx + Math.sin(yawR) * cp * o.dist,
        o.ty + Math.sin(pitchR) * o.dist,
        o.tz + Math.cos(yawR) * cp * o.dist,
      ];
    }

    /* ---------- Hangar Showroom Render ---------- */
    _renderHangar(dt) {
      if (!this.userOrbiting) this.orbitGoal.yaw += dt * 16;
      const damp = 1 - Math.exp(-6.5 * dt);
      for (const k of ["yaw", "pitch", "dist", "tx", "ty", "tz"]) {
        this.orbit[k] = lerp(this.orbit[k], this.orbitGoal[k], damp);
      }
      const eye = this._orbitToEye(this.orbit);
      const tgt = [this.orbit.tx, this.orbit.ty, this.orbit.tz];
      const spec = HANGAR_HULLS.find((h) => h.id === this.hangarHull) || HANGAR_HULLS[0];
      const prof = {
        hull: spec.id,
        hullClass: Ships3D.classifyHullClass(spec.id),
        engineTier: spec.engineTier,
        engineStyle: this.hangarEngine || spec.defEngine || "ion",
        weaponMode: this.hangarWeapon || spec.defWeapon || "beam",
        hasBeam: this.hangarWeapon === "beam" || this.hangarWeapon === "hybrid",
        hasTorp: this.hangarWeapon === "torp" || this.hangarWeapon === "hybrid",
        hasGatling: this.hangarWeapon === "gatling",
        hasSapper: this.hangarWeapon === "sapper",
        hasJammer: Boolean(spec.hasJammer),
        hasStargate: Boolean(spec.hasStargate),
        hasMassDriver: Boolean(spec.hasMassDriver),
        hasCloak: false,
      };
      const isSb = prof.hullClass === "starbase";
      const turretYaw = this.hangarFireTimer > 0 ? 0.24 : Math.sin(this.worldTime * 0.7) * 0.55;
      const lines = [], trisAdd = [], bloomLines = [], bloomTris = [], lights = [];
      pushRing3D(lines, 0, -0.85, 0, 2.35, 64, 0.28, 0.50, 0.62, 0.28);
      pushRing3D(lines, 0, -0.85, 0, 1.65, 48, 0.28, 0.50, 0.62, 0.18);
      for (let i = 0; i < 8; i++) {
        const a = (i / 8) * Math.PI * 2;
        pushLine(lines, [Math.cos(a) * 0.6, -0.85, Math.sin(a) * 0.6], [Math.cos(a) * 2.35, -0.85, Math.sin(a) * 2.35], 0.24, 0.44, 0.56, 0.14);
      }
      const shipScale =
        isSb ? 0.92
          : spec.id === "Dreadnought" || spec.id === "Nubian" ? 0.90
            : spec.id === "Battleship" || spec.id === "Galleon" ? 0.95
              : spec.id === "BattleCruiser" ? 1.05
                : prof.hullClass === "cruiser" ? 1.15
                  : 1.50;
      const shipInst = {
        profile: prof, x: 0, y: 0.20 + Math.sin(this.worldTime * 1.3) * 0.03, z: 0,
        yaw: 0, pitch: 0, roll: 0, scale: shipScale,
        color: this.hangarColor, turretYaw, turretPitch: this.hangarFireTimer > 0 ? 0.12 : 0.06, damage: 0, hitFlash: 0,
      };
      const props = [];
      const mdl = this.scene.getOrBuildModel(prof);
      if (this.hangarFireTimer > 0) {
        const t = 1 - this.hangarFireTimer / 1.65;
        const firedTurrets = mdl.turrets.length > 0 ? mdl.turrets.slice(0, 6) : [{ x: 0, y: 0.15, z: 0.55, kind: prof.weaponMode === "torp" ? "torpHeavy" : "beamHeavy" }];
        const fade = Math.max(0.20, 1 - t * 0.55);
        for (let i = 0; i < firedTurrets.length; i++) {
          const tp = firedTurrets[i];
          const p0 = [tp.x * shipScale, tp.y * shipScale + shipInst.y + 0.05, tp.z * shipScale + 0.12];
          if (tp.kind && tp.kind.startsWith("torp")) {
            // Launch staggered 3D interceptor missile directly out of the torpedo launch pod
            const mt = clamp((t - (i % 4) * 0.06) / 0.85, 0, 1);
            if (mt > 0.01) {
              const mx = p0[0] + Math.sin(turretYaw) * mt * 5.8 + ((i % 2 === 0 ? -1 : 1) * mt * 0.35);
              const my = p0[1] + mt * 0.65 + Math.sin(mt * 5 + i) * 0.12;
              const mz = p0[2] + Math.cos(turretYaw) * mt * 5.8;
              const tail = [p0[0] + Math.sin(turretYaw) * Math.max(0, mt - 0.18) * 5.8, p0[1] + Math.max(0, mt - 0.18) * 0.65, p0[2] + Math.cos(turretYaw) * Math.max(0, mt - 0.18) * 5.8];
              props.push({ kind: "missile", x: mx, y: my, z: mz, ry: turretYaw, scale: 0.72, color: "#cbd5e1" });
              pushVolumetricBeam(trisAdd, tail, [mx, my, mz], 0.015, 0.78, 0.74, 0.68, 0.44);
              pushSparkStar(bloomTris, mx, my, mz, 0.085, 1.0, 0.76, 0.38, 0.9);
            }
          } else if (tp.kind === "sapper") {
            const p1 = [p0[0] + Math.sin(turretYaw) * 6.0, p0[1] + 0.45, p0[2] + Math.cos(turretYaw) * 6.0];
            let prev = p0;
            for (let s = 1; s <= 10; s++) {
              const f = s / 10;
              const j = s === 10 ? 0 : Math.sin(this.worldTime * 48 + s * 4.1 + i) * 0.18;
              const nxt = [lerp(p0[0], p1[0], f) + j, lerp(p0[1], p1[1], f) + j * 0.5, lerp(p0[2], p1[2], f) - j * 0.3];
              pushVolumetricBeam(bloomTris, prev, nxt, 0.022 * fade, 0.55, 0.85, 1.0, fade);
              pushLine(lines, prev, nxt, 0.90, 0.96, 1.0, fade);
              prev = nxt;
            }
          } else {
            const p1 = [p0[0] + Math.sin(turretYaw) * 6.8, p0[1] + 0.48, p0[2] + Math.cos(turretYaw) * 6.8];
            const wB = tp.kind === "gatling" ? 0.018 : 0.030;
            pushVolumetricBeam(bloomTris, p0, p1, wB * fade, 1.0, tp.kind === "gatling" ? 0.78 : 0.48, tp.kind === "gatling" ? 0.38 : 0.24, 0.85 * fade);
            pushVolumetricBeam(trisAdd, p0, p1, wB * 0.35 * fade, 1.0, 0.97, 0.92, 0.95 * fade);
            pushSparkStar(bloomTris, p0[0], p0[1], p0[2], 0.18 * fade, 1.0, 0.72, 0.36, fade);
          }
        }
        lights.push({ x: 0, y: 1.0, z: 1.2, radius: 7, r: prof.weaponMode === "sapper" ? 0.48 : 1.0, g: prof.weaponMode === "sapper" ? 0.82 : 0.58, b: prof.weaponMode === "sapper" ? 1.0 : 0.28, intensity: 2.5 * fade });
      } else {
        lights.push({ x: -3.2, y: 2.0, z: 3.0, radius: 12, r: 0.45, g: 0.62, b: 0.82, intensity: 0.9 });
      }

      const vp = this.scene.render({
        eye, target: tgt, up: [0, 1, 0], fovRad: 0.72, shadowExtent: 4.2,
        planet: { x: -4.2, y: -6.8, z: -8.8, radius: 5.8, oceanCol: [0.04, 0.16, 0.32], landCol: [0.16, 0.30, 0.20], atmoCol: [0.34, 0.64, 0.96], cityCol: [1.0, 0.84, 0.44] },
        keyDir: [0.75, 0.65, 0.55],
        timeSec: this.worldTime,
        ships: [shipInst], props, lines, trisAdd, bloomLines, bloomTris, lights,
      });

      const hctx = this.hudCtx;
      hctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
      hctx.clearRect(0, 0, this.viewW, this.viewH);
      if (this.showLabels) {
        const triTotal = mdl.body.triCount + (mdl.ringOuter?.triCount || 0) + (mdl.ringInner?.triCount || 0);
        const txt = `${spec.id.toUpperCase()} • ${triTotal} TRIS • ${prof.weaponMode.toUpperCase()} • ${prof.engineStyle.toUpperCase()} • ${mdl.turrets.length} MOUNTS`;
        hctx.font = "bold 10.5px ui-monospace, monospace";
        const tw = hctx.measureText(txt).width + 20;
        const bx = this.viewW * 0.5 - tw * 0.5;
        const hb = document.getElementById("hangar-bar");
        const barH = hb && !hb.classList.contains("hidden") ? hb.offsetHeight : 48;
        const by = this.viewH - barH - 48;
        hctx.fillStyle = "rgba(6, 12, 24, 0.84)";
        hctx.strokeStyle = "rgba(167, 139, 250, 0.48)";
        hctx.lineWidth = 1;
        hctx.beginPath();
        hctx.roundRect(bx, by, tw, 22, 11);
        hctx.fill();
        hctx.stroke();
        hctx.textAlign = "center";
        hctx.fillStyle = "rgba(216, 180, 254, 0.96)";
        hctx.fillText(txt, this.viewW * 0.5, by + 14.5);
      }
    }

    /* ---------- Live 3D Battle Render ---------- */
    _renderBattle(dt) {
      const fr = this.compiled.frames[this.frameIdx];
      const liveStacks = new Map();
      for (const [sid, st] of fr.stacks.entries()) {
        liveStacks.set(sid, { ...st, bank: 0, alt: 0 });
      }
      const activeFire = [];
      if (this.playMode === "choreo") {
        for (const c of this.compiled.clips) {
          if (c.kind === "move" && this.simTime >= c.tStart && this.simTime < c.tEnd) {
            const a = c.action;
            const st = liveStacks.get(a.stackId);
            if (st) {
              const rt = (this.simTime - c.tStart) / Math.max(0.01, c.tEnd - c.tStart);
              const t = easeInOut(rt);
              st.x = lerp(a.fromX, a.toX, t);
              st.y = lerp(a.fromY, a.toY, t);
              if (Math.hypot(a.toX - a.fromX, a.toY - a.fromY) > 0.01) {
                st.yaw = lerpAngle(st.yaw, Math.atan2(a.toX - a.fromX, a.toY - a.fromY), 0.72);
              }
              st.bank = Math.sin(rt * Math.PI) * (a.toX >= a.fromX ? -0.35 : 0.35);
            }
          }
          if ((c.kind === "beam" || c.kind === "torp") && this.simTime >= c.tStart && this.simTime <= c.tEnd) {
            activeFire.push(c);
          }
        }
      } else if (fr.action && (fr.action.kind === "beam" || fr.action.kind === "torp")) {
        activeFire.push({ kind: fr.action.kind, action: fr.action, tStart: 0, tEnd: 1, frameIdx: fr.idx });
      }

      // Assign distinct Y altitudes to co-located stacks on same tile
      const groups = new Map();
      for (const st of liveStacks.values()) {
        if (st.count <= 0 || st.disengaged) continue;
        const key = `${Math.round(st.x)},${Math.round(st.y)}`;
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key).push(st);
      }
      for (const grp of groups.values()) {
        grp.sort((a, b) => (this.compiled.profiles.get(a.stack_id)?.hullClass === "starbase" ? -1 : 0) - (this.compiled.profiles.get(b.stack_id)?.hullClass === "starbase" ? -1 : 0) || a.stack_id - b.stack_id);
        grp.forEach((st, idx) => {
          const isSb = this.compiled.profiles.get(st.stack_id)?.hullClass === "starbase";
          st.alt = isSb ? 0.32 : 0.35 + idx * 0.92;
        });
      }

      // Compute camera eye & target across Holo Orbit / Action Chase / Focus Ship / Top-Down
      let desiredEye, desiredTgt;
      const damp = 1 - Math.exp(-5.0 * dt);
      if (this.camMode === "chase" && !this.userOrbiting) {
        const heroFire = activeFire[activeFire.length - 1];
        const att = heroFire ? liveStacks.get(heroFire.action.attackerId) : liveStacks.get(this.selectedStackId);
        const tgtSt = heroFire ? liveStacks.get(heroFire.action.targetId) : null;
        if (att && tgtSt && att.count > 0) {
          const [ax, ay, az] = gridToWorld(att.x, att.y, att.alt);
          const [tx, ty, tz] = gridToWorld(tgtSt.x, tgtSt.y, tgtSt.alt);
          const dx = tx - ax, dz = tz - az;
          const d = Math.hypot(dx, dz) || 1;
          const fx = dx / d, fz = dz / d;
          const rx = -fz, rz = fx;
          // Over-the-shoulder low angle behind attacker, looking past its 3D bridge/turrets toward target & planet horizon!
          desiredEye = [ax - fx * 3.1 + rx * 1.4, ay + 1.55, az - fz * 3.1 + rz * 1.4];
          desiredTgt = [lerp(ax, tx, 0.55), lerp(ay, ty, 0.5), lerp(az, tz, 0.55)];
        } else {
          const yaw = this.worldTime * 0.14;
          desiredEye = [Math.sin(yaw) * 10.5, 4.4, Math.cos(yaw) * 10.5];
          desiredTgt = [0, 0.25, 0];
        }
      } else if (this.camMode === "focus") {
        const sel = liveStacks.get(this.selectedStackId);
        if (sel) {
          const [sx, sy, sz] = gridToWorld(sel.x, sel.y, sel.alt);
          this.orbitGoal.tx = sx; this.orbitGoal.ty = sy; this.orbitGoal.tz = sz;
        }
        for (const k of ["yaw", "pitch", "dist", "tx", "ty", "tz"]) this.orbit[k] = lerp(this.orbit[k], this.orbitGoal[k], damp);
        desiredEye = this._orbitToEye(this.orbit);
        desiredTgt = [this.orbit.tx, this.orbit.ty, this.orbit.tz];
      } else {
        for (const k of ["yaw", "pitch", "dist", "tx", "ty", "tz"]) this.orbit[k] = lerp(this.orbit[k], this.orbitGoal[k], damp);
        desiredEye = this._orbitToEye(this.orbit);
        desiredTgt = [this.orbit.tx, this.orbit.ty, this.orbit.tz];
      }

      for (let i = 0; i < 3; i++) {
        this.eyeCur[i] = lerp(this.eyeCur[i], desiredEye[i], damp * 1.4);
        this.tgtCur[i] = lerp(this.tgtCur[i], desiredTgt[i], damp * 1.4);
      }
      const eye = [
        this.eyeCur[0] + (Math.random() - 0.5) * this.shakeMag,
        this.eyeCur[1] + (Math.random() - 0.5) * this.shakeMag,
        this.eyeCur[2] + (Math.random() - 0.5) * this.shakeMag,
      ];

      // Subtle military tactical HUD grid (no glowing Tron borders)
      const lines = [], trisAdd = [], bloomLines = [], bloomTris = [], lights = [], props = [...this.crystals];
      const gridMin = -5 * TILE, gridMax = 5 * TILE;
      for (let i = 0; i <= 10; i++) {
        const c = (i - 5) * TILE;
        const rim = i === 0 || i === 10;
        const a = rim ? 0.26 : 0.10;
        pushLine(lines, [c, 0, gridMin], [c, 0, gridMax], 0.20, 0.46, 0.58, a);
        pushLine(lines, [gridMin, 0, c], [gridMax, 0, c], 0.20, 0.46, 0.58, a);
      }
      // Faint crosshair ticks at tile centers
      for (let gx = 0; gx < 10; gx++) {
        for (let gy = 0; gy < 10; gy++) {
          const cx = (gx - 4.5) * TILE, cz = (gy - 4.5) * TILE;
          pushLine(lines, [cx - 0.06, 0, cz], [cx + 0.06, 0, cz], 0.24, 0.50, 0.62, 0.14);
          pushLine(lines, [cx, 0, cz - 0.06], [cx, 0, cz + 0.06], 0.24, 0.50, 0.62, 0.14);
        }
      }

      if (this.showHeatmap) {
        const friendly = fr.stacks.get(this.selectedStackId)?.empire_id ?? 1;
        const enemies = [...fr.stacks.values()].filter((s) => s.count > 0 && !s.disengaged && s.empire_id !== friendly);
        for (let gx = 0; gx < 10; gx++) {
          for (let gy = 0; gy < 10; gy++) {
            let th = 0;
            for (const e of enemies) {
              const r = this.compiled.profiles.get(e.stack_id)?.maxRange || 0;
              if (r > 0 && Math.max(Math.abs(gx - e.x), Math.abs(gy - e.y)) <= r) th++;
            }
            if (th > 0) {
              const x0 = (gx - 5) * TILE, x1 = (gx - 4) * TILE;
              const z0 = (gy - 5) * TILE, z1 = (gy - 4) * TILE;
              pushQuad(trisAdd, [x0, 0.01, z0], [x1, 0.01, z0], [x1, 0.01, z1], [x0, 0.01, z1], 0.98, 0.22, 0.35, Math.min(0.42, 0.1 + th * 0.1));
            }
          }
        }
      }

      const sel = liveStacks.get(this.selectedStackId);
      if (this.showRange && sel && sel.count > 0 && !sel.disengaged) {
        const r = this.compiled.profiles.get(sel.stack_id)?.maxRange || 0;
        if (r > 0) {
          const x0 = (Math.max(0, Math.round(sel.x) - r) - 5) * TILE;
          const x1 = (Math.min(9, Math.round(sel.x) + r) - 4) * TILE;
          const z0 = (Math.max(0, Math.round(sel.y) - r) - 5) * TILE;
          const z1 = (Math.min(9, Math.round(sel.y) + r) - 4) * TILE;
          const col = this.compiled.profiles.get(sel.stack_id).hasTorp ? [0.96, 0.78, 0.32] : [0.22, 0.76, 1.0];
          pushQuad(trisAdd, [x0, 0.02, z0], [x1, 0.02, z0], [x1, 0.02, z1], [x0, 0.02, z1], col[0], col[1], col[2], 0.07);
          pushLine(lines, [x0, 0.02, z0], [x1, 0.02, z0], col[0], col[1], col[2], 0.78);
          pushLine(lines, [x1, 0.02, z0], [x1, 0.02, z1], col[0], col[1], col[2], 0.78);
          pushLine(lines, [x1, 0.02, z1], [x0, 0.02, z1], col[0], col[1], col[2], 0.78);
          pushLine(lines, [x0, 0.02, z1], [x0, 0.02, z0], col[0], col[1], col[2], 0.78);
        }
      }

      // Build 3D Ship instances + holo-pins
      const ships = [];
      const stackLabels = [];
      for (const st of liveStacks.values()) {
        if (st.count <= 0 || st.disengaged) continue;
        const prof = this.compiled.profiles.get(st.stack_id);
        const form = this.compiled.formations.get(st.stack_id) || [{ x: 0, y: 0, z: 0, phase: 0 }];
        const liveN = Ships3D.activeSubShipCount(form.length, st.count, st.initial_count);
        const [wx, wy, wz] = gridToWorld(st.x, st.y, st.alt);
        const col = empColor(st.empire_id);
        const rgb = hexToRgb01(col);
        const isSel = st.stack_id === this.selectedStackId;
        const flash = this.hitFlashes.get(st.stack_id) || 0;
        const dmg = st.max_armor > 0 ? clamp(1 - st.armor / st.max_armor, 0, 1) : 0;

        // Vertical holo-pin to tile center
        pushLine(lines, [wx, 0, wz], [wx, wy, wz], rgb[0], rgb[1], rgb[2], isSel ? 0.85 : 0.35);
        pushRing3D(lines, wx, 0.02, wz, isSel ? 0.42 : 0.30, 20, isSel ? 1.0 : rgb[0], isSel ? 0.88 : rgb[1], isSel ? 0.42 : rgb[2], isSel ? 0.9 : 0.42);

        // Aim turrets toward active firing target or nearest enemy
        let tYaw = st.yaw;
        const shot = activeFire.find((c) => c.action.attackerId === st.stack_id);
        if (shot) tYaw = Math.atan2(shot.action.toX - st.x, shot.action.toY - st.y);

        const cosY = Math.cos(st.yaw), sinY = Math.sin(st.yaw);
        const battleScale = this.compiled.battleScaleMul || 1.0;
        const swarmShrink = liveN > 6 ? 0.86 : 1.0;
        const shipScale = prof.baseScale * battleScale * swarmShrink;
        for (let i = 0; i < liveN; i++) {
          const f = form[i];
          const lx = f.x * cosY + f.z * sinY;
          const lz = -f.x * sinY + f.z * cosY;
          const bob = Math.sin(this.worldTime * 2.0 + f.phase) * 0.035;
          ships.push({
            profile: prof, x: wx + lx, y: wy + f.y + bob, z: wz + lz,
            yaw: st.yaw, pitch: 0, roll: st.bank,
            scale: shipScale,
            color: col, turretYaw: tYaw, turretPitch: shot ? 0.08 : 0.02,
            damage: dmg, hitFlash: flash,
          });
        }
        stackLabels.push({ st, wx, wy: wy + 0.56, wz, isSel, col });
      }

      // Active 3D Beams, Jagged EMP Sappers, Finned 3D Torpedoes & Dynamic Lights
      for (const c of activeFire) {
        const a = c.action;
        const t = this.playMode === "choreo" ? clamp((this.simTime - c.tStart) / Math.max(0.04, c.tEnd - c.tStart), 0, 1) : 0.48;
        const sa = liveStacks.get(a.attackerId), st = liveStacks.get(a.targetId);
        const p0 = gridToWorld(sa ? sa.x : a.fromX, sa ? sa.y : a.fromY, sa ? sa.alt : 0.4);
        const p1 = gridToWorld(st ? st.x : a.toX, st ? st.y : a.toY, st ? st.alt : 0.4);

        if (a.kind === "beam") {
          const bCol = beamColorRgb(a.beamStyle);
          const fade = Math.max(0, 1 - Math.pow(t, 1.8));
          lights.push({ x: p0[0], y: p0[1] + 0.3, z: p0[2], radius: 5.5, r: bCol[0], g: bCol[1], b: bCol[2], intensity: 2.2 * fade });
          lights.push({ x: p1[0], y: p1[1] + 0.3, z: p1[2], radius: 6.5, r: bCol[0], g: bCol[1], b: bCol[2], intensity: 2.8 * fade });

          if (a.beamStyle === "sapper") {
            const segs = 10;
            let prev = p0;
            for (let s = 1; s <= segs; s++) {
              const f = s / segs;
              const j = s === segs ? 0 : Math.sin(this.worldTime * 55 + s * 3.7 + c.frameIdx) * 0.28;
              const nxt = [lerp(p0[0], p1[0], f) + j, lerp(p0[1], p1[1], f) + j * 0.45, lerp(p0[2], p1[2], f) - j * 0.35];
              pushVolumetricBeam(bloomTris, prev, nxt, 0.024 * fade + 0.008, bCol[0], bCol[1], bCol[2], fade);
              pushLine(lines, prev, nxt, 0.88, 0.96, 1.0, fade);
              prev = nxt;
            }
          } else {
            const isHvy = a.beamStyle === "heavy";
            const sheathW = (isHvy ? 0.052 : 0.028) * (0.55 + fade * 0.55);
            const coreW = isHvy ? 0.018 : 0.010;
            pushVolumetricBeam(bloomTris, p0, p1, sheathW, bCol[0], bCol[1], bCol[2], fade * 0.9);
            pushVolumetricBeam(trisAdd, p0, p1, coreW, 1.0, 0.98, 0.93, fade);
            // Crisp muzzle flash star & molten impact spark spray
            pushSparkStar(bloomTris, p0[0], p0[1], p0[2], isHvy ? 0.26 * fade : 0.14 * fade, 1.0, 0.86, 0.58, fade);
            for (let sp = 0; sp < 5; sp++) {
              const sa = sp * 1.25 + this.worldTime * 9.0 + c.frameIdx;
              const slen = (isHvy ? 0.42 : 0.24) * (0.4 + fade * 0.8);
              const sEnd = [p1[0] + Math.cos(sa) * slen, p1[1] + Math.sin(sa * 1.7) * slen * 0.65, p1[2] + Math.sin(sa) * slen];
              pushLine(bloomLines, p1, sEnd, 1.0, 0.72, 0.30, fade * 0.85);
            }
          }
        } else {
          // Sleek metallic 3D interceptor missiles with vapor ribbon + pinpoint motor flare + flak bursts on misses
          const shots = Math.min(14, Math.max(3, a.shots || 6));
          const hits = Math.round((shots * (a.hits || 0)) / Math.max(1, a.shots || 1));
          const rng = Ships3D.mulberry32(Ships3D.hashString(`${c.frameIdx}:${a.attackerId}:${a.targetId}`));
          const dx = p1[0] - p0[0], dz = p1[2] - p0[2];
          const len = Math.hypot(dx, dz) || 1;
          const px = -dz / len, pz = dx / len;
          for (let s = 0; s < shots; s++) {
            const isHit = s < hits;
            const stT = clamp((t - (s / shots) * 0.22) / 0.58, 0, 1);
            if (stT <= 0 || stT >= 1) continue;
            const arcSide = (s % 2 === 0 ? 1 : -1) * (0.6 + rng() * 1.4);
            const arcUp = 0.5 + rng() * 1.1;
            const missX = isHit ? 0 : (rng() - 0.5) * 3.4;
            const missZ = isHit ? 0 : (rng() - 0.5) * 3.4;
            const mid = [(p0[0] + p1[0]) * 0.5 + px * arcSide, Math.max(p0[1], p1[1]) + arcUp, (p0[2] + p1[2]) * 0.5 + pz * arcSide];
            const end = [p1[0] + missX, p1[1] + (isHit ? 0 : (rng() - 0.5) * 1.4), p1[2] + missZ];
            const at = (u) => {
              const v = 1 - u;
              const cork = isHit ? 0 : Math.sin(u * 16 + s) * 0.35 * u;
              return [v * v * p0[0] + 2 * v * u * mid[0] + u * u * end[0] + px * cork, v * v * p0[1] + 2 * v * u * mid[1] + u * u * end[1], v * v * p0[2] + 2 * v * u * mid[2] + u * u * end[2] + pz * cork];
            };
            const head = at(stT), tail = at(Math.max(0, stT - 0.19));
            const nozzle = at(Math.max(0, stT - 0.025));
            const ry = Math.atan2(head[0] - tail[0], head[2] - tail[2]);
            props.push({ kind: "missile", x: head[0], y: head[1], z: head[2], ry, scale: 0.68, color: "#cbd5e1" });
            // Tapering translucent exhaust vapor trail + pinpoint white-amber motor flare
            pushVolumetricBeam(trisAdd, tail, nozzle, 0.014, 0.72, 0.68, 0.64, isHit ? 0.36 : 0.24);
            pushSparkStar(bloomTris, nozzle[0], nozzle[1], nozzle[2], 0.075, 1.0, 0.78, 0.42, 0.92);
            // Crisp point-defense flak burst puffs along ECM-jammed miss paths
            if (!isHit && stT > 0.38 && s % 2 === 0) {
              const fp = at(Math.min(0.95, stT - 0.08));
              pushSparkStar(bloomTris, fp[0], fp[1], fp[2], 0.11, 1.0, 0.68, 0.32, 0.65);
            }
            if (s < 2) lights.push({ x: head[0], y: head[1], z: head[2], radius: 3.5, r: 1.0, g: 0.72, b: 0.32, intensity: 1.4 });
          }
        }
      }

      // 3D tumbling wreckage chunks
      for (const w of this.wrecks) props.push(w);

      // Realistic explosions & Starbase reactor collapse (fireball core + ballistic sparks + faint compression wave)
      for (const s of this.shockwaves) {
        const f = s.life / s.maxLife;
        const r = lerp(s.r, s.maxR, easeOut(f));
        const a = 1 - f;
        // Faint translucent dust/compression wave ring (no opaque neon Tron frisbees!)
        pushRing3D(lines, s.x, s.y, s.z, r, 56, 0.88, 0.72, 0.52, a * (s.isPraxis ? 0.34 : 0.24));
        pushRing3D(bloomLines, s.x, s.y + 0.03, s.z, r * 0.86, 48, 0.96, 0.58, 0.26, a * (s.isPraxis ? 0.28 : 0.18));

        const fireFade = Math.max(0, 1 - f * (s.isPraxis ? 1.15 : 1.45));
        if (fireFade > 0.02) {
          const coreR = (s.isPraxis ? 1.55 : 0.56) * (0.48 + easeOut(f) * 0.85);
          // Soft radial-falloff plasma cloud: blinding white-yellow core + billowing orange outer plumes
          pushFireballDiscs(bloomTris, s.x, s.y + 0.22, s.z, coreR * 0.52, 1.0, 0.94, 0.78, fireFade * 0.78);
          pushFireballDiscs(trisAdd, s.x, s.y + 0.22, s.z, coreR, 1.0, 0.44, 0.12, fireFade * 0.58);
          if (s.isPraxis) {
            pushFireballDiscs(trisAdd, s.x - 0.52, s.y + 0.34, s.z + 0.36, coreR * 0.65, 1.0, 0.36, 0.08, fireFade * 0.48);
            pushFireballDiscs(trisAdd, s.x + 0.58, s.y + 0.12, s.z - 0.30, coreR * 0.60, 0.96, 0.48, 0.14, fireFade * 0.44);
          }
          // High-velocity thin ballistic white-amber sparks shooting radially in 3D
          const nSparks = s.isPraxis ? 18 : 8;
          for (let k = 0; k < nSparks; k++) {
            const ang = (k / nSparks) * Math.PI * 2 + (k % 3) * 0.22;
            const elev = ((k % 5) - 2) * 0.26;
            const spStart = (s.isPraxis ? 0.6 : 0.2) + f * (s.isPraxis ? 3.2 : 1.2);
            const spEnd = spStart + (s.isPraxis ? 0.95 : 0.42) * fireFade;
            const ca = Math.cos(ang), sa = Math.sin(ang);
            pushLine(
              bloomLines,
              [s.x + ca * spStart, s.y + 0.24 + elev * spStart, s.z + sa * spStart],
              [s.x + ca * spEnd, s.y + 0.24 + elev * spEnd, s.z + sa * spEnd],
              1.0, 0.78, 0.42, fireFade * 0.9
            );
          }
        }
        lights.push({
          x: s.x, y: s.y + (s.isPraxis ? 0.9 : 0.5), z: s.z,
          radius: s.isPraxis ? 14 : 6.5, r: 1.0, g: 0.62, b: 0.26,
          intensity: (s.isPraxis ? 4.4 : 2.2) * a,
        });
      }

      // 3D Shield Dome wireframe rings
      for (const sd of this.shieldDomes) {
        const f = sd.life / sd.maxLife;
        const [sx, sy, sz] = gridToWorld(sd.gx, sd.gy, 0.36);
        const rad = (sd.broke ? 0.95 + f * 1.15 : 0.78 + f * 0.22);
        pushRing3D(bloomLines, sx, sy, sz, rad, 24, 0.25, 0.84, 1.0, (1 - f) * 0.9);
        pushRing3D(bloomLines, sx, sy + rad * 0.45, sz, rad * 0.82, 20, 0.25, 0.84, 1.0, (1 - f) * 0.75);
        pushRing3D(bloomLines, sx, sy - rad * 0.45, sz, rad * 0.82, 20, 0.25, 0.84, 1.0, (1 - f) * 0.75);
      }

      const shadowExtent = this.camMode === "focus" ? 4.5 : this.camMode === "chase" ? 7.8 : 11.8;
      const vp = this.scene.render({
        eye, target: this.tgtCur, up: [0, 1, 0], fovRad: this.camMode === "chase" ? 0.78 : 0.68,
        shadowExtent,
        planet: planetPreset(this.compiled.replay.planet_name),
        keyDir: [0.68, 0.72, 0.48],
        timeSec: this.worldTime,
        ships, props, lines, trisAdd, bloomLines, bloomTris, lights,
      });

      // 2D Projected Tactical HUD Labels & Callouts (with gentle anti-overlap stagger)
      const hctx = this.hudCtx;
      hctx.setTransform(this.dpr, 0, 0, this.dpr, 0, 0);
      hctx.clearRect(0, 0, this.viewW, this.viewH);
      this.lastHits = [];
      const placed = [];
      for (const sl of stackLabels) {
        const p = projectPoint(vp, sl.wx, sl.wy, sl.wz, this.viewW, this.viewH);
        if (!p) continue;
        this.lastHits.push({ stackId: sl.st.stack_id, x: p.x, y: p.y + 18, r: 28 });
        if (!this.showLabels) continue;
        const clean = String(sl.st.design.name || "Ship").replace(/\s*\([^)]*\)\s*$/, "").trim();
        const short = clean.length > 14 ? clean.split(" ")[0].slice(0, 13) : clean;
        const label = sl.st.count > 1 ? `${short} ×${sl.st.count}` : short;
        hctx.font = "bold 10.5px ui-monospace, monospace";
        const tw = hctx.measureText(label).width;
        let lx = clamp(p.x, tw * 0.5 + 8, this.viewW - tw * 0.5 - 8);
        let ly = p.y;
        for (const q of placed) {
          if (Math.abs(lx - q.x) < (tw + q.w) * 0.5 + 6 && Math.abs(ly - q.y) < 22) {
            ly = q.y - 23;
          }
        }
        placed.push({ x: lx, y: ly, w: tw });
        hctx.fillStyle = "rgba(4, 9, 18, 0.72)";
        hctx.beginPath();
        hctx.roundRect(lx - tw * 0.5 - 5, ly - 10, tw + 10, 14, 4);
        hctx.fill();
        hctx.textAlign = "center";
        hctx.fillStyle = sl.isSel ? "#fef3c7" : "#e2e8f0";
        hctx.fillText(label, lx, ly + 0.5);
        const bw = 38;
        hctx.fillStyle = "rgba(2,6,14,0.88)";
        hctx.fillRect(lx - bw / 2, ly + 5, bw, 3);
        hctx.fillRect(lx - bw / 2, ly + 9, bw, 3);
        if (sl.st.max_shields > 0) {
          hctx.fillStyle = "#38bdf8";
          hctx.fillRect(lx - bw / 2, ly + 5, bw * clamp(sl.st.shields / sl.st.max_shields, 0, 1), 3);
        }
        hctx.fillStyle = "#f59e0b";
        hctx.fillRect(lx - bw / 2, ly + 9, bw * clamp(sl.st.armor / Math.max(1, sl.st.max_armor), 0, 1), 3);
      }
      if (this.showLabels) {
        for (const c of this.callouts) {
          const p = projectPoint(vp, c.wx, c.wy, c.wz, this.viewW, this.viewH);
          if (!p) continue;
          const a = 1 - Math.pow(c.life / c.maxLife, 1.8);
          hctx.save();
          hctx.globalAlpha = a;
          hctx.font = c.big ? "bold 14px ui-monospace, monospace" : "bold 11.5px ui-monospace, monospace";
          hctx.textAlign = "center";
          hctx.strokeStyle = "rgba(2,6,14,0.92)";
          hctx.lineWidth = 3.5;
          hctx.strokeText(c.text, p.x, p.y);
          hctx.fillStyle = c.color;
          hctx.fillText(c.text, p.x, p.y);
          hctx.restore();
        }
      }
    }

    /* ---------- Sidebar, Log & Momentum Ribbon ---------- */
    _renderLogDom() {
      const list = document.getElementById("log-list");
      list.innerHTML = this.compiled.frames.map((fr) => {
        const cls = fr.evKind === "round" ? "log-row round" : fr.hasKills ? "log-row kill" : "log-row";
        return `<div class="${cls}" data-frame-idx="${fr.idx}" data-ev-kind="${fr.evKind}" data-has-kills="${fr.hasKills ? 1 : 0}">${escHtml(fr.text)}</div>`;
      }).join("");
      list.querySelectorAll(".log-row").forEach((el) => el.addEventListener("click", () => { this.setPlaying(false); this.seekFrame(Number(el.dataset.frameIdx)); }));
      this.setLogFilter(this.logFilter);
    }

    _drawMomentum() {
      if (!this.compiled || !this.momW) return;
      const ctx = this.momCtx, w = this.momW, h = this.momH;
      ctx.setTransform(this.dpr || 1, 0, 0, this.dpr || 1, 0, 0);
      ctx.clearRect(0, 0, w, h);
      const eids = this.compiled.empireIds, pts = this.compiled.momentumPoints;
      if (eids.length >= 2 && pts.length) {
        const e1 = eids[0], e2 = eids[1];
        ctx.beginPath(); ctx.moveTo(0, 0);
        for (const p of pts) ctx.lineTo(p.tNorm * w, ((p.totals[e1] + p.totals[e2]) > 0 ? p.totals[e1] / (p.totals[e1] + p.totals[e2]) : 0.5) * h);
        ctx.lineTo(w, h); ctx.lineTo(0, h); ctx.closePath(); ctx.fillStyle = "rgba(251,113,133,0.36)"; ctx.fill();
        ctx.beginPath(); ctx.moveTo(0, 0);
        for (const p of pts) ctx.lineTo(p.tNorm * w, ((p.totals[e1] + p.totals[e2]) > 0 ? p.totals[e1] / (p.totals[e1] + p.totals[e2]) : 0.5) * h);
        ctx.lineTo(w, 0); ctx.closePath(); ctx.fillStyle = "rgba(56,189,248,0.38)"; ctx.fill();
        for (const p of pts) {
          if (!p.hasKills) continue;
          ctx.strokeStyle = "rgba(253,224,71,0.75)";
          ctx.beginPath(); ctx.moveTo(p.tNorm * w, 0); ctx.lineTo(p.tNorm * w, 6); ctx.stroke();
        }
      }
      const prog = this.playMode === "choreo" ? this.simTime / Math.max(0.01, this.compiled.totalDuration) : this.frameIdx / Math.max(1, this.compiled.frames.length - 1);
      ctx.strokeStyle = "#fde68a"; ctx.lineWidth = 2;
      ctx.beginPath(); ctx.moveTo(clamp(prog, 0, 1) * w, 0); ctx.lineTo(clamp(prog, 0, 1) * w, h); ctx.stroke();
    }

    _syncUi() {
      if (!this.compiled) return;
      const fr = this.compiled.frames[this.frameIdx];
      if (!fr) return;
      const frac = this.playMode === "choreo" ? this.simTime / Math.max(0.01, this.compiled.totalDuration) : this.frameIdx / Math.max(1, this.compiled.frames.length - 1);
      document.getElementById("vcr-scrubber").value = String(Math.round(clamp(frac, 0, 1) * 1000));
      document.getElementById("step-label").textContent = this.playMode === "choreo"
        ? `Rd ${fr.round} • ${this.simTime.toFixed(1)}s / ${this.compiled.totalDuration.toFixed(1)}s`
        : `Rd ${fr.round} • Step ${this.frameIdx}/${this.compiled.frames.length - 1}`;

      const byEmp = new Map();
      for (const st of fr.stacks.values()) {
        const p = byEmp.get(st.empire_id) || { alive: 0, init: 0 };
        p.alive += st.count; p.init += st.initial_count; byEmp.set(st.empire_id, p);
      }
      document.getElementById("force-tally").innerHTML = [...byEmp.entries()].sort((a, b) => a[0] - b[0]).map(([eid, c]) => {
        const col = empColor(eid);
        return `<span class="tally-pill" style="border-color:${col};"><span class="dot" style="background:${col};"></span>Emp #${eid}: <strong>${c.alive}</strong>/${c.init}</span>`;
      }).join("");

      const sb = document.getElementById("salvage-banner");
      if (this.frameIdx >= this.compiled.frames.length - 1 && this.camMode !== "hangar") {
        const sal = this.compiled.replay.salvage || {};
        sb.textContent = `Winner: ${this.compiled.replay.winner_empire ? `Emp #${this.compiled.replay.winner_empire}` : "Draw"} • Salvage I:${sal.ironium || 0} B:${sal.boranium || 0} G:${sal.germanium || 0}`;
        sb.classList.add("show");
      } else sb.classList.remove("show");

      const sorted = [...fr.stacks.values()].sort((a, b) => a.empire_id - b.empire_id || a.stack_id - b.stack_id);
      document.getElementById("roster-count-lbl").textContent = `${sorted.length} stacks`;
      const rel = document.getElementById("roster-list");
      rel.innerHTML = sorted.map((st) => {
        const col = empColor(st.empire_id);
        const tot = Math.max(1, st.max_shields + st.max_armor);
        return `<button type="button" class="roster-item ${st.stack_id === this.selectedStackId ? "selected" : ""} ${st.count <= 0 ? "dead" : st.disengaged ? "warp" : ""}" data-sid="${st.stack_id}">
          <span class="dot" style="background:${col};"></span>
          <span class="roster-name">#${st.stack_id} ${escHtml(st.design.name)}</span>
          <span class="roster-count">${st.disengaged ? "WARP" : `${st.count}/${st.initial_count}`}</span>
          <span class="roster-bar"><span class="shd" style="width:${Math.round((st.shields / tot) * 100)}%"></span><span class="arm" style="width:${Math.round((st.armor / tot) * 100)}%"></span></span>
        </button>`;
      }).join("");
      rel.querySelectorAll("[data-sid]").forEach((b) => b.addEventListener("click", () => {
        this.selectedStackId = Number(b.dataset.sid);
        if (this.camMode === "focus") this.orbitGoal.dist = this.getFocusDistForStack(this.selectedStackId);
        this._syncUi();
      }));

      const st = fr.stacks.get(this.selectedStackId);
      const ie = document.getElementById("inspector-card"), ib = document.getElementById("insp-badge");
      if (st) {
        const prof = this.compiled.profiles.get(st.stack_id);
        const col = empColor(st.empire_id);
        ib.innerHTML = `<span class="tag-badge" style="border-color:${col};color:${col};">Emp #${st.empire_id}</span>`;
        const pills = (st.design.slots || []).filter((sl) => sl.count > 0 && sl.component).map((sl) => `<span class="comp-pill">${sl.count}× ${escHtml(sl.component)}</span>`).join("");
        ie.innerHTML = `
          <div class="insp-head"><strong>#${st.stack_id} ${escHtml(st.design.name)}</strong><span style="display:flex;gap:4px;">${prof.hasJammer ? `<span class="tag-badge ecm">ECM</span>` : ""}${st.has_shield_regen ? `<span class="tag-badge rs">RS</span>` : ""}</span></div>
          <div class="insp-meta">${escHtml(st.design.hull)} • ${st.count}/${st.initial_count} ships • Spd ${st.battle_speed.toFixed(2)} • R${prof.maxRange} • ${st.kills_scored} kills</div>
          <div class="hp-row"><span style="color:#7dd3fc;">SHD ${st.shields}</span><div class="hp-track"><div class="hp-fill shd" style="width:${st.max_shields > 0 ? Math.round((st.shields / st.max_shields) * 100) : 0}%"></div></div></div>
          <div class="hp-row"><span style="color:#fbbf24;">ARM ${st.armor}</span><div class="hp-track"><div class="hp-fill arm" style="width:${st.max_armor > 0 ? Math.round((st.armor / st.max_armor) * 100) : 0}%"></div></div></div>
          <div class="comp-pills">${pills}</div>`;
      } else { ib.innerHTML = ""; }

      document.querySelectorAll("#log-list .log-row").forEach((r) => r.classList.toggle("active", Number(r.dataset.frameIdx) === this.frameIdx));
      this._drawMomentum();
    }
  }

  window.addEventListener("DOMContentLoaded", () => {
    window.Vcr3D.app = new Vcr3DApp();
  });
})();
