/* Next-Gen Battle VCR Prototype Engine:
 * - Dual timeline: Real-Time Choreography (concurrent move splines, staggered fire beats,
 *   auto-compressed closing rounds, Director Slow-Mo) + discrete Step Debugger.
 * - 3D Perspective Holo-Table camera (morphs smoothly between 3D Holo, Top-Down 2D & Director Cam).
 * - Procedural rotating 3D planet / deep-space nebula backdrop.
 * - Half-resolution offscreen HDR Bloom pass (fast on ARM/Pi, zero ctx.filter blur).
 * - Living squadron formations, WYSIWYG hardpoints, independent turrets, ECM chaff corkscrews,
 *   hexagonal Fresnel shield shatter, hull-split debris, persistent salvage & Starbase Praxis shockwave.
 * - Momentum Tug-of-War Ribbon, Threat Heatmap, WebAudio trigger sync & MediaRecorder .webm export.
 */
(function () {
  "use strict";

  const { ShipArt, AudioEngine } = window.VcrProto;
  const { mulberry32, hashString, buildDesignVisualProfile, buildFormation, activeSubShipCount, drawShip } = ShipArt;

  const EMPIRE_COLORS = {
    1: "#38bdf8",
    2: "#fb7185",
    3: "#a78bfa",
    4: "#34d399",
    5: "#fbbf24",
    6: "#f472b6",
  };
  const FALLBACK_COLORS = ["#38bdf8", "#fb7185", "#a78bfa", "#34d399", "#fbbf24", "#f472b6"];

  function empireColor(eid) {
    return EMPIRE_COLORS[eid] || FALLBACK_COLORS[Math.abs(Number(eid || 0)) % FALLBACK_COLORS.length];
  }

  function clamp(v, lo, hi) {
    return Math.max(lo, Math.min(hi, v));
  }

  function lerp(a, b, t) {
    return a + (b - a) * t;
  }

  function easeInOutCubic(t) {
    return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
  }

  function easeOutCubic(t) {
    return 1 - Math.pow(1 - t, 3);
  }

  function lerpAngle(a, b, t) {
    let d = ((b - a + Math.PI * 3) % (Math.PI * 2)) - Math.PI;
    return a + d * t;
  }

  function escHtml(s) {
    return String(s ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function classifyBeamStyle(weaponName) {
    const n = String(weaponName || "").toLowerCase();
    if (n.includes("sapper")) return "sapper";
    if (n.includes("gatling") || n.includes("mini gun") || n.includes("mini-gun") || n.includes("mutha")) return "gatling";
    if (
      n.includes("disruptor") ||
      n.includes("phaser") ||
      n.includes("blaster") ||
      n.includes("pulverizer") ||
      n.includes("blunderbuss")
    ) {
      return "heavy";
    }
    return "laser";
  }

  function beamPalette(style) {
    if (style === "sapper") return { core: "#ecfeff", glow: "#38bdf8", accent: "#06b6d4" };
    if (style === "gatling") return { core: "#fef9c3", glow: "#f59e0b", accent: "#fb923c" };
    if (style === "heavy") return { core: "#ffffff", glow: "#f43f5e", accent: "#fb7185" };
    return { core: "#ffe4e6", glow: "#f43f5e", accent: "#e11d48" };
  }

  /* ---------- Discrete Frame Compiler (100% exact Stars! BattleEvent order) ---------- */
  function cloneStacks(map) {
    const out = new Map();
    for (const [k, v] of map.entries()) out.set(k, { ...v });
    return out;
  }

  function applyRsRegen(map) {
    const regenIds = [];
    for (const st of map.values()) {
      if (st.count > 0 && !st.disengaged && st.has_shield_regen) {
        const cap = st.shields_per_ship * st.count;
        if (cap > st.shields) {
          const gain = Math.max(1, Math.floor(cap / 10));
          st.shields = Math.min(cap, st.shields + gain);
          regenIds.push({ stackId: st.stack_id, gain });
        }
      }
    }
    return regenIds;
  }

  function compileBattle(replay) {
    const profiles = new Map();
    const formations = new Map();
    const initStacks = new Map();

    for (const s of replay.initial_stacks || []) {
      const profile = buildDesignVisualProfile(s.design, s.stack_id);
      profiles.set(s.stack_id, profile);
      formations.set(s.stack_id, buildFormation(profile, s.count));
      const dx = 4.5 - s.start_x;
      const dy = 4.5 - s.start_y;
      initStacks.set(s.stack_id, {
        stack_id: s.stack_id,
        empire_id: s.empire_id,
        design: s.design,
        count: s.count,
        initial_count: s.count,
        x: s.start_x,
        y: s.start_y,
        facing: dx !== 0 || dy !== 0 ? Math.atan2(dx, -dy) : s.start_x >= 5 ? -Math.PI / 2 : Math.PI / 2,
        shields: s.max_shields,
        max_shields: s.max_shields,
        shields_per_ship: s.shields_per_ship || (s.count > 0 ? Math.round((s.max_shields || 0) / s.count) : 0),
        has_shield_regen: Boolean(s.has_shield_regen),
        armor: s.max_armor,
        max_armor: s.max_armor,
        battle_speed: Number(s.battle_speed || 0),
        disengaged: false,
        kills_scored: 0,
        dmg_dealt: 0,
        destroyed_round: null,
      });
    }

    const frames = [
      {
        idx: 0,
        round: 0,
        evKind: "deploy",
        hasKills: false,
        stacks: initStacks,
        action: null,
        text: "Deployment — battle stations",
      },
    ];

    let cur = initStacks;
    let round = 0;
    const events = replay.events || [];
    const stackTag = (m, sid) => {
      const st = m.get(sid);
      return st?.design?.name ? `#${sid} ${st.design.name}` : `#${sid}`;
    };

    for (let i = 0; i < events.length; i++) {
      const ev = events[i];
      const next = cloneStacks(cur);
      let evKind = "other";
      let hasKills = false;
      let action = null;
      let text = "";

      if (ev.RoundStart) {
        evKind = "round";
        round = ev.RoundStart.round;
        const regen = round > 1 ? applyRsRegen(next) : [];
        action = { kind: "round", round, regen };
        text = `--- Round ${round}${regen.length ? ` (RS regen ×${regen.length})` : ""} ---`;
      } else if (ev.Move) {
        evKind = "move";
        const { stack_id, to_x, to_y } = ev.Move;
        const st = next.get(stack_id);
        if (st) {
          const fromX = st.x;
          const fromY = st.y;
          st.x = to_x;
          st.y = to_y;
          if (to_x !== fromX || to_y !== fromY) st.facing = Math.atan2(to_x - fromX, -(to_y - fromY));
          action = { kind: "move", stackId: stack_id, empireId: st.empire_id, fromX, fromY, toX: to_x, toY: to_y };
        }
        text = `Move ${stackTag(next, stack_id)} → (${to_x}, ${to_y})`;
      } else if (ev.FireBeam) {
        evKind = "beam";
        const { attacker, target, weapon_name, shield_dmg, armor_dmg, kills } = ev.FireBeam;
        const a = next.get(attacker);
        const t = next.get(target);
        const prevT = cur.get(target);
        hasKills = (kills || 0) > 0;
        const prevShd = prevT ? prevT.shields : 0;
        const prevArm = prevT ? prevT.armor : 0;
        const prevCnt = prevT ? prevT.count : 0;
        if (a) {
          a.kills_scored += kills || 0;
          a.dmg_dealt += (shield_dmg || 0) + (armor_dmg || 0);
          if (t && (t.x !== a.x || t.y !== a.y)) a.facing = Math.atan2(t.x - a.x, -(t.y - a.y));
        }
        let shieldBroke = false;
        let stackWiped = false;
        if (t) {
          t.shields = Math.max(0, t.shields - (shield_dmg || 0));
          t.armor = Math.max(0, t.armor - (armor_dmg || 0));
          t.count = Math.max(0, t.count - (kills || 0));
          shieldBroke = prevShd > 0 && t.shields === 0;
          if (t.count === 0) {
            t.shields = 0;
            if (t.destroyed_round === null) t.destroyed_round = round;
            stackWiped = prevCnt > 0;
          }
        }
        if (a && t) {
          action = {
            kind: "beam",
            beamStyle: classifyBeamStyle(weapon_name),
            attackerId: attacker,
            targetId: target,
            attackerEmpire: a.empire_id,
            targetEmpire: t.empire_id,
            fromX: a.x,
            fromY: a.y,
            toX: t.x,
            toY: t.y,
            weaponName: weapon_name,
            shieldDmg: shield_dmg || 0,
            armorDmg: armor_dmg || 0,
            kills: kills || 0,
            prevShd,
            prevArm,
            prevCnt,
            afterCnt: t.count,
            shieldBroke,
            stackWiped,
            targetHullClass: profiles.get(target)?.hullClass || "escort",
          };
        }
        text = `Beam ${stackTag(next, attacker)} → ${stackTag(next, target)} [${weapon_name}]: shd -${shield_dmg || 0}, arm -${armor_dmg || 0}${kills ? `, ${kills} KILL` : ""}`;
      } else if (ev.FireTorpedo) {
        evKind = "torp";
        const { attacker, target, weapon_name, shots, hits, shield_dmg, armor_dmg, kills } = ev.FireTorpedo;
        const a = next.get(attacker);
        const t = next.get(target);
        const prevT = cur.get(target);
        hasKills = (kills || 0) > 0;
        const prevShd = prevT ? prevT.shields : 0;
        const prevArm = prevT ? prevT.armor : 0;
        const prevCnt = prevT ? prevT.count : 0;
        if (a) {
          a.kills_scored += kills || 0;
          a.dmg_dealt += (shield_dmg || 0) + (armor_dmg || 0);
          if (t && (t.x !== a.x || t.y !== a.y)) a.facing = Math.atan2(t.x - a.x, -(t.y - a.y));
        }
        let shieldBroke = false;
        let stackWiped = false;
        if (t) {
          t.shields = Math.max(0, t.shields - (shield_dmg || 0));
          t.armor = Math.max(0, t.armor - (armor_dmg || 0));
          t.count = Math.max(0, t.count - (kills || 0));
          shieldBroke = prevShd > 0 && t.shields === 0;
          if (t.count === 0) {
            t.shields = 0;
            if (t.destroyed_round === null) t.destroyed_round = round;
            stackWiped = prevCnt > 0;
          }
        }
        if (a && t) {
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
            shots: shots || 0,
            hits: hits || 0,
            shieldDmg: shield_dmg || 0,
            armorDmg: armor_dmg || 0,
            kills: kills || 0,
            prevShd,
            prevArm,
            prevCnt,
            afterCnt: t.count,
            shieldBroke,
            stackWiped,
            targetHullClass: profiles.get(target)?.hullClass || "escort",
            targetHasJammer: Boolean(profiles.get(target)?.hasJammer),
          };
        }
        text = `Torp ${stackTag(next, attacker)} → ${stackTag(next, target)} [${weapon_name}]: ${hits}/${shots} hits, shd -${shield_dmg || 0}, arm -${armor_dmg || 0}${kills ? `, ${kills} KILL` : ""}`;
      } else if (ev.Disengage) {
        evKind = "disengage";
        const sid = ev.Disengage.stack_id;
        const st = next.get(sid);
        if (st) {
          st.disengaged = true;
          action = { kind: "disengage", stackId: sid, empireId: st.empire_id, x: st.x, y: st.y };
        }
        text = `Stack ${stackTag(next, sid)} disengaged via Warp!`;
      } else if (ev.BattleEnd) {
        evKind = "end";
        applyRsRegen(next);
        action = { kind: "end", winner: ev.BattleEnd.winner_empire, salvage: ev.BattleEnd.salvage };
        text = `Battle Over — Winner: ${ev.BattleEnd.winner_empire ? `Empire #${ev.BattleEnd.winner_empire}` : "Draw"}`;
      }

      frames.push({ idx: i + 1, round, evKind, hasKills, stacks: next, action, text });
      cur = next;
    }

    // Build Real-Time Choreography timeline (clips grouped by round, concurrent moves, staggered combat).
    const clips = [];
    let cursor = 0.25;
    let firstBloodUsed = false;
    let i = 1;
    while (i < frames.length) {
      const f = frames[i];
      if (f.evKind === "round") {
        // Group all events belonging to this round
        const roundFrames = [];
        let j = i + 1;
        while (j < frames.length && frames[j].evKind !== "round" && frames[j].evKind !== "end") {
          roundFrames.push(frames[j]);
          j++;
        }
        const hasCombat = roundFrames.some((rf) => rf.evKind === "beam" || rf.evKind === "torp" || rf.evKind === "disengage");
        const roundStartT = cursor;
        clips.push({
          kind: "round",
          frameIdx: f.idx,
          round: f.round,
          tStart: cursor,
          tEnd: cursor + (f.action?.regen?.length ? 0.55 : 0.14),
          action: f.action,
        });
        cursor += f.action?.regen?.length ? 0.22 : 0.08;

        // Partition into concurrent Move wave(s) and staggered combat beats
        let k = 0;
        while (k < roundFrames.length) {
          if (roundFrames[k].evKind === "move") {
            const moveDur = hasCombat ? 0.48 : 0.34;
            const waveStart = cursor;
            while (k < roundFrames.length && roundFrames[k].evKind === "move") {
              const mf = roundFrames[k];
              clips.push({
                kind: "move",
                frameIdx: mf.idx,
                round: mf.round,
                tStart: waveStart,
                tEnd: waveStart + moveDur,
                action: mf.action,
              });
              k++;
            }
            cursor = waveStart + moveDur + 0.06;
          } else {
            // Fire / Disengage beat
            const cf = roundFrames[k];
            const act = cf.action || {};
            const dur =
              act.kind === "torp"
                ? 0.88
                : act.kind === "disengage"
                  ? 0.62
                  : act.beamStyle === "heavy"
                    ? 0.66
                    : act.beamStyle === "sapper"
                      ? 0.52
                      : 0.44;
            const impactFrac =
              act.kind === "torp"
                ? 0.66
                : act.beamStyle === "heavy"
                  ? 0.3
                  : act.kind === "disengage"
                    ? 0.15
                    : 0.18;

            let slowMoReason = null;
            if (act.kind === "beam" || act.kind === "torp") {
              if (act.stackWiped && act.targetHullClass === "starbase") {
                slowMoReason = "STARBASE CRITICAL COLLAPSE";
              } else if (!firstBloodUsed && act.kills > 0) {
                firstBloodUsed = true;
                slowMoReason = "FIRST BLOOD";
              } else if (act.stackWiped && act.targetHullClass === "capital") {
                slowMoReason = "CAPITAL DESTROYED";
              } else if (act.kills >= 4) {
                slowMoReason = `${act.kills}-SHIP BROADSIDE`;
              }
            }

            clips.push({
              kind: act.kind || "other",
              frameIdx: cf.idx,
              round: cf.round,
              tStart: cursor,
              tEnd: cursor + dur,
              impactTime: cursor + dur * impactFrac,
              action: act,
              slowMoReason,
              roundStartT,
            });
            // Slightly overlap non-starbase consecutive shots so fleet battles feel cinematic!
            const step = slowMoReason ? dur * 0.92 : act.kind === "torp" ? 0.34 : 0.28;
            cursor += step;
            k++;
          }
        }
        // Let last shot in the round finish cleanly
        const maxEnd = clips.reduce((m, c) => Math.max(m, c.tEnd), cursor);
        cursor = maxEnd + (hasCombat ? 0.18 : 0.06);
        i = j;
      } else if (f.evKind === "end") {
        clips.push({
          kind: "end",
          frameIdx: f.idx,
          round: f.round,
          tStart: cursor,
          tEnd: cursor + 1.6,
          action: f.action,
        });
        cursor += 1.6;
        i++;
      } else {
        i++;
      }
    }

    const totalDuration = Math.max(1.0, cursor);
    const empireIds = [...new Set((replay.initial_stacks || []).map((s) => s.empire_id))].sort((a, b) => a - b);

    // Precompute Momentum Tug-of-War samples across frames
    const maxPowerByEmp = {};
    const momentumPoints = frames.map((fr) => {
      const totals = {};
      for (const eid of empireIds) totals[eid] = 0;
      for (const st of fr.stacks.values()) {
        if (st.count > 0 && !st.disengaged) {
          totals[st.empire_id] = (totals[st.empire_id] || 0) + st.shields + st.armor;
        }
      }
      for (const eid of empireIds) {
        maxPowerByEmp[eid] = Math.max(maxPowerByEmp[eid] || 1, totals[eid]);
      }
      return {
        frameIdx: fr.idx,
        round: fr.round,
        hasKills: fr.hasKills,
        totals,
        tNorm: 0,
      };
    });
    const frameTimeMap = new Map();
    frameTimeMap.set(0, 0);
    for (const c of clips) frameTimeMap.set(c.frameIdx, c.tStart);
    for (const mp of momentumPoints) {
      const t = frameTimeMap.get(mp.frameIdx);
      mp.tNorm = clamp((t !== undefined ? t : (mp.frameIdx / Math.max(1, frames.length - 1)) * totalDuration) / totalDuration, 0, 1);
    }

    // Round jump targets in choreography time
    const roundTimes = [{ round: 0, time: 0, frameIdx: 0 }];
    for (const c of clips) {
      if (c.kind === "round") {
        roundTimes.push({ round: c.round, time: c.tStart, frameIdx: c.frameIdx });
      }
    }

    return {
      replay,
      profiles,
      formations,
      frames,
      clips,
      totalDuration,
      empireIds,
      momentumPoints,
      roundTimes,
      frameTimeMap,
    };
  }

  /* ---------- Planet Biome Generator (seeded from planet_name) ---------- */
  function planetBiome(name) {
    const n = String(name || "").toLowerCase();
    if (n.includes("rust") || n.includes("mars") || n.includes("red") || n.includes("beacon")) {
      return {
        baseA: "#8a4224",
        baseB: "#c87342",
        land: "#5e2915",
        cloud: "rgba(255, 224, 194, 0.22)",
        atmo: "rgba(251, 146, 60, 0.52)",
        city: "#fde68a",
      };
    }
    if (n.includes("lambda") || n.includes("ice") || n.includes("psi") || n.includes("tauri")) {
      return {
        baseA: "#164e63",
        baseB: "#38bdf8",
        land: "#0f766e",
        cloud: "rgba(224, 242, 254, 0.28)",
        atmo: "rgba(103, 232, 249, 0.56)",
        city: "#a7f3d0",
      };
    }
    const h = hashString(name);
    const palettes = [
      { baseA: "#0c4a6e", baseB: "#0284c7", land: "#15803d", cloud: "rgba(241, 245, 249, 0.26)", atmo: "rgba(56, 189, 248, 0.58)", city: "#fde68a" },
      { baseA: "#3b0764", baseB: "#7e22ce", land: "#4c1d95", cloud: "rgba(243, 232, 255, 0.2)", atmo: "rgba(192, 132, 252, 0.5)", city: "#67e8f9" },
      { baseA: "#7c2d12", baseB: "#ea580c", land: "#451a03", cloud: "rgba(254, 215, 170, 0.2)", atmo: "rgba(251, 146, 60, 0.45)", city: "#fef08a" },
    ];
    return palettes[h % palettes.length];
  }

  /* ---------- Main Controller ---------- */
  class VcrPrototypeApp {
    constructor() {
      this.canvas = document.getElementById("vcr-scene-canvas");
      this.ctx = this.canvas.getContext("2d");
      this.bloomCanvas = document.createElement("canvas");
      this.bloomCtx = this.bloomCanvas.getContext("2d");
      this.momCanvas = document.getElementById("vcr-momentum-canvas");
      this.momCtx = this.momCanvas.getContext("2d");

      this.audio = new AudioEngine();
      this.presets = window.VCR_PRESET_REPLAYS || [];
      this.currentPreset = null;
      this.compiled = null;

      this.playMode = "choreo"; // "choreo" | "step"
      this.camMode = "holo"; // "holo" | "top" | "director"
      this.playing = false;
      this.speed = 1;
      this.simTime = 0;
      this.frameIdx = 0;
      this.selectedStackId = null;
      this.showRange = true;
      this.showHeatmap = false;
      this.showCallouts = true;
      this.slowMoEnabled = true;
      this.logFilter = "all";

      // Camera state (damped toward target)
      this.cam = { pitch: 52, yaw: -20, zoom: 1.0, panX: 0, panY: 0 };
      this.camTarget = { pitch: 52, yaw: -20, zoom: 1.0, panX: 0, panY: 0 };
      this.userOrbiting = false;
      this.dragStart = null;
      this.shakeMag = 0;

      // Director bullet-time
      this.slowMoTimer = 0;
      this.slowMoLabel = "";
      this.triggeredClips = new Set();
      this.impactedClips = new Set();

      // Dynamic VFX pools
      this.particles = [];
      this.debris = [];
      this.shockwaves = [];
      this.shieldBursts = [];
      this.callouts = [];
      this.salvageField = [];
      this.warpStreaks = [];
      this.hitFlashByStack = new Map();
      this.turretAngles = new Map();

      // Backdrop stars
      const sRng = mulberry32(0xc0ffee42);
      this.stars = Array.from({ length: 190 }, () => ({
        x: sRng(),
        y: sRng(),
        r: 0.5 + sRng() * 1.4,
        tw: sRng() * 6.28,
        col: sRng() > 0.85 ? "#bae6fd" : sRng() > 0.9 ? "#fde68a" : "#e2e8f0",
        layer: 0.35 + sRng() * 0.65,
      }));

      // MediaRecorder state
      this.recorder = null;
      this.recChunks = [];
      this.isRecording = false;

      // Runtime loop
      this.lastTs = performance.now();
      this.uiSyncAccum = 0;
      this.worldTime = 0;
      this.stepAccum = 0;
      this.lastScreenHits = [];

      this._bindUi();
      this._resize();
      window.addEventListener("resize", () => this._resize());

      if (this.presets.length > 0) {
        this.loadPreset(this.presets[0].id, false);
        // Start paused on an iconic frame only? No, start playing in Choreography mode!
        this.setPlaying(true);
      }
      requestAnimationFrame((ts) => this._loop(ts));
    }

    /* ---------- UI Wiring ---------- */
    _bindUi() {
      const sel = document.getElementById("preset-select");
      for (const p of this.presets) {
        const opt = document.createElement("option");
        opt.value = p.id;
        opt.textContent = p.label;
        sel.appendChild(opt);
      }
      sel.addEventListener("change", () => this.loadPreset(sel.value, true));

      document.querySelectorAll("[data-play-mode]").forEach((btn) =>
        btn.addEventListener("click", () => this.setPlayMode(btn.dataset.playMode))
      );
      document.querySelectorAll("[data-cam-mode]").forEach((btn) =>
        btn.addEventListener("click", () => this.setCameraMode(btn.dataset.camMode))
      );
      document.querySelectorAll("[data-speed]").forEach((btn) =>
        btn.addEventListener("click", () => this.setSpeed(Number(btn.dataset.speed)))
      );
      document.querySelectorAll("[data-log-filter]").forEach((btn) =>
        btn.addEventListener("click", () => this.setLogFilter(btn.dataset.logFilter))
      );

      document.getElementById("btn-play").addEventListener("click", () => this.togglePlay());
      document.getElementById("btn-first").addEventListener("click", () => this.jumpStart());
      document.getElementById("btn-last").addEventListener("click", () => this.jumpEnd());
      document.getElementById("btn-prev").addEventListener("click", () => this.stepBy(-1));
      document.getElementById("btn-next").addEventListener("click", () => this.stepBy(1));
      document.getElementById("btn-prev-rd").addEventListener("click", () => this.jumpRound(-1));
      document.getElementById("btn-next-rd").addEventListener("click", () => this.jumpRound(1));

      document.getElementById("btn-toggle-range").addEventListener("click", (e) => {
        this.showRange = !this.showRange;
        e.currentTarget.classList.toggle("active", this.showRange);
      });
      document.getElementById("btn-toggle-heat").addEventListener("click", (e) => {
        this.showHeatmap = !this.showHeatmap;
        e.currentTarget.classList.toggle("active", this.showHeatmap);
      });
      document.getElementById("btn-toggle-callouts").addEventListener("click", (e) => {
        this.showCallouts = !this.showCallouts;
        e.currentTarget.classList.toggle("active", this.showCallouts);
      });
      document.getElementById("btn-toggle-slowmo").addEventListener("click", (e) => {
        this.slowMoEnabled = !this.slowMoEnabled;
        e.currentTarget.classList.toggle("active", this.slowMoEnabled);
      });
      document.getElementById("btn-reset-cam").addEventListener("click", () => this.resetCamera());

      document.getElementById("btn-sound").addEventListener("click", (e) => {
        const next = !this.audio.enabled;
        this.audio.setEnabled(next);
        e.currentTarget.textContent = next ? "Sound: On" : "Sound: Off";
        e.currentTarget.classList.toggle("active", next);
        if (next) this.audio.shieldHit(4.5);
      });

      document.getElementById("btn-record").addEventListener("click", () => this.toggleRecording());

      const scrubber = document.getElementById("vcr-scrubber");
      scrubber.addEventListener("input", () => {
        if (!this.compiled) return;
        const frac = Number(scrubber.value) / 1000;
        if (this.playMode === "choreo") {
          this.seekTime(frac * this.compiled.totalDuration);
        } else {
          this.seekFrame(Math.round(frac * (this.compiled.frames.length - 1)));
        }
      });

      // Momentum Ribbon click-to-seek
      const momWrap = document.getElementById("momentum-wrap");
      momWrap.addEventListener("click", (ev) => {
        if (!this.compiled) return;
        const rect = momWrap.getBoundingClientRect();
        const frac = clamp((ev.clientX - rect.left) / Math.max(1, rect.width), 0, 1);
        if (this.playMode === "choreo") {
          this.seekTime(frac * this.compiled.totalDuration);
        } else {
          this.seekFrame(Math.round(frac * (this.compiled.frames.length - 1)));
        }
      });

      // Canvas orbit / zoom / click-to-select
      this.canvas.addEventListener("pointerdown", (ev) => {
        this.dragStart = {
          x: ev.clientX,
          y: ev.clientY,
          yaw: this.camTarget.yaw,
          pitch: this.camTarget.pitch,
          moved: false,
        };
        this.canvas.setPointerCapture(ev.pointerId);
      });
      this.canvas.addEventListener("pointermove", (ev) => {
        if (!this.dragStart) return;
        const dx = ev.clientX - this.dragStart.x;
        const dy = ev.clientY - this.dragStart.y;
        if (Math.hypot(dx, dy) > 4) this.dragStart.moved = true;
        if (this.dragStart.moved) {
          this.userOrbiting = true;
          this.camTarget.yaw = this.dragStart.yaw + dx * 0.32;
          this.camTarget.pitch = clamp(this.dragStart.pitch + dy * 0.28, 0, 68);
        }
      });
      this.canvas.addEventListener("pointerup", (ev) => {
        if (!this.dragStart) return;
        const wasClick = !this.dragStart.moved;
        this.dragStart = null;
        if (wasClick) this._handleCanvasPick(ev);
      });
      this.canvas.addEventListener("dblclick", () => this.resetCamera());
      this.canvas.addEventListener(
        "wheel",
        (ev) => {
          ev.preventDefault();
          const factor = ev.deltaY > 0 ? 0.91 : 1.09;
          this.camTarget.zoom = clamp(this.camTarget.zoom * factor, 0.55, 2.25);
        },
        { passive: false }
      );

      // Keyboard shortcuts
      window.addEventListener("keydown", (ev) => {
        if (ev.target.tagName === "TEXTAREA" || ev.target.tagName === "INPUT" || ev.target.tagName === "SELECT") {
          return;
        }
        if (ev.code === "Space") {
          ev.preventDefault();
          this.togglePlay();
        } else if (ev.key === "1") {
          this.setCameraMode("holo");
        } else if (ev.key === "2") {
          this.setCameraMode("top");
        } else if (ev.key === "3") {
          this.setCameraMode("director");
        } else if (ev.key === "ArrowRight") {
          this.stepBy(1);
        } else if (ev.key === "ArrowLeft") {
          this.stepBy(-1);
        }
      });

      // Load Custom JSON modal
      const modal = document.getElementById("json-modal");
      const openModal = () => {
        document.getElementById("json-error").textContent = "";
        modal.classList.remove("hidden");
      };
      const closeModal = () => modal.classList.add("hidden");
      document.getElementById("btn-open-json").addEventListener("click", openModal);
      document.getElementById("btn-close-json").addEventListener("click", closeModal);
      document.getElementById("btn-cancel-json").addEventListener("click", closeModal);
      document.getElementById("json-file").addEventListener("change", (ev) => {
        const file = ev.target.files?.[0];
        if (!file) return;
        const reader = new FileReader();
        reader.onload = () => {
          document.getElementById("json-input").value = String(reader.result || "");
        };
        reader.readAsText(file);
      });
      document.getElementById("btn-apply-json").addEventListener("click", () => {
        const raw = document.getElementById("json-input").value.trim();
        const errEl = document.getElementById("json-error");
        try {
          const parsed = JSON.parse(raw);
          if (!Array.isArray(parsed.initial_stacks) || !Array.isArray(parsed.events)) {
            throw new Error("JSON must contain initial_stacks[] and events[] arrays.");
          }
          this.loadCustomReplay(parsed);
          closeModal();
        } catch (err) {
          errEl.textContent = err.message || "Invalid JSON";
        }
      });
    }

    _resize() {
      const wrap = this.canvas.parentElement;
      const w = Math.max(320, wrap.clientWidth);
      const h = Math.max(240, wrap.clientHeight);
      const dpr = Math.min(2, window.devicePixelRatio || 1);
      this.viewW = w;
      this.viewH = h;
      this.dpr = dpr;
      this.canvas.width = Math.round(w * dpr);
      this.canvas.height = Math.round(h * dpr);
      // Half-resolution bloom buffer for fast GPU/CPU glow without ctx.filter blur
      this.bloomCanvas.width = Math.max(160, Math.round(w * 0.5));
      this.bloomCanvas.height = Math.max(120, Math.round(h * 0.5));

      const momWrap = this.momCanvas.parentElement;
      if (momWrap) {
        this.momW = Math.max(120, momWrap.clientWidth);
        this.momH = Math.max(28, momWrap.clientHeight);
        this.momCanvas.width = Math.round(this.momW * dpr);
        this.momCanvas.height = Math.round(this.momH * dpr);
      }
      this._drawMomentumRibbon();
    }

    /* ---------- Loading & Mode Controls ---------- */
    loadPreset(presetId, autoPlay = true) {
      const preset = this.presets.find((p) => p.id === presetId) || this.presets[0];
      if (!preset) return;
      document.getElementById("preset-select").value = preset.id;
      this.currentPreset = preset;
      this._loadReplayObject(preset.replay, preset.label, preset.subtitle, autoPlay);
    }

    loadCustomReplay(replayObj) {
      const title = replayObj.planet_name
        ? `Custom Battle: ${replayObj.planet_name} (Yr ${replayObj.year ?? "?"})`
        : `Custom Deep-Space Battle (Yr ${replayObj.year ?? "?"})`;
      this.currentPreset = { id: "custom", label: title, subtitle: "Loaded from custom BattleReplay JSON", replay: replayObj };
      this._loadReplayObject(replayObj, title, "Loaded from custom BattleReplay JSON", true);
    }

    _loadReplayObject(replay, title, subtitle, autoPlay) {
      this.compiled = compileBattle(replay);
      this.simTime = 0;
      this.frameIdx = 0;
      this.selectedStackId = replay.initial_stacks?.[0]?.stack_id ?? null;
      this._resetVfx();
      this.slowMoTimer = 0;
      this.slowMoLabel = "";
      this.shakeMag = 0;
      this.userOrbiting = false;
      this.resetCamera();

      document.getElementById("battle-title").textContent = replay.planet_name
        ? `${replay.planet_name} • Year ${replay.year}`
        : `Deep Space (${Math.round(replay.location_x || 0)}, ${Math.round(replay.location_y || 0)}) • Year ${replay.year}`;
      document.getElementById("battle-subtitle").textContent = subtitle || title;

      this._renderLogDom();
      this._syncSidebarAndHud();
      this._drawMomentumRibbon();
      this.setPlaying(autoPlay);
    }

    _resetVfx() {
      this.particles.length = 0;
      this.debris.length = 0;
      this.shockwaves.length = 0;
      this.shieldBursts.length = 0;
      this.callouts.length = 0;
      this.salvageField.length = 0;
      this.warpStreaks.length = 0;
      this.hitFlashByStack.clear();
      this.triggeredClips.clear();
      this.impactedClips.clear();
    }

    setPlayMode(mode) {
      this.playMode = mode === "step" ? "step" : "choreo";
      document.querySelectorAll("[data-play-mode]").forEach((b) =>
        b.classList.toggle("active", b.dataset.playMode === this.playMode)
      );
      if (this.playMode === "choreo") {
        const mappedT = this.compiled?.frameTimeMap.get(this.frameIdx) ?? 0;
        this.seekTime(mappedT);
      } else {
        this._rebuildSalvageUpTo(this.frameIdx);
        this._syncSidebarAndHud();
      }
    }

    setCameraMode(mode) {
      this.camMode = mode === "top" || mode === "director" ? mode : "holo";
      this.userOrbiting = false;
      document.querySelectorAll("[data-cam-mode]").forEach((b) =>
        b.classList.toggle("active", b.dataset.camMode === this.camMode)
      );
      this.resetCamera();
    }

    resetCamera() {
      this.userOrbiting = false;
      if (this.camMode === "top") {
        this.camTarget = { pitch: 0, yaw: 0, zoom: 1.0, panX: 0, panY: 0 };
      } else if (this.camMode === "director") {
        this.camTarget = { pitch: 54, yaw: -24, zoom: 1.12, panX: 0, panY: 0 };
      } else {
        this.camTarget = { pitch: 52, yaw: -20, zoom: 1.02, panX: 0, panY: 0 };
      }
    }

    setSpeed(sp) {
      this.speed = clamp(sp, 0.25, 8);
      document.querySelectorAll("[data-speed]").forEach((b) =>
        b.classList.toggle("active", Number(b.dataset.speed) === this.speed)
      );
    }

    setLogFilter(mode) {
      this.logFilter = mode === "combat" || mode === "kills" ? mode : "all";
      document.querySelectorAll("[data-log-filter]").forEach((b) =>
        b.classList.toggle("active", b.dataset.logFilter === this.logFilter)
      );
      document.querySelectorAll("#log-list .log-row").forEach((el) => {
        const k = el.dataset.evKind;
        const hasKill = el.dataset.hasKills === "1";
        let vis = true;
        if (this.logFilter === "combat") vis = k === "beam" || k === "torp" || k === "disengage" || k === "end";
        else if (this.logFilter === "kills") vis = hasKill || k === "disengage" || k === "end";
        el.classList.toggle("hidden", !vis);
      });
    }

    setPlaying(on) {
      this.playing = Boolean(on);
      if (this.playing && this.compiled) {
        if (this.playMode === "choreo" && this.simTime >= this.compiled.totalDuration - 0.05) {
          this.seekTime(0);
        } else if (this.playMode === "step" && this.frameIdx >= this.compiled.frames.length - 1) {
          this.seekFrame(0);
        }
      }
      document.getElementById("btn-play").textContent = this.playing ? "|| Pause" : "▶ Play";
    }

    togglePlay() {
      this.setPlaying(!this.playing);
    }

    jumpStart() {
      this.setPlaying(false);
      if (this.playMode === "choreo") this.seekTime(0);
      else this.seekFrame(0);
    }

    jumpEnd() {
      this.setPlaying(false);
      if (!this.compiled) return;
      if (this.playMode === "choreo") this.seekTime(this.compiled.totalDuration);
      else this.seekFrame(this.compiled.frames.length - 1);
    }

    stepBy(delta) {
      if (!this.compiled) return;
      this.setPlaying(false);
      this.seekFrame(clamp(this.frameIdx + delta, 0, this.compiled.frames.length - 1));
      if (this.playMode === "choreo") {
        this.simTime = this.compiled.frameTimeMap.get(this.frameIdx) ?? this.simTime;
      }
    }

    jumpRound(delta) {
      if (!this.compiled) return;
      const curRd = this.compiled.frames[this.frameIdx]?.round ?? 0;
      const target = this.compiled.roundTimes.find((rt) =>
        delta > 0 ? rt.round > curRd : false
      );
      if (delta > 0) {
        const next = target || this.compiled.roundTimes[this.compiled.roundTimes.length - 1];
        if (this.playMode === "choreo") this.seekTime(next.time);
        else this.seekFrame(next.frameIdx);
      } else {
        const prevs = this.compiled.roundTimes.filter((rt) => rt.round < curRd);
        const prev = prevs[prevs.length - 1] || this.compiled.roundTimes[0];
        if (this.playMode === "choreo") this.seekTime(prev.time);
        else this.seekFrame(prev.frameIdx);
      }
    }

    seekTime(sec) {
      if (!this.compiled) return;
      this.simTime = clamp(sec, 0, this.compiled.totalDuration);
      this._resetVfx();
      this.slowMoTimer = 0;
      this.slowMoLabel = "";

      let latestIdx = 0;
      for (let i = 0; i < this.compiled.clips.length; i++) {
        const c = this.compiled.clips[i];
        if (c.tStart <= this.simTime) {
          this.triggeredClips.add(i);
          if (c.impactTime !== undefined && c.impactTime <= this.simTime) {
            this.impactedClips.add(i);
            latestIdx = Math.max(latestIdx, c.frameIdx);
          } else if (c.kind === "round" || c.kind === "end" || c.tEnd <= this.simTime) {
            latestIdx = Math.max(latestIdx, c.frameIdx);
          }
        }
      }
      this.frameIdx = latestIdx;
      this._rebuildSalvageUpTo(this.frameIdx);
      this._syncSidebarAndHud();
    }

    seekFrame(idx) {
      if (!this.compiled) return;
      this.frameIdx = clamp(idx, 0, this.compiled.frames.length - 1);
      if (this.playMode === "choreo") {
        this.simTime = this.compiled.frameTimeMap.get(this.frameIdx) ?? 0;
      }
      this._resetVfx();
      this._rebuildSalvageUpTo(this.frameIdx);
      const fr = this.compiled.frames[this.frameIdx];
      if (fr?.action && (fr.action.kind === "beam" || fr.action.kind === "torp")) {
        this._spawnImpactVfx(fr.action, true);
      }
      this._syncSidebarAndHud();
    }

    _rebuildSalvageUpTo(targetFrameIdx) {
      this.salvageField.length = 0;
      if (!this.compiled) return;
      for (let i = 1; i <= targetFrameIdx && i < this.compiled.frames.length; i++) {
        const act = this.compiled.frames[i].action;
        if (!act || !act.kills) continue;
        this._spawnSalvageMotes(act.toX, act.toY, act.kills, i);
      }
    }

    /* ---------- Video Clip Recording (MediaRecorder .webm) ---------- */
    toggleRecording() {
      if (this.isRecording) {
        this._stopRecording();
      } else {
        this._startRecording();
      }
    }

    _startRecording() {
      if (!window.MediaRecorder || !this.canvas.captureStream) {
        alert("MediaRecorder / canvas.captureStream is not supported in this browser.");
        return;
      }
      try {
        const stream = this.canvas.captureStream(60);
        const audioTrack = this.audio.getRecordStreamTrack();
        if (audioTrack && this.audio.enabled) {
          stream.addTrack(audioTrack);
        }
        const mime = MediaRecorder.isTypeSupported("video/webm;codecs=vp9")
          ? "video/webm;codecs=vp9"
          : "video/webm";
        const rec = new MediaRecorder(stream, { mimeType: mime, videoBitsPerSecond: 4_500_000 });
        this.recChunks = [];
        rec.ondataavailable = (ev) => {
          if (ev.data && ev.data.size > 0) this.recChunks.push(ev.data);
        };
        rec.onstop = () => {
          const blob = new Blob(this.recChunks, { type: "video/webm" });
          const url = URL.createObjectURL(blob);
          const a = document.createElement("a");
          const slug = String(this.compiled?.replay?.planet_name || "deep_space").toLowerCase().replace(/[^a-z0-9]+/g, "_");
          a.href = url;
          a.download = `gaseous_orbs_vcr_${slug}.webm`;
          document.body.appendChild(a);
          a.click();
          a.remove();
          setTimeout(() => URL.revokeObjectURL(url), 4000);
        };
        rec.start(250);
        this.recorder = rec;
        this.isRecording = true;
        const btn = document.getElementById("btn-record");
        btn.textContent = "Stop Rec";
        btn.classList.add("rec-active");
        if (!this.playing) this.setPlaying(true);
      } catch (err) {
        alert(`Could not start recording: ${err.message}`);
      }
    }

    _stopRecording() {
      if (!this.recorder) return;
      try {
        this.recorder.stop();
      } catch {
        // ignore
      }
      this.recorder = null;
      this.isRecording = false;
      const btn = document.getElementById("btn-record");
      btn.textContent = "Record Clip";
      btn.classList.remove("rec-active");
    }

    /* ---------- 3D Perspective Camera Projection ---------- */
    project(gx, gy, gz = 0) {
      const w = this.viewW || 960;
      const h = this.viewH || 640;
      const minDim = Math.min(w, h);
      const tileU = (minDim * 0.088) * this.cam.zoom;

      const wx = (gx - 4.5) * tileU;
      const wy = (gy - 4.5) * tileU;
      const wz = gz * tileU;

      const yaw = (this.cam.yaw * Math.PI) / 180;
      const pitch = (this.cam.pitch * Math.PI) / 180;
      const cosY = Math.cos(yaw);
      const sinY = Math.sin(yaw);
      const cosP = Math.cos(pitch);
      const sinP = Math.sin(pitch);

      const x1 = wx * cosY - wy * sinY;
      const y1 = wx * sinY + wy * cosY;

      const camDist = 1120;
      const depth = y1 * sinP + wz * cosP * 0.35;
      const persp = pitch < 0.02 ? 1.0 : camDist / Math.max(260, camDist - depth);

      const shakeX = this.shakeMag > 0.1 ? (Math.random() - 0.5) * this.shakeMag * 2 : 0;
      const shakeY = this.shakeMag > 0.1 ? (Math.random() - 0.5) * this.shakeMag * 2 : 0;
      const centerY = h * 0.52 + this.cam.panY;

      const sx = w * 0.5 + this.cam.panX + x1 * persp + shakeX;
      const sy = centerY + (y1 * cosP - wz * sinP) * persp + shakeY;

      return { x: sx, y: sy, scale: persp * tileU, depth: y1 };
    }

    _handleCanvasPick(ev) {
      const rect = this.canvas.getBoundingClientRect();
      const px = ev.clientX - rect.left;
      const py = ev.clientY - rect.top;
      let best = null;
      let bestDist = 34;
      for (const hit of this.lastScreenHits) {
        const d = Math.hypot(px - hit.x, py - hit.y);
        if (d < Math.max(20, hit.r + 10) && d < bestDist) {
          bestDist = d;
          best = hit.stackId;
        }
      }
      if (best != null) {
        this.selectedStackId = best;
        this._syncSidebarAndHud();
      }
    }

    /* ---------- Dynamic VFX Spawners ---------- */
    _spawnSalvageMotes(gx, gy, kills, seed) {
      if (this.salvageField.length > 140) return;
      const rng = mulberry32(seed * 7919 + 13);
      const colors = ["#93c5fd", "#67e8f9", "#fde68a"];
      const cnt = Math.min(8, Math.max(2, kills));
      for (let i = 0; i < cnt; i++) {
        this.salvageField.push({
          gx: gx + (rng() - 0.5) * 0.72,
          gy: gy + (rng() - 0.5) * 0.72,
          gz: 0.05 + rng() * 0.25,
          color: colors[i % 3],
          phase: rng() * 6.28,
          size: 1.5 + rng() * 2.0,
        });
      }
    }

    _spawnImpactVfx(act, silent = false) {
      const pTarget = this.project(act.toX, act.toY, 0.2);
      const targetColor = empireColor(act.targetEmpire);
      const hasDmg = act.shieldDmg > 0 || act.armorDmg > 0 || act.kills > 0;
      const isSbKill = act.stackWiped && act.targetHullClass === "starbase";

      // Hit recoil flash
      this.hitFlashByStack.set(act.targetId, 1.0);

      // Shield dome burst & shatter fragments
      if (act.shieldDmg > 0 || act.shieldBroke) {
        this.shieldBursts.push({
          gx: act.toX,
          gy: act.toY,
          life: 0,
          maxLife: act.shieldBroke ? 0.85 : 0.42,
          broke: Boolean(act.shieldBroke),
          color: "#38bdf8",
        });
        if (!silent) this.audio.shieldHit(act.toX);
      }

      if (act.armorDmg > 0 && !silent) {
        this.audio.armorHit(act.toX);
      }

      // Sparks & plasma burst particles
      if (hasDmg) {
        const sparkCount = isSbKill ? 120 : act.kills > 0 ? Math.min(60, 16 + act.kills * 7) : 14;
        for (let i = 0; i < sparkCount && this.particles.length < 900; i++) {
          const ang = Math.random() * Math.PI * 2;
          const spd = (isSbKill ? 120 : 45) + Math.random() * (isSbKill ? 280 : 120);
          const hot = i % 3 === 0 ? "#ffffff" : i % 2 === 0 ? "#fbbf24" : act.shieldDmg > act.armorDmg ? "#67e8f9" : "#fb923c";
          this.particles.push({
            x: pTarget.x + (Math.random() - 0.5) * 14,
            y: pTarget.y + (Math.random() - 0.5) * 14,
            vx: Math.cos(ang) * spd,
            vy: Math.sin(ang) * spd,
            size: (isSbKill ? 2.8 : 1.8) + Math.random() * 2.6,
            color: hot,
            life: 0,
            maxLife: (isSbKill ? 1.15 : 0.45) + Math.random() * 0.45,
          });
        }
      }

      // Killed ships split into tumbling hull halves + persistent salvage!
      if (act.kills > 0) {
        this._spawnSalvageMotes(act.toX, act.toY, act.kills, Math.round(this.simTime * 100) + act.targetId);
        const pieces = isSbKill ? 18 : Math.min(10, act.kills * 2);
        for (let i = 0; i < pieces && this.debris.length < 90; i++) {
          const ang = Math.random() * Math.PI * 2;
          const spd = 22 + Math.random() * (isSbKill ? 130 : 58);
          this.debris.push({
            x: pTarget.x + (Math.random() - 0.5) * 12,
            y: pTarget.y + (Math.random() - 0.5) * 12,
            vx: Math.cos(ang) * spd,
            vy: Math.sin(ang) * spd,
            rot: Math.random() * 6.28,
            vrot: (Math.random() - 0.5) * 6.0,
            len: (isSbKill ? 10 : 5) + Math.random() * (isSbKill ? 10 : 4),
            color: targetColor,
            life: 0,
            maxLife: isSbKill ? 2.8 : 1.4 + Math.random() * 0.6,
          });
        }
        this.shockwaves.push({
          gx: act.toX,
          gy: act.toY,
          radius: 0.12,
          maxRadius: isSbKill ? 4.4 : act.targetHullClass === "capital" ? 1.9 : 1.05,
          color: isSbKill ? "#fef08a" : "#fb7185",
          secondary: isSbKill ? "#38bdf8" : "#fb923c",
          life: 0,
          maxLife: isSbKill ? 1.55 : 0.62,
          isPraxis: isSbKill,
        });
        this.shakeMag = Math.max(this.shakeMag, isSbKill ? 14 : act.targetHullClass === "capital" ? 6.5 : 3.2);
        if (!silent) this.audio.kill(act.toX, act.targetHullClass);
      } else if (hasDmg) {
        this.shakeMag = Math.max(this.shakeMag, act.beamStyle === "heavy" ? 2.8 : 1.2);
      }

      // Floating damage / kill / ECM callout
      if (this.showCallouts && this.callouts.length < 28) {
        let label = "";
        let col = "#fde68a";
        if (act.kind === "torp" && act.hits === 0) {
          label = act.targetHasJammer ? "ECM JAMMED!" : "MISS";
          col = act.targetHasJammer ? "#d8b4fe" : "#94a3b8";
        } else if (act.kills > 0) {
          label = isSbKill ? "STARBASE DESTROYED!" : `-${act.kills} KILL${act.kills === 1 ? "" : "S"}`;
          col = isSbKill ? "#fef08a" : "#fda4af";
        } else if (act.shieldBroke) {
          label = "SHIELDS SHATTERED!";
          col = "#67e8f9";
        } else if (act.shieldDmg > 0 && act.armorDmg === 0) {
          label = `-${act.shieldDmg} SHD`;
          col = "#7dd3fc";
        } else if (hasDmg) {
          label = `-${act.shieldDmg + act.armorDmg}`;
          col = "#fdba74";
        }
        if (label) {
          this.callouts.push({
            x: pTarget.x + (Math.random() - 0.5) * 16,
            y: pTarget.y - 18,
            vy: -32,
            text: label,
            color: col,
            big: isSbKill || act.kills >= 4,
            life: 0,
            maxLife: isSbKill ? 2.1 : 1.25,
          });
        }
      }
    }

    /* ---------- Main Animation Loop ---------- */
    _loop(ts) {
      const rawDt = Math.min(0.05, Math.max(0.001, (ts - this.lastTs) / 1000));
      this.lastTs = ts;
      this.worldTime += rawDt;

      // Director Slow-Mo time dilation
      let timeScale = this.speed;
      if (this.slowMoTimer > 0) {
        this.slowMoTimer = Math.max(0, this.slowMoTimer - rawDt);
        if (this.slowMoEnabled) timeScale *= 0.32;
      }
      const banner = document.getElementById("bullet-time-banner");
      if (this.slowMoTimer > 0 && this.slowMoEnabled && this.slowMoLabel) {
        banner.textContent = `BULLET-TIME • ${this.slowMoLabel}`;
        banner.classList.add("show");
      } else {
        banner.classList.remove("show");
      }

      // Smooth damped camera & auto-orbit in Director Cam
      if (this.camMode === "director" && !this.userOrbiting) {
        this.camTarget.yaw = Math.sin(this.worldTime * 0.24) * 32;
        this.camTarget.pitch = 48 + Math.sin(this.worldTime * 0.19) * 11;
      }
      const damp = 1 - Math.exp(-6.5 * rawDt);
      this.cam.pitch = lerp(this.cam.pitch, this.camTarget.pitch, damp);
      this.cam.yaw = lerp(this.cam.yaw, this.camTarget.yaw, damp);
      this.cam.zoom = lerp(this.cam.zoom, this.camTarget.zoom, damp);
      this.cam.panX = lerp(this.cam.panX, this.camTarget.panX, damp);
      this.cam.panY = lerp(this.cam.panY, this.camTarget.panY, damp);
      this.shakeMag *= Math.exp(-9.5 * rawDt);

      // Advance simulation
      if (this.playing && this.compiled) {
        if (this.playMode === "choreo") {
          const prevT = this.simTime;
          this.simTime = Math.min(this.compiled.totalDuration, this.simTime + rawDt * timeScale);
          this._processChoreoTriggers(prevT, this.simTime);
          if (this.simTime >= this.compiled.totalDuration) {
            this.frameIdx = this.compiled.frames.length - 1;
            this.setPlaying(false);
            if (this.isRecording) this._stopRecording();
          }
        } else {
          this.stepAccum += rawDt * this.speed;
          if (this.stepAccum >= 0.72) {
            this.stepAccum = 0;
            if (this.frameIdx < this.compiled.frames.length - 1) {
              this.seekFrame(this.frameIdx + 1);
            } else {
              this.setPlaying(false);
              if (this.isRecording) this._stopRecording();
            }
          }
        }
      }

      // Advance dynamic VFX pools
      this._updateVfx(rawDt);

      // Render frame + HDR bloom composite
      this._renderScene();

      // Throttle DOM sidebar refresh to ~12 Hz during smooth animation
      this.uiSyncAccum += rawDt;
      if (this.uiSyncAccum >= 0.085) {
        this.uiSyncAccum = 0;
        this._syncSidebarAndHud();
      }

      requestAnimationFrame((nextTs) => this._loop(nextTs));
    }

    _processChoreoTriggers(prevT, curT) {
      for (let i = 0; i < this.compiled.clips.length; i++) {
        const c = this.compiled.clips[i];
        if (!this.triggeredClips.has(i) && c.tStart > prevT - 0.001 && c.tStart <= curT) {
          this.triggeredClips.add(i);
          const act = c.action || {};
          if (c.kind === "beam") {
            if (act.beamStyle === "heavy") this.audio.heavyBeam(act.fromX);
            else if (act.beamStyle === "sapper") this.audio.sapper(act.fromX);
            else if (act.beamStyle === "gatling") this.audio.gatling(act.fromX);
            else this.audio.laser(act.fromX, act.weaponName?.includes("X-Ray") ? 1.25 : 1.0);
          } else if (c.kind === "torp") {
            this.audio.torpSalvo(act.fromX, act.shots);
          } else if (c.kind === "disengage") {
            this.audio.warpOut(act.x);
            this.warpStreaks.push({ gx: act.x, gy: act.y, empireId: act.empireId, life: 0, maxLife: 0.65 });
          } else if (c.kind === "round" && act.regen?.length) {
            this.audio.regen(4.5);
          }
          if (c.kind === "round" || c.kind === "end") {
            this.frameIdx = Math.max(this.frameIdx, c.frameIdx);
          }
        }
        if (
          c.impactTime !== undefined &&
          !this.impactedClips.has(i) &&
          c.impactTime > prevT - 0.001 &&
          c.impactTime <= curT
        ) {
          this.impactedClips.add(i);
          this.frameIdx = Math.max(this.frameIdx, c.frameIdx);
          if (c.kind === "beam" || c.kind === "torp") {
            this._spawnImpactVfx(c.action, false);
            if (c.slowMoReason && this.slowMoEnabled) {
              this.slowMoTimer = c.slowMoReason.includes("STARBASE") ? 0.95 : 0.44;
              this.slowMoLabel = c.slowMoReason;
            }
          }
        }
        if (c.kind === "move" && c.tEnd <= curT && c.frameIdx > this.frameIdx) {
          this.frameIdx = c.frameIdx;
        }
      }
    }

    _updateVfx(dt) {
      for (let i = this.particles.length - 1; i >= 0; i--) {
        const p = this.particles[i];
        p.life += dt;
        if (p.life >= p.maxLife) {
          this.particles.splice(i, 1);
          continue;
        }
        p.x += p.vx * dt;
        p.y += p.vy * dt;
        p.vx *= 0.95;
        p.vy *= 0.95;
      }
      for (let i = this.debris.length - 1; i >= 0; i--) {
        const d = this.debris[i];
        d.life += dt;
        if (d.life >= d.maxLife) {
          this.debris.splice(i, 1);
          continue;
        }
        d.x += d.vx * dt;
        d.y += d.vy * dt;
        d.vx *= 0.96;
        d.vy *= 0.96;
        d.rot += d.vrot * dt;
      }
      for (let i = this.shockwaves.length - 1; i >= 0; i--) {
        const s = this.shockwaves[i];
        s.life += dt;
        if (s.life >= s.maxLife) this.shockwaves.splice(i, 1);
      }
      for (let i = this.shieldBursts.length - 1; i >= 0; i--) {
        const b = this.shieldBursts[i];
        b.life += dt;
        if (b.life >= b.maxLife) this.shieldBursts.splice(i, 1);
      }
      for (let i = this.callouts.length - 1; i >= 0; i--) {
        const c = this.callouts[i];
        c.life += dt;
        c.y += c.vy * dt;
        c.vy *= 0.96;
        if (c.life >= c.maxLife) this.callouts.splice(i, 1);
      }
      for (let i = this.warpStreaks.length - 1; i >= 0; i--) {
        const w = this.warpStreaks[i];
        w.life += dt;
        if (w.life >= w.maxLife) this.warpStreaks.splice(i, 1);
      }
      for (const [sid, val] of this.hitFlashByStack.entries()) {
        const next = val - dt * 4.5;
        if (next <= 0) this.hitFlashByStack.delete(sid);
        else this.hitFlashByStack.set(sid, next);
      }
    }

    /* ---------- Interpolated Live Stack Positions ---------- */
    _computeVisualStacks() {
      const baseFrame = this.compiled.frames[this.frameIdx];
      const map = new Map();
      for (const [sid, st] of baseFrame.stacks.entries()) {
        map.set(sid, { ...st, thrust: 0, bank: 0, warpScale: 1, altBase: 0 });
      }
      if (this.playMode !== "choreo") return map;

      // Apply active movement splines in flight at this.simTime
      for (const c of this.compiled.clips) {
        if (c.kind === "move" && this.simTime >= c.tStart && this.simTime < c.tEnd) {
          const act = c.action;
          const st = map.get(act.stackId);
          if (!st) continue;
          const rawT = (this.simTime - c.tStart) / Math.max(0.01, c.tEnd - c.tStart);
          const t = easeInOutCubic(rawT);
          st.x = lerp(act.fromX, act.toX, t);
          st.y = lerp(act.fromY, act.toY, t);
          const dx = act.toX - act.fromX;
          const dy = act.toY - act.fromY;
          if (Math.hypot(dx, dy) > 0.01) {
            st.facing = lerpAngle(st.facing, Math.atan2(dx, -dy), 0.75);
          }
          st.thrust = Math.sin(rawT * Math.PI);
          st.bank = Math.sin(rawT * Math.PI) * (dx >= 0 ? 0.55 : -0.55);
        }
        // Keep turret tracking recent/active firing target
        if ((c.kind === "beam" || c.kind === "torp") && this.simTime >= c.tStart - 0.16 && this.simTime < c.tEnd) {
          const act = c.action;
          const pa = this.project(act.fromX, act.fromY, 0.25);
          const pt = this.project(act.toX, act.toY, 0.25);
          const ang = Math.atan2(pt.x - pa.x, -(pt.y - pa.y));
          this.turretAngles.set(act.attackerId, ang);
        }
      }
      return map;
    }

    /* ---------- Rendering ---------- */
    _renderScene() {
      const ctx = this.ctx;
      const bctx = this.bloomCtx;
      const w = this.viewW;
      const h = this.viewH;
      const dpr = this.dpr;
      const bsx = this.bloomCanvas.width / w;
      const bsy = this.bloomCanvas.height / h;

      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      bctx.setTransform(1, 0, 0, 1, 0, 0);
      bctx.clearRect(0, 0, this.bloomCanvas.width, this.bloomCanvas.height);

      // 1. Deep space gradient + parallax starfield + nebula OR rotating 3D planet!
      this._drawBackdrop(ctx);

      if (!this.compiled) return;

      // 2. Holo-Table Grid + Threat Heatmap + Chebyshev Range Overlay
      this._drawGridPlane(ctx, bctx, bsx, bsy);

      const visualStacks = this._computeVisualStacks();

      // 3. Assign 3D altitudes to co-located stacks so nothing overlaps
      const tileGroups = new Map();
      for (const st of visualStacks.values()) {
        if (st.count <= 0 || st.disengaged) continue;
        const key = `${Math.round(st.x)},${Math.round(st.y)}`;
        if (!tileGroups.has(key)) tileGroups.set(key, []);
        tileGroups.get(key).push(st);
      }
      for (const grp of tileGroups.values()) {
        grp.sort((a, b) => {
          const pa = this.compiled.profiles.get(a.stack_id)?.hullClass === "starbase" ? -1 : 0;
          const pb = this.compiled.profiles.get(b.stack_id)?.hullClass === "starbase" ? -1 : 0;
          return pa - pb || a.stack_id - b.stack_id;
        });
        grp.forEach((st, idx) => {
          const cls = this.compiled.profiles.get(st.stack_id)?.hullClass;
          st.gz = this.cam.pitch < 6 ? 0 : cls === "starbase" ? 0.08 : 0.14 + idx * 0.56;
        });
      }

      // 4. Persistent Salvage Field motes
      this._drawSalvageField(ctx);

      // 5. Planar Shockwaves & Praxis Ring on grid
      this._drawShockwaves(ctx, bctx, bsx, bsy);

      // 6. Depth-sorted Holo-pins & Living Squadron Formations
      const aliveList = [...visualStacks.values()].filter((s) => s.count > 0 && !s.disengaged);
      aliveList.sort((a, b) => this.project(a.x, a.y, a.gz).depth - this.project(b.x, b.y, b.gz).depth);
      this.lastScreenHits = [];

      // Draw range box for selected living stack
      const selStack = visualStacks.get(this.selectedStackId);
      if (this.showRange && selStack && selStack.count > 0 && !selStack.disengaged) {
        this._drawRangeOverlay(ctx, selStack);
      }

      for (const st of aliveList) {
        this._drawSquadron(ctx, bctx, bsx, bsy, st);
      }

      // 7. Active Weapon VFX (beams, sappers, gatlings, torpedo salvos & ECM chaff!)
      this._drawActiveWeapons(ctx, bctx, bsx, bsy, visualStacks);

      // 8. Shield domes, warp-outs, tumbling hull debris & sparks
      this._drawShieldBursts(ctx, bctx, bsx, bsy, visualStacks);
      this._drawWarpStreaks(ctx, bctx, bsx, bsy);
      this._drawParticlesAndDebris(ctx, bctx, bsx, bsy);

      // 9. Composite half-res HDR Bloom pass additively!
      ctx.save();
      ctx.globalCompositeOperation = "lighter";
      ctx.imageSmoothingEnabled = true;
      ctx.globalAlpha = 0.82;
      ctx.drawImage(this.bloomCanvas, 0, 0, w, h);
      ctx.restore();

      // 10. Floating callouts & recording watermark
      if (this.showCallouts) this._drawCallouts(ctx);
      if (this.isRecording) {
        ctx.save();
        ctx.font = "bold 12px monospace";
        ctx.fillStyle = "rgba(224, 242, 254, 0.85)";
        const name = this.compiled.replay.planet_name || "DEEP SPACE";
        ctx.fillText(`GASEOUS ORBS! • YR ${this.compiled.replay.year} • ${name.toUpperCase()}`, 16, h - 18);
        ctx.restore();
      }
    }

    _drawBackdrop(ctx) {
      const w = this.viewW;
      const h = this.viewH;
      const bg = ctx.createRadialGradient(w * 0.5, h * 0.42, 30, w * 0.5, h * 0.5, Math.max(w, h) * 0.78);
      bg.addColorStop(0, "#0b1730");
      bg.addColorStop(0.55, "#050b18");
      bg.addColorStop(1, "#02040a");
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, w, h);

      // Parallax stars
      const yawShift = this.cam.yaw * 1.4;
      const pitchShift = (this.cam.pitch - 35) * 0.9;
      for (const s of this.stars) {
        const sx = ((s.x * w - yawShift * s.layer) % w + w) % w;
        const sy = ((s.y * h - pitchShift * s.layer) % h + h) % h;
        const alpha = 0.35 + 0.55 * (0.5 + 0.5 * Math.sin(this.worldTime * 1.8 + s.tw));
        ctx.globalAlpha = alpha;
        ctx.fillStyle = s.col;
        ctx.beginPath();
        ctx.arc(sx, sy, s.r, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.globalAlpha = 1;

      const planetName = this.compiled?.replay?.planet_name;
      if (planetName) {
        const biome = planetBiome(planetName);
        const pRadius = Math.min(w, h) * (this.cam.pitch > 15 ? 0.42 : 0.34);
        const px = w * 0.5 - this.cam.yaw * 2.2;
        const py = h * (this.cam.pitch > 15 ? 0.98 : 0.52);

        // Outer atmosphere glow
        const atmo = ctx.createRadialGradient(px, py, pRadius * 0.88, px, py, pRadius * 1.24);
        atmo.addColorStop(0, biome.atmo);
        atmo.addColorStop(1, "rgba(0,0,0,0)");
        ctx.fillStyle = atmo;
        ctx.beginPath();
        ctx.arc(px, py, pRadius * 1.24, 0, Math.PI * 2);
        ctx.fill();

        // Rotating procedural sphere
        ctx.save();
        ctx.beginPath();
        ctx.arc(px, py, pRadius, 0, Math.PI * 2);
        ctx.clip();

        const pGrad = ctx.createRadialGradient(px - pRadius * 0.35, py - pRadius * 0.4, pRadius * 0.1, px, py, pRadius);
        pGrad.addColorStop(0, biome.baseB);
        pGrad.addColorStop(0.65, biome.baseA);
        pGrad.addColorStop(1, "#030712");
        ctx.fillStyle = pGrad;
        ctx.fillRect(px - pRadius, py - pRadius, pRadius * 2, pRadius * 2);

        // Soft radial landmass patches & swept atmospheric cloud bands
        const spin = this.worldTime * 0.05;
        for (let i = 0; i < 6; i++) {
          const lx = px + Math.sin(spin + i * 1.15) * pRadius * 0.62;
          const ly = py - pRadius * 0.42 + ((i * 0.27) % 0.92) * pRadius * 0.82;
          const lr = pRadius * (0.24 + (i % 3) * 0.07);
          const lg = ctx.createRadialGradient(lx, ly, lr * 0.1, lx, ly, lr);
          lg.addColorStop(0, biome.land);
          lg.addColorStop(1, "rgba(0,0,0,0)");
          ctx.globalAlpha = 0.55;
          ctx.fillStyle = lg;
          ctx.beginPath();
          ctx.ellipse(lx, ly, lr * 1.25, lr * 0.62, i * 0.35, 0, Math.PI * 2);
          ctx.fill();
        }
        for (let i = 0; i < 6; i++) {
          const cx = px + Math.sin(spin * 1.45 + i * 1.3 + 0.7) * pRadius * 0.75;
          const cy = py - pRadius * 0.68 + i * pRadius * 0.24;
          const cw = pRadius * 0.52;
          const cg = ctx.createRadialGradient(cx, cy, cw * 0.08, cx, cy, cw);
          cg.addColorStop(0, biome.cloud);
          cg.addColorStop(1, "rgba(0,0,0,0)");
          ctx.globalAlpha = 0.95;
          ctx.fillStyle = cg;
          ctx.beginPath();
          ctx.ellipse(cx, cy, cw, pRadius * 0.09, 0.06, 0, Math.PI * 2);
          ctx.fill();
        }

        // Subtle night-side city lights
        const rng = mulberry32(hashString(planetName) ^ 0x5555);
        ctx.fillStyle = biome.city;
        for (let i = 0; i < 24; i++) {
          const ang = rng() * Math.PI * 0.8 + 0.25;
          const rad = (0.35 + rng() * 0.56) * pRadius;
          const lx = px + Math.cos(ang) * rad;
          const ly = py - Math.sin(ang) * rad * 0.85;
          ctx.globalAlpha = 0.35 + 0.35 * Math.sin(this.worldTime * 2 + i);
          ctx.fillRect(lx, ly, 2, 2);
        }

        // Day/night terminator shadow
        ctx.globalAlpha = 1;
        const term = ctx.createLinearGradient(px - pRadius, py - pRadius * 0.6, px + pRadius * 0.9, py + pRadius * 0.6);
        term.addColorStop(0, "rgba(0,0,0,0)");
        term.addColorStop(0.55, "rgba(2,6,18,0.28)");
        term.addColorStop(1, "rgba(2,6,18,0.88)");
        ctx.fillStyle = term;
        ctx.fillRect(px - pRadius, py - pRadius, pRadius * 2, pRadius * 2);
        ctx.restore();
      } else {
        // Deep-space nebula wisps
        const n1 = ctx.createRadialGradient(w * 0.28, h * 0.32, 20, w * 0.28, h * 0.32, w * 0.38);
        n1.addColorStop(0, "rgba(88, 28, 135, 0.24)");
        n1.addColorStop(1, "rgba(0,0,0,0)");
        ctx.fillStyle = n1;
        ctx.fillRect(0, 0, w, h);

        const n2 = ctx.createRadialGradient(w * 0.72, h * 0.64, 20, w * 0.72, h * 0.64, w * 0.42);
        n2.addColorStop(0, "rgba(14, 116, 144, 0.2)");
        n2.addColorStop(1, "rgba(0,0,0,0)");
        ctx.fillStyle = n2;
        ctx.fillRect(0, 0, w, h);
      }
    }

    _drawGridPlane(ctx, bctx, bsx, bsy) {
      // Base holo-table slab translucent fill
      const c0 = this.project(-0.5, -0.5, 0);
      const c1 = this.project(9.5, -0.5, 0);
      const c2 = this.project(9.5, 9.5, 0);
      const c3 = this.project(-0.5, 9.5, 0);

      ctx.save();
      ctx.beginPath();
      ctx.moveTo(c0.x, c0.y);
      ctx.lineTo(c1.x, c1.y);
      ctx.lineTo(c2.x, c2.y);
      ctx.lineTo(c3.x, c3.y);
      ctx.closePath();
      ctx.fillStyle = "rgba(6, 18, 36, 0.42)";
      ctx.fill();
      ctx.strokeStyle = "rgba(56, 189, 248, 0.45)";
      ctx.lineWidth = 1.6;
      ctx.stroke();

      // Enemy Threat Heatmap overlay across tiles 0..9 x 0..9
      if (this.showHeatmap) {
        const refStacks = this.compiled.frames[this.frameIdx].stacks;
        const friendlyEmp = refStacks.get(this.selectedStackId)?.empire_id ?? 1;
        const enemies = [...refStacks.values()].filter((s) => s.count > 0 && !s.disengaged && s.empire_id !== friendlyEmp);
        for (let gx = 0; gx < 10; gx++) {
          for (let gy = 0; gy < 10; gy++) {
            let threat = 0;
            for (const e of enemies) {
              const r = this.compiled.profiles.get(e.stack_id)?.maxRange || 0;
              if (r <= 0) continue;
              const d = Math.max(Math.abs(gx - e.x), Math.abs(gy - e.y));
              if (d <= r) threat += 1;
            }
            if (threat > 0) {
              const p0 = this.project(gx - 0.5, gy - 0.5, 0);
              const p1 = this.project(gx + 0.5, gy - 0.5, 0);
              const p2 = this.project(gx + 0.5, gy + 0.5, 0);
              const p3 = this.project(gx - 0.5, gy + 0.5, 0);
              ctx.beginPath();
              ctx.moveTo(p0.x, p0.y);
              ctx.lineTo(p1.x, p1.y);
              ctx.lineTo(p2.x, p2.y);
              ctx.lineTo(p3.x, p3.y);
              ctx.closePath();
              ctx.fillStyle = `rgba(244, 63, 94, ${Math.min(0.46, 0.12 + threat * 0.11).toFixed(2)})`;
              ctx.fill();
            }
          }
        }
      }

      // 10x10 holographic grid lines
      ctx.strokeStyle = "rgba(103, 232, 249, 0.16)";
      ctx.lineWidth = 1;
      for (let i = 0; i <= 10; i++) {
        const a = this.project(i - 0.5, -0.5, 0);
        const b = this.project(i - 0.5, 9.5, 0);
        ctx.beginPath();
        ctx.moveTo(a.x, a.y);
        ctx.lineTo(b.x, b.y);
        ctx.stroke();

        const c = this.project(-0.5, i - 0.5, 0);
        const d = this.project(9.5, i - 0.5, 0);
        ctx.beginPath();
        ctx.moveTo(c.x, c.y);
        ctx.lineTo(d.x, d.y);
        ctx.stroke();
      }

      // Bloom outline on the holo-table rim
      bctx.save();
      bctx.scale(bsx, bsy);
      bctx.strokeStyle = "rgba(56, 189, 248, 0.28)";
      bctx.lineWidth = 4;
      bctx.beginPath();
      bctx.moveTo(c0.x, c0.y);
      bctx.lineTo(c1.x, c1.y);
      bctx.lineTo(c2.x, c2.y);
      bctx.lineTo(c3.x, c3.y);
      bctx.closePath();
      bctx.stroke();
      bctx.restore();
      ctx.restore();
    }

    _drawRangeOverlay(ctx, st) {
      const prof = this.compiled.profiles.get(st.stack_id);
      if (!prof || prof.maxRange <= 0) return;
      const minX = Math.max(0, Math.round(st.x) - prof.maxRange) - 0.5;
      const maxX = Math.min(9, Math.round(st.x) + prof.maxRange) + 0.5;
      const minY = Math.max(0, Math.round(st.y) - prof.maxRange) - 0.5;
      const maxY = Math.min(9, Math.round(st.y) + prof.maxRange) + 0.5;
      const p0 = this.project(minX, minY, 0.01);
      const p1 = this.project(maxX, minY, 0.01);
      const p2 = this.project(maxX, maxY, 0.01);
      const p3 = this.project(minX, maxY, 0.01);

      ctx.save();
      ctx.beginPath();
      ctx.moveTo(p0.x, p0.y);
      ctx.lineTo(p1.x, p1.y);
      ctx.lineTo(p2.x, p2.y);
      ctx.lineTo(p3.x, p3.y);
      ctx.closePath();
      ctx.fillStyle = prof.hasTorp ? "rgba(245, 196, 94, 0.09)" : "rgba(56, 189, 248, 0.09)";
      ctx.fill();
      ctx.strokeStyle = prof.hasTorp ? "rgba(245, 196, 94, 0.65)" : "rgba(56, 189, 248, 0.65)";
      ctx.lineWidth = 1.6;
      ctx.setLineDash([6, 4]);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.restore();
    }

    _drawSalvageField(ctx) {
      for (const m of this.salvageField) {
        const pt = this.project(m.gx, m.gy, m.gz);
        const tw = 0.45 + 0.55 * Math.sin(this.worldTime * 3.1 + m.phase);
        ctx.fillStyle = m.color;
        ctx.globalAlpha = 0.35 + tw * 0.55;
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, m.size, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.globalAlpha = 1;
    }

    _drawSquadron(ctx, bctx, bsx, bsy, st) {
      const prof = this.compiled.profiles.get(st.stack_id);
      const formation = this.compiled.formations.get(st.stack_id) || [{ fx: 0, fy: 0, fz: 0, scarPhase: 0 }];
      const basePt = this.project(st.x, st.y, 0);
      const shipPt = this.project(st.x, st.y, st.gz);
      const col = empireColor(st.empire_id);
      const isSelected = st.stack_id === this.selectedStackId;
      const hitFlash = this.hitFlashByStack.get(st.stack_id) || 0;
      const recoilX = hitFlash > 0 ? (Math.random() - 0.5) * hitFlash * 5 : 0;
      const recoilY = hitFlash > 0 ? (Math.random() - 0.5) * hitFlash * 5 : 0;

      // Vertical Holo-Pin stem connecting floating stack to tile base ring
      if (this.cam.pitch >= 6) {
        ctx.save();
        ctx.strokeStyle = col;
        ctx.globalAlpha = isSelected ? 0.85 : 0.42;
        ctx.lineWidth = isSelected ? 1.8 : 1;
        ctx.beginPath();
        ctx.moveTo(basePt.x, basePt.y);
        ctx.lineTo(shipPt.x, shipPt.y);
        ctx.stroke();

        ctx.beginPath();
        ctx.ellipse(basePt.x, basePt.y, Math.max(6, basePt.scale * 0.28), Math.max(3, basePt.scale * 0.14), 0, 0, Math.PI * 2);
        ctx.strokeStyle = isSelected ? "#fde68a" : col;
        ctx.stroke();
        ctx.restore();
      }

      // Draw active living sub-ships in formation!
      const liveSubs = activeSubShipCount(formation.length, st.count, st.initial_count);
      const armorFrac = st.max_armor > 0 ? st.armor / st.max_armor : 1;
      const shdFrac = st.max_shields > 0 ? st.shields / st.max_shields : 0;
      const turretAng = this.turretAngles.get(st.stack_id) ?? st.facing;

      for (let i = 0; i < liveSubs; i++) {
        const sub = formation[i];
        const sp = this.project(st.x + sub.fx, st.y + sub.fy, st.gz + (this.cam.pitch >= 6 ? sub.fz : 0));
        const bob = Math.sin(this.worldTime * 2.2 + sub.scarPhase) * (prof.hullClass === "starbase" ? 1.2 : 1.8);
        const shipR = sp.scale * prof.baseScale * (liveSubs > 8 ? 0.36 : 0.44);

        drawShip(ctx, bctx, {
          profile: prof,
          x: sp.x + recoilX,
          y: sp.y + recoilY + bob,
          radius: shipR,
          facing: st.facing,
          turretAngle: turretAng,
          color: hitFlash > 0.4 ? "#ffffff" : col,
          outlineColor: isSelected ? "#fef08a" : "#0b1220",
          pitchDeg: this.cam.pitch,
          bankAmount: st.bank,
          thrustAmount: Math.max(st.thrust, prof.hullClass === "starbase" ? 0 : 0.22),
          armorFrac,
          timeSec: this.worldTime,
          scarPhase: sub.scarPhase,
          bloomScaleX: bsx,
          bloomScaleY: bsy,
        });
      }

      // Compact floating label + dual Shield / Armor bars above stack
      const barW = Math.max(26, Math.min(54, shipPt.scale * 0.62));
      const tagY = shipPt.y - Math.max(22, shipPt.scale * 0.45);
      ctx.save();
      ctx.font = "bold 10.5px ui-monospace, monospace";
      ctx.textAlign = "center";
      const cleanName = String(st.design.name || "Ship").replace(/\s*\([^)]*\)\s*$/, "").trim();
      const shortName = cleanName.length > 15 ? cleanName.split(" ")[0].slice(0, 14) : cleanName;
      const tag = st.count > 1 ? `${shortName} ×${st.count}` : shortName;
      ctx.strokeStyle = "rgba(2, 6, 14, 0.9)";
      ctx.lineWidth = 3;
      ctx.strokeText(tag, shipPt.x, tagY);
      ctx.fillStyle = isSelected ? "#fef3c7" : "#e2e8f0";
      ctx.fillText(tag, shipPt.x, tagY);

      const bx = shipPt.x - barW / 2;
      ctx.fillStyle = "rgba(2, 6, 14, 0.85)";
      ctx.fillRect(bx, tagY + 4, barW, 3);
      ctx.fillRect(bx, tagY + 8, barW, 3);
      if (shdFrac > 0) {
        ctx.fillStyle = "#38bdf8";
        ctx.fillRect(bx, tagY + 4, barW * clamp(shdFrac, 0, 1), 3);
      }
      ctx.fillStyle = "#f59e0b";
      ctx.fillRect(bx, tagY + 8, barW * clamp(armorFrac, 0, 1), 3);
      ctx.restore();

      // Hit-test target for click-to-inspect
      this.lastScreenHits.push({
        stackId: st.stack_id,
        x: shipPt.x,
        y: shipPt.y,
        r: Math.max(16, shipPt.scale * 0.42),
      });
    }

    _drawActiveWeapons(ctx, bctx, bsx, bsy, visualStacks) {
      let activeClips = [];
      if (this.playMode === "choreo") {
        activeClips = this.compiled.clips.filter(
          (c) => (c.kind === "beam" || c.kind === "torp") && this.simTime >= c.tStart && this.simTime <= c.tEnd
        );
      } else {
        const fr = this.compiled.frames[this.frameIdx];
        if (fr?.action && (fr.action.kind === "beam" || fr.action.kind === "torp")) {
          activeClips = [{ kind: fr.action.kind, action: fr.action, tStart: 0, tEnd: 1, frameIdx: fr.idx }];
        }
      }

      for (const c of activeClips) {
        const a = c.action;
        const t = this.playMode === "choreo" ? clamp((this.simTime - c.tStart) / Math.max(0.05, c.tEnd - c.tStart), 0, 1) : 0.48;
        const sa = visualStacks.get(a.attackerId);
        const st = visualStacks.get(a.targetId);
        const p1 = this.project(sa ? sa.x : a.fromX, sa ? sa.y : a.fromY, sa ? sa.gz : 0.2);
        const p2 = this.project(st ? st.x : a.toX, st ? st.y : a.toY, st ? st.gz : 0.2);

        if (a.kind === "beam") {
          const style = a.beamStyle || "laser";
          const pal = beamPalette(style);

          // Heavy beam capacitor charge-up flash!
          if (style === "heavy" && t < 0.3) {
            const charge = t / 0.3;
            const r = (4 + charge * 18) * (1 - charge * 0.2);
            ctx.save();
            ctx.fillStyle = pal.core;
            ctx.beginPath();
            ctx.arc(p1.x, p1.y, r * 0.55, 0, Math.PI * 2);
            ctx.fill();
            ctx.restore();

            bctx.save();
            bctx.scale(bsx, bsy);
            const g = bctx.createRadialGradient(p1.x, p1.y, 0, p1.x, p1.y, r * 2.1);
            g.addColorStop(0, pal.core);
            g.addColorStop(0.45, pal.glow);
            g.addColorStop(1, "rgba(0,0,0,0)");
            bctx.fillStyle = g;
            bctx.beginPath();
            bctx.arc(p1.x, p1.y, r * 2.1, 0, Math.PI * 2);
            bctx.fill();
            bctx.restore();
            continue;
          }

          const fireT = style === "heavy" ? (t - 0.3) / 0.7 : t;
          const fade = Math.max(0, 1 - Math.pow(fireT, 1.8));
          const lw = (style === "heavy" ? 11 : style === "sapper" ? 6 : 4) * (0.6 + fade * 0.7);

          const drawBeamPath = (targetCtx) => {
            targetCtx.beginPath();
            if (style === "sapper") {
              // Jagged EMP lightning arc!
              const segs = 9;
              targetCtx.moveTo(p1.x, p1.y);
              for (let s = 1; s < segs; s++) {
                const frac = s / segs;
                const jitter = Math.sin(this.worldTime * 60 + s * 4.7 + c.frameIdx) * 12;
                const nx = -(p2.y - p1.y) / Math.max(1, Math.hypot(p2.x - p1.x, p2.y - p1.y));
                const ny = (p2.x - p1.x) / Math.max(1, Math.hypot(p2.x - p1.x, p2.y - p1.y));
                targetCtx.lineTo(lerp(p1.x, p2.x, frac) + nx * jitter, lerp(p1.y, p2.y, frac) + ny * jitter);
              }
              targetCtx.lineTo(p2.x, p2.y);
            } else if (style === "gatling") {
              // Rapid-fire tracer bolts raking across target squadron
              const dx = p2.x - p1.x;
              const dy = p2.y - p1.y;
              for (let k = 0; k < 4; k++) {
                const bt = (fireT * 2.2 + k * 0.25) % 1;
                const spread = (k - 1.5) * 9;
                const b0 = Math.max(0, bt - 0.2);
                targetCtx.moveTo(p1.x + dx * b0, p1.y + dy * b0);
                targetCtx.lineTo(p1.x + dx * bt + spread, p1.y + dy * bt + spread * 0.4);
              }
            } else {
              targetCtx.moveTo(p1.x, p1.y);
              targetCtx.lineTo(p2.x, p2.y);
            }
          };

          // Soft HDR bloom beam
          bctx.save();
          bctx.scale(bsx, bsy);
          bctx.strokeStyle = pal.glow;
          bctx.globalAlpha = fade * 0.9;
          bctx.lineWidth = lw * 2.4;
          bctx.lineCap = "round";
          drawBeamPath(bctx);
          bctx.stroke();
          bctx.restore();

          // Crisp core beam
          ctx.save();
          ctx.strokeStyle = pal.glow;
          ctx.globalAlpha = fade * 0.72;
          ctx.lineWidth = lw;
          ctx.lineCap = "round";
          drawBeamPath(ctx);
          ctx.stroke();

          ctx.strokeStyle = pal.core;
          ctx.globalAlpha = fade;
          ctx.lineWidth = Math.max(1.3, lw * 0.32);
          drawBeamPath(ctx);
          ctx.stroke();
          ctx.restore();
        } else {
          // Animated curved torpedo salvo + ECM decoy chaff misses!
          const shots = Math.min(20, Math.max(3, a.shots || 6));
          const hitCount = Math.round((shots * (a.hits || 0)) / Math.max(1, a.shots || 1));
          const rng = mulberry32(hashString(`${c.frameIdx}:${a.attackerId}:${a.targetId}`));
          const ang = Math.atan2(p2.y - p1.y, p2.x - p1.x);
          const perpX = -Math.sin(ang);
          const perpY = Math.cos(ang);
          const dist = Math.max(40, Math.hypot(p2.x - p1.x, p2.y - p1.y));

          // ECM chaff sparkles near jammed target
          if (a.targetHasJammer && a.shots > a.hits && t > 0.25 && t < 0.85) {
            ctx.save();
            for (let f = 0; f < 5; f++) {
              const fa = f * 1.25 + this.worldTime * 4;
              const fx = p2.x + Math.cos(fa) * 26;
              const fy = p2.y + Math.sin(fa) * 18;
              ctx.fillStyle = "#e9d5ff";
              ctx.globalAlpha = 0.65 * Math.sin((t - 0.25) / 0.6 * Math.PI);
              ctx.fillRect(fx - 2, fy - 2, 4, 4);
            }
            ctx.restore();
          }

          for (let s = 0; s < shots; s++) {
            const isHit = s < hitCount;
            const stagger = (s / shots) * 0.22;
            const stT = clamp((t - stagger) / 0.56, 0, 1);
            if (stT <= 0 || stT >= 1) continue;
            const arcSide = (s % 2 === 0 ? 1 : -1) * (20 + rng() * Math.min(80, dist * 0.36));
            const missOffX = isHit ? 0 : (rng() - 0.5) * 120;
            const missOffY = isHit ? 0 : (rng() - 0.5) * 95;
            const cork = isHit ? 0 : Math.sin(stT * 15 + s) * 14 * stT;

            const ctrlX = (p1.x + p2.x) * 0.5 + perpX * arcSide;
            const ctrlY = (p1.y + p2.y) * 0.5 + perpY * arcSide;
            const endX = p2.x + missOffX;
            const endY = p2.y + missOffY;

            const posAt = (u) => {
              const inv = 1 - u;
              return {
                x: inv * inv * p1.x + 2 * inv * u * ctrlX + u * u * endX + perpX * (isHit ? 0 : Math.sin(u * 15 + s) * 14 * u),
                y: inv * inv * p1.y + 2 * inv * u * ctrlY + u * u * endY + perpY * (isHit ? 0 : Math.sin(u * 15 + s) * 14 * u),
              };
            };

            const head = posAt(stT);
            const tail = posAt(Math.max(0, stT - 0.19));
            const torpCol = isHit ? "#fde68a" : a.targetHasJammer ? "#c084fc" : "#94a3b8";

            ctx.save();
            ctx.strokeStyle = torpCol;
            ctx.globalAlpha = isHit ? 0.78 : 0.48;
            ctx.lineWidth = isHit ? 2.1 : 1.4;
            ctx.beginPath();
            ctx.moveTo(tail.x, tail.y);
            ctx.lineTo(head.x + (isHit ? 0 : cork * 0.1), head.y);
            ctx.stroke();

            ctx.fillStyle = "#ffffff";
            ctx.globalAlpha = isHit ? 1 : 0.7;
            ctx.beginPath();
            ctx.arc(head.x, head.y, isHit ? 2.6 : 1.8, 0, Math.PI * 2);
            ctx.fill();
            ctx.restore();

            bctx.save();
            bctx.scale(bsx, bsy);
            bctx.fillStyle = isHit ? "rgba(251, 191, 36, 0.7)" : "rgba(192, 132, 252, 0.45)";
            bctx.beginPath();
            bctx.arc(head.x, head.y, isHit ? 6.5 : 4.2, 0, Math.PI * 2);
            bctx.fill();
            bctx.restore();
          }
        }
      }
    }

    _drawShieldBursts(ctx, bctx, bsx, bsy, visualStacks) {
      for (const b of this.shieldBursts) {
        const frac = b.life / b.maxLife;
        const pt = this.project(b.gx, b.gy, 0.2);
        const r = Math.max(20, pt.scale * 0.56) * (b.broke ? 1 + frac * 0.85 : 1 + frac * 0.2);
        ctx.save();
        ctx.translate(pt.x, pt.y);
        ctx.strokeStyle = b.broke ? "#e0f2fe" : "#38bdf8";
        ctx.fillStyle = "rgba(56, 189, 248, 0.14)";
        ctx.globalAlpha = 1 - frac;
        ctx.lineWidth = b.broke ? 2.6 : 2;
        // Hexagonal Fresnel shield bubble
        ctx.beginPath();
        for (let i = 0; i < 6; i++) {
          const ang = (i * Math.PI) / 3 + frac * (b.broke ? 0.4 : 0);
          const ox = b.broke ? Math.cos(ang) * frac * 22 : 0;
          const oy = b.broke ? Math.sin(ang) * frac * 22 : 0;
          const px = Math.cos(ang) * r + ox;
          const py = Math.sin(ang) * r * (this.cam.pitch > 20 ? 0.78 : 1) + oy;
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        }
        ctx.closePath();
        if (!b.broke) ctx.fill();
        ctx.stroke();
        ctx.restore();

        bctx.save();
        bctx.scale(bsx, bsy);
        bctx.strokeStyle = "#38bdf8";
        bctx.globalAlpha = (1 - frac) * 0.65;
        bctx.lineWidth = 6;
        bctx.beginPath();
        bctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
        bctx.stroke();
        bctx.restore();
      }
      // Also render gentle RS regen shimmer rings during round beat
      if (this.playMode === "choreo") {
        for (const c of this.compiled.clips) {
          if (c.kind === "round" && c.action?.regen?.length && this.simTime >= c.tStart && this.simTime <= c.tEnd + 0.35) {
            const frac = clamp((this.simTime - c.tStart) / 0.8, 0, 1);
            for (const rg of c.action.regen) {
              const st = visualStacks.get(rg.stackId);
              if (!st) continue;
              const pt = this.project(st.x, st.y, st.gz);
              ctx.save();
              ctx.strokeStyle = "#34d399";
              ctx.globalAlpha = (1 - frac) * 0.75;
              ctx.lineWidth = 2.2;
              ctx.beginPath();
              ctx.ellipse(pt.x, pt.y, 18 + frac * 28, 12 + frac * 18, 0, 0, Math.PI * 2);
              ctx.stroke();
              ctx.restore();
            }
          }
        }
      }
    }

    _drawShockwaves(ctx, bctx, bsx, bsy) {
      for (const s of this.shockwaves) {
        const frac = s.life / s.maxLife;
        const r = lerp(s.radius, s.maxRadius, easeOutCubic(frac));
        const alpha = 1 - frac;

        // Project planar ring onto 3D holo-table
        ctx.save();
        ctx.beginPath();
        const segs = 40;
        for (let i = 0; i <= segs; i++) {
          const ang = (i / segs) * Math.PI * 2;
          const p = this.project(s.gx + Math.cos(ang) * r, s.gy + Math.sin(ang) * r, 0.12);
          if (i === 0) ctx.moveTo(p.x, p.y);
          else ctx.lineTo(p.x, p.y);
        }
        ctx.strokeStyle = s.color;
        ctx.globalAlpha = alpha * 0.9;
        ctx.lineWidth = s.isPraxis ? 5 * alpha + 1.5 : 2.5;
        ctx.stroke();

        if (s.isPraxis) {
          // Secondary inner plasma wave & blinding core flash
          ctx.beginPath();
          for (let i = 0; i <= segs; i++) {
            const ang = (i / segs) * Math.PI * 2;
            const p = this.project(s.gx + Math.cos(ang) * r * 0.68, s.gy + Math.sin(ang) * r * 0.68, 0.16);
            if (i === 0) ctx.moveTo(p.x, p.y);
            else ctx.lineTo(p.x, p.y);
          }
          ctx.strokeStyle = s.secondary;
          ctx.globalAlpha = alpha * 0.65;
          ctx.lineWidth = 3;
          ctx.stroke();
        }
        ctx.restore();

        // Heavy bloom halo
        const cPt = this.project(s.gx, s.gy, 0.16);
        bctx.save();
        bctx.scale(bsx, bsy);
        if (s.isPraxis && frac < 0.45) {
          const fg = bctx.createRadialGradient(cPt.x, cPt.y, 0, cPt.x, cPt.y, 180 * (1 - frac));
          fg.addColorStop(0, "rgba(255, 255, 255, 0.95)");
          fg.addColorStop(0.35, "rgba(251, 191, 36, 0.7)");
          fg.addColorStop(1, "rgba(0,0,0,0)");
          bctx.fillStyle = fg;
          bctx.beginPath();
          bctx.arc(cPt.x, cPt.y, 180, 0, Math.PI * 2);
          bctx.fill();
        }
        bctx.strokeStyle = s.color;
        bctx.globalAlpha = alpha * 0.75;
        bctx.lineWidth = s.isPraxis ? 16 : 8;
        bctx.beginPath();
        for (let i = 0; i <= segs; i++) {
          const ang = (i / segs) * Math.PI * 2;
          const p = this.project(s.gx + Math.cos(ang) * r, s.gy + Math.sin(ang) * r, 0.12);
          if (i === 0) bctx.moveTo(p.x, p.y);
          else bctx.lineTo(p.x, p.y);
        }
        bctx.stroke();
        bctx.restore();
      }
    }

    _drawWarpStreaks(ctx, bctx, bsx, bsy) {
      for (const w of this.warpStreaks) {
        const frac = w.life / w.maxLife;
        const pt = this.project(w.gx, w.gy, 0.2);
        const len = 30 + frac * 220;
        ctx.save();
        ctx.strokeStyle = "#e0f2fe";
        ctx.globalAlpha = 1 - frac;
        ctx.lineWidth = 4 * (1 - frac) + 1;
        ctx.beginPath();
        ctx.moveTo(pt.x, pt.y);
        ctx.lineTo(pt.x + len, pt.y - len * 0.35);
        ctx.stroke();
        ctx.restore();

        bctx.save();
        bctx.scale(bsx, bsy);
        bctx.strokeStyle = "#38bdf8";
        bctx.globalAlpha = (1 - frac) * 0.85;
        bctx.lineWidth = 12 * (1 - frac) + 2;
        bctx.beginPath();
        bctx.moveTo(pt.x, pt.y);
        bctx.lineTo(pt.x + len, pt.y - len * 0.35);
        bctx.stroke();
        bctx.restore();
      }
    }

    _drawParticlesAndDebris(ctx, bctx, bsx, bsy) {
      for (const d of this.debris) {
        const alpha = 1 - d.life / d.maxLife;
        ctx.save();
        ctx.translate(d.x, d.y);
        ctx.rotate(d.rot);
        ctx.globalAlpha = alpha;
        ctx.strokeStyle = d.color;
        ctx.lineWidth = 2.6;
        ctx.beginPath();
        ctx.moveTo(-d.len * 0.5, 0);
        ctx.lineTo(d.len * 0.5, 0);
        ctx.stroke();
        ctx.fillStyle = "#fb923c";
        ctx.fillRect(-1.5, -1.5, 3, 3);
        ctx.restore();
      }

      for (const p of this.particles) {
        const alpha = 1 - p.life / p.maxLife;
        ctx.fillStyle = p.color;
        ctx.globalAlpha = alpha;
        ctx.beginPath();
        ctx.arc(p.x, p.y, p.size * (0.4 + alpha * 0.6), 0, Math.PI * 2);
        ctx.fill();

        if (p.size > 2.6) {
          bctx.fillStyle = p.color;
          bctx.globalAlpha = alpha * 0.65;
          bctx.beginPath();
          bctx.arc(p.x * bsx, p.y * bsy, p.size * 1.15, 0, Math.PI * 2);
          bctx.fill();
        }
      }
      ctx.globalAlpha = 1;
      bctx.globalAlpha = 1;
    }

    _drawCallouts(ctx) {
      ctx.save();
      ctx.textAlign = "center";
      for (const c of this.callouts) {
        const alpha = 1 - Math.pow(c.life / c.maxLife, 1.8);
        ctx.font = c.big ? "bold 14px ui-monospace, monospace" : "bold 11.5px ui-monospace, monospace";
        ctx.globalAlpha = alpha;
        ctx.strokeStyle = "rgba(2, 6, 14, 0.92)";
        ctx.lineWidth = 3.5;
        ctx.strokeText(c.text, c.x, c.y);
        ctx.fillStyle = c.color;
        ctx.fillText(c.text, c.x, c.y);
      }
      ctx.restore();
    }

    /* ---------- Sidebar, HUD & Momentum Ribbon ---------- */
    _renderLogDom() {
      const list = document.getElementById("log-list");
      list.innerHTML = this.compiled.frames
        .map((fr) => {
          const cls =
            fr.evKind === "round"
              ? "log-row round"
              : fr.hasKills
                ? "log-row kill"
                : "log-row";
          return `<div class="${cls}" data-frame-idx="${fr.idx}" data-ev-kind="${fr.evKind}" data-has-kills="${fr.hasKills ? 1 : 0}">${escHtml(fr.text)}</div>`;
        })
        .join("");
      list.querySelectorAll(".log-row").forEach((el) => {
        el.addEventListener("click", () => {
          this.setPlaying(false);
          this.seekFrame(Number(el.dataset.frameIdx));
        });
      });
      this.setLogFilter(this.logFilter);
    }

    _drawMomentumRibbon() {
      if (!this.compiled || !this.momW) return;
      const ctx = this.momCtx;
      const w = this.momW;
      const h = this.momH;
      const dpr = this.dpr || 1;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);

      const eids = this.compiled.empireIds;
      const pts = this.compiled.momentumPoints;
      if (!pts.length || !eids.length) return;

      // Stacked proportional power share ribbon (tug-of-war!)
      const e1 = eids[0];
      const e2 = eids[1] ?? null;
      if (e2 != null) {
        ctx.beginPath();
        ctx.moveTo(0, 0);
        for (const pt of pts) {
          const v1 = pt.totals[e1] || 0;
          const v2 = pt.totals[e2] || 0;
          const sum = v1 + v2;
          const share = sum > 0 ? v1 / sum : 0.5;
          ctx.lineTo(pt.tNorm * w, share * h);
        }
        ctx.lineTo(w, h);
        ctx.lineTo(0, h);
        ctx.closePath();
        ctx.fillStyle = "rgba(251, 113, 133, 0.36)";
        ctx.fill();

        ctx.beginPath();
        ctx.moveTo(0, 0);
        for (const pt of pts) {
          const v1 = pt.totals[e1] || 0;
          const v2 = pt.totals[e2] || 0;
          const sum = v1 + v2;
          const share = sum > 0 ? v1 / sum : 0.5;
          ctx.lineTo(pt.tNorm * w, share * h);
        }
        ctx.lineTo(w, 0);
        ctx.closePath();
        ctx.fillStyle = "rgba(56, 189, 248, 0.38)";
        ctx.fill();

        // Crisp center battle line
        ctx.beginPath();
        pts.forEach((pt, idx) => {
          const v1 = pt.totals[e1] || 0;
          const v2 = pt.totals[e2] || 0;
          const share = v1 + v2 > 0 ? v1 / (v1 + v2) : 0.5;
          if (idx === 0) ctx.moveTo(pt.tNorm * w, share * h);
          else ctx.lineTo(pt.tNorm * w, share * h);
        });
        ctx.strokeStyle = "rgba(240, 249, 255, 0.85)";
        ctx.lineWidth = 1.4;
        ctx.stroke();
      }

      // Kill tick pins
      for (const pt of pts) {
        if (!pt.hasKills) continue;
        const x = pt.tNorm * w;
        ctx.strokeStyle = "rgba(253, 224, 71, 0.72)";
        ctx.lineWidth = 1.2;
        ctx.beginPath();
        ctx.moveTo(x, 0);
        ctx.lineTo(x, 6);
        ctx.stroke();
      }

      // Playhead cursor
      const prog = this.playMode === "choreo"
        ? this.simTime / Math.max(0.01, this.compiled.totalDuration)
        : this.frameIdx / Math.max(1, this.compiled.frames.length - 1);
      const px = clamp(prog, 0, 1) * w;
      ctx.strokeStyle = "#fde68a";
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(px, 0);
      ctx.lineTo(px, h);
      ctx.stroke();
    }

    _syncSidebarAndHud() {
      if (!this.compiled) return;
      const fr = this.compiled.frames[this.frameIdx];
      if (!fr) return;

      // Scrubber & label
      const scrubber = document.getElementById("vcr-scrubber");
      const frac =
        this.playMode === "choreo"
          ? this.simTime / Math.max(0.01, this.compiled.totalDuration)
          : this.frameIdx / Math.max(1, this.compiled.frames.length - 1);
      scrubber.value = String(Math.round(clamp(frac, 0, 1) * 1000));
      document.getElementById("step-label").textContent =
        this.playMode === "choreo"
          ? `Rd ${fr.round} • ${this.simTime.toFixed(1)}s / ${this.compiled.totalDuration.toFixed(1)}s`
          : `Rd ${fr.round} • Step ${this.frameIdx}/${this.compiled.frames.length - 1}`;

      // Force tally pills
      const byEmp = new Map();
      for (const st of fr.stacks.values()) {
        const prev = byEmp.get(st.empire_id) || { alive: 0, init: 0 };
        prev.alive += st.count;
        prev.init += st.initial_count;
        byEmp.set(st.empire_id, prev);
      }
      document.getElementById("force-tally").innerHTML = [...byEmp.entries()]
        .sort((a, b) => a[0] - b[0])
        .map(([eid, c]) => {
          const col = empireColor(eid);
          return `<span class="tally-pill" style="border-color:${col};"><span class="dot" style="background:${col};"></span>Emp #${eid}: <strong>${c.alive}</strong>/${c.init}</span>`;
        })
        .join("");

      // End salvage banner
      const salBanner = document.getElementById("salvage-banner");
      const endReached = this.frameIdx >= this.compiled.frames.length - 1;
      if (endReached) {
        const sal = this.compiled.replay.salvage || {};
        const win = this.compiled.replay.winner_empire;
        salBanner.textContent = `Winner: ${win ? `Emp #${win}` : "Draw"} • Salvage I:${sal.ironium || 0} B:${sal.boranium || 0} G:${sal.germanium || 0}`;
        salBanner.classList.add("show");
      } else {
        salBanner.classList.remove("show");
      }

      // Roster
      const rosterEl = document.getElementById("roster-list");
      const sorted = [...fr.stacks.values()].sort((a, b) => a.empire_id - b.empire_id || a.stack_id - b.stack_id);
      document.getElementById("roster-count-lbl").textContent = `${sorted.length} stacks`;
      rosterEl.innerHTML = sorted
        .map((st) => {
          const col = empireColor(st.empire_id);
          const sel = st.stack_id === this.selectedStackId ? "selected" : "";
          const stateCls = st.count <= 0 ? "dead" : st.disengaged ? "warp" : "";
          const totalMax = Math.max(1, st.max_shields + st.max_armor);
          const shdW = Math.round((st.shields / totalMax) * 100);
          const armW = Math.round((st.armor / totalMax) * 100);
          return `<button type="button" class="roster-item ${sel} ${stateCls}" data-sid="${st.stack_id}">
            <span class="dot" style="background:${col};"></span>
            <span class="roster-name">#${st.stack_id} ${escHtml(st.design.name)}</span>
            <span class="roster-count">${st.disengaged ? "WARP" : `${st.count}/${st.initial_count}`}</span>
            <span class="roster-bar"><span class="shd" style="width:${shdW}%"></span><span class="arm" style="width:${armW}%"></span></span>
          </button>`;
        })
        .join("");
      rosterEl.querySelectorAll("[data-sid]").forEach((btn) =>
        btn.addEventListener("click", () => {
          this.selectedStackId = Number(btn.dataset.sid);
          this._syncSidebarAndHud();
        })
      );

      // Tactical Inspector
      const inspEl = document.getElementById("inspector-card");
      const inspBadge = document.getElementById("insp-badge");
      const st = fr.stacks.get(this.selectedStackId);
      if (st) {
        const prof = this.compiled.profiles.get(st.stack_id);
        const col = empireColor(st.empire_id);
        inspBadge.innerHTML = `<span class="tag-badge" style="border-color:${col};color:${col};">Emp #${st.empire_id}</span>`;
        const shdPct = st.max_shields > 0 ? Math.round((st.shields / st.max_shields) * 100) : 0;
        const armPct = st.max_armor > 0 ? Math.round((st.armor / st.max_armor) * 100) : 0;
        const pills = (st.design.slots || [])
          .filter((sl) => sl.count > 0 && sl.component)
          .map((sl) => `<span class="comp-pill">${sl.count}× ${escHtml(sl.component)}</span>`)
          .join("");
        const traits = [];
        if (prof.hasJammer) traits.push(`<span class="tag-badge ecm">ECM</span>`);
        if (st.has_shield_regen) traits.push(`<span class="tag-badge rs">RS</span>`);
        if (prof.hasStargate) traits.push(`<span class="tag-badge">GATE</span>`);
        if (prof.hasMassDriver) traits.push(`<span class="tag-badge">DRIVER</span>`);
        inspEl.innerHTML = `
          <div class="insp-head">
            <strong>#${st.stack_id} ${escHtml(st.design.name)}</strong>
            <span style="display:flex;gap:4px;">${traits.join("")}</span>
          </div>
          <div class="insp-meta">${escHtml(st.design.hull)} • ${st.count}/${st.initial_count} ships • Spd ${st.battle_speed.toFixed(2)} • R${prof.maxRange} • ${st.kills_scored} kills</div>
          <div class="hp-row"><span style="color:#7dd3fc;">SHD ${st.shields}</span><div class="hp-track"><div class="hp-fill shd" style="width:${shdPct}%"></div></div></div>
          <div class="hp-row"><span style="color:#fbbf24;">ARM ${st.armor}</span><div class="hp-track"><div class="hp-fill arm" style="width:${armPct}%"></div></div></div>
          <div class="comp-pills">${pills}</div>
        `;
      } else {
        inspBadge.innerHTML = "";
        inspEl.innerHTML = `<div style="color:var(--muted);">Select a squadron to inspect.</div>`;
      }

      // Highlight active combat log row
      document.querySelectorAll("#log-list .log-row").forEach((row) => {
        row.classList.toggle("active", Number(row.dataset.frameIdx) === this.frameIdx);
      });

      this._drawMomentumRibbon();
    }
  }

  window.addEventListener("DOMContentLoaded", () => {
    window.VcrProto.app = new VcrPrototypeApp();
  });
})();
