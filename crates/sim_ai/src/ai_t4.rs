use crate::ai_common::{
    is_ally_empire, is_hostile_empire, is_teammate_empire, seen_design_is_hostile, DesignIndex,
};
use crate::ai_profile::{AiArchetype, AiProfile};
use crate::ai_t1;
use crate::ai_t3::{try_stargate_shortcut_t3, GatedPlanet};
use sim_core::rules::{compute_design_stats_for_race, hull_spec};
use sim_core::spatial::SpatialGrid;
use sim_core::state::{
    AiDifficulty, BattleEvent, BattlePlan, BattleTactic, BuildQueueItem, Empire, EmpireOrders,
    Fleet, FleetId, FleetOp, HullId, Minefield, Planet, PlanetId, PlanetReportView, PlayerView,
    Prt, QueueItemKind, RaceConfig, ScannedFleet, ShipDesign, TargetPriority, Waypoint,
    WaypointTask,
};
use sim_core::turn::{
    fleet_cargo_capacity, fleet_free_warp, fleet_fuel_capacity, fleet_has_ramscoop, fleet_leg_fuel,
    fleet_used_cargo,
};
use std::collections::{BTreeMap, BTreeSet};

/// Spatial hash indices for O(1) Huge-map proximity queries on fog-visible entities.
pub struct TacticalContext {
    pub fleet_grid: SpatialGrid<(usize, u32)>,
    pub mine_grid: SpatialGrid<usize>,
    /// Fog-honest decayed orbital garrison threat remembered from recent battles.
    pub replay_garrisons: Vec<(f32, f32, u32)>,
    /// Fog-honest decayed enemy starbase combat power remembered from recent battles.
    pub replay_starbases: Vec<(f32, f32, u32)>,
    pub seen_sb_power: u32,
    pub year: u32,
}

pub fn estimate_design_power(d: &ShipDesign, emp: &Empire) -> u32 {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    let hs = hull_spec(d.hull);
    crate::ai_common::tactical_power_for_stats(&hs, &st)
}

pub fn estimate_owned_fleet_power(f: &Fleet, emp: &Empire) -> u32 {
    f.ships
        .iter()
        .filter(|(_, &c)| c > 0)
        .filter_map(|(&did, &cnt)| {
            emp.designs
                .iter()
                .find(|d| d.id == did)
                .map(|d| estimate_design_power(d, emp).saturating_mul(cnt))
        })
        .sum()
}

pub fn estimate_owned_fleet_power_with_index(f: &Fleet, didx: &DesignIndex<'_>) -> u32 {
    f.ships
        .iter()
        .filter(|(_, &c)| c > 0)
        .filter_map(|(&did, &cnt)| didx.get(did).map(|c| c.tactical_power.saturating_mul(cnt)))
        .sum()
}

/// Strictly non-cheating threat power estimate derived only from `ScannedFleet` data.
pub fn estimate_scanned_fleet_power(sf: &ScannedFleet, emp: &Empire) -> u32 {
    if !sf.ships_by_design.is_empty() {
        sf.ships_by_design
            .iter()
            .filter(|(_, c)| *c > 0)
            .map(|(d, cnt)| estimate_design_power(d, emp).saturating_mul(*cnt))
            .sum()
    } else {
        (sf.estimated_mass / 5).max(sf.total_ships * 18)
    }
}

/// Counts ships carrying conventional or smart bombs in a `ScannedFleet` using fog-visible design data.
pub fn scanned_fleet_bomber_count(sf: &ScannedFleet, emp: &Empire) -> u32 {
    sf.ships_by_design
        .iter()
        .filter(|(_, c)| *c > 0)
        .filter(|(d, _)| {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            st.bomb_power > 0 || st.bomb_smart_pop > 0
        })
        .map(|(_, c)| *c)
        .sum()
}

pub fn build_tactical_context(view: &PlayerView, hostile_mfs: &[&Minefield]) -> TacticalContext {
    let emp = &view.empire;
    let mut fleet_grid = SpatialGrid::with_capacity(60.0, view.scanned_fleets.len());
    for (idx, sf) in view.scanned_fleets.iter().enumerate() {
        if is_hostile_empire(view, sf.owner) && sf.total_ships > 0 {
            let pwr = estimate_scanned_fleet_power(sf, emp);
            fleet_grid.insert(sf.x, sf.y, (idx, pwr));
        }
    }
    let mut mine_grid = SpatialGrid::with_capacity(80.0, hostile_mfs.len());
    for (idx, mf) in hostile_mfs.iter().enumerate() {
        mine_grid.insert(mf.x, mf.y, idx);
    }
    // P3 Fog-honest memory: remember surviving enemy orbital fleets (12-yr decay) and starbases (20-yr decay).
    let mut replay_garrisons = Vec::new();
    let mut replay_starbases = Vec::new();
    for rep in &view.recent_replays {
        let age = view.year.saturating_sub(rep.year);
        if age > 20 {
            continue;
        }
        let mut alive_cnt: BTreeMap<u32, u32> = rep
            .initial_stacks
            .iter()
            .filter(|s| is_hostile_empire(view, s.empire_id) && !hull_spec(s.design.hull).is_starbase)
            .map(|s| (s.stack_id, s.count))
            .collect();
        let mut sb_alive: BTreeMap<u32, u32> = rep
            .initial_stacks
            .iter()
            .filter(|s| is_hostile_empire(view, s.empire_id) && hull_spec(s.design.hull).is_starbase)
            .map(|s| (s.stack_id, s.count))
            .collect();
        for ev in &rep.events {
            match ev {
                BattleEvent::FireBeam { target, kills, .. }
                | BattleEvent::FireTorpedo { target, kills, .. } => {
                    if let Some(c) = alive_cnt.get_mut(target) {
                        *c = c.saturating_sub(*kills);
                    }
                    if let Some(c) = sb_alive.get_mut(target) {
                        *c = c.saturating_sub(*kills);
                    }
                }
                BattleEvent::Disengage { stack_id } => {
                    alive_cnt.remove(stack_id);
                    sb_alive.remove(stack_id);
                }
                _ => {}
            }
        }
        if age <= 12 {
            let surv_pwr: u32 = rep
                .initial_stacks
                .iter()
                .filter_map(|s| {
                    let c = alive_cnt.get(&s.stack_id).copied().unwrap_or(0);
                    if c > 0 {
                        Some(estimate_design_power(&s.design, emp).saturating_mul(c))
                    } else {
                        None
                    }
                })
                .sum();
            if surv_pwr > 0 {
                let decay_num = 12u32.saturating_sub(age).max(1);
                let decayed = (surv_pwr.saturating_mul(decay_num)) / 12;
                replay_garrisons.push((rep.location_x, rep.location_y, decayed));
            }
        }
        let mut has_surv_sb = false;
        let mut sb_pwr = 0u32;
        for s in &rep.initial_stacks {
            let c = sb_alive.get(&s.stack_id).copied().unwrap_or(0);
            if c > 0 {
                has_surv_sb = true;
                sb_pwr =
                    sb_pwr.saturating_add(estimate_design_power(&s.design, emp).saturating_mul(c));
            }
        }
        if has_surv_sb {
            let decay_num = 20u32.saturating_sub(age).max(1);
            let decayed = (sb_pwr.saturating_mul(decay_num)) / 20;
            replay_starbases.push((rep.location_x, rep.location_y, decayed));
        }
    }
    let seen_sb_power = emp
        .seen_designs
        .iter()
        .filter(|(k, d)| seen_design_is_hostile(view, k) && hull_spec(d.hull).is_starbase)
        .map(|(_, d)| estimate_design_power(d, emp))
        .max()
        .unwrap_or(0);
    TacticalContext {
        fleet_grid,
        mine_grid,
        replay_garrisons,
        replay_starbases,
        seen_sb_power,
        year: view.year,
    }
}

thread_local! {
    /// Lab switch: treat an enemy starbase nobody has fought yet as a bare fort, attack, and learn from the battle.
    pub static PROBE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Estimates enemy planetary + orbital garrison threat strictly from `PlanetReportView`,
/// `ScannedFleet`s, and decayed fog-honest `recent_replays` memory.
pub fn estimate_enemy_planet_threat(pr: &PlanetReportView, ctx: &TacticalContext) -> u32 {
    estimate_enemy_planet_threat_for_tier(pr, ctx, AiDifficulty::Hard)
}

pub fn estimate_enemy_planet_threat_for_tier(
    pr: &PlanetReportView,
    ctx: &TacticalContext,
    difficulty: AiDifficulty,
) -> u32 {
    let mut threat = 20u32;
    if let Some(intel) = &pr.intel {
        if intel.has_starbase {
            let sb_threat = if difficulty >= AiDifficulty::Hard {
                let remembered_sb = ctx
                    .replay_starbases
                    .iter()
                    .filter(|&&(rx, ry, _)| (rx - pr.x).powi(2) + (ry - pr.y).powi(2) <= 64.0)
                    .map(|&(_, _, pwr)| pwr)
                    .max();
                if let Some(mem_pwr) = remembered_sb {
                    mem_pwr
                } else if PROBE.get() {
                    120
                } else {
                    let era_prior =
                        380u32 + ctx.year.saturating_sub(2420).min(65).saturating_mul(28);
                    ctx.seen_sb_power.max(era_prior)
                }
            } else if difficulty >= AiDifficulty::Standard {
                600
            } else {
                420
            };
            threat = threat.saturating_add(sb_threat);
        }
        threat += intel.defenses.unwrap_or(0).saturating_mul(4);
    }
    let mut live_orbital = 0u32;
    ctx.fleet_grid
        .for_each_within(pr.x, pr.y, 8.0, |_, _, &(_, pwr)| {
            live_orbital = live_orbital.saturating_add(pwr);
        });
    if live_orbital > 0 {
        threat = threat.saturating_add(live_orbital);
    } else if !pr.in_scanner_range {
        let remembered = ctx
            .replay_garrisons
            .iter()
            .filter(|&&(rx, ry, _)| (rx - pr.x).powi(2) + (ry - pr.y).powi(2) <= 64.0)
            .map(|&(_, _, pwr)| pwr)
            .max()
            .unwrap_or(0);
        threat = threat.saturating_add(remembered);
    }
    threat
}

pub fn area_has_armed_enemy(ctx: &TacticalContext, x: f32, y: f32, radius: f32) -> bool {
    let mut armed = false;
    ctx.fleet_grid
        .for_each_within(x, y, radius, |_, _, &(_, pwr)| {
            if pwr > 0 {
                armed = true;
            }
        });
    armed
}

fn collect_nearby_mines<'a>(
    from: (f32, f32),
    dest: (f32, f32),
    hostile_mfs: &[&'a Minefield],
    mine_grid: &SpatialGrid<usize>,
) -> Vec<&'a Minefield> {
    let dx = dest.0 - from.0;
    let dy = dest.1 - from.1;
    let dist = (dx * dx + dy * dy).sqrt();
    let mid_x = from.0 + dx * 0.5;
    let mid_y = from.1 + dy * 0.5;
    let search_r = dist * 0.5 + 160.0;
    let mut nearby: Vec<&Minefield> = Vec::new();
    mine_grid.for_each_within(mid_x, mid_y, search_r, |_, _, &idx| {
        if let Some(mf) = hostile_mfs.get(idx) {
            nearby.push(*mf);
        }
    });
    nearby
}

/// Fast segment-vs-minefield safe warp selector backed by `SpatialGrid` on crowded Huge maps.
pub fn safe_fuel_warp_spatial(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    mine_grid: &SpatialGrid<usize>,
    dest: (f32, f32),
    desired_warp: u8,
) -> u8 {
    if hostile_mfs.len() <= 8 {
        return ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, dest, desired_warp);
    }
    let nearby = collect_nearby_mines((f.x, f.y), dest, hostile_mfs, mine_grid);
    ai_t1::safe_fuel_warp_t1(f, emp, &nearby, dest, desired_warp)
}

/// SpatialGrid-backed 1- or 2-leg minefield perimeter waypoints on crowded maps.
#[allow(clippy::too_many_arguments)]
pub fn mine_aware_leg_waypoints_spatial(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    mine_grid: &SpatialGrid<usize>,
    dest: (f32, f32),
    dest_planet: Option<PlanetId>,
    task: WaypointTask,
    desired_warp: u8,
) -> Vec<Waypoint> {
    if hostile_mfs.len() <= 8 {
        return ai_t1::mine_aware_leg_waypoints(
            f,
            emp,
            hostile_mfs,
            dest,
            dest_planet,
            task,
            desired_warp,
        );
    }
    let nearby = collect_nearby_mines((f.x, f.y), dest, hostile_mfs, mine_grid);
    ai_t1::mine_aware_leg_waypoints(f, emp, &nearby, dest, dest_planet, task, desired_warp)
}

/// Splits long legs for free-warp-6 Ramscoop fleets (e.g. RadiatingHydroRam) so they burn up to
/// ~88% of onboard fuel at Warp 7 (49 ly/yr) before dropping to free Warp 6 (36 ly/yr).
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_ramscoop_overdrive_leg(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    mine_grid: &SpatialGrid<usize>,
    gated_planets: &[GatedPlanet],
    dest: (f32, f32),
    dest_planet: Option<PlanetId>,
    task: WaypointTask,
) -> Vec<Waypoint> {
    if try_stargate_shortcut_t3(f, emp, dest, gated_planets).is_some() {
        let w = ai_t1::safe_fuel_warp_t1(
            f,
            emp,
            &[],
            dest,
            ai_t1::fleet_ideal_warp(f, emp).max(7),
        );
        return append_stargate_and_leg(
            f,
            emp,
            hostile_mfs,
            mine_grid,
            gated_planets,
            dest,
            dest_planet,
            task,
            w,
        );
    }
    let desired_w = ai_t1::fleet_ideal_warp(f, emp).max(7);
    let w_full = ai_t1::safe_fuel_warp_t1(f, emp, &[], dest, desired_w);
    let dist = (dest.0 - f.x).hypot(dest.1 - f.y);
    if w_full >= 7 || !hostile_mfs.is_empty() || f.fuel < 85 || dist < 300.0 {
        return append_stargate_and_leg(
            f,
            emp,
            hostile_mfs,
            mine_grid,
            gated_planets,
            dest,
            dest_planet,
            task,
            w_full,
        );
    }
    let leg1_fuel_cap = (f.fuel.saturating_mul(88)) / 100;
    let fuel_for_full_w7 = fleet_leg_fuel(f, emp, 7, dist).max(1);
    let frac = (leg1_fuel_cap as f32 / fuel_for_full_w7 as f32).clamp(0.25, 0.85);
    let mid = (f.x + (dest.0 - f.x) * frac, f.y + (dest.1 - f.y) * frac);
    let w1 = ai_t1::safe_fuel_warp_t1(f, emp, &[], mid, 7);
    if w1 >= 7 {
        vec![
            Waypoint {
                x: mid.0,
                y: mid.1,
                planet_id: None,
                target_fleet_id: None,
                warp: 7,
                task: WaypointTask::None,
            },
            Waypoint {
                x: dest.0,
                y: dest.1,
                planet_id: dest_planet,
                target_fleet_id: None,
                warp: 6,
                task,
            },
        ]
    } else {
        append_stargate_and_leg(
            f,
            emp,
            hostile_mfs,
            mine_grid,
            gated_planets,
            dest,
            dest_planet,
            task,
            w_full,
        )
    }
}

/// Flies ramscoop combat fleets at the fastest warp the tank can pay for this year, then lets them
/// coast at their free warp. Route planning picks one warp for a whole leg, so on a long trip it
/// would otherwise crawl at free warp from the start and arrive with the fuel unspent.
pub(crate) fn spend_fuel_before_coasting(
    view: &PlayerView,
    didx: &DesignIndex<'_>,
    hostile_mfs: &[&Minefield],
    merged_away: &BTreeSet<FleetId>,
    orders: &mut EmpireOrders,
) {
    let emp = &view.empire;
    for f in &view.owned_fleets {
        let is_combat = f.ships.iter().any(|(&did, &c)| {
            c > 0
                && didx.get(did).is_some_and(|cd| {
                    cd.is_bomber || (cd.stats.is_armed() && cd.stats.mine_layers.is_empty())
                })
        });
        if !is_combat || merged_away.contains(&f.id) || !fleet_has_ramscoop(f, emp) {
            continue;
        }
        let wps = orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints);
        let Some(next) = wps.first() else {
            continue;
        };
        let (dx, dy) = (next.x - f.x, next.y - f.y);
        let dist = dx.hypot(dy);
        let free_w = fleet_free_warp(f, emp);
        let ideal_w = ai_t1::fleet_ideal_warp(f, emp);
        if dist < 1.0
            || free_w < 4
            || next.warp >= ideal_w
            || next.target_fleet_id.is_some()
            || matches!(next.task, WaypointTask::Stargate { .. })
        {
            continue;
        }
        let faster = (next.warp + 1..=ideal_w).rev().find(|&w| {
            let hop = (w as f32 * w as f32).min(dist);
            let hop_end = (f.x + dx / dist * hop, f.y + dy / dist * hop);
            fleet_leg_fuel(f, emp, w, hop) * 10 <= f.fuel * 9
                && ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, hop_end, w) == w
        });
        if let Some(w) = faster {
            let mut wps = wps.clone();
            wps[0].warp = w;
            orders.fleet_waypoints.insert(f.id, wps);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_stargate_and_leg(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    mine_grid: &SpatialGrid<usize>,
    gated_planets: &[GatedPlanet],
    dest: (f32, f32),
    dest_planet: Option<PlanetId>,
    task: WaypointTask,
    desired_warp: u8,
) -> Vec<Waypoint> {
    if let Some(gwp) = try_stargate_shortcut_t3(f, emp, dest, gated_planets) {
        let mut f_gated = f.clone();
        f_gated.x = gwp.x;
        f_gated.y = gwp.y;
        let mut wps = vec![gwp];
        wps.extend(mine_aware_leg_waypoints_spatial(
            &f_gated,
            emp,
            hostile_mfs,
            mine_grid,
            dest,
            dest_planet,
            task,
            desired_warp,
        ));
        wps
    } else {
        mine_aware_leg_waypoints_spatial(
            f,
            emp,
            hostile_mfs,
            mine_grid,
            dest,
            dest_planet,
            task,
            desired_warp,
        )
    }
}

/// Distinct Pinned Cheese bot adjustments (`FrigateRushCheese`, `PureEcoTurtle`, `PacketSpamCheese`,
/// `MineWallCheese`) so the AI gauntlet tests against genuine, effective archetype strategies.
pub fn apply_cheese_orders_t4(
    view: &PlayerView,
    profile: &AiProfile,
    enemy_worlds: &[&PlanetReportView],
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let has_manual_order = |p: &Planet, orders: &EmpireOrders| -> bool {
        p.queue.iter().any(|it| !it.kind.is_auto())
            || orders
                .planet_queues
                .get(&p.id)
                .is_some_and(|q| q.iter().any(|it| !it.kind.is_auto()))
    };

    match profile.archetype {
        AiArchetype::FrigateRushCheese => {
            let can_surge =
                (view.owned_planets.len() >= 2 || view.year >= 2416) && view.year <= 2455;
            if !can_surge {
                return;
            }
            let enemy_nearby = view.scanned_fleets.iter().any(|sf| {
                is_hostile_empire(view, sf.owner)
                    && sf.total_ships > 0
                    && estimate_scanned_fleet_power(sf, emp) > 0
                    && view
                        .owned_planets
                        .iter()
                        .any(|p| (sf.x - p.x).hypot(sf.y - p.y) <= 220.0)
            });
            let fast_hull = emp
                .designs
                .iter()
                .filter_map(|d| {
                    if d.hull != HullId::Frigate {
                        return None;
                    }
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    if st.is_armed() && st.mine_layers.is_empty() {
                        Some((st.is_ramscoop, st.warp_speed, d.id, d, st))
                    } else {
                        None
                    }
                })
                .max_by_key(|(ram, w, id, _, _)| (*ram, *w, *id))
                .map(|(_, _, _, d, st)| (d, st))
                .or_else(|| {
                    if !enemy_nearby {
                        return None;
                    }
                    emp.designs
                        .iter()
                        .filter_map(|d| {
                            if d.hull != HullId::Destroyer {
                                return None;
                            }
                            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                            if st.is_armed() && st.mine_layers.is_empty() {
                                Some((st.is_ramscoop, st.warp_speed, d.id, d, st))
                            } else {
                                None
                            }
                        })
                        .max_by_key(|(ram, w, id, _, _)| (*ram, *w, *id))
                        .map(|(_, _, _, d, st)| (d, st))
                });
            let Some((frig, f_stats)) = fast_hull else {
                return;
            };

            let mut warships_total = 0u32;
            let mut bombers_total = 0u32;
            let mut colonizers_total = 0u32;
            let mut freighters_total = 0u32;
            let mut scouts_total = 0u32;
            let mut lr_scouts_total = 0u32;
            let count_design = |did: u32,
                                cnt: u32,
                                warships: &mut u32,
                                bombers: &mut u32,
                                colonizers: &mut u32,
                                freighters: &mut u32,
                                scouts: &mut u32,
                                lr_scouts: &mut u32| {
                if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    if hull_spec(d.hull).is_starbase {
                        return;
                    }
                    if st.bomb_power > 0 || st.bomb_smart_pop > 0 {
                        *bombers += cnt;
                    } else if st.can_colonize {
                        *colonizers += cnt;
                    } else if st.is_armed() && st.mine_layers.is_empty() {
                        *warships += cnt;
                    } else if st.cargo_capacity > 0 && st.mining_rate == 0 {
                        *freighters += cnt;
                    } else if st.scanner_range > 0.0 || st.pen_scanner_range > 0.0 || d.hull == HullId::Scout {
                        *scouts += cnt;
                        if st.is_ramscoop {
                            *lr_scouts += cnt;
                        }
                    }
                }
            };
            for f in &view.owned_fleets {
                for (&did, &cnt) in &f.ships {
                    count_design(
                        did,
                        cnt,
                        &mut warships_total,
                        &mut bombers_total,
                        &mut colonizers_total,
                        &mut freighters_total,
                        &mut scouts_total,
                        &mut lr_scouts_total,
                    );
                }
            }
            for p in &view.owned_planets {
                let eff_q = orders.planet_queues.get(&p.id).unwrap_or(&p.queue);
                for qi in eff_q {
                    if let QueueItemKind::Ship(did) = qi.kind {
                        count_design(
                            did,
                            qi.count,
                            &mut warships_total,
                            &mut bombers_total,
                            &mut colonizers_total,
                            &mut freighters_total,
                            &mut scouts_total,
                            &mut lr_scouts_total,
                        );
                    }
                }
            }

            let frigate_cap = if !emp.race.has_lrt(sim_core::state::Lrt::Nrse)
                && !f_stats.is_ramscoop
            {
                if enemy_nearby {
                    16
                } else {
                    8
                }
            } else {
                48
            };
            if warships_total >= frigate_cap || (emp.tech.construction >= 9 && warships_total >= 20)
            {
                return;
            }

            let bomber_designs: Vec<_> = emp
                .designs
                .iter()
                .filter_map(|d| {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    let bpow = st.bomb_power.saturating_add(st.bomb_smart_pop);
                    if !hull_spec(d.hull).is_starbase && bpow > 0 {
                        Some((d, st, bpow))
                    } else {
                        None
                    }
                })
                .collect();

            for p in &view.owned_planets {
                if *micro_left == 0 {
                    break;
                }
                if warships_total >= frigate_cap
                    || (emp.tech.construction >= 9 && warships_total >= 20)
                {
                    break;
                }
                let yard_ready = p.factories >= 12
                    || (emp.race.prt == Prt::Ar && p.is_orbital_colony && p.population >= 40_000);
                if !yard_ready {
                    continue;
                }
                let Some(sb_id) = p.starbase else {
                    continue;
                };
                let Some(sb_dock) = emp
                    .designs
                    .iter()
                    .find(|d| d.id == sb_id)
                    .map(|d| hull_spec(d.hull).dock_capacity)
                else {
                    continue;
                };
                let fits_dock = |mass: u32| sb_dock.is_none_or(|lim| lim >= mass);
                let has_paid_manual = p.queue.iter().any(|it| {
                    !it.kind.is_auto()
                        && (it.partial_paid.resources > 0 || it.partial_paid.minerals.total() > 0)
                });
                if has_paid_manual {
                    continue;
                }

                let eff_q = orders.planet_queues.get(&p.id).unwrap_or(&p.queue);
                let mut skip_manual = false;
                for qi in eff_q {
                    if qi.kind.is_auto() {
                        continue;
                    }
                    match qi.kind {
                        QueueItemKind::Starbase(_) | QueueItemKind::Scanner => {
                            skip_manual = true;
                        }
                        QueueItemKind::Ship(did) => {
                            if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
                                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                                let is_bomber = st.bomb_power > 0 || st.bomb_smart_pop > 0;
                                let is_frigate = d.hull == HullId::Frigate && st.is_armed();
                                let is_needed_fr = st.cargo_capacity > 0
                                    && st.mining_rate == 0
                                    && !st.can_colonize
                                    && freighters_total < 1;
                                let is_needed_col = st.can_colonize
                                    && view.owned_planets.len() < 3
                                    && colonizers_total < 2;
                                let is_needed_scout = !st.is_armed()
                                    && !is_bomber
                                    && !st.can_colonize
                                    && st.cargo_capacity == 0
                                    && ((enemy_worlds.is_empty() && scouts_total < 4)
                                        || (st.is_ramscoop
                                            && lr_scouts_total
                                                < if enemy_worlds.is_empty() { 3 } else { 2 }));
                                if is_bomber
                                    || is_frigate
                                    || is_needed_fr
                                    || is_needed_col
                                    || is_needed_scout
                                {
                                    skip_manual = true;
                                }
                            } else {
                                skip_manual = true;
                            }
                        }
                        _ => {}
                    }
                }
                if skip_manual {
                    continue;
                }

                let can_override_existing = view.owned_planets.len() >= 3
                    || colonizers_total >= 2
                    || !eff_q.iter().any(|it| !it.kind.is_auto());
                if !can_override_existing {
                    continue;
                }

                let bomber_cap = if warships_total >= 8 {
                    (warships_total / 3).min(20)
                } else {
                    0
                };
                let ship_item = if warships_total >= 8 && bombers_total < bomber_cap {
                    let chosen_bomber = bomber_designs
                        .iter()
                        .filter(|(_, st, _)| {
                            fits_dock(st.mass)
                                && p.surface.ironium >= st.cost.minerals.ironium
                                && p.surface.boranium >= st.cost.minerals.boranium
                                && p.surface.germanium >= st.cost.minerals.germanium
                        })
                        .max_by_key(|(d, st, bpow)| (st.is_ramscoop, *bpow, d.id));
                    if let Some((bm, b_st, _)) = chosen_bomber {
                        let afford_b = (bomber_cap - bombers_total)
                            .min(2)
                            .min(p.surface.ironium / b_st.cost.minerals.ironium.max(1))
                            .min(p.surface.boranium / b_st.cost.minerals.boranium.max(1))
                            .min(p.surface.germanium / b_st.cost.minerals.germanium.max(1))
                            .max(1);
                        bombers_total += afford_b;
                        Some(BuildQueueItem::new(QueueItemKind::Ship(bm.id), afford_b))
                    } else {
                        None
                    }
                } else {
                    None
                };

                let chosen_item = ship_item.or_else(|| {
                    if !fits_dock(f_stats.mass)
                        || p.surface.ironium < f_stats.cost.minerals.ironium
                        || p.surface.boranium < f_stats.cost.minerals.boranium
                        || p.surface.germanium < f_stats.cost.minerals.germanium
                    {
                        return None;
                    }
                    let batch = 4
                        .min(p.surface.ironium / f_stats.cost.minerals.ironium.max(1))
                        .min(p.surface.boranium / f_stats.cost.minerals.boranium.max(1))
                        .min(p.surface.germanium / f_stats.cost.minerals.germanium.max(1))
                        .clamp(1, 4);
                    warships_total += batch;
                    Some(BuildQueueItem::new(QueueItemKind::Ship(frig.id), batch))
                });
                let Some(item) = chosen_item else {
                    continue;
                };

                let mut next_q = vec![item];
                let existing_autos: Vec<BuildQueueItem> = eff_q
                    .iter()
                    .filter(|it| it.kind.is_auto())
                    .cloned()
                    .collect();
                if !existing_autos.is_empty() {
                    next_q.extend(existing_autos);
                } else if emp.race.prt != Prt::Ar {
                    next_q.push(BuildQueueItem::new(QueueItemKind::AutoFactory, 40));
                    next_q.push(BuildQueueItem::new(QueueItemKind::AutoMine, 40));
                }
                orders.planet_queues.insert(p.id, next_q);
                *micro_left = micro_left.saturating_sub(1);
            }
        }
        AiArchetype::PureEcoTurtle => {
            for p in &view.owned_planets {
                if *micro_left == 0 || p.defenses >= 35 || p.factories < 16 {
                    continue;
                }
                let mut q = orders
                    .planet_queues
                    .get(&p.id)
                    .cloned()
                    .unwrap_or_else(|| p.queue.clone());
                if !q.iter().any(|it| it.kind == QueueItemKind::AutoDefense) {
                    q.push(BuildQueueItem::new(QueueItemKind::AutoDefense, 10));
                    orders.planet_queues.insert(p.id, q);
                    *micro_left = micro_left.saturating_sub(1);
                }
            }
        }
        AiArchetype::PacketSpamCheese if emp.race.prt == Prt::Pp => {
            for p in &view.owned_planets {
                if *micro_left == 0 || p.surface.total() < 150 {
                    continue;
                }
                let driver = p.starbase.and_then(|sbid| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == sbid)
                        .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).driver_warp)
                });
                if let Some(dw) = driver.filter(|&w| w > 0) {
                    let target_ew = enemy_worlds.iter().max_by_key(|ew| {
                        let d = ((ew.x - p.x).powi(2) + (ew.y - p.y).powi(2)).sqrt() as i32;
                        let sb_pen = if ew.intel.as_ref().is_some_and(|i| i.has_starbase) {
                            500
                        } else {
                            0
                        };
                        let pop = ew
                            .intel
                            .as_ref()
                            .and_then(|i| i.estimated_pop)
                            .unwrap_or(20_000) as i32
                            / 1000;
                        pop * 3 - d - sb_pen
                    });
                    if let Some(ew) = target_ew {
                        orders
                            .planet_packet_orders
                            .insert(p.id, (Some(ew.id), (dw + 3).min(13)));
                        if p.factories >= 20 && p.surface.ironium >= 160 {
                            let mut q = orders
                                .planet_queues
                                .get(&p.id)
                                .cloned()
                                .unwrap_or_else(|| p.queue.clone());
                            let has_pkt = q.iter().any(|it| {
                                matches!(
                                    it.kind,
                                    QueueItemKind::PacketMixed
                                        | QueueItemKind::PacketIronium
                                        | QueueItemKind::PacketBoranium
                                        | QueueItemKind::PacketGermanium
                                )
                            });
                            if !has_pkt {
                                let kind = if p.surface.ironium >= 180
                                    && p.surface.boranium >= 150
                                    && p.surface.germanium >= 150
                                {
                                    QueueItemKind::PacketMixed
                                } else {
                                    QueueItemKind::PacketIronium
                                };
                                let idx =
                                    q.iter().position(|it| it.kind.is_auto()).unwrap_or(q.len());
                                q.insert(idx, BuildQueueItem::new(kind, 1));
                                orders.planet_queues.insert(p.id, q);
                            }
                        }
                        *micro_left = micro_left.saturating_sub(1);
                    }
                }
            }
        }
        AiArchetype::MineWallCheese if emp.race.prt == Prt::Sd => {
            if let Some(ml) = emp.designs.iter().find(|d| {
                !compute_design_stats_for_race(d, &emp.tech, &emp.race)
                    .mine_layers
                    .is_empty()
            }) {
                let ml_owned: u32 = view
                    .owned_fleets
                    .iter()
                    .flat_map(|f| f.ships.get(&ml.id))
                    .sum();
                let ml_cap = (view.owned_planets.len() as u32).clamp(2, 4);
                for p in &view.owned_planets {
                    if *micro_left == 0
                        || ml_owned >= ml_cap
                        || p.starbase.is_none()
                        || p.factories < 18
                        || p.surface.ironium < 40
                        || p.surface.germanium < 20
                        || has_manual_order(p, orders)
                    {
                        continue;
                    }
                    let mut q = orders
                        .planet_queues
                        .get(&p.id)
                        .cloned()
                        .unwrap_or_else(|| p.queue.clone());
                    let idx = q.iter().position(|it| it.kind.is_auto()).unwrap_or(q.len());
                    q.insert(idx, BuildQueueItem::new(QueueItemKind::Ship(ml.id), 1));
                    orders.planet_queues.insert(p.id, q);
                    *micro_left = micro_left.saturating_sub(1);
                    break;
                }
            }
        }
        _ => {}
    }
}

/// Dispatches non-AR freighter/transport ships to ground-invade unguarded enemy worlds (`has_starbase == false`).
#[allow(clippy::too_many_arguments)]
pub fn try_troop_invasion_t4(
    f: &Fleet,
    view: &PlayerView,
    enemy_worlds: &[&PlanetReportView],
    ctx: &TacticalContext,
    hostile_mfs: &[&Minefield],
    claimed_targets: &mut BTreeSet<PlanetId>,
    is_expert: bool,
    orders: &mut EmpireOrders,
) -> bool {
    let emp = &view.empire;
    if emp.race.prt == Prt::Ar || view.owned_planets.is_empty() {
        return false;
    }
    let max_pop_target = if is_expert { 130_000 } else { 85_000 };
    let free_kt = fleet_cargo_capacity(f, emp).saturating_sub(fleet_used_cargo(f));
    let can_defeat_pop = |ew: &PlanetReportView, troops: u32| -> bool {
        let def = ew
            .intel
            .as_ref()
            .and_then(|i| i.estimated_pop)
            .unwrap_or(40_000);
        let has_defenses = ew
            .intel
            .as_ref()
            .and_then(|i| i.defenses)
            .is_some_and(|d| d > 0);
        if has_defenses {
            false
        } else {
            troops >= def.saturating_add(def / 5).saturating_add(1_500)
        }
    };
    let inv_target = enemy_worlds
        .iter()
        .filter(|ew| {
            !claimed_targets.contains(&ew.id)
                && ew.intel.as_ref().is_some_and(|i| {
                    !i.has_starbase
                        && !i.is_orbital_colony
                        && i.defenses.unwrap_or(0) == 0
                        && i.estimated_pop.unwrap_or(40_000) <= max_pop_target
                })
                && !area_has_armed_enemy(ctx, ew.x, ew.y, 25.0)
                && if f.cargo_colonists >= 2_500 {
                    !is_expert || can_defeat_pop(ew, f.cargo_colonists)
                } else {
                    can_defeat_pop(ew, free_kt.saturating_mul(100))
                }
        })
        .min_by_key(|ew| ((ew.x - f.x).powi(2) + (ew.y - f.y).powi(2)) as i32)
        .copied();
    let Some(target) = inv_target else {
        return false;
    };

    let dist = ((target.x - f.x).powi(2) + (target.y - f.y).powi(2)).sqrt();
    if dist > 450.0 {
        return false;
    }

    if f.cargo_colonists >= 2_500 {
        claimed_targets.insert(target.id);
        let w = safe_fuel_warp_spatial(
            f,
            emp,
            hostile_mfs,
            &ctx.mine_grid,
            (target.x, target.y),
            ai_t1::fleet_ideal_warp(f, emp).min(8),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: target.x,
                y: target.y,
                planet_id: Some(target.id),
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::UnloadAll,
            }],
        );
        return true;
    }

    if free_kt < 25 {
        return false;
    }
    let est_def = target
        .intel
        .as_ref()
        .and_then(|i| i.estimated_pop)
        .unwrap_or(40_000);
    let desired_troops = est_def
        .saturating_add(est_def / 4)
        .saturating_add(2_000)
        .clamp(4_000, 150_000);
    if let Some(donor) = view
        .owned_planets
        .iter()
        .find(|p| (p.x - f.x).abs() < 0.5 && (p.y - f.y).abs() < 0.5 && p.population >= 60_000)
    {
        let take = (donor.population - 40_000)
            .min(free_kt * 100)
            .min(desired_troops);
        if take >= 2_500 && can_defeat_pop(target, take) {
            orders.fleet_ops.push(FleetOp::TransferCargo {
                fleet_id: f.id,
                planet_id: donor.id,
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: take as i32,
            });
            return true;
        }
    }
    false
}

/// Checks if any scanned enemy fleet threatens an owned colony within radius and returns the
/// highest-priority target `ScannedFleet` to intercept.
pub fn find_colony_defender_target_t4<'a>(
    f: &Fleet,
    view: &'a PlayerView,
    ctx: &TacticalContext,
    is_expert: bool,
) -> Option<&'a ScannedFleet> {
    let emp = &view.empire;
    let own_fleet_pwr = estimate_owned_fleet_power(f, emp);
    let is_ar = emp.race.prt == Prt::Ar;
    let threat_r = if is_ar {
        if is_expert {
            165.0
        } else {
            130.0
        }
    } else if is_expert {
        155.0
    } else {
        120.0
    };
    let intercept_r = if is_ar {
        if is_expert {
            220.0
        } else {
            175.0
        }
    } else if is_expert {
        210.0
    } else {
        165.0
    };
    let mut best: Option<(i32, &'a ScannedFleet)> = None;
    let mut scan_def_colony = |cx: f32, cy: f32, radius: f32, score_bias: i32| {
        ctx.fleet_grid
            .for_each_within(cx, cy, radius, |_, _, &(sf_idx, pwr)| {
                if let Some(sf) = view.scanned_fleets.get(sf_idx) {
                    if is_ally_empire(view, sf.owner) {
                        return;
                    }
                    let bmb_cnt = scanned_fleet_bomber_count(sf, emp);
                    if pwr == 0 && bmb_cnt == 0 {
                        return;
                    }
                    if is_ar {
                        if own_fleet_pwr * 5 < pwr * 4 && f.total_ships() < 8 {
                            return;
                        }
                    } else if own_fleet_pwr * 5 < pwr * 4 && f.total_ships() < 6 {
                        return;
                    }
                    let d = ((sf.x - f.x).powi(2) + (sf.y - f.y).powi(2)).sqrt();
                    if is_ar
                        && bmb_cnt == 0
                        && f.total_ships() >= 14
                        && pwr * 5 < own_fleet_pwr
                        && (sf.x - cx).hypot(sf.y - cy) > 105.0
                    {
                        return;
                    }
                    let eff_pwr = if pwr > 0 {
                        pwr
                    } else {
                        bmb_cnt.saturating_mul(160)
                    };
                    if d <= intercept_r {
                        let score = d as i32 - (eff_pwr as i32 / 8) + score_bias;
                        if best.is_none_or(|b| score < b.0) {
                            best = Some((score, sf));
                        }
                    }
                }
            });
    };
    for p in &view.owned_planets {
        scan_def_colony(p.x, p.y, threat_r, 0);
    }
    for pr in &view.planet_reports {
        if pr
            .intel
            .as_ref()
            .and_then(|i| i.owner)
            .is_some_and(|o| is_teammate_empire(view, o))
        {
            scan_def_colony(pr.x, pr.y, 65.0, 30);
        }
    }
    best.map(|(_, sf)| sf)
}

/// Chooses `Kite` only when the fleet's dominant weapon DPS comes from long-range torpedoes;
/// beam/sapper brawlers always use `MaximizeDamage` so they close to firing range.
pub fn choose_fleet_battle_tactic(f: &Fleet, emp: &Empire) -> BattleTactic {
    let didx = DesignIndex::new(emp);
    choose_fleet_battle_tactic_with_index(f, &didx)
}

pub fn choose_fleet_battle_tactic_for_view(
    f: &Fleet,
    view: &PlayerView,
    didx: &DesignIndex<'_>,
) -> BattleTactic {
    if view.empire.race.prt == Prt::Ar {
        crate::ar_vcr::choose_ar_fleet_battle_tactic(f, view, didx)
    } else {
        choose_fleet_battle_tactic_with_index(f, didx)
    }
}

pub fn choose_fleet_battle_tactic_with_index(f: &Fleet, didx: &DesignIndex<'_>) -> BattleTactic {
    let mut torp_dps = 0u64;
    let mut beam_dps = 0u64;
    for (&did, &cnt) in &f.ships {
        if cnt == 0 {
            continue;
        }
        if let Some(cd) = didx.get(did) {
            for w in &cd.stats.weapons {
                let w_dps = (w.damage_per_shot as u64)
                    .saturating_mul(w.count as u64)
                    .saturating_mul(cnt as u64);
                if w.is_torpedo && w.range >= 4 {
                    torp_dps += w_dps;
                } else {
                    beam_dps += w_dps;
                }
            }
        }
    }
    let total = torp_dps + beam_dps;
    if total > 0 && torp_dps * 10 >= total * 6 {
        BattleTactic::Kite
    } else {
        BattleTactic::MaximizeDamage
    }
}

pub struct CombatDispatchArgs<'a> {
    pub is_armed: bool,
    pub has_bombs: bool,
    pub enemy_worlds: &'a [&'a PlanetReportView],
    pub gated_planets: &'a [GatedPlanet],
    pub hostile_mfs: &'a [&'a Minefield],
}

/// Evaluates whether a combat fleet should scramble to defend, rally to a frontier Starbase hub until
/// power exceeds `target_threat * aggression_power_ratio`, or strike an enemy colony (with bomber escort).
pub fn dispatch_combat_fleet_t4(
    f: &Fleet,
    view: &PlayerView,
    profile: &AiProfile,
    args: &CombatDispatchArgs<'_>,
    ctx: &TacticalContext,
    merged_away: &mut BTreeSet<FleetId>,
    orders: &mut EmpireOrders,
) -> bool {
    let didx = DesignIndex::new(&view.empire);
    dispatch_combat_fleet_t4_with_index(f, view, profile, &didx, args, ctx, merged_away, orders)
}

#[derive(Default)]
struct AssignedTargetLoads {
    power: BTreeMap<PlanetId, u32>,
    warships: BTreeMap<PlanetId, u32>,
    bombers: BTreeMap<PlanetId, u32>,
}

fn compute_assigned_target_loads_t4(
    self_fleet_id: FleetId,
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    enemy_worlds_len: usize,
    merged_away: &BTreeSet<FleetId>,
    orders: &EmpireOrders,
) -> AssignedTargetLoads {
    let mut loads = AssignedTargetLoads::default();
    if profile.difficulty < AiDifficulty::Standard || enemy_worlds_len < 2 {
        return loads;
    }
    for other in &view.owned_fleets {
        if other.id == self_fleet_id || merged_away.contains(&other.id) {
            continue;
        }
        let wps = orders
            .fleet_waypoints
            .get(&other.id)
            .unwrap_or(&other.waypoints);
        let Some(pid) = wps.last().and_then(|w| w.planet_id) else {
            continue;
        };
        let mut o_warships = 0u32;
        let mut o_bomber_ships = 0u32;
        for (&did, &c) in &other.ships {
            if c == 0 {
                continue;
            }
            if let Some(cd) = didx.get(did) {
                if cd.stats.is_armed() && cd.stats.mine_layers.is_empty() {
                    o_warships = o_warships.saturating_add(c);
                }
                if cd.is_bomber {
                    o_bomber_ships = o_bomber_ships.saturating_add(c);
                }
            }
        }
        if o_warships > 0 {
            let pwr = estimate_owned_fleet_power_with_index(other, didx);
            *loads.power.entry(pid).or_insert(0) += pwr;
            *loads.warships.entry(pid).or_insert(0) += o_warships;
        }
        if o_bomber_ships > 0 {
            *loads.bombers.entry(pid).or_insert(0) += o_bomber_ships;
        }
    }
    loads
}

#[allow(clippy::too_many_arguments)]
fn try_defensive_scramble_t4(
    f: &Fleet,
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    args: &CombatDispatchArgs<'_>,
    ctx: &TacticalContext,
    tactic: BattleTactic,
    min_def_ships: u32,
    merged_away: &BTreeSet<FleetId>,
    orders: &mut EmpireOrders,
) -> bool {
    let emp = &view.empire;
    if profile.difficulty < AiDifficulty::Standard
        || !args.is_armed
        || args.has_bombs
        || f.total_ships() == 0
        || (profile.archetype == AiArchetype::FrigateRushCheese && view.year <= 2450)
    {
        return false;
    }
    let Some(threat_sf) =
        find_colony_defender_target_t4(f, view, ctx, profile.difficulty == AiDifficulty::Expert)
    else {
        return false;
    };
    let threat_pwr = estimate_scanned_fleet_power(threat_sf, emp);
    let bomber_cnt = scanned_fleet_bomber_count(threat_sf, emp);
    let is_unarmed_bombers = threat_pwr == 0 && bomber_cnt > 0;
    if !is_unarmed_bombers && f.total_ships() < min_def_ships {
        return false;
    }
    let mut already_cnt = 0usize;
    let mut already_pwr = 0u32;
    for other in &view.owned_fleets {
        if other.id == f.id || merged_away.contains(&other.id) {
            continue;
        }
        let wps = orders
            .fleet_waypoints
            .get(&other.id)
            .unwrap_or(&other.waypoints);
        if wps
            .iter()
            .any(|wp| wp.target_fleet_id == Some(threat_sf.id))
        {
            already_cnt += 1;
            already_pwr =
                already_pwr.saturating_add(estimate_owned_fleet_power_with_index(other, didx));
        }
    }
    let def_own_pwr = estimate_owned_fleet_power_with_index(f, didx);
    let near_radius = if is_unarmed_bombers { 120.0 } else { 35.0 };
    let near_any_friendly = view
        .owned_planets
        .iter()
        .any(|p| (p.x - threat_sf.x).hypot(p.y - threat_sf.y) <= near_radius)
        || view.planet_reports.iter().any(|pr| {
            pr.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| is_teammate_empire(view, o))
                && (pr.x - threat_sf.x).hypot(pr.y - threat_sf.y) <= near_radius
        });
    let overkill_pest_chase = if is_unarmed_bombers {
        f.total_ships() >= 30 && !args.enemy_worlds.is_empty() && !near_any_friendly
    } else {
        f.total_ships() >= 30
            && def_own_pwr > threat_pwr.saturating_mul(6)
            && !args.enemy_worlds.is_empty()
            && !near_any_friendly
    };
    let already_covered = if is_unarmed_bombers {
        already_cnt >= 1
    } else {
        already_cnt >= 2 || already_pwr >= threat_pwr.saturating_mul(2)
    };
    if overkill_pest_chase || already_covered {
        return false;
    }
    let desired_w = ai_t1::fleet_ideal_warp(f, emp);
    let mut effective_tactic = tactic;
    let mut should_anchor_sb = (emp.race.prt == Prt::Ar
        || (profile.difficulty >= AiDifficulty::Hard && view.year >= 2425))
        && def_own_pwr.saturating_add(already_pwr).saturating_mul(10)
            < threat_pwr.saturating_mul(8);
    if emp.race.prt == Prt::Ar && profile.difficulty >= AiDifficulty::Hard {
        let mut my_mobile: Vec<(ShipDesign, u32, u32)> = Vec::new();
        let mut push_fleet = |fl: &Fleet| {
            for (&did, &cnt) in &fl.ships {
                if cnt == 0 {
                    continue;
                }
                if let Some(cd) = didx.get(did) {
                    if !cd.hull_spec.is_starbase
                        && cd.stats.is_armed()
                        && cd.stats.mine_layers.is_empty()
                    {
                        let dmg = fl.armor_damage.get(&did).copied().unwrap_or(0);
                        my_mobile.push((cd.design.clone(), cnt, dmg));
                    }
                }
            }
        };
        push_fleet(f);
        for other in &view.owned_fleets {
            if other.id == f.id || merged_away.contains(&other.id) {
                continue;
            }
            let co_located_idle = (other.x - f.x).abs() < 0.5
                && (other.y - f.y).abs() < 0.5
                && other.cargo_colonists == 0
                && !orders.fleet_waypoints.contains_key(&other.id)
                && other.waypoints.is_empty();
            let allied_interceptor = orders
                .fleet_waypoints
                .get(&other.id)
                .unwrap_or(&other.waypoints)
                .iter()
                .any(|wp| wp.target_fleet_id == Some(threat_sf.id));
            if !co_located_idle && !allied_interceptor {
                continue;
            }
            push_fleet(other);
        }

        let mut opp_mobile: Vec<(ShipDesign, u32)> = Vec::new();
        for (d, cnt) in &threat_sf.ships_by_design {
            if *cnt > 0 && !hull_spec(d.hull).is_starbase {
                opp_mobile.push((d.clone(), *cnt));
            }
        }
        let mut ar_tactic = crate::ar_vcr::choose_ar_fleet_battle_tactic_for_target(
            f,
            view,
            didx,
            Some((threat_sf.x, threat_sf.y)),
            false,
        );
        if !opp_mobile.is_empty() {
            let comb_own = def_own_pwr.saturating_add(already_pwr);
            if comb_own >= threat_pwr.saturating_mul(4) {
                should_anchor_sb = false;
            } else if comb_own.saturating_mul(4) < threat_pwr {
                should_anchor_sb = true;
            } else if let Some(v) = crate::ar_vcr::evaluate_ar_engagement_vcr(
                emp,
                &my_mobile,
                None,
                &opp_mobile,
                None,
                ar_tactic,
                true,
            ) {
                if v.should_engage {
                    ar_tactic = v.best_tactic;
                    should_anchor_sb = false;
                } else {
                    should_anchor_sb = true;
                }
            } else {
                should_anchor_sb = comb_own < threat_pwr;
            }
        } else {
            should_anchor_sb = def_own_pwr.saturating_add(already_pwr) < threat_pwr;
        }
        effective_tactic = ar_tactic;
    }
    let ar_anchor_sb = if should_anchor_sb {
        if emp.race.prt == Prt::Ar {
            view.owned_planets
                .iter()
                .filter(|p| {
                    ai_t1::planet_has_unlimited_dock(p, emp)
                        && p.starbase
                            .and_then(|sbid| didx.get(sbid))
                            .is_some_and(|cd| cd.stats.is_armed())
                })
                .min_by_key(|p| ((p.x - threat_sf.x).powi(2) + (p.y - threat_sf.y).powi(2)) as i32)
                .or_else(|| {
                    view.owned_planets
                        .iter()
                        .filter(|p| ai_t1::planet_has_unlimited_dock(p, emp))
                        .min_by_key(|p| {
                            ((p.x - threat_sf.x).powi(2) + (p.y - threat_sf.y).powi(2)) as i32
                        })
                })
        } else {
            view.owned_planets
                .iter()
                .filter(|p| p.starbase.is_some())
                .min_by_key(|p| ((p.x - threat_sf.x).powi(2) + (p.y - threat_sf.y).powi(2)) as i32)
        }
    } else {
        None
    };
    let (dst_xy, dst_pid, dst_fid) = if let Some(ap) = ar_anchor_sb {
        if (ap.x - f.x).hypot(ap.y - f.y) < 0.5 {
            return true;
        }
        ((ap.x, ap.y), Some(ap.id), None)
    } else {
        ((threat_sf.x, threat_sf.y), None, Some(threat_sf.id))
    };
    let w = safe_fuel_warp_spatial(f, emp, args.hostile_mfs, &ctx.mine_grid, dst_xy, desired_w);
    let mut wps = Vec::new();
    if let Some(gwp) = try_stargate_shortcut_t3(f, emp, dst_xy, args.gated_planets) {
        wps.push(gwp);
    }
    wps.push(Waypoint {
        x: dst_xy.0,
        y: dst_xy.1,
        planet_id: dst_pid,
        target_fleet_id: dst_fid,
        warp: w,
        task: WaypointTask::None,
    });
    orders.fleet_waypoints.insert(f.id, wps);
    orders.fleet_battle_plans.insert(
        f.id,
        BattlePlan {
            primary: if is_unarmed_bombers {
                TargetPriority::BombersFreighters
            } else {
                TargetPriority::ArmedShips
            },
            secondary: TargetPriority::Any,
            tactic: effective_tactic,
            disengage_round: if profile.difficulty == AiDifficulty::Expert {
                7
            } else {
                5
            },
            allow_mine_sweep: true,
        },
    );
    true
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_combat_fleet_t4_with_index(
    f: &Fleet,
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    args: &CombatDispatchArgs<'_>,
    ctx: &TacticalContext,
    merged_away: &mut BTreeSet<FleetId>,
    orders: &mut EmpireOrders,
) -> bool {
    if merged_away.contains(&f.id) {
        return false;
    }
    let emp = &view.empire;
    let CombatDispatchArgs {
        is_armed,
        has_bombs,
        enemy_worlds,
        gated_planets,
        hostile_mfs,
    } = *args;
    let tactic = choose_fleet_battle_tactic_for_view(f, view, didx);
    let rush_alarm = profile.difficulty >= AiDifficulty::Standard
        && ai_t1::early_rush_alarm_radius(
            view,
            if profile.difficulty == AiDifficulty::Expert {
                180.0
            } else {
                160.0
            },
        );
    let min_def_ships = if rush_alarm && view.year < 2425 {
        1
    } else if profile.difficulty >= AiDifficulty::Hard && view.year >= 2450 && !rush_alarm {
        6
    } else {
        2
    };

    // 1. Defensive scramble against scanned enemy fleets threatening our colonies (Standard+ & Cheeses).
    if try_defensive_scramble_t4(
        f,
        view,
        profile,
        didx,
        args,
        ctx,
        tactic,
        min_def_ships,
        merged_away,
        orders,
    ) {
        return true;
    }

    // 1b. Opportunistic Frigate Raider Intercept: hunt exposed enemy scouts, colonizers, freighters,
    //     or outgunned patrols within 120 ly even before discovering an enemy colony.
    if profile.archetype == AiArchetype::FrigateRushCheese
        && is_armed
        && !has_bombs
        && f.total_ships() >= profile.min_warship_stack_size
        && ai_t1::fleet_ideal_warp(f, emp) >= 5
        && (fleet_has_ramscoop(f, emp) || f.fuel >= 40)
    {
        let raider_own_pwr = estimate_owned_fleet_power_with_index(f, didx);
        let prey = view
            .scanned_fleets
            .iter()
            .filter_map(|sf| {
                if !is_hostile_empire(view, sf.owner) || sf.total_ships == 0 {
                    return None;
                }
                let dist = (sf.x - f.x).hypot(sf.y - f.y);
                if dist > 120.0 {
                    return None;
                }
                let already_claimed = view.owned_fleets.iter().any(|of| {
                    of.id != f.id
                        && !merged_away.contains(&of.id)
                        && orders
                            .fleet_waypoints
                            .get(&of.id)
                            .unwrap_or(&of.waypoints)
                            .iter()
                            .any(|w| w.target_fleet_id == Some(sf.id))
                });
                if already_claimed {
                    return None;
                }
                let near_enemy_sb = f.total_ships() < 16
                    && enemy_worlds.iter().any(|ew| {
                        ew.intel.as_ref().is_some_and(|i| i.has_starbase)
                            && (ew.x - sf.x).hypot(ew.y - sf.y) <= 8.0
                    });
                if near_enemy_sb {
                    return None;
                }
                let sf_pwr = estimate_scanned_fleet_power(sf, emp);
                if raider_own_pwr < sf_pwr.saturating_mul(11) / 10 {
                    return None;
                }
                Some((sf, sf_pwr, dist as i32))
            })
            .min_by_key(|&(_, sf_pwr, dist)| (sf_pwr > 0, dist));
        if let Some((sf, _, _)) = prey {
            let desired_w = if fleet_free_warp(f, emp) >= 6 {
                ai_t1::fleet_ideal_warp(f, emp).max(7)
            } else {
                ai_t1::fleet_ideal_warp(f, emp)
            };
            let w = safe_fuel_warp_spatial(
                f,
                emp,
                hostile_mfs,
                &ctx.mine_grid,
                (sf.x, sf.y),
                desired_w,
            );
            let mut wps = Vec::new();
            if let Some(gwp) = try_stargate_shortcut_t3(f, emp, (sf.x, sf.y), gated_planets) {
                wps.push(gwp);
            }
            wps.push(Waypoint {
                x: sf.x,
                y: sf.y,
                planet_id: None,
                target_fleet_id: Some(sf.id),
                warp: w,
                task: WaypointTask::None,
            });
            orders.fleet_waypoints.insert(f.id, wps);
            orders.fleet_battle_plans.insert(
                f.id,
                BattlePlan {
                    primary: TargetPriority::Any,
                    secondary: TargetPriority::ArmedShips,
                    tactic: BattleTactic::MaximizeDamage,
                    disengage_round: 6,
                    allow_mine_sweep: true,
                },
            );
            return true;
        }
    }

    if enemy_worlds.is_empty() {
        return false;
    }

    // 2. Pick best strike target: raid soft un-starbased colonies first; respect cloaked rear raids,
    // regional sectors on Large/Huge maps, multi-front overkill spreading, and 15% target stickiness.
    let large_map = view.width >= 1200.0;
    let has_ram = fleet_has_ramscoop(f, emp);
    let own_power = estimate_owned_fleet_power_with_index(f, didx);
    // Only treat small cloaked detachments or unescorted cloaked bombers as starbase-averse stealth raiders;
    // capital SS battlefleets (>10 ships) must siege enemy starbase hubs to finish games.
    let stealth_raider = sim_core::visibility::fleet_cloak_pct(f, emp) >= 50.0
        && (f.total_ships() <= 10 || !is_armed);
    let assigned = compute_assigned_target_loads_t4(
        f.id,
        view,
        profile,
        didx,
        enemy_worlds.len(),
        merged_away,
        orders,
    );
    let assigned_power_by_planet = assigned.power;
    let assigned_warships_by_planet = assigned.warships;
    let assigned_bombers_by_planet = assigned.bombers;
    let packet_senders: BTreeSet<u32> = if profile.difficulty == AiDifficulty::Expert {
        view.visible_packets
            .iter()
            .filter(|pk| is_hostile_empire(view, pk.owner))
            .map(|pk| pk.owner)
            .collect()
    } else {
        BTreeSet::new()
    };
    let cloak_pct = sim_core::visibility::fleet_cloak_pct(f, emp);
    let is_stealth_bomber = cloak_pct >= 75.0;
    let has_free_bomber = view.owned_fleets.iter().any(|of| {
        if merged_away.contains(&of.id) {
            return false;
        }
        let has_bmb = of
            .ships
            .iter()
            .any(|(&did, &c)| c > 0 && didx.get(did).is_some_and(|cd| cd.is_bomber));
        if !has_bmb {
            return false;
        }
        let wps = orders.fleet_waypoints.get(&of.id).unwrap_or(&of.waypoints);
        !wps.last().is_some_and(|w| {
            w.task == WaypointTask::Bombard
                && w.planet_id.is_some_and(|pid| {
                    enemy_worlds
                        .iter()
                        .any(|ew| ew.id == pid && ew.intel.as_ref().is_none_or(|i| !i.has_starbase))
                })
        })
    });
    let score_target = |ew: &PlanetReportView| -> i32 {
        let dist_f = ((ew.x - f.x).powi(2) + (ew.y - f.y).powi(2)).sqrt();
        let dist = if stealth_raider {
            (dist_f * 0.55) as i32
        } else {
            dist_f as i32
        };
        // Slow bombers waste decades on long hauls, so distance outweighs the guarded-world bonus.
        let dist = if profile.sustained_bombing && has_bombs {
            dist * 4
        } else {
            dist
        };
        let regional_pen = if large_map && dist_f > 450.0 {
            ((dist_f - 450.0) * 1.8) as i32
        } else {
            0
        };
        let raw_threat = estimate_enemy_planet_threat_for_tier(ew, ctx, profile.difficulty);
        let threat = raw_threat as i32;
        let def_ew = ew
            .intel
            .as_ref()
            .and_then(|i| i.defenses)
            .unwrap_or(0)
            .saturating_mul(4);
        let space_ew = raw_threat.saturating_sub(def_ew);
        let has_sb = ew.intel.as_ref().is_some_and(|i| i.has_starbase);
        let ew_has_guard = view.owned_fleets.iter().any(|of| {
            of.id != f.id
                && (of.x - ew.x).abs() < 0.5
                && (of.y - ew.y).abs() < 0.5
                && of.ships.iter().any(|(&did, &c)| {
                    c > 0
                        && didx.get(did).is_some_and(|cd| {
                            cd.stats.is_armed() && cd.stats.mine_layers.is_empty()
                        })
                })
        }) || view.scanned_fleets.iter().any(|sf| {
            is_teammate_empire(view, sf.owner)
                && (sf.x - ew.x).abs() < 0.5
                && (sf.y - ew.y).abs() < 0.5
                && estimate_scanned_fleet_power(sf, emp) > 0
        });
        let siege_ready_sb = is_armed && has_sb && own_power >= raw_threat.saturating_mul(13) / 10;
        let siege_ready_pkt = profile.difficulty == AiDifficulty::Expert
            && !packet_senders.is_empty()
            && has_sb
            && own_power >= raw_threat.saturating_mul(12) / 10;
        let sb_pen = if has_sb {
            let base = if profile.archetype == AiArchetype::FrigateRushCheese
                && is_armed
                && !has_bombs
            {
                if f.total_ships() >= 16 {
                    -300
                } else {
                    1200 + if stealth_raider { 920 } else { 480 }
                }
            } else if stealth_raider {
                920
            } else if siege_ready_sb {
                if is_armed && !has_bombs {
                    -150
                } else {
                    220
                }
            } else {
                480
            };
            if siege_ready_pkt {
                let owner_match = ew
                    .intel
                    .as_ref()
                    .and_then(|i| i.owner)
                    .is_some_and(|o| packet_senders.contains(&o));
                if owner_match {
                    base / 2 - 180
                } else {
                    base / 2
                }
            } else {
                base
            }
        } else {
            0
        };
        let fuel_pen = if large_map && !has_ram && fleet_leg_fuel(f, emp, 5, dist_f) > f.fuel {
            600
        } else {
            0
        };
        let assigned_bmb = assigned_bombers_by_planet.get(&ew.id).copied().unwrap_or(0);
        let assigned_esc = assigned_warships_by_planet
            .get(&ew.id)
            .copied()
            .unwrap_or(0);
        let overkill_pen = if is_armed {
            let assigned_pwr = assigned_power_by_planet.get(&ew.id).copied().unwrap_or(0);
            let assigned_ships = assigned_esc;
            let overkill_thresh = if has_sb {
                raw_threat.saturating_mul(2).saturating_add(450)
            } else {
                raw_threat.saturating_mul(15) / 10 + 180
            };
            let min_overkill_ships = if profile.archetype == AiArchetype::FrigateRushCheese && !has_sb
            {
                8
            } else if emp.race.prt == Prt::Ar {
                if has_sb {
                    48
                } else {
                    32
                }
            } else {
                24
            };
            if assigned_ships >= min_overkill_ships && assigned_pwr >= overkill_thresh {
                1400
            } else {
                0
            }
        } else if has_bombs {
            if assigned_bmb >= 6 && enemy_worlds.len() >= 3 {
                1200
            } else {
                0
            }
        } else {
            0
        };
        // Break the Warship-vs-Bomber deadlock:
        // - Unescorted bombers seek already-guarded undefended enemy orbits (-700) and avoid
        //   unsafe/SB targets (+3000) so one close guarded world never freezes all bombers at home.
        // - Pure warships already sitting over an undefended empty enemy world with no inbound
        //   bomber (or duplicate guard) move on when real hostile targets exist.
        let bomber_safety_adj =
            if !is_armed && has_bombs && profile.difficulty >= AiDifficulty::Standard {
                let safe_here = !has_sb
                    && space_ew <= 25
                    && if is_stealth_bomber {
                        ew_has_guard || !area_has_armed_enemy(ctx, ew.x, ew.y, 20.0)
                    } else if emp.race.prt == Prt::Ar {
                        ew_has_guard
                            || !area_has_armed_enemy(ctx, ew.x, ew.y, 90.0)
                            || (assigned_esc >= 6 && !area_has_armed_enemy(ctx, ew.x, ew.y, 45.0))
                    } else {
                        ew_has_guard
                            || !area_has_armed_enemy(ctx, ew.x, ew.y, 95.0)
                            || (assigned_esc >= 4 && !area_has_armed_enemy(ctx, ew.x, ew.y, 50.0))
                    };
                if !safe_here {
                    3000
                } else if ew_has_guard && assigned_bmb == 0 {
                    -700
                } else {
                    0
                }
            } else if is_armed && !has_bombs && !has_sb && space_ew <= 25 {
                let at_ew = (f.x - ew.x).abs() < 0.5 && (f.y - ew.y).abs() < 0.5;
                if ew_has_guard {
                    2200
                } else if at_ew
                    && enemy_worlds.len() > 1
                    && ((assigned_bmb == 0 && (!has_free_bomber || f.total_ships() >= 8))
                        || (!area_has_armed_enemy(ctx, ew.x, ew.y, 95.0)
                            && f.total_ships() >= 12))
                {
                    6000
                } else {
                    0
                }
            } else {
                0
            };
        // Prioritize high-population core worlds once undefended by a starbase (or when siege-ready)
        // so fleets cripple enemy production instead of playing whack-a-mole with 3k-pop outposts.
        let est_pop = ew.intel.as_ref().and_then(|i| i.estimated_pop).unwrap_or(0);
        let pop_bonus = if !has_sb || siege_ready_sb {
            (est_pop / 2_500).min(240) as i32
        } else {
            0
        };
        let threat_cost = if siege_ready_sb {
            (threat / 6).min(300)
        } else {
            threat * 2
        };
        dist + regional_pen + threat_cost + sb_pen + fuel_pen + overkill_pen + bomber_safety_adj
            - pop_bonus
    };
    let best_target = enemy_worlds
        .iter()
        .copied()
        .min_by_key(|ew| score_target(ew));
    let Some(best_ew) = best_target else {
        return false;
    };
    let sticky_ew = f
        .waypoints
        .first()
        .and_then(|w| w.planet_id)
        .and_then(|pid| enemy_worlds.iter().copied().find(|ew| ew.id == pid))
        .filter(|ew| score_target(ew).max(1) * 100 <= score_target(best_ew).max(1) * 115);
    let target = sticky_ew.unwrap_or(best_ew);

    let target_has_sb = target.intel.as_ref().is_some_and(|i| i.has_starbase);
    let target_threat = estimate_enemy_planet_threat_for_tier(target, ctx, profile.difficulty);
    let own_power = estimate_owned_fleet_power_with_index(f, didx);
    let at_friendly_hub = view
        .owned_planets
        .iter()
        .any(|p| p.starbase.is_some() && (p.x - f.x).abs() < 0.5 && (p.y - f.y).abs() < 0.5);
    let at_friendly_planet = view
        .owned_planets
        .iter()
        .any(|p| (p.x - f.x).abs() < 0.5 && (p.y - f.y).abs() < 0.5);
    let mut companion_warships: Vec<(FleetId, bool)> = Vec::new();
    let mut co_power = 0u32;
    let mut co_ships = 0u32;
    if profile.difficulty >= AiDifficulty::Standard && is_armed && at_friendly_planet {
        let f_cell = ((f.x * 2.0).round() as i32, (f.y * 2.0).round() as i32);
        let needed_siege_power = target_threat.saturating_mul(15) / 10;
        for other in &view.owned_fleets {
            let cur_ships = f.total_ships().saturating_add(co_ships);
            let cur_power = own_power.saturating_add(co_power);
            let merge_limit = if profile.archetype == AiArchetype::FrigateRushCheese
                && !target_has_sb
                && enemy_worlds
                    .iter()
                    .filter(|ew| !ew.intel.as_ref().is_some_and(|i| i.has_starbase))
                    .count()
                    >= 2
            {
                12
            } else if profile.archetype == AiArchetype::FrigateRushCheese {
                24
            } else {
                crate::ai_t1::MAX_WARSHIP_MERGE_STACK
            };
            if cur_ships >= merge_limit && cur_power >= needed_siege_power {
                break;
            }
            let already_merged_into_f = orders.fleet_ops.iter().any(|op| {
                matches!(
                    op,
                    FleetOp::Merge {
                        source_fleet_id,
                        target_fleet_id
                    } if *source_fleet_id == other.id && *target_fleet_id == f.id
                )
            });
            let o_cell = (
                (other.x * 2.0).round() as i32,
                (other.y * 2.0).round() as i32,
            );
            if other.id == f.id
                || (merged_away.contains(&other.id) && !already_merged_into_f)
                || orders.fleet_waypoints.contains_key(&other.id)
                || o_cell != f_cell
                || (other.x - f.x).abs() > 0.5
                || (other.y - f.y).abs() > 0.5
                || other.cargo_colonists > 0
                || other.total_ships() == 0
            {
                continue;
            }
            let (o_armed, o_bombs) =
                other
                    .ships
                    .iter()
                    .fold((false, false), |(a, b), (&did, &c)| {
                        if c == 0 {
                            return (a, b);
                        }
                        didx.get(did).map_or((a, b), |cd| {
                            (
                                a || ((cd.stats.is_armed() || cd.is_support_warship)
                                    && cd.stats.mine_layers.is_empty()),
                                b || cd.is_bomber,
                            )
                        })
                    });
            let joins_warships = o_armed && (!o_bombs || has_bombs);
            let joins_strike = o_bombs && profile.merged_strike_fleets;
            if joins_warships || joins_strike {
                co_power =
                    co_power.saturating_add(estimate_owned_fleet_power_with_index(other, didx));
                co_ships = co_ships.saturating_add(other.total_ships());
                companion_warships.push((other.id, already_merged_into_f));
            }
        }
    }
    let is_ar_hard = emp.race.prt == Prt::Ar && profile.difficulty >= AiDifficulty::Hard;
    let is_ar_armed = is_ar_hard && is_armed;
    let mut tactic = if is_ar_armed {
        crate::ar_vcr::choose_ar_fleet_battle_tactic_for_target(
            f,
            view,
            didx,
            Some((target.x, target.y)),
            target_has_sb,
        )
    } else {
        tactic
    };
    let stack_power = own_power.saturating_add(co_power);
    let stack_ships = f.total_ships().saturating_add(co_ships);
    let eff_target_threat = if target_has_sb && profile.difficulty >= AiDifficulty::Hard {
        let allow_kite_sb_discount = if is_ar_armed {
            if tactic != BattleTactic::Kite {
                false
            } else {
                let mut torp_r5_dps = 0u64;
                let mut tot_dps = 0u64;
                for (&did, &cnt) in &f.ships {
                    if cnt == 0 {
                        continue;
                    }
                    if let Some(cd) = didx.get(did) {
                        for w in &cd.stats.weapons {
                            let dps = (w.damage_per_shot as u64)
                                .saturating_mul(w.count as u64)
                                .saturating_mul(cnt as u64);
                            tot_dps += dps;
                            if w.is_torpedo && w.range >= 5 {
                                torp_r5_dps += dps;
                            }
                        }
                    }
                }
                tot_dps > 0 && torp_r5_dps * 10 >= tot_dps * 6
            }
        } else {
            tactic == BattleTactic::Kite
        };
        if allow_kite_sb_discount {
            (target_threat.saturating_mul(65)) / 100
        } else if ctx.year >= 2430 {
            (target_threat.saturating_mul(120)) / 100
        } else {
            target_threat
        }
    } else {
        target_threat
    };
    let req_ratio = if target_has_sb && profile.difficulty >= AiDifficulty::Hard {
        profile.aggression_power_ratio.max(1.38)
    } else {
        profile.aggression_power_ratio
    };
    let mass_break = if target_has_sb { 18 } else { 8 };
    let total_own_warships: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|of| of.ships.iter())
        .filter(|(&did, &c)| {
            c > 0
                && didx
                    .get(did)
                    .is_some_and(|cd| cd.stats.is_armed() && cd.stats.mine_layers.is_empty())
        })
        .map(|(_, &c)| c)
        .sum();
    let mut min_strike_ships = if profile.difficulty >= AiDifficulty::Hard && is_armed {
        if ctx.year >= 2475 && total_own_warships >= 60 {
            profile
                .min_warship_stack_size
                .max(if target_has_sb { 20 } else { 12 })
        } else if ctx.year >= 2475 && total_own_warships >= 28 {
            profile
                .min_warship_stack_size
                .max(if target_has_sb { 16 } else { 10 })
        } else if ctx.year >= 2445 && total_own_warships >= 16 {
            profile
                .min_warship_stack_size
                .max(if target_has_sb { 12 } else { 8 })
        } else {
            profile.min_warship_stack_size
        }
    } else {
        profile.min_warship_stack_size
    };
    let defense_threat = target
        .intel
        .as_ref()
        .and_then(|i| i.defenses)
        .unwrap_or(0)
        .saturating_mul(4);
    let space_threat = target_threat.saturating_sub(defense_threat);

    let mut nearby_enemy_ships = 0u32;
    let mut nearby_enemy_pwr = 0u32;
    let mut opp_mobile: Vec<(ShipDesign, u32)> = Vec::new();
    let mut max_enemy_stack = 0u32;
    if is_ar_armed {
        let reg_r = if large_map { 95.0 } else { 75.0 };
        ctx.fleet_grid
            .for_each_within(target.x, target.y, reg_r, |fx, fy, &(sf_idx, pwr)| {
                if pwr == 0 {
                    return;
                }
                if let Some(sf) = view.scanned_fleets.get(sf_idx) {
                    if is_ally_empire(view, sf.owner) {
                        return;
                    }
                    let dist = (fx - target.x).hypot(fy - target.y);
                    nearby_enemy_pwr = nearby_enemy_pwr.saturating_add(pwr);
                    if !sf.ships_by_design.is_empty() {
                        for (d, cnt) in &sf.ships_by_design {
                            if *cnt == 0 || hull_spec(d.hull).is_starbase {
                                continue;
                            }
                            let st =
                                compute_design_stats_for_race(d, &emp.tech, &RaceConfig::default());
                            if st.is_armed() {
                                nearby_enemy_ships = nearby_enemy_ships.saturating_add(*cnt);
                                let eff_cnt = if dist <= 12.0 {
                                    *cnt
                                } else if dist <= 45.0 {
                                    (*cnt * 2 / 3).max(1)
                                } else {
                                    (*cnt / 2).max(1)
                                };
                                opp_mobile.push((d.clone(), eff_cnt));
                            }
                        }
                    } else {
                        nearby_enemy_ships = nearby_enemy_ships.saturating_add(sf.total_ships);
                    }
                }
            });
        for sf in &view.scanned_fleets {
            if is_ally_empire(view, sf.owner) || estimate_scanned_fleet_power(sf, emp) == 0 {
                continue;
            }
            let armed_cnt = if !sf.ships_by_design.is_empty() {
                sf.ships_by_design
                    .iter()
                    .filter(|(d, c)| *c > 0 && !hull_spec(d.hull).is_starbase)
                    .map(|(_, c)| *c)
                    .sum::<u32>()
            } else {
                sf.total_ships
            };
            max_enemy_stack = max_enemy_stack.max(armed_cnt);
        }
        if !target_has_sb && space_threat == 0 && nearby_enemy_ships == 0 {
            if max_enemy_stack >= 16 && total_own_warships >= 24 {
                let enemy_floor = (max_enemy_stack * 2 / 3)
                    .clamp(12, if large_map { 26 } else { 20 })
                    .min((total_own_warships * 2 / 3).max(8));
                min_strike_ships = min_strike_ships.max(enemy_floor);
            } else {
                min_strike_ships = if total_own_warships >= 48 { 8 } else { 5 };
            }
        } else if target_has_sb {
            let sb_floor = if large_map {
                if total_own_warships >= 48 {
                    (total_own_warships / 3).clamp(18, 36)
                } else if total_own_warships >= 24 {
                    14
                } else {
                    10
                }
            } else if total_own_warships >= 48 {
                (total_own_warships / 4).clamp(14, 24)
            } else if total_own_warships >= 24 {
                12
            } else {
                8
            };
            let enemy_sb_floor = if max_enemy_stack >= 16 {
                (max_enemy_stack * 3 / 4)
                    .clamp(14, if large_map { 36 } else { 28 })
                    .min((total_own_warships * 2 / 3).max(8))
            } else {
                0
            };
            min_strike_ships = min_strike_ships.max(sb_floor).max(enemy_sb_floor);
        } else {
            let contest_floor = max_enemy_stack
                .max(nearby_enemy_ships)
                .clamp(8, if large_map { 32 } else { 24 })
                .min((total_own_warships * 2 / 3).max(6));
            min_strike_ships = min_strike_ships.max(contest_floor);
        }
    }

    let has_min_stack = !is_armed || stack_ships >= min_strike_ships;
    let power_ok = (stack_power as f32) >= (eff_target_threat as f32) * req_ratio;
    let soft_mass_ok = !target_has_sb && space_threat <= 150 && stack_ships >= mass_break;
    let hard_mass_ok = stack_ships >= 48
        || (stack_ships >= if target_has_sb { 28 } else { 14 }
            && (stack_power as f32) >= (eff_target_threat as f32) * 0.72);
    let mut ready_to_strike = if profile.archetype == AiArchetype::FrigateRushCheese {
        is_armed
            && ((!target_has_sb
                && stack_ships >= profile.min_warship_stack_size
                && (space_threat == 0 || power_ok || stack_ships >= 14))
                || (target_has_sb && ((stack_ships >= 16 && power_ok) || stack_ships >= 24)))
    } else {
        is_armed && has_min_stack && (power_ok || soft_mass_ok || hard_mass_ok)
    };

    if is_ar_armed && (target_has_sb || !opp_mobile.is_empty()) {
        let mut my_mobile: Vec<(ShipDesign, u32, u32)> = Vec::new();
        let mut collect_my = |fl: &Fleet| {
            for (&did, &cnt) in &fl.ships {
                if cnt == 0 {
                    continue;
                }
                if let Some(cd) = didx.get(did) {
                    if !cd.hull_spec.is_starbase
                        && cd.stats.is_armed()
                        && cd.stats.mine_layers.is_empty()
                    {
                        let dmg = fl.armor_damage.get(&did).copied().unwrap_or(0);
                        my_mobile.push((cd.design.clone(), cnt, dmg));
                    }
                }
            }
        };
        collect_my(f);
        for &(cid, _) in &companion_warships {
            if let Some(co_f) = view.owned_fleets.iter().find(|fl| fl.id == cid) {
                collect_my(co_f);
            }
        }
        let target_est_pop = target
            .intel
            .as_ref()
            .and_then(|i| i.estimated_pop)
            .unwrap_or(100_000);
        let opp_sb = target_has_sb
            .then(|| {
                crate::ar_vcr::best_known_enemy_starbase_for_planet(
                    view,
                    target.x,
                    target.y,
                    target_est_pop,
                )
            })
            .flatten();
        let ar_deadlock_cap = if large_map { 56 } else { 40 };
        let vcr_min_ships = if max_enemy_stack >= 16 {
            min_strike_ships
        } else {
            min_strike_ships.min(if target_has_sb { 14 } else { 8 })
        };
        let opp_pwr_est = eff_target_threat.saturating_add(nearby_enemy_pwr / 2);
        if opp_sb.is_none()
            && !opp_mobile.is_empty()
            && opp_pwr_est > 0
            && stack_power >= opp_pwr_est.saturating_mul(4)
        {
            if stack_ships >= vcr_min_ships {
                ready_to_strike = true;
            }
        } else if opp_sb.is_none()
            && !opp_mobile.is_empty()
            && stack_ships < ar_deadlock_cap
            && stack_power.saturating_mul(4) < opp_pwr_est
        {
            ready_to_strike = false;
        } else if let Some(v) = crate::ar_vcr::evaluate_ar_engagement_vcr(
            emp,
            &my_mobile,
            None,
            &opp_mobile,
            opp_sb.as_ref(),
            tactic,
            false,
        ) {
            if v.should_engage {
                tactic = v.best_tactic;
                if stack_ships >= vcr_min_ships {
                    ready_to_strike = true;
                }
            } else if stack_ships < ar_deadlock_cap {
                ready_to_strike = false;
            }
        } else if stack_ships < ar_deadlock_cap {
            let need = (opp_pwr_est as f32) * req_ratio;
            ready_to_strike = has_min_stack && (stack_power as f32) >= need;
        }
    }

    let friendly_orbit_guard = view.owned_fleets.iter().any(|of| {
        (of.x - target.x).abs() < 0.5
            && (of.y - target.y).abs() < 0.5
            && of.ships.iter().any(|(&did, &c)| {
                c > 0
                    && didx
                        .get(did)
                        .is_some_and(|cd| cd.stats.is_armed() && cd.stats.mine_layers.is_empty())
            })
    });
    // Standard+: stealth bombers (>=75% cloak) evade patrols; AR (no ground invasions) mops up
    // undefended unbased worlds with 2+ bombers; other uncloaked bombers require orbit guard or clear corridor.
    let assigned_escorts = assigned_warships_by_planet
        .get(&target.id)
        .copied()
        .unwrap_or(0);
    let unescorted_bomber_ok =
        if !is_armed && has_bombs && profile.difficulty >= AiDifficulty::Standard {
            !target_has_sb
                && space_threat <= 25
                && f.total_ships() >= 2
                // With merged strike fleets, lone bombers wait at base for warships to join.
                && (!profile.merged_strike_fleets
                    || is_stealth_bomber
                    || emp.race.prt == Prt::Ar
                    || friendly_orbit_guard)
                && if is_stealth_bomber {
                    friendly_orbit_guard || !area_has_armed_enemy(ctx, target.x, target.y, 20.0)
                } else if emp.race.prt == Prt::Ar {
                    friendly_orbit_guard
                        || !area_has_armed_enemy(ctx, target.x, target.y, 90.0)
                        || (assigned_escorts >= 6
                            && !area_has_armed_enemy(ctx, target.x, target.y, 45.0))
                } else {
                    friendly_orbit_guard
                        || !area_has_armed_enemy(ctx, target.x, target.y, 95.0)
                        || (assigned_escorts >= 4
                            && !area_has_armed_enemy(ctx, target.x, target.y, 50.0))
                }
        } else {
            profile.difficulty < AiDifficulty::Standard && has_bombs && f.total_ships() >= 2
        };

    let at_enemy_orbit = enemy_worlds
        .iter()
        .any(|ew| (ew.x - f.x).abs() < 0.5 && (ew.y - f.y).abs() < 0.5)
        || area_has_armed_enemy(ctx, f.x, f.y, 1.0);
    let ar_rally_away_from_clear_orbit = is_ar_armed
        && ((target.x - f.x).abs() >= 0.5 || (target.y - f.y).abs() >= 0.5)
        && !area_has_armed_enemy(ctx, f.x, f.y, 1.0);
    // Rally & consolidate at frontier hub instead of feeding 1-ship/sub-threshold stacks into starbases (Standard+ & Cheeses).
    if profile.difficulty >= AiDifficulty::Standard
        && !ready_to_strike
        && !unescorted_bomber_ok
        && (!at_enemy_orbit
            || ar_rally_away_from_clear_orbit
            || (!is_armed && has_bombs && target_has_sb))
        && f.total_ships() >= 1
    {
        let rally_hub = if is_ar_hard {
            ar_rally_hub(
                &view.owned_planets,
                emp,
                didx,
                gated_planets,
                enemy_worlds,
                target,
                large_map,
            )
        } else {
            frontier_starbase_hub(&view.owned_planets, emp, target)
        };
        if let Some(hub) = rally_hub {
            let d_hub = ((hub.x - f.x).powi(2) + (hub.y - f.y).powi(2)).sqrt();
            // Only hold a lone unescorted bomber at a non-frontier yard actively building a 2nd bomber;
            // armed warships at rear/secondary shipyards immediately gate/rally to `frontier_starbase_hub`
            // so 12 spread-out yards consolidate into ONE decisive hammer stack instead of hoarding 2-4 ships each.
            if d_hub >= 1.0 && !is_armed && has_bombs && f.total_ships() < 2 && !rush_alarm {
                let at_bomber_yard = view.owned_planets.iter().any(|op| {
                    op.starbase.is_some()
                        && (op.x - f.x).abs() < 0.5
                        && (op.y - f.y).abs() < 0.5
                        && op.queue.first().is_some_and(|qi| {
                            matches!(qi.kind, QueueItemKind::Ship(did) if didx.get(did).is_some_and(|cd| cd.is_bomber))
                        })
                });
                if at_bomber_yard {
                    return true;
                }
            }
            if d_hub >= 1.0
                && is_armed
                && gated_planets.is_empty()
                && stack_ships < 3
                && !rush_alarm
                && !area_has_armed_enemy(ctx, f.x, f.y, 140.0)
            {
                // Hold 1-2 warships at non-gated active shipyards building another warship so HE
                // rallies in 3+ ship squadrons instead of streaming 1-ship trickles across the map.
                let at_active_warship_yard = view.owned_planets.iter().any(|op| {
                    op.starbase.is_some()
                        && (op.x - f.x).abs() < 0.5
                        && (op.y - f.y).abs() < 0.5
                        && op.surface.ironium >= 25
                        && op.queue.first().is_some_and(|qi| {
                            (qi.partial_paid.resources > 0
                                || sim_core::rules::planet_gross_resources(op, emp) >= 120)
                                && matches!(qi.kind, QueueItemKind::Ship(did) if didx.get(did).is_some_and(|cd| cd.stats.is_armed() && !cd.is_bomber))
                        })
                });
                if at_active_warship_yard {
                    return true;
                }
            }
            if d_hub >= 1.0 {
                let mut desired_w = ai_t1::fleet_ideal_warp(f, emp);
                let mut w = ai_t1::safe_fuel_warp_t1(f, emp, &[], (hub.x, hub.y), desired_w);
                let mut merged_peers: Vec<FleetId> = Vec::new();
                if at_friendly_planet && is_armed {
                    for (cid, already_merged) in &companion_warships {
                        if let Some(other) = view.owned_fleets.iter().find(|fl| fl.id == *cid) {
                            let ow_des = ai_t1::fleet_ideal_warp(other, emp);
                            desired_w = desired_w.min(ow_des);
                            w = w.min(ai_t1::safe_fuel_warp_t1(
                                other,
                                emp,
                                &[],
                                (hub.x, hub.y),
                                ow_des,
                            ));
                            if !*already_merged {
                                orders.fleet_ops.push(FleetOp::Merge {
                                    source_fleet_id: *cid,
                                    target_fleet_id: f.id,
                                });
                            }
                            merged_peers.push(*cid);
                        }
                    }
                }
                for cid in merged_peers {
                    merged_away.insert(cid);
                    orders.fleet_waypoints.remove(&cid);
                }
                let mut rally_target = (hub.id, hub.x, hub.y);
                let mut rally_w = w;
                if gated_planets.is_empty() && w + 2 <= desired_w {
                    let mut hop_cands: Vec<(PlanetId, f32, f32, bool)> = view
                        .owned_planets
                        .iter()
                        .filter(|p| p.id != hub.id && ai_t1::planet_can_refuel(p, emp))
                        .map(|p| (p.id, p.x, p.y, true))
                        .collect();
                    for pr in &view.planet_reports {
                        if pr.id != hub.id
                            && pr.intel.as_ref().is_some_and(|i| {
                                i.has_starbase && i.owner.is_some_and(|o| is_teammate_empire(view, o))
                            })
                        {
                            hop_cands.push((
                                pr.id,
                                pr.x,
                                pr.y,
                                view.ally_stargates.contains_key(&pr.id),
                            ));
                        }
                    }
                    if let Some((hop_id, hop_x, hop_y, hop_w, _)) = hop_cands
                        .into_iter()
                        .filter(|&(_, px, py, _)| {
                            ((px - f.x).abs() > 0.5 || (py - f.y).abs() > 0.5)
                                && ((px - hub.x).hypot(py - hub.y) + 40.0 < d_hub)
                        })
                        .filter_map(|(pid, px, py, prio)| {
                            let hw = ai_t1::safe_fuel_warp_t1(f, emp, &[], (px, py), desired_w);
                            (hw >= desired_w.saturating_sub(1)).then_some((pid, px, py, hw, prio))
                        })
                        .min_by_key(|&(_, px, py, _, prio)| {
                            (!prio, ((px - hub.x).powi(2) + (py - hub.y).powi(2)) as i32)
                        })
                    {
                        rally_target = (hop_id, hop_x, hop_y);
                        rally_w = hop_w;
                    }
                }
                let wps = append_stargate_and_leg(
                    f,
                    emp,
                    hostile_mfs,
                    &ctx.mine_grid,
                    gated_planets,
                    (rally_target.1, rally_target.2),
                    Some(rally_target.0),
                    WaypointTask::None,
                    rally_w,
                );
                orders.fleet_waypoints.insert(f.id, wps);
                if emp.race.prt == Prt::Ar
                    && is_armed
                    && !has_bombs
                    && f.battle_plan.tactic != tactic
                {
                    orders.fleet_battle_plans.insert(
                        f.id,
                        BattlePlan {
                            primary: TargetPriority::ArmedShips,
                            secondary: TargetPriority::Any,
                            tactic,
                            disengage_round: if profile.difficulty == AiDifficulty::Expert {
                                6
                            } else {
                                4
                            },
                            allow_mine_sweep: true,
                        },
                    );
                }
                return true;
            }
            // Already stationed at frontier_starbase_hub: remain in orbit (do not ping-pong backward!).
            if emp.race.prt == Prt::Ar && is_armed && !has_bombs && f.battle_plan.tactic != tactic {
                orders.fleet_battle_plans.insert(
                    f.id,
                    BattlePlan {
                        primary: TargetPriority::ArmedShips,
                        secondary: TargetPriority::Any,
                        tactic,
                        disengage_round: if profile.difficulty == AiDifficulty::Expert {
                            6
                        } else {
                            4
                        },
                        allow_mine_sweep: true,
                    },
                );
            }
            return true;
        }
    }

    if stack_ships < profile.min_warship_stack_size && !unescorted_bomber_ok {
        return false;
    }

    let desired_w = ai_t1::fleet_ideal_warp(f, emp);
    // Compute un-mined fuel/engine warp first so `append_stargate_and_leg` can split distant
    // hostile minefields into high-warp approach + mine-safe crossing rather than pre-throttling.
    let mut w = ai_t1::safe_fuel_warp_t1(f, emp, &[], (target.x, target.y), desired_w);

    // P1/Standard+ Warp-synchronized staging launch & merge: merge co-located companion warships
    // into `f` before departure, and co-launch bombers & troops at synced warp.
    let mut co_launched: Vec<(FleetId, u8, bool)> = Vec::new();
    let mut co_warships: Vec<(FleetId, bool)> = Vec::new();
    let at_hub = at_friendly_hub;
    if profile.difficulty >= AiDifficulty::Standard && at_friendly_planet && is_armed {
        for (cid, already_merged) in companion_warships {
            if let Some(other) = view.owned_fleets.iter().find(|fl| fl.id == cid) {
                let ow = ai_t1::safe_fuel_warp_t1(
                    other,
                    emp,
                    &[],
                    (target.x, target.y),
                    ai_t1::fleet_ideal_warp(other, emp),
                );
                w = w.min(ow);
                co_warships.push((cid, already_merged));
            }
        }
    }
    if profile.enable_siege_escort && at_hub && is_armed {
        for other in &view.owned_fleets {
            if other.id == f.id
                || merged_away.contains(&other.id)
                || orders.fleet_waypoints.contains_key(&other.id)
                || co_warships.iter().any(|&(cid, _)| cid == other.id)
                || (other.x - f.x).abs() > 0.5
                || (other.y - f.y).abs() > 0.5
            {
                continue;
            }
            let o_bombs = other.ships.iter().any(|(&did, &c)| {
                c > 0
                    && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        st.bomb_power > 0 || st.bomb_smart_pop > 0
                    })
            });
            let o_troop = !target_has_sb && other.cargo_colonists >= 2_500;
            if o_bombs || o_troop {
                let ow = ai_t1::safe_fuel_warp_t1(
                    other,
                    emp,
                    &[],
                    (target.x, target.y),
                    ai_t1::fleet_ideal_warp(other, emp),
                );
                w = w.min(ow);
                co_launched.push((other.id, ow, o_bombs));
            }
        }
    }

    let launch_task = if has_bombs {
        WaypointTask::Bombard
    } else {
        WaypointTask::None
    };
    let wps = if profile.archetype == AiArchetype::FrigateRushCheese
        && co_launched.is_empty()
        && fleet_free_warp(f, emp) >= 6
    {
        append_ramscoop_overdrive_leg(
            f,
            emp,
            hostile_mfs,
            &ctx.mine_grid,
            gated_planets,
            (target.x, target.y),
            Some(target.id),
            launch_task,
        )
    } else {
        append_stargate_and_leg(
            f,
            emp,
            hostile_mfs,
            &ctx.mine_grid,
            gated_planets,
            (target.x, target.y),
            Some(target.id),
            launch_task,
            w,
        )
    };
    orders.fleet_waypoints.insert(f.id, wps);
    let bp = BattlePlan {
        primary: if profile.enable_siege_escort && has_bombs && !is_armed {
            TargetPriority::Starbases
        } else {
            TargetPriority::ArmedShips
        },
        secondary: TargetPriority::Any,
        tactic,
        disengage_round: if profile.difficulty == AiDifficulty::Expert {
            6
        } else {
            4
        },
        allow_mine_sweep: true,
    };
    orders.fleet_battle_plans.insert(f.id, bp);

    for (cid, already_merged) in co_warships {
        if !already_merged {
            orders.fleet_ops.push(FleetOp::Merge {
                source_fleet_id: cid,
                target_fleet_id: f.id,
            });
        }
        merged_away.insert(cid);
        orders.fleet_waypoints.remove(&cid);
        orders.fleet_battle_plans.remove(&cid);
    }

    for (oid, _ow, o_bombs) in co_launched {
        if let Some(other) = view.owned_fleets.iter().find(|fl| fl.id == oid) {
            let owps = append_stargate_and_leg(
                other,
                emp,
                hostile_mfs,
                &ctx.mine_grid,
                gated_planets,
                (target.x, target.y),
                Some(target.id),
                if o_bombs {
                    WaypointTask::Bombard
                } else {
                    WaypointTask::UnloadAll
                },
                w,
            );
            orders.fleet_waypoints.insert(oid, owps);
        }
    }
    true
}

/// P5 Fleet Oiler (Tanker) support: refuels co-located low-fuel combat/utility fleets or flies to assist.
pub fn dispatch_tanker_refuel_t4(
    f: &Fleet,
    view: &PlayerView,
    hostile_mfs: &[&Minefield],
    ctx: &TacticalContext,
    orders: &mut EmpireOrders,
) -> bool {
    let emp = &view.empire;
    if f.fuel < 150 {
        return false;
    }
    let is_tanker_fleet = |fl: &Fleet| -> bool {
        fl.ships.iter().any(|(&did, &cnt)| {
            cnt > 0
                && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    !st.can_colonize
                        && !st.is_armed()
                        && st.cargo_capacity == 0
                        && st.fuel_capacity >= 700
                        && st.fuel_gen_per_year > 0
                })
        })
    };
    for other in &view.owned_fleets {
        if other.id == f.id || other.total_ships() == 0 || is_tanker_fleet(other) {
            continue;
        }
        let max_f = fleet_fuel_capacity(other, emp);
        if max_f == 0 || other.fuel * 2 >= max_f {
            continue;
        }
        let dist = ((other.x - f.x).powi(2) + (other.y - f.y).powi(2)).sqrt();
        if dist < 1.0 {
            let give = (max_f - other.fuel).min(f.fuel.saturating_sub(120));
            // Allow 15 mg+ minimum so 50-fuel Scouts at 1-35 fuel still receive fuel!
            if give >= 15 {
                orders.fleet_ops.push(FleetOp::TransferFuel {
                    source_fleet_id: f.id,
                    target_fleet_id: other.id,
                    amount: give,
                });
                return true;
            }
        }
    }
    // Pre-collect fleet IDs already targeted by other tankers so tankers don't dogpile.
    let mut claimed_targets: BTreeSet<FleetId> = BTreeSet::new();
    for other in &view.owned_fleets {
        if other.id == f.id || !is_tanker_fleet(other) {
            continue;
        }
        let wps = orders
            .fleet_waypoints
            .get(&other.id)
            .unwrap_or(&other.waypoints);
        if let Some(tid) = wps.last().and_then(|w| w.target_fleet_id) {
            claimed_targets.insert(tid);
        }
    }
    if let Some(needy) = view
        .owned_fleets
        .iter()
        .filter(|other| {
            other.id != f.id
                && other.total_ships() > 0
                && !is_tanker_fleet(other)
                && !claimed_targets.contains(&other.id)
                && !fleet_has_ramscoop(other, emp)
                && other.fuel * 2 < fleet_fuel_capacity(other, emp)
                && ((other.x - f.x).powi(2) + (other.y - f.y).powi(2)).sqrt()
                    <= (view.width * 0.6).max(650.0)
        })
        .min_by_key(|other| ((other.x - f.x).powi(2) + (other.y - f.y).powi(2)) as i32)
    {
        let w = safe_fuel_warp_spatial(
            f,
            emp,
            hostile_mfs,
            &ctx.mine_grid,
            (needy.x, needy.y),
            ai_t1::fleet_ideal_warp(f, emp),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: needy.x,
                y: needy.y,
                planet_id: None,
                target_fleet_id: Some(needy.id),
                warp: w,
                task: WaypointTask::None,
            }],
        );
        return true;
    }
    false
}

fn frontier_starbase_hub<'a>(
    owned: &'a [Planet],
    emp: &Empire,
    enemy: &PlanetReportView,
) -> Option<&'a Planet> {
    owned
        .iter()
        .filter(|p| crate::ai_t1::planet_can_refuel(p, emp))
        .min_by_key(|p| ((p.x - enemy.x).powi(2) + (p.y - enemy.y).powi(2)) as i32)
        .or_else(|| {
            owned
                .iter()
                .filter(|p| p.starbase.is_some())
                .min_by_key(|p| ((p.x - enemy.x).powi(2) + (p.y - enemy.y).powi(2)) as i32)
        })
}

/// Consolidates AR warships and bombers onto a single unlimited-dock, armed frontier starbase
/// closest to the nearest enemy world from AR's centroid on non-large maps (or target on large maps).
fn ar_rally_hub<'a>(
    owned: &'a [Planet],
    emp: &Empire,
    didx: &DesignIndex<'_>,
    gated_planets: &[GatedPlanet],
    enemy_worlds: &[&PlanetReportView],
    target: &PlanetReportView,
    large_map: bool,
) -> Option<&'a Planet> {
    let anchor_xy = if !large_map && !owned.is_empty() && !enemy_worlds.is_empty() {
        let n = owned.len() as f32;
        let (sx, sy) = owned
            .iter()
            .fold((0.0f32, 0.0f32), |(ax, ay), p| (ax + p.x, ay + p.y));
        let (cx, cy) = (sx / n, sy / n);
        enemy_worlds
            .iter()
            .copied()
            .min_by_key(|ew| ((ew.x - cx).powi(2) + (ew.y - cy).powi(2)) as i32)
            .map_or((target.x, target.y), |ew| (ew.x, ew.y))
    } else {
        (target.x, target.y)
    };
    let hub_score = |p: &Planet| -> i32 {
        let gate_bonus = if gated_planets.iter().any(|gp| gp.0 == p.id) {
            40.0
        } else {
            0.0
        };
        ((p.x - anchor_xy.0).hypot(p.y - anchor_xy.1) - gate_bonus) as i32
    };
    let is_armed_sb = |p: &Planet| -> bool {
        p.starbase
            .and_then(|sbid| didx.get(sbid))
            .is_some_and(|cd| cd.stats.is_armed())
    };
    owned
        .iter()
        .filter(|p| crate::ai_t1::planet_has_unlimited_dock(p, emp) && is_armed_sb(p))
        .min_by_key(|p| hub_score(p))
        .or_else(|| {
            owned
                .iter()
                .filter(|p| crate::ai_t1::planet_has_unlimited_dock(p, emp))
                .min_by_key(|p| hub_score(p))
        })
        .or_else(|| {
            owned
                .iter()
                .filter(|p| is_armed_sb(p))
                .min_by_key(|p| hub_score(p))
        })
        .or_else(|| frontier_starbase_hub(owned, emp, target))
}
