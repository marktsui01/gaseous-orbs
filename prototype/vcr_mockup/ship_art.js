/* Procedural ship silhouettes, WYSIWYG hardpoints, living squadron formations,
 * 2.5D hull extrusion, independent rotating turrets, and battle scars.
 */
(function () {
  "use strict";

  window.VcrProto = window.VcrProto || {};

  function mulberry32(seed) {
    let a = seed >>> 0;
    return function () {
      a |= 0;
      a = (a + 0x6d2b79f5) | 0;
      let t = Math.imul(a ^ (a >>> 15), 1 | a);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  function hashString(str) {
    let h = 2166136261 >>> 0;
    const s = String(str || "");
    for (let i = 0; i < s.length; i++) {
      h ^= s.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    return h >>> 0;
  }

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
  const FREIGHTER_HULLS = new Set([
    "SmallFreighter",
    "MediumFreighter",
    "LargeFreighter",
    "SuperFreighter",
    "FuelTransport",
    "SuperFuelXport",
    "ColonyShip",
    "MiniColonyShip",
    "MiniMiner",
    "Miner",
    "MaxiMiner",
    "UltraMiner",
    "MiniMineLayer",
    "SuperMineLayer",
  ]);

  const HIGH_ENGINES = new Set([
    "TransGalacticDrive",
    "TransGalacticScoop",
    "TransGalacticMizerScoop",
    "TransGalacticSuperScoop",
    "Interspace10",
    "GalaxyScoop",
    "EnigmaPulsar",
  ]);
  const MID_ENGINES = new Set([
    "DaddyLongLegs7",
    "LongHump6",
    "RadiatingHydroRam",
    "SubGalacticScoop",
    "AlphaDrive8",
    "FuelMizer",
  ]);

  function classifyHullClass(hullId) {
    if (STARBASE_HULLS.has(hullId)) return "starbase";
    if (CAPITAL_HULLS.has(hullId)) return "capital";
    if (CRUISER_HULLS.has(hullId)) return "cruiser";
    if (BOMBER_HULLS.has(hullId)) return "bomber";
    if (ESCORT_HULLS.has(hullId)) return "escort";
    if (FREIGHTER_HULLS.has(hullId)) return "freighter";
    return "freighter";
  }

  function buildDesignVisualProfile(design, stackId) {
    const hull = String(design?.hull || "Scout");
    const hullClass = classifyHullClass(hull);
    let engineTier = 1;
    let hasJammer = false;
    let hasStargate = false;
    let hasMassDriver = false;
    let hasCloak = false;
    let hasBomb = false;
    let hasMine = false;
    let maxBeamRange = 0;
    let maxTorpRange = 0;
    let hasBeam = false;
    let hasTorp = false;
    const rangeMap = window.VCR_WEAPON_RANGES || {};
    const sbBonus = hullClass === "starbase" ? 1 : 0;

    for (const sl of design?.slots || []) {
      const comp = String(sl?.component || "");
      const cnt = Number(sl?.count || 0);
      if (!comp || cnt <= 0) continue;
      if (HIGH_ENGINES.has(comp)) engineTier = Math.max(engineTier, 3);
      else if (MID_ENGINES.has(comp)) engineTier = Math.max(engineTier, 2);
      if (comp.startsWith("Jammer") || comp === "EnergyDampener") hasJammer = true;
      if (comp.startsWith("Stargate")) hasStargate = true;
      if (comp.includes("Driver")) hasMassDriver = true;
      if (comp.includes("Cloak")) hasCloak = true;
      if (comp.includes("Bomb")) hasBomb = true;
      if (comp.includes("Dispenser")) hasMine = true;
      const spec = rangeMap[comp];
      if (spec) {
        if (spec.kind === "beam") {
          hasBeam = true;
          maxBeamRange = Math.max(maxBeamRange, spec.range + sbBonus);
        } else if (spec.kind === "torp") {
          hasTorp = true;
          maxTorpRange = Math.max(maxTorpRange, spec.range + sbBonus);
        }
      }
    }

    let turretCount = 0;
    if (hullClass === "starbase") turretCount = hull === "UltraStation" || hull === "DeathStar" ? 4 : 3;
    else if (hullClass === "capital") turretCount = 3;
    else if (hullClass === "cruiser") turretCount = 2;

    const baseScale =
      hull === "DeathStar" || hull === "UltraStation"
        ? 1.65
        : hullClass === "starbase"
          ? hull === "SpaceDock"
            ? 1.15
            : 1.38
          : hullClass === "capital"
            ? 0.92
            : hullClass === "cruiser"
              ? 0.72
              : hullClass === "bomber"
                ? 0.6
                : hullClass === "freighter"
                  ? 0.56
                  : 0.44;

    const maxRange = hasBeam || hasTorp ? Math.max(hasBeam ? maxBeamRange : 0, hasTorp ? maxTorpRange : 0) : 0;

    return {
      hull,
      hullClass,
      engineTier,
      hasJammer,
      hasStargate,
      hasMassDriver,
      hasCloak,
      hasBomb,
      hasMine,
      hasBeam,
      hasTorp,
      maxBeamRange,
      maxTorpRange,
      maxRange,
      turretCount,
      baseScale,
      seed: hashString(`${stackId}:${hull}:${design?.name || ""}`),
    };
  }

  /* Returns deterministic local formation offsets (in tile fractions) for sub-ships. */
  function buildFormation(profile, initialCount) {
    const cls = profile.hullClass;
    const cap =
      cls === "starbase"
        ? 1
        : cls === "capital"
          ? 5
          : cls === "cruiser"
            ? 7
            : cls === "bomber"
              ? 8
              : 14;
    const n = Math.max(1, Math.min(cap, initialCount));
    const rng = mulberry32(profile.seed ^ 0x9e3779b9);
    const slots = [];

    if (n === 1) {
      slots.push({ fx: 0, fy: 0, fz: 0, scarPhase: rng() * 6.28 });
      return slots;
    }

    if (cls === "capital") {
      // Staggered broadside battle line
      for (let i = 0; i < n; i++) {
        const idx = i - (n - 1) / 2;
        slots.push({
          fx: idx * 0.24,
          fy: (i % 2 === 0 ? -0.09 : 0.1) + (rng() - 0.5) * 0.04,
          fz: (i % 2 === 0 ? 0.04 : -0.03),
          scarPhase: rng() * 6.28,
        });
      }
    } else if (cls === "cruiser" || cls === "bomber") {
      // V-chevron / delta wing
      slots.push({ fx: 0, fy: -0.2, fz: 0.03, scarPhase: rng() * 6.28 });
      let rank = 1;
      while (slots.length < n) {
        const side = slots.length % 2 === 1 ? -1 : 1;
        slots.push({
          fx: side * rank * 0.19,
          fy: -0.2 + rank * 0.16,
          fz: (side > 0 ? 0.02 : -0.02) + (rng() - 0.5) * 0.04,
          scarPhase: rng() * 6.28,
        });
        if (side === 1) rank += 1;
      }
    } else if (cls === "freighter") {
      // Tidy convoy grid
      const cols = Math.ceil(Math.sqrt(n));
      const rows = Math.ceil(n / cols);
      for (let i = 0; i < n; i++) {
        const c = i % cols;
        const r = Math.floor(i / cols);
        slots.push({
          fx: (c - (cols - 1) / 2) * 0.22,
          fy: (r - (rows - 1) / 2) * 0.21,
          fz: ((c + r) % 2) * 0.03,
          scarPhase: rng() * 6.28,
        });
      }
    } else {
      // Dynamic interceptor V-swarm
      slots.push({ fx: 0, fy: -0.24, fz: 0.04, scarPhase: rng() * 6.28 });
      let ring = 1;
      while (slots.length < n) {
        const perSide = ring + 1;
        for (let k = 0; k < perSide && slots.length < n; k++) {
          const frac = perSide === 1 ? 0 : k / (perSide - 1) - 0.5;
          const jitterX = (rng() - 0.5) * 0.045;
          const jitterY = (rng() - 0.5) * 0.045;
          slots.push({
            fx: frac * (0.28 + ring * 0.24) + jitterX,
            fy: -0.2 + ring * 0.17 + Math.abs(frac) * 0.09 + jitterY,
            fz: (rng() - 0.5) * 0.09,
            scarPhase: rng() * 6.28,
          });
        }
        ring += 1;
      }
    }

    // Clamp inside tile radius
    return slots.map((s) => ({
      fx: Math.max(-0.42, Math.min(0.42, s.fx)),
      fy: Math.max(-0.42, Math.min(0.42, s.fy)),
      fz: s.fz,
      scarPhase: s.scarPhase,
    }));
  }

  function activeSubShipCount(formationLen, aliveCount, initialCount) {
    if (aliveCount <= 0) return 0;
    if (initialCount <= 0) return formationLen;
    if (aliveCount >= initialCount) return formationLen;
    return Math.max(1, Math.min(formationLen, Math.ceil((aliveCount / initialCount) * formationLen)));
  }

  function hexToRgb(hex) {
    const clean = String(hex || "#74b3c7").replace("#", "");
    const n = parseInt(clean.length === 3 ? clean.replace(/(.)/g, "$1$1") : clean, 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  function shadeHex(hex, factor) {
    const [r, g, b] = hexToRgb(hex);
    const clamp = (v) => Math.max(0, Math.min(255, Math.round(v * factor)));
    return `rgb(${clamp(r)}, ${clamp(g)}, ${clamp(b)})`;
  }

  function engineColor(tier) {
    if (tier >= 3) return { core: "#f5d0fe", glow: "rgba(192, 132, 252, 0.85)", trail: "#c084fc" };
    if (tier === 2) return { core: "#e0f2fe", glow: "rgba(56, 189, 248, 0.85)", trail: "#38bdf8" };
    return { core: "#fef3c7", glow: "rgba(251, 191, 36, 0.8)", trail: "#f59e0b" };
  }

  /* Defines polygon path centered at (0,0), nose pointing UP (-Y), unit scale = r. */
  function traceHullPath(ctx, profile, r) {
    const h = profile.hull;
    const cls = profile.hullClass;
    ctx.beginPath();

    if (cls === "starbase") {
      const sides = h === "UltraStation" || h === "DeathStar" ? 12 : h === "SpaceDock" ? 6 : 8;
      for (let i = 0; i < sides; i++) {
        const ang = (i * Math.PI * 2) / sides + Math.PI / sides;
        const rad = i % 2 === 0 && h === "OrbitalStarbase" ? r * 1.12 : r * 1.02;
        const px = Math.cos(ang) * rad;
        const py = Math.sin(ang) * rad;
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      }
      ctx.closePath();
      return;
    }

    if (cls === "capital") {
      if (h === "Dreadnought" || h === "Nubian") {
        // Hammerhead broadside dreadnought
        ctx.moveTo(0, -r * 1.15);
        ctx.lineTo(r * 0.42, -r * 0.72);
        ctx.lineTo(r * 0.52, -r * 0.25);
        ctx.lineTo(r * 1.05, r * 0.08);
        ctx.lineTo(r * 0.96, r * 0.62);
        ctx.lineTo(r * 0.44, r * 0.52);
        ctx.lineTo(r * 0.34, r * 0.92);
        ctx.lineTo(0, r * 0.74);
        ctx.lineTo(-r * 0.34, r * 0.92);
        ctx.lineTo(-r * 0.44, r * 0.52);
        ctx.lineTo(-r * 0.96, r * 0.62);
        ctx.lineTo(-r * 1.05, r * 0.08);
        ctx.lineTo(-r * 0.52, -r * 0.25);
        ctx.lineTo(-r * 0.42, -r * 0.72);
      } else {
        // Heavy battleship spear-chevron with winged sponsons
        ctx.moveTo(0, -r * 1.18);
        ctx.lineTo(r * 0.38, -r * 0.36);
        ctx.lineTo(r * 0.96, r * 0.16);
        ctx.lineTo(r * 0.86, r * 0.68);
        ctx.lineTo(r * 0.34, r * 0.48);
        ctx.lineTo(r * 0.22, r * 0.86);
        ctx.lineTo(0, r * 0.68);
        ctx.lineTo(-r * 0.22, r * 0.86);
        ctx.lineTo(-r * 0.34, r * 0.48);
        ctx.lineTo(-r * 0.86, r * 0.68);
        ctx.lineTo(-r * 0.96, r * 0.16);
        ctx.lineTo(-r * 0.38, -r * 0.36);
      }
      ctx.closePath();
      return;
    }

    if (cls === "cruiser") {
      // Twin-nacelle combat cruiser
      ctx.moveTo(0, -r * 1.12);
      ctx.lineTo(r * 0.3, -r * 0.25);
      ctx.lineTo(r * 0.84, r * 0.18);
      ctx.lineTo(r * 0.78, r * 0.82);
      ctx.lineTo(r * 0.44, r * 0.86);
      ctx.lineTo(r * 0.28, r * 0.48);
      ctx.lineTo(0, r * 0.68);
      ctx.lineTo(-r * 0.28, r * 0.48);
      ctx.lineTo(-r * 0.44, r * 0.86);
      ctx.lineTo(-r * 0.78, r * 0.82);
      ctx.lineTo(-r * 0.84, r * 0.18);
      ctx.lineTo(-r * 0.3, -r * 0.25);
      ctx.closePath();
      return;
    }

    if (cls === "bomber") {
      // Wide swept stealth/flying-wing bomber
      ctx.moveTo(0, -r * 0.68);
      ctx.lineTo(r * 1.18, r * 0.38);
      ctx.lineTo(r * 0.78, r * 0.62);
      ctx.lineTo(r * 0.32, r * 0.36);
      ctx.lineTo(0, r * 0.56);
      ctx.lineTo(-r * 0.32, r * 0.36);
      ctx.lineTo(-r * 0.78, r * 0.62);
      ctx.lineTo(-r * 1.18, r * 0.38);
      ctx.closePath();
      return;
    }

    if (cls === "freighter") {
      if (h.includes("MineLayer")) {
        ctx.moveTo(0, -r * 0.92);
        ctx.lineTo(r * 0.68, -r * 0.35);
        ctx.lineTo(r * 0.74, r * 0.58);
        ctx.lineTo(r * 0.28, r * 0.86);
        ctx.lineTo(-r * 0.28, r * 0.86);
        ctx.lineTo(-r * 0.74, r * 0.58);
        ctx.lineTo(-r * 0.68, -r * 0.35);
      } else {
        // Chunky twin-pod cargo barge
        ctx.moveTo(-r * 0.42, -r * 0.88);
        ctx.lineTo(r * 0.42, -r * 0.88);
        ctx.lineTo(r * 0.78, -r * 0.42);
        ctx.lineTo(r * 0.82, r * 0.52);
        ctx.lineTo(r * 0.46, r * 0.82);
        ctx.lineTo(-r * 0.46, r * 0.82);
        ctx.lineTo(-r * 0.82, r * 0.52);
        ctx.lineTo(-r * 0.78, -r * 0.42);
      }
      ctx.closePath();
      return;
    }

    // Escorts
    if (h === "Scout") {
      ctx.moveTo(0, -r * 1.18);
      ctx.lineTo(r * 0.42, r * 0.64);
      ctx.lineTo(0, r * 0.34);
      ctx.lineTo(-r * 0.42, r * 0.64);
    } else if (h === "Privateer") {
      ctx.moveTo(0, -r * 1.04);
      ctx.lineTo(r * 0.72, -r * 0.14);
      ctx.lineTo(r * 0.56, r * 0.78);
      ctx.lineTo(0, r * 0.42);
      ctx.lineTo(-r * 0.56, r * 0.78);
      ctx.lineTo(-r * 0.72, -r * 0.14);
    } else if (h === "Destroyer") {
      ctx.moveTo(0, -r * 1.08);
      ctx.lineTo(r * 0.36, -r * 0.22);
      ctx.lineTo(r * 0.78, r * 0.48);
      ctx.lineTo(r * 0.34, r * 0.76);
      ctx.lineTo(0, r * 0.48);
      ctx.lineTo(-r * 0.34, r * 0.76);
      ctx.lineTo(-r * 0.78, r * 0.48);
      ctx.lineTo(-r * 0.36, -r * 0.22);
    } else {
      // Frigate wedge
      ctx.moveTo(0, -r * 1.02);
      ctx.lineTo(r * 0.76, r * 0.72);
      ctx.lineTo(0, r * 0.38);
      ctx.lineTo(-r * 0.76, r * 0.72);
    }
    ctx.closePath();
  }

  function drawTurret(ctx, tx, ty, turretAngle, r, outlineColor, accentColor) {
    ctx.save();
    ctx.translate(tx, ty);
    ctx.rotate(turretAngle);
    ctx.fillStyle = outlineColor;
    ctx.beginPath();
    ctx.arc(0, 0, Math.max(1.8, r * 0.14), 0, Math.PI * 2);
    ctx.fill();
    ctx.strokeStyle = accentColor;
    ctx.lineWidth = Math.max(1.2, r * 0.08);
    ctx.beginPath();
    ctx.moveTo(-r * 0.05, 0);
    ctx.lineTo(-r * 0.05, -r * 0.34);
    ctx.moveTo(r * 0.05, 0);
    ctx.lineTo(r * 0.05, -r * 0.34);
    ctx.stroke();
    ctx.restore();
  }

  /* Renders a single sub-ship onto main ctx (+ optional glow onto bloomCtx). */
  function drawShip(ctx, bloomCtx, opts) {
    const {
      profile,
      x,
      y,
      radius,
      facing,
      turretAngle,
      color,
      outlineColor,
      pitchDeg,
      bankAmount,
      thrustAmount,
      armorFrac,
      timeSec,
      scarPhase,
      bloomScaleX,
      bloomScaleY,
    } = opts;

    const r = Math.max(3.5, radius);
    const isSb = profile.hullClass === "starbase";
    const extrude = Math.max(0, Math.min(1, pitchDeg / 55)) * r * (isSb ? 0.34 : 0.24);
    const darkBase = shadeHex(color, 0.38);
    const midFill = shadeHex(color, 0.92);
    const topHi = shadeHex(color, 1.32);
    const bankScale = 1 - Math.min(0.28, Math.abs(bankAmount || 0) * 0.28);

    // 2.5D extruded underside thickness
    if (extrude > 0.6) {
      ctx.save();
      ctx.translate(x, y + extrude);
      if (isSb) {
        ctx.rotate((timeSec * 0.16) % (Math.PI * 2));
      } else {
        ctx.rotate(facing);
        ctx.scale(bankScale, 1);
      }
      traceHullPath(ctx, profile, r);
      ctx.fillStyle = darkBase;
      ctx.fill();
      ctx.restore();
    }

    // Main hull body
    ctx.save();
    ctx.translate(x, y);
    if (isSb) {
      ctx.rotate((timeSec * 0.16) % (Math.PI * 2));
    } else {
      ctx.rotate(facing);
      ctx.scale(bankScale, 1);
    }

    // Thruster plumes for mobile ships
    if (!isSb && thrustAmount > 0.05) {
      const ec = engineColor(profile.engineTier);
      const flareLen = r * (0.45 + thrustAmount * 1.1 + Math.sin(timeSec * 38 + scarPhase) * 0.14);
      const offsets =
        profile.hullClass === "capital"
          ? [-0.36, 0, 0.36]
          : profile.hullClass === "cruiser"
            ? [-0.56, 0.56]
            : profile.hullClass === "bomber"
              ? [-0.32, 0.32]
              : [0];
      const baseY = profile.hullClass === "bomber" ? r * 0.42 : r * 0.62;
      for (const ox of offsets) {
        const ex = ox * r;
        const grad = ctx.createLinearGradient(ex, baseY, ex, baseY + flareLen);
        grad.addColorStop(0, ec.core);
        grad.addColorStop(0.42, ec.glow);
        grad.addColorStop(1, "rgba(0,0,0,0)");
        ctx.fillStyle = grad;
        ctx.beginPath();
        ctx.moveTo(ex - r * 0.13, baseY);
        ctx.lineTo(ex + r * 0.13, baseY);
        ctx.lineTo(ex, baseY + flareLen);
        ctx.closePath();
        ctx.fill();
      }
      if (bloomCtx && thrustAmount > 0.25) {
        bloomCtx.save();
        bloomCtx.scale(bloomScaleX, bloomScaleY);
        bloomCtx.translate(x, y);
        bloomCtx.rotate(facing);
        bloomCtx.fillStyle = ec.glow;
        bloomCtx.globalAlpha = 0.28 + thrustAmount * 0.25;
        bloomCtx.beginPath();
        bloomCtx.ellipse(0, baseY + flareLen * 0.35, r * 0.45, flareLen * 0.65, 0, 0, Math.PI * 2);
        bloomCtx.fill();
        bloomCtx.restore();
      }
    }

    // Subtle cloak phase transparency
    if (profile.hasCloak) {
      ctx.globalAlpha = 0.72 + Math.sin(timeSec * 3.5 + scarPhase) * 0.1;
    }

    // Hull base fill + rim
    const hullGrad = ctx.createLinearGradient(-r, -r, r, r);
    hullGrad.addColorStop(0, topHi);
    hullGrad.addColorStop(0.55, midFill);
    hullGrad.addColorStop(1, darkBase);
    traceHullPath(ctx, profile, r);
    ctx.fillStyle = hullGrad;
    ctx.fill();
    ctx.strokeStyle = outlineColor;
    ctx.lineWidth = Math.max(0.9, Math.min(2.1, r * 0.085));
    ctx.lineJoin = "round";
    ctx.stroke();

    // Hull interior details (WYSIWYG hardpoints)
    if (isSb) {
      // Counter-rotating inner dock ring
      ctx.save();
      ctx.rotate((-timeSec * 0.34) % (Math.PI * 2));
      ctx.strokeStyle = profile.hasStargate ? "#67e8f9" : "rgba(255,255,255,0.45)";
      ctx.lineWidth = Math.max(1.2, r * 0.09);
      ctx.beginPath();
      ctx.arc(0, 0, r * 0.56, 0, Math.PI * 2);
      ctx.stroke();

      // Structural spokes
      ctx.strokeStyle = "rgba(15, 23, 42, 0.72)";
      ctx.lineWidth = Math.max(1.1, r * 0.075);
      const spokes = profile.hull === "UltraStation" || profile.hull === "DeathStar" ? 6 : 4;
      for (let i = 0; i < spokes; i++) {
        const a = (i * Math.PI * 2) / spokes;
        ctx.beginPath();
        ctx.moveTo(Math.cos(a) * r * 0.24, Math.sin(a) * r * 0.24);
        ctx.lineTo(Math.cos(a) * r * 0.96, Math.sin(a) * r * 0.96);
        ctx.stroke();
      }
      // Stargate portal core glow
      if (profile.hasStargate) {
        const coreGrad = ctx.createRadialGradient(0, 0, 0, 0, 0, r * 0.34);
        coreGrad.addColorStop(0, "#ecfeff");
        coreGrad.addColorStop(0.55, "rgba(34, 211, 238, 0.85)");
        coreGrad.addColorStop(1, "rgba(34, 211, 238, 0)");
        ctx.fillStyle = coreGrad;
        ctx.beginPath();
        ctx.arc(0, 0, r * 0.34, 0, Math.PI * 2);
        ctx.fill();
        if (bloomCtx) {
          bloomCtx.save();
          bloomCtx.scale(bloomScaleX, bloomScaleY);
          bloomCtx.fillStyle = "rgba(34, 211, 238, 0.35)";
          bloomCtx.beginPath();
          bloomCtx.arc(x, y, r * 0.85, 0, Math.PI * 2);
          bloomCtx.fill();
          bloomCtx.restore();
        }
      }
      // Mass Driver axial accelerator rail
      if (profile.hasMassDriver) {
        ctx.strokeStyle = "#fde68a";
        ctx.lineWidth = Math.max(1.3, r * 0.085);
        ctx.beginPath();
        ctx.moveTo(0, -r * 0.92);
        ctx.lineTo(0, -r * 0.38);
        ctx.stroke();
      }
      ctx.restore();
    } else {
      // Panel ridge / cockpit glint
      ctx.fillStyle = "rgba(255, 255, 255, 0.36)";
      ctx.beginPath();
      ctx.moveTo(0, -r * 0.72);
      ctx.lineTo(r * 0.14, -r * 0.05);
      ctx.lineTo(-r * 0.14, -r * 0.05);
      ctx.closePath();
      ctx.fill();

      // Freighter cargo pods
      if (profile.hullClass === "freighter" && !profile.hull.includes("MineLayer")) {
        ctx.fillStyle = "rgba(15, 23, 42, 0.45)";
        ctx.fillRect(-r * 0.56, -r * 0.25, r * 0.34, r * 0.65);
        ctx.fillRect(r * 0.22, -r * 0.25, r * 0.34, r * 0.65);
      }
    }

    // Jammer rotating ECM bar
    if (profile.hasJammer && r >= 7) {
      ctx.save();
      ctx.rotate(timeSec * 3.8 + scarPhase);
      ctx.strokeStyle = "#c084fc";
      ctx.lineWidth = Math.max(1, r * 0.07);
      ctx.beginPath();
      ctx.moveTo(-r * 0.36, 0);
      ctx.lineTo(r * 0.36, 0);
      ctx.stroke();
      ctx.restore();
    }

    // Battle scars (flickering fires on damaged hulls)
    if (armorFrac < 0.65 && armorFrac > 0) {
      const flicker = 0.55 + 0.45 * Math.sin(timeSec * 19 + scarPhase);
      ctx.fillStyle = `rgba(251, 146, 60, ${flicker.toFixed(2)})`;
      ctx.beginPath();
      ctx.arc(-r * 0.28, r * 0.18, Math.max(1.2, r * 0.14 * flicker), 0, Math.PI * 2);
      if (armorFrac < 0.35) {
        ctx.arc(r * 0.24, -r * 0.12, Math.max(1.2, r * 0.12 * (1.2 - flicker * 0.4)), 0, Math.PI * 2);
      }
      ctx.fill();
    }

    ctx.restore();

    // Independent dorsal turrets drawn in world screen angle so they track targets
    if (profile.turretCount > 0 && r >= 7 && typeof turretAngle === "number") {
      const tColor = shadeHex(color, 1.48);
      if (isSb) {
        const ringR = r * 0.56;
        for (let i = 0; i < profile.turretCount; i++) {
          const a = (i * Math.PI * 2) / profile.turretCount + timeSec * 0.16;
          drawTurret(ctx, x + Math.cos(a) * ringR, y + Math.sin(a) * ringR, turretAngle, r * 0.72, "#0f172a", tColor);
        }
      } else {
        const cosF = Math.cos(facing);
        const sinF = Math.sin(facing);
        const pts =
          profile.turretCount >= 3
            ? [[0, -r * 0.36], [-r * 0.28, r * 0.18], [r * 0.28, r * 0.18]]
            : [[-r * 0.22, 0.0], [r * 0.22, 0.0]];
        for (const [lx, ly] of pts) {
          const wx = x + lx * cosF - ly * sinF;
          const wy = y + lx * sinF + ly * cosF;
          drawTurret(ctx, wx, wy, turretAngle, r * 0.85, "#0f172a", tColor);
        }
      }
    }
  }

  window.VcrProto.ShipArt = {
    mulberry32,
    hashString,
    classifyHullClass,
    buildDesignVisualProfile,
    buildFormation,
    activeSubShipCount,
    drawShip,
    hexToRgb,
    shadeHex,
  };
})();
