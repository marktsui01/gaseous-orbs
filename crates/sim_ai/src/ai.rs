use rand::Rng;
use rand_chacha::ChaCha8Rng;
use sim_core::state::{
    BattlePlan, CargoAction, DesignId, EmpireOrders, Fleet, FleetId, FleetOp, HullId, Lrt,
    Minefield, PlanetId, PlanetReportView, PlayerView, QueueItemKind, TargetPriority,
    TransportOrder, Waypoint, WaypointTask,
};
use sim_core::turn::{
    fleet_cargo_capacity, fleet_free_warp, fleet_fuel_capacity, fleet_has_radiating,
    fleet_has_ramscoop, fleet_used_cargo,
};
use std::collections::{BTreeMap, BTreeSet};

use crate::ai_common::{
    at_same_pos, dist_sq_i32, fleet_is_moving, is_ally_empire, is_friendly_starbase_planet,
    is_hostile_empire, is_teammate_empire, nearest_friendly_starbase, DesignIndex,
};
pub use crate::ai_profile::{profile_for, AiArchetype, AiProfile, AiTuningOverrides};
use crate::ai_t1;
use sim_core::state::AiDifficulty;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FleetRole {
    Tanker,
    Colonizer,
    PureScout,
    Freighter,
    Bomber,
    CombatWarship,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FleetClassification {
    pub role: FleetRole,
    pub is_armed: bool,
    pub has_beam_weapon: bool,
    pub has_bombs: bool,
    pub is_pure_scout: bool,
    pub has_free_warp_scout: bool,
    pub is_obsolete_hull: bool,
    pub armor_damage_pct: u32,
}

#[cfg(test)]
pub(crate) fn classify_fleet(
    f: &Fleet,
    emp: &sim_core::state::Empire,
    modern_warships: u32,
) -> FleetClassification {
    let didx = DesignIndex::new(emp);
    classify_fleet_with_index(f, emp, &didx, modern_warships)
}

pub(crate) fn classify_fleet_with_index(
    f: &Fleet,
    emp: &sim_core::state::Empire,
    didx: &DesignIndex<'_>,
    modern_warships: u32,
) -> FleetClassification {
    let mut can_colonize = false;
    let mut is_armed = false;
    let mut has_beam_weapon = false;
    let mut has_bombs = false;
    let mut is_freighter = false;
    let mut is_tanker = false;
    let mut has_any_ship = false;
    let mut is_pure_scout = true;
    let mut is_obsolete_hull = false;
    let mut has_fuel_mizer = false;
    let mut total_max_armor = 0u64;
    let mut total_armor_dmg = 0u64;

    for (&did, &cnt) in &f.ships {
        if cnt == 0 {
            continue;
        }
        has_any_ship = true;
        if let Some(cd) = didx.get(did) {
            let st = &cd.stats;
            can_colonize |= st.can_colonize;
            is_armed |= st.is_armed() || cd.is_support_warship;
            has_beam_weapon |= cd.has_beam_weapon;
            has_bombs |= cd.is_bomber;
            is_freighter |= cd.is_freighter;
            is_tanker |= cd.is_tanker;
            if !cd.is_pure_scout {
                is_pure_scout = false;
            }
            if cd.has_fuel_mizer {
                has_fuel_mizer = true;
            }
            let legacy_hull_scrap = !cd.hull_spec.is_starbase
                && st.is_armed()
                && !st.is_ramscoop
                && st.warp_speed <= 5
                && (emp.tech.propulsion >= 6
                    || (emp.race.has_lrt(Lrt::Ur) && emp.tech.propulsion >= 4))
                && modern_warships >= 8;
            if legacy_hull_scrap {
                is_obsolete_hull = true;
            }
            total_max_armor += (st.armor as u64) * (cnt as u64);
            if let Some(&dmg) = f.armor_damage.get(&did) {
                total_armor_dmg += dmg as u64;
            }
        }
    }
    if !has_any_ship {
        is_pure_scout = false;
    }

    let has_free_warp_scout = fleet_has_ramscoop(f, emp) || has_fuel_mizer;
    let armor_damage_pct = (total_armor_dmg * 100)
        .checked_div(total_max_armor)
        .map_or(0, |v| v.min(100) as u32);

    let role = if is_tanker {
        FleetRole::Tanker
    } else if can_colonize {
        FleetRole::Colonizer
    } else if is_pure_scout && !is_armed && !has_bombs {
        FleetRole::PureScout
    } else if is_freighter && !is_armed && !has_bombs {
        FleetRole::Freighter
    } else if has_bombs {
        FleetRole::Bomber
    } else if is_armed {
        FleetRole::CombatWarship
    } else {
        FleetRole::PureScout
    };

    FleetClassification {
        role,
        is_armed,
        has_beam_weapon,
        has_bombs,
        is_pure_scout,
        has_free_warp_scout,
        is_obsolete_hull,
        armor_damage_pct,
    }
}

/// Returns AR's newest low-Ironium secondary `"Beam "` capital design when the primary capital
/// warship costs `> 450 Fe`, so retirement/pruning keeps it alive for Fe-tight shipyards.
pub(crate) fn ar_secondary_beam_capital_id(
    emp: &sim_core::state::Empire,
    didx: &DesignIndex<'_>,
    warship_design_id: Option<DesignId>,
) -> Option<DesignId> {
    if emp.race.prt != sim_core::state::Prt::Ar {
        return None;
    }
    let bw = warship_design_id.and_then(|id| didx.get(id))?;
    if bw.hull_spec.req_construction < 13 || bw.stats.cost.minerals.ironium <= 450 {
        return None;
    }
    didx.iter()
        .filter(|c| {
            c.is_main_warship
                && c.design.hull == bw.design.hull
                && c.design.name.starts_with("Beam ")
                && c.stats.cost.minerals.ironium <= 400
        })
        .max_by_key(|c| c.design.id)
        .map(|c| c.design.id)
}

/// Identifies superseded non-starbase ship designs to proactively retire (both deleting unused
/// blueprints and recalling small straggler fleets to scrap) so empires naturally stay well below
/// the Classic 16-ship design limit even with 24 slots available.
fn compute_retiring_ship_designs(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    warship_design_id: Option<DesignId>,
    bomber_design_id: Option<DesignId>,
) -> BTreeSet<DesignId> {
    let mut retiring = BTreeSet::new();
    if profile.difficulty < AiDifficulty::Standard || didx.ship_design_count() < 10 {
        return retiring;
    }

    let mut count_by_design: BTreeMap<DesignId, u32> = BTreeMap::new();
    for f in &view.owned_fleets {
        for (&did, &cnt) in &f.ships {
            if cnt > 0 {
                *count_by_design.entry(did).or_insert(0) += cnt;
            }
        }
    }

    let design_combat_score = |cd: &crate::ai_common::CachedDesign<'_>| -> u32 {
        let dps: u32 = cd
            .stats
            .weapons
            .iter()
            .map(|w| w.damage_per_shot * w.count)
            .sum();
        dps.saturating_add(cd.stats.armor)
            .saturating_add(cd.stats.shields)
    };

    let best_scout = didx
        .iter()
        .filter(|c| c.is_pure_scout)
        .max_by_key(|c| (c.is_free_warp_scout(), c.stats.warp_speed, c.design.id));
    let best_col = didx.best_colonizer_id().and_then(|id| didx.get(id));
    let best_fr_cap = didx
        .iter()
        .filter(|c| c.is_freighter)
        .map(|c| c.stats.cargo_capacity)
        .max()
        .unwrap_or(0);
    let modern_freighter_ships: u32 = didx
        .iter()
        .filter(|c| {
            matches!(
                c.design.hull,
                HullId::LargeFreighter | HullId::SuperFreighter
            ) && c.is_freighter
                && c.stats.cargo_capacity >= 200
        })
        .map(|c| count_by_design.get(&c.design.id).copied().unwrap_or(0))
        .sum();
    let best_bmb = bomber_design_id.and_then(|id| didx.get(id)).or_else(|| {
        didx.iter()
            .filter(|c| c.is_bomber)
            .max_by_key(|c| (c.stats.is_ramscoop, c.total_bomb_power, c.design.id))
    });
    let best_miner = didx.best_miner_id().and_then(|id| didx.get(id));
    let best_miner_rate = best_miner.map(|c| c.stats.mining_rate).unwrap_or(0);
    let modern_miner_ships: u32 = if best_miner_rate >= 80 {
        didx.iter()
            .filter(|c| c.stats.mining_rate * 2 >= best_miner_rate)
            .map(|c| count_by_design.get(&c.design.id).copied().unwrap_or(0))
            .sum()
    } else {
        0
    };
    let best_war = warship_design_id.and_then(|id| didx.get(id));
    let ar_keep_beam_id = ar_secondary_beam_capital_id(&view.empire, didx, warship_design_id);
    let best_war_req = best_war.map(|c| c.hull_spec.req_construction).unwrap_or(0);
    let best_war_score = best_war.map(design_combat_score).unwrap_or(0);
    let best_war_ships = best_war
        .map(|c| count_by_design.get(&c.design.id).copied().unwrap_or(0))
        .unwrap_or(0);
    let top_tier_warships: u32 = didx
        .iter()
        .filter(|c| c.is_main_warship && c.hull_spec.req_construction >= best_war_req)
        .map(|c| count_by_design.get(&c.design.id).copied().unwrap_or(0))
        .sum();

    for cd in didx.iter() {
        if cd.hull_spec.is_starbase {
            continue;
        }
        let d = cd.design;
        let st = &cd.stats;
        let cnt = count_by_design.get(&d.id).copied().unwrap_or(0);

        // 1. Scouts
        if cd.is_pure_scout {
            if let Some(bs) = best_scout {
                if d.id != bs.design.id
                    && ((bs.is_free_warp_scout() && !cd.is_free_warp_scout())
                        || bs.stats.warp_speed >= st.warp_speed.saturating_add(2)
                        || cnt == 0)
                {
                    retiring.insert(d.id);
                }
            }
            continue;
        }
        // 2. Colonizers
        if st.can_colonize {
            if let Some(bc) = best_col {
                if d.id != bc.design.id {
                    let superseded = (bc.stats.is_ramscoop && !st.is_ramscoop)
                        || bc.stats.warp_speed >= st.warp_speed.saturating_add(2);
                    if superseded && (cnt == 0 || cnt <= 3) {
                        retiring.insert(d.id);
                    }
                }
            }
            continue;
        }
        // 3. Freighters
        if !st.is_armed() && !cd.is_bomber && st.cargo_capacity >= 50 {
            if best_fr_cap >= 200
                && matches!(d.hull, HullId::SmallFreighter | HullId::MediumFreighter)
                && (cnt == 0 || modern_freighter_ships >= 4)
            {
                retiring.insert(d.id);
            }
            continue;
        }
        // 4. Bombers
        if cd.is_bomber {
            if let Some(bb) = best_bmb {
                if d.id != bb.design.id {
                    let bb_ships = count_by_design.get(&bb.design.id).copied().unwrap_or(0);
                    let superseded = (bb.stats.is_ramscoop && !st.is_ramscoop)
                        || bb.total_bomb_power * 10 >= cd.total_bomb_power.max(1) * 16
                        || d.hull == HullId::Bomber;
                    if superseded && (cnt == 0 || bb_ships >= 2) {
                        retiring.insert(d.id);
                    }
                }
            }
            continue;
        }
        // 5. Miners
        if st.mining_rate > 0 {
            if let Some(bm) = best_miner {
                if d.id != bm.design.id && best_miner_rate >= 80 {
                    let superseded = st.mining_rate * 2 < best_miner_rate
                        || (d.hull == bm.design.hull && st.mining_rate * 5 < best_miner_rate * 4);
                    if superseded && (cnt == 0 || modern_miner_ships >= 4) {
                        retiring.insert(d.id);
                    }
                }
            }
            continue;
        }
        // 6. Warships (never retire active Chaff/Support DD/Minelayer/Raider specialists or AR Beam fallback)
        if cd.is_main_warship && !st.steal_cargo {
            if let Some(bw) = best_war {
                if d.id != bw.design.id && Some(d.id) != ar_keep_beam_id {
                    let d_req = cd.hull_spec.req_construction;
                    let d_score = design_combat_score(cd);
                    if cnt == 0 {
                        retiring.insert(d.id);
                    } else if cnt <= 6 {
                        let lower_tier_obsolete = d_req < best_war_req && top_tier_warships >= 10;
                        let same_hull_obsolete = if view.empire.race.prt == sim_core::state::Prt::Ar
                        {
                            d.hull == bw.design.hull
                                && best_war_ships >= 8
                                && (d.id < bw.design.id || d_score * 10 < best_war_score * 7)
                        } else {
                            d.hull == bw.design.hull
                                && d_score * 10 < best_war_score * 7
                                && best_war_ships >= 8
                        };
                        if lower_tier_obsolete || same_hull_obsolete {
                            retiring.insert(d.id);
                        }
                    }
                }
            }
        }
    }

    retiring
}

/// Non-cheating AI commander operating strictly on fog-filtered `PlayerView`.
pub fn plan_turn(view: &PlayerView, rng: &mut ChaCha8Rng) -> EmpireOrders {
    let arch = match view.empire.ai_cheese {
        Some(sim_core::state::AiCheeseStrategy::FrigateRush) => AiArchetype::FrigateRushCheese,
        Some(sim_core::state::AiCheeseStrategy::EcoTurtle) => AiArchetype::PureEcoTurtle,
        Some(sim_core::state::AiCheeseStrategy::PacketSpam) => AiArchetype::PacketSpamCheese,
        Some(sim_core::state::AiCheeseStrategy::MineWall) => AiArchetype::MineWallCheese,
        None => AiArchetype::Standard(view.empire.ai_difficulty),
    };
    let profile = profile_for(arch, view.empire.race.prt);
    plan_turn_with_profile(view, &profile, rng)
}

/// Plan a turn using one of the 5 calibrated difficulty tiers.
pub fn plan_turn_with_difficulty(
    view: &PlayerView,
    difficulty: AiDifficulty,
    rng: &mut ChaCha8Rng,
) -> EmpireOrders {
    let profile = profile_for(AiArchetype::Standard(difficulty), view.empire.race.prt);
    plan_turn_with_profile(view, &profile, rng)
}

/// Plan a turn explicitly using any `AiProfile` (difficulty tier or sparring archetype).
pub fn plan_turn_with_profile(
    view: &PlayerView,
    profile: &AiProfile,
    rng: &mut ChaCha8Rng,
) -> EmpireOrders {
    if profile.difficulty == AiDifficulty::Passive {
        return EmpireOrders::default();
    }
    if profile.is_legacy {
        return sim_core::plan_turn_legacy(view, rng);
    }
    plan_turn_modern(view, profile, rng)
}

fn prune_unused_ship_designs(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    retiring_designs: &BTreeSet<DesignId>,
    warship_design_id: Option<DesignId>,
    bomber_design_id: Option<DesignId>,
    orders: &mut EmpireOrders,
) {
    let ship_designs_cnt = didx.ship_design_count();
    if ship_designs_cnt < 10 {
        return;
    }
    let mut in_use: BTreeSet<DesignId> = BTreeSet::new();
    for f in &view.owned_fleets {
        for (&did, &cnt) in &f.ships {
            if cnt > 0 {
                in_use.insert(did);
            }
        }
    }
    for p in &view.owned_planets {
        let q = orders.planet_queues.get(&p.id).unwrap_or(&p.queue);
        for item in q {
            if let QueueItemKind::Ship(did) = item.kind {
                in_use.insert(did);
            }
        }
    }
    for keep in [
        warship_design_id,
        ar_secondary_beam_capital_id(&view.empire, didx, warship_design_id),
        bomber_design_id,
        didx.best_scout_id(),
        didx.best_colonizer_id(),
        didx.best_freighter_id(),
        didx.best_miner_id(),
    ]
    .into_iter()
    .flatten()
    {
        in_use.insert(keep);
    }
    let has_small_dock = view.owned_planets.iter().any(|p| {
        p.starbase
            .and_then(|sb_id| didx.get(sb_id))
            .is_some_and(|cd| cd.hull_spec.dock_capacity == Some(200))
    });
    if has_small_dock {
        if let Some(escort_id) = didx
            .iter()
            .filter(|c| {
                !c.hull_spec.is_starbase
                    && c.stats.is_armed()
                    && c.stats.mine_layers.is_empty()
                    && !c.stats.steal_cargo
                    && c.stats.mass <= 200
            })
            .max_by_key(|c| {
                (
                    c.hull_spec.req_construction,
                    c.stats.is_ramscoop,
                    c.stats.cost.resources,
                    c.design.id,
                )
            })
            .map(|c| c.design.id)
        {
            in_use.insert(escort_id);
        }
        if let Some(sm_fr_id) = didx
            .iter()
            .filter(|c| !c.hull_spec.is_starbase && c.is_freighter && c.stats.mass <= 200)
            .max_by_key(|c| c.stats.cargo_capacity)
            .map(|c| c.design.id)
        {
            in_use.insert(sm_fr_id);
        }
    }
    let max_prune = if profile.difficulty == AiDifficulty::Expert {
        8usize
    } else if profile.difficulty >= AiDifficulty::Standard {
        5usize
    } else {
        2usize
    };
    let mut pruned = 0usize;
    for cd in didx.iter() {
        if pruned >= max_prune {
            break;
        }
        if cd.hull_spec.is_starbase || in_use.contains(&cd.design.id) {
            continue;
        }
        let st = &cd.stats;
        let is_retiring = retiring_designs.contains(&cd.design.id);
        let is_superseded_utility = profile.difficulty >= AiDifficulty::Standard
            && !st.can_colonize
            && (cd.design.hull == HullId::Scout
                || st.cargo_capacity >= 50
                || st.fuel_capacity >= 700
                || st.mining_rate > 0);
        if is_retiring
            || (ship_designs_cnt >= 12
                && (((st.is_armed() || cd.is_bomber) && !matches!(cd.design.hull, HullId::Scout))
                    || is_superseded_utility))
        {
            orders.delete_designs.push(cd.design.id);
            pruned += 1;
        }
    }
}

fn prune_unused_starbase_designs(
    view: &PlayerView,
    didx: &DesignIndex<'_>,
    orders: &mut EmpireOrders,
) {
    if didx.starbase_design_count() < 7 {
        return;
    }
    let emp = &view.empire;
    let mut sb_in_use: BTreeSet<DesignId> = BTreeSet::new();
    for p in &view.owned_planets {
        if let Some(sb_id) = p.starbase {
            sb_in_use.insert(sb_id);
        }
        let q = orders.planet_queues.get(&p.id).unwrap_or(&p.queue);
        for item in q {
            if let QueueItemKind::Starbase(did) = item.kind {
                sb_in_use.insert(did);
            }
        }
    }
    for role in [
        crate::ai_t2::StarbaseRole::LightHub,
        crate::ai_t2::StarbaseRole::Fortress,
        crate::ai_t2::StarbaseRole::ArmedDock,
        crate::ai_t2::StarbaseRole::PacketCatcher,
    ] {
        if let Some(did) = crate::ai_t2::pick_starbase_id_for_role(emp, role, None) {
            sb_in_use.insert(did);
        }
    }
    if emp.race.prt == sim_core::state::Prt::Ar {
        for h in [
            HullId::OrbitalStarbase,
            HullId::UltraStation,
            HullId::DeathStar,
        ] {
            if let Some(did) = crate::ai_t2::pick_starbase_id_for_role(
                emp,
                crate::ai_t2::StarbaseRole::LightHub,
                Some(h),
            ) {
                sb_in_use.insert(did);
            }
        }
    }
    if let Some(did) = didx
        .iter()
        .filter(|c| c.hull_spec.is_starbase && c.stats.driver_warp > 0)
        .max_by_key(|c| c.design.id)
        .map(|c| c.design.id)
    {
        sb_in_use.insert(did);
    }
    if let Some(did) = didx
        .iter()
        .filter(|c| c.hull_spec.is_starbase && c.stats.stargate_range > 0)
        .max_by_key(|c| c.design.id)
        .map(|c| c.design.id)
    {
        sb_in_use.insert(did);
    }
    let mut sb_pruned = 0usize;
    for cd in didx.iter() {
        if sb_pruned >= 3 {
            break;
        }
        if !cd.hull_spec.is_starbase || sb_in_use.contains(&cd.design.id) {
            continue;
        }
        orders.delete_designs.push(cd.design.id);
        sb_pruned += 1;
    }
}

fn collect_claimed_targets(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    merged_away: &BTreeSet<FleetId>,
) -> BTreeSet<PlanetId> {
    let mut claimed_targets: BTreeSet<PlanetId> = BTreeSet::new();
    if profile.difficulty < AiDifficulty::Standard {
        return claimed_targets;
    }
    for f in &view.owned_fleets {
        if merged_away.contains(&f.id) || f.waypoints.is_empty() {
            continue;
        }
        let is_armed_fleet = f
            .ships
            .iter()
            .any(|(&did, &cnt)| cnt > 0 && didx.get(did).is_some_and(|c| c.stats.is_armed()));
        if is_armed_fleet {
            continue;
        }
        if let Some(last_wp) = f.waypoints.last() {
            if let Some(pid) = last_wp.planet_id {
                let is_unexplored = report_by_id
                    .get(&pid)
                    .and_then(|pr| pr.intel.as_ref())
                    .and_then(|i| i.env)
                    .is_none();
                let is_pure_scout_fleet = f.ships.iter().all(|(&did, &cnt)| {
                    cnt == 0
                        || didx
                            .get(did)
                            .is_some_and(|c| c.design.hull == HullId::Scout && !c.stats.is_armed())
                });
                if last_wp.task == WaypointTask::Colonize
                    || is_unexplored
                    || (is_pure_scout_fleet && last_wp.task == WaypointTask::None)
                {
                    claimed_targets.insert(pid);
                }
            }
        }
    }
    claimed_targets
}

fn find_threatening_minefield<'a>(
    view: &PlayerView,
    tac_ctx: &crate::ai_t4::TacticalContext,
    hostile_mfs: &[&'a Minefield],
) -> Option<&'a Minefield> {
    let mut threat_mf: Option<&Minefield> = None;
    for p in &view.owned_planets {
        if threat_mf.is_some() {
            break;
        }
        tac_ctx
            .mine_grid
            .for_each_within(p.x, p.y, 180.0, |_, _, &mf_idx| {
                if threat_mf.is_none() {
                    if let Some(&mf) = hostile_mfs.get(mf_idx) {
                        if (p.x - mf.x).powi(2) + (p.y - mf.y).powi(2) <= mf.mines as f32 {
                            threat_mf = Some(mf);
                        }
                    }
                }
            });
    }
    if threat_mf.is_some() || hostile_mfs.is_empty() || view.owned_planets.is_empty() {
        return threat_mf;
    }
    // Also clear frontier mine walls blocking corridors within 260 ly of our colonies (for small beam sweepers).
    hostile_mfs
        .iter()
        .copied()
        .filter(|mf| {
            view.owned_planets
                .iter()
                .any(|p| (p.x - mf.x).hypot(p.y - mf.y) <= 260.0)
        })
        .max_by_key(|mf| mf.mines)
}

fn prioritize_owned_fleets<'a>(
    view: &'a PlayerView,
    didx: &DesignIndex<'_>,
    modern_warships: u32,
) -> Vec<(&'a Fleet, FleetClassification)> {
    let emp = &view.empire;
    let mut prioritized: Vec<(&Fleet, FleetClassification)> = view
        .owned_fleets
        .iter()
        .map(|f| (f, classify_fleet_with_index(f, emp, didx, modern_warships)))
        .collect();
    prioritized.sort_by(|(fa, fca), (fb, fcb)| {
        let prio = |role: FleetRole| -> u8 {
            match role {
                FleetRole::CombatWarship => 0,
                FleetRole::Bomber => 1,
                FleetRole::Colonizer => 2,
                FleetRole::Tanker => 3,
                FleetRole::Freighter => 4,
                FleetRole::PureScout => 5,
            }
        };
        prio(fca.role)
            .cmp(&prio(fcb.role))
            .then_with(|| fb.total_ships().cmp(&fa.total_ships()))
            .then_with(|| fa.id.cmp(&fb.id))
    });
    prioritized
}

#[allow(clippy::too_many_arguments)]
fn dispatch_colonizer_fleet(
    f: &Fleet,
    view: &PlayerView,
    profile: &AiProfile,
    colonizable: &[&PlanetReportView],
    no_more_colonization: bool,
    gated_planets: &[crate::ai_t3::GatedPlanet],
    hostile_mfs: &[&Minefield],
    tac_ctx: &crate::ai_t4::TacticalContext,
    claimed_targets: &mut BTreeSet<PlanetId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let enemy_guard_r = if profile.difficulty >= AiDifficulty::Standard {
        60.0
    } else {
        25.0
    };
    let best_target = colonizable
        .iter()
        .filter(|pr| {
            !claimed_targets.contains(&pr.id)
                && !crate::ai_t4::area_has_armed_enemy(tac_ctx, pr.x, pr.y, enemy_guard_r)
        })
        .min_by_key(|pr| {
            let dist = (pr.x - f.x).hypot(pr.y - f.y) as i32;
            let hab_score = pr
                .hab_after_terraform
                .unwrap_or(pr.hab_now.unwrap_or(0))
                .max(pr.hab_now.unwrap_or(0));
            dist - hab_score * 4
        });
    let mut loaded_now = 0u32;
    if f.cargo_colonists < 100
        && !no_more_colonization
        && (profile.difficulty < AiDifficulty::Standard || !fleet_has_radiating(f, emp))
    {
        let free_kt = fleet_cargo_capacity(f, emp).saturating_sub(fleet_used_cargo(f));
        let orbit_own = view
            .owned_planets
            .iter()
            .find(|p| at_same_pos(p.x, p.y, f.x, f.y) && p.population >= 3_500);
        if let Some(p) = orbit_own {
            let take = 2_500u32
                .min(free_kt * 100)
                .min(p.population.saturating_sub(1_000));
            if take >= 100 {
                loaded_now = take;
                orders.fleet_ops.push(FleetOp::TransferCargo {
                    fleet_id: f.id,
                    planet_id: p.id,
                    ironium: 0,
                    boranium: 0,
                    germanium: 0,
                    colonists: take as i32,
                });
                *micro_left = micro_left.saturating_sub(1);
            } else {
                return;
            }
        } else if let Some(src_p) = (emp.race.prt == sim_core::state::Prt::Ar
            && !fleet_has_ramscoop(f, emp))
        .then(|| {
            view.owned_planets
                .iter()
                .filter(|p| p.population >= 3_500 && ai_t1::planet_can_refuel(p, emp))
                .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
        })
        .flatten()
        .or_else(|| {
            view.owned_planets
                .iter()
                .filter(|p| p.population >= 3_500)
                .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
        }) {
            let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (src_p.x, src_p.y), 6);
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: src_p.x,
                    y: src_p.y,
                    planet_id: Some(src_p.id),
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::Transport(TransportOrder {
                        colonists: CargoAction::LoadAll,
                        ..Default::default()
                    }),
                }],
            );
            *micro_left = micro_left.saturating_sub(1);
            return;
        }
    } else if f.cargo_colonists < 100 {
        return;
    }
    if !fleet_has_ramscoop(f, emp) && f.fuel * 5 < fleet_fuel_capacity(f, emp) {
        if let Some(sb_p) = view
            .owned_planets
            .iter()
            .filter(|p| ai_t1::planet_can_refuel(p, emp))
            .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
        {
            if (sb_p.x - f.x).hypot(sb_p.y - f.y) >= 0.5 {
                let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (sb_p.x, sb_p.y), 6);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: sb_p.x,
                        y: sb_p.y,
                        planet_id: Some(sb_p.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::None,
                    }],
                );
                *micro_left = micro_left.saturating_sub(1);
                return;
            }
        }
    }
    if let Some(best) = best_target {
        let mut f_loaded = f.clone();
        f_loaded.cargo_colonists = f.cargo_colonists.saturating_add(loaded_now);
        let desired_w = ai_t1::fleet_ideal_warp(&f_loaded, emp).min(8);
        let w = ai_t1::safe_fuel_warp_t1(&f_loaded, emp, hostile_mfs, (best.x, best.y), desired_w);
        if profile.difficulty >= AiDifficulty::Standard
            && !fleet_has_ramscoop(&f_loaded, emp)
            && w <= 2
            && !view
                .owned_planets
                .iter()
                .any(|p| ai_t1::planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y))
        {
            if let Some(sb_p) = view
                .owned_planets
                .iter()
                .filter(|p| ai_t1::planet_can_refuel(p, emp))
                .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
            {
                let safe_w_to_sb =
                    ai_t1::safe_fuel_warp_t1(&f_loaded, emp, hostile_mfs, (sb_p.x, sb_p.y), 6);
                if safe_w_to_sb >= 2 {
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: sb_p.x,
                            y: sb_p.y,
                            planet_id: Some(sb_p.id),
                            target_fleet_id: None,
                            warp: safe_w_to_sb,
                            task: WaypointTask::None,
                        }],
                    );
                    *micro_left = micro_left.saturating_sub(1);
                }
            }
            return;
        }
        claimed_targets.insert(best.id);
        let mut wps = Vec::new();
        if let Some(gwp) =
            crate::ai_t3::try_stargate_shortcut_t3(f, emp, (best.x, best.y), gated_planets)
        {
            wps.push(gwp);
        }
        wps.push(Waypoint {
            x: best.x,
            y: best.y,
            planet_id: Some(best.id),
            target_fleet_id: None,
            warp: w,
            task: WaypointTask::Colonize,
        });
        orders.fleet_waypoints.insert(f.id, wps);
        *micro_left = micro_left.saturating_sub(1);
    } else if profile.difficulty >= AiDifficulty::Standard
        && no_more_colonization
        && f.cargo_colonists > 0
        && loaded_now == 0
    {
        if let Some(own_here) = view
            .owned_planets
            .iter()
            .find(|p| at_same_pos(p.x, p.y, f.x, f.y))
        {
            orders.fleet_ops.push(FleetOp::TransferCargo {
                fleet_id: f.id,
                planet_id: own_here.id,
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: -(f.cargo_colonists as i32),
            });
            *micro_left = micro_left.saturating_sub(1);
        } else if !crate::ai_common::fleet_is_moving(f) {
            let drop_target = if emp.race.prt == sim_core::state::Prt::Ar {
                view.owned_planets
                    .iter()
                    .filter(|p| ai_t1::planet_has_unlimited_dock(p, emp) || p.starbase.is_some())
                    .min_by_key(|p| {
                        (
                            crate::ai_t4::area_has_armed_enemy(tac_ctx, p.x, p.y, 60.0),
                            !ai_t1::planet_has_unlimited_dock(p, emp),
                            dist_sq_i32(p.x, p.y, f.x, f.y),
                        )
                    })
                    .or_else(|| {
                        view.owned_planets
                            .iter()
                            .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
                    })
            } else {
                view.owned_planets.iter().min_by_key(|p| {
                    (
                        crate::ai_t4::area_has_armed_enemy(tac_ctx, p.x, p.y, 60.0),
                        p.population >= 650_000,
                        dist_sq_i32(p.x, p.y, f.x, f.y),
                    )
                })
            };
            if let Some(dst) = drop_target {
                let desired_w = ai_t1::fleet_ideal_warp(f, emp).min(8);
                let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (dst.x, dst.y), desired_w);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: dst.x,
                        y: dst.y,
                        planet_id: Some(dst.id),
                        target_fleet_id: None,
                        warp: w.max(if fleet_has_ramscoop(f, emp) { 5 } else { 2 }),
                        task: WaypointTask::Transport(TransportOrder {
                            colonists: CargoAction::UnloadAll,
                            ..Default::default()
                        }),
                    }],
                );
                *micro_left = micro_left.saturating_sub(1);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_pure_scout_fleet(
    f: &Fleet,
    fc: FleetClassification,
    at_owned_sb: bool,
    view: &PlayerView,
    profile: &AiProfile,
    hostile_mfs: &[&Minefield],
    tac_ctx: &crate::ai_t4::TacticalContext,
    enemy_worlds_empty: bool,
    scout_ordinal: usize,
    claimed_targets: &mut BTreeSet<PlanetId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
    rng: &mut ChaCha8Rng,
) {
    let emp = &view.empire;
    if profile.difficulty >= AiDifficulty::Standard
        && fleet_free_warp(f, emp) < 4
        && f.fuel <= 8
        && !at_owned_sb
    {
        if let Some(sb_p) = view
            .owned_planets
            .iter()
            .filter(|p| ai_t1::planet_can_refuel(p, emp))
            .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
        {
            let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (sb_p.x, sb_p.y), 6);
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: sb_p.x,
                    y: sb_p.y,
                    planet_id: Some(sb_p.id),
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::None,
                }],
            );
            *micro_left = micro_left.saturating_sub(1);
            return;
        }
    }
    let (hx, hy) = view
        .owned_planets
        .iter()
        .find(|p| p.is_homeworld)
        .or_else(|| view.owned_planets.first())
        .map(|p| (p.x, p.y))
        .unwrap_or((view.width * 0.5, view.height * 0.5));
    let (mx, my) = (view.width - hx, view.height - hy);
    let has_long_recon = f.ships.iter().any(|(&did, &c)| {
        c > 0
            && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                let st = sim_core::rules::compute_design_stats_for_race(d, &emp.tech, &emp.race);
                st.scanner_range >= 40.0 && st.fuel_capacity >= 200
            })
    });
    let frigate_deep_scout = profile.archetype == AiArchetype::FrigateRushCheese
        && enemy_worlds_empty
        && (fc.has_free_warp_scout
            || (has_long_recon && f.fuel >= 180)
            || (f.fuel >= 35 && scout_ordinal % 2 == 1));
    let frontier_scout = frigate_deep_scout
        || (view.width >= 1200.0
            && profile.difficulty >= AiDifficulty::Standard
            && fc.has_free_warp_scout
            && f.id.is_multiple_of(2));
    let chosen_star = if frontier_scout {
        let mut scout_dests: Vec<(f32, f32)> = view
            .planet_reports
            .iter()
            .filter(|pr| claimed_targets.contains(&pr.id))
            .map(|pr| (pr.x, pr.y))
            .collect();
        for of in &view.owned_fleets {
            if of.id == f.id {
                continue;
            }
            let is_scout_fleet = !of.ships.is_empty()
                && of.ships.iter().all(|(&did, &c)| {
                    c == 0
                        || emp
                            .designs
                            .iter()
                            .find(|d| d.id == did)
                            .is_some_and(|d| d.hull == HullId::Scout)
                });
            if !is_scout_fleet {
                continue;
            }
            if let Some(lw) = orders
                .fleet_waypoints
                .get(&of.id)
                .unwrap_or(&of.waypoints)
                .last()
            {
                scout_dests.push((lw.x, lw.y));
            }
        }
        view.planet_reports
            .iter()
            .filter(|pr| {
                pr.intel.as_ref().and_then(|i| i.env).is_none()
                    && !claimed_targets.contains(&pr.id)
                    && !crate::ai_t4::area_has_armed_enemy(tac_ctx, pr.x, pr.y, 25.0)
                    && (!frigate_deep_scout
                        || fc.has_free_warp_scout
                        || (has_long_recon && f.fuel >= 180)
                        || (pr.x - f.x).hypot(pr.y - f.y) <= 320.0)
            })
            .max_by_key(|pr| {
                let d_owned = view
                    .owned_planets
                    .iter()
                    .map(|op| ((pr.x - op.x).hypot(pr.y - op.y)) as i32)
                    .min()
                    .unwrap_or(0);
                let d_fleet = (pr.x - f.x).hypot(pr.y - f.y) as i32;
                if frigate_deep_scout {
                    let d_mirror = (pr.x - mx).hypot(pr.y - my) as i32;
                    let crowd_pen = scout_dests
                        .iter()
                        .filter(|&&(dx, dy)| (pr.x - dx).hypot(pr.y - dy) <= 220.0)
                        .count() as i32
                        * 700;
                    if fc.has_free_warp_scout || (has_long_recon && f.fuel >= 180) {
                        d_owned * 2 - d_mirror * 2 - crowd_pen
                    } else {
                        d_owned - d_mirror * 2 - crowd_pen
                    }
                } else {
                    let crowd_pen = scout_dests
                        .iter()
                        .filter(|&&(dx, dy)| (pr.x - dx).hypot(pr.y - dy) <= 180.0)
                        .count() as i32
                        * 450;
                    d_owned * 2 - d_fleet - crowd_pen + rng.gen_range(0..180)
                }
            })
    } else {
        None
    }
    .or_else(|| {
        view.planet_reports
            .iter()
            .filter(|pr| {
                pr.intel.as_ref().and_then(|i| i.env).is_none()
                    && !claimed_targets.contains(&pr.id)
                    && !crate::ai_t4::area_has_armed_enemy(tac_ctx, pr.x, pr.y, 25.0)
            })
            .min_by_key(|pr| dist_sq_i32(pr.x, pr.y, f.x, f.y) + rng.gen_range(0..400))
    })
    .or_else(|| {
        // Fog-honest Lrt::Nas fix: any planet whose stale intel still says we own it even though
        // it is no longer in `view.owned_planets` was lost/captured — prioritize re-scouting it!
        // For NAS empires, half of scouts push deep into the far/enemy half of the galaxy instead
        // of bouncing around empty planets next to home.
        let nas_deep_recon = emp.race.has_lrt(Lrt::Nas) && f.id.is_multiple_of(2);
        let (cx, cy) = if view.owned_planets.is_empty() {
            (view.width * 0.5, view.height * 0.5)
        } else {
            let n = view.owned_planets.len() as f32;
            (
                view.owned_planets.iter().map(|p| p.x).sum::<f32>() / n,
                view.owned_planets.iter().map(|p| p.y).sum::<f32>() / n,
            )
        };
        view.planet_reports
            .iter()
            .filter(|pr| {
                let is_owned_now = view.owned_planets.iter().any(|op| op.id == pr.id);
                let lost_own =
                    !is_owned_now && pr.intel.as_ref().and_then(|i| i.owner) == Some(emp.id);
                let stale_non_owned = !is_owned_now
                    && !pr.in_scanner_range
                    && pr
                        .intel
                        .as_ref()
                        .map(|i| i.last_seen_year + 8 <= view.year)
                        .unwrap_or(true);
                (lost_own || stale_non_owned) && !claimed_targets.contains(&pr.id)
            })
            .min_by_key(|pr| {
                let is_owned_now = view.owned_planets.iter().any(|op| op.id == pr.id);
                let lost_own =
                    !is_owned_now && pr.intel.as_ref().and_then(|i| i.owner) == Some(emp.id);
                let seen = pr.intel.as_ref().map(|i| i.last_seen_year).unwrap_or(0);
                let d_self = (pr.x - f.x).hypot(pr.y - f.y) as i32;
                let deep_key = if nas_deep_recon {
                    let d_home = (pr.x - cx).hypot(pr.y - cy) as i32;
                    d_self - d_home * 2
                } else {
                    d_self
                };
                (!lost_own, seen / 6, deep_key)
            })
    });
    if let Some(next_star) = chosen_star {
        claimed_targets.insert(next_star.id);
        let mut desired_w =
            if fc.has_free_warp_scout && fleet_free_warp(f, emp) >= 6 && f.fuel >= 40 {
                ai_t1::fleet_ideal_warp(f, emp).max(7)
            } else if fc.has_free_warp_scout {
                ai_t1::fleet_ideal_warp(f, emp)
            } else {
                ai_t1::fleet_ideal_warp(f, emp).min(8)
            };
        if profile.difficulty >= AiDifficulty::Standard
            && fc.has_free_warp_scout
            && !fleet_has_ramscoop(f, emp)
        {
            let dist = (next_star.x - f.x).hypot(next_star.y - f.y);
            let burn = sim_core::turn::fleet_leg_fuel(f, emp, desired_w, dist);
            if f.fuel < burn.saturating_add(15) {
                desired_w = fleet_free_warp(f, emp).max(4);
            }
        }
        let w =
            ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (next_star.x, next_star.y), desired_w);
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: next_star.x,
                y: next_star.y,
                planet_id: Some(next_star.id),
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::None,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_combat_or_bomber_fleet(
    f: &Fleet,
    fc: FleetClassification,
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    enemy_worlds: &[&PlanetReportView],
    gated_planets: &[crate::ai_t3::GatedPlanet],
    hostile_mfs: &[&Minefield],
    threat_mf: Option<&Minefield>,
    tac_ctx: &crate::ai_t4::TacticalContext,
    modern_warships: u32,
    mf_sweepers_assigned: &mut usize,
    claimed_targets: &mut BTreeSet<PlanetId>,
    merged_away: &mut BTreeSet<FleetId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let at_enemy_orbit = enemy_worlds
        .iter()
        .any(|pr| at_same_pos(pr.x, pr.y, f.x, f.y))
        || crate::ai_t4::area_has_armed_enemy(tac_ctx, f.x, f.y, 1.0);
    let near_enemy_with_fuel = f.fuel >= 40
        && enemy_worlds
            .iter()
            .any(|ew| (ew.x - f.x).hypot(ew.y - f.y) <= 100.0);
    let low_combat_fuel = !fc.has_free_warp_scout
        && !sim_core::turn::fleet_has_ramscoop(f, emp)
        && !at_enemy_orbit
        && ((profile.difficulty >= AiDifficulty::Standard && !fc.is_pure_scout && f.fuel <= 12)
            || (!near_enemy_with_fuel
                && ((view.width >= 1200.0
                    && !fc.is_pure_scout
                    && f.fuel * 3 < fleet_fuel_capacity(f, emp))
                    || f.fuel * 4 < fleet_fuel_capacity(f, emp))));
    let needs_repair_retreat = profile.difficulty == AiDifficulty::Expert
        && fc.role == FleetRole::CombatWarship
        && if emp.race.prt == sim_core::state::Prt::Ar {
            (fc.armor_damage_pct >= 42 && !at_enemy_orbit)
                || (fc.armor_damage_pct >= 50 && at_enemy_orbit)
        } else {
            fc.armor_damage_pct >= 50 && !at_enemy_orbit
        };

    let bombard_target = if fc.has_bombs {
        enemy_worlds.iter().copied().find(|pr| {
            at_same_pos(pr.x, pr.y, f.x, f.y)
                && (fc.is_armed || pr.intel.as_ref().is_none_or(|i| !i.has_starbase))
        })
    } else {
        None
    };

    if let Some(target_pr) = bombard_target {
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: target_pr.x,
                y: target_pr.y,
                planet_id: Some(target_pr.id),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::Bombard,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    } else if needs_repair_retreat || low_combat_fuel {
        if let Some((sb_id, sb_x, sb_y)) =
            nearest_friendly_starbase(view, f, !needs_repair_retreat)
        {
            if (sb_x - f.x).hypot(sb_y - f.y) >= 0.5 {
                let desired_w = if needs_repair_retreat {
                    ai_t1::fleet_ideal_warp(f, emp)
                } else {
                    6
                };
                let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (sb_x, sb_y), desired_w);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: sb_x,
                        y: sb_y,
                        planet_id: Some(sb_id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::None,
                    }],
                );
                if emp.race.prt == sim_core::state::Prt::Ar
                    && needs_repair_retreat
                    && at_enemy_orbit
                {
                    orders.fleet_battle_plans.insert(
                        f.id,
                        BattlePlan {
                            primary: TargetPriority::ArmedShips,
                            secondary: TargetPriority::Any,
                            tactic: sim_core::state::BattleTactic::Disengage,
                            disengage_round: 6,
                            allow_mine_sweep: true,
                        },
                    );
                }
                *micro_left = micro_left.saturating_sub(1);
            }
        }
    } else if let Some(mf) = threat_mf.filter(|_| {
        fc.has_beam_weapon
            && !fc.has_bombs
            && *mf_sweepers_assigned < 1
            && (f.total_ships() <= 24 || modern_warships <= 24 || enemy_worlds.is_empty())
    }) {
        let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (mf.x, mf.y), 6);
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: mf.x,
                y: mf.y,
                planet_id: None,
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::None,
            }],
        );
        orders
            .fleet_battle_plans
            .insert(f.id, BattlePlan::default());
        *mf_sweepers_assigned += 1;
        *micro_left = micro_left.saturating_sub(1);
    } else if (fc.is_armed || fc.has_bombs)
        && crate::ai_t4::dispatch_combat_fleet_t4_with_index(
            f,
            view,
            profile,
            didx,
            &crate::ai_t4::CombatDispatchArgs {
                is_armed: fc.is_armed,
                has_bombs: fc.has_bombs,
                enemy_worlds,
                gated_planets,
                hostile_mfs,
            },
            tac_ctx,
            merged_away,
            orders,
        )
    {
        *micro_left = micro_left.saturating_sub(1);
    } else if fc.is_armed
        && !fc.has_bombs
        && enemy_worlds.is_empty()
        && f.total_ships() < profile.min_warship_stack_size
        && !crate::ai_t4::area_has_armed_enemy(tac_ctx, f.x, f.y, 1.0)
    {
        let rally_p = view
            .owned_planets
            .iter()
            .filter(|p| ai_t1::planet_can_refuel(p, emp))
            .max_by_key(|p| {
                let stationed: u32 = view
                    .owned_fleets
                    .iter()
                    .filter(|of| of.id != f.id && at_same_pos(of.x, of.y, p.x, p.y))
                    .map(|of| of.total_ships())
                    .sum();
                (stationed, p.factories, p.population)
            });
        if let Some(rp) = rally_p {
            let hold_for_non_gated_batch = gated_planets.is_empty()
                && f.total_ships() < 3
                && !ai_t1::early_rush_alarm_radius(view, 180.0)
                && !crate::ai_t4::area_has_armed_enemy(tac_ctx, f.x, f.y, 140.0)
                && view.owned_planets.iter().any(|op| {
                    op.starbase.is_some()
                        && at_same_pos(op.x, op.y, f.x, f.y)
                        && op.surface.ironium >= 25
                        && op.queue.first().is_some_and(|qi| {
                            (qi.partial_paid.resources > 0
                                || sim_core::rules::planet_gross_resources(op, emp) >= 120)
                                && matches!(qi.kind, QueueItemKind::Ship(did) if didx.get(did).is_some_and(|cd| cd.stats.is_armed() && !cd.is_bomber))
                        })
                });
            if !hold_for_non_gated_batch && (rp.x - f.x).hypot(rp.y - f.y) >= 0.5 {
                let ideal_w = ai_t1::fleet_ideal_warp(f, emp).max(5);
                let w = crate::ai_t4::safe_fuel_warp_spatial(
                    f,
                    emp,
                    hostile_mfs,
                    &tac_ctx.mine_grid,
                    (rp.x, rp.y),
                    ideal_w,
                );
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: rp.x,
                        y: rp.y,
                        planet_id: Some(rp.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::None,
                    }],
                );
                *micro_left = micro_left.saturating_sub(1);
            }
        }
    } else if enemy_worlds.is_empty()
        && (f.total_ships() >= 2 || fc.has_bombs)
        && (fc.is_armed || fc.has_bombs)
    {
        let needs_round_trip = fleet_free_warp(f, emp) < 4;
        let round_trip_ok = |pr: &PlanetReportView| -> Option<(Option<Waypoint>, u8)> {
            let gwp =
                crate::ai_t3::try_stargate_shortcut_t3(f, emp, (pr.x, pr.y), gated_planets);
            let desired_w = ai_t1::fleet_ideal_warp(f, emp);
            let w_out =
                ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, (pr.x, pr.y), desired_w);
            if !needs_round_trip {
                return Some((gwp, w_out));
            }
            if gwp.is_none() && w_out < 4 {
                return None;
            }
            let fuel_out = if gwp.is_some() {
                0
            } else {
                sim_core::turn::fleet_leg_fuel(f, emp, w_out, (pr.x - f.x).hypot(pr.y - f.y))
            };
            let sb_p = view
                .owned_planets
                .iter()
                .filter(|op| ai_t1::planet_can_refuel(op, emp))
                .min_by_key(|op| dist_sq_i32(op.x, op.y, pr.x, pr.y))?;
            let dist_back = (pr.x - sb_p.x).hypot(pr.y - sb_p.y);
            let fuel_budget = f.fuel.saturating_mul(85) / 100;
            let fuel_back_w4 = sim_core::turn::fleet_leg_fuel(f, emp, 4, dist_back);
            let fuel_back_w3 = sim_core::turn::fleet_leg_fuel(f, emp, 3, dist_back);
            if fuel_out.saturating_add(fuel_back_w4) <= fuel_budget
                || fuel_out.saturating_add(fuel_back_w3) <= fuel_budget
            {
                Some((gwp, w_out))
            } else {
                None
            }
        };
        let frigate_hunter_killer = profile.archetype == AiArchetype::FrigateRushCheese
            && fc.is_armed
            && !fc.has_bombs
            && !needs_round_trip;
        let best_explore = if frigate_hunter_killer {
            let (hx, hy) = view
                .owned_planets
                .iter()
                .find(|p| p.is_homeworld)
                .or_else(|| view.owned_planets.first())
                .map(|p| (p.x, p.y))
                .unwrap_or((view.width * 0.5, view.height * 0.5));
            let (mx, my) = (view.width - hx, view.height - hy);
            let mut claimed_xy: Vec<(f32, f32)> = view
                .planet_reports
                .iter()
                .filter(|pr| claimed_targets.contains(&pr.id))
                .map(|pr| (pr.x, pr.y))
                .collect();
            for of in &view.owned_fleets {
                if of.id == f.id || merged_away.contains(&of.id) {
                    continue;
                }
                let is_armed_of = of.ships.iter().any(|(&did, &c)| {
                    c > 0
                        && didx
                            .get(did)
                            .is_some_and(|cd| cd.stats.is_armed() && cd.stats.mine_layers.is_empty())
                });
                if !is_armed_of {
                    continue;
                }
                if let Some(lw) = orders
                    .fleet_waypoints
                    .get(&of.id)
                    .unwrap_or(&of.waypoints)
                    .last()
                {
                    claimed_xy.push((lw.x, lw.y));
                }
            }
            view.planet_reports
                .iter()
                .filter(|pr| {
                    let is_owned_now = view.owned_planets.iter().any(|op| op.id == pr.id);
                    let lost_own =
                        !is_owned_now && pr.intel.as_ref().and_then(|i| i.owner) == Some(emp.id);
                    (!is_owned_now && (!pr.in_scanner_range || lost_own))
                        && !claimed_targets.contains(&pr.id)
                })
                .filter_map(|pr| {
                    let plan = round_trip_ok(pr)?;
                    let is_owned_now = view.owned_planets.iter().any(|op| op.id == pr.id);
                    let lost_own =
                        !is_owned_now && pr.intel.as_ref().and_then(|i| i.owner) == Some(emp.id);
                    let seen = pr.intel.as_ref().map(|i| i.last_seen_year).unwrap_or(0);
                    let d_owned = view
                        .owned_planets
                        .iter()
                        .map(|op| (pr.x - op.x).hypot(pr.y - op.y) as i32)
                        .min()
                        .unwrap_or(0);
                    let d_mirror = (pr.x - mx).hypot(pr.y - my) as i32;
                    let d_fleet = (pr.x - f.x).hypot(pr.y - f.y) as i32;
                    let near_claimed_pen = if claimed_xy
                        .iter()
                        .any(|&(cx, cy)| (pr.x - cx).hypot(pr.y - cy) <= 220.0)
                    {
                        700
                    } else {
                        0
                    };
                    Some((
                        (
                            lost_own,
                            -(seen as i32 / 10),
                            d_owned * 2 - d_mirror * 2 - d_fleet / 3 - near_claimed_pen,
                        ),
                        pr,
                        plan,
                    ))
                })
                .max_by_key(|(k, _, _)| *k)
                .map(|(_, pr, plan)| (pr, plan))
        } else {
            view.planet_reports
                .iter()
                .filter(|pr| {
                    let is_owned_now = view.owned_planets.iter().any(|op| op.id == pr.id);
                    let lost_own =
                        !is_owned_now && pr.intel.as_ref().and_then(|i| i.owner) == Some(emp.id);
                    (!is_owned_now && (!pr.in_scanner_range || lost_own))
                        && !claimed_targets.contains(&pr.id)
                })
                .filter_map(|pr| {
                    let plan = round_trip_ok(pr)?;
                    let is_owned_now = view.owned_planets.iter().any(|op| op.id == pr.id);
                    let lost_own =
                        !is_owned_now && pr.intel.as_ref().and_then(|i| i.owner) == Some(emp.id);
                    let seen = pr.intel.as_ref().map(|i| i.last_seen_year).unwrap_or(0);
                    let d = ((pr.x - f.x).powi(2) + (pr.y - f.y).powi(2)) as u32;
                    Some(((!lost_own, seen, d), pr, plan))
                })
                .min_by_key(|(k, _, _)| *k)
                .map(|(_, pr, plan)| (pr, plan))
        };
        if let Some((target, (gwp_opt, w))) = best_explore {
            claimed_targets.insert(target.id);
            let wps = if frigate_hunter_killer && fleet_free_warp(f, emp) >= 6 {
                crate::ai_t4::append_ramscoop_overdrive_leg(
                    f,
                    emp,
                    hostile_mfs,
                    &tac_ctx.mine_grid,
                    gated_planets,
                    (target.x, target.y),
                    Some(target.id),
                    WaypointTask::None,
                )
            } else {
                let mut wps = Vec::new();
                if let Some(gwp) = gwp_opt {
                    wps.push(gwp);
                }
                wps.push(Waypoint {
                    x: target.x,
                    y: target.y,
                    planet_id: Some(target.id),
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::None,
                });
                wps
            };
            orders.fleet_waypoints.insert(f.id, wps);
            let bp = BattlePlan {
                primary: TargetPriority::ArmedShips,
                secondary: TargetPriority::Any,
                tactic: crate::ai_t4::choose_fleet_battle_tactic_for_view(f, view, didx),
                disengage_round: 4,
                allow_mine_sweep: true,
            };
            orders.fleet_battle_plans.insert(f.id, bp);
            *micro_left = micro_left.saturating_sub(1);
        } else if needs_round_trip {
            let at_owned_sb = view
                .owned_planets
                .iter()
                .any(|p| ai_t1::planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y));
            if !at_owned_sb {
                if let Some((sb_id, sb_x, sb_y)) = nearest_friendly_starbase(view, f, true) {
                    if (sb_x - f.x).hypot(sb_y - f.y) >= 0.5 {
                        let desired_w = ai_t1::fleet_ideal_warp(f, emp).max(4);
                        let w = ai_t1::safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (sb_x, sb_y),
                            desired_w,
                        );
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![Waypoint {
                                x: sb_x,
                                y: sb_y,
                                planet_id: Some(sb_id),
                                target_fleet_id: None,
                                warp: w,
                                task: WaypointTask::None,
                            }],
                        );
                        *micro_left = micro_left.saturating_sub(1);
                    }
                }
            }
        }
    }
}

fn plan_turn_modern(view: &PlayerView, profile: &AiProfile, rng: &mut ChaCha8Rng) -> EmpireOrders {
    let mut orders = EmpireOrders::default();
    let emp = &view.empire;
    let didx = DesignIndex::new(emp);
    let report_by_id: BTreeMap<PlanetId, &PlanetReportView> =
        view.planet_reports.iter().map(|r| (r.id, r)).collect();
    let mut micro_left =
        ai_t1::micro_budget_for_state(profile, view.year, view.owned_planets.len());

    // 1. T1/T2 Eco-boom + PRT/LRT weighted research
    ai_t1::plan_research_t1(view, profile, &report_by_id, &mut orders);

    // 2. T2 Multi-Era Ship, Starbase & Counter Blueprinting (including P1/P5/P6)
    crate::ai_t2::ensure_modern_designs_for_view_t2(view, profile, &mut orders.new_designs);

    let warship_design_id = didx.best_warship_id_for_emp(emp);
    let bomber_design_id = didx.best_bomber_id();

    // 3. T1 Auto* Colony Queues + MineralAlchemy + Dynamic Ship Scaling
    crate::ai_yards::plan_yard_queues(
        view,
        profile,
        &didx,
        &report_by_id,
        warship_design_id,
        bomber_design_id,
        &mut orders,
        &mut micro_left,
    );

    // 3b-3c. Proactive ship design retirement & unused ship/starbase design pruning.
    let retiring_designs =
        compute_retiring_ship_designs(view, profile, &didx, warship_design_id, bomber_design_id);
    prune_unused_ship_designs(
        view,
        profile,
        &didx,
        &retiring_designs,
        warship_design_id,
        bomber_design_id,
        &mut orders,
    );
    prune_unused_starbase_designs(view, &didx, &mut orders);

    // 4. T1 Human-Like Fleet Consolidation (preserve minimum merge budget on Standard+ empires)
    let mut merge_budget = if profile.difficulty >= AiDifficulty::Standard {
        micro_left.max(6)
    } else {
        micro_left
    };
    let start_merge_budget = merge_budget;
    let mut merged_away = ai_t1::consolidate_idle_fleets_t1_with_index(
        view,
        profile,
        &didx,
        &mut orders,
        &mut merge_budget,
    );
    let merge_spent = start_merge_budget.saturating_sub(merge_budget);
    micro_left = micro_left.saturating_sub(merge_spent);

    // 5. Expansion, Breeder/Freight Logistics, Scouting & Combat Dispatch
    let mut claimed_targets =
        collect_claimed_targets(view, profile, &didx, &report_by_id, &merged_away);
    let colonizable: Vec<_> = view
        .planet_reports
        .iter()
        .filter(|pr| ai_t1::is_colonizable_candidate_for_year(emp, pr, profile, view.year))
        .collect();
    let enemy_worlds: Vec<_> = view
        .planet_reports
        .iter()
        .filter(|pr| {
            pr.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| is_hostile_empire(view, o))
        })
        .collect();
    let hostile_mfs: Vec<&Minefield> = if profile.difficulty <= AiDifficulty::Easy {
        Vec::new()
    } else {
        view.visible_minefields
            .iter()
            .filter(|mf| is_hostile_empire(view, mf.owner) && mf.mines > 0)
            .collect()
    };

    // 4.5 T3 All-10-PRT Signature Playbooks & Stargate Grid & T4 Tactical Context
    if emp.race.prt == sim_core::state::Prt::Ar {
        crate::ar_vcr::reset_turn_vcr_engage_budget();
    }
    let tac_ctx = crate::ai_t4::build_tactical_context(view, &hostile_mfs);
    let threat_mf = find_threatening_minefield(view, &tac_ctx, &hostile_mfs);
    crate::ai_t4::apply_cheese_orders_t4(
        view,
        profile,
        &enemy_worlds,
        &mut orders,
        &mut micro_left,
    );
    if !orders.delete_designs.is_empty() {
        let queued_designs: BTreeSet<DesignId> = orders
            .planet_queues
            .values()
            .flatten()
            .filter_map(|qi| match qi.kind {
                QueueItemKind::Ship(did) | QueueItemKind::Starbase(did) => Some(did),
                _ => None,
            })
            .collect();
        if !queued_designs.is_empty() {
            orders.delete_designs.retain(|id| !queued_designs.contains(id));
        }
    }
    let specialist_handled = crate::ai_t3::plan_prt_signatures_t3_with_index(
        view,
        &didx,
        &report_by_id,
        &enemy_worlds,
        &hostile_mfs,
        &mut claimed_targets,
        &mut orders,
        &mut micro_left,
    );
    let gated_planets = crate::ai_t3::collect_gated_planets(view);
    let surveyed_pct = view
        .planet_reports
        .iter()
        .filter(|pr| pr.intel.as_ref().and_then(|i| i.env).is_some())
        .count() as f32
        / view.planet_reports.len().max(1) as f32;
    let fleet_inv = ai_t1::count_fleet_inventory_with_index(view, &didx);
    let modern_warships = fleet_inv.warships;
    let total_freighters = fleet_inv.freighters;
    let mut kept_scouts = 0u32;
    let mut kept_ar_colonizers = 0u32;

    // Hoist per-turn design flags outside the fleet loop.
    let ship_design_pressure = didx.ship_design_count() >= 19;
    let has_lr_scout_design = didx
        .iter()
        .any(|c| c.design.hull == HullId::Scout && !c.stats.is_armed() && c.is_free_warp_scout());
    let has_heavy_freighter_design = didx.iter().any(|c| {
        matches!(
            c.design.hull,
            HullId::LargeFreighter | HullId::SuperFreighter
        ) && c.is_freighter
            && c.stats.cargo_capacity >= 200
    });
    let has_ram_freighter_design = didx
        .iter()
        .any(|c| c.is_freighter && c.stats.is_ramscoop && !c.stats.is_radiating);
    let has_ram_colonizer_design = didx
        .iter()
        .any(|c| c.stats.can_colonize && c.stats.is_ramscoop && !c.stats.is_radiating);
    let has_heavy_bomber_design = didx
        .iter()
        .any(|c| matches!(c.design.hull, HullId::B17Bomber | HullId::StealthBomber) && c.is_bomber);
    let best_war_req = warship_design_id
        .and_then(|id| didx.get(id))
        .map(|c| c.hull_spec.req_construction)
        .unwrap_or(0);

    // Count fleets already sweeping or en route to `threat_mf` so at most 1 beam sweeper is assigned.
    let prioritized_fleets = prioritize_owned_fleets(view, &didx, modern_warships);
    let mut mf_sweepers_assigned: usize = if let Some(mf) = threat_mf {
        prioritized_fleets
            .iter()
            .filter(|(f, fc)| {
                !merged_away.contains(&f.id)
                    && fc.has_beam_weapon
                    && (f.waypoints.last().is_some_and(|w| {
                        w.planet_id.is_none()
                            && w.target_fleet_id.is_none()
                            && (w.x - mf.x).hypot(w.y - mf.y) <= 10.0
                    }) || (f.x - mf.x).hypot(f.y - mf.y) <= 10.0)
            })
            .count()
    } else {
        0
    };

    for (f, fc) in prioritized_fleets {
        if merged_away.contains(&f.id)
            || specialist_handled.contains(&f.id)
            || orders.fleet_waypoints.contains_key(&f.id)
            || micro_left == 0
        {
            continue;
        }
        let at_owned_sb = view
            .owned_planets
            .iter()
            .any(|p| ai_t1::planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y));
        let scrap_obsolete_freighter = profile.difficulty == AiDifficulty::Expert
            && fc.role == FleetRole::Freighter
            && (at_owned_sb || ship_design_pressure)
            && f.cargo_colonists == 0
            && f.cargo_minerals.total() == 0
            && has_heavy_freighter_design
            && total_freighters >= if ship_design_pressure { 4 } else { 8 }
            && !f.ships.is_empty()
            && f.ships.iter().all(|(&did, &cnt)| {
                cnt == 0
                    || emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                        matches!(d.hull, HullId::SmallFreighter | HullId::MediumFreighter)
                    })
            });
        // A bomber wing in flight or over its target finishes the job; only idle ones are recycled.
        let bomber_on_campaign = profile.sustained_bombing
            && fc.has_bombs
            && (fleet_is_moving(f)
                || f.waypoints.iter().any(|w| w.task == WaypointTask::Bombard));
        let scrap_obsolete_bomber = profile.difficulty == AiDifficulty::Expert
            && ship_design_pressure
            && !bomber_on_campaign
            && has_heavy_bomber_design
            && fc.role == FleetRole::Bomber
            && !f.ships.is_empty()
            && f.ships.iter().all(|(&did, &cnt)| {
                cnt == 0
                    || emp
                        .designs
                        .iter()
                        .find(|d| d.id == did)
                        .is_some_and(|d| d.hull == HullId::Bomber)
            });
        // Under 16-slot design pressure on Expert, scrap obsolete Destroyer/Frigate detachments once Cruiser+ fleet is active
        // so AR (and miner-heavy empires) always keep free ship design slots for late-game Cruisers & Battleships.
        let scrap_slot_pressure_warship = profile.difficulty == AiDifficulty::Expert
            && ship_design_pressure
            && best_war_req >= 9
            && modern_warships >= 12
            && fc.role == FleetRole::CombatWarship
            && !fc.has_bombs
            && f.total_ships() <= 8
            && !f.ships.is_empty()
            && f.ships.iter().all(|(&did, &cnt)| {
                cnt == 0
                    || didx
                        .get(did)
                        .is_some_and(|c| c.hull_spec.req_construction < 9 && c.stats.is_armed())
            });
        let already_scrapping = f
            .waypoints
            .first()
            .is_some_and(|w| w.task == WaypointTask::Scrap);
        let scrap_retired_design = !retiring_designs.is_empty()
            && !already_scrapping
            && !bomber_on_campaign
            && f.cargo_colonists == 0
            && f.cargo_minerals.total() == 0
            && !f.ships.is_empty()
            && f.ships
                .iter()
                .all(|(&did, &cnt)| cnt == 0 || retiring_designs.contains(&did));
        let scrap_dry_nonram_utility = profile.difficulty >= AiDifficulty::Standard
            && !already_scrapping
            && !fleet_has_ramscoop(f, emp)
            && match fc.role {
                FleetRole::Freighter => {
                    f.cargo_colonists == 0
                        && f.cargo_minerals.total() == 0
                        && has_ram_freighter_design
                        && f.fuel <= 5
                        && total_freighters >= 4
                }
                FleetRole::Colonizer => {
                    f.fuel <= 5
                        && (colonizable.is_empty()
                            || (has_ram_colonizer_design
                                && (f.cargo_colonists == 0
                                    || (f.fuel == 0
                                        && f.waypoints.first().is_some_and(|w| {
                                            (w.x - f.x).hypot(w.y - f.y) > 20.0
                                        })))))
                }
                _ => false,
            };
        let moving_slot_pressure_scrap = (profile.difficulty == AiDifficulty::Expert
            && ship_design_pressure
            && !already_scrapping
            && (scrap_obsolete_freighter
                || scrap_obsolete_bomber
                || scrap_slot_pressure_warship
                || (fc.role == FleetRole::PureScout
                    && fc.is_pure_scout
                    && !fc.has_free_warp_scout
                    && has_lr_scout_design)))
            || scrap_retired_design;
        let moving_dry_crawler_scrap = scrap_dry_nonram_utility
            && (f.fuel == 0 || (f.fuel <= 5 && f.waypoints.first().is_some_and(|w| w.warp <= 2)));
        let scrap_surplus_ar_colonizer = profile.difficulty >= AiDifficulty::Standard
            && !already_scrapping
            && fc.role == FleetRole::Colonizer
            && colonizable.is_empty()
            && ((emp.race.prt == sim_core::state::Prt::Ar
                && surveyed_pct >= 0.92
                && view.year >= 2450)
                || (surveyed_pct >= 0.98 && view.year >= 2475))
            && f.cargo_colonists == 0
            && f.cargo_minerals.total() == 0
            && {
                let keep_limit = if surveyed_pct < 1.0 { 1 } else { 0 };
                if kept_ar_colonizers < keep_limit {
                    kept_ar_colonizers += f.total_ships();
                    false
                } else {
                    true
                }
            };

        // Clear stale Bombard waypoints targeting unowned/own/zero-pop planets, OR an enemy
        // starbased planet when this fleet is an unarmed bomber without active siege support.
        let armed_fleet_targets_planet =
            |pid: PlanetId, fwps: &std::collections::BTreeMap<FleetId, Vec<Waypoint>>| -> bool {
                view.owned_fleets.iter().any(|of| {
                    of.id != f.id
                        && of.ships.iter().any(|(&did, &cnt)| {
                            cnt > 0
                                && didx.get(did).is_some_and(|cd| {
                                    cd.stats.is_armed() && cd.stats.mine_layers.is_empty()
                                })
                        })
                        && fwps
                            .get(&of.id)
                            .unwrap_or(&of.waypoints)
                            .last()
                            .and_then(|w| w.planet_id)
                            == Some(pid)
                })
            };
        let stale_bombard = fc.has_bombs
            && f.waypoints.iter().any(|w| {
                w.task == WaypointTask::Bombard
                    && w.planet_id.is_none_or(|pid| {
                        view.owned_planets.iter().any(|op| op.id == pid)
                            || report_by_id
                                .get(&pid)
                                .and_then(|pr| pr.intel.as_ref())
                                .is_some_and(|i| {
                                    i.owner.is_none()
                                        || i.owner.is_some_and(|o| is_ally_empire(view, o))
                                        || i.estimated_pop == Some(0)
                                        || (!fc.is_armed
                                            && i.has_starbase
                                            && ((w.x - f.x).abs() < 0.5 && (w.y - f.y).abs() < 0.5
                                                || !armed_fleet_targets_planet(
                                                    pid,
                                                    &orders.fleet_waypoints,
                                                )))
                                })
                    })
            });
        if stale_bombard {
            orders.fleet_waypoints.insert(f.id, Vec::new());
        }

        let is_moving = fleet_is_moving(f) && !stale_bombard;
        if is_moving && !moving_slot_pressure_scrap && !moving_dry_crawler_scrap {
            let stale_colonize = profile.difficulty >= AiDifficulty::Standard
                && f.waypoints.last().is_some_and(|w| {
                    w.task == WaypointTask::Colonize
                        && (f.cargo_colonists < 100
                            || w.planet_id.is_some_and(|pid| {
                                report_by_id
                                    .get(&pid)
                                    .and_then(|pr| pr.intel.as_ref())
                                    .and_then(|i| i.owner)
                                    .is_some()
                            }))
                });
            let pen_scout_done = profile.difficulty >= AiDifficulty::Standard
                && fc.role == FleetRole::PureScout
                && f.waypoints.len() == 1
                && f.waypoints.first().is_some_and(|w| {
                    w.task == WaypointTask::None
                        && w.planet_id.is_some_and(|pid| {
                            report_by_id
                                .get(&pid)
                                .and_then(|pr| pr.intel.as_ref())
                                .and_then(|i| i.env)
                                .is_some()
                        })
                })
                && f.ships.iter().any(|(&did, &cnt)| {
                    cnt > 0
                        && didx
                            .get(did)
                            .is_some_and(|c| c.stats.pen_scanner_range > 0.0)
                });
            let stale_combat_target = profile.difficulty >= AiDifficulty::Standard
                && (fc.is_armed || fc.has_bombs)
                && !enemy_worlds.is_empty()
                && f.waypoints.last().is_some_and(|w| {
                    w.planet_id.is_some_and(|pid| {
                        !view.owned_planets.iter().any(|op| op.id == pid)
                            && report_by_id.get(&pid).is_some_and(|pr| match w.task {
                                WaypointTask::Bombard => pr.intel.as_ref().is_some_and(|i| {
                                    i.owner.is_none()
                                        || i.owner.is_some_and(|o| is_ally_empire(view, o))
                                        || (!fc.is_armed
                                            && i.has_starbase
                                            && !armed_fleet_targets_planet(
                                                pid,
                                                &orders.fleet_waypoints,
                                            ))
                                }),
                                WaypointTask::None => {
                                    pr.intel.as_ref().and_then(|i| i.owner).is_none()
                                }
                                _ => false,
                            })
                    })
                });
            let frigate_opportunistic_prey = profile.archetype == AiArchetype::FrigateRushCheese
                && fc.is_armed
                && !fc.has_bombs
                && f.total_ships() >= profile.min_warship_stack_size
                && (fleet_has_ramscoop(f, emp) || f.fuel >= 40)
                && f.waypoints.iter().all(|w| w.target_fleet_id.is_none())
                && !f.waypoints.last().is_some_and(|w| {
                    w.planet_id.is_some_and(|pid| {
                        report_by_id.get(&pid).is_some_and(|pr| {
                            pr.intel
                                .as_ref()
                                .and_then(|i| i.owner)
                                .is_some_and(|o| is_hostile_empire(view, o))
                                && (pr.x - f.x).hypot(pr.y - f.y) <= 45.0
                        })
                    })
                })
                && {
                    let own_pwr = crate::ai_t4::estimate_owned_fleet_power_with_index(f, &didx);
                    view.scanned_fleets.iter().any(|sf| {
                        is_hostile_empire(view, sf.owner)
                            && sf.total_ships > 0
                            && (sf.x - f.x).hypot(sf.y - f.y) <= 85.0
                            && (f.total_ships() >= 16
                                || !enemy_worlds.iter().any(|ew| {
                                    ew.intel.as_ref().is_some_and(|i| i.has_starbase)
                                        && (ew.x - sf.x).hypot(ew.y - sf.y) <= 8.0
                                }))
                            && !view.owned_fleets.iter().any(|of| {
                                of.id != f.id
                                    && !merged_away.contains(&of.id)
                                    && orders
                                        .fleet_waypoints
                                        .get(&of.id)
                                        .unwrap_or(&of.waypoints)
                                        .iter()
                                        .any(|w| w.target_fleet_id == Some(sf.id))
                            })
                            && {
                                let sf_pwr = crate::ai_t4::estimate_scanned_fleet_power(sf, emp);
                                own_pwr >= sf_pwr.saturating_mul(11) / 10
                            }
                    })
                };
            let orphaned_intercept = profile.difficulty >= AiDifficulty::Standard
                && (fc.is_armed || fc.has_bombs)
                && f.waypoints.len() == 1
                && f.waypoints.first().is_some_and(|w| {
                    w.planet_id.is_none()
                        && w.target_fleet_id.is_none()
                        && w.task == WaypointTask::None
                });
            let stale_ally_intercept = (fc.is_armed || fc.has_bombs)
                && f.waypoints.iter().any(|w| {
                    w.target_fleet_id.is_some_and(|tid| {
                        view.scanned_fleets
                            .iter()
                            .any(|sf| sf.id == tid && is_ally_empire(view, sf.owner))
                    })
                });
            let stale_ally_invasion = fc.role == FleetRole::Freighter
                && f.cargo_colonists > 0
                && f.waypoints.last().is_some_and(|w| {
                    (matches!(w.task, WaypointTask::UnloadAll)
                        || matches!(
                            &w.task,
                            WaypointTask::Transport(t)
                                if matches!(t.colonists, CargoAction::UnloadAll)
                        ))
                        && w.planet_id.is_some_and(|pid| {
                            report_by_id
                                .get(&pid)
                                .and_then(|pr| pr.intel.as_ref())
                                .and_then(|i| i.owner)
                                .is_some_and(|o| is_teammate_empire(view, o))
                        })
                });
            let empty_unload_freight = profile.difficulty >= AiDifficulty::Standard
                && fc.role == FleetRole::Freighter
                && f.waypoints.len() == 1
                && f.cargo_colonists == 0
                && f.cargo_minerals.total() == 0
                && f.waypoints.first().is_some_and(|w| match &w.task {
                    WaypointTask::UnloadAll => true,
                    WaypointTask::Transport(t) => {
                        matches!(t.ironium, CargoAction::UnloadAll | CargoAction::NoAction)
                            && matches!(t.boranium, CargoAction::UnloadAll | CargoAction::NoAction)
                            && matches!(t.germanium, CargoAction::UnloadAll | CargoAction::NoAction)
                            && matches!(t.colonists, CargoAction::UnloadAll | CargoAction::NoAction)
                    }
                    _ => false,
                });
            let ar_heading_owned = f
                .waypoints
                .last()
                .and_then(|w| w.planet_id)
                .is_some_and(|pid| is_friendly_starbase_planet(view, &report_by_id, pid));
            let ar_damaged_in_transit = emp.race.prt == sim_core::state::Prt::Ar
                && profile.difficulty == AiDifficulty::Expert
                && fc.role == FleetRole::CombatWarship
                && fc.armor_damage_pct >= 42
                && !ar_heading_owned;
            let ar_trap_abort = emp.race.prt == sim_core::state::Prt::Ar
                && profile.difficulty >= AiDifficulty::Hard
                && fc.role == FleetRole::CombatWarship
                && !ar_heading_owned
                && f.total_ships() < 36
                && f.waypoints.last().is_some_and(|w| {
                    w.planet_id.is_some_and(|pid| {
                        report_by_id.get(&pid).is_some_and(|pr| {
                            let is_enemy = pr
                                .intel
                                .as_ref()
                                .and_then(|i| i.owner)
                                .is_some_and(|o| is_hostile_empire(view, o));
                            let has_sb = pr.intel.as_ref().is_some_and(|i| i.has_starbase);
                            if !is_enemy || has_sb || (pr.x - f.x).hypot(pr.y - f.y) > 95.0 {
                                return false;
                            }
                            let own_pwr =
                                crate::ai_t4::estimate_owned_fleet_power_with_index(f, &didx);
                            let mut near_enemy_pwr = 0u32;
                            tac_ctx.fleet_grid.for_each_within(
                                pr.x,
                                pr.y,
                                45.0,
                                |_, _, &(_, pwr)| {
                                    near_enemy_pwr = near_enemy_pwr.saturating_add(pwr);
                                },
                            );
                            near_enemy_pwr >= own_pwr.saturating_mul(2)
                        })
                    })
                });
            if stale_colonize {
                orders.fleet_waypoints.insert(f.id, Vec::new());
                micro_left = micro_left.saturating_sub(1);
                continue;
            }
            if orphaned_intercept
                || stale_ally_intercept
                || stale_ally_invasion
                || empty_unload_freight
                || stale_combat_target
                || frigate_opportunistic_prey
                || ar_damaged_in_transit
                || ar_trap_abort
            {
                orders.fleet_waypoints.insert(f.id, Vec::new());
            } else if !pen_scout_done
                && !(profile.sustained_bombing && fc.has_bombs && !already_scrapping)
            {
                // Everyone else finishes the trip; bombers re-check their target every year.
                continue;
            }
        }

        // P4 Obsolete Hull Scrap: recycle excess Tech-0 Scouts (once >=75% surveyed, or fuel-low once LR Scout exists),
        // outdated Warp-5 warships, and obsolete freighters/bombers/destroyers under 16-slot design pressure.
        let scrap_scout = fc.role == FleetRole::PureScout
            && fc.is_pure_scout
            && !fc.has_free_warp_scout
            && ((surveyed_pct >= 0.75 || (view.year >= 2445 && surveyed_pct >= 0.70))
                || (profile.difficulty >= AiDifficulty::Standard
                    && has_lr_scout_design
                    && (f.fuel <= 10 || at_owned_sb || ship_design_pressure)))
            && {
                if kept_scouts < 3
                    && !(has_lr_scout_design
                        && (f.fuel <= 10 || at_owned_sb || ship_design_pressure))
                {
                    kept_scouts += f.total_ships();
                    false
                } else {
                    true
                }
            };
        if scrap_scout
            || fc.is_obsolete_hull
            || scrap_obsolete_freighter
            || scrap_obsolete_bomber
            || scrap_slot_pressure_warship
            || scrap_retired_design
            || scrap_dry_nonram_utility
            || scrap_surplus_ar_colonizer
        {
            let scrap_target = if emp.race.prt == sim_core::state::Prt::Ar {
                view.owned_planets
                    .iter()
                    .filter(|p| ai_t1::planet_has_unlimited_dock(p, emp))
                    .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
                    .or_else(|| {
                        view.owned_planets
                            .iter()
                            .filter(|p| p.starbase.is_some())
                            .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
                    })
            } else {
                view.owned_planets
                    .iter()
                    .filter(|p| p.starbase.is_some())
                    .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
            };
            if let Some(sb_p) = scrap_target {
                let ideal_w = ai_t1::fleet_ideal_warp(f, emp);
                let safe_w =
                    ai_t1::safe_fuel_warp_t1(f, emp, &hostile_mfs, (sb_p.x, sb_p.y), ideal_w);
                // Avoid condemning deep-space QJ5 scouts to 20-turn Warp 1-2 scrap crawls,
                // while allowing retiring obsolete hulls to return home even at Warp 2.
                if (scrap_dry_nonram_utility || scrap_surplus_ar_colonizer)
                    && f.fuel <= 5
                    && !at_owned_sb
                    && safe_w <= 1
                {
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: f.x,
                            y: f.y,
                            planet_id: None,
                            target_fleet_id: None,
                            warp: 1,
                            task: WaypointTask::Scrap,
                        }],
                    );
                    micro_left = micro_left.saturating_sub(1);
                    continue;
                } else if fc.is_obsolete_hull
                    || at_owned_sb
                    || safe_w >= 3
                    || ((scrap_retired_design
                        || scrap_dry_nonram_utility
                        || scrap_surplus_ar_colonizer)
                        && safe_w >= 2)
                {
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: sb_p.x,
                            y: sb_p.y,
                            planet_id: Some(sb_p.id),
                            target_fleet_id: None,
                            warp: safe_w,
                            task: WaypointTask::Scrap,
                        }],
                    );
                    micro_left = micro_left.saturating_sub(1);
                    continue;
                }
            } else if scrap_dry_nonram_utility && f.fuel <= 5 && !at_owned_sb {
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: f.x,
                        y: f.y,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 1,
                        task: WaypointTask::Scrap,
                    }],
                );
                micro_left = micro_left.saturating_sub(1);
                continue;
            }
        }

        match fc.role {
            FleetRole::Tanker => {
                if crate::ai_t4::dispatch_tanker_refuel_t4(
                    f,
                    view,
                    &hostile_mfs,
                    &tac_ctx,
                    &mut orders,
                ) {
                    micro_left = micro_left.saturating_sub(1);
                }
            }
            FleetRole::Colonizer => {
                let no_more_colonization = colonizable.is_empty()
                    && ((emp.race.prt == sim_core::state::Prt::Ar
                        && surveyed_pct >= 0.92
                        && view.year >= 2455)
                        || (emp.race.prt != sim_core::state::Prt::Ar
                            && surveyed_pct >= 0.96
                            && view.year >= 2465));
                dispatch_colonizer_fleet(
                    f,
                    view,
                    profile,
                    &colonizable,
                    no_more_colonization,
                    &gated_planets,
                    &hostile_mfs,
                    &tac_ctx,
                    &mut claimed_targets,
                    &mut orders,
                    &mut micro_left,
                );
            }
            FleetRole::Freighter => {
                if (profile.enable_siege_escort || profile.difficulty >= AiDifficulty::Hard)
                    && crate::ai_t4::try_troop_invasion_t4(
                        f,
                        view,
                        &enemy_worlds,
                        &tac_ctx,
                        &hostile_mfs,
                        &mut claimed_targets,
                        profile.difficulty == AiDifficulty::Expert,
                        &mut orders,
                    )
                {
                    micro_left = micro_left.saturating_sub(1);
                    continue;
                }
                if crate::ai_freight::plan_freighter(
                    f,
                    view,
                    profile,
                    &report_by_id,
                    &hostile_mfs,
                    &mut orders,
                ) {
                    if let Some(wps) = orders.fleet_waypoints.get_mut(&f.id) {
                        if let Some(first_wp) = wps.first() {
                            if let Some(gwp) = crate::ai_t3::try_stargate_shortcut_t3(
                                f,
                                emp,
                                (first_wp.x, first_wp.y),
                                &gated_planets,
                            ) {
                                wps.insert(0, gwp);
                            }
                        }
                    }
                    micro_left = micro_left.saturating_sub(1);
                }
            }
            FleetRole::PureScout => {
                let scout_ordinal = if profile.archetype == AiArchetype::FrigateRushCheese
                    && enemy_worlds.is_empty()
                {
                    view.owned_fleets
                        .iter()
                        .filter(|other| {
                            other.id < f.id
                                && classify_fleet_with_index(other, emp, &didx, modern_warships)
                                    .role
                                    == FleetRole::PureScout
                        })
                        .count()
                } else {
                    0
                };
                dispatch_pure_scout_fleet(
                    f,
                    fc,
                    at_owned_sb,
                    view,
                    profile,
                    &hostile_mfs,
                    &tac_ctx,
                    enemy_worlds.is_empty(),
                    scout_ordinal,
                    &mut claimed_targets,
                    &mut orders,
                    &mut micro_left,
                    rng,
                );
            }
            FleetRole::Bomber | FleetRole::CombatWarship => dispatch_combat_or_bomber_fleet(
                f,
                fc,
                view,
                profile,
                &didx,
                &enemy_worlds,
                &gated_planets,
                &hostile_mfs,
                threat_mf,
                &tac_ctx,
                modern_warships,
                &mut mf_sweepers_assigned,
                &mut claimed_targets,
                &mut merged_away,
                &mut orders,
                &mut micro_left,
            ),
        }
    }

    if emp.race.prt == sim_core::state::Prt::Ar {
        for f in &view.owned_fleets {
            if merged_away.contains(&f.id) || orders.fleet_battle_plans.contains_key(&f.id) {
                continue;
            }
            let effective_wps = orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints);
            let retreating_disengage = f.battle_plan.tactic
                == sim_core::state::BattleTactic::Disengage
                && effective_wps
                    .last()
                    .and_then(|w| w.planet_id)
                    .is_some_and(|pid| is_friendly_starbase_planet(view, &report_by_id, pid));
            if retreating_disengage {
                continue;
            }
            let (is_armed, is_bomber) =
                f.ships.iter().fold((false, false), |(a, b), (&did, &c)| {
                    if c == 0 {
                        return (a, b);
                    }
                    didx.get(did).map_or((a, b), |cd| {
                        (
                            a || (cd.stats.is_armed() && cd.stats.mine_layers.is_empty()),
                            b || cd.is_bomber,
                        )
                    })
                });
            if is_armed && !is_bomber {
                let last_wp = effective_wps.last();
                let target_xy = last_wp.map(|w| (w.x, w.y));
                let target_has_sb = last_wp
                    .and_then(|w| w.planet_id)
                    .and_then(|pid| report_by_id.get(&pid))
                    .and_then(|pr| pr.intel.as_ref())
                    .is_some_and(|i| {
                        i.owner.is_some_and(|o| is_hostile_empire(view, o)) && i.has_starbase
                    });
                let desired = crate::ar_vcr::choose_ar_fleet_battle_tactic_for_target(
                    f,
                    view,
                    &didx,
                    target_xy,
                    target_has_sb,
                );
                if f.battle_plan.tactic != desired {
                    orders.fleet_battle_plans.insert(
                        f.id,
                        BattlePlan {
                            primary: TargetPriority::ArmedShips,
                            secondary: TargetPriority::Any,
                            tactic: desired,
                            disengage_round: if profile.difficulty == AiDifficulty::Expert {
                                6
                            } else {
                                4
                            },
                            allow_mine_sweep: true,
                        },
                    );
                }
            }
        }
    }

    if profile.sustained_bombing {
        crate::ai_t4::spend_fuel_before_coasting(
            view,
            &didx,
            &hostile_mfs,
            &merged_away,
            &mut orders,
        );
    }

    orders
}

#[cfg(test)]
#[path = "ai_tests.rs"]
mod tests;
