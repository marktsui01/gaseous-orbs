//! Strictly `Prt::Ar`-scoped live VCR (`combat::resolve_battle_with_races`) counter-blueprinting
//! and matching combat tactic selection. Uses strictly fog-honest inputs (`emp.seen_designs`,
//! `view.scanned_fleets`) and deterministic `BTreeMap`/`BTreeSet` structures.

use crate::ai_common::{is_ally_empire, is_hostile_empire, DesignIndex};
use crate::ai_t2::{
    build_starbase_design_t2, component_unlocked, component_unlocked_any, hull_unlocked,
    StarbaseRole,
};
use rand::SeedableRng;
use rand_chacha::ChaCha8Rng;
use sim_core::combat::{resolve_battle_with_races, BattleParticipant};
use sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, race_preset,
    validate_design_strict_for_race, ComponentKind,
};
use sim_core::state::{
    BattleEvent, BattlePlan, BattleTactic, ComponentId, ComputedShipStats, Cost, DesignId, Empire,
    Fleet, HullId, Lrt, PlayerView, Prt, RaceConfig, ScannedFleet, ShipDesign, SlotAssignment,
    SlotType, TargetPriority, TechLevels,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

const VCR_SEEDS: [u64; 1] = [0xA120_0001];
const VCR_ENGAGE_SEED: u64 = 0xA120_C201;

#[derive(Debug, Clone, Copy)]
pub struct VcrEngagementVerdict {
    pub should_engage: bool,
    pub best_tactic: BattleTactic,
    pub my_loss_frac: f64,
    pub opp_dmg_frac: f64,
    pub won: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct EngageMobileKey {
    hull: HullId,
    slots: NormalizedSlots,
    count: u32,
    dmg_bucket: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct EngageCacheKey {
    mini_bucket: (u8, u8, u8),
    lrt_mask: u32,
    my_mobile: Vec<EngageMobileKey>,
    friendly_sb: Option<(HullId, NormalizedSlots)>,
    opp_mobile: Vec<EngageMobileKey>,
    opp_sb: Option<(HullId, NormalizedSlots)>,
    default_tactic: u8,
    is_defense: bool,
}

type NormalizedSlots = Vec<(usize, ComponentId, u8)>;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct QuantizedOppKey {
    hull: HullId,
    slots: NormalizedSlots,
    prt: Prt,
    weight_pct10: u8,
    is_starbase: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct VcrCacheKey {
    hull: HullId,
    engine: ComponentId,
    parts: UnlockedParts,
    con_sb_tier: u8,
    mini_bucket: (u8, u8, u8),
    lrt_mask: u32,
    map_wide: bool,
    existing_designs: Vec<NormalizedSlots>,
    opponents: Vec<QuantizedOppKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct VcrFastCacheKey {
    hull: HullId,
    engine: ComponentId,
    parts: UnlockedParts,
    con_sb_tier: u8,
    mini_bucket: (u8, u8, u8),
    lrt_mask: u32,
    map_wide: bool,
    existing_designs: Vec<NormalizedSlots>,
    raw_seen: Vec<(HullId, NormalizedSlots)>,
    raw_scanned: Vec<(HullId, NormalizedSlots, u8)>,
}

thread_local! {
    static AR_VCR_CACHE: RefCell<BTreeMap<VcrCacheKey, Option<NormalizedSlots>>> =
        const { RefCell::new(BTreeMap::new()) };
    static AR_VCR_FAST_CACHE: RefCell<BTreeMap<VcrFastCacheKey, Option<NormalizedSlots>>> =
        const { RefCell::new(BTreeMap::new()) };
    static AR_VCR_ENGAGE_BUDGET: Cell<u8> = const { Cell::new(12) };
    static AR_VCR_ENGAGE_CACHE: RefCell<BTreeMap<EngageCacheKey, VcrEngagementVerdict>> =
        const { RefCell::new(BTreeMap::new()) };
    static AR_VCR_BEAM_CACHE: RefCell<BTreeMap<VcrCacheKey, Option<NormalizedSlots>>> =
        const { RefCell::new(BTreeMap::new()) };
}

pub fn reset_turn_vcr_engage_budget() {
    AR_VCR_ENGAGE_BUDGET.with(|b| b.set(12));
}

fn normalize_slots(slots: &[SlotAssignment]) -> NormalizedSlots {
    let mut norm: NormalizedSlots = slots
        .iter()
        .filter(|s| s.count > 0)
        .map(|s| (s.slot_index, s.component, s.count))
        .collect();
    norm.sort_unstable();
    norm
}

fn slots_from_normalized(norm: &[(usize, ComponentId, u8)]) -> Vec<SlotAssignment> {
    norm.iter()
        .map(|&(slot_index, component, count)| SlotAssignment {
            slot_index,
            component,
            count,
        })
        .collect()
}

fn is_noncombat_utility_hull(hull: HullId) -> bool {
    matches!(
        hull,
        HullId::Scout
            | HullId::ColonyShip
            | HullId::MiniColonyShip
            | HullId::SmallFreighter
            | HullId::MediumFreighter
            | HullId::LargeFreighter
            | HullId::SuperFreighter
            | HullId::FuelTransport
            | HullId::SuperFuelXport
            | HullId::MidgetMiner
            | HullId::MiniMiner
            | HullId::Miner
            | HullId::MaxiMiner
            | HullId::UltraMiner
            | HullId::Bomber
            | HullId::B17Bomber
            | HullId::B52Bomber
            | HullId::StealthBomber
            | HullId::MiniMineLayer
            | HullId::SuperMineLayer
    )
}

fn design_has_weapon_slot(d: &ShipDesign) -> bool {
    d.slots.iter().any(|s| {
        s.count > 0
            && matches!(
                component_spec(s.component).kind,
                ComponentKind::Beam { .. } | ComponentKind::Torpedo { .. }
            )
    })
}

fn con_sb_tier(tech: &TechLevels) -> u8 {
    if tech.construction >= 12 {
        2
    } else if tech.construction >= 9 {
        1
    } else {
        0
    }
}

fn mini_bucket(tech: &TechLevels) -> (u8, u8, u8) {
    (tech.energy / 4, tech.weapons / 4, tech.construction / 4)
}

fn lrt_mask(race: &RaceConfig) -> u32 {
    let mut mask = 0u32;
    for (idx, &lrt) in Lrt::ALL.iter().enumerate() {
        if race.has_lrt(lrt) {
            mask |= 1u32 << idx;
        }
    }
    mask
}

/// AR mineral-scarcity shadow cost weighting Ironium heavily (`3.0x`) and Bor/Germ moderately (`1.5x`).
fn ar_shadow_cost(c: &Cost) -> f64 {
    (c.resources as f64
        + 3.0 * c.minerals.ironium as f64
        + 1.5 * c.minerals.boranium as f64
        + 1.5 * c.minerals.germanium as f64)
        .max(1.0)
}

/// Tech-aware AR shadow cost: keeps `3.0x` Ironium early/midgame and relaxes capital hulls to
/// `2.2x` once `Weapons >= 18` so endgame Torpedo/CapMissile capitals compete fairly.
fn ar_shadow_cost_for_hull(c: &Cost, hull: HullId, tech: &TechLevels) -> f64 {
    let fe_w = if hull_spec(hull).req_construction >= 13 && tech.weapons >= 18 {
        2.2
    } else {
        3.0
    };
    (c.resources as f64
        + fe_w * c.minerals.ironium as f64
        + 1.5 * c.minerals.boranium as f64
        + 1.5 * c.minerals.germanium as f64)
        .max(1.0)
}

fn generic_opp_budget_cost(c: &Cost) -> f64 {
    (c.resources as f64
        + 1.5 * c.minerals.ironium as f64
        + 1.2 * c.minerals.boranium as f64
        + 1.2 * c.minerals.germanium as f64)
        .max(1.0)
}

fn tactic_for_design_stats(st: &ComputedShipStats) -> BattleTactic {
    let mut torp_dps = 0u64;
    let mut total_dps = 0u64;
    for w in &st.weapons {
        let dps = (w.damage_per_shot as u64).saturating_mul(w.count as u64);
        total_dps += dps;
        if w.is_torpedo && w.range >= 4 {
            torp_dps += dps;
        }
    }
    if total_dps > 0 && torp_dps * 10 >= total_dps * 6 {
        BattleTactic::Kite
    } else {
        BattleTactic::MaximizeDamage
    }
}

fn infer_opponent_race(design: &ShipDesign) -> RaceConfig {
    let wm_tell = matches!(design.hull, HullId::BattleCruiser | HullId::Dreadnought)
        || design.slots.iter().any(|s| {
            matches!(
                s.component,
                ComponentId::Blunderbuss | ComponentId::GatlingNeutrinoCannon
            )
        });
    if wm_tell {
        race_preset(Prt::Wm)
    } else {
        RaceConfig::default()
    }
}

fn tech_floor_for_design(emp_tech: &TechLevels, design: &ShipDesign) -> TechLevels {
    let h_req = hull_spec(design.hull).req_construction;
    let mut t = TechLevels::new(
        emp_tech.energy,
        emp_tech.weapons,
        emp_tech.propulsion,
        emp_tech.construction.max(h_req),
        emp_tech.electronics,
        emp_tech.biotechnology,
    );
    for s in &design.slots {
        if s.count == 0 {
            continue;
        }
        let req = component_spec(s.component).req_tech;
        t.energy = t.energy.max(req.energy);
        t.weapons = t.weapons.max(req.weapons);
        t.propulsion = t.propulsion.max(req.propulsion);
        t.construction = t.construction.max(req.construction);
        t.electronics = t.electronics.max(req.electronics);
        t.biotechnology = t.biotechnology.max(req.biotechnology);
    }
    t
}

/// Best AR combat engine prioritizing high ideal warp & ramscoops for high battle speed and logistics.
pub fn best_ar_combat_engine(emp: &Empire, map_width: f32) -> ComponentId {
    let large_map = map_width >= 1200.0;
    let mut best = (i32::MIN, ComponentId::QuickJump5);
    for &cid in &ComponentId::ALL {
        if cid == ComponentId::SettlersDelight || !component_unlocked(emp, cid, SlotType::Engine) {
            continue;
        }
        let spec = component_spec(cid);
        if let ComponentKind::Engine {
            ideal_warp,
            free_warp,
            is_ramscoop,
            ..
        } = spec.kind
        {
            let mut sc = ideal_warp as i32 * if large_map { 34 } else { 30 }
                + free_warp as i32 * if large_map { 14 } else { 12 };
            if is_ramscoop {
                sc += if large_map { 44 } else { 36 };
            }
            if cid == ComponentId::FuelMizer && emp.race.has_lrt(Lrt::Ife) {
                sc += 20;
            }
            sc -= (spec.cost.resources as i32) / 5;
            if sc > best.0 {
                best = (sc, cid);
            }
        }
    }
    best.1
}

#[derive(Debug, Clone)]
struct VcrOpponent {
    design: ShipDesign,
    race: RaceConfig,
    tech: TechLevels,
    stats: ComputedShipStats,
    weight_pct10: u8,
    is_starbase: bool,
}

fn synthetic_default_empire(emp: &Empire) -> Empire {
    Empire {
        id: emp.id,
        name: String::new(),
        race: RaceConfig::default(),
        ai_difficulty: emp.ai_difficulty,
        ai_cheese: None,
        ai_wasm_bot_id: None,
        ai_wasm_lineage_id: None,
        ai_wasm_bot_name: None,
        tech: emp.tech,
        research_field: emp.research_field,
        research_pct: emp.research_pct,
        research_invested: 0,
        research_progress: BTreeMap::new(),
        next_research: emp.next_research,
        designs: Vec::new(),
        planet_intel: BTreeMap::new(),
        seen_designs: BTreeMap::new(),
        known_wormhole_links: std::collections::BTreeSet::new(),
        unlocked_mt_parts: std::collections::BTreeSet::new(),
    }
}

fn build_generic_starbase_for_hull(emp: &Empire, sb_hull: HullId) -> Option<ShipDesign> {
    let synthetic_emp = synthetic_default_empire(emp);
    if !hull_unlocked(&synthetic_emp, sb_hull) {
        return None;
    }
    let threats = crate::ai_t2::SeenThreatProfile::default();
    build_starbase_design_t2(
        &synthetic_emp,
        sb_hull,
        StarbaseRole::Fortress,
        &threats,
        false,
        "Generic Threat SB".to_string(),
    )
    .filter(|d| {
        compute_design_stats_for_race(d, &synthetic_emp.tech, &synthetic_emp.race).is_armed()
    })
}

fn build_generic_starbase_opponent(emp: &Empire) -> Option<ShipDesign> {
    let synthetic_emp = synthetic_default_empire(emp);
    let sb_hull = if hull_unlocked(&synthetic_emp, HullId::UltraStation) {
        HullId::UltraStation
    } else if hull_unlocked(&synthetic_emp, HullId::OrbitalStarbase) {
        HullId::OrbitalStarbase
    } else {
        return None;
    };
    build_generic_starbase_for_hull(emp, sb_hull)
}

fn build_generic_mobile_template(
    emp: &Empire,
    hull: HullId,
    map_width: f32,
    torp_template: bool,
    name: &str,
) -> Option<ShipDesign> {
    let synthetic_emp = synthetic_default_empire(emp);
    if !hull_unlocked(&synthetic_emp, hull) {
        return None;
    }
    let hs = hull_spec(hull);
    let engine = best_ar_combat_engine(&synthetic_emp, map_width);
    let parts = UnlockedParts::collect(&synthetic_emp);
    let weapon = if torp_template {
        parts
            .best_torp
            .or(parts.best_cap_missile)
            .or(parts.best_range3_beam)
            .or(parts.best_dps_beam)?
    } else {
        parts
            .best_dps_beam
            .or(parts.best_range3_beam)
            .or(parts.best_torp)?
    };
    let dedicated_weapon_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::Weapon)
        .count();
    let total_general = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::General)
        .count();
    let gen_weapon_quota = if dedicated_weapon_slots == 0 {
        if total_general >= 8 {
            6
        } else {
            1
        }
    } else {
        0
    };
    let mut gen_used = 0usize;
    let mut slots = Vec::new();
    for (slot_idx, def) in hs.slots.iter().enumerate() {
        let comp = match def.slot_type {
            SlotType::Engine => Some(engine),
            SlotType::Weapon => Some(weapon),
            SlotType::Armor => parts.best_armor.or(parts.best_sharmor),
            SlotType::Shield => {
                if def.allowed_types.contains(&SlotType::Electrical) && torp_template {
                    parts.best_computer.or(parts.best_shield)
                } else {
                    parts
                        .best_shield
                        .or(parts.best_sharmor)
                        .or(parts.best_armor)
                }
            }
            SlotType::Mechanical => {
                if torp_template {
                    parts.best_deflector.or(parts.best_thruster)
                } else {
                    parts.best_thruster.or(parts.best_deflector)
                }
            }
            SlotType::Electrical => {
                if torp_template {
                    parts.best_computer.or(parts.best_capacitor)
                } else {
                    parts.best_capacitor.or(parts.best_computer)
                }
            }
            SlotType::Scanner => {
                if !torp_template && def.allowed_types.contains(&SlotType::Mechanical) {
                    parts.best_thruster.or(parts.best_computer)
                } else if def.allowed_types.contains(&SlotType::Electrical) {
                    parts.best_computer.or(parts.best_capacitor)
                } else {
                    Some(ComponentId::RhinoScanner)
                        .filter(|&c| component_unlocked_any(&synthetic_emp, c, def.allowed_types))
                        .or(Some(ComponentId::BatScanner).filter(|&c| {
                            component_unlocked_any(&synthetic_emp, c, def.allowed_types)
                        }))
                }
            }
            SlotType::General => {
                gen_used += 1;
                if gen_used <= gen_weapon_quota {
                    Some(weapon)
                } else if torp_template {
                    parts
                        .best_computer
                        .or(parts.best_shield)
                        .or(parts.best_armor)
                } else {
                    parts
                        .best_capacitor
                        .or(parts.best_shield)
                        .or(parts.best_armor)
                }
            }
            _ => None,
        };
        if let Some(cid) = comp {
            if component_unlocked_any(&synthetic_emp, cid, def.allowed_types) {
                slots.push(SlotAssignment {
                    slot_index: slot_idx,
                    component: cid,
                    count: def.max_count,
                });
            }
        }
    }
    let d = ShipDesign {
        id: 0,
        name: name.to_string(),
        hull,
        slots,
    };
    if validate_design_strict_for_race(&d, &synthetic_emp.tech, &synthetic_emp.race).is_ok()
        && compute_design_stats_for_race(&d, &synthetic_emp.tech, &synthetic_emp.race).is_armed()
    {
        Some(d)
    } else {
        None
    }
}

fn collect_vcr_opponents(
    emp: &Empire,
    target_hull: HullId,
    map_width: f32,
    scanned_fleets: &[ScannedFleet],
) -> Vec<VcrOpponent> {
    struct RawObs {
        design: ShipDesign,
        observed_count: u32,
        seen_bonus: u32,
        race: RaceConfig,
        tech: TechLevels,
        stats: ComputedShipStats,
        relevance: u32,
    }

    let mut by_key: BTreeMap<(HullId, NormalizedSlots), RawObs> = BTreeMap::new();
    let mut register = |d: &ShipDesign, add_obs: u32, seen_bonus: u32| {
        let hs = hull_spec(d.hull);
        if hs.is_starbase {
            return;
        }
        let race = infer_opponent_race(d);
        let tech = tech_floor_for_design(&emp.tech, d);
        let st = compute_design_stats_for_race(d, &tech, &race);
        if !st.is_armed() || !st.mine_layers.is_empty() {
            return;
        }
        let key = (d.hull, normalize_slots(&d.slots));
        let entry = by_key.entry(key).or_insert_with(|| RawObs {
            design: d.clone(),
            observed_count: 0,
            seen_bonus: 0,
            race,
            tech,
            stats: st,
            relevance: 0,
        });
        entry.observed_count = entry.observed_count.saturating_add(add_obs);
        entry.seen_bonus = entry.seen_bonus.max(seen_bonus);
        entry.relevance = entry
            .observed_count
            .saturating_mul(u32::from(hs.req_construction) + 4)
            .saturating_add(entry.seen_bonus);
    };

    for sf in scanned_fleets {
        if sf.owner == emp.id {
            continue;
        }
        for (d, cnt) in &sf.ships_by_design {
            if *cnt > 0 {
                register(d, *cnt, 4);
            }
        }
    }
    for d in emp.seen_designs.values() {
        register(d, 0, 1);
    }

    let mut mobile_obs: Vec<RawObs> = by_key.into_values().collect();
    mobile_obs.sort_by(|a, b| {
        b.relevance
            .cmp(&a.relevance)
            .then_with(|| {
                hull_spec(b.design.hull)
                    .req_construction
                    .cmp(&hull_spec(a.design.hull).req_construction)
            })
            .then_with(|| b.stats.cost.resources.cmp(&a.stats.cost.resources))
            .then_with(|| a.design.hull.cmp(&b.design.hull))
            .then_with(|| a.design.name.cmp(&b.design.name))
    });
    mobile_obs.truncate(2);

    // Best seen armed starbase, or synthetic generic defensive starbase once Construction >= 9.
    let seen_sb = emp
        .seen_designs
        .values()
        .filter(|d| hull_spec(d.hull).is_starbase)
        .filter_map(|d| {
            let race = RaceConfig::default();
            let tech = tech_floor_for_design(&emp.tech, d);
            let st = compute_design_stats_for_race(d, &tech, &race);
            (st.is_armed()).then_some((d.clone(), race, tech, st))
        })
        .max_by_key(|(d, _, _, st)| {
            (
                hull_spec(d.hull).req_construction,
                st.cost.resources,
                d.hull,
            )
        });
    let sb_opp = seen_sb.or_else(|| {
        (emp.tech.construction >= 9)
            .then(|| build_generic_starbase_opponent(emp))
            .flatten()
            .map(|d| {
                let race = RaceConfig::default();
                let tech = emp.tech;
                let st = compute_design_stats_for_race(&d, &tech, &race);
                (d, race, tech, st)
            })
    });

    if mobile_obs.is_empty() {
        let mut fallback = Vec::new();
        let has_sb = sb_opp.is_some();
        if let Some(d_torp) =
            build_generic_mobile_template(emp, target_hull, map_width, true, "Generic Torp Threat")
        {
            let race = RaceConfig::default();
            let stats = compute_design_stats_for_race(&d_torp, &emp.tech, &race);
            fallback.push(VcrOpponent {
                design: d_torp,
                race,
                tech: emp.tech,
                stats,
                weight_pct10: if has_sb { 5 } else { 6 },
                is_starbase: false,
            });
        }
        if let Some(d_beam) =
            build_generic_mobile_template(emp, target_hull, map_width, false, "Generic Beam Threat")
        {
            let race = RaceConfig::default();
            let stats = compute_design_stats_for_race(&d_beam, &emp.tech, &race);
            fallback.push(VcrOpponent {
                design: d_beam,
                race,
                tech: emp.tech,
                stats,
                weight_pct10: if has_sb { 3 } else { 4 },
                is_starbase: false,
            });
        }
        if let Some((sb_d, sb_r, sb_t, sb_st)) = sb_opp {
            fallback.push(VcrOpponent {
                design: sb_d,
                race: sb_r,
                tech: sb_t,
                stats: sb_st,
                weight_pct10: 2,
                is_starbase: true,
            });
        }
        return fallback;
    }

    let mobile_budget_w = if sb_opp.is_some() { 8.0f64 } else { 10.0f64 };
    let sqrt_sum: f64 = mobile_obs
        .iter()
        .map(|o| (o.relevance.max(1) as f64).sqrt())
        .sum::<f64>()
        .max(1e-6);

    let mut out = Vec::with_capacity(mobile_obs.len() + 1);
    let mut mobile_allocated = 0u8;
    let total_mobile = mobile_obs.len();
    let target_total = if sb_opp.is_some() { 8u8 } else { 10u8 };
    for (idx, obs) in mobile_obs.into_iter().enumerate() {
        let wp = if idx + 1 == total_mobile {
            target_total.saturating_sub(mobile_allocated).max(1)
        } else {
            let max_first = f64::from(target_total.saturating_sub(1).max(1));
            let w = (mobile_budget_w * (obs.relevance.max(1) as f64).sqrt() / sqrt_sum)
                .round()
                .clamp(1.0, max_first) as u8;
            mobile_allocated = mobile_allocated.saturating_add(w);
            w
        };
        out.push(VcrOpponent {
            design: obs.design,
            race: obs.race,
            tech: obs.tech,
            stats: obs.stats,
            weight_pct10: wp,
            is_starbase: false,
        });
    }
    if let Some((sb_d, sb_r, sb_t, sb_st)) = sb_opp {
        out.push(VcrOpponent {
            design: sb_d,
            race: sb_r,
            tech: sb_t,
            stats: sb_st,
            weight_pct10: 2,
            is_starbase: true,
        });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct UnlockedParts {
    best_range3_beam: Option<ComponentId>,
    best_dps_beam: Option<ComponentId>,
    best_sapper: Option<ComponentId>,
    best_torp: Option<ComponentId>,
    best_cap_missile: Option<ComponentId>,
    best_shield: Option<ComponentId>,
    best_armor: Option<ComponentId>,
    best_low_fe_armor: Option<ComponentId>,
    best_sharmor: Option<ComponentId>,
    best_thruster: Option<ComponentId>,
    best_computer: Option<ComponentId>,
    best_capacitor: Option<ComponentId>,
    best_jammer: Option<ComponentId>,
    best_deflector: Option<ComponentId>,
    best_scanner: Option<ComponentId>,
}

impl UnlockedParts {
    fn collect(emp: &Empire) -> Self {
        let mut range3_beam: Option<((u8, u32, u8), ComponentId)> = None;
        let mut dps_beam_r2: Option<((u32, u8, u8), ComponentId)> = None;
        let mut dps_beam_r1: Option<((u32, u8, u8), ComponentId)> = None;
        let mut sapper: Option<((u32, u8), ComponentId)> = None;
        let mut torp: Option<((u32, u8, u8), ComponentId)> = None;
        let mut cap_missile: Option<((u32, u8, u8), ComponentId)> = None;
        let mut shield: Option<((u32, u32), ComponentId)> = None;
        let mut armor: Option<((u32, u32), ComponentId)> = None;
        let mut low_fe_armor: Option<(u32, ComponentId)> = None;
        let mut sharmor: Option<(u32, ComponentId)> = None;
        let mut thruster: Option<(u8, ComponentId)> = None;
        let mut computer: Option<((u32, u8), ComponentId)> = None;
        let mut capacitor: Option<((u32, u8), ComponentId)> = None;
        let mut jammer: Option<(u32, ComponentId)> = None;
        let mut deflector: Option<(u32, ComponentId)> = None;
        let mut scanner: Option<(u32, ComponentId)> = None;

        for &cid in &ComponentId::ALL {
            let spec = component_spec(cid);
            if !component_unlocked_any(emp, cid, spec.allowed_slots) {
                continue;
            }
            match spec.kind {
                ComponentKind::Beam {
                    range,
                    damage,
                    initiative,
                    is_gatling,
                    is_sapper,
                } => {
                    if is_sapper {
                        let k = (damage, initiative);
                        if sapper.is_none_or(|b| k > b.0) {
                            sapper = Some((k, cid));
                        }
                    } else if range > 0 {
                        let r3_score = (range.min(3), damage, initiative);
                        if range3_beam.is_none_or(|b| r3_score > b.0) {
                            range3_beam = Some((r3_score, cid));
                        }
                        let eff_d = if is_gatling { damage * 14 / 10 } else { damage };
                        let dps_score = (eff_d, range, initiative);
                        if range >= 2 {
                            if dps_beam_r2.is_none_or(|b| dps_score > b.0) {
                                dps_beam_r2 = Some((dps_score, cid));
                            }
                        } else if dps_beam_r1.is_none_or(|b| dps_score > b.0) {
                            dps_beam_r1 = Some((dps_score, cid));
                        }
                    }
                }
                ComponentKind::Torpedo {
                    range,
                    damage,
                    initiative,
                    is_capital_missile,
                    ..
                } => {
                    let k = (damage, range, initiative);
                    if is_capital_missile {
                        if cap_missile.is_none_or(|b| k > b.0) {
                            cap_missile = Some((k, cid));
                        }
                    } else if torp.is_none_or(|b| k > b.0) {
                        torp = Some((k, cid));
                    }
                }
                ComponentKind::Shield { shields }
                | ComponentKind::ShieldWithCloak { shields, .. } => {
                    let k = (shields, u32::MAX - spec.cost.minerals.ironium);
                    if shield.is_none_or(|b| k > b.0) {
                        shield = Some((k, cid));
                    }
                }
                ComponentKind::Armor { armor: arm }
                | ComponentKind::ArmorWithCloak { armor: arm, .. } => {
                    let k = (arm, u32::MAX - spec.cost.minerals.ironium);
                    if armor.is_none_or(|b| k > b.0) {
                        armor = Some((k, cid));
                    }
                    if spec.cost.minerals.ironium == 0 && low_fe_armor.is_none_or(|b| arm > b.0) {
                        low_fe_armor = Some((arm, cid));
                    }
                }
                ComponentKind::Sharmor {
                    shields: s,
                    armor: a,
                } => {
                    let tot = s + a;
                    if sharmor.is_none_or(|b| tot > b.0) {
                        sharmor = Some((tot, cid));
                    }
                }
                ComponentKind::Thruster {
                    speed_quarters_bonus,
                } => {
                    if thruster.is_none_or(|b| speed_quarters_bonus > b.0) {
                        thruster = Some((speed_quarters_bonus, cid));
                    }
                }
                ComponentKind::Computer {
                    accuracy_bonus,
                    initiative_bonus,
                } => {
                    let k = ((accuracy_bonus * 100.0) as u32, initiative_bonus);
                    if computer.is_none_or(|b| k > b.0) {
                        computer = Some((k, cid));
                    }
                }
                ComponentKind::Capacitor { beam_mult_bonus } => {
                    let k = ((beam_mult_bonus * 100.0) as u32, 0u8);
                    if capacitor.is_none_or(|b| k > b.0) {
                        capacitor = Some((k, cid));
                    }
                }
                ComponentKind::CapacitorWithInit {
                    beam_mult_bonus,
                    initiative_bonus,
                } => {
                    let k = ((beam_mult_bonus * 100.0) as u32, initiative_bonus);
                    if capacitor.is_none_or(|b| k > b.0) {
                        capacitor = Some((k, cid));
                    }
                }
                ComponentKind::Jammer { jammer_pct } => {
                    let j = (jammer_pct * 100.0) as u32;
                    if jammer.is_none_or(|b| j > b.0) {
                        jammer = Some((j, cid));
                    }
                }
                ComponentKind::Deflector { damage_reduction } => {
                    let d = (damage_reduction * 100.0) as u32;
                    if deflector.is_none_or(|b| d > b.0) {
                        deflector = Some((d, cid));
                    }
                }
                ComponentKind::Scanner {
                    normal_range,
                    pen_range,
                }
                | ComponentKind::ScannerWithStealAndCloak {
                    normal_range,
                    pen_range,
                    ..
                } => {
                    let sc = (normal_range as u32) + (pen_range as u32) * 3;
                    if scanner.is_none_or(|b| sc > b.0) {
                        scanner = Some((sc, cid));
                    }
                }
                _ => {}
            }
        }

        Self {
            best_range3_beam: range3_beam.map(|x| x.1),
            best_dps_beam: dps_beam_r2.or(dps_beam_r1).map(|x| x.1),
            best_sapper: sapper.map(|x| x.1),
            best_torp: torp.map(|x| x.1),
            best_cap_missile: cap_missile.map(|x| x.1),
            best_shield: shield.map(|x| x.1),
            best_armor: armor.map(|x| x.1),
            best_low_fe_armor: low_fe_armor.map(|x| x.1),
            best_sharmor: sharmor.map(|x| x.1),
            best_thruster: thruster.map(|x| x.1),
            best_computer: computer.map(|x| x.1),
            best_capacitor: capacitor.map(|x| x.1),
            best_jammer: jammer.map(|x| x.1),
            best_deflector: deflector.map(|x| x.1),
            best_scanner: scanner.map(|x| x.1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WeaponFamily {
    Range3Beam,
    DpsBeam,
    Range3WithSapper,
    Torpedo,
    CapMissile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MobilityMode {
    Single,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ElecMode {
    PureJammer,
    JammerAndCap,
    PureCap,
    PureComputer,
    DeflectorAndCap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DefStyle {
    ShieldHeavy,
    Balanced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GeneralRole {
    Elec,
    Weapon,
    Thruster,
}

#[derive(Debug, Clone, Copy)]
struct ArCandSpec {
    wpn: WeaponFamily,
    mob: MobilityMode,
    elec: ElecMode,
    def: DefStyle,
    gen_role: GeneralRole,
}

const AR_CANDIDATE_SPECS: &[ArCandSpec] = &[
    ArCandSpec {
        wpn: WeaponFamily::Range3Beam,
        mob: MobilityMode::Single,
        elec: ElecMode::JammerAndCap,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Elec,
    },
    ArCandSpec {
        wpn: WeaponFamily::Range3Beam,
        mob: MobilityMode::Double,
        elec: ElecMode::PureJammer,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Thruster,
    },
    ArCandSpec {
        wpn: WeaponFamily::Range3Beam,
        mob: MobilityMode::Single,
        elec: ElecMode::JammerAndCap,
        def: DefStyle::Balanced,
        gen_role: GeneralRole::Weapon,
    },
    ArCandSpec {
        wpn: WeaponFamily::Range3WithSapper,
        mob: MobilityMode::Single,
        elec: ElecMode::JammerAndCap,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Elec,
    },
    ArCandSpec {
        wpn: WeaponFamily::DpsBeam,
        mob: MobilityMode::Single,
        elec: ElecMode::JammerAndCap,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Elec,
    },
    ArCandSpec {
        wpn: WeaponFamily::DpsBeam,
        mob: MobilityMode::Single,
        elec: ElecMode::PureCap,
        def: DefStyle::Balanced,
        gen_role: GeneralRole::Weapon,
    },
    ArCandSpec {
        wpn: WeaponFamily::DpsBeam,
        mob: MobilityMode::Double,
        elec: ElecMode::PureJammer,
        def: DefStyle::Balanced,
        gen_role: GeneralRole::Thruster,
    },
    ArCandSpec {
        wpn: WeaponFamily::Range3Beam,
        mob: MobilityMode::Single,
        elec: ElecMode::DeflectorAndCap,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Elec,
    },
    ArCandSpec {
        wpn: WeaponFamily::Torpedo,
        mob: MobilityMode::Single,
        elec: ElecMode::PureComputer,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Elec,
    },
    ArCandSpec {
        wpn: WeaponFamily::Torpedo,
        mob: MobilityMode::Double,
        elec: ElecMode::PureComputer,
        def: DefStyle::ShieldHeavy,
        gen_role: GeneralRole::Thruster,
    },
    ArCandSpec {
        wpn: WeaponFamily::CapMissile,
        mob: MobilityMode::Single,
        elec: ElecMode::PureComputer,
        def: DefStyle::Balanced,
        gen_role: GeneralRole::Elec,
    },
];

fn pick_elec_for_spec(
    emp: &Empire,
    allowed_types: &[SlotType],
    parts: &UnlockedParts,
    mode: ElecMode,
    slot_seq: usize,
) -> Option<ComponentId> {
    let order: [Option<ComponentId>; 5] = match mode {
        ElecMode::PureJammer => [
            parts.best_jammer,
            parts.best_capacitor,
            parts.best_computer,
            parts.best_deflector,
            None,
        ],
        ElecMode::JammerAndCap => {
            if slot_seq.is_multiple_of(2) {
                [
                    parts.best_jammer,
                    parts.best_capacitor,
                    parts.best_computer,
                    parts.best_deflector,
                    None,
                ]
            } else {
                [
                    parts.best_capacitor,
                    parts.best_jammer,
                    parts.best_computer,
                    parts.best_deflector,
                    None,
                ]
            }
        }
        ElecMode::PureCap => [
            parts.best_capacitor,
            parts.best_computer,
            parts.best_jammer,
            parts.best_deflector,
            None,
        ],
        ElecMode::PureComputer => [
            parts.best_computer,
            parts.best_jammer,
            parts.best_capacitor,
            parts.best_deflector,
            None,
        ],
        ElecMode::DeflectorAndCap => {
            if slot_seq.is_multiple_of(2) {
                [
                    parts.best_deflector,
                    parts.best_capacitor,
                    parts.best_jammer,
                    parts.best_computer,
                    None,
                ]
            } else {
                [
                    parts.best_capacitor,
                    parts.best_deflector,
                    parts.best_jammer,
                    parts.best_computer,
                    None,
                ]
            }
        }
    };
    order
        .into_iter()
        .flatten()
        .find(|&cid| component_unlocked_any(emp, cid, allowed_types))
}

fn pick_defense_for_spec(
    emp: &Empire,
    allowed_types: &[SlotType],
    parts: &UnlockedParts,
    def_style: DefStyle,
    slot_type: SlotType,
) -> Option<ComponentId> {
    let armor_choice = match def_style {
        DefStyle::ShieldHeavy => parts.best_low_fe_armor.or(parts.best_armor),
        DefStyle::Balanced => parts.best_armor,
    };
    let order: [Option<ComponentId>; 4] = if slot_type == SlotType::Armor {
        [armor_choice, parts.best_armor, parts.best_sharmor, None]
    } else if !allowed_types.contains(&SlotType::Armor) {
        [parts.best_shield, parts.best_sharmor, None, None]
    } else {
        match def_style {
            DefStyle::ShieldHeavy => [parts.best_shield, parts.best_sharmor, armor_choice, None],
            DefStyle::Balanced => [parts.best_sharmor, parts.best_shield, armor_choice, None],
        }
    };
    order
        .into_iter()
        .flatten()
        .find(|&cid| component_unlocked_any(emp, cid, allowed_types))
}

fn build_ar_candidate_design(
    emp: &Empire,
    hull: HullId,
    engine: ComponentId,
    parts: &UnlockedParts,
    spec: ArCandSpec,
    name: String,
) -> Option<ShipDesign> {
    let hs = hull_spec(hull);
    if spec.wpn == WeaponFamily::DpsBeam
        && hs.req_construction >= 13
        && parts.best_dps_beam == Some(ComponentId::GatlingLaser)
    {
        return None;
    }
    let primary_weapon = match spec.wpn {
        WeaponFamily::Range3Beam | WeaponFamily::Range3WithSapper => parts.best_range3_beam?,
        WeaponFamily::DpsBeam => parts.best_dps_beam?,
        WeaponFamily::Torpedo => parts.best_torp?,
        WeaponFamily::CapMissile => parts.best_cap_missile?,
    };
    let want_sapper = spec.wpn == WeaponFamily::Range3WithSapper;
    let dedicated_weapon_slots = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::Weapon)
        .count();
    if want_sapper && (dedicated_weapon_slots < 3 || parts.best_sapper.is_none()) {
        return None;
    }
    // Put a single sapper in the smallest dedicated Weapon slot so shields get stripped before main volleys fire.
    let sapper_slot_idx = if want_sapper {
        hs.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.slot_type == SlotType::Weapon)
            .min_by_key(|(idx, s)| (s.max_count, *idx))
            .map(|(idx, _)| idx)
    } else {
        None
    };

    let total_general = hs
        .slots
        .iter()
        .filter(|s| s.slot_type == SlotType::General)
        .count();
    let gen_weapon_quota = if dedicated_weapon_slots == 0 {
        if total_general >= 8 {
            6
        } else {
            1
        }
    } else {
        0
    };
    let mut gen_num = 0usize;
    let mut elec_seq = 0usize;
    let mut thruster_slots_placed = 0usize;
    let mut shield_em_idx = 0usize;
    let mut slots = Vec::with_capacity(hs.slots.len());

    for (slot_idx, def) in hs.slots.iter().enumerate() {
        let comp = match def.slot_type {
            SlotType::Engine => Some(engine),
            SlotType::Weapon => {
                if sapper_slot_idx == Some(slot_idx) {
                    parts.best_sapper
                } else {
                    Some(primary_weapon)
                }
            }
            SlotType::Armor => {
                pick_defense_for_spec(emp, def.allowed_types, parts, spec.def, SlotType::Armor)
            }
            SlotType::Mechanical => {
                let want_thruster = spec.mob == MobilityMode::Double || thruster_slots_placed == 0;
                if want_thruster
                    && parts
                        .best_thruster
                        .is_some_and(|t| component_unlocked_any(emp, t, def.allowed_types))
                {
                    thruster_slots_placed += 1;
                    parts.best_thruster
                } else {
                    parts
                        .best_deflector
                        .filter(|&d| component_unlocked_any(emp, d, def.allowed_types))
                        .or_else(|| {
                            parts
                                .best_thruster
                                .filter(|&t| component_unlocked_any(emp, t, def.allowed_types))
                        })
                }
            }
            SlotType::Electrical => {
                let c = pick_elec_for_spec(emp, def.allowed_types, parts, spec.elec, elec_seq);
                if c.is_some() {
                    elec_seq += 1;
                }
                c
            }
            SlotType::Scanner => {
                // Battleship ST_SEM accepts [Scanner, Electrical, Mechanical]; Cruiser/Frigate may differ.
                if (spec.mob == MobilityMode::Double || thruster_slots_placed == 0)
                    && parts
                        .best_thruster
                        .is_some_and(|t| component_unlocked_any(emp, t, def.allowed_types))
                {
                    thruster_slots_placed += 1;
                    parts.best_thruster
                } else if def.allowed_types.contains(&SlotType::Electrical) {
                    let c = pick_elec_for_spec(emp, def.allowed_types, parts, spec.elec, elec_seq);
                    if c.is_some() {
                        elec_seq += 1;
                    }
                    c
                } else {
                    // Pure scanner slot (e.g. Frigate ST_SCANNER): pick cheapest/best unlocked scanner.
                    ComponentId::BatScanner
                        .ne(&engine)
                        .then_some(ComponentId::BatScanner)
                        .filter(|&b| component_unlocked_any(emp, b, def.allowed_types))
                        .or_else(|| {
                            parts
                                .best_scanner
                                .filter(|&s| component_unlocked_any(emp, s, def.allowed_types))
                        })
                }
            }
            SlotType::Shield => {
                if def.allowed_types.contains(&SlotType::Mechanical)
                    && def.allowed_types.contains(&SlotType::Electrical)
                {
                    shield_em_idx += 1;
                    if (shield_em_idx == 1
                        || (spec.mob == MobilityMode::Double
                            && spec.gen_role != GeneralRole::Thruster))
                        && parts
                            .best_thruster
                            .is_some_and(|t| component_unlocked_any(emp, t, def.allowed_types))
                    {
                        thruster_slots_placed += 1;
                        parts.best_thruster
                    } else if shield_em_idx == 2
                        && spec.def == DefStyle::Balanced
                        && spec.gen_role == GeneralRole::Elec
                        && spec.elec != ElecMode::PureComputer
                    {
                        pick_defense_for_spec(
                            emp,
                            def.allowed_types,
                            parts,
                            DefStyle::ShieldHeavy,
                            SlotType::Shield,
                        )
                        .or_else(|| {
                            let c = pick_elec_for_spec(
                                emp,
                                def.allowed_types,
                                parts,
                                spec.elec,
                                elec_seq,
                            );
                            if c.is_some() {
                                elec_seq += 1;
                            }
                            c
                        })
                    } else {
                        let c =
                            pick_elec_for_spec(emp, def.allowed_types, parts, spec.elec, elec_seq)
                                .or_else(|| {
                                    pick_defense_for_spec(
                                        emp,
                                        def.allowed_types,
                                        parts,
                                        spec.def,
                                        SlotType::Shield,
                                    )
                                });
                        if c.is_some() {
                            elec_seq += 1;
                        }
                        c
                    }
                } else {
                    pick_defense_for_spec(emp, def.allowed_types, parts, spec.def, SlotType::Shield)
                }
            }
            SlotType::General => {
                gen_num += 1;
                if gen_num <= gen_weapon_quota {
                    Some(primary_weapon)
                } else {
                    match spec.gen_role {
                        GeneralRole::Weapon => Some(primary_weapon),
                        GeneralRole::Thruster => parts
                            .best_thruster
                            .filter(|&t| component_unlocked_any(emp, t, def.allowed_types))
                            .or_else(|| {
                                let c = pick_elec_for_spec(
                                    emp,
                                    def.allowed_types,
                                    parts,
                                    spec.elec,
                                    elec_seq,
                                );
                                if c.is_some() {
                                    elec_seq += 1;
                                }
                                c
                            }),
                        GeneralRole::Elec => {
                            let c = pick_elec_for_spec(
                                emp,
                                def.allowed_types,
                                parts,
                                spec.elec,
                                elec_seq,
                            );
                            if c.is_some() {
                                elec_seq += 1;
                            }
                            c.or_else(|| {
                                pick_defense_for_spec(
                                    emp,
                                    def.allowed_types,
                                    parts,
                                    spec.def,
                                    SlotType::Shield,
                                )
                            })
                        }
                    }
                }
            }
            _ => None,
        };
        if let Some(cid) = comp {
            if component_unlocked_any(emp, cid, def.allowed_types) {
                slots.push(SlotAssignment {
                    slot_index: slot_idx,
                    component: cid,
                    count: def.max_count,
                });
            }
        }
    }

    let d = ShipDesign {
        id: 0,
        name,
        hull,
        slots,
    };
    if validate_design_strict_for_race(&d, &emp.tech, &emp.race).is_ok()
        && compute_design_stats_for_race(&d, &emp.tech, &emp.race).is_armed()
    {
        Some(d)
    } else {
        None
    }
}

fn battle_plan_with_tactic(tactic: BattleTactic) -> BattlePlan {
    BattlePlan {
        primary: TargetPriority::ArmedShips,
        secondary: TargetPriority::Any,
        tactic,
        disengage_round: 16,
        allow_mine_sweep: true,
    }
}

#[allow(clippy::too_many_arguments)]
fn run_single_vcr_duel(
    cand_design: &ShipDesign,
    cand_cnt: u32,
    cand_armor_per_ship: u32,
    cand_tactic: BattleTactic,
    emp: &Empire,
    opp: &VcrOpponent,
    opp_cnt: u32,
    opp_tactic: BattleTactic,
) -> f64 {
    let mut cand_d = cand_design.clone();
    cand_d.id = 1;
    let mut opp_d = opp.design.clone();
    opp_d.id = 2;

    let mut empire_races = BTreeMap::new();
    empire_races.insert(1u32, emp.race.clone());
    empire_races.insert(2u32, opp.race.clone());

    let opp_armor_per_ship = opp.stats.armor.max(1);
    let participants = [
        BattleParticipant {
            fleet_id: Some(1),
            planet_id: None,
            empire_id: 1,
            tech: emp.tech,
            battle_plan: battle_plan_with_tactic(cand_tactic),
            ships: vec![(cand_d, cand_cnt)],
            armor_damage: BTreeMap::new(),
        },
        BattleParticipant {
            fleet_id: Some(2),
            planet_id: opp.is_starbase.then_some(999),
            empire_id: 2,
            tech: opp.tech,
            battle_plan: battle_plan_with_tactic(opp_tactic),
            ships: vec![(opp_d, opp_cnt)],
            armor_damage: BTreeMap::new(),
        },
    ];

    let mut total_score = 0.0f64;
    for &seed in &VCR_SEEDS {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        let (_replay, survivors) =
            resolve_battle_with_races(2480, 0.0, 0.0, None, &participants, &empire_races, &mut rng);
        let my_surv = survivors
            .fleet_ships
            .get(&1)
            .and_then(|m| m.get(&1))
            .copied()
            .unwrap_or(0);
        let my_rem_dmg = survivors
            .fleet_armor_damage
            .get(&1)
            .and_then(|m| m.get(&1))
            .copied()
            .unwrap_or(0);
        let opp_surv = survivors
            .fleet_ships
            .get(&2)
            .and_then(|m| m.get(&2))
            .copied()
            .unwrap_or(0);
        let opp_rem_dmg = survivors
            .fleet_armor_damage
            .get(&2)
            .and_then(|m| m.get(&2))
            .copied()
            .unwrap_or(0);

        let opp_dmg_frac = ((opp_cnt.saturating_sub(opp_surv)) as f64
            + (opp_rem_dmg as f64) / (opp_armor_per_ship.max(1) as f64))
            / (opp_cnt.max(1) as f64);
        let my_loss_frac = ((cand_cnt.saturating_sub(my_surv)) as f64
            + (my_rem_dmg as f64) / (cand_armor_per_ship.max(1) as f64))
            / (cand_cnt.max(1) as f64);
        let exchange = opp_dmg_frac / (my_loss_frac + 0.15);
        let win_bonus = if opp_surv == 0 && my_surv > 0 {
            1.5
        } else {
            0.0
        };
        let survive_mult = if my_surv == 0 { 0.5 } else { 1.0 };
        total_score += (exchange + win_bonus * (1.0 - 0.5 * my_loss_frac)) * survive_mult;
    }
    total_score / (VCR_SEEDS.len() as f64)
}

fn evaluate_candidate_vcr(
    cand: &ShipDesign,
    cand_st: &ComputedShipStats,
    emp: &Empire,
    opponents: &[VcrOpponent],
    median_cand_cost: f64,
) -> f64 {
    let cand_cost = ar_shadow_cost_for_hull(&cand_st.cost, cand.hull, &emp.tech);
    let cand_armor_per_ship = cand_st.armor.max(1);
    let cand_is_torp = tactic_for_design_stats(cand_st) == BattleTactic::Kite;
    let cand_range = cand_st.max_weapon_range();
    let total_w: f64 = opponents
        .iter()
        .map(|o| o.weight_pct10 as f64)
        .sum::<f64>()
        .max(1.0);

    let mut weighted_score = 0.0f64;
    for opp in opponents {
        let (opp_cnt, my_budget) = if opp.is_starbase {
            (1u32, median_cand_cost * 14.0)
        } else {
            let req = hull_spec(opp.design.hull).req_construction;
            let o_cnt = if req >= 13 {
                8u32
            } else if req >= 9 {
                12u32
            } else {
                14u32
            };
            let opp_total_budget = (o_cnt as f64) * generic_opp_budget_cost(&opp.stats.cost);
            let scale = (opp_total_budget / median_cand_cost.max(1.0)).clamp(6.0, 16.0);
            (o_cnt, median_cand_cost * scale)
        };
        let my_cnt = if opp.is_starbase {
            (my_budget / cand_cost).round().clamp(4.0, 36.0) as u32
        } else {
            (my_budget / cand_cost).round().clamp(3.0, 36.0) as u32
        };
        let opp_tactic = if opp.is_starbase {
            BattleTactic::MaximizeDamage
        } else {
            tactic_for_design_stats(&opp.stats)
        };
        let opp_range = opp.stats.max_weapon_range();
        let best_for_opp = if opp.is_starbase {
            run_single_vcr_duel(
                cand,
                my_cnt,
                cand_armor_per_ship,
                BattleTactic::MaximizeDamage,
                emp,
                opp,
                opp_cnt,
                opp_tactic,
            )
        } else if cand_is_torp {
            if cand_range > opp_range {
                run_single_vcr_duel(
                    cand,
                    my_cnt,
                    cand_armor_per_ship,
                    BattleTactic::Kite,
                    emp,
                    opp,
                    opp_cnt,
                    opp_tactic,
                )
            } else {
                let s_max = run_single_vcr_duel(
                    cand,
                    my_cnt,
                    cand_armor_per_ship,
                    BattleTactic::MaximizeDamage,
                    emp,
                    opp,
                    opp_cnt,
                    opp_tactic,
                );
                if cand_st.battle_speed_quarters > opp.stats.battle_speed_quarters {
                    let s_kite = run_single_vcr_duel(
                        cand,
                        my_cnt,
                        cand_armor_per_ship,
                        BattleTactic::Kite,
                        emp,
                        opp,
                        opp_cnt,
                        opp_tactic,
                    );
                    s_max.max(s_kite)
                } else {
                    s_max
                }
            }
        } else if cand_range > opp_range
            && cand_st.battle_speed_quarters >= opp.stats.battle_speed_quarters
        {
            let s_max = run_single_vcr_duel(
                cand,
                my_cnt,
                cand_armor_per_ship,
                BattleTactic::MaximizeDamage,
                emp,
                opp,
                opp_cnt,
                opp_tactic,
            );
            let s_kite = run_single_vcr_duel(
                cand,
                my_cnt,
                cand_armor_per_ship,
                BattleTactic::Kite,
                emp,
                opp,
                opp_cnt,
                opp_tactic,
            );
            s_max.max(s_kite)
        } else {
            run_single_vcr_duel(
                cand,
                my_cnt,
                cand_armor_per_ship,
                BattleTactic::MaximizeDamage,
                emp,
                opp,
                opp_cnt,
                opp_tactic,
            )
        };
        weighted_score += best_for_opp * ((opp.weight_pct10 as f64) / total_w);
    }
    weighted_score
}

/// Evaluates AR warship design candidates using live `combat::resolve_battle_with_races` VCR duels
/// against fog-honest observed threats and returns a new design only when it beats AR's current
/// design on `hull` cleanly (preventing design slot churn).
pub fn select_best_ar_warship_design(
    emp: &Empire,
    hull: HullId,
    map_width: f32,
    scanned_fleets: &[ScannedFleet],
    year: u32,
) -> Option<ShipDesign> {
    if emp.race.prt != Prt::Ar || !hull_unlocked(emp, hull) {
        return None;
    }

    let existing_hull_designs: Vec<&ShipDesign> = emp
        .designs
        .iter()
        .filter(|d| {
            d.hull == hull && {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                st.is_armed()
                    && st.mine_layers.is_empty()
                    && !d.name.starts_with("Support DD ")
                    && !d.name.starts_with("Chaff ")
            }
        })
        .collect();
    let mut existing_norm_keys: Vec<NormalizedSlots> = existing_hull_designs
        .iter()
        .map(|d| normalize_slots(&d.slots))
        .collect();
    existing_norm_keys.sort();

    let engine = best_ar_combat_engine(emp, map_width);
    let parts = UnlockedParts::collect(emp);
    let sb_tier = con_sb_tier(&emp.tech);
    let m_bucket = mini_bucket(&emp.tech);

    let mut raw_seen: Vec<(HullId, NormalizedSlots)> = emp
        .seen_designs
        .values()
        .filter(|d| !is_noncombat_utility_hull(d.hull) && design_has_weapon_slot(d))
        .map(|d| (d.hull, normalize_slots(&d.slots)))
        .collect();
    raw_seen.sort();
    raw_seen.dedup();

    let mut scanned_agg: BTreeMap<(HullId, NormalizedSlots), u32> = BTreeMap::new();
    for sf in scanned_fleets {
        if sf.owner == emp.id {
            continue;
        }
        for (d, cnt) in &sf.ships_by_design {
            if *cnt > 0 && !is_noncombat_utility_hull(d.hull) && design_has_weapon_slot(d) {
                *scanned_agg
                    .entry((d.hull, normalize_slots(&d.slots)))
                    .or_insert(0) += *cnt;
            }
        }
    }
    let raw_scanned: Vec<(HullId, NormalizedSlots, u8)> = scanned_agg
        .into_iter()
        .map(|((h, sl), cnt)| {
            let b = if cnt <= 5 {
                1u8
            } else if cnt <= 20 {
                2u8
            } else {
                3u8
            };
            (h, sl, b)
        })
        .collect();

    let fast_key = VcrFastCacheKey {
        hull,
        engine,
        parts,
        con_sb_tier: sb_tier,
        mini_bucket: m_bucket,
        lrt_mask: lrt_mask(&emp.race),
        map_wide: map_width >= 1200.0,
        existing_designs: existing_norm_keys.clone(),
        raw_seen,
        raw_scanned,
    };

    if let Some(cached) = AR_VCR_FAST_CACHE.with(|c| c.borrow().get(&fast_key).cloned()) {
        return cached.map(|norm| ShipDesign {
            id: 0,
            name: format!("{:?} {}", hull, year),
            hull,
            slots: slots_from_normalized(&norm),
        });
    }

    let opponents = collect_vcr_opponents(emp, hull, map_width, scanned_fleets);
    if opponents.is_empty() {
        return None;
    }
    let quant_opps: Vec<QuantizedOppKey> = opponents
        .iter()
        .map(|o| QuantizedOppKey {
            hull: o.design.hull,
            slots: normalize_slots(&o.design.slots),
            prt: o.race.prt,
            weight_pct10: o.weight_pct10,
            is_starbase: o.is_starbase,
        })
        .collect();

    let key = VcrCacheKey {
        hull,
        engine,
        parts,
        con_sb_tier: sb_tier,
        mini_bucket: m_bucket,
        lrt_mask: lrt_mask(&emp.race),
        map_wide: map_width >= 1200.0,
        existing_designs: existing_norm_keys.clone(),
        opponents: quant_opps,
    };

    if let Some(cached) = AR_VCR_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        AR_VCR_FAST_CACHE.with(|fc| {
            let mut fcache = fc.borrow_mut();
            if fcache.len() >= 256 {
                fcache.clear();
            }
            fcache.insert(fast_key, cached.clone());
        });
        return cached.map(|norm| ShipDesign {
            id: 0,
            name: format!("{:?} {}", hull, year),
            hull,
            slots: slots_from_normalized(&norm),
        });
    }

    let design_name = format!("{:?} {}", hull, year);

    let mut seen_cands: BTreeSet<NormalizedSlots> = BTreeSet::new();
    let mut candidates: Vec<(ShipDesign, ComputedShipStats, NormalizedSlots, bool)> = Vec::new();

    for ex in &existing_hull_designs {
        let norm = normalize_slots(&ex.slots);
        if seen_cands.insert(norm.clone()) {
            let st = compute_design_stats_for_race(ex, &emp.tech, &emp.race);
            candidates.push(((*ex).clone(), st, norm, true));
        }
    }

    for &spec in AR_CANDIDATE_SPECS {
        if let Some(d) =
            build_ar_candidate_design(emp, hull, engine, &parts, spec, design_name.clone())
        {
            let norm = normalize_slots(&d.slots);
            if seen_cands.insert(norm.clone()) {
                let st = compute_design_stats_for_race(&d, &emp.tech, &emp.race);
                candidates.push((d, st, norm, false));
            }
        }
    }

    // Also include legacy T2 heuristic baseline as a safety candidate so VCR never misses a sound build.
    let threats = crate::ai_t2::analyze_seen_threats(emp, true);
    if let Some(t2_d) = crate::ai_t2::build_warship_design_t2_with_map(
        emp,
        hull,
        &threats,
        map_width,
        design_name.clone(),
    ) {
        let norm = normalize_slots(&t2_d.slots);
        if seen_cands.insert(norm.clone()) {
            let st = compute_design_stats_for_race(&t2_d, &emp.tech, &emp.race);
            if st.is_armed() {
                candidates.push((t2_d, st, norm, false));
            }
        }
    }

    if candidates.is_empty() {
        return None;
    }

    let mut shadow_costs: Vec<f64> = candidates
        .iter()
        .map(|(d, st, _, _)| ar_shadow_cost_for_hull(&st.cost, d.hull, &emp.tech))
        .collect();
    shadow_costs.sort_by(|a, b| a.total_cmp(b));
    let median_cand_cost = shadow_costs[shadow_costs.len() / 2];

    let mut best_existing: Option<(f64, u8, u8, u32)> = None;
    let mut best_new: Option<(f64, u8, u8, u32, NormalizedSlots, ShipDesign)> = None;

    for (d, st, norm, is_existing) in candidates {
        let wpn_req = max_design_weapon_req(&d);
        let sc = evaluate_candidate_vcr(&d, &st, emp, &opponents, median_cand_cost);
        let warp = st.warp_speed;
        let shd_arm = st.shields.saturating_add(st.armor);
        if is_existing {
            if best_existing.is_none_or(|b| {
                sc > b.0 + 1e-6
                    || ((sc - b.0).abs() <= 1e-6 && (warp, wpn_req, shd_arm) > (b.1, b.2, b.3))
            }) {
                best_existing = Some((sc, warp, wpn_req, shd_arm));
            }
        } else {
            let replace = best_new.as_ref().is_none_or(|b| {
                sc > b.0 + 1e-6
                    || ((sc - b.0).abs() <= 1e-6 && (warp, wpn_req, shd_arm) > (b.1, b.2, b.3))
            });
            if replace {
                best_new = Some((sc, warp, wpn_req, shd_arm, norm, d));
            }
        }
    }

    let chosen_norm = match (best_existing, best_new.as_ref()) {
        (None, Some((_, _, _, _, norm, _))) => Some(norm.clone()),
        (
            Some((ex_sc, ex_warp, ex_wpn_req, ex_shd_arm)),
            Some((new_sc, new_warp, new_wpn_req, new_shd_arm, norm, _)),
        ) => {
            if *new_sc >= ex_sc * 1.18
                || (*new_warp >= ex_warp.saturating_add(2) && *new_sc >= ex_sc * 0.98)
                || (*new_wpn_req >= ex_wpn_req.saturating_add(4) && *new_sc >= ex_sc * 0.96)
                || (*new_wpn_req >= ex_wpn_req
                    && *new_shd_arm >= ex_shd_arm.saturating_mul(15) / 10
                    && *new_sc >= ex_sc * 0.99)
            {
                Some(norm.clone())
            } else {
                None
            }
        }
        _ => None,
    };

    AR_VCR_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, chosen_norm.clone());
    });
    AR_VCR_FAST_CACHE.with(|fc| {
        let mut fcache = fc.borrow_mut();
        if fcache.len() >= 256 {
            fcache.clear();
        }
        fcache.insert(fast_key, chosen_norm.clone());
    });

    chosen_norm.map(|norm| ShipDesign {
        id: 0,
        name: design_name,
        hull,
        slots: slots_from_normalized(&norm),
    })
}

/// Designs a modern low-Ironium (`<= 400 Fe`) secondary 0-Fe Beam Capital when AR's primary capital
/// warship is Ironium-heavy (e.g., `DoomsdayMissile` / `ArmageddonMissile`) so Fe-tight shipyards
/// still build modern `MegaDisruptor` / `AntiMatterPulverizer` Battleships instead of 100+ year old hulls.
pub fn select_best_ar_beam_fallback_design(
    emp: &Empire,
    hull: HullId,
    map_width: f32,
    scanned_fleets: &[ScannedFleet],
    year: u32,
) -> Option<ShipDesign> {
    if emp.race.prt != Prt::Ar || !hull_unlocked(emp, hull) || hull_spec(hull).req_construction < 13
    {
        return None;
    }

    let primary = emp
        .designs
        .iter()
        .filter(|d| {
            d.hull == hull
                && !d.name.starts_with("Beam ")
                && !d.name.starts_with("Support DD ")
                && !d.name.starts_with("Chaff ")
                && {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    st.is_armed() && st.mine_layers.is_empty()
                }
        })
        .max_by_key(|d| d.id)?;
    let primary_st = compute_design_stats_for_race(primary, &emp.tech, &emp.race);
    if primary_st.cost.minerals.ironium <= 450 {
        return None;
    }

    let parts = UnlockedParts::collect(emp);
    let best_beam_wpn_req = [parts.best_range3_beam, parts.best_dps_beam]
        .into_iter()
        .flatten()
        .map(|cid| component_spec(cid).req_tech.weapons)
        .max()
        .unwrap_or(0);
    if best_beam_wpn_req == 0 {
        return None;
    }

    let engine = best_ar_combat_engine(emp, map_width);
    let engine_warp = match component_spec(engine).kind {
        ComponentKind::Engine { ideal_warp, .. } => ideal_warp.max(5),
        _ => 5,
    };

    let existing_low_fe: Vec<(&ShipDesign, ComputedShipStats)> = emp
        .designs
        .iter()
        .filter(|d| {
            d.hull == hull && !d.name.starts_with("Support DD ") && !d.name.starts_with("Chaff ")
        })
        .filter_map(|d| {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            (st.is_armed() && st.mine_layers.is_empty() && st.cost.minerals.ironium <= 400)
                .then_some((d, st))
        })
        .collect();
    if existing_low_fe.iter().any(|(d, st)| {
        max_design_weapon_req(d) + 3 >= best_beam_wpn_req && st.warp_speed + 1 >= engine_warp
    }) {
        return None;
    }

    let mut existing_low_fe_keys: Vec<NormalizedSlots> = existing_low_fe
        .iter()
        .map(|(d, _)| normalize_slots(&d.slots))
        .collect();
    existing_low_fe_keys.sort();

    let opponents = collect_vcr_opponents(emp, hull, map_width, scanned_fleets);
    if opponents.is_empty() {
        return None;
    }
    let quant_opps: Vec<QuantizedOppKey> = opponents
        .iter()
        .map(|o| QuantizedOppKey {
            hull: o.design.hull,
            slots: normalize_slots(&o.design.slots),
            prt: o.race.prt,
            weight_pct10: o.weight_pct10,
            is_starbase: o.is_starbase,
        })
        .collect();

    let key = VcrCacheKey {
        hull,
        engine,
        parts,
        con_sb_tier: con_sb_tier(&emp.tech),
        mini_bucket: mini_bucket(&emp.tech),
        lrt_mask: lrt_mask(&emp.race),
        map_wide: map_width >= 1200.0,
        existing_designs: existing_low_fe_keys,
        opponents: quant_opps,
    };

    let design_name = format!("Beam {:?} {}", hull, year);
    if let Some(cached) = AR_VCR_BEAM_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return cached.map(|norm| ShipDesign {
            id: 0,
            name: design_name,
            hull,
            slots: slots_from_normalized(&norm),
        });
    }

    let mut seen_cands: BTreeSet<NormalizedSlots> = BTreeSet::new();
    let mut candidates: Vec<(ShipDesign, ComputedShipStats, NormalizedSlots)> = Vec::new();
    for &spec in AR_CANDIDATE_SPECS {
        if !matches!(
            spec.wpn,
            WeaponFamily::Range3Beam | WeaponFamily::DpsBeam | WeaponFamily::Range3WithSapper
        ) {
            continue;
        }
        if let Some(d) =
            build_ar_candidate_design(emp, hull, engine, &parts, spec, design_name.clone())
        {
            let st = compute_design_stats_for_race(&d, &emp.tech, &emp.race);
            if st.cost.minerals.ironium <= 400 {
                let norm = normalize_slots(&d.slots);
                if seen_cands.insert(norm.clone()) {
                    candidates.push((d, st, norm));
                }
            }
        }
    }

    let chosen_norm = if candidates.is_empty() {
        None
    } else {
        let mut shadow_costs: Vec<f64> = candidates
            .iter()
            .map(|(d, st, _)| ar_shadow_cost_for_hull(&st.cost, d.hull, &emp.tech))
            .collect();
        shadow_costs.sort_by(|a, b| a.total_cmp(b));
        let median_cand_cost = shadow_costs[shadow_costs.len() / 2];

        let mut best: Option<(f64, u8, u8, u32, NormalizedSlots)> = None;
        for (d, st, norm) in candidates {
            let sc = evaluate_candidate_vcr(&d, &st, emp, &opponents, median_cand_cost);
            let warp = st.warp_speed;
            let wpn_req = max_design_weapon_req(&d);
            let shd_arm = st.shields.saturating_add(st.armor);
            let replace = best.as_ref().is_none_or(|b| {
                sc > b.0 + 1e-6
                    || ((sc - b.0).abs() <= 1e-6 && (warp, wpn_req, shd_arm) > (b.1, b.2, b.3))
            });
            if replace {
                best = Some((sc, warp, wpn_req, shd_arm, norm));
            }
        }
        best.map(|(_, _, _, _, norm)| norm)
    };

    AR_VCR_BEAM_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, chosen_norm.clone());
    });

    chosen_norm.map(|norm| ShipDesign {
        id: 0,
        name: design_name,
        hull,
        slots: slots_from_normalized(&norm),
    })
}

fn max_design_weapon_req(d: &ShipDesign) -> u8 {
    d.slots
        .iter()
        .filter(|s| s.count > 0)
        .filter_map(|s| {
            let spec = component_spec(s.component);
            matches!(
                spec.kind,
                ComponentKind::Beam { .. } | ComponentKind::Torpedo { .. }
            )
            .then_some(spec.req_tech.weapons)
        })
        .max()
        .unwrap_or(0)
}

fn tactic_discriminant(t: BattleTactic) -> u8 {
    match t {
        BattleTactic::MaximizeDamage => 0,
        BattleTactic::Kite => 1,
        BattleTactic::MinimizeSelfDamage => 2,
        BattleTactic::Disengage => 3,
    }
}

fn bucket_engage_count(c: u32) -> u32 {
    match c {
        0..=3 => c,
        4..=15 => (c + 1) & !1,
        16..=40 => ((c + 2) / 4) * 4,
        41..=100 => ((c + 4) / 8) * 8,
        _ => ((c + 8) / 16) * 16,
    }
}

/// Returns the best fog-honest known enemy starbase design at `(px, py)` (from non-expired
/// battle replays first, then `emp.seen_designs`, then a generic synthetic starbase threat).
pub fn best_known_enemy_starbase_for_planet(
    view: &PlayerView,
    px: f32,
    py: f32,
    est_pop: u32,
) -> Option<ShipDesign> {
    let mut replay_sb: Option<(u32, ShipDesign)> = None;
    for rep in &view.recent_replays {
        if view.year.saturating_sub(rep.year) > 20 {
            continue;
        }
        if (rep.location_x - px).powi(2) + (rep.location_y - py).powi(2) > 64.0 {
            continue;
        }
        let mut alive: BTreeMap<u32, u32> = rep
            .initial_stacks
            .iter()
            .filter(|s| {
                is_hostile_empire(view, s.empire_id) && hull_spec(s.design.hull).is_starbase
            })
            .map(|s| (s.stack_id, s.count))
            .collect();
        if alive.is_empty() {
            continue;
        }
        for ev in &rep.events {
            match ev {
                BattleEvent::FireBeam { target, kills, .. }
                | BattleEvent::FireTorpedo { target, kills, .. } => {
                    if let Some(c) = alive.get_mut(target) {
                        *c = c.saturating_sub(*kills);
                    }
                }
                BattleEvent::Disengage { stack_id } => {
                    alive.remove(stack_id);
                }
                _ => {}
            }
        }
        for s in &rep.initial_stacks {
            if alive.get(&s.stack_id).copied().unwrap_or(0) > 0
                && replay_sb
                    .as_ref()
                    .is_none_or(|&(best_y, _)| rep.year >= best_y)
            {
                replay_sb = Some((rep.year, s.design.clone()));
            }
        }
    }
    if let Some((_, sb_d)) = replay_sb {
        return Some(sb_d);
    }

    let emp = &view.empire;
    let pick_seen = |max_req_con: u8| -> Option<ShipDesign> {
        emp.seen_designs
            .values()
            .filter(|d| {
                let hs = hull_spec(d.hull);
                hs.is_starbase && hs.req_construction <= max_req_con
            })
            .filter_map(|d| {
                let race = RaceConfig::default();
                let tech = tech_floor_for_design(&emp.tech, d);
                let st = compute_design_stats_for_race(d, &tech, &race);
                st.is_armed().then_some((
                    (
                        hull_spec(d.hull).req_construction,
                        st.cost.resources,
                        d.hull,
                    ),
                    d.clone(),
                ))
            })
            .max_by_key(|(k, _)| *k)
            .map(|(_, d)| d)
    };
    if est_pop < 500_000 {
        pick_seen(9)
            .or_else(|| pick_seen(u8::MAX))
            .or_else(|| build_generic_starbase_for_hull(emp, HullId::OrbitalStarbase))
            .or_else(|| build_generic_starbase_opponent(emp))
    } else {
        pick_seen(u8::MAX).or_else(|| build_generic_starbase_opponent(emp))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_engage_vcr_trial(
    emp: &Empire,
    my_stacks: &[(ShipDesign, u32, u32, ComputedShipStats)], // (design, count, sim_dmg, stats)
    friendly_sb: Option<(&ShipDesign, &ComputedShipStats)>,
    my_tactic: BattleTactic,
    opp_stacks: &[(ShipDesign, u32, ComputedShipStats)],
    opp_sb: Option<(&ShipDesign, &ComputedShipStats)>,
    opp_race: &RaceConfig,
    opp_tech: &TechLevels,
    opp_tactic: BattleTactic,
    is_defense: bool,
) -> (f64, VcrEngagementVerdict) {
    let mut participants = Vec::with_capacity(4);

    if !my_stacks.is_empty() {
        let mut ships = Vec::with_capacity(my_stacks.len());
        let mut armor_damage = BTreeMap::new();
        for (idx, (d, cnt, sim_dmg, _)) in my_stacks.iter().enumerate() {
            let did = 10 + idx as DesignId;
            let mut dc = d.clone();
            dc.id = did;
            ships.push((dc, *cnt));
            if *sim_dmg > 0 {
                armor_damage.insert(did, *sim_dmg);
            }
        }
        participants.push(BattleParticipant {
            fleet_id: Some(1),
            planet_id: None,
            empire_id: 1,
            tech: emp.tech,
            battle_plan: battle_plan_with_tactic(my_tactic),
            ships,
            armor_damage,
        });
    }
    if let Some((sb_d, _)) = friendly_sb {
        let mut dc = sb_d.clone();
        dc.id = 19;
        participants.push(BattleParticipant {
            fleet_id: Some(10),
            planet_id: Some(998),
            empire_id: 1,
            tech: emp.tech,
            battle_plan: battle_plan_with_tactic(BattleTactic::MaximizeDamage),
            ships: vec![(dc, 1)],
            armor_damage: BTreeMap::new(),
        });
    }

    if !opp_stacks.is_empty() {
        let mut ships = Vec::with_capacity(opp_stacks.len());
        for (idx, (d, cnt, _)) in opp_stacks.iter().enumerate() {
            let did = 20 + idx as DesignId;
            let mut dc = d.clone();
            dc.id = did;
            ships.push((dc, *cnt));
        }
        participants.push(BattleParticipant {
            fleet_id: Some(2),
            planet_id: None,
            empire_id: 2,
            tech: *opp_tech,
            battle_plan: battle_plan_with_tactic(opp_tactic),
            ships,
            armor_damage: BTreeMap::new(),
        });
    }
    if let Some((sb_d, _)) = opp_sb {
        let mut dc = sb_d.clone();
        dc.id = 29;
        participants.push(BattleParticipant {
            fleet_id: Some(3),
            planet_id: Some(999),
            empire_id: 2,
            tech: *opp_tech,
            battle_plan: battle_plan_with_tactic(BattleTactic::MaximizeDamage),
            ships: vec![(dc, 1)],
            armor_damage: BTreeMap::new(),
        });
    }

    let mut empire_races = BTreeMap::new();
    empire_races.insert(1u32, emp.race.clone());
    empire_races.insert(2u32, opp_race.clone());

    let mut rng = ChaCha8Rng::seed_from_u64(VCR_ENGAGE_SEED);
    let (_replay, survivors) =
        resolve_battle_with_races(2480, 0.0, 0.0, None, &participants, &empire_races, &mut rng);

    let mut my_mobile_surv = 0u32;
    let mut my_tot_cost = 0.0f64;
    let mut my_cost_lost = 0.0f64;
    for (idx, (_, cnt, _, st)) in my_stacks.iter().enumerate() {
        let did = 10 + idx as DesignId;
        let surv = survivors
            .fleet_ships
            .get(&1)
            .and_then(|m| m.get(&did))
            .copied()
            .unwrap_or(0);
        let rem_dmg = survivors
            .fleet_armor_damage
            .get(&1)
            .and_then(|m| m.get(&did))
            .copied()
            .unwrap_or(0);
        my_mobile_surv = my_mobile_surv.saturating_add(surv);
        let unit_cost = generic_opp_budget_cost(&st.cost);
        let armor_per = st.armor.max(1) as f64;
        let dmg_equiv = ((cnt.saturating_sub(surv)) as f64 + (rem_dmg as f64) / armor_per)
            .clamp(0.0, *cnt as f64);
        my_tot_cost += (*cnt as f64) * unit_cost;
        my_cost_lost += dmg_equiv * unit_cost;
    }
    let my_loss_frac = if my_tot_cost > 0.0 {
        (my_cost_lost / my_tot_cost).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let mut opp_mobile_surv = 0u32;
    let mut opp_tot_cost = 0.0f64;
    let mut opp_cost_lost = 0.0f64;
    for (idx, (_, cnt, st)) in opp_stacks.iter().enumerate() {
        let did = 20 + idx as DesignId;
        let surv = survivors
            .fleet_ships
            .get(&2)
            .and_then(|m| m.get(&did))
            .copied()
            .unwrap_or(0);
        let rem_dmg = survivors
            .fleet_armor_damage
            .get(&2)
            .and_then(|m| m.get(&did))
            .copied()
            .unwrap_or(0);
        opp_mobile_surv = opp_mobile_surv.saturating_add(surv);
        let unit_cost = generic_opp_budget_cost(&st.cost);
        let armor_per = st.armor.max(1) as f64;
        let dmg_equiv = ((cnt.saturating_sub(surv)) as f64 + (rem_dmg as f64) / armor_per)
            .clamp(0.0, *cnt as f64);
        opp_tot_cost += (*cnt as f64) * unit_cost;
        opp_cost_lost += dmg_equiv * unit_cost;
    }
    let opp_sb_dead = opp_sb.is_none() || !survivors.surviving_starbases.contains(&999);
    if let Some((_, sb_st)) = opp_sb {
        let unit_cost = generic_opp_budget_cost(&sb_st.cost);
        let sb_dmg_equiv = if opp_sb_dead {
            1.0
        } else {
            let rem_dmg = survivors
                .fleet_armor_damage
                .get(&3)
                .and_then(|m| m.get(&29))
                .copied()
                .unwrap_or(0);
            ((rem_dmg as f64) / (sb_st.armor.max(1) as f64)).clamp(0.0, 0.99)
        };
        opp_tot_cost += unit_cost;
        opp_cost_lost += sb_dmg_equiv * unit_cost;
    }
    let opp_dmg_frac = if opp_tot_cost > 0.0 {
        (opp_cost_lost / opp_tot_cost).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let won = opp_sb_dead && opp_mobile_surv == 0 && my_mobile_surv > 0;
    let score = opp_dmg_frac / (my_loss_frac + 0.15) + if won { 1.0 } else { 0.0 };
    let cost_ratio = opp_cost_lost / my_cost_lost.max(1.0);
    let should_engage = if !is_defense && opp_sb.is_some() {
        opp_sb_dead
            && my_mobile_surv > 0
            && my_loss_frac <= if opp_stacks.is_empty() { 0.65 } else { 0.58 }
    } else if !is_defense {
        my_mobile_surv > 0
            && ((opp_dmg_frac >= 0.85 && my_loss_frac <= 0.55)
                || (opp_dmg_frac >= 0.45 && cost_ratio >= 1.25 && my_loss_frac <= 0.60))
    } else {
        my_mobile_surv > 0
            && ((opp_dmg_frac >= 0.75 && my_loss_frac <= 0.65)
                || (opp_dmg_frac >= 0.35 && cost_ratio >= 1.05 && my_loss_frac <= 0.65))
    };

    (
        score,
        VcrEngagementVerdict {
            should_engage,
            best_tactic: my_tactic,
            my_loss_frac,
            opp_dmg_frac,
            won,
        },
    )
}

/// Memoized, per-turn-budgeted fog-honest VCR engagement & siege simulator (Workstream C2).
/// Returns `None` when no enemy threats are supplied or when the per-turn simulation budget
/// is exhausted on a cache miss (caller then falls back cleanly to scalar threat checks).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_ar_engagement_vcr(
    emp: &Empire,
    my_mobile: &[(ShipDesign, u32, u32)],
    friendly_sb: Option<&ShipDesign>,
    opp_mobile: &[(ShipDesign, u32)],
    opp_sb: Option<&ShipDesign>,
    default_tactic: BattleTactic,
    is_defense: bool,
) -> Option<VcrEngagementVerdict> {
    if emp.race.prt != Prt::Ar {
        return None;
    }

    struct MyAgg {
        design: ShipDesign,
        count: u32,
        dmg_total: u32,
        stats: ComputedShipStats,
        sort_val: f64,
    }
    let mut my_map: BTreeMap<(HullId, NormalizedSlots), MyAgg> = BTreeMap::new();
    for (d, cnt, dmg) in my_mobile {
        if *cnt == 0 || hull_spec(d.hull).is_starbase {
            continue;
        }
        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
        if !st.is_armed() {
            continue;
        }
        let norm = normalize_slots(&d.slots);
        let key = (d.hull, norm);
        let entry = my_map.entry(key).or_insert_with(|| MyAgg {
            design: d.clone(),
            count: 0,
            dmg_total: 0,
            stats: st.clone(),
            sort_val: 0.0,
        });
        entry.count = entry.count.saturating_add(*cnt);
        entry.dmg_total = entry.dmg_total.saturating_add(*dmg);
        entry.sort_val = (entry.count as f64) * ar_shadow_cost(&entry.stats.cost);
    }
    let mut my_aggs: Vec<MyAgg> = my_map.into_values().collect();
    my_aggs.sort_by(|a, b| {
        b.sort_val
            .total_cmp(&a.sort_val)
            .then_with(|| a.design.hull.cmp(&b.design.hull))
    });
    my_aggs.truncate(2);
    if my_aggs.is_empty() && friendly_sb.is_none() {
        return None;
    }

    let mut my_keys = Vec::with_capacity(my_aggs.len());
    let mut my_stacks = Vec::with_capacity(my_aggs.len());
    let mut my_torp_dps = 0u64;
    let mut my_tot_dps = 0u64;
    let mut my_max_range = 0u8;
    let mut my_min_speed_q = u8::MAX;
    for agg in my_aggs {
        let b_cnt = bucket_engage_count(agg.count).max(1);
        let armor_per = agg.stats.armor.max(1);
        let max_arm = agg.count.saturating_mul(armor_per).max(1);
        let raw_pct = agg.dmg_total.saturating_mul(100) / max_arm;
        let dmg_bucket = (((raw_pct.min(99)) / 25) * 25).min(75) as u8;
        let sim_dmg = b_cnt
            .saturating_mul(armor_per)
            .saturating_mul(u32::from(dmg_bucket))
            / 100;
        my_max_range = my_max_range.max(agg.stats.max_weapon_range());
        my_min_speed_q = my_min_speed_q.min(agg.stats.battle_speed_quarters);
        for w in &agg.stats.weapons {
            let dps = (w.damage_per_shot as u64)
                .saturating_mul(w.count as u64)
                .saturating_mul(u64::from(b_cnt));
            my_tot_dps += dps;
            if w.is_torpedo && w.range >= 4 {
                my_torp_dps += dps;
            }
        }
        my_keys.push(EngageMobileKey {
            hull: agg.design.hull,
            slots: normalize_slots(&agg.design.slots),
            count: b_cnt,
            dmg_bucket,
        });
        my_stacks.push((agg.design, b_cnt, sim_dmg, agg.stats));
    }

    struct OppAgg {
        design: ShipDesign,
        count: u32,
        race: RaceConfig,
        tech: TechLevels,
        stats: ComputedShipStats,
        sort_val: f64,
    }
    let mut opp_map: BTreeMap<(HullId, NormalizedSlots), OppAgg> = BTreeMap::new();
    for (d, cnt) in opp_mobile {
        if *cnt == 0 || hull_spec(d.hull).is_starbase {
            continue;
        }
        let race = infer_opponent_race(d);
        let tech = tech_floor_for_design(&emp.tech, d);
        let st = compute_design_stats_for_race(d, &tech, &race);
        if !st.is_armed() {
            continue;
        }
        let norm = normalize_slots(&d.slots);
        let key = (d.hull, norm);
        let entry = opp_map.entry(key).or_insert_with(|| OppAgg {
            design: d.clone(),
            count: 0,
            race,
            tech,
            stats: st.clone(),
            sort_val: 0.0,
        });
        entry.count = entry.count.saturating_add(*cnt);
        entry.sort_val = (entry.count as f64) * generic_opp_budget_cost(&entry.stats.cost);
    }
    let mut opp_aggs: Vec<OppAgg> = opp_map.into_values().collect();
    opp_aggs.sort_by(|a, b| {
        b.sort_val
            .total_cmp(&a.sort_val)
            .then_with(|| a.design.hull.cmp(&b.design.hull))
    });
    opp_aggs.truncate(2);

    if opp_aggs.is_empty() && opp_sb.is_none() {
        return None;
    }

    let opp_race = opp_aggs.first().map(|o| o.race.clone()).unwrap_or_default();
    let mut opp_tech = emp.tech;
    for o in &opp_aggs {
        opp_tech.energy = opp_tech.energy.max(o.tech.energy);
        opp_tech.weapons = opp_tech.weapons.max(o.tech.weapons);
        opp_tech.propulsion = opp_tech.propulsion.max(o.tech.propulsion);
        opp_tech.construction = opp_tech.construction.max(o.tech.construction);
        opp_tech.electronics = opp_tech.electronics.max(o.tech.electronics);
        opp_tech.biotechnology = opp_tech.biotechnology.max(o.tech.biotechnology);
    }
    if let Some(sb_d) = opp_sb {
        let st_t = tech_floor_for_design(&emp.tech, sb_d);
        opp_tech.energy = opp_tech.energy.max(st_t.energy);
        opp_tech.weapons = opp_tech.weapons.max(st_t.weapons);
        opp_tech.propulsion = opp_tech.propulsion.max(st_t.propulsion);
        opp_tech.construction = opp_tech.construction.max(st_t.construction);
        opp_tech.electronics = opp_tech.electronics.max(st_t.electronics);
        opp_tech.biotechnology = opp_tech.biotechnology.max(st_t.biotechnology);
    }

    let mut opp_keys = Vec::with_capacity(opp_aggs.len());
    let mut opp_stacks = Vec::with_capacity(opp_aggs.len());
    let mut opp_max_range = 0u8;
    let mut opp_max_speed_q = 0u8;
    for o in opp_aggs {
        let b_cnt = bucket_engage_count(o.count).max(1);
        let st = compute_design_stats_for_race(&o.design, &opp_tech, &opp_race);
        opp_max_range = opp_max_range.max(st.max_weapon_range());
        opp_max_speed_q = opp_max_speed_q.max(st.battle_speed_quarters);
        opp_keys.push(EngageMobileKey {
            hull: o.design.hull,
            slots: normalize_slots(&o.design.slots),
            count: b_cnt,
            dmg_bucket: 0,
        });
        opp_stacks.push((o.design, b_cnt, st));
    }

    let fr_sb_stats = friendly_sb.map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race));
    let opp_sb_stats = opp_sb.map(|d| compute_design_stats_for_race(d, &opp_tech, &opp_race));
    let fr_sb_pair = friendly_sb.zip(fr_sb_stats.as_ref());
    let opp_sb_pair = opp_sb.zip(opp_sb_stats.as_ref());

    let cache_key = EngageCacheKey {
        mini_bucket: mini_bucket(&emp.tech),
        lrt_mask: lrt_mask(&emp.race),
        my_mobile: my_keys,
        friendly_sb: friendly_sb.map(|d| (d.hull, normalize_slots(&d.slots))),
        opp_mobile: opp_keys,
        opp_sb: opp_sb.map(|d| (d.hull, normalize_slots(&d.slots))),
        default_tactic: tactic_discriminant(default_tactic),
        is_defense,
    };

    if let Some(cached) = AR_VCR_ENGAGE_CACHE.with(|c| c.borrow().get(&cache_key).copied()) {
        return Some(cached);
    }

    let has_budget = AR_VCR_ENGAGE_BUDGET.with(|b| {
        let cur = b.get();
        if cur == 0 {
            false
        } else {
            b.set(cur - 1);
            true
        }
    });
    if !has_budget {
        return None;
    }

    let opp_tactic = if opp_sb.is_some() && opp_stacks.is_empty() {
        BattleTactic::MaximizeDamage
    } else if let Some((_, _, top_st)) = opp_stacks.first() {
        tactic_for_design_stats(top_st)
    } else {
        BattleTactic::MaximizeDamage
    };

    let my_torp_dominant = my_tot_dps > 0 && my_torp_dps * 10 >= my_tot_dps * 6;
    let first_tactic =
        if opp_sb.is_some() && !my_torp_dominant && default_tactic == BattleTactic::Kite {
            BattleTactic::MaximizeDamage
        } else {
            default_tactic
        };
    let can_kite_alt = opp_sb.is_none()
        && !my_stacks.is_empty()
        && !opp_stacks.is_empty()
        && my_max_range > opp_max_range
        && my_min_speed_q >= opp_max_speed_q;

    let (best_score, mut best_verdict) = run_engage_vcr_trial(
        emp,
        &my_stacks,
        fr_sb_pair,
        first_tactic,
        &opp_stacks,
        opp_sb_pair,
        &opp_race,
        &opp_tech,
        opp_tactic,
        is_defense,
    );
    if can_kite_alt {
        let alt = if first_tactic == BattleTactic::Kite {
            BattleTactic::MaximizeDamage
        } else {
            BattleTactic::Kite
        };
        let (alt_score, alt_verdict) = run_engage_vcr_trial(
            emp,
            &my_stacks,
            fr_sb_pair,
            alt,
            &opp_stacks,
            opp_sb_pair,
            &opp_race,
            &opp_tech,
            opp_tactic,
            is_defense,
        );
        if alt_score > best_score {
            best_verdict = alt_verdict;
        }
    }

    AR_VCR_ENGAGE_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(cache_key, best_verdict);
    });

    Some(best_verdict)
}

/// Fog-honest AR battle tactic chooser:
/// - Torpedo-dominant fleets (`range >= 4`, >=60% DPS) use `BattleTactic::Kite`.
/// - Range-2+ beam-dominant fleets kite short-range (`< min_beam_range`) enemies when dominant
///   local/global enemy force (>=60% weighted) is kiteable!
pub fn choose_ar_fleet_battle_tactic(
    f: &Fleet,
    view: &PlayerView,
    didx: &DesignIndex<'_>,
) -> BattleTactic {
    choose_ar_fleet_battle_tactic_for_target(f, view, didx, None, false)
}

pub fn choose_ar_fleet_battle_tactic_for_target(
    f: &Fleet,
    view: &PlayerView,
    didx: &DesignIndex<'_>,
    target_xy: Option<(f32, f32)>,
    target_has_sb: bool,
) -> BattleTactic {
    let mut torp_dps = 0u64;
    let mut range2_beam_dps = 0u64;
    let mut total_dps = 0u64;
    let mut min_armed_speed_q = u8::MAX;
    let mut min_beam_range = u8::MAX;

    for (&did, &cnt) in &f.ships {
        if cnt == 0 {
            continue;
        }
        let Some(cd) = didx.get(did) else {
            continue;
        };
        if cd.stats.is_armed() && !cd.stats.is_starbase {
            min_armed_speed_q = min_armed_speed_q.min(cd.stats.battle_speed_quarters);
        }
        for w in &cd.stats.weapons {
            let dps = (w.damage_per_shot as u64)
                .saturating_mul(w.count as u64)
                .saturating_mul(cnt as u64);
            total_dps += dps;
            if w.is_torpedo && w.range >= 4 {
                torp_dps += dps;
            } else if !w.is_torpedo && w.range >= 2 {
                range2_beam_dps += dps;
                min_beam_range = min_beam_range.min(w.range);
            }
        }
    }

    if total_dps == 0 {
        return BattleTactic::MaximizeDamage;
    }
    if torp_dps * 10 >= total_dps * 6 {
        return BattleTactic::Kite;
    }
    if range2_beam_dps * 10 >= total_dps * 6
        && min_armed_speed_q < u8::MAX
        && min_beam_range < u8::MAX
    {
        if target_has_sb && min_beam_range < 4 {
            return BattleTactic::MaximizeDamage;
        }
        let (ref_x, ref_y) = target_xy.unwrap_or((f.x, f.y));
        let mut local_kite_w = 0u64;
        let mut local_tot_w = 0u64;
        let mut global_kite_w = 0u64;
        let mut global_tot_w = 0u64;

        for sf in &view.scanned_fleets {
            if is_ally_empire(view, sf.owner) {
                continue;
            }
            let is_local = (sf.x - ref_x).hypot(sf.y - ref_y) <= 150.0;
            for (d, cnt) in &sf.ships_by_design {
                if *cnt == 0 || hull_spec(d.hull).is_starbase {
                    continue;
                }
                let race = infer_opponent_race(d);
                let tech = tech_floor_for_design(&view.empire.tech, d);
                let st = compute_design_stats_for_race(d, &tech, &race);
                if st.is_armed() {
                    let er = st.max_weapon_range();
                    let es = st.battle_speed_quarters;
                    let kiteable = er < min_beam_range
                        && ((er + 1 < min_beam_range && min_armed_speed_q >= es)
                            || min_armed_speed_q > es);
                    let w = u64::from(
                        cnt.saturating_mul(u32::from(hull_spec(d.hull).req_construction) + 4),
                    );
                    global_tot_w = global_tot_w.saturating_add(w);
                    if kiteable {
                        global_kite_w = global_kite_w.saturating_add(w);
                    }
                    if is_local {
                        local_tot_w = local_tot_w.saturating_add(w);
                        if kiteable {
                            local_kite_w = local_kite_w.saturating_add(w);
                        }
                    }
                }
            }
        }

        let (kiteable_w, total_w) = if local_tot_w > 0 {
            (local_kite_w, local_tot_w)
        } else if global_tot_w > 0 {
            (global_kite_w, global_tot_w)
        } else {
            let mut seen_kite_w = 0u64;
            let mut seen_tot_w = 0u64;
            for d in view.empire.seen_designs.values() {
                if hull_spec(d.hull).is_starbase {
                    continue;
                }
                let race = infer_opponent_race(d);
                let tech = tech_floor_for_design(&view.empire.tech, d);
                let st = compute_design_stats_for_race(d, &tech, &race);
                if st.is_armed() {
                    let er = st.max_weapon_range();
                    let es = st.battle_speed_quarters;
                    let kiteable = er < min_beam_range
                        && ((er + 1 < min_beam_range && min_armed_speed_q >= es)
                            || min_armed_speed_q > es);
                    let w = u64::from(u32::from(hull_spec(d.hull).req_construction) + 4);
                    seen_tot_w = seen_tot_w.saturating_add(w);
                    if kiteable {
                        seen_kite_w = seen_kite_w.saturating_add(w);
                    }
                }
            }
            (seen_kite_w, seen_tot_w)
        };

        if total_w > 0 && kiteable_w * 10 >= total_w * 6 {
            return BattleTactic::Kite;
        }
    }

    BattleTactic::MaximizeDamage
}

#[cfg(test)]
pub(crate) fn build_ar_cap_missile_cruiser_for_test(
    emp: &Empire,
    map_width: f32,
) -> Option<ShipDesign> {
    let engine = best_ar_combat_engine(emp, map_width);
    let parts = UnlockedParts::collect(emp);
    let cap_spec = AR_CANDIDATE_SPECS
        .iter()
        .copied()
        .find(|s| s.wpn == WeaponFamily::CapMissile)?;
    build_ar_candidate_design(
        emp,
        HullId::Cruiser,
        engine,
        &parts,
        cap_spec,
        "Test CapMissile Cruiser".to_string(),
    )
}

#[cfg(test)]
pub(crate) fn design_max_weapon_req_for_test(d: &ShipDesign) -> u8 {
    max_design_weapon_req(d)
}
