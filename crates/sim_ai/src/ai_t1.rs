use crate::ai_common::{at_same_pos, fleet_is_moving, is_hostile_empire, DesignIndex};
use crate::ai_profile::AiProfile;
use sim_core::rules::{
    compute_design_stats_for_race, hull_spec,
};
use sim_core::state::{
    AiDifficulty, Empire, EmpireOrders, Fleet, FleetId,
    FleetOp, HullId, Lrt, Minefield, Planet, PlanetId, PlanetReportView, PlayerView, Prt,
    ShipDesign, Waypoint, WaypointTask,
};
use sim_core::turn::{
    fleet_free_warp, fleet_has_ramscoop, fleet_leg_fuel,
};
use std::collections::{BTreeMap, BTreeSet};

/// Target maximum ship count for automatic warship fleet consolidation so late-game empires
/// field multiple coordinated strike groups across fronts instead of a single 500+ ship blob.
pub const MAX_WARSHIP_MERGE_STACK: u32 = 72;

/// Returns true only for dedicated unarmed cargo-stealing raider blueprints (e.g., SS Shadow Raider),
/// excluding armed warships and bombers that happen to mount a `RobberBaronScanner` for pen scanning.
pub fn is_dedicated_raider_design(d: &ShipDesign, emp: &Empire) -> bool {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    !hull_spec(d.hull).is_starbase
        && st.steal_cargo
        && !st.is_armed()
        && st.bomb_power == 0
        && st.bomb_smart_pop == 0
}

pub fn micro_budget_for_year(profile: &AiProfile, year: u32) -> usize {
    micro_budget_for_state(profile, year, 2)
}

pub fn micro_budget_for_state(profile: &AiProfile, year: u32, owned_planets: usize) -> usize {
    let t = ((year.saturating_sub(2400)) as f32 / 50.0).clamp(0.0, 1.0);
    let early = profile.max_micro_ops_early as f32;
    let late = profile.max_micro_ops_late as f32;
    let base = (early + (late - early) * t).round() as usize;
    if profile.difficulty >= AiDifficulty::Standard {
        base.max(owned_planets.saturating_mul(3))
            .min(profile.max_micro_ops_late + 120)
    } else {
        base.max(owned_planets.saturating_mul(2))
            .min(profile.max_micro_ops_late + 40)
    }
}

/// P2 Early Rush Alarm: detects hostile colonies or armed scanned fleets within `radius_ly` before Yr 2420.
pub fn early_rush_alarm_radius(view: &PlayerView, radius_ly: f32) -> bool {
    if view.year >= 2420 {
        return false;
    }
    let r2 = radius_ly * radius_ly;
    for p in &view.owned_planets {
        if view.scanned_fleets.iter().any(|sf| {
            is_hostile_empire(view, sf.owner)
                && (!sf.ships_by_design.is_empty() || sf.estimated_mass >= 60)
                && ((sf.x - p.x).powi(2) + (sf.y - p.y).powi(2)) <= r2
        }) {
            return true;
        }
        if view.planet_reports.iter().any(|pr| {
            pr.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| is_hostile_empire(view, o))
                && ((pr.x - p.x).powi(2) + (pr.y - p.y).powi(2)) <= r2
        }) {
            return true;
        }
    }
    false
}

/// P2 Early Rush Alarm: detects hostile colonies or armed scanned fleets within 160 ly before Yr 2420.
pub fn early_rush_alarm(view: &PlayerView) -> bool {
    early_rush_alarm_radius(view, 160.0)
}

pub fn plan_research_t1(
    view: &PlayerView,
    profile: &AiProfile,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    orders: &mut EmpireOrders,
) {
    let emp = &view.empire;
    let elapsed = view.year.saturating_sub(2400);
    let is_ar = emp.race.prt == Prt::Ar;
    let allow_rush_alarm = profile.difficulty >= AiDifficulty::Standard;
    let rush_alarm = allow_rush_alarm
        && early_rush_alarm_radius(
            view,
            if profile.difficulty == AiDifficulty::Expert {
                180.0
            } else {
                160.0
            },
        );

    let mut total_fac_op = 0u32;
    let mut total_fac_cap = 0u32;
    let mut total_mine_op = 0u32;
    let mut total_mine_cap = 0u32;
    let mut core_mature = 0u32;
    let mut top_cores: Vec<(u32, u32, u32, u32)> = Vec::new();
    for p in &view.owned_planets {
        if !is_ar {
            let f_cap =
                ((p.population as u64 * emp.race.factory_operable as u64) / 10_000).max(1) as u32;
            let m_cap =
                ((p.population as u64 * emp.race.mine_operable as u64) / 10_000).max(1) as u32;
            let f_op = p.factories.min(f_cap);
            let m_op = p.mines.min(m_cap);
            total_fac_cap += f_cap;
            total_mine_cap += m_cap;
            total_fac_op += f_op;
            total_mine_op += m_op;
            if p.factories >= 75 {
                core_mature += 1;
            }
            top_cores.push((f_cap, f_op, m_cap, m_op));
        }
        let _ = report_by_id.get(&p.id);
    }
    top_cores.sort_by_key(|a| std::cmp::Reverse(a.0));
    let (top_f_cap, top_f_op, top_m_cap, top_m_op) = top_cores
        .iter()
        .take(6)
        .fold((0u32, 0u32, 0u32, 0u32), |acc, &(fc, fo, mc, mo)| {
            (acc.0 + fc, acc.1 + fo, acc.2 + mc, acc.3 + mo)
        });

    let mut eco_saturated = (total_fac_cap > 0
        && total_mine_cap > 0
        && total_fac_op * 100 >= total_fac_cap * 82
        && total_mine_op * 100 >= total_mine_cap * 75)
        || (core_mature >= 4
            && top_f_cap > 0
            && top_m_cap > 0
            && top_f_op * 100 >= top_f_cap * 86
            && top_m_op * 100 >= top_m_cap * 80);

    let mut pct = if is_ar {
        let unlimited_sbs = view
            .owned_planets
            .iter()
            .filter(|p| {
                p.starbase.is_some_and(|sbid| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == sbid)
                        .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_none())
                })
            })
            .count();
        let inv_miners = count_fleet_inventory(view).raw_miners;
        let min_miners = ((view.owned_planets.len() as u32 * 3) / 8).max(2);
        let early_phase = profile.difficulty >= AiDifficulty::Standard
            && ((unlimited_sbs < 5 && unlimited_sbs * 2 < view.owned_planets.len().max(1))
                || inv_miners < min_miners.min(4)
                || view.year < 2445
                || rush_alarm);
        if early_phase {
            // Idle AR spokes automatically spill 100% surplus resources to research even at low tax,
            // so keep early tax low to accelerate active homeworld/hub miners, colonizers, and hubs.
            eco_saturated = false;
            if let Some(ov_pct) = profile.tuning.ar_early_research_pct {
                ov_pct.min(100)
            } else if profile.difficulty >= AiDifficulty::Hard {
                let n_col = view.owned_planets.len();
                if n_col <= 4 {
                    22
                } else if n_col <= 9 {
                    12
                } else {
                    5
                }
            } else {
                25
            }
        } else {
            eco_saturated = true;
            if let Some(ov_pct) = profile.tuning.ar_late_research_pct {
                ov_pct.min(100)
            } else if profile.difficulty >= AiDifficulty::Hard {
                if view.width < 1000.0 {
                    if view.year < 2480 {
                        32
                    } else {
                        42
                    }
                } else {
                    48
                }
            } else {
                45
            }
        }
    } else if !rush_alarm && elapsed < profile.research_boom_years && !eco_saturated {
        // Classic Stars! 0% research tax early eco boom (all unspent surplus spills to research automatically).
        0
    } else if eco_saturated {
        profile.catchup_research_pct
    } else {
        profile.base_research_pct
    };

    // Dynamic war-economy tax: mobilize industry only when actually outgunned near our colonies,
    // preserving full 55-60% tech pace (TransGalacticSuperScoop, Terraforming, Battleships) when safe.
    if profile.difficulty >= AiDifficulty::Hard && !is_ar && eco_saturated {
        let alert_r = if view.width < 1200.0 { 280.0 } else { 450.0 };
        let vis_enemy_pwr: u32 = view
            .scanned_fleets
            .iter()
            .filter(|sf| {
                is_hostile_empire(view, sf.owner)
                    && sf.total_ships > 0
                    && view
                        .owned_planets
                        .iter()
                        .any(|p| (sf.x - p.x).hypot(sf.y - p.y) <= alert_r)
            })
            .map(|sf| crate::ai_t4::estimate_scanned_fleet_power(sf, emp))
            .sum();
        if vis_enemy_pwr > 0 {
            let own_warship_pwr: u32 = view
                .owned_fleets
                .iter()
                .map(|f| crate::ai_t4::estimate_owned_fleet_power(f, emp))
                .sum();
            if own_warship_pwr.saturating_mul(10) < vis_enemy_pwr.saturating_mul(11) {
                pct = pct.min(if view.year >= 2435 { 38 } else { 46 });
            }
        }
    }
    if profile.difficulty >= AiDifficulty::Hard && !is_ar {
        let he_tech_ready = emp.race.prt == Prt::He
            && emp.tech.weapons >= 18
            && emp.tech.energy >= 16
            && emp.tech.construction >= 15;
        let apex_tech_ready =
            emp.tech.weapons >= 22 && emp.tech.energy >= 20 && emp.tech.construction >= 18;
        if he_tech_ready {
            pct = pct.min(20);
        } else if apex_tech_ready {
            pct = pct.min(25);
        }
    }
    if is_ar
        && profile.difficulty >= AiDifficulty::Hard
        && profile.tuning.ar_late_research_pct.is_none()
    {
        if eco_saturated {
            let alert_r = if view.width < 1200.0 { 280.0 } else { 450.0 };
            let vis_enemy_pwr: u32 = view
                .scanned_fleets
                .iter()
                .filter(|sf| {
                    is_hostile_empire(view, sf.owner)
                        && sf.total_ships > 0
                        && view
                            .owned_planets
                            .iter()
                            .any(|p| (sf.x - p.x).hypot(sf.y - p.y) <= alert_r)
                })
                .map(|sf| crate::ai_t4::estimate_scanned_fleet_power(sf, emp))
                .sum();
            if vis_enemy_pwr > 0 {
                let own_warship_pwr: u32 = view
                    .owned_fleets
                    .iter()
                    .map(|f| crate::ai_t4::estimate_owned_fleet_power(f, emp))
                    .sum();
                if own_warship_pwr.saturating_mul(10) < vis_enemy_pwr.saturating_mul(11) {
                    pct = pct.min(if view.width < 1000.0 { 22 } else { 26 });
                }
            }
        }
        if emp.tech.weapons >= 26
            && emp.tech.energy >= 26
            && emp.tech.construction >= 20
            && emp.tech.propulsion >= 16
        {
            pct = pct.min(5);
        } else if emp.tech.weapons >= 24 && emp.tech.energy >= 22 && emp.tech.construction >= 18 {
            pct = pct.min(15);
        } else if emp.tech.weapons >= 20 && emp.tech.energy >= 20 && emp.tech.construction >= 17 {
            pct = pct.min(28);
        }
    }

    let enemy_has_packets = view
        .visible_packets
        .iter()
        .any(|pk| is_hostile_empire(view, pk.owner))
        || view
            .log_history
            .iter()
            .rev()
            .take(24)
            .any(|e| matches!(e.event, sim_core::state::TurnEvent::PacketStruckOwnPlanet { .. }));
    let enemy_has_cloak =
        crate::ai_t2::analyze_seen_threats_from_view(view, profile.enable_counter_design)
            .enemy_has_cloak;
    let mut desired_field = crate::ai_t2::choose_research_field_t2_full(
        emp,
        view.year,
        profile.difficulty,
        enemy_has_packets,
        enemy_has_cloak,
        &profile.tuning,
    );

    if profile.archetype == crate::ai_profile::AiArchetype::FrigateRushCheese {
        let has_nrse = emp.race.has_lrt(Lrt::Nrse);
        let core_tech_done = emp.tech.weapons >= 3
            && emp.tech.electronics >= 1
            && emp.tech.construction >= 6
            && if has_nrse {
                emp.tech.propulsion >= 5
            } else {
                emp.tech.energy >= 2 && emp.tech.propulsion >= 6
            };
        if !core_tech_done {
            desired_field = if emp.tech.electronics < 1 {
                sim_core::state::TechField::Electronics
            } else if emp.tech.propulsion < 3 {
                sim_core::state::TechField::Propulsion
            } else if !has_nrse {
                if emp.tech.energy < 2 {
                    sim_core::state::TechField::Energy
                } else if emp.tech.propulsion < 6 {
                    sim_core::state::TechField::Propulsion
                } else if emp.tech.weapons < 3 {
                    sim_core::state::TechField::Weapons
                } else {
                    sim_core::state::TechField::Construction
                }
            } else if emp.tech.weapons < 3 {
                sim_core::state::TechField::Weapons
            } else if emp.tech.construction < 6 {
                sim_core::state::TechField::Construction
            } else {
                sim_core::state::TechField::Propulsion
            };
            if !is_ar && elapsed >= profile.research_boom_years {
                pct = 42;
            }
        } else if !is_ar && view.year <= 2450 && emp.tech.construction < 9 {
            pct = 18;
            if emp.tech.energy < 3 {
                desired_field = sim_core::state::TechField::Energy;
            } else if emp.tech.weapons < 8 {
                desired_field = sim_core::state::TechField::Weapons;
            }
        }
    }

    orders.research_field = Some(desired_field);
    orders.research_pct = Some(pct);
}

pub fn planet_can_refuel(p: &Planet, emp: &Empire) -> bool {
    p.starbase.is_some_and(|sbid| {
        emp.designs
            .iter()
            .find(|d| d.id == sbid)
            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity != Some(0))
    })
}

pub fn planet_has_unlimited_dock(p: &Planet, emp: &Empire) -> bool {
    p.starbase.is_some_and(|sbid| {
        emp.designs
            .iter()
            .find(|d| d.id == sbid)
            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_none())
    })
}

#[derive(Default)]
pub struct FleetInventory {
    pub colony_ships: u32,
    pub scouts: u32,
    pub raw_scouts: u32,
    pub freighters: u32,
    pub miners: u32,
    pub raw_miners: u32,
    pub bombers: u32,
    pub warships: u32,
}

pub fn count_fleet_inventory(view: &PlayerView) -> FleetInventory {
    let didx = DesignIndex::new(&view.empire);
    count_fleet_inventory_with_index(view, &didx)
}

pub fn count_fleet_inventory_with_index(
    view: &PlayerView,
    didx: &DesignIndex<'_>,
) -> FleetInventory {
    let emp = &view.empire;
    let has_lr_scout_design = didx
        .iter()
        .any(|c| c.design.hull == HullId::Scout && !c.stats.is_armed() && c.is_free_warp_scout());
    let best_miner_rate: u32 = didx.iter().map(|c| c.stats.mining_rate).max().unwrap_or(0);
    let best_bomber_power: u32 = didx.iter().map(|c| c.total_bomb_power).max().unwrap_or(0);
    let mut inv = FleetInventory::default();
    for f in &view.owned_fleets {
        let at_owned_sb = view
            .owned_planets
            .iter()
            .any(|p| planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y));
        let fleet_ram = fleet_has_ramscoop(f, emp);
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(cd) = didx.get(did) {
                let st = &cd.stats;
                if st.can_colonize {
                    inv.colony_ships += cnt;
                } else if st.mining_rate > 0 {
                    inv.raw_miners += cnt;
                    // Obsolete MidgetMiner/MiniMiner fleets do not block building MaxiMiner/UltraMiner once unlocked.
                    if best_miner_rate < 40 || st.mining_rate * 2 >= best_miner_rate {
                        inv.miners += cnt;
                    }
                } else if cd.is_bomber {
                    // Obsolete light bombers (e.g. 2-bomb Bomber vs 8-16 bomb B17/B52/StealthBomber)
                    // do not block building modern heavy siege bombers.
                    if best_bomber_power < 1_000
                        || cd.total_bomb_power.saturating_mul(2) >= best_bomber_power
                    {
                        inv.bombers += cnt;
                    }
                } else if st.is_armed() {
                    inv.warships += cnt;
                } else if st.cargo_capacity >= 50 {
                    inv.freighters += cnt;
                } else if cd.design.hull == HullId::Scout || st.has_any_scanner {
                    inv.raw_scouts += cnt;
                    // Stranded fuel-depleted QJ5 scouts and superseded tech-0 scouts (once LR Scout
                    // design exists) do not block building active ramscoop/Mizer LR Scouts.
                    let is_free_warp_scout = fleet_ram || cd.is_free_warp_scout();
                    if is_free_warp_scout || (!has_lr_scout_design && (f.fuel > 5 || at_owned_sb)) {
                        inv.scouts += cnt;
                    }
                }
            }
        }
    }
    inv
}

pub fn is_colonizable_candidate(emp: &Empire, pr: &PlanetReportView, profile: &AiProfile) -> bool {
    is_colonizable_candidate_for_year(emp, pr, profile, 2420)
}

/// Year-aware colonization filter: Expert focuses on >=26% core worlds before Yr 2426,
/// then expands aggressively across all viable >=15% / terraformable worlds.
pub fn is_colonizable_candidate_for_year(
    emp: &Empire,
    pr: &PlanetReportView,
    profile: &AiProfile,
    year: u32,
) -> bool {
    if !pr.intel.as_ref().is_some_and(|i| i.owner.is_none()) {
        return false;
    }
    let hn = pr.hab_now.unwrap_or(-45);
    let ha = pr.hab_after_terraform.unwrap_or(hn);
    if profile.difficulty == AiDifficulty::Expert {
        let min_hab = if year < 2426 {
            profile.min_colonize_hab
        } else {
            15
        };
        if hn >= min_hab || (year >= 2426 && ha >= 22 && hn >= 0) {
            return true;
        }
    } else if hn >= profile.min_colonize_hab {
        return true;
    }
    if emp.race.prt == Prt::Ar {
        return hn >= 1 || (year >= 2420 && hn >= 0);
    }
    if emp.race.prt == Prt::Ca {
        return ha >= 15;
    }
    if emp.race.has_lrt(Lrt::Tt) && profile.difficulty >= AiDifficulty::Standard {
        return ha >= 20 && hn >= profile.max_terraform_reach_hab;
    }
    false
}

/// Consolidate co-located idle fleets to obey human-like fleet caps and avoid 1-ship combat spam.
pub fn consolidate_idle_fleets_t1(
    view: &PlayerView,
    profile: &AiProfile,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) -> BTreeSet<FleetId> {
    let didx = DesignIndex::new(&view.empire);
    consolidate_idle_fleets_t1_with_index(view, profile, &didx, orders, micro_left)
}

pub fn consolidate_idle_fleets_t1_with_index(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) -> BTreeSet<FleetId> {
    let mut merged_away = BTreeSet::new();
    let active_cap = ((view.owned_planets.len().max(2) as f32) * profile.max_active_fleets_scale)
        .round() as usize;
    let over_cap = view.owned_fleets.len() > active_cap;

    type MergeGroups = BTreeMap<(i32, i32, Option<PlanetId>), Vec<(FleetId, u32)>>;
    let mut warships_by_pos: MergeGroups = BTreeMap::new();
    let mut bombers_by_pos: MergeGroups = BTreeMap::new();
    let mut scouts_by_pos: MergeGroups = BTreeMap::new();
    let mut freighters_by_pos: MergeGroups = BTreeMap::new();

    for f in &view.owned_fleets {
        let moving = fleet_is_moving(f);
        // Also merge co-located warships sharing the exact same single `WaypointTask::None`
        // planet destination so parallel 3-ship rally/attack waves merge cleanly into one stack.
        let shared_dest_pid = if !moving {
            None
        } else if f.waypoints.len() == 1
            && f.waypoints[0].task == WaypointTask::None
            && f.waypoints[0].planet_id.is_some()
        {
            f.waypoints[0].planet_id
        } else {
            continue;
        };
        let mut armed = false;
        let mut bomber = false;
        let mut col = false;
        let mut freighter = false;
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(cd) = didx.get(did) {
                let st = &cd.stats;
                if st.can_colonize {
                    col = true;
                } else if cd.is_bomber {
                    bomber = true;
                } else if st.is_armed() || cd.is_support_warship {
                    armed = true;
                } else if st.cargo_capacity >= 50 {
                    freighter = true;
                }
            }
        }
        let key = (
            (f.x * 2.0).round() as i32,
            (f.y * 2.0).round() as i32,
            shared_dest_pid,
        );
        let ships = f.total_ships();
        if bomber && !moving {
            bombers_by_pos.entry(key).or_default().push((f.id, ships));
        } else if armed {
            warships_by_pos.entry(key).or_default().push((f.id, ships));
        } else if !moving && !col && freighter {
            freighters_by_pos
                .entry(key)
                .or_default()
                .push((f.id, ships));
        } else if !moving && !col && over_cap {
            scouts_by_pos.entry(key).or_default().push((f.id, ships));
        }
    }

    let mut do_merge = |groups: MergeGroups, max_stack: u32, force_merge: bool| {
        for fids in groups.values() {
            if fids.len() < 2 || (!force_merge && *micro_left == 0) {
                continue;
            }
            let mut host = fids[0].0;
            let mut host_ships = fids[0].1;
            let mut did_any = false;
            for &(src, ships) in &fids[1..] {
                if host_ships >= max_stack {
                    host = src;
                    host_ships = ships;
                    continue;
                }
                orders.fleet_ops.push(FleetOp::Merge {
                    source_fleet_id: src,
                    target_fleet_id: host,
                });
                merged_away.insert(src);
                host_ships = host_ships.saturating_add(ships);
                did_any = true;
            }
            if did_any {
                *micro_left = micro_left.saturating_sub(1);
            }
        }
    };

    let warship_merge_cap = if profile.archetype
        == crate::ai_profile::AiArchetype::FrigateRushCheese
        && view.year <= 2465
        && view.empire.tech.construction < 9
    {
        24
    } else {
        MAX_WARSHIP_MERGE_STACK
    };
    do_merge(warships_by_pos, warship_merge_cap, true);
    do_merge(bombers_by_pos, 16, false);
    if over_cap {
        do_merge(freighters_by_pos, u32::MAX, false);
        do_merge(scouts_by_pos, u32::MAX, false);
    }

    merged_away
}

pub fn fleet_ideal_warp(f: &Fleet, emp: &Empire) -> u8 {
    let mut min_ideal = u8::MAX;
    for (&did, &cnt) in &f.ships {
        if cnt == 0 {
            continue;
        }
        if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            if st.warp_speed > 0 {
                min_ideal = min_ideal.min(st.warp_speed);
            }
        }
    }
    if min_ideal == u8::MAX {
        6
    } else {
        min_ideal.clamp(5, 10)
    }
}

pub fn safe_fuel_warp_t1(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    dest: (f32, f32),
    desired_warp: u8,
) -> u8 {
    let mut w = desired_warp;
    let dx = dest.0 - f.x;
    let dy = dest.1 - f.y;
    let len2 = dx * dx + dy * dy;
    let bonus = match emp.race.prt {
        Prt::Ss => 1u8,
        Prt::Sd => 2u8,
        _ => 0u8,
    };
    for mf in hostile_mfs {
        let t = if len2 > 0.001 {
            (((mf.x - f.x) * dx + (mf.y - f.y) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = f.x + t * dx;
        let cy = f.y + t * dy;
        if (cx - mf.x).powi(2) + (cy - mf.y).powi(2) <= mf.mines as f32 {
            let safe = sim_core::rules::mine_type_stats(mf.mine_type)
                .0
                .saturating_add(bonus);
            w = w.min(safe);
        }
    }
    let mut max_w = w.max(1);
    let free_w = fleet_free_warp(f, emp);
    let dist = len2.sqrt();
    if dist >= 0.5 {
        while max_w > free_w && fleet_leg_fuel(f, emp, max_w, dist) > f.fuel {
            max_w -= 1;
        }
    }
    max_w.max(1)
}

/// Builds 1- or 2-leg waypoints to `dest`, flying at high warp up to ~5 ly before a distant
/// hostile minefield perimeter so long-range warships don't crawl hundreds of ly at mine-safe warp.
pub fn mine_aware_leg_waypoints(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    dest: (f32, f32),
    dest_planet: Option<PlanetId>,
    task: WaypointTask,
    desired_warp: u8,
) -> Vec<Waypoint> {
    let w_cross = safe_fuel_warp_t1(f, emp, hostile_mfs, dest, desired_warp);
    let w_unmined = safe_fuel_warp_t1(f, emp, &[], dest, desired_warp);
    let dx = dest.0 - f.x;
    let dy = dest.1 - f.y;
    let len2 = dx * dx + dy * dy;
    let dist = len2.sqrt();
    if w_unmined <= w_cross || dist < 15.0 || hostile_mfs.is_empty() {
        return vec![Waypoint {
            x: dest.0,
            y: dest.1,
            planet_id: dest_planet,
            target_fleet_id: None,
            warp: w_cross,
            task,
        }];
    }

    let ux = dx / dist;
    let uy = dy / dist;
    let bonus = match emp.race.prt {
        Prt::Ss => 1u8,
        Prt::Sd => 2u8,
        _ => 0u8,
    };
    let mut min_enter = f32::INFINITY;
    for mf in hostile_mfs {
        let safe = sim_core::rules::mine_type_stats(mf.mine_type)
            .0
            .saturating_add(bonus);
        if safe >= w_unmined {
            continue;
        }
        let r2 = mf.mines as f32;
        let ocx = mf.x - f.x;
        let ocy = mf.y - f.y;
        let proj = ocx * ux + ocy * uy;
        let t_clamped = (proj / dist).clamp(0.0, 1.0);
        let cx = t_clamped * dx - ocx;
        let cy = t_clamped * dy - ocy;
        if cx * cx + cy * cy > r2 {
            continue;
        }
        let d2_perp = (ocx * ocx + ocy * ocy) - proj * proj;
        let half_chord = (r2 - d2_perp).max(0.0).sqrt();
        let enter_d = (proj - half_chord).max(0.0);
        if enter_d < min_enter {
            min_enter = enter_d;
        }
    }

    if min_enter.is_finite() && min_enter > 15.0 {
        let approach_d = (min_enter - 5.0).max(0.0);
        if approach_d >= 5.0 {
            let ax = f.x + ux * approach_d;
            let ay = f.y + uy * approach_d;
            let w_app = safe_fuel_warp_t1(f, emp, hostile_mfs, (ax, ay), desired_warp);
            let mut f_at_a = f.clone();
            f_at_a.x = ax;
            f_at_a.y = ay;
            f_at_a.fuel = f
                .fuel
                .saturating_sub(fleet_leg_fuel(f, emp, w_app, approach_d));
            let w_leg2 = safe_fuel_warp_t1(&f_at_a, emp, hostile_mfs, dest, desired_warp);
            if w_app > w_leg2 {
                return vec![
                    Waypoint {
                        x: ax,
                        y: ay,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: w_app,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: dest.0,
                        y: dest.1,
                        planet_id: dest_planet,
                        target_fleet_id: None,
                        warp: w_leg2,
                        task,
                    },
                ];
            }
        }
    }

    vec![Waypoint {
        x: dest.0,
        y: dest.1,
        planet_id: dest_planet,
        target_fleet_id: None,
        warp: w_cross,
        task,
    }]
}
