import {
  api,
  armTwoClickConfirm,
  buildOmniscientFocusedGameState,
  cloakPctFromPoints,
  componentStatsSummary,
  computeSupersededComponentIds,
  escHtml,
  isComponentUnlockedForEmpire,
  isMysteryTraderComponent,
  traitReqLabels,
  traitReqStatus,
} from "./api.js";
import { empireColor } from "./starmap.js";
import { classifyHullVisual } from "./vcr_viewer.js";

function techReqLabel(req) {
  const parts = [];
  if (req.energy) parts.push(`En ${req.energy}`);
  if (req.weapons) parts.push(`Wp ${req.weapons}`);
  if (req.propulsion) parts.push(`Pr ${req.propulsion}`);
  if (req.construction) parts.push(`Co ${req.construction}`);
  if (req.electronics) parts.push(`El ${req.electronics}`);
  if (req.biotechnology) parts.push(`Bi ${req.biotechnology}`);
  return parts.length ? parts.join(", ") : "Tech 0";
}

export function slotAllowedTypes(sl) {
  return Array.isArray(sl?.allowed_types) && sl.allowed_types.length
    ? sl.allowed_types
    : sl?.slot_type
      ? [sl.slot_type]
      : [];
}

export function isSlotRequired(sl) {
  return Boolean(sl?.required || sl?.slot_type === "Engine");
}

export function formatSlotTypeLabel(sl) {
  const types = slotAllowedTypes(sl);
  const key = [...types].sort().join("|");
  switch (key) {
    case "Electrical|Mechanical|Scanner":
      return "Scanner / Elec / Mech";
    case "Electrical|Scanner":
      return "Scanner / Elec";
    case "Armor|Electrical|Mechanical|Scanner":
      return "Scan / Arm / Elec / Mech";
    case "Electrical|Orbital":
      return "Orbital / Elec";
    case "Armor|Shield":
      return "Shield / Armor";
    case "Shield|Weapon":
      return "Weapon / Shield";
    case "Electrical|Mechanical":
      return "Elec / Mech";
    case "Electrical|Mechanical|MineLayer":
      return "Mine / Elec / Mech";
    case "Electrical|Mechanical|Shield":
      return "Shield / Elec / Mech";
    case "MineLayer":
      return "Mine Layer";
    case "General":
      return "General Purpose";
    default:
      return types.length === 1 ? types[0] : types.join(" / ");
  }
}

export function slotCountBadgeText(sl) {
  return isSlotRequired(sl) ? `Req x${sl.max_count}` : `Max x${sl.max_count}`;
}

export function componentFitsHullSlot(comp, sl) {
  const allowed = Array.isArray(comp?.allowed_slots) ? comp.allowed_slots : [];
  return slotAllowedTypes(sl).some((t) => allowed.includes(t));
}

export function componentCategoryGroup(comp) {
  const k = comp?.kind;
  if (!k) return "Other";
  if (k === "TachyonDetector") return "Stealth & Anti-Cloak";
  if (k === "ColonyPod" || k === "OrbitalConstructionPod") return "Cargo & Colonization";
  if (k.Engine) return "Engines";
  if (k.Beam) return "Beam Weapons";
  if (k.Torpedo) return "Torpedoes & Missiles";
  if (k.Bomb) return "Orbital Bombs";
  if (k.Shield || k.ShieldWithCloak || k.Sharmor) return "Shields";
  if (k.Armor || k.ArmorWithCloak) return "Armor";
  if (k.Computer || k.Capacitor || k.CapacitorWithInit) return "Computers & Capacitors";
  if (k.Jammer || k.Deflector) return "Defense Electronics";
  if (k.Cloak || k.TachyonDetector) return "Stealth & Anti-Cloak";
  if (k.Scanner || k.ScannerWithStealAndCloak) return "Scanners";
  if (k.Thruster) return "Thrusters & Speed";
  if (k.FuelTank || k.FuelGenerator) return "Fuel & Tanks";
  if (k.Cargo || k.Colony || k.OrbitalConstruction) return "Cargo & Colonization";
  if (k.MineLayer) return "Mine Dispensers";
  if (k.Miner || k.Mining || k.OrbitalTerraform) return "Mining & Terraform";
  if (k.Stargate || k.MassDriver) return "Stargates & Drivers";
  return "Other";
}

export function effectiveTorpedoAccuracy(baseAccuracy, computerBonus) {
  const comp = Math.min(1.0, Math.max(0, Number(computerBonus || 0)));
  const raw = Number(baseAccuracy || 0) + (1 - Number(baseAccuracy || 0)) * comp;
  return Math.min(1.0, Math.max(0.01, raw));
}

export function computeDesignCombatSummary(st, race = null) {
  if (!st) {
    return {
      beamAlpha: 0,
      torpAlpha: 0,
      expectedVolley: 0,
      maxRange: 0,
      cloakPct: 0,
      fuelRangeIdealLy: 0,
      fuelRangeLabel: "0 ly",
    };
  }
  const capMult = Number(st.capacitor_mult || 1);
  const compBonus = Number(st.computer_bonus || 0);
  let beamAlpha = 0;
  let torpAlpha = 0;
  let expectedVolley = 0;
  let maxRange = 0;

  for (const w of st.weapons || []) {
    const raw = Number(w.count || 0) * Number(w.damage_per_shot || 0);
    maxRange = Math.max(maxRange, Number(w.range || 0));
    if (w.is_torpedo) {
      torpAlpha += raw;
      const effAcc = effectiveTorpedoAccuracy(w.base_accuracy, compBonus);
      expectedVolley += Math.round(raw * effAcc);
    } else {
      const b = Math.round(raw * capMult);
      beamAlpha += b;
      expectedVolley += b;
    }
  }

  const cloakPct = Math.round(cloakPctFromPoints(st.cloak_pts || 0));
  let fuelRangeIdealLy = null;
  let fuelRangeLabel = "Stationary";
  if (!st.is_starbase) {
    const w = Math.max(1, Math.min(10, Number(st.warp_speed || 1)));
    const eff = Number(st.fuel_eff?.[w - 1] ?? 100);
    const fuelGen = Number(st.fuel_gen_per_year || 0);
    const hasIfe = Array.isArray(race?.lrts) && race.lrts.includes("Ife");
    const distPerYr = w * w;
    const rawPerYr = Math.ceil((Math.max(1, Number(st.mass || 1)) * eff * distPerYr) / 20000);
    const burnPerYr = hasIfe ? Math.floor((rawPerYr * 85 + 50) / 100) : rawPerYr;

    if (w <= Number(st.free_warp || 0) || eff === 0 || burnPerYr <= fuelGen) {
      fuelRangeIdealLy = Infinity;
      fuelRangeLabel = `∞ @W${w}`;
    } else {
      const netBurnPerYr = burnPerYr - fuelGen;
      const ly = Math.floor((Number(st.fuel_capacity || 0) / netBurnPerYr) * distPerYr);
      fuelRangeIdealLy = ly;
      fuelRangeLabel = `${ly} ly @W${w}`;
    }
  }

  return {
    beamAlpha,
    torpAlpha,
    expectedVolley,
    maxRange,
    cloakPct,
    fuelRangeIdealLy,
    fuelRangeLabel,
  };
}

export function computeDesignStatsDelta(curStats, baseStats, race = null) {
  if (!curStats || !baseStats) return null;
  const curSum = computeDesignCombatSummary(curStats, race);
  const baseSum = computeDesignCombatSummary(baseStats, race);
  return {
    mass: (curStats.mass || 0) - (baseStats.mass || 0),
    speed: Number(
      (((curStats.battle_speed_quarters || 0) - (baseStats.battle_speed_quarters || 0)) * 0.25).toFixed(2)
    ),
    shields: (curStats.shields || 0) - (baseStats.shields || 0),
    armor: (curStats.armor || 0) - (baseStats.armor || 0),
    expectedVolley: curSum.expectedVolley - baseSum.expectedVolley,
    resources: (curStats.cost?.resources || 0) - (baseStats.cost?.resources || 0),
    ironium: (curStats.cost?.minerals?.ironium || 0) - (baseStats.cost?.minerals?.ironium || 0),
    boranium: (curStats.cost?.minerals?.boranium || 0) - (baseStats.cost?.minerals?.boranium || 0),
    germanium: (curStats.cost?.minerals?.germanium || 0) - (baseStats.cost?.minerals?.germanium || 0),
  };
}

const ROLE_TITLES = {
  kiter: "Kiter",
  brawler: "Brawler",
  scout: "Scout",
  bomber: "Bomber",
  cargo: "Freighter",
  tanker: "Tanker",
  miner: "Miner",
  fortress: "Fortress",
  colonizer: "Colonizer",
  minelayer: "Mine Layer",
};

const DEFAULT_DRAFT_NAME_RE =
  /^(?:Custom .+)|(?:.+ (?:Kiter|Brawler|Scout|Bomber|Freighter|Tanker|Miner|Fortress|Colonizer|Mine Layer))$/;

function unlockedSlotParts(hull, sl, catalog, emp) {
  return (catalog?.components || []).filter((c) => {
    if (!componentFitsHullSlot(c, sl)) return false;
    if (!isComponentUnlockedForEmpire(catalog, emp, c)) return false;
    if (!traitReqStatus(catalog.component_traits?.[c.id], emp.race).allowed) return false;
    if (c.id === "SettlersDelight" && hull.id !== "MiniColonyShip") return false;
    return true;
  });
}

function bestByScore(parts, scorer) {
  let best = null;
  let bestScore = -Infinity;
  for (const c of parts) {
    const s = scorer(c);
    if (s !== null && s !== undefined && s > bestScore) {
      bestScore = s;
      best = c;
    }
  }
  return best;
}

export function buildAutoFitDraft(hull, role, catalog, emp, preserveName = null) {
  const dedicatedWeapons = hull.slots.filter((s) => s.slot_type === "Weapon").length;
  const totalGeneral = hull.slots.filter((s) => s.slot_type === "General").length;
  const weaponGeneralQuota =
    !hull.is_starbase && dedicatedWeapons === 0 && (role === "kiter" || role === "brawler")
      ? totalGeneral >= 8
        ? 4
        : totalGeneral >= 2
          ? 2
          : 1
      : 0;

  let generalSeen = 0;
  let saSeen = 0;
  let thrusterSlots = 0;
  let hasComputer = false;
  let hasScanner = false;
  let orbitalIdx = 0;
  const pickedOrbitalIds = new Set();

  const avoidRadiating =
    role === "cargo" ||
    role === "colonizer" ||
    hull.id === "ColonyShip" ||
    hull.id === "MiniColonyShip" ||
    hull.cargo_capacity >= 70;
  const hasRs = Array.isArray(emp?.race?.lrts) && emp.race.lrts.includes("Rs");

  const pickBestEngine = (parts) =>
    bestByScore(parts, (c) => {
      const e = c.kind?.Engine;
      if (!e) return null;
      const radPenalty = e.is_radiating ? (avoidRadiating ? 500 : 4) : 0;
      if (role === "scout" || role === "cargo" || role === "tanker" || role === "colonizer") {
        return (
          (e.free_warp || 0) * 14 +
          (e.ideal_warp || 0) * 10 +
          (e.is_ramscoop ? 20 : 0) -
          radPenalty
        );
      }
      return (e.ideal_warp || 0) * 14 + (e.free_warp || 0) * 6 - radPenalty;
    });

  const pickWeapon = (parts) => {
    const allowRangeZero = !hull.is_starbase;
    if (role === "kiter") {
      return (
        bestByScore(parts, (c) => {
          const t = c.kind?.Torpedo;
          return t ? t.range * 120 + t.damage * (t.accuracy || 0.5) * 2 : null;
        }) ||
        bestByScore(parts, (c) => {
          const b = c.kind?.Beam;
          if (!b || b.is_sapper || (!allowRangeZero && b.range === 0)) return null;
          return b.range * 100 + b.damage;
        })
      );
    }
    return (
      bestByScore(parts, (c) => {
        const b = c.kind?.Beam;
        if (!b || b.is_sapper || (!allowRangeZero && b.range === 0)) return null;
        const rangeWt = hull.is_starbase ? 30 : 16;
        return b.damage * 2 + b.range * rangeWt + (b.initiative || 0) * 3;
      }) ||
      bestByScore(parts, (c) => {
        const t = c.kind?.Torpedo;
        return t ? t.damage * (t.accuracy || 0.5) * 2 + t.range * 20 : null;
      })
    );
  };

  const pickDefense = (parts, wantShield) => {
    const shdMult = hasRs ? 1.4 : 1.0;
    const armMult = hasRs ? 0.5 : 1.0;
    const scoreShd = (c) =>
      c.kind?.Sharmor
        ? c.kind.Sharmor.shields * 12 * shdMult + c.kind.Sharmor.armor * 10 * armMult
        : c.kind?.Shield
          ? c.kind.Shield.shields * 11 * shdMult
          : c.kind?.ShieldWithCloak
            ? c.kind.ShieldWithCloak.shields * 11 * shdMult
            : null;
    const scoreArm = (c) =>
      c.kind?.Armor
        ? c.kind.Armor.armor * 10 * armMult
        : c.kind?.ArmorWithCloak
          ? c.kind.ArmorWithCloak.armor * 10 * armMult
          : c.kind?.Sharmor
            ? c.kind.Sharmor.armor * 9 * armMult + c.kind.Sharmor.shields * 8 * shdMult
            : null;
    return wantShield || hasRs
      ? bestByScore(parts, scoreShd) || bestByScore(parts, scoreArm)
      : bestByScore(parts, scoreArm) || bestByScore(parts, scoreShd);
  };

  const pickThruster = (parts) =>
    bestByScore(parts, (c) =>
      c.kind?.Thruster ? (c.kind.Thruster.speed_quarters_bonus || 1) * 100 - (c.mass || 0) : null
    );

  const pickComputer = (parts) =>
    bestByScore(parts, (c) =>
      c.kind?.Computer
        ? Math.round((c.kind.Computer.accuracy_bonus || 0) * 100) * 4 + (c.kind.Computer.initiative_bonus || 0) * 10
        : null
    );

  const pickCapacitor = (parts) =>
    bestByScore(parts, (c) =>
      c.kind?.Capacitor
        ? Math.round((c.kind.Capacitor.beam_mult_bonus || 0) * 100) * 4
        : c.kind?.CapacitorWithInit
          ? Math.round((c.kind.CapacitorWithInit.beam_mult_bonus || 0) * 100) * 4 +
            (c.kind.CapacitorWithInit.initiative_bonus || 0) * 12
          : null
    );

  const pickScanner = (parts) =>
    bestByScore(parts, (c) => {
      const sc = c.kind?.Scanner || c.kind?.ScannerWithStealAndCloak;
      return sc ? (sc.pen_range || 0) * 5 + (sc.normal_range || 0) : null;
    });

  const hullTakesWeapons = (hull.slots || []).some((s) => slotAllowedTypes(s).includes("Weapon"));
  const pickCloak = (parts) =>
    bestByScore(parts, (c) => {
      if (c.kind?.Cloak?.unarmed_only && hullTakesWeapons) return null;
      const cl = c.kind?.Cloak || c.kind?.ScannerWithStealAndCloak;
      return cl?.cloak_pts || null;
    });

  const pickColonyPod = (parts) =>
    bestByScore(parts, (c) => {
      if (c.kind === "OrbitalConstructionPod") return 200;
      if (c.kind === "ColonyPod") return 100;
      return null;
    });

  const pickMineLayer = (parts) =>
    bestByScore(parts, (c) => (c.kind?.MineLayer ? c.kind.MineLayer.mines_per_year || 1 : null));

  const pickUtility = (parts, sl) => {
    if (role === "colonizer") {
      return (
        pickColonyPod(parts) ||
        pickScanner(parts) ||
        bestByScore(parts, (c) => (c.kind?.FuelTank ? c.kind.FuelTank.capacity : null))
      );
    }
    if (role === "minelayer") {
      return (
        pickMineLayer(parts) ||
        pickScanner(parts) ||
        pickCloak(parts) ||
        bestByScore(parts, (c) => (c.kind?.FuelTank ? c.kind.FuelTank.capacity : null))
      );
    }
    if (role === "kiter") {
      if (!hasComputer && slotAllowedTypes(sl).includes("Electrical")) {
        const comp = pickComputer(parts);
        if (comp) {
          hasComputer = true;
          return comp;
        }
      }
      if (thrusterSlots < 2) {
        const thr = pickThruster(parts);
        if (thr) {
          thrusterSlots++;
          return thr;
        }
      }
      return (
        pickComputer(parts) ||
        pickScanner(parts) ||
        bestByScore(parts, (c) => (c.kind?.Jammer ? Math.round(c.kind.Jammer.jammer_pct * 100) : null))
      );
    }
    if (role === "brawler") {
      return (
        pickCapacitor(parts) ||
        bestByScore(parts, (c) =>
          c.kind?.Deflector ? Math.round(c.kind.Deflector.damage_reduction * 100) : null
        ) ||
        pickComputer(parts) ||
        pickThruster(parts)
      );
    }
    if (role === "fortress") {
      return (
        pickCapacitor(parts) ||
        pickComputer(parts) ||
        bestByScore(parts, (c) => (c.kind?.Jammer ? Math.round(c.kind.Jammer.jammer_pct * 100) : null)) ||
        pickScanner(parts)
      );
    }
    if (role === "scout") {
      if (!hasScanner) {
        const sc = pickScanner(parts);
        if (sc) {
          hasScanner = true;
          return sc;
        }
      }
      return (
        pickCloak(parts) ||
        bestByScore(parts, (c) => (c.kind?.FuelTank ? c.kind.FuelTank.capacity : null)) ||
        pickScanner(parts)
      );
    }
    if (role === "bomber") {
      return (
        pickCloak(parts) ||
        pickScanner(parts) ||
        bestByScore(parts, (c) => (c.kind?.FuelTank ? c.kind.FuelTank.capacity : null))
      );
    }
    if (role === "cargo") {
      return (
        bestByScore(parts, (c) => (c.kind?.Cargo ? c.kind.Cargo.capacity : null)) ||
        bestByScore(parts, (c) => (c.kind?.FuelTank ? c.kind.FuelTank.capacity : null)) ||
        pickScanner(parts)
      );
    }
    if (role === "tanker") {
      return (
        bestByScore(parts, (c) =>
          c.kind?.FuelGenerator
            ? c.kind.FuelGenerator.fuel_gen_per_year * 25 + c.kind.FuelGenerator.capacity
            : c.kind?.FuelTank
              ? c.kind.FuelTank.capacity
              : null
        ) || pickScanner(parts)
      );
    }
    if (role === "miner") {
      return (
        pickScanner(parts) ||
        bestByScore(parts, (c) => (c.kind?.Cargo ? c.kind.Cargo.capacity : null)) ||
        bestByScore(parts, (c) => (c.kind?.FuelTank ? c.kind.FuelTank.capacity : null))
      );
    }
    return null;
  };

  const slots = hull.slots.map((sl, idx) => {
    const parts = unlockedSlotParts(hull, sl, catalog, emp);
    if (isSlotRequired(sl)) {
      const eng = pickBestEngine(parts);
      return { slot_index: idx, component: eng?.id || "QuickJump5", count: sl.max_count };
    }
    let picked = null;
    if (sl.slot_type === "Weapon") {
      picked = pickWeapon(parts);
    } else if (sl.slot_type === "Armor") {
      saSeen++;
      picked = pickDefense(parts, false);
    } else if (sl.slot_type === "Shield") {
      const allowed = slotAllowedTypes(sl);
      if (!hull.is_starbase && role === "kiter" && !hasComputer && allowed.includes("Electrical")) {
        const comp = pickComputer(parts);
        if (comp) {
          hasComputer = true;
          picked = comp;
        }
      }
      if (!picked) {
        saSeen++;
        const wantShield =
          hull.is_starbase || role === "kiter" || !allowed.includes("Armor") || saSeen % 2 === 1;
        picked = pickDefense(parts, wantShield);
      }
    } else if (sl.slot_type === "Bomb") {
      picked = bestByScore(parts, (c) =>
        c.kind?.Bomb
          ? c.kind.Bomb.bomb_power * 4 + c.kind.Bomb.inst_power + (c.kind.Bomb.is_smart ? 80 : 0)
          : null
      );
    } else if (sl.slot_type === "Mining") {
      picked = bestByScore(parts, (c) => (c.kind?.Miner ? c.kind.Miner.mining_rate : null));
    } else if (sl.slot_type === "MineLayer") {
      picked = role === "minelayer" ? pickMineLayer(parts) : pickUtility(parts, sl);
    } else if (sl.slot_type === "Orbital") {
      const freshParts = parts.filter((c) => !pickedOrbitalIds.has(c.id));
      const gate = bestByScore(freshParts, (c) =>
        c.kind?.Stargate
          ? (c.kind.Stargate.max_mass >= 10000 ? 500 : 0) +
            Math.min(1000, c.kind.Stargate.max_mass) / 5 +
            Math.min(5000, c.kind.Stargate.max_range) / 10
          : null
      );
      const driver = bestByScore(freshParts, (c) =>
        c.kind?.MassDriver ? c.kind.MassDriver.warp_rating * 25 : null
      );
      picked = (orbitalIdx === 0 ? gate || driver : driver || gate) || pickUtility(parts, sl);
      if (picked && (picked.kind?.Stargate || picked.kind?.MassDriver)) {
        pickedOrbitalIds.add(picked.id);
      }
      orbitalIdx++;
    } else if (sl.slot_type === "General") {
      generalSeen++;
      if (generalSeen <= weaponGeneralQuota) {
        picked = pickWeapon(parts);
      } else {
        picked =
          pickUtility(parts, sl) ||
          pickDefense(parts, role === "kiter") ||
          (role === "kiter" || role === "brawler" ? pickWeapon(parts) : null);
      }
    } else {
      picked = pickUtility(parts, sl);
    }

    return {
      slot_index: idx,
      component: picked ? picked.id : null,
      count: picked ? sl.max_count : 0,
    };
  });

  const roleTitle = ROLE_TITLES[role] || role;
  const keepCustom =
    preserveName && preserveName.trim() && !DEFAULT_DRAFT_NAME_RE.test(preserveName.trim());
  return {
    id: 0,
    name: keepCustom ? preserveName : `${hull.name} ${roleTitle}`,
    hull: hull.id,
    slots,
  };
}

function slotCategoryCss(sl) {
  if (isSlotRequired(sl) || sl.slot_type === "Engine") return "slot-cat-engine";
  switch (sl.slot_type) {
    case "Weapon":
      return "slot-cat-weapon";
    case "Shield":
    case "Armor":
      return "slot-cat-defense";
    case "General":
      return "slot-cat-general";
    case "Bomb":
      return "slot-cat-bomb";
    case "Orbital":
      return "slot-cat-orbital";
    case "Mining":
      return "slot-cat-mining";
    default:
      return "slot-cat-utility";
  }
}

function slotShortTag(sl) {
  if (isSlotRequired(sl) || sl.slot_type === "Engine") return "Eng";
  const types = slotAllowedTypes(sl);
  const key = [...types].sort().join("|");
  switch (key) {
    case "Electrical|Mechanical|Scanner":
      return "SEM";
    case "Electrical|Scanner":
      return "ScnE";
    case "Armor|Electrical|Mechanical|Scanner":
      return "Scan";
    case "Electrical|Orbital":
      return "Orb";
    case "General":
      return "Gen";
    case "Armor|Shield":
      return "ShdA";
    case "Shield":
      return "Shd";
    case "Armor":
      return "Arm";
    case "Shield|Weapon":
      return "WpnS";
    case "Electrical|Mechanical":
      return "E/M";
    case "Electrical|Mechanical|MineLayer":
      return "MnEM";
    case "Electrical|Mechanical|Shield":
      return "ShEM";
    case "Electrical":
      return "Elc";
    case "Scanner":
      return "Scn";
    case "MineLayer":
      return "MinL";
    case "Weapon":
      return "Wpn";
    case "Mechanical":
      return "Mech";
    case "Bomb":
      return "Bmb";
    case "Mining":
      return "Mine";
    default:
      return types[0]?.slice(0, 4) || "Slot";
  }
}

function hullSilhouetteSvg(hullVisual) {
  let shape = "";
  if (hullVisual === "starbase") {
    shape = `<polygon points="22,6 42,6 58,22 58,42 42,58 22,58 6,42 6,22" />
      <circle cx="32" cy="32" r="11" fill="none" stroke-width="2" />
      <line x1="32" y1="6" x2="32" y2="21" /><line x1="32" y1="43" x2="32" y2="58" />
      <line x1="6" y1="32" x2="21" y2="32" /><line x1="43" y1="32" x2="58" y2="32" />`;
  } else if (hullVisual === "capital") {
    shape = `<polygon points="32,5 43,22 59,36 55,51 40,44 32,56 24,44 9,51 5,36 21,22" />
      <polygon points="32,12 36,30 28,30" opacity="0.45" />`;
  } else if (hullVisual === "cruiser") {
    shape = `<polygon points="32,6 41,28 56,42 49,54 38,46 32,52 26,46 15,54 8,42 23,28" />`;
  } else if (hullVisual === "bomber") {
    shape = `<polygon points="32,12 60,44 43,50 32,40 21,50 4,44" />`;
  } else if (hullVisual === "escort") {
    shape = `<polygon points="32,6 54,54 32,42 10,54" />`;
  } else {
    shape = `<polygon points="18,12 46,12 58,32 46,52 18,52 6,32" />`;
  }
  return `<svg class="des-hull-svg" viewBox="0 0 64 64" aria-hidden="true">${shape}</svg>`;
}

const DEDICATED_TRANSPORT_HULLS = new Set([
  "SmallFreighter",
  "MediumFreighter",
  "LargeFreighter",
  "SuperFreighter",
  "FuelTransport",
  "SuperFuelXport",
]);

function rolesForHull(hull) {
  if (!hull) return [];
  if (hull.is_starbase) return [{ id: "fortress", label: "Fortress" }];
  if (hull.id === "ColonyShip" || hull.id === "MiniColonyShip") {
    return [{ id: "colonizer", label: "Colonizer" }];
  }
  if (hull.id === "MiniMineLayer" || hull.id === "SuperMineLayer") {
    return [
      { id: "minelayer", label: "Mine Layer" },
      { id: "scout", label: "Scout" },
    ];
  }
  if (hull.slots.some((s) => s.slot_type === "Bomb")) {
    return [
      { id: "bomber", label: "Bomber" },
      { id: "scout", label: "Scout" },
    ];
  }
  if (hull.slots.some((s) => s.slot_type === "Mining")) {
    return [
      { id: "miner", label: "Miner" },
      { id: "scout", label: "Scout" },
    ];
  }
  if (DEDICATED_TRANSPORT_HULLS.has(hull.id)) {
    return [
      { id: "cargo", label: "Cargo" },
      { id: "tanker", label: "Tanker" },
      { id: "scout", label: "Scout" },
    ];
  }
  if (hull.cargo_capacity >= 200) {
    return [
      { id: "kiter", label: "Kiter" },
      { id: "brawler", label: "Brawler" },
      { id: "cargo", label: "Cargo" },
      { id: "scout", label: "Scout" },
    ];
  }
  return [
    { id: "kiter", label: "Kiter" },
    { id: "brawler", label: "Brawler" },
    { id: "scout", label: "Scout" },
  ];
}

function formatDeltaBadge(label, val, inverseGood = false, decimals = 0) {
  if (!val) return "";
  const sign = val > 0 ? "+" : "";
  const good = inverseGood ? val < 0 : val > 0;
  const txtVal = decimals > 0 ? val.toFixed(decimals) : String(val);
  return `<span class="des-delta-pill ${good ? "pos" : "neg"}">${escHtml(label)} ${sign}${txtVal}</span>`;
}

export class DesignerController {
  constructor(bodyEl, callbacks) {
    this.bodyEl = bodyEl;
    this.callbacks = callbacks;
    this.gameState = null;
    this.catalog = null;
    this.draft = null;
    this.preview = null;
    this.previewSeq = 0;
    this.designTab = "own";
    this.mode = "edit";
    this.selectedBlueprint = null;
    this.cloneOrigin = null;
    this.mobileTab = "editor";
    this.activeSlotIdx = null;
    this.previewTimer = null;
    this.saving = false;
    this.hideLocked = true;
    this.hideSuperseded = true;
  }

  defaultUnlockedHullId(gameState, catalog) {
    const hullObj = catalog.hulls.find((h) => h.id === "Frigate");
    const con = gameState?.view?.empire?.tech?.construction ?? 0;
    if (hullObj && con < hullObj.req_construction) {
      return "Scout";
    }
    return "Frigate";
  }

  open(rawGameState, catalog) {
    const isOmni = Boolean(rawGameState?.spectator_omniscient);
    const focusEid = isOmni
      ? this.callbacks.getSpectatorFocusEmpireId?.() ?? rawGameState.spectator_empires?.[0]?.id
      : rawGameState?.human_empire_id;
    const gameState = isOmni
      ? buildOmniscientFocusedGameState(rawGameState, focusEid)
      : rawGameState;
    this.rawGameState = rawGameState;
    this.gameState = gameState;
    this.catalog = catalog;
    if (!this.draft || this.draftGameId !== gameState.game_id) {
      this.draftGameId = gameState.game_id;
      this.mode = gameState.spectator ? "inspect" : "edit";
      this.selectedBlueprint = null;
      this.cloneOrigin = null;
      this.mobileTab = "editor";
      this.initDraftForHull(this.defaultUnlockedHullId(gameState, catalog));
    }
    if (gameState.spectator) {
      const designs = gameState.view?.empire?.designs || [];
      const curOk =
        this.selectedBlueprint?.kind === "own" &&
        designs.some((d) => d.id === this.selectedBlueprint.id);
      if (!curOk && designs.length > 0) {
        this.mode = "inspect";
        this.designTab = "own";
        this.selectedBlueprint = { kind: "own", id: designs[0].id };
      }
    }
    this.render({ resetScroll: !this.bodyEl.children.length });
    if (this.mode === "edit" && !gameState.spectator) this.refreshPreview();
  }

  openSeenDesign(gameState, catalog, seenKey) {
    this.gameState = gameState;
    this.catalog = catalog;
    if (!this.draft || this.draftGameId !== gameState.game_id) {
      this.draftGameId = gameState.game_id;
      this.initDraftForHull(this.defaultUnlockedHullId(gameState, catalog));
    }
    if (seenKey && gameState?.view?.empire?.seen_designs?.[seenKey]) {
      this.designTab = "seen";
      this.mode = "inspect";
      this.selectedBlueprint = { kind: "seen", key: seenKey };
      this.mobileTab = "editor";
      this.render({ resetScroll: true });
    } else {
      this.render({ resetScroll: true });
      if (this.mode === "edit") this.refreshPreview();
    }
  }

  close() {
    if (this.previewTimer) {
      clearTimeout(this.previewTimer);
      this.previewTimer = null;
    }
  }

  initDraftForHull(hullId) {
    const hull = this.catalog.hulls.find((h) => h.id === hullId) || this.catalog.hulls[0];
    const slots = hull.slots.map((sl, idx) => {
      if (isSlotRequired(sl)) {
        return { slot_index: idx, component: "QuickJump5", count: sl.max_count };
      }
      return { slot_index: idx, component: null, count: 0 };
    });
    this.draft = {
      id: 0,
      name: `Custom ${hull.name}`,
      hull: hull.id,
      slots,
    };
  }

  computeDesignUsage() {
    const deployed = new Map();
    const queued = new Map();
    if (!this.gameState?.view) return { deployed, queued };
    for (const fl of this.gameState.view.owned_fleets || []) {
      for (const [did, cnt] of Object.entries(fl.ships || {})) {
        if (cnt > 0) {
          const id = Number(did);
          deployed.set(id, (deployed.get(id) || 0) + cnt);
        }
      }
    }
    for (const pl of this.gameState.view.owned_planets || []) {
      if (pl.starbase) {
        deployed.set(pl.starbase, (deployed.get(pl.starbase) || 0) + 1);
      }
      for (const q of pl.queue || []) {
        const k = q?.kind;
        if (k && typeof k === "object") {
          const did = k.Ship ?? k.Starbase;
          if (did != null) {
            const id = Number(did);
            queued.set(id, (queued.get(id) || 0) + Math.max(1, Number(q.count || 1)));
          }
        }
      }
    }
    return { deployed, queued };
  }

  computeHullCaps() {
    const emp = this.gameState?.view?.empire;
    const hullMap = new Map((this.catalog?.hulls || []).map((h) => [h.id, h]));
    let shipCount = 0;
    let sbCount = 0;
    for (const d of emp?.designs || []) {
      if (hullMap.get(d.hull)?.is_starbase) sbCount++;
      else shipCount++;
    }
    return { shipCount, sbCount, hullMap };
  }

  isDraftCapBlocked() {
    if (!this.draft || !this.catalog) return null;
    const { shipCount, sbCount, hullMap } = this.computeHullCaps();
    const isSb = Boolean(hullMap.get(this.draft.hull)?.is_starbase);
    if (isSb && sbCount >= 10) return "Starbase design cap (10/10) reached — delete an unused starbase blueprint first";
    if (!isSb && shipCount >= 24) return "Ship design cap (24/24) reached — delete an unused ship blueprint first";
    return null;
  }

  renderStatsGridHtml(st, costLabel = "Miniaturized Cost", deltaHtml = "", raceOverride = undefined) {
    if (!st) return "";
    const emp = this.gameState?.view?.empire;
    const race = raceOverride === undefined ? emp?.race : raceOverride;
    const summary = computeDesignCombatSummary(st, race);
    const hasNas = Boolean(race?.lrts?.includes?.("Nas"));
    const normScan = Math.round(hasNas ? (st.scanner_range || 0) * 2 : st.scanner_range || 0);
    const penScan = Math.round(st.pen_scanner_range || 0);

    const caps = [];
    if ((st.mine_layers || []).length) {
      caps.push(st.mine_layers.map(([mt, r]) => `${mt} Mines ${r}/yr`).join(", "));
    }
    if (st.driver_warp > 0) caps.push(`Mass Driver W${st.driver_warp}`);
    if (st.stargate_range > 0) {
      const mTxt = st.stargate_mass >= 10000 ? "∞" : `${st.stargate_mass}kT`;
      const rTxt = st.stargate_range >= 10000 ? "∞" : `${st.stargate_range}ly`;
      caps.push(`Stargate ${mTxt}/${rTxt}`);
    }
    if (st.mining_rate > 0) caps.push(`Mining ${st.mining_rate}kT/yr`);
    if (st.terraform_rate > 0) caps.push(`Orbital Adjust ${st.terraform_rate}%`);
    if (st.bomb_power > 0 || st.bomb_installations > 0 || st.bomb_smart_pop > 0) {
      caps.push(`Bombs Pop ${st.bomb_power}${st.bomb_smart_pop ? `+${st.bomb_smart_pop}` : ""} / Inst ${st.bomb_installations}`);
    }
    if (st.bomb_retro > 0) caps.push(`Retro Bomb ${st.bomb_retro}%/yr`);
    if (st.beam_deflector_mult != null && st.beam_deflector_mult < 0.999) {
      caps.push(`Deflector -${Math.round((1 - st.beam_deflector_mult) * 100)}%`);
    }
    if (st.can_colonize) caps.push("Colony Pod");
    const capsLabel = caps.length ? caps.join(" • ") : "No Mines / Special Ops";

    const fuelGenTxt = st.fuel_gen_per_year > 0 ? ` • +${st.fuel_gen_per_year}/yr` : "";

    return `
      ${deltaHtml}
      <div class="stat-grid" style="margin-bottom:8px;">
        <div class="stat-cell"><div class="lbl">Mass</div><div class="val">${st.mass} kT</div></div>
        <div class="stat-cell"><div class="lbl">Warp / Battle Spd</div><div class="val">W${st.warp_speed} / ${(st.battle_speed_quarters * 0.25).toFixed(2)}</div></div>
        <div class="stat-cell">
          <div class="lbl">Fuel / Free Warp</div>
          <div class="val">${st.fuel_capacity ?? 0} mg / W${st.free_warp ?? 0}${st.is_ramscoop ? " Ram" : ""}${st.is_radiating ? " Rad" : ""}</div>
          <div class="muted" style="font-size:max(var(--fs-min), calc(11px * var(--fs-scale)));">Range ${escHtml(summary.fuelRangeLabel)}${escHtml(fuelGenTxt)}</div>
        </div>
        <div class="stat-cell"><div class="lbl">Shields / Armor</div><div class="val"><span class="shd-color">${st.shields}</span> / <span class="arm-color">${st.armor}</span></div></div>
        <div class="stat-cell"><div class="lbl">Scan (Norm / Pen)</div><div class="val">${normScan} / ${penScan} ly</div></div>
        <div class="stat-cell"><div class="lbl">Cloak / Anti-Cloak</div><div class="val">${summary.cloakPct}% (${st.cloak_pts ?? 0}) / ${st.tachyon_detectors ?? 0}</div></div>
        <div class="stat-cell"><div class="lbl">Initiative</div><div class="val">${st.base_initiative}</div></div>
        <div class="stat-cell"><div class="lbl">Cargo</div><div class="val">${st.cargo_capacity} kT</div></div>
        <div class="stat-cell" style="grid-column:1 / -1;"><div class="lbl">Special Capabilities</div><div class="val" style="font-size:calc(12.5px * var(--fs-scale));">${escHtml(capsLabel)}</div></div>
      </div>
      <div class="panel-box" style="padding:8px;margin-bottom:8px;">
        <div class="lbl">${escHtml(costLabel)}</div>
        <div class="mono" style="margin-top:4px;">
          <span class="res-color" style="white-space:nowrap;">Res ${st.cost.resources}</span> •
          <span class="iron-color" style="white-space:nowrap;">I ${st.cost.minerals.ironium}</span> •
          <span class="bor-color" style="white-space:nowrap;">B ${st.cost.minerals.boranium}</span> •
          <span class="germ-color" style="white-space:nowrap;">G ${st.cost.minerals.germanium}</span>
        </div>
      </div>
      <div style="margin-bottom:10px;">
        <div class="row-between" style="margin-bottom:4px;gap:6px;">
          <div class="lbl" style="margin:0;">Weapons (${st.weapons.length} mount(s))</div>
          ${st.weapons.length ? `<span class="badge badge-info">Volley ~${summary.expectedVolley} • R${summary.maxRange}</span>` : ""}
        </div>
        ${
          st.weapons.length
            ? st.weapons
                .map((w) => {
                  const baseAcc = Math.round(w.base_accuracy * 100);
                  const effAcc = Math.round(
                    effectiveTorpedoAccuracy(w.base_accuracy, st.computer_bonus || 0) * 100
                  );
                  const accText = w.is_torpedo && (st.computer_bonus || 0) > 0 && effAcc !== baseAcc
                    ? `${baseAcc}%→${effAcc}%`
                    : `${baseAcc}%`;
                  const dmgEach = w.is_torpedo
                    ? w.damage_per_shot
                    : Math.round(w.damage_per_shot * (st.capacitor_mult || 1));
                  return `<div class="mono" style="font-size:calc(12px * var(--fs-scale));">${w.count}x ${escHtml(w.name)} (${w.is_torpedo ? "Torp" : "Beam"} R${w.range}, ${dmgEach} dmg, ${accText})</div>`;
                })
                .join("")
            : `<div class="muted">Unarmed</div>`
        }
        <div class="muted mono" style="font-size:calc(12px * var(--fs-scale));margin-top:4px;">
          Comp +${Math.round(st.computer_bonus * 100)}%${st.jammer > 0 ? ` • Jam -${Math.round(st.jammer * 100)}%` : ""} • Cap x${st.capacitor_mult.toFixed(2)}
        </div>
      </div>
    `;
  }

  resolveInspectedBlueprint(usage = null) {
    if (this.mode !== "inspect" || !this.selectedBlueprint || !this.gameState) return null;
    const emp = this.gameState.view.empire;
    if (this.selectedBlueprint.kind === "own") {
      const d = emp.designs.find((x) => x.id === this.selectedBlueprint.id);
      if (!d) return null;
      const dep = usage ? usage.deployed.get(d.id) || 0 : 0;
      const q = usage ? usage.queued.get(d.id) || 0 : 0;
      return {
        kind: "own",
        design: d,
        ownerLabel: `Yours • ${dep} deployed${q ? `, ${q} queued` : ""}`,
        stats: this.gameState.design_stats?.[String(d.id)] || null,
        costLabel: "Miniaturized Cost",
      };
    }
    const key = this.selectedBlueprint.key;
    const d = emp.seen_designs?.[key];
    if (!d) return null;
    const empNum = key.includes(":") ? `Empire #${key.split(":")[0]}` : "Enemy";
    return {
      kind: "seen",
      design: d,
      ownerLabel: empNum,
      stats: this.gameState.seen_design_stats?.[key] || null,
      costLabel: "Base Cost (Unminiaturized)",
    };
  }

  async refreshPreview() {
    if (!this.gameState || !this.draft || this.mode !== "edit") return;
    const seq = ++this.previewSeq;
    const payload = {
      id: 0,
      name: this.draft.name,
      hull: this.draft.hull,
      slots: this.draft.slots.filter((s) => s.component && s.count > 0),
    };
    try {
      const res = await api.previewDesign(this.gameState.game_id, payload);
      if (seq !== this.previewSeq || this.mode !== "edit") return;
      this.preview = res;
      this.renderStatsColumn();
      this.updateMobileFooter();
    } catch (err) {
      if (seq !== this.previewSeq || this.mode !== "edit") return;
      this.preview = { valid: false, error: err.message, stats: null };
      this.renderStatsColumn();
      this.updateMobileFooter();
    }
  }

  enterEditMode(cloneDesign = null) {
    this.mode = "edit";
    this.selectedBlueprint = null;
    this.mobileTab = "editor";
    this.activeSlotIdx = null;
    if (cloneDesign) {
      const origStats = this.gameState?.design_stats?.[String(cloneDesign.id)] || null;
      this.cloneOrigin = origStats ? { name: cloneDesign.name, stats: origStats } : null;
      this.initDraftForHull(cloneDesign.hull);
      this.draft.name = `${cloneDesign.name} Mk2`;
      const hull = this.catalog.hulls.find((h) => h.id === cloneDesign.hull) || this.catalog.hulls[0];
      for (const sl of cloneDesign.slots || []) {
        const hullSlot = hull?.slots?.[sl.slot_index];
        if (!hullSlot || !this.draft.slots[sl.slot_index]) continue;
        if (isSlotRequired(hullSlot)) {
          this.draft.slots[sl.slot_index] = {
            slot_index: sl.slot_index,
            component: sl.component || "QuickJump5",
            count: hullSlot.max_count,
          };
        } else {
          const clamped = sl.component
            ? Math.max(0, Math.min(hullSlot.max_count, Number(sl.count || 0)))
            : 0;
          this.draft.slots[sl.slot_index] = {
            slot_index: sl.slot_index,
            component: clamped > 0 ? sl.component : null,
            count: clamped,
          };
        }
      }
    } else {
      this.cloneOrigin = null;
      this.initDraftForHull(this.defaultUnlockedHullId(this.gameState, this.catalog));
    }
    this.render({ resetScroll: true });
    this.refreshPreview();
  }

  async handleSaveDesign() {
    if (this.saving || !this.draft || !this.gameState || this.isDraftCapBlocked()) return;
    const payload = {
      id: 0,
      name: this.draft.name,
      hull: this.draft.hull,
      slots: this.draft.slots.filter((s) => s.component && s.count > 0),
    };
    this.saving = true;
    this.updateSaveButtons();
    try {
      await this.callbacks.beforeMutate?.();
      const res = await api.createDesign(this.gameState.game_id, payload);
      this.callbacks.onStateUpdated(res.state);
      this.callbacks.onToast(`Saved design "${res.design.name}"!`);
      if (this.gameState !== res.state) {
        this.gameState = res.state;
        this.render();
      }
    } catch (err) {
      this.callbacks.onToast(err.message, true);
    } finally {
      this.saving = false;
      this.updateSaveButtons();
    }
  }

  updateSaveButtons() {
    const capErr = this.isDraftCapBlocked();
    const canSave = Boolean(this.preview?.valid && !capErr && !this.saving);
    const label = this.saving ? "Saving..." : "Save Design Blueprint";
    const btnMain = this.bodyEl.querySelector("#btn-save-design");
    if (btnMain) {
      btnMain.disabled = !canSave;
      btnMain.textContent = label;
    }
    const btnMob = this.bodyEl.querySelector("#btn-mob-save-design");
    if (btnMob) {
      btnMob.disabled = !canSave;
      btnMob.textContent = this.saving ? "Saving..." : "Save";
    }
  }

  updateMobileFooter() {
    const footer = this.bodyEl.querySelector("#des-mobile-footer");
    if (!footer) return;
    // Saving belongs to the blueprint being configured
    const hide = this.mobileTab !== "editor";
    footer.classList.toggle("hidden", hide);
    if (hide) return;

    const st = this.preview?.stats;
    const capErr = this.isDraftCapBlocked();
    if (this.mode !== "edit" || !st) {
      footer.innerHTML =
        this.mode === "edit" && this.preview?.error
          ? `<span class="muted" style="font-size:max(var(--fs-min), calc(11.5px * var(--fs-scale)));overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escHtml(this.preview.error)}</span>`
          : `<span class="muted" style="font-size:max(var(--fs-min), calc(11.5px * var(--fs-scale)));">Switch tabs to inspect or configure</span>`;
      return;
    }
    const spd = (st.battle_speed_quarters * 0.25).toFixed(2);
    const canSave = Boolean(this.preview?.valid && !capErr && !this.saving);
    footer.innerHTML = `
      <div class="des-mob-summary mono">
        <span>W${st.warp_speed}</span>
        <span>Spd ${spd}</span>
        <span class="shd-color">${st.shields}s</span>/<span class="arm-color">${st.armor}a</span>
        <span class="res-color">${st.cost.resources}r</span>
      </div>
      <button id="btn-mob-save-design" class="btn btn-primary btn-sm" ${canSave ? "" : "disabled"} ${capErr ? `title="${escHtml(capErr)}"` : ""}>
        ${this.saving ? "Saving..." : "Save"}
      </button>
    `;
    footer.querySelector("#btn-mob-save-design")?.addEventListener("click", () => this.handleSaveDesign());
  }

  renderHullSchematic(hull, slotsState, clickable = true) {
    if (!hull) return "";
    const hv = classifyHullVisual(hull.id, this.catalog);
    const capTxt = hull.is_starbase
      ? hull.dock_capacity === 0
        ? "No Dock"
        : hull.dock_capacity != null
          ? `${hull.dock_capacity}kT Dock`
          : "Unlim Dock"
      : `${hull.cargo_capacity}kT Cargo`;
    const tilesHtml = hull.slots
      .map((sl, idx) => {
        const fitted = slotsState?.[idx];
        const cnt = fitted && fitted.component && fitted.count > 0 ? fitted.count : 0;
        const pct = sl.max_count > 0 ? Math.round((cnt / sl.max_count) * 100) : 0;
        const catCls = slotCategoryCss(sl);
        const tag = clickable ? "button" : "div";
        const typeAttr = clickable ? `type="button" data-focus-slot="${idx}"` : "";
        return `<${tag} ${typeAttr} class="des-slot-tile ${catCls} ${cnt > 0 ? "filled" : ""} ${this.activeSlotIdx === idx ? "active" : ""}" title="Slot ${idx + 1}: ${escHtml(formatSlotTypeLabel(sl))} (${cnt}/${sl.max_count})">
          <span class="des-tile-top"><span>S${idx + 1}</span><span>${escHtml(slotShortTag(sl))}</span></span>
          <span class="des-tile-cnt mono">${cnt}/${sl.max_count}</span>
          <span class="des-tile-bar"><span style="width:${pct}%;"></span></span>
        </${tag}>`;
      })
      .join("");

    return `
      <div class="des-hull-schematic">
        <div class="des-hull-emblem">
          ${hullSilhouetteSvg(hv)}
          <div class="des-hull-meta">
            <strong>${escHtml(hull.name)}</strong>
            <span class="muted mono">${hull.base_mass}kT • ${hull.base_armor} arm • Con ${hull.req_construction}</span>
            <span class="muted mono">${escHtml(capTxt)}${hull.fuel_capacity ? ` • ${hull.fuel_capacity}mg` : ""}</span>
          </div>
        </div>
        <div class="des-slot-tiles">${tilesHtml}</div>
      </div>
    `;
  }

  captureRenderState() {
    const scrolls = {};
    for (const col of ["blueprints", "editor", "preview"]) {
      const el = this.bodyEl.querySelector(`[data-des-col="${col}"]`);
      if (el) scrolls[col] = el.scrollTop;
    }
    const activeEl = typeof document !== "undefined" ? document.activeElement : null;
    let focusSelector = null;
    if (activeEl && this.bodyEl.contains(activeEl)) {
      if (activeEl.id) {
        focusSelector = `#${activeEl.id}`;
      } else {
        for (const attr of [
          "data-slot-comp",
          "data-slot-cnt",
          "data-slot-inc",
          "data-slot-dec",
          "data-slot-max",
          "data-slot-mirror",
        ]) {
          const val = activeEl.getAttribute(attr);
          if (val !== null) {
            focusSelector = `[${attr}="${val}"]`;
            break;
          }
        }
      }
    }
    return { scrolls, focusSelector };
  }

  restoreRenderState({ scrolls, focusSelector }, resetScroll = false) {
    if (!resetScroll) {
      for (const [col, top] of Object.entries(scrolls || {})) {
        const el = this.bodyEl.querySelector(`[data-des-col="${col}"]`);
        if (el) el.scrollTop = top;
      }
    }
    if (!resetScroll && focusSelector) {
      const target = this.bodyEl.querySelector(focusSelector);
      if (target && !target.disabled) {
        target.focus?.({ preventScroll: true });
      }
    }
  }

  render({ resetScroll = false } = {}) {
    if (!this.gameState || !this.catalog) return;
    const savedState = resetScroll ? { scrolls: {}, focusSelector: null } : this.captureRenderState();
    const emp = this.gameState.view.empire;
    const statsMap = this.gameState.design_stats || {};
    const usage = this.computeDesignUsage();
    const inspected = this.resolveInspectedBlueprint(usage);
    if (this.mode === "inspect" && !inspected) {
      this.mode = "edit";
      this.selectedBlueprint = null;
    }

    const { shipCount, sbCount, hullMap } = this.computeHullCaps();
    const compMap = new Map(this.catalog.components.map((c) => [c.id, c]));

    const designsHtml = emp.designs
      .map((d) => {
        const st = statsMap[String(d.id)];
        const dep = usage.deployed.get(d.id) || 0;
        const q = usage.queued.get(d.id) || 0;
        const inUse = dep > 0 || q > 0;
        const badgeCls = dep > 0 ? "in-use" : q > 0 ? "queued" : "unused";
        const badgeTxt = dep > 0 ? `×${dep}` : q > 0 ? `Queued (${q})` : "Unused";
        const delTitle =
          dep > 0
            ? `In use (${dep} deployed)`
            : q > 0
              ? `In build queue (${q})`
              : "Delete Design";
        const hullName = hullMap.get(d.hull)?.name || d.hull;
        const isSelected =
          this.mode === "inspect" &&
          this.selectedBlueprint?.kind === "own" &&
          this.selectedBlueprint.id === d.id;
        return `<div class="saved-game-row clickable ${isSelected ? "active" : ""}" data-inspect-did="${d.id}" style="padding:7px 9px;gap:4px;flex-direction:column;align-items:stretch;" title="Click to inspect blueprint slots & specs">
          <div class="row-between" style="gap:6px;">
            <span style="font-weight:600;word-break:break-word;">${escHtml(d.name)}</span>
            <span class="des-deploy-pill ${badgeCls}">${badgeTxt}</span>
          </div>
          <div class="row-between" style="gap:6px;">
            <span class="muted" style="font-size:calc(12px * var(--fs-scale));">${escHtml(hullName)}${st ? ` • R:${st.cost.resources}` : ""}</span>
            <span class="row-actions" style="flex-wrap:nowrap;flex-shrink:0;gap:4px;">
              <button class="btn-icon" data-clone-did="${d.id}" title="Clone into editor">Clone</button>
              <button class="btn-icon" data-del-did="${d.id}" title="${escHtml(delTitle)}" ${inUse ? "disabled" : ""}>✕</button>
            </span>
          </div>
        </div>`;
      })
      .join("");

    const seenEntries = Object.entries(emp.seen_designs || {});
    const seenHtml = seenEntries.length
      ? seenEntries
          .map(([key, d]) => {
            const ownerLabel = key.includes(":") ? `Empire #${key.split(":")[0]}` : "Enemy";
            const hullName = hullMap.get(d.hull)?.name || d.hull;
            const isSelected =
              this.mode === "inspect" &&
              this.selectedBlueprint?.kind === "seen" &&
              this.selectedBlueprint.key === key;
            const compNames = (d.slots || [])
              .filter((s) => s.count > 0)
              .map((s) => {
                const c = compMap.get(s.component);
                return `${s.count}x ${c ? c.name : s.component}`;
              })
              .join(", ");
            return `<div class="saved-game-row clickable ${isSelected ? "active" : ""}" data-inspect-seen="${escHtml(key)}" style="padding:6px 8px;gap:6px;" title="Click to inspect captured enemy blueprint">
              <div style="min-width:0;width:100%;overflow:hidden;">
                <div style="display:flex;align-items:center;justify-content:space-between;gap:6px;">
                  <strong style="min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${escHtml(d.name)}</strong>
                  <span class="badge badge-danger" style="flex-shrink:0;">${ownerLabel}</span>
                </div>
                <div class="muted" style="font-size:calc(12.5px * var(--fs-scale));white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">${escHtml(hullName)} • ${escHtml(compNames || "No fitted modules")}</div>
              </div>
            </div>`;
          })
          .join("")
      : `<div class="muted" style="font-size:calc(13.5px * var(--fs-scale));">No enemy designs observed yet. Survive a tactical battle to gather enemy hull intel.</div>`;

    const designsListHtml = this.designTab === "seen" ? seenHtml : designsHtml;

    let middleColHtml = "";
    let selectedHull = null;

    if (inspected) {
      const d = inspected.design;
      const hull = hullMap.get(d.hull);
      const slotByIndex = new Map((d.slots || []).map((s) => [s.slot_index, s]));
      const inspSlotStates = hull
        ? hull.slots.map((_, idx) => slotByIndex.get(idx) || { component: null, count: 0 })
        : [];
      const slotsListHtml = hull
        ? hull.slots
            .map((sl, idx) => {
              const fitted = slotByIndex.get(idx);
              const hasComp = fitted && fitted.component && fitted.count > 0;
              const comp = hasComp ? compMap.get(fitted.component) : null;
              const statSum = comp ? componentStatsSummary(comp) : "";
              const fittedHtml = hasComp
                ? `<div><strong>${fitted.count}x ${escHtml(comp?.name || fitted.component)}</strong>${comp ? ` <span class="muted">(${statSum ? `${escHtml(statSum)}, ` : ""}${comp.mass}kT)</span>` : ""}</div>`
                : `<div class="muted">— Empty —</div>`;
              return `<div class="slot-row ${slotCategoryCss(sl)}">
                <div class="row-between">
                  <strong>Slot ${idx + 1}: ${escHtml(formatSlotTypeLabel(sl))}</strong>
                  <span class="muted">${escHtml(slotCountBadgeText(sl))}</span>
                </div>
                ${fittedHtml}
              </div>`;
            })
            .join("")
        : `<div class="muted">Unknown hull specification.</div>`;

      middleColHtml = `
        <div class="panel-box ${this.mobileTab === "editor" ? "des-mob-active" : ""}" data-des-col="editor">
          <div class="row-between" style="margin-bottom:8px;gap:8px;flex-wrap:wrap;">
            <h3 style="margin:0;">Blueprint Inspector</h3>
            <div class="row-actions">
              ${inspected.kind === "own" ? `<button id="btn-insp-clone" class="btn btn-sm btn-primary" data-clone-did="${d.id}">Clone into Editor</button>` : ""}
              <button id="btn-insp-new" class="btn btn-sm">+ New Design</button>
            </div>
          </div>
          <div class="panel-box" style="padding:8px 10px;margin-bottom:10px;">
            <div class="row-between" style="gap:8px;flex-wrap:wrap;">
              <strong>${escHtml(d.name)}</strong>
              <span class="badge ${inspected.kind === "own" ? "badge-info" : "badge-danger"}">${escHtml(inspected.ownerLabel)}</span>
            </div>
            ${hull ? this.renderHullSchematic(hull, inspSlotStates, false) : ""}
          </div>
          ${slotsListHtml}
        </div>
      `;
    } else {
      selectedHull = hullMap.get(this.draft.hull) || this.catalog.hulls[0];
      let hiddenHullCount = 0;
      const hullOptions = this.catalog.hulls
        .filter((h) => {
          const isCur = h.id === this.draft.hull;
          const locked = emp.tech.construction < h.req_construction;
          const tr = traitReqStatus(this.catalog.hull_traits?.[h.id], emp.race);
          if (this.hideLocked && !isCur && (locked || !tr.allowed)) {
            hiddenHullCount++;
            return false;
          }
          return true;
        })
        .map((h) => {
          const locked = emp.tech.construction < h.req_construction;
          const tr = traitReqStatus(this.catalog.hull_traits?.[h.id], emp.race);
          const tags = traitReqLabels(this.catalog.hull_traits?.[h.id]);
          const capLabel = h.is_starbase
            ? h.dock_capacity === 0
              ? "No Dock"
              : h.dock_capacity != null
                ? `${h.dock_capacity}kT Dock`
                : "Unlim Dock"
            : `${h.base_mass}kT`;
          const traitNote = !tr.allowed
            ? ` [${tr.reason}]`
            : tags.length
              ? ` [${tags.join(" ")}]`
              : "";
          const disAttr = !tr.allowed && h.id !== this.draft.hull ? "disabled" : "";
          return `<option value="${h.id}" ${h.id === this.draft.hull ? "selected" : ""} ${disAttr}>${escHtml(h.name)} (${capLabel}, ${h.base_armor} arm, Con ${h.req_construction})${escHtml(traitNote)}${locked ? " [LOCKED]" : ""}</option>`;
        })
        .join("");

      const slotsBySig = new Map();
      selectedHull.slots.forEach((s, i) => {
        if (isSlotRequired(s)) return;
        const sig = [...slotAllowedTypes(s)].sort().join("|");
        if (!slotsBySig.has(sig)) slotsBySig.set(sig, []);
        slotsBySig.get(sig).push(i);
      });

      const supersededIds = this.hideSuperseded
        ? computeSupersededComponentIds(
            this.catalog.components,
            emp.tech,
            emp.race,
            this.catalog.component_traits || {},
            {
              mysteryTraderComponents: this.catalog.mystery_trader_components || [],
              unlockedMtParts: emp.unlocked_mt_parts || [],
            }
          )
        : new Set();
      let hiddenCompCount = 0;
      const slotsHtml = selectedHull.slots
        .map((sl, idx) => {
          const reqSlot = isSlotRequired(sl);
          const cur = this.draft.slots[idx] || {
            slot_index: idx,
            component: reqSlot ? "QuickJump5" : null,
            count: reqSlot ? sl.max_count : 0,
          };
          const allCompat = this.catalog.components.filter((c) => componentFitsHullSlot(c, sl));
          const mtEnabled = Boolean(this.gameState?.view?.enable_mystery_trader);
          const compatibles = allCompat.filter((c) => {
            const isCur = cur.component === c.id;
            const isMt = isMysteryTraderComponent(this.catalog, c.id);
            const unlocked = isComponentUnlockedForEmpire(this.catalog, emp, c);
            if (isMt && !mtEnabled && !unlocked && !isCur) {
              return false;
            }
            const tr = traitReqStatus(this.catalog.component_traits?.[c.id], emp.race);
            const hullRestricted = c.id === "SettlersDelight" && this.draft.hull !== "MiniColonyShip";
            if (this.hideLocked && !isCur && (!unlocked || !tr.allowed || hullRestricted)) {
              hiddenCompCount++;
              return false;
            }
            if (this.hideSuperseded && !isCur && supersededIds.has(c.id)) {
              hiddenCompCount++;
              return false;
            }
            return true;
          });

          const renderCompOption = (c) => {
            const isMt = isMysteryTraderComponent(this.catalog, c.id);
            const unlocked = isComponentUnlockedForEmpire(this.catalog, emp, c);
            const tr = traitReqStatus(this.catalog.component_traits?.[c.id], emp.race);
            const hullRestricted = c.id === "SettlersDelight" && this.draft.hull !== "MiniColonyShip";
            const statSum = componentStatsSummary(c);
            const spec = statSum ? `${statSum}, ` : "";
            const reqPart = isMt ? "" : `, ${techReqLabel(c.req_tech)}`;
            const trNote = !tr.allowed
              ? ` [${tr.reason}]`
              : hullRestricted
                ? " [Mini-Colony Ship only]"
                : isMt
                  ? " [Mystery Trader]"
                  : "";
            const disAttr = (!tr.allowed || hullRestricted || (isMt && !unlocked)) && cur.component !== c.id ? "disabled" : "";
            return `<option value="${c.id}" ${cur.component === c.id ? "selected" : ""} ${disAttr}>${escHtml(c.name)} (${spec}${c.mass}kT, ${c.cost.resources}r${reqPart})${escHtml(trNote)}${unlocked ? "" : " [LOCKED]"}</option>`;
          };

          const groups = new Map();
          for (const c of compatibles) {
            const g = componentCategoryGroup(c);
            if (!groups.has(g)) groups.set(g, []);
            groups.get(g).push(c);
          }
          const bodyOpts =
            groups.size >= 2
              ? [...groups.entries()]
                  .map(
                    ([grp, items]) =>
                      `<optgroup label="${escHtml(grp)}">${items.map(renderCompOption).join("")}</optgroup>`
                  )
                  .join("")
              : compatibles.map(renderCompOption).join("");
          const compOpts = (reqSlot ? "" : `<option value="">— Empty —</option>`) + bodyOpts;

          const slotSig = [...slotAllowedTypes(sl)].sort().join("|");
          const matchingIndices = slotsBySig.get(slotSig) || [];
          const hasDifferentTarget = matchingIndices.some((mi) => {
            if (mi === idx) return false;
            const other = this.draft.slots[mi];
            const otherMax = selectedHull.slots[mi].max_count;
            return !other || other.component !== cur.component || other.count !== otherMax;
          });
          const canMirror =
            !reqSlot && Boolean(cur.component) && cur.count > 0 && matchingIndices.length >= 2 && hasDifferentTarget;
          const compDisplayName = compMap.get(cur.component)?.name || cur.component || "";

          const qtyControlHtml = reqSlot
            ? `<label class="des-qty-group" title="Required engine count for this hull">
                <span class="muted" style="font-size:max(var(--fs-min), calc(11.5px * var(--fs-scale)));">Qty</span>
                <input data-slot-cnt="${idx}" type="number" min="${sl.max_count}" max="${sl.max_count}" value="${sl.max_count}" disabled style="width:46px;" />
              </label>`
            : `<div class="des-qty-group">
                <button type="button" class="btn btn-sm des-step-btn" data-slot-dec="${idx}" ${!cur.component || cur.count <= 0 ? "disabled" : ""} title="Decrease quantity">−</button>
                <input data-slot-cnt="${idx}" type="number" min="0" max="${sl.max_count}" value="${cur.component ? cur.count : 0}" ${cur.component ? "" : "disabled"} style="width:42px;" />
                <button type="button" class="btn btn-sm des-step-btn" data-slot-inc="${idx}" ${!cur.component || cur.count >= sl.max_count ? "disabled" : ""} title="Increase quantity">+</button>
                ${sl.max_count > 1 ? `<button type="button" class="btn btn-sm des-max-btn" data-slot-max="${idx}" ${!cur.component || cur.count >= sl.max_count ? "disabled" : ""} title="Fill slot to max (${sl.max_count})">Max</button>` : ""}
              </div>`;

          return `<div id="des-slot-row-${idx}" class="slot-row ${slotCategoryCss(sl)} ${this.activeSlotIdx === idx ? "des-slot-highlight" : ""}">
            <div class="row-between" style="gap:6px;">
              <strong>Slot ${idx + 1}: ${escHtml(formatSlotTypeLabel(sl))} <span class="muted small-note">(${compatibles.length}/${allCompat.length})</span></strong>
              <div class="row-actions" style="gap:5px;flex-wrap:nowrap;">
                ${canMirror ? `<button type="button" class="btn btn-sm des-mirror-btn" data-slot-mirror="${idx}" title="Copy ${escHtml(compDisplayName)} into all matching ${escHtml(formatSlotTypeLabel(sl))} slots">Copy → All</button>` : ""}
                <span class="muted">${escHtml(slotCountBadgeText(sl))}</span>
              </div>
            </div>
            <div class="row-actions des-slot-inputs" style="flex-wrap:nowrap;">
              <select data-slot-comp="${idx}" style="flex:1;min-width:0;">${compOpts}</select>
              ${qtyControlHtml}
            </div>
          </div>`;
        })
        .join("");

      const filterSummary = [
        hiddenHullCount > 0 ? `${hiddenHullCount} hulls` : "",
        hiddenCompCount > 0 ? `${hiddenCompCount} slot parts` : "",
      ]
        .filter(Boolean)
        .join(" / ");

      const roleBtns = rolesForHull(selectedHull)
        .map(
          (r) =>
            `<button type="button" class="btn btn-sm" data-autofit-role="${r.id}" title="Auto-fit unlocked ${r.label} loadout for ${escHtml(selectedHull.name)}">${escHtml(r.label)}</button>`
        )
        .join("");

      middleColHtml = `
        <div class="panel-box ${this.mobileTab === "editor" ? "des-mob-active" : ""}" data-des-col="editor">
          <h3 style="margin-bottom:6px;">Hull &amp; Slot Configuration</h3>
          ${this.renderHullSchematic(selectedHull, this.draft.slots, true)}
          <div class="des-filter-bar">
            <div class="row-actions" style="gap:10px;">
              <label class="row-actions" style="gap:5px;cursor:pointer;">
                <input id="des-hide-locked" type="checkbox" ${this.hideLocked ? "checked" : ""} />
                <span>Hide Locked/Trait</span>
              </label>
              <label class="row-actions" style="gap:5px;cursor:pointer;" title="Hide older linear-tier Shields, Armor, Scanners, Computers, Cloak, Jammers, Mine Layers, Miners, Drivers, and Pods">
                <input id="des-hide-obsolete" type="checkbox" ${this.hideSuperseded ? "checked" : ""} />
                <span>Hide Superseded</span>
              </label>
            </div>
            <span class="muted mono">${filterSummary ? `Hidden: ${filterSummary}` : "Showing all"}</span>
          </div>
          <div class="des-autofit-bar">
            <span class="lbl">Auto-Fit</span>
            <div class="row-actions" style="gap:4px;">
              ${roleBtns}
              <button type="button" id="btn-des-clear-slots" class="btn btn-sm" title="Clear optional slots">Clear</button>
            </div>
          </div>
          <div class="form-grid" style="margin-bottom:8px;">
            <label>Design Name
              <input id="des-name" type="text" value="${escHtml(this.draft.name)}" />
            </label>
            <label>Hull Class
              <select id="des-hull">${hullOptions}</select>
            </label>
          </div>
          ${slotsHtml}
        </div>
      `;
    }

    const mobTab2Label = inspected ? "Inspect" : "Configure";
    const mobTab3Label = inspected ? "Specs" : "Preview";

    const readOnly = Boolean(this.gameState?.spectator);
    const isOmni = Boolean(this.rawGameState?.spectator_omniscient);
    const specBarHtml = isOmni
      ? `<div class="spectator-emp-bar" style="grid-column:1 / -1;margin-bottom:0;">
          <span class="badge badge-spectate">OMNISCIENT</span>
          <div class="quick-list">
            ${(this.rawGameState.spectator_empires || [])
              .map(
                (e) =>
                  `<button type="button" class="quick-chip ${e.id === emp.id ? "active" : ""}" data-spec-modal-emp="${e.id}"><span class="victory-emp-dot" style="background:${empireColor(e.id)};display:inline-block;margin-right:4px;"></span>${escHtml(e.name)}</button>`
              )
              .join("")}
          </div>
        </div>`
      : readOnly
        ? `<div class="spectator-emp-bar" style="grid-column:1 / -1;margin-bottom:0;"><span class="badge badge-spectate">SPECTATING</span><span class="muted small-note">Read-only Blueprint Viewer</span></div>`
        : "";

    this.bodyEl.innerHTML = `${specBarHtml}
      <div class="des-mobile-tabs" role="tablist">
        <button type="button" role="tab" aria-selected="${this.mobileTab === "blueprints"}" class="btn btn-sm ${this.mobileTab === "blueprints" ? "btn-primary" : ""}" data-des-mob-tab="blueprints">Blueprints (${emp.designs.length})</button>
        <button type="button" role="tab" aria-selected="${this.mobileTab === "editor"}" class="btn btn-sm ${this.mobileTab === "editor" ? "btn-primary" : ""}" data-des-mob-tab="editor">${mobTab2Label}</button>
        <button type="button" role="tab" aria-selected="${this.mobileTab === "preview"}" class="btn btn-sm ${this.mobileTab === "preview" ? "btn-primary" : ""}" data-des-mob-tab="preview">${mobTab3Label}</button>
      </div>

      <div class="panel-box ${this.mobileTab === "blueprints" ? "des-mob-active" : ""}" data-des-col="blueprints">
        <div class="row-between" style="margin-bottom:6px;">
          <h3 style="margin:0;">Blueprints</h3>
          <button id="btn-des-new" class="btn btn-sm ${this.mode === "edit" ? "btn-primary" : ""}" title="Create a new blueprint">+ New</button>
        </div>
        <div class="des-slot-caps mono">
          <span class="${shipCount >= 24 ? "des-cap-full" : "muted"}">Ships ${shipCount}/24</span>
          <span class="muted"> • </span>
          <span class="${sbCount >= 10 ? "des-cap-full" : "muted"}">Starbases ${sbCount}/10</span>
        </div>
        <div class="row-actions" style="margin-bottom:8px;">
          <button id="btn-des-tab-own" class="btn btn-sm ${this.designTab === "own" ? "btn-primary" : ""}">Mine (${emp.designs.length}/26)</button>
          <button id="btn-des-tab-seen" class="btn btn-sm ${this.designTab === "seen" ? "btn-primary" : ""}">Enemy (${seenEntries.length})</button>
        </div>
        <div class="des-list">${designsListHtml}</div>
      </div>

      ${middleColHtml}

      <div class="panel-box ${this.mobileTab === "preview" ? "des-mob-active" : ""}" data-des-col="preview" id="des-stats-col"></div>

      <div id="des-mobile-footer" class="des-mobile-footer"></div>
    `;

    this.renderStatsColumn(usage);
    this.updateMobileFooter();
    this.restoreRenderState(savedState, resetScroll);

    this.bodyEl.querySelectorAll("[data-spec-modal-emp]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.callbacks.onSelectSpectatorFocusEmpire?.(Number(btn.dataset.specModalEmp));
      })
    );
    if (readOnly) {
      this.bodyEl
        .querySelectorAll(
          "#btn-des-new, #btn-des-save, #btn-des-clone, #btn-des-delete, #btn-mob-save-design, [data-del-did], [data-clone-did], [data-clone-seen]"
        )
        .forEach((el) => {
          el.classList.add("hidden");
          el.disabled = true;
        });
    }

    this.bodyEl.querySelectorAll("[data-des-mob-tab]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.mobileTab = btn.dataset.desMobTab;
        this.bodyEl.querySelectorAll("[data-des-mob-tab]").forEach((b) => {
          const isAct = b.dataset.desMobTab === this.mobileTab;
          b.classList.toggle("btn-primary", isAct);
          b.setAttribute("aria-selected", String(isAct));
        });
        this.bodyEl.querySelectorAll("[data-des-col]").forEach((col) => {
          const isAct = col.dataset.desCol === this.mobileTab;
          col.classList.toggle("des-mob-active", isAct);
          if (isAct) col.scrollTop = 0;
        });
        this.updateMobileFooter();
      })
    );

    this.bodyEl.querySelector("#btn-des-new")?.addEventListener("click", () => this.enterEditMode());
    this.bodyEl.querySelector("#btn-insp-new")?.addEventListener("click", () => this.enterEditMode());

    this.bodyEl.querySelector("#btn-des-tab-own")?.addEventListener("click", () => {
      this.designTab = "own";
      this.render({ resetScroll: true });
    });
    this.bodyEl.querySelector("#btn-des-tab-seen")?.addEventListener("click", () => {
      this.designTab = "seen";
      this.render({ resetScroll: true });
    });

    this.bodyEl.querySelectorAll("[data-inspect-did]").forEach((row) =>
      row.addEventListener("click", () => {
        this.mode = "inspect";
        this.selectedBlueprint = { kind: "own", id: Number(row.dataset.inspectDid) };
        this.mobileTab = "editor";
        this.render({ resetScroll: true });
      })
    );
    this.bodyEl.querySelectorAll("[data-inspect-seen]").forEach((row) =>
      row.addEventListener("click", () => {
        this.mode = "inspect";
        this.selectedBlueprint = { kind: "seen", key: row.dataset.inspectSeen };
        this.mobileTab = "editor";
        this.render({ resetScroll: true });
      })
    );

    if (this.mode === "edit" && selectedHull) {
      this.bodyEl.querySelectorAll("[data-focus-slot]").forEach((tile) =>
        tile.addEventListener("click", () => {
          const idx = Number(tile.dataset.focusSlot);
          this.activeSlotIdx = idx;
          this.bodyEl.querySelectorAll("[data-focus-slot]").forEach((t) =>
            t.classList.toggle("active", Number(t.dataset.focusSlot) === idx)
          );
          this.bodyEl.querySelectorAll(".slot-row").forEach((r, ri) =>
            r.classList.toggle("des-slot-highlight", ri === idx)
          );
          const rowEl = this.bodyEl.querySelector(`#des-slot-row-${idx}`);
          rowEl?.scrollIntoView?.({ block: "nearest" });
          rowEl?.querySelector("select")?.focus?.({ preventScroll: true });
        })
      );

      this.bodyEl.querySelectorAll("[data-autofit-role]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const role = btn.dataset.autofitRole;
          this.draft = buildAutoFitDraft(selectedHull, role, this.catalog, emp, this.draft.name);
          this.activeSlotIdx = null;
          this.render();
          this.refreshPreview();
        })
      );

      this.bodyEl.querySelector("#btn-des-clear-slots")?.addEventListener("click", () => {
        const prevName = this.draft.name;
        const prevReq = this.draft.slots.map((s) => ({ ...s }));
        this.initDraftForHull(this.draft.hull);
        this.draft.name = prevName;
        selectedHull.slots.forEach((sl, idx) => {
          if (isSlotRequired(sl) && prevReq[idx]) {
            this.draft.slots[idx] = {
              slot_index: idx,
              component: prevReq[idx].component || "QuickJump5",
              count: sl.max_count,
            };
          }
        });
        this.activeSlotIdx = null;
        this.render();
        this.refreshPreview();
      });

      this.bodyEl.querySelector("#des-hide-locked")?.addEventListener("change", (e) => {
        this.hideLocked = Boolean(e.target.checked);
        this.render();
      });
      this.bodyEl.querySelector("#des-hide-obsolete")?.addEventListener("change", (e) => {
        this.hideSuperseded = Boolean(e.target.checked);
        this.render();
      });
      this.bodyEl.querySelector("#des-name")?.addEventListener("input", (e) => {
        this.draft.name = e.target.value;
        if (this.previewTimer) clearTimeout(this.previewTimer);
        this.previewTimer = setTimeout(() => {
          this.previewTimer = null;
          this.refreshPreview();
        }, 150);
      });
      this.bodyEl.querySelector("#des-hull")?.addEventListener("change", (e) => {
        this.cloneOrigin = null;
        this.activeSlotIdx = null;
        this.initDraftForHull(e.target.value);
        this.render({ resetScroll: true });
        this.refreshPreview();
      });

      this.bodyEl.querySelectorAll("[data-slot-comp]").forEach((sel) =>
        sel.addEventListener("change", () => {
          const idx = Number(sel.dataset.slotComp);
          const hullSlot = selectedHull.slots[idx];
          const reqSlot = isSlotRequired(hullSlot);
          const comp = sel.value || (reqSlot ? "QuickJump5" : null);
          const maxCnt = hullSlot.max_count;
          const prevCnt = this.draft.slots[idx]?.count || 0;
          this.draft.slots[idx] = {
            slot_index: idx,
            component: comp,
            count: reqSlot
              ? maxCnt
              : comp
                ? prevCnt > 0
                  ? Math.min(maxCnt, prevCnt)
                  : maxCnt
                : 0,
          };
          this.activeSlotIdx = idx;
          this.render();
          this.refreshPreview();
        })
      );

      this.bodyEl.querySelectorAll("[data-slot-cnt]").forEach((inp) =>
        inp.addEventListener("change", () => {
          const idx = Number(inp.dataset.slotCnt);
          const hullSlot = selectedHull.slots[idx];
          const maxCnt = hullSlot.max_count;
          if (isSlotRequired(hullSlot)) {
            this.draft.slots[idx].count = maxCnt;
          } else {
            const val = Math.max(0, Math.min(maxCnt, Number(inp.value || 0)));
            this.draft.slots[idx].count = val;
            if (val === 0) this.draft.slots[idx].component = null;
          }
          this.activeSlotIdx = idx;
          this.render();
          this.refreshPreview();
        })
      );

      this.bodyEl.querySelectorAll("[data-slot-dec]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const idx = Number(btn.dataset.slotDec);
          const cur = this.draft.slots[idx];
          if (!cur || !cur.component || cur.count <= 0) return;
          cur.count = Math.max(0, cur.count - 1);
          if (cur.count === 0) cur.component = null;
          this.activeSlotIdx = idx;
          this.render();
          this.refreshPreview();
        })
      );

      this.bodyEl.querySelectorAll("[data-slot-inc]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const idx = Number(btn.dataset.slotInc);
          const hullSlot = selectedHull.slots[idx];
          const cur = this.draft.slots[idx];
          if (!cur || !cur.component) return;
          cur.count = Math.min(hullSlot.max_count, cur.count + 1);
          this.activeSlotIdx = idx;
          this.render();
          this.refreshPreview();
        })
      );

      this.bodyEl.querySelectorAll("[data-slot-max]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const idx = Number(btn.dataset.slotMax);
          const hullSlot = selectedHull.slots[idx];
          const cur = this.draft.slots[idx];
          if (!cur || !cur.component) return;
          cur.count = hullSlot.max_count;
          this.activeSlotIdx = idx;
          this.render();
          this.refreshPreview();
        })
      );

      this.bodyEl.querySelectorAll("[data-slot-mirror]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const srcIdx = Number(btn.dataset.slotMirror);
          const srcHullSlot = selectedHull.slots[srcIdx];
          const srcCur = this.draft.slots[srcIdx];
          if (!srcHullSlot || !srcCur?.component) return;
          const sig = [...slotAllowedTypes(srcHullSlot)].sort().join("|");
          selectedHull.slots.forEach((sl, idx) => {
            if (isSlotRequired(sl)) return;
            if ([...slotAllowedTypes(sl)].sort().join("|") === sig) {
              this.draft.slots[idx] = {
                slot_index: idx,
                component: srcCur.component,
                count: sl.max_count,
              };
            }
          });
          this.activeSlotIdx = srcIdx;
          this.render();
          this.refreshPreview();
        })
      );
    }

    this.bodyEl.querySelectorAll("[data-clone-did]").forEach((btn) =>
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        const d = emp.designs.find((x) => x.id === Number(btn.dataset.cloneDid));
        if (!d) return;
        this.enterEditMode(d);
      })
    );

    this.bodyEl.querySelectorAll("[data-del-did]").forEach((btn) =>
      btn.addEventListener("click", async (e) => {
        e.stopPropagation();
        if (btn.disabled || !armTwoClickConfirm(btn)) return;
        const delId = Number(btn.dataset.delDid);
        try {
          await this.callbacks.beforeMutate?.();
          const updated = await api.deleteDesign(this.gameState.game_id, delId);
          const wasInspecting = this.mode === "inspect";
          if (this.selectedBlueprint?.kind === "own" && this.selectedBlueprint.id === delId) {
            this.mode = "edit";
            this.selectedBlueprint = null;
          }
          this.callbacks.onStateUpdated(updated);
          this.callbacks.onToast("Design deleted.");
          if (this.gameState !== updated) {
            this.gameState = updated;
            this.render();
            if (wasInspecting && this.mode === "edit") this.refreshPreview();
          }
        } catch (err) {
          this.callbacks.onToast(err.message, true);
        }
      })
    );
  }

  renderStatsColumn(usage = null) {
    const col = this.bodyEl.querySelector("#des-stats-col");
    if (!col) return;

    const inspected = this.resolveInspectedBlueprint(usage ?? this.computeDesignUsage());
    if (inspected) {
      const st = inspected.stats;
      const raceCtx = inspected.kind === "own" ? this.gameState?.view?.empire?.race : null;
      const statsBody = st
        ? this.renderStatsGridHtml(st, inspected.costLabel, "", raceCtx)
        : `<div class="muted" style="margin-bottom:10px;">Stats unavailable for this blueprint.</div>`;
      const actionBtn =
        inspected.kind === "own"
          ? `<button id="btn-stats-clone" class="btn btn-primary" style="width:100%;">Clone into Editor</button>`
          : `<button id="btn-stats-counter" class="btn btn-primary" style="width:100%;">Design Counter-Ship</button>`;
      col.innerHTML = `
        <h3>Blueprint Specs</h3>
        <div class="badge ${inspected.kind === "own" ? "badge-ok" : "badge-danger"}" style="margin-bottom:8px;">
          ${escHtml(inspected.ownerLabel)}
        </div>
        ${statsBody}
        ${actionBtn}
      `;
      col.querySelector("#btn-stats-clone")?.addEventListener("click", () =>
        this.enterEditMode(inspected.design)
      );
      col.querySelector("#btn-stats-counter")?.addEventListener("click", () => this.enterEditMode());
      return;
    }

    const p = this.preview;
    if (!p) {
      col.innerHTML = `<div class="muted">Computing ship specs...</div>`;
      return;
    }

    const st = p.stats;
    const emp = this.gameState?.view?.empire;
    const capErr = this.isDraftCapBlocked();
    const statusBanner = !p.valid
      ? `<div class="badge badge-danger" style="margin-bottom:8px;">${escHtml(p.error || "Invalid Design")}</div>`
      : `<div class="badge badge-ok" style="margin-bottom:8px;">Valid Blueprint</div>${capErr ? `<div class="des-cap-full">${escHtml(capErr)}</div>` : ""}`;

    let deltaHtml = "";
    if (this.cloneOrigin?.stats && st) {
      const delta = computeDesignStatsDelta(st, this.cloneOrigin.stats, emp?.race);
      if (delta) {
        const chips = [
          formatDeltaBadge("Spd", delta.speed, false, 2),
          formatDeltaBadge("Shd", delta.shields, false, 0),
          formatDeltaBadge("Arm", delta.armor, false, 0),
          formatDeltaBadge("Volley", delta.expectedVolley, false, 0),
          formatDeltaBadge("Mass", delta.mass, true, 0),
          formatDeltaBadge("Res", delta.resources, true, 0),
        ]
          .filter(Boolean)
          .join("");
        deltaHtml = `<div class="des-delta-bar">
          <div class="lbl">Δ vs ${escHtml(this.cloneOrigin.name)}</div>
          <div class="des-delta-chips">${chips || `<span class="muted">Identical stats</span>`}</div>
        </div>`;
      }
    }

    const statsBody = st
      ? this.renderStatsGridHtml(st, "Miniaturized Cost", deltaHtml, emp?.race)
      : `<div class="muted" style="margin-bottom:10px;">Fix the validation error above to preview combat statistics and miniaturized cost.</div>`;

    const canSave = Boolean(p.valid && !capErr && !this.saving);

    col.innerHTML = `
      <h3>Blueprint Preview</h3>
      ${statusBanner}
      ${statsBody}
      <button id="btn-save-design" class="btn btn-primary" style="width:100%;" ${canSave ? "" : "disabled"}>
        ${this.saving ? "Saving..." : "Save Design Blueprint"}
      </button>
    `;

    col.querySelector("#btn-save-design")?.addEventListener("click", () => this.handleSaveDesign());
  }
}
