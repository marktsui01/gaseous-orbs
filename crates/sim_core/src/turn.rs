use crate::combat::{self, BattleParticipant};
use crate::rules::{
    add_design_to_empire, alchemy_cost_for_race, best_terraformed_env,
    compute_design_stats_for_race, defense_cost_for_race, defense_coverage_for_race,
    delete_design_from_empire, estimate_ship_fuel, factory_cost_for_race, hull_spec, is_hostile,
    max_terraform_caps, mine_cost_for_race, mine_type_stats, next_terraform_step,
    packet_cost_for_race, planet_gross_resources, planet_habitability, planet_max_pop, same_team,
    starbase_upgrade_cost_for_race, team_of, tech_level_cost_for_race, terraform_cost_for_race,
    MYSTERY_TRADER_COMPONENTS, PLANET_SCANNER_COST,
};
use crate::state::{
    BattleEvent, BattlePlan, BattleReplay, BattleSummaryKind, BombardFailureReason, BuildQueueItem,
    CargoAction, CargoOrderFailure, CargoOrderKind, ColonizeFailureReason, Cost, DesignId, Empire,
    EmpireId, EmpireOrders, Fleet, FleetId, FleetMotion, FleetOp, HullId, Lrt,
    MineLayFailureReason, MineType, Minefield, MineralPacket, Minerals, MysteryTrader,
    NextResearchPolicy, PacketId, Planet, PlanetId, PlanetIntel, Prt, QueueItemKind, RaceConfig,
    RemoteMineFailureReason, Salvage, SalvageId, StargateFailureReason, TeamId, TechField,
    TraderId, TransportOrder, TurnEvent, TurnLogEntry, UniverseState, Waypoint, WaypointTask,
    WormholeId, WormholeStability, MAX_FLEET_WAYPOINTS, MAX_ORDER_DELETE_DESIGNS,
    MAX_ORDER_FLEET_OPS, MAX_ORDER_NEW_DESIGNS, MAX_PLANET_QUEUE_ITEMS,
};
use crate::visibility::{
    fleet_visible_to_empire, pp_packet_scan_range, refresh_all_intel_in_year, starbase_cloak_pct,
    visible_fleet_ids_for_empire, visible_fleet_ids_in_year,
};
use rand::Rng;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use std::collections::{BTreeMap, BTreeSet};

pub fn resolve_turn(
    universe: &mut UniverseState,
    orders: &BTreeMap<EmpireId, EmpireOrders>,
) -> Vec<BattleReplay> {
    let year_logs: BTreeMap<EmpireId, Vec<TurnEvent>> = universe
        .empires
        .keys()
        .map(|&id| (id, Vec::new()))
        .collect();
    universe.turn_logs = year_logs;
    universe.replays.clear();
    universe.fleet_motion.clear();

    let mut scrap_bonus_res: BTreeMap<PlanetId, u32> = BTreeMap::new();

    let prior_salvage_ids: BTreeSet<SalvageId> = universe.salvage.keys().copied().collect();

    // 1. Validate & apply empire orders + Waypoint-0 pre-move transfers (allows packet dodging).
    // Clear turn_mine_contacts *after* apply_orders so fleets revealed by mines last turn remain targetable by Intercept orders.
    apply_orders(universe, orders);
    universe.turn_mine_contacts.clear();
    resolve_waypoint0_tasks(universe, &mut scrap_bonus_res);

    // 2. Prior-turn Mineral Packets fly (W^2), decay, and are caught or impact destructively.
    let prior_packets: Vec<PacketId> = universe.packets.keys().copied().collect();
    if !prior_packets.is_empty() {
        move_and_resolve_packets(universe, &prior_packets, false);
    }

    // 3. Simultaneous Fleet Movement (W^2, fuel curve, ramscoops, mine hits, starbase refuel, patrol, wormholes, Mystery Trader).
    let (moved_fleets, mut no_repair_fleets) = move_fleets(universe);
    resolve_mystery_trader_trades(universe);

    // 4. Space Combat at any coordinate containing >=2 mutually hostile fleets/starbases.
    let replays = resolve_all_combats(universe, &mut no_repair_fleets);
    universe.replays = replays.clone();

    // 4b. Stationary Remote Mining (after combat so destroyed fleets don't mine; before colonization & economy).
    resolve_remote_mining(universe, &moved_fleets);

    // 5. Colonization, Bombardment & Arrival Scrap.
    resolve_colonization_and_bombardment(universe, &mut scrap_bonus_res);

    // 6. Planet Economy (Mining -> Population Growth -> Research -> Build Queue -> Point-Blank Packets).
    let launched_packets = resolve_planet_economies_and_research(universe, &scrap_bonus_res);
    if !launched_packets.is_empty() {
        move_and_resolve_packets(universe, &launched_packets, true);
    }

    // 7. Waypoint-1 Arrival Cargo Transport, Route Chaining, and Repeat-Order Rotation.
    resolve_waypoint1_transport_and_routes(universe);

    // 8. Minefield & Salvage lifecycle: Mine Laying -> SD Remote Detonation -> Decay -> Beam Sweeping.
    resolve_mine_laying(universe, &moved_fleets);
    resolve_mine_detonation(universe, orders);
    resolve_mine_decay(universe);
    resolve_mine_sweeping(universe);
    resolve_salvage_decay(universe, Some(&prior_salvage_ids));

    // 9. Orbital/Space Hull Repair, Wormhole/Mystery Trader Lifecycle, Fog-of-War Visibility & Year Advance.
    repair_fleets(universe, &moved_fleets, &no_repair_fleets);
    resolve_wormhole_lifecycle(universe);
    resolve_mystery_trader_spawns(universe);
    let prev_surveyed: BTreeMap<EmpireId, BTreeSet<PlanetId>> = universe
        .empires
        .iter()
        .map(|(&emp_id, emp)| {
            let set = emp
                .planet_intel
                .iter()
                .filter_map(|(&pid, intel)| intel.env.map(|_| pid))
                .collect();
            (emp_id, set)
        })
        .collect();
    // Players next look at the galaxy in the new year, so minefields use that year's detection rolls.
    let next_year = universe.year + 1;
    refresh_all_intel_in_year(universe, next_year);
    refresh_visible_intercept_coords(universe, next_year);
    let empire_ids: Vec<EmpireId> = universe.empires.keys().copied().collect();
    for emp_id in empire_ids {
        let seen_before = prev_surveyed.get(&emp_id);
        let new_surveys: Vec<TurnEvent> = {
            let Some(emp) = universe.empires.get(&emp_id) else {
                continue;
            };
            universe
                .planets
                .iter()
                .filter(|p| p.owner != Some(emp_id))
                .filter(|p| !seen_before.is_some_and(|s| s.contains(&p.id)))
                .filter_map(|p| {
                    let intel = emp.planet_intel.get(&p.id)?;
                    let env = intel.env?;
                    let orig = intel.original_env.unwrap_or(env);
                    let hab = planet_habitability(env, &emp.race);
                    let after_env = best_terraformed_env(env, orig, &emp.tech, &emp.race);
                    let hab_after = planet_habitability(after_env, &emp.race);
                    let conc = intel.concentrations.unwrap_or(p.concentrations);
                    Some(TurnEvent::PlanetSurveyed {
                        planet_id: p.id,
                        hab,
                        hab_after_terra: hab_after,
                        concentrations: conc,
                        owner: p.owner,
                    })
                })
                .collect()
        };
        for ev in new_surveys {
            push_log(universe, emp_id, ev);
        }
    }
    universe.year += 1;
    let resolved_year = universe.year;
    let turn_logs_snapshot = universe.turn_logs.clone();
    for (emp_id, events) in turn_logs_snapshot {
        if events.is_empty() {
            continue;
        }
        let hist = universe.log_history.entry(emp_id).or_default();
        for event in events {
            hist.push(TurnLogEntry {
                year: resolved_year,
                event,
            });
        }
        const MAX_LOG_HISTORY: usize = 120;
        if hist.len() > MAX_LOG_HISTORY {
            let excess = hist.len() - MAX_LOG_HISTORY;
            hist.drain(0..excess);
        }
    }
    replays
}

const MAX_RETIRED_FLEETS: usize = 256;

fn retire_fleet(universe: &mut UniverseState, fid: FleetId) {
    if let Some(f) = universe.fleets.get(&fid) {
        let name = f.name.clone();
        universe.retired_fleets.insert(fid, name);
        while universe.retired_fleets.len() > MAX_RETIRED_FLEETS {
            if let Some(&oldest) = universe.retired_fleets.keys().next() {
                universe.retired_fleets.remove(&oldest);
            } else {
                break;
            }
        }
    }
}

fn spawn_or_merge_salvage(universe: &mut UniverseState, x: f32, y: f32, minerals: Minerals) {
    if minerals.total() == 0 {
        return;
    }
    let key = coord_key(x, y);
    if let Some(p) = universe
        .planets
        .iter_mut()
        .find(|p| coord_key(p.x, p.y) == key)
    {
        p.surface = p.surface.add(minerals);
        return;
    }
    if let Some(existing) = universe
        .salvage
        .values_mut()
        .find(|s| coord_key(s.x, s.y) == key)
    {
        existing.minerals = existing.minerals.add(minerals);
        return;
    }
    let id = universe.next_salvage_id.max(1);
    universe.next_salvage_id = id.saturating_add(1);
    universe.salvage.insert(id, Salvage { id, x, y, minerals });
}

fn resolve_salvage_decay(universe: &mut UniverseState, only_ids: Option<&BTreeSet<SalvageId>>) {
    for (&id, s) in universe.salvage.iter_mut() {
        if only_ids.is_some_and(|ids| !ids.contains(&id)) {
            continue;
        }
        let decay = |amt: u32| -> u32 { amt.saturating_sub((amt / 10).max(10)) };
        s.minerals.ironium = decay(s.minerals.ironium);
        s.minerals.boranium = decay(s.minerals.boranium);
        s.minerals.germanium = decay(s.minerals.germanium);
    }
    universe.salvage.retain(|_, s| s.minerals.total() > 0);
}

fn push_log(universe: &mut UniverseState, empire_id: EmpireId, event: TurnEvent) {
    universe.turn_logs.entry(empire_id).or_default().push(event);
}

fn map_cargo_err(err: &str) -> CargoOrderFailure {
    if err.contains("Cannot load cargo from another empire's planet") {
        CargoOrderFailure::ForeignLoadBlocked
    } else if err.contains("Cannot drop colonists onto a teammate's planet") {
        CargoOrderFailure::TeammateColonistDropBlocked
    } else if err.contains("Alternate Reality colonists cannot survive") {
        CargoOrderFailure::ArSurfaceColonists
    } else if err.contains("Cannot ground-invade an orbital colony") {
        CargoOrderFailure::OrbitalColonyInvasionBlocked
    } else if err.contains("protected by an Orbital Starbase") {
        CargoOrderFailure::StarbaseBlocksInvasion
    } else if err.contains("armed enemy warships guard the orbit") {
        CargoOrderFailure::ArmedOrbitersBlockInvasion
    } else {
        CargoOrderFailure::Other
    }
}

fn apply_orders(universe: &mut UniverseState, orders: &BTreeMap<EmpireId, EmpireOrders>) {
    for (&emp_id, ord) in orders {
        if let Some(emp) = universe.empires.get_mut(&emp_id) {
            if let Some(rf) = ord.research_field {
                emp.research_field = rf;
                emp.research_invested = *emp.research_progress.get(&rf).unwrap_or(&if emp
                    .research_progress
                    .is_empty()
                {
                    emp.research_invested
                } else {
                    0
                });
            }
            if let Some(rp) = ord.research_pct {
                emp.research_pct = rp.min(100);
            }
            if let Some(nr) = ord.next_research {
                emp.next_research = nr;
            }
        } else {
            continue;
        }

        for nd in ord.new_designs.iter().take(MAX_ORDER_NEW_DESIGNS) {
            let _ = add_design_to_empire(universe, emp_id, nd.clone());
        }

        let valid_designs: BTreeMap<DesignId, bool> = universe
            .empires
            .get(&emp_id)
            .map(|emp| {
                emp.designs
                    .iter()
                    .map(|d| (d.id, hull_spec(d.hull).is_starbase))
                    .collect()
            })
            .unwrap_or_default();

        let valid_planet_ids: BTreeSet<PlanetId> = universe.planets.iter().map(|p| p.id).collect();
        let emp_snapshot = universe.empires.get(&emp_id).cloned();

        for (&pid, &dest_opt) in &ord.planet_routes {
            if let Some(p) = universe
                .planets
                .iter_mut()
                .find(|p| p.id == pid && p.owner == Some(emp_id))
            {
                p.route_target = dest_opt.filter(|d| *d != pid && valid_planet_ids.contains(d));
            }
        }

        for (&pid, &(dest_opt, req_warp)) in &ord.planet_packet_orders {
            let drv = universe
                .planets
                .iter()
                .find(|p| p.id == pid && p.owner == Some(emp_id))
                .and_then(|p| emp_snapshot.as_ref().map(|emp| planet_driver_warp(p, emp)))
                .unwrap_or(0);
            if let Some(p) = universe
                .planets
                .iter_mut()
                .find(|p| p.id == pid && p.owner == Some(emp_id))
            {
                let valid_dest = dest_opt.filter(|d| *d != pid && valid_planet_ids.contains(d));
                p.packet_dest = valid_dest;
                p.packet_warp = if valid_dest.is_some() && drv > 0 {
                    let min_w = drv.min(5);
                    if req_warp == 0 {
                        drv
                    } else {
                        req_warp.clamp(min_w, drv.saturating_add(3))
                    }
                } else {
                    0
                };
            }
        }

        for (&pid, q) in &ord.planet_queues {
            if let Some(p) = universe
                .planets
                .iter_mut()
                .find(|p| p.id == pid && p.owner == Some(emp_id))
            {
                let mut prev_paid: Vec<(QueueItemKind, Cost)> = p
                    .queue
                    .iter()
                    .filter(|item| item.count > 0)
                    .map(|item| (item.kind, item.partial_paid))
                    .collect();

                let is_ar_planet = emp_snapshot.as_ref().is_some_and(|e| e.race.prt == Prt::Ar);
                let mut sanitized = Vec::with_capacity(q.len().min(MAX_PLANET_QUEUE_ITEMS));
                for item in q {
                    if sanitized.len() >= MAX_PLANET_QUEUE_ITEMS {
                        break;
                    }
                    if item.count == 0 {
                        continue;
                    }
                    let valid_kind = match item.kind {
                        QueueItemKind::Mine
                        | QueueItemKind::Factory
                        | QueueItemKind::Defense
                        | QueueItemKind::AutoMine
                        | QueueItemKind::AutoFactory
                        | QueueItemKind::AutoDefense => !is_ar_planet,
                        QueueItemKind::Terraform
                        | QueueItemKind::AutoTerraform
                        | QueueItemKind::MineralAlchemy
                        | QueueItemKind::PacketIronium
                        | QueueItemKind::PacketBoranium
                        | QueueItemKind::PacketGermanium
                        | QueueItemKind::PacketMixed
                        | QueueItemKind::AutoPacketIronium
                        | QueueItemKind::AutoPacketBoranium
                        | QueueItemKind::AutoPacketGermanium
                        | QueueItemKind::AutoPacketMixed => true,
                        QueueItemKind::Scanner => !p.has_scanner && !is_ar_planet,
                        QueueItemKind::Ship(did) => valid_designs.get(&did) == Some(&false),
                        QueueItemKind::Starbase(did) => valid_designs.get(&did) == Some(&true),
                    };
                    if !valid_kind {
                        continue;
                    }
                    let count = match item.kind {
                        QueueItemKind::Starbase(_) | QueueItemKind::Scanner => 1,
                        _ => item.count,
                    };
                    let partial_paid = if item.kind.is_auto() {
                        Cost::zero()
                    } else if let Some(pos) = prev_paid.iter().position(|(k, _)| *k == item.kind) {
                        prev_paid.remove(pos).1
                    } else {
                        Cost::zero()
                    };
                    sanitized.push(BuildQueueItem {
                        kind: item.kind,
                        count,
                        partial_paid,
                    });
                }
                p.queue = sanitized;
            }
        }

        for &del_id in ord.delete_designs.iter().take(MAX_ORDER_DELETE_DESIGNS) {
            let _ = delete_design_from_empire(universe, emp_id, del_id);
        }

        let visible_fleets = visible_fleet_ids_for_empire(universe, emp_id);
        for (&fid, wps) in &ord.fleet_waypoints {
            if let Some(f) = universe.fleets.get_mut(&fid) {
                if f.owner == emp_id {
                    let clean_wps: Vec<Waypoint> = wps
                        .iter()
                        .take(MAX_FLEET_WAYPOINTS)
                        .filter(|wp| wp.x.is_finite() && wp.y.is_finite())
                        .map(|wp| Waypoint {
                            x: wp.x.clamp(0.0, universe.width),
                            y: wp.y.clamp(0.0, universe.height),
                            planet_id: wp.planet_id,
                            target_fleet_id: wp
                                .target_fleet_id
                                .filter(|tid| *tid != fid && visible_fleets.contains(tid)),
                            warp: wp.warp.clamp(1, 10),
                            task: match wp.task {
                                WaypointTask::LayMines { pct } => WaypointTask::LayMines {
                                    pct: pct.clamp(1, 100),
                                },
                                WaypointTask::Patrol { radius, warp } => WaypointTask::Patrol {
                                    radius: radius.clamp(50, 500),
                                    warp: warp.clamp(1, 10),
                                },
                                WaypointTask::Wormhole if !universe.enable_wormholes => {
                                    WaypointTask::None
                                }
                                WaypointTask::InterceptTrader { .. }
                                    if !universe.enable_mystery_trader =>
                                {
                                    WaypointTask::None
                                }
                                other => other,
                            },
                        })
                        .collect();
                    f.waypoints = clean_wps;
                }
            }
        }

        for &fid in ord.fleet_battle_plans.keys() {
            if let Some(f) = universe.fleets.get_mut(&fid) {
                if f.owner == emp_id {
                    f.battle_plan = ord.fleet_battle_plans[&fid];
                }
            }
        }

        for (&fid, &rep) in &ord.fleet_repeat_orders {
            if let Some(f) = universe.fleets.get_mut(&fid) {
                if f.owner == emp_id {
                    f.repeat_orders = rep;
                }
            }
        }

        for op in ord.fleet_ops.iter().take(MAX_ORDER_FLEET_OPS) {
            let _ = apply_fleet_op(universe, emp_id, op);
        }

        for (fid, new_name) in &ord.fleet_renames {
            let _ = rename_fleet(universe, emp_id, *fid, new_name);
        }
    }
}

pub fn fleet_cargo_capacity(fleet: &Fleet, emp: &Empire) -> u32 {
    fleet
        .ships
        .iter()
        .filter(|(_, &cnt)| cnt > 0)
        .filter_map(|(did, &cnt)| {
            emp.designs.iter().find(|d| d.id == *did).map(|d| {
                compute_design_stats_for_race(d, &emp.tech, &emp.race).cargo_capacity * cnt
            })
        })
        .sum()
}

pub fn fleet_used_cargo(fleet: &Fleet) -> u32 {
    fleet.cargo_minerals.total() + fleet.cargo_colonists.div_ceil(100)
}

pub fn fleet_fuel_capacity(fleet: &Fleet, emp: &Empire) -> u32 {
    fleet
        .ships
        .iter()
        .filter(|(_, &cnt)| cnt > 0)
        .filter_map(|(did, &cnt)| {
            emp.designs
                .iter()
                .find(|d| d.id == *did)
                .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).fuel_capacity * cnt)
        })
        .sum()
}

fn clamp_fleet_cargo_and_fuel(fleet: &mut Fleet, emp: &Empire) {
    let max_fuel = fleet_fuel_capacity(fleet, emp);
    if fleet.fuel > max_fuel {
        fleet.fuel = max_fuel;
    }
    let max_cargo = fleet_cargo_capacity(fleet, emp);
    let used = fleet_used_cargo(fleet);
    if used > max_cargo {
        if max_cargo == 0 {
            fleet.cargo_minerals = Minerals::zero();
            fleet.cargo_colonists = 0;
            return;
        }
        let ratio = max_cargo as f64 / used as f64;
        fleet.cargo_minerals.ironium = (fleet.cargo_minerals.ironium as f64 * ratio).floor() as u32;
        fleet.cargo_minerals.boranium =
            (fleet.cargo_minerals.boranium as f64 * ratio).floor() as u32;
        fleet.cargo_minerals.germanium =
            (fleet.cargo_minerals.germanium as f64 * ratio).floor() as u32;
        fleet.cargo_colonists = ((fleet.cargo_colonists as f64 * ratio).floor() as u32 / 100) * 100;
        while fleet_used_cargo(fleet) > max_cargo {
            let excess = fleet_used_cargo(fleet) - max_cargo;
            if fleet.cargo_minerals.ironium > 0 {
                let d = excess.min(fleet.cargo_minerals.ironium);
                fleet.cargo_minerals.ironium -= d;
            } else if fleet.cargo_minerals.boranium > 0 {
                let d = excess.min(fleet.cargo_minerals.boranium);
                fleet.cargo_minerals.boranium -= d;
            } else if fleet.cargo_minerals.germanium > 0 {
                let d = excess.min(fleet.cargo_minerals.germanium);
                fleet.cargo_minerals.germanium -= d;
            } else if fleet.cargo_colonists > 0 {
                let d = (excess * 100).min(fleet.cargo_colonists);
                fleet.cargo_colonists -= d;
            } else {
                break;
            }
        }
    }
}

pub fn fleet_free_warp(fleet: &Fleet, emp: &Empire) -> u8 {
    fleet
        .ships
        .iter()
        .filter(|(_, &cnt)| cnt > 0)
        .filter_map(|(did, _)| {
            emp.designs
                .iter()
                .find(|d| d.id == *did)
                .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).free_warp)
        })
        .min()
        .unwrap_or(1)
        .max(1)
}

pub fn fleet_has_ramscoop(fleet: &Fleet, emp: &Empire) -> bool {
    fleet.ships.iter().any(|(did, &cnt)| {
        cnt > 0
            && emp
                .designs
                .iter()
                .find(|d| d.id == *did)
                .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).is_ramscoop)
                .unwrap_or(false)
    })
}

pub fn fleet_has_radiating(fleet: &Fleet, emp: &Empire) -> bool {
    fleet.ships.iter().any(|(did, &cnt)| {
        cnt > 0
            && emp
                .designs
                .iter()
                .find(|d| d.id == *did)
                .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).is_radiating)
                .unwrap_or(false)
    })
}

pub fn fleet_leg_fuel(fleet: &Fleet, emp: &Empire, warp: u8, dist: f32) -> u32 {
    if dist <= 0.0 {
        return 0;
    }
    let idx = (warp.clamp(1, 10) - 1) as usize;
    let used_cargo = fleet_used_cargo(fleet);
    let tot_cargo_cap = fleet_cargo_capacity(fleet, emp);
    let mut total = 0u32;
    for (&did, &cnt) in &fleet.ships {
        if cnt == 0 {
            continue;
        }
        if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            let stack_cap = st.cargo_capacity * cnt;
            let cargo_share = if tot_cargo_cap > 0 && stack_cap > 0 {
                ((used_cargo as f64 * stack_cap as f64) / tot_cargo_cap as f64).round() as u32
            } else {
                0
            };
            let stack_mass = st.mass * cnt + cargo_share;
            total += estimate_ship_fuel(stack_mass, st.fuel_eff[idx], dist);
        }
    }
    if emp.race.has_lrt(Lrt::Ife) {
        total = ((total * 85) + 50) / 100;
    }
    total
}

pub fn planet_driver_warp(p: &Planet, emp: &Empire) -> u8 {
    if p.owner != Some(emp.id) {
        return 0;
    }
    p.starbase
        .and_then(|sb_id| emp.designs.iter().find(|d| d.id == sb_id))
        .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).driver_warp)
        .unwrap_or(0)
}

pub fn rename_fleet(
    universe: &mut UniverseState,
    empire_id: EmpireId,
    fleet_id: FleetId,
    new_name: &str,
) -> Result<(), String> {
    if new_name.chars().any(|c| c.is_control()) {
        return Err("Fleet name must not contain newlines or control characters".to_string());
    }
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Fleet name cannot be empty".to_string());
    }
    if trimmed.chars().count() > 48 {
        return Err("Fleet name must be 1..48 characters".to_string());
    }
    let f = universe
        .fleets
        .get_mut(&fleet_id)
        .ok_or_else(|| format!("Fleet {} not found", fleet_id))?;
    if f.owner != empire_id {
        return Err("Cannot rename another empire's fleet".to_string());
    }
    f.name = trimmed.to_string();
    Ok(())
}

/// Compute a balanced cargo split proportional to remaining vs split-off cargo capacities.
/// Guarantees neither half exceeds its capacity whenever the combined fleet fit within `new_cap + rem_cap`.
pub fn proportional_cargo_split(
    cargo_minerals: Minerals,
    cargo_colonists: u32,
    new_cap: u32,
    rem_cap: u32,
) -> (Minerals, u32) {
    let tot_cap = new_cap.saturating_add(rem_cap);
    if tot_cap == 0 || new_cap == 0 {
        return (Minerals::zero(), 0);
    }

    let prop_share = |amt: u32| -> u32 {
        ((((amt as u64) * (new_cap as u64)) + (tot_cap as u64 / 2)) / tot_cap as u64) as u32
    };

    let mut mv_i = prop_share(cargo_minerals.ironium).min(cargo_minerals.ironium);
    let mut mv_b = prop_share(cargo_minerals.boranium).min(cargo_minerals.boranium);
    let mut mv_g = prop_share(cargo_minerals.germanium).min(cargo_minerals.germanium);

    // Keep partial colonist splits aligned to 100-colonist (1 kT) multiples so
    // `ceil(mv_col / 100) + ceil(rem_col / 100)` does not inflate total kT by 1.
    let col_kt = cargo_colonists.div_ceil(100);
    let target_col_kt = prop_share(col_kt);
    let mut mv_col = if target_col_kt >= col_kt {
        cargo_colonists
    } else {
        (target_col_kt * 100).min(cargo_colonists)
    };

    // Trim excess if rounding pushed the split-off fleet over `new_cap`.
    let new_used = mv_i + mv_b + mv_g + mv_col.div_ceil(100);
    if new_used > new_cap {
        let mut excess = new_used - new_cap;
        if excess > 0 && mv_col > 0 {
            let mv_col_kt = mv_col.div_ceil(100);
            let drop_kt = excess.min(mv_col_kt);
            mv_col = if drop_kt == mv_col_kt {
                0
            } else {
                mv_col.saturating_sub(drop_kt * 100)
            };
            excess -= drop_kt;
        }
        for mv_m in [&mut mv_g, &mut mv_b, &mut mv_i] {
            if excess == 0 {
                break;
            }
            let drop = excess.min(*mv_m);
            *mv_m -= drop;
            excess -= drop;
        }
    }

    // Spill remaining cargo overflow onto the split-off fleet if it has spare capacity.
    let rem_i = cargo_minerals.ironium - mv_i;
    let rem_b = cargo_minerals.boranium - mv_b;
    let rem_g = cargo_minerals.germanium - mv_g;
    let rem_col = cargo_colonists - mv_col;
    let rem_used = rem_i + rem_b + rem_g + rem_col.div_ceil(100);
    if rem_used > rem_cap {
        let mut overflow = rem_used - rem_cap;
        let new_used_now = mv_i + mv_b + mv_g + mv_col.div_ceil(100);
        let mut free_new = new_cap.saturating_sub(new_used_now);
        for (rem_m, mv_m) in [(rem_i, &mut mv_i), (rem_b, &mut mv_b), (rem_g, &mut mv_g)] {
            if overflow == 0 || free_new == 0 {
                break;
            }
            let take = rem_m.min(overflow).min(free_new);
            *mv_m += take;
            overflow -= take;
            free_new -= take;
        }
        if overflow > 0 && free_new > 0 && rem_col > 0 {
            let rem_col_kt = rem_col.div_ceil(100);
            let take_kt = overflow.min(free_new).min(rem_col_kt);
            if take_kt == rem_col_kt {
                mv_col += rem_col;
            } else {
                mv_col += take_kt * 100;
            }
        }
    }

    (Minerals::new(mv_i, mv_b, mv_g), mv_col)
}

fn has_armed_enemy_orbiters(
    universe: &UniverseState,
    pi: usize,
    attacker_empire: EmpireId,
) -> bool {
    let p_key = coord_key(universe.planets[pi].x, universe.planets[pi].y);
    universe.fleets.values().any(|ef| {
        is_hostile(universe, ef.owner, attacker_empire)
            && ef.total_ships() > 0
            && coord_key(ef.x, ef.y) == p_key
            && universe.empires.get(&ef.owner).is_some_and(|e_emp| {
                ef.ships.iter().any(|(&did, &cnt)| {
                    cnt > 0
                        && e_emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                            compute_design_stats_for_race(d, &e_emp.tech, &e_emp.race).is_armed()
                        })
                })
            })
    })
}

pub fn apply_fleet_op(
    universe: &mut UniverseState,
    empire_id: EmpireId,
    op: &FleetOp,
) -> Result<Option<FleetId>, String> {
    match op {
        FleetOp::Merge {
            source_fleet_id,
            target_fleet_id,
        } => {
            if source_fleet_id == target_fleet_id {
                return Err("Cannot merge a fleet with itself".to_string());
            }
            let src = universe
                .fleets
                .get(source_fleet_id)
                .cloned()
                .ok_or_else(|| format!("Source fleet {} not found", source_fleet_id))?;
            let tgt = universe
                .fleets
                .get(target_fleet_id)
                .cloned()
                .ok_or_else(|| format!("Target fleet {} not found", target_fleet_id))?;
            if src.owner != empire_id || tgt.owner != empire_id {
                return Err("Cannot merge fleets not owned by this empire".to_string());
            }
            if coord_key(src.x, src.y) != coord_key(tgt.x, tgt.y) {
                return Err("Fleets must share the same location to merge".to_string());
            }

            if let Some(emp) = universe.empires.get(&empire_id).cloned() {
                if let Some(target) = universe.fleets.get_mut(target_fleet_id) {
                    for (&did, &cnt) in &src.ships {
                        if cnt > 0 {
                            *target.ships.entry(did).or_insert(0) += cnt;
                        }
                    }
                    for (&did, &dmg) in &src.armor_damage {
                        if dmg > 0 {
                            *target.armor_damage.entry(did).or_insert(0) += dmg;
                        }
                    }
                    target.cargo_colonists =
                        target.cargo_colonists.saturating_add(src.cargo_colonists);
                    target.cargo_minerals = target.cargo_minerals.add(src.cargo_minerals);
                    let cap = fleet_fuel_capacity(target, &emp);
                    target.fuel = target.fuel.saturating_add(src.fuel).min(cap);
                }
            }
            retire_fleet(universe, *source_fleet_id);
            universe.fleets.remove(source_fleet_id);
            Ok(Some(*target_fleet_id))
        }
        FleetOp::Split {
            source_fleet_id,
            ships,
            cargo_colonists,
            cargo_minerals,
            new_name,
        } => {
            if let Some(raw) = new_name.as_deref() {
                if raw.chars().any(|c| c.is_control()) {
                    return Err(
                        "Fleet name must not contain newlines or control characters".to_string()
                    );
                }
                let trimmed = raw.trim();
                if !trimmed.is_empty() && trimmed.chars().count() > 48 {
                    return Err("Fleet name must be 1..48 characters".to_string());
                }
            }
            let emp = universe
                .empires
                .get(&empire_id)
                .cloned()
                .ok_or_else(|| "Empire not found".to_string())?;
            let src = universe
                .fleets
                .get(source_fleet_id)
                .cloned()
                .ok_or_else(|| format!("Source fleet {} not found", source_fleet_id))?;
            if src.owner != empire_id {
                return Err("Cannot split another empire's fleet".to_string());
            }

            let mut move_ships: BTreeMap<DesignId, u32> = BTreeMap::new();
            let mut move_total = 0u32;
            for (&did, &req_cnt) in ships {
                if req_cnt == 0 {
                    continue;
                }
                let have = src.ships.get(&did).copied().unwrap_or(0);
                if req_cnt > have {
                    return Err(format!(
                        "Requested {} of design {}, only have {}",
                        req_cnt, did, have
                    ));
                }
                move_ships.insert(did, req_cnt);
                move_total += req_cnt;
            }
            if move_total == 0 || move_total >= src.total_ships() {
                return Err(
                    "Split must move at least 1 ship and leave at least 1 ship behind".to_string(),
                );
            }

            let mut rem_ships = src.ships.clone();
            for (&did, &mv) in &move_ships {
                if let Some(c) = rem_ships.get_mut(&did) {
                    *c -= mv;
                    if *c == 0 {
                        rem_ships.remove(&did);
                    }
                }
            }

            let split_name = new_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    let base: String = src.name.chars().take(42).collect();
                    format!("{} Split", base.trim_end())
                });

            let mut new_fleet = Fleet {
                id: universe.next_fleet_id,
                name: split_name,
                owner: empire_id,
                x: src.x,
                y: src.y,
                ships: move_ships.clone(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 0,
                repeat_orders: src.repeat_orders,
                battle_plan: src.battle_plan,
                waypoints: vec![Waypoint {
                    x: src.x,
                    y: src.y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            };

            let new_cap = fleet_cargo_capacity(&new_fleet, &emp);
            let rem_probe = Fleet {
                ships: rem_ships,
                ..src.clone()
            };
            let rem_cap = fleet_cargo_capacity(&rem_probe, &emp);
            let new_fuel_cap = fleet_fuel_capacity(&new_fleet, &emp);
            let rem_fuel_cap = fleet_fuel_capacity(&rem_probe, &emp);
            let tot_fuel_cap = new_fuel_cap + rem_fuel_cap;
            let mut mv_fuel = if tot_fuel_cap > 0 {
                ((src.fuel as u64 * new_fuel_cap as u64) / tot_fuel_cap as u64) as u32
            } else {
                0
            }
            .min(new_fuel_cap);
            let mut rem_fuel = src.fuel.saturating_sub(mv_fuel);
            if rem_fuel > rem_fuel_cap {
                let overflow = rem_fuel - rem_fuel_cap;
                let extra = overflow.min(new_fuel_cap.saturating_sub(mv_fuel));
                mv_fuel += extra;
                rem_fuel = rem_fuel_cap;
            }

            let mut free_kt = new_cap;
            let mv_i = cargo_minerals
                .ironium
                .min(src.cargo_minerals.ironium)
                .min(free_kt);
            free_kt -= mv_i;
            let mv_b = cargo_minerals
                .boranium
                .min(src.cargo_minerals.boranium)
                .min(free_kt);
            free_kt -= mv_b;
            let mv_g = cargo_minerals
                .germanium
                .min(src.cargo_minerals.germanium)
                .min(free_kt);
            free_kt -= mv_g;
            let mv_col = (*cargo_colonists)
                .min(src.cargo_colonists)
                .min(free_kt * 100);

            let rem_i = src.cargo_minerals.ironium - mv_i;
            let rem_b = src.cargo_minerals.boranium - mv_b;
            let rem_g = src.cargo_minerals.germanium - mv_g;
            let rem_col = src.cargo_colonists - mv_col;
            let rem_used = rem_i + rem_b + rem_g + rem_col.div_ceil(100);
            if rem_used > rem_cap {
                return Err(format!(
                    "Remaining cargo ({} kT) exceeds remaining source fleet capacity ({} kT)",
                    rem_used, rem_cap
                ));
            }

            let mut new_armor_damage = BTreeMap::new();
            let src_mut = universe.fleets.get_mut(source_fleet_id).unwrap();
            for (&did, &mv) in &move_ships {
                let old_cnt = src_mut.ships.get(&did).copied().unwrap_or(0);
                if let Some(dmg) = src_mut.armor_damage.get_mut(&did) {
                    let take_dmg = (*dmg * mv) / old_cnt.max(1);
                    if take_dmg > 0 {
                        *dmg -= take_dmg;
                        new_armor_damage.insert(did, take_dmg);
                    }
                }
                if let Some(c) = src_mut.ships.get_mut(&did) {
                    *c -= mv;
                    if *c == 0 {
                        src_mut.ships.remove(&did);
                    }
                }
            }
            src_mut.armor_damage.retain(|_, d| *d > 0);

            src_mut.cargo_minerals = Minerals::new(rem_i, rem_b, rem_g);
            src_mut.cargo_colonists = rem_col;
            src_mut.fuel = rem_fuel;

            new_fleet.armor_damage = new_armor_damage;
            new_fleet.cargo_minerals = Minerals::new(mv_i, mv_b, mv_g);
            new_fleet.cargo_colonists = mv_col;
            new_fleet.fuel = mv_fuel;

            let new_id = new_fleet.id;
            universe.next_fleet_id += 1;
            universe.fleets.insert(new_id, new_fleet);
            Ok(Some(new_id))
        }
        FleetOp::TransferCargo {
            fleet_id,
            planet_id,
            ironium,
            boranium,
            germanium,
            colonists,
        } => {
            let emp = universe
                .empires
                .get(&empire_id)
                .cloned()
                .ok_or_else(|| "Empire not found".to_string())?;
            let f_snapshot = universe
                .fleets
                .get(fleet_id)
                .cloned()
                .ok_or_else(|| format!("Fleet {} not found", fleet_id))?;
            if f_snapshot.owner != empire_id {
                return Err("Cannot transfer cargo for another empire's fleet".to_string());
            }
            let pi = universe
                .planets
                .iter()
                .position(|p| p.id == *planet_id)
                .ok_or_else(|| format!("Planet {} not found", planet_id))?;
            if coord_key(f_snapshot.x, f_snapshot.y)
                != coord_key(universe.planets[pi].x, universe.planets[pi].y)
            {
                return Err("Fleet must orbit the planet to transfer cargo".to_string());
            }

            let cap = fleet_cargo_capacity(&f_snapshot, &emp);
            let planet_owner = universe.planets[pi].owner;

            if planet_owner == Some(empire_id) {
                let mut f_mins = f_snapshot.cargo_minerals;
                let mut f_cols = f_snapshot.cargo_colonists;
                let p = &mut universe.planets[pi];

                // Process unloads first (negative deltas) so capacity opens up for loads
                if *ironium < 0 {
                    let take = ironium.unsigned_abs().min(f_mins.ironium);
                    f_mins.ironium -= take;
                    p.surface.ironium += take;
                }
                if *boranium < 0 {
                    let take = boranium.unsigned_abs().min(f_mins.boranium);
                    f_mins.boranium -= take;
                    p.surface.boranium += take;
                }
                if *germanium < 0 {
                    let take = germanium.unsigned_abs().min(f_mins.germanium);
                    f_mins.germanium -= take;
                    p.surface.germanium += take;
                }
                if *colonists < 0 {
                    let take = colonists.unsigned_abs().min(f_cols);
                    f_cols -= take;
                    p.population += take;
                }

                let used = f_mins.total() + f_cols.div_ceil(100);
                let mut free_kt = cap.saturating_sub(used);

                if *ironium > 0 {
                    let take = (*ironium as u32).min(p.surface.ironium).min(free_kt);
                    p.surface.ironium -= take;
                    f_mins.ironium += take;
                    free_kt -= take;
                }
                if *boranium > 0 {
                    let take = (*boranium as u32).min(p.surface.boranium).min(free_kt);
                    p.surface.boranium -= take;
                    f_mins.boranium += take;
                    free_kt -= take;
                }
                if *germanium > 0 {
                    let take = (*germanium as u32).min(p.surface.germanium).min(free_kt);
                    p.surface.germanium -= take;
                    f_mins.germanium += take;
                    free_kt -= take;
                }
                if *colonists > 0 {
                    let take = (*colonists as u32)
                        .min(p.population.saturating_sub(1_000))
                        .min(free_kt * 100);
                    p.population -= take;
                    f_cols += take;
                }

                if let Some(f_mut) = universe.fleets.get_mut(fleet_id) {
                    f_mut.cargo_minerals = f_mins;
                    f_mut.cargo_colonists = f_cols;
                }
                Ok(None)
            } else if planet_owner.is_none() {
                // Unowned planet: allow dumping and loading minerals (never colonists).
                let mut f_mins = f_snapshot.cargo_minerals;
                let (updated_surface, pid) = {
                    let p = &mut universe.planets[pi];
                    if *ironium < 0 {
                        let take = ironium.unsigned_abs().min(f_mins.ironium);
                        f_mins.ironium -= take;
                        p.surface.ironium += take;
                    }
                    if *boranium < 0 {
                        let take = boranium.unsigned_abs().min(f_mins.boranium);
                        f_mins.boranium -= take;
                        p.surface.boranium += take;
                    }
                    if *germanium < 0 {
                        let take = germanium.unsigned_abs().min(f_mins.germanium);
                        f_mins.germanium -= take;
                        p.surface.germanium += take;
                    }

                    let used = f_mins.total() + f_snapshot.cargo_colonists.div_ceil(100);
                    let mut free_kt = cap.saturating_sub(used);

                    if *ironium > 0 {
                        let take = (*ironium as u32).min(p.surface.ironium).min(free_kt);
                        p.surface.ironium -= take;
                        f_mins.ironium += take;
                        free_kt -= take;
                    }
                    if *boranium > 0 {
                        let take = (*boranium as u32).min(p.surface.boranium).min(free_kt);
                        p.surface.boranium -= take;
                        f_mins.boranium += take;
                        free_kt -= take;
                    }
                    if *germanium > 0 {
                        let take = (*germanium as u32).min(p.surface.germanium).min(free_kt);
                        p.surface.germanium -= take;
                        f_mins.germanium += take;
                    }

                    (p.surface, p.id)
                };
                if let Some(f_mut) = universe.fleets.get_mut(fleet_id) {
                    f_mut.cargo_minerals = f_mins;
                }
                let yr = universe.year;
                if let Some(emp_mut) = universe.empires.get_mut(&empire_id) {
                    if let Some(intel) = emp_mut.planet_intel.get_mut(&pid) {
                        intel.owner = None;
                        intel.surface = Some(updated_surface);
                        intel.last_seen_year = yr;
                    } else {
                        emp_mut.planet_intel.insert(
                            pid,
                            crate::state::PlanetIntel {
                                planet_id: pid,
                                last_seen_year: yr,
                                owner: None,
                                env: None,
                                original_env: None,
                                concentrations: None,
                                surface: Some(updated_surface),
                                estimated_pop: None,
                                has_starbase: false,
                                is_orbital_colony: false,
                                defenses: Some(0),
                            },
                        );
                    }
                }
                Ok(None)
            } else {
                // Foreign planet (teammate or enemy):
                // Loading cargo from another empire's planet is strictly blocked (including teammates).
                if *ironium > 0 || *boranium > 0 || *germanium > 0 || *colonists > 0 {
                    return Err("Cannot load cargo from another empire's planet".to_string());
                }
                let p_owner_id = planet_owner.ok_or_else(|| "Planet owner missing".to_string())?;
                let is_teammate = same_team(universe, empire_id, p_owner_id);
                if *colonists < 0 && is_teammate {
                    return Err("Cannot drop colonists onto a teammate's planet".to_string());
                }

                // Unloading minerals is always allowed onto any planet (own, teammate, enemy, unowned).
                let mut f_mins = f_snapshot.cargo_minerals;
                let (min_moved, updated_surface, pid) = {
                    let p = &mut universe.planets[pi];
                    let mut moved = false;
                    if *ironium < 0 {
                        let take = ironium.unsigned_abs().min(f_mins.ironium);
                        if take > 0 {
                            f_mins.ironium -= take;
                            p.surface.ironium += take;
                            moved = true;
                        }
                    }
                    if *boranium < 0 {
                        let take = boranium.unsigned_abs().min(f_mins.boranium);
                        if take > 0 {
                            f_mins.boranium -= take;
                            p.surface.boranium += take;
                            moved = true;
                        }
                    }
                    if *germanium < 0 {
                        let take = germanium.unsigned_abs().min(f_mins.germanium);
                        if take > 0 {
                            f_mins.germanium -= take;
                            p.surface.germanium += take;
                            moved = true;
                        }
                    }
                    (moved, p.surface, p.id)
                };
                if min_moved {
                    if let Some(f_mut) = universe.fleets.get_mut(fleet_id) {
                        f_mut.cargo_minerals = f_mins;
                    }
                    if let Some(emp_mut) = universe.empires.get_mut(&empire_id) {
                        if let Some(intel) = emp_mut.planet_intel.get_mut(&pid) {
                            intel.surface = Some(updated_surface);
                            intel.last_seen_year = universe.year;
                        }
                    }
                }

                // Enemy planet: unloading colonists triggers Ground Invasion if valid!
                if *colonists < 0 && !is_teammate {
                    let drop = colonists.unsigned_abs().min(f_snapshot.cargo_colonists);
                    if drop > 0 {
                        if emp.race.prt == Prt::Ar {
                            return Err(
                                "Alternate Reality colonists cannot survive on planetary surfaces"
                                    .to_string(),
                            );
                        }
                        if universe.planets[pi].is_orbital_colony {
                            return Err("Cannot ground-invade an orbital colony".to_string());
                        }
                        if universe.planets[pi].starbase.is_some() {
                            return Err(
                                "Cannot invade planet protected by an Orbital Starbase".to_string()
                            );
                        }
                        if has_armed_enemy_orbiters(universe, pi, empire_id) {
                            return Err("Cannot invade while armed enemy warships guard the orbit"
                                .to_string());
                        }
                        if let Some(f_mut) = universe.fleets.get_mut(fleet_id) {
                            f_mut.cargo_colonists -= drop;
                        }
                        resolve_ground_invasion(universe, empire_id, pi, drop);
                    }
                }
                Ok(None)
            }
        }
        FleetOp::TransferFuel {
            source_fleet_id,
            target_fleet_id,
            amount,
        } => {
            if source_fleet_id == target_fleet_id {
                return Err("Cannot transfer fuel within the same fleet".to_string());
            }
            let emp = universe
                .empires
                .get(&empire_id)
                .cloned()
                .ok_or_else(|| "Empire not found".to_string())?;
            let src = universe
                .fleets
                .get(source_fleet_id)
                .cloned()
                .ok_or_else(|| format!("Source fleet {} not found", source_fleet_id))?;
            let tgt = universe
                .fleets
                .get(target_fleet_id)
                .cloned()
                .ok_or_else(|| format!("Target fleet {} not found", target_fleet_id))?;
            if src.owner != empire_id || tgt.owner != empire_id {
                return Err("Cannot transfer fuel for another empire's fleet".to_string());
            }
            if coord_key(src.x, src.y) != coord_key(tgt.x, tgt.y) {
                return Err("Fleets must share the same location to transfer fuel".to_string());
            }
            let tgt_cap = fleet_fuel_capacity(&tgt, &emp);
            let moved = (*amount)
                .min(src.fuel)
                .min(tgt_cap.saturating_sub(tgt.fuel));
            if let Some(s) = universe.fleets.get_mut(source_fleet_id) {
                s.fuel -= moved;
            }
            if let Some(t) = universe.fleets.get_mut(target_fleet_id) {
                t.fuel += moved;
            }
            Ok(None)
        }
        FleetOp::TransferSalvage {
            fleet_id,
            salvage_id,
            ironium,
            boranium,
            germanium,
        } => {
            let emp = universe
                .empires
                .get(&empire_id)
                .cloned()
                .ok_or_else(|| "Empire not found".to_string())?;
            let f_snap = universe
                .fleets
                .get(fleet_id)
                .cloned()
                .ok_or_else(|| format!("Fleet {} not found", fleet_id))?;
            if f_snap.owner != empire_id {
                return Err("Cannot transfer salvage for another empire's fleet".to_string());
            }
            let s_snap = universe
                .salvage
                .get(salvage_id)
                .cloned()
                .ok_or_else(|| format!("Salvage {} not found", salvage_id))?;
            if coord_key(f_snap.x, f_snap.y) != coord_key(s_snap.x, s_snap.y) {
                return Err("Fleet must share the same location as the salvage pile".to_string());
            }
            let cap = fleet_cargo_capacity(&f_snap, &emp);
            let mut f_mins = f_snap.cargo_minerals;
            let mut s_mins = s_snap.minerals;

            if *ironium < 0 {
                let take = ironium.unsigned_abs().min(f_mins.ironium);
                f_mins.ironium -= take;
                s_mins.ironium = s_mins.ironium.saturating_add(take);
            }
            if *boranium < 0 {
                let take = boranium.unsigned_abs().min(f_mins.boranium);
                f_mins.boranium -= take;
                s_mins.boranium = s_mins.boranium.saturating_add(take);
            }
            if *germanium < 0 {
                let take = germanium.unsigned_abs().min(f_mins.germanium);
                f_mins.germanium -= take;
                s_mins.germanium = s_mins.germanium.saturating_add(take);
            }

            let used = f_mins.total() + f_snap.cargo_colonists.div_ceil(100);
            let mut free_kt = cap.saturating_sub(used);

            if *ironium > 0 {
                let take = (*ironium as u32).min(s_mins.ironium).min(free_kt);
                s_mins.ironium -= take;
                f_mins.ironium = f_mins.ironium.saturating_add(take);
                free_kt -= take;
            }
            if *boranium > 0 {
                let take = (*boranium as u32).min(s_mins.boranium).min(free_kt);
                s_mins.boranium -= take;
                f_mins.boranium = f_mins.boranium.saturating_add(take);
                free_kt -= take;
            }
            if *germanium > 0 {
                let take = (*germanium as u32).min(s_mins.germanium).min(free_kt);
                s_mins.germanium -= take;
                f_mins.germanium = f_mins.germanium.saturating_add(take);
            }

            if let Some(f_mut) = universe.fleets.get_mut(fleet_id) {
                f_mut.cargo_minerals = f_mins;
            }
            if s_mins.total() == 0 {
                universe.salvage.remove(salvage_id);
            } else if let Some(s_mut) = universe.salvage.get_mut(salvage_id) {
                s_mut.minerals = s_mins;
            }
            Ok(None)
        }
    }
}

fn route_warp_for_planet(fleet: &Fleet, emp: &Empire, dest: &Planet, dist: f32) -> u8 {
    let mut best_ideal = 10u8;
    for (&did, &cnt) in &fleet.ships {
        if cnt > 0 {
            if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                if st.warp_speed > 0 {
                    best_ideal = best_ideal.min(st.warp_speed);
                }
            }
        }
    }
    let has_sb = dest.owner == Some(emp.id) && dest.starbase.is_some();
    if has_sb {
        // Fastest warp affordable with current fuel
        for w in (1..=best_ideal.max(5)).rev() {
            if fleet_leg_fuel(fleet, emp, w, dist) <= fleet.fuel {
                return w;
            }
        }
    }
    best_ideal.clamp(1, 10)
}

pub fn fleet_max_warp(fleet: &Fleet, universe: &UniverseState) -> u8 {
    let Some(emp) = universe.empires.get(&fleet.owner) else {
        return 5;
    };
    fleet
        .ships
        .iter()
        .filter(|(_, &cnt)| cnt > 0)
        .filter_map(|(did, _)| emp.designs.iter().find(|d| d.id == *did))
        .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).warp_speed)
        .filter(|&w| w > 0)
        .min()
        .unwrap_or(5)
}

fn resolve_mine_hits_along_segment(
    universe: &mut UniverseState,
    fid: FleetId,
    used_warp: u8,
    start: (f32, f32),
    end: (f32, f32),
    rng: &mut ChaCha8Rng,
) -> bool {
    let (start_x, start_y) = start;
    let (end_x, end_y) = end;
    let dist = ((end_x - start_x).powi(2) + (end_y - start_y).powi(2)).sqrt();
    if dist < 0.5 || universe.minefields.is_empty() {
        return false;
    }
    let Some(f_owner) = universe.fleets.get(&fid).map(|f| f.owner) else {
        return false;
    };
    let safe_warp_bonus = universe
        .empires
        .get(&f_owner)
        .map(|e| match e.race.prt {
            Prt::Ss => 1u8,
            Prt::Sd => 2u8,
            _ => 0u8,
        })
        .unwrap_or(0);
    let seg_dx = end_x - start_x;
    let seg_dy = end_y - start_y;
    let seg_len_sq = seg_dx * seg_dx + seg_dy * seg_dy;
    let candidate_ids: Vec<u32> = universe
        .minefields
        .iter()
        .filter(|(_, mf)| {
            if !is_hostile(universe, mf.owner, f_owner) || mf.mines == 0 {
                return false;
            }
            let t = if seg_len_sq > 0.0 {
                (((mf.x - start_x) * seg_dx + (mf.y - start_y) * seg_dy) / seg_len_sq)
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = start_x + t * seg_dx;
            let cy = start_y + t * seg_dy;
            let d2 = (cx - mf.x).powi(2) + (cy - mf.y).powi(2);
            d2 <= mf.mines as f32 + 2.0
        })
        .map(|(&id, _)| id)
        .collect();
    if candidate_ids.is_empty() {
        return false;
    }

    let steps = (dist.floor() as u32).max(1);
    for step in 1..=steps {
        let frac = (step as f32 / dist).min(1.0);
        let px = start_x + (end_x - start_x) * frac;
        let py = start_y + (end_y - start_y) * frac;

        for mt in [MineType::Standard, MineType::Heavy, MineType::SpeedTrap] {
            let (base_safe_warp, base_p, dmg_n, dmg_r, min_n, min_r) = mine_type_stats(mt);
            let safe_warp = base_safe_warp.saturating_add(safe_warp_bonus);
            if used_warp <= safe_warp {
                continue;
            }
            let hit_mf_id = candidate_ids.iter().copied().find(|&id| {
                universe.minefields.get(&id).is_some_and(|mf| {
                    is_hostile(universe, mf.owner, f_owner)
                        && mf.mine_type == mt
                        && mf.mines > 0
                        && (px - mf.x).powi(2) + (py - mf.y).powi(2) <= mf.mines as f32
                })
            });

            if let Some(mf_id) = hit_mf_id {
                let p_hit = ((used_warp - safe_warp) as f32 * base_p).clamp(0.0, 1.0);
                if rng.gen::<f32>() < p_hit {
                    let mf_owner = universe.minefields[&mf_id].owner;
                    if let Some(mf) = universe.minefields.get_mut(&mf_id) {
                        let m = mf.mines;
                        let removed = if m < 200 {
                            10
                        } else if m <= 1000 {
                            (m * 5) / 100
                        } else if m <= 5000 {
                            50
                        } else {
                            m / 100
                        };
                        mf.mines = m.saturating_sub(removed);
                    }
                    if universe
                        .minefields
                        .get(&mf_id)
                        .map(|m| m.mines == 0)
                        .unwrap_or(false)
                    {
                        universe.minefields.remove(&mf_id);
                    }

                    let emp_snap = universe.empires.get(&f_owner).cloned();
                    let outcome = universe.fleets.get_mut(&fid).map(|f| {
                        let fleet_name = f.name.clone();
                        let old_total = f.total_ships();
                        f.x = px;
                        f.y = py;
                        if let Some(emp) = emp_snap {
                            let has_ram = fleet_has_ramscoop(f, &emp);
                            let dmg_eng = if has_ram { dmg_r } else { dmg_n };
                            let min_dmg = if has_ram { min_r } else { min_n };
                            let designs_cnt: Vec<(DesignId, u32)> = f
                                .ships
                                .iter()
                                .filter(|(_, &c)| c > 0)
                                .map(|(&d, &c)| (d, c))
                                .collect();
                            for (did, cnt) in designs_cnt {
                                if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
                                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                                    let total_dmg =
                                        min_dmg.max(cnt * st.engine_count.max(1) * dmg_eng);
                                    if total_dmg > 0 {
                                        let shield_abs = (total_dmg / 2).min(cnt * st.shields);
                                        let armor_hit = total_dmg - shield_abs;
                                        let prev_dmg = *f.armor_damage.get(&did).unwrap_or(&0);
                                        let rem_arm = (cnt * st.armor)
                                            .saturating_sub(prev_dmg)
                                            .saturating_sub(armor_hit);
                                        let new_cnt = if st.armor == 0 {
                                            0
                                        } else {
                                            rem_arm.div_ceil(st.armor)
                                        };
                                        if new_cnt == 0 {
                                            f.ships.remove(&did);
                                            f.armor_damage.remove(&did);
                                        } else {
                                            f.ships.insert(did, new_cnt);
                                            let rem_dmg = new_cnt * st.armor - rem_arm;
                                            if rem_dmg > 0 {
                                                f.armor_damage.insert(did, rem_dmg);
                                            } else {
                                                f.armor_damage.remove(&did);
                                            }
                                        }
                                    }
                                }
                            }
                            clamp_fleet_cargo_and_fuel(f, &emp);
                        }
                        let new_total = f.total_ships();
                        let lost_ships = old_total.saturating_sub(new_total);
                        (fleet_name, lost_ships, new_total == 0)
                    });
                    if let Some((_fleet_name, lost_ships, remove_fleet)) = outcome {
                        if remove_fleet {
                            retire_fleet(universe, fid);
                            universe.fleets.remove(&fid);
                            clear_intercepts_for_destroyed_targets(
                                universe,
                                &BTreeSet::from([mf_owner]),
                                &BTreeSet::from([fid]),
                            );
                        } else {
                            universe
                                .turn_mine_contacts
                                .entry(mf_owner)
                                .or_default()
                                .insert(fid);
                        }
                        push_log(
                            universe,
                            f_owner,
                            TurnEvent::MinefieldHitOwnFleet {
                                fleet_id: fid,
                                mine_type: mt,
                                x: px,
                                y: py,
                                ships_lost: lost_ships,
                            },
                        );
                        push_log(
                            universe,
                            mf_owner,
                            TurnEvent::MinefieldStruckEnemy {
                                mine_type: mt,
                                x: px,
                                y: py,
                                ships_lost: lost_ships,
                            },
                        );
                    }
                    return true;
                }
            }
        }
    }
    false
}

fn move_and_resolve_packets(
    universe: &mut UniverseState,
    packet_ids: &[PacketId],
    launch_half: bool,
) {
    let mut pkt_rng =
        ChaCha8Rng::seed_from_u64(universe.seed ^ (universe.year as u64).wrapping_mul(0x5041_4B54));
    for &pid in packet_ids {
        let Some(mut pkt) = universe.packets.get(&pid).cloned() else {
            continue;
        };
        let sender_prt = universe.empires.get(&pkt.owner).map(|e| e.race.prt);
        let Some(dest_idx) = universe
            .planets
            .iter()
            .position(|p| p.id == pkt.dest_planet_id)
        else {
            universe.packets.remove(&pid);
            continue;
        };
        let (dx_p, dy_p) = (universe.planets[dest_idx].x, universe.planets[dest_idx].y);
        let dx = dx_p - pkt.x;
        let dy = dy_p - pkt.y;
        let dist = (dx * dx + dy * dy).sqrt();
        let full_yr_dist = (pkt.warp.max(1) as f32).powi(2);
        let max_fly = if launch_half {
            full_yr_dist * 0.5
        } else {
            full_yr_dist
        };
        let traveled = dist.min(max_fly);
        let year_frac = (traveled / full_yr_dist).clamp(0.0, if launch_half { 0.5 } else { 1.0 });

        // Prorated decay for overflung packets (+1: 10%/yr, +2: 25%/yr, +3: 50%/yr; min 10 kT/yr per mineral present).
        // Classic Stars! Packet Physics (PP) halves decay rate and minimum loss (5%/12.5%/25% per yr, min 5 kT/yr).
        // IT sends suffer a minimum 10%/yr decay even at safe_warp.
        let over = pkt.warp.saturating_sub(pkt.safe_warp);
        let base_over_rate = match over {
            0 => 0.0f32,
            1 => 0.10f32,
            2 => 0.25f32,
            _ => 0.50f32,
        };
        let is_pp = sender_prt == Some(Prt::Pp);
        let annual_rate = if sender_prt == Some(Prt::It) {
            base_over_rate.max(0.10)
        } else if is_pp {
            base_over_rate * 0.5
        } else {
            base_over_rate
        };
        let min_annual_loss = if is_pp { 5 } else { 10 };
        if annual_rate > 0.0 {
            let decay_one = |amt: u32| -> u32 {
                if amt == 0 {
                    return 0;
                }
                let annual_loss = ((amt as f32 * annual_rate).floor() as u32)
                    .max(min_annual_loss)
                    .min(amt);
                let step_loss = ((annual_loss as f32 * year_frac).round() as u32).min(amt);
                amt.saturating_sub(step_loss)
            };
            pkt.minerals.ironium = decay_one(pkt.minerals.ironium);
            pkt.minerals.boranium = decay_one(pkt.minerals.boranium);
            pkt.minerals.germanium = decay_one(pkt.minerals.germanium);
        }

        if pkt.minerals.total() == 0 {
            universe.packets.remove(&pid);
            continue;
        }

        // Move or arrive, and allow PP packets to perform a W^2 ly penetrating scan in flight / on arrival.
        let (scan_x, scan_y) = if dist <= max_fly + 0.5 {
            (dx_p, dy_p)
        } else if dist > 0.001 {
            (
                pkt.x + (dx / dist) * traveled,
                pkt.y + (dy / dist) * traveled,
            )
        } else {
            (pkt.x, pkt.y)
        };
        if sender_prt == Some(Prt::Pp) {
            let year = universe.year;
            let scan_r = pp_packet_scan_range(pkt.warp);
            let scanned: Vec<(PlanetId, PlanetIntel)> = universe
                .planets
                .iter()
                .filter(|p| (p.x - scan_x).powi(2) + (p.y - scan_y).powi(2) <= scan_r * scan_r)
                .map(|p| {
                    let dist2 = (p.x - scan_x).powi(2) + (p.y - scan_y).powi(2);
                    let sb_cloak = starbase_cloak_pct(universe, p);
                    let eff_r = scan_r * (1.0 - sb_cloak / 100.0).max(0.0);
                    let sb_vis = p.starbase.is_some()
                        && (p.owner == Some(pkt.owner) || (eff_r > 0.0 && dist2 <= eff_r * eff_r));
                    (
                        p.id,
                        PlanetIntel {
                            planet_id: p.id,
                            last_seen_year: year,
                            owner: p.owner,
                            env: Some(p.env),
                            original_env: Some(p.original_env),
                            concentrations: Some(p.concentrations),
                            surface: Some(p.surface),
                            estimated_pop: if p.owner.is_some()
                                && (p.owner == Some(pkt.owner) || !p.is_orbital_colony)
                            {
                                Some(p.population)
                            } else {
                                None
                            },
                            has_starbase: sb_vis,
                            is_orbital_colony: p.is_orbital_colony,
                            defenses: Some(p.defenses),
                        },
                    )
                })
                .collect();
            if let Some(emp) = universe.empires.get_mut(&pkt.owner) {
                for (id, intel) in scanned {
                    emp.planet_intel.insert(id, intel);
                }
            }
        }

        if dist <= max_fly + 0.5 {
            // Arrived at destination planet!
            let dest_owner = universe.planets[dest_idx].owner;
            let dest_emp = dest_owner.and_then(|eid| universe.empires.get(&eid).cloned());
            let w_rcvr = dest_emp
                .as_ref()
                .map(|emp| planet_driver_warp(&universe.planets[dest_idx], emp))
                .unwrap_or(0);
            let _pname = universe.planets[dest_idx].name.clone();
            let dest_is_it = dest_emp.as_ref().is_some_and(|e| e.race.prt == Prt::It);

            if pkt.warp <= w_rcvr && !dest_is_it {
                // Safely caught at 100%!
                universe.planets[dest_idx].surface =
                    universe.planets[dest_idx].surface.add(pkt.minerals);
                if let Some(d_owner) = dest_owner {
                    push_log(
                        universe,
                        d_owner,
                        TurnEvent::PacketCaught {
                            planet_id: pkt.dest_planet_id,
                            minerals: pkt.minerals,
                        },
                    );
                }
            } else {
                // Kinetic impact! Caught proportion receives 100%, uncaught hits & leaves 1/3 minerals.
                let spd_pkt = (pkt.warp as f32).powi(2);
                let spd_rcvr = (w_rcvr as f32).powi(2);
                let mut caught_frac = if w_rcvr > 0 {
                    if pkt.warp <= w_rcvr {
                        1.0
                    } else {
                        (spd_rcvr / spd_pkt).clamp(0.0, 1.0)
                    }
                } else {
                    0.0
                };
                if dest_is_it {
                    caught_frac *= 0.5;
                }
                let rec_ratio = caught_frac + (1.0 - caught_frac) / 3.0;
                let deposited = Minerals::new(
                    (pkt.minerals.ironium as f32 * rec_ratio).floor() as u32,
                    (pkt.minerals.boranium as f32 * rec_ratio).floor() as u32,
                    (pkt.minerals.germanium as f32 * rec_ratio).floor() as u32,
                );
                universe.planets[dest_idx].surface =
                    universe.planets[dest_idx].surface.add(deposited);

                // PP packets terraform (I->Grav, B->Temp, G->Rad) + 0.1%/100kT permaform chance on impact!
                if sender_prt == Some(Prt::Pp) {
                    if let Some(ideal) =
                        universe.empires.get(&pkt.owner).map(|e| e.race.ideal_env())
                    {
                        let p = &mut universe.planets[dest_idx];
                        let shifts = [
                            (0usize, pkt.minerals.ironium),
                            (1usize, pkt.minerals.boranium),
                            (2usize, pkt.minerals.germanium),
                        ];
                        for (axis, amt) in shifts {
                            if amt == 0 {
                                continue;
                            }
                            let step = ((amt / 100) as i16).max(if amt >= 50 { 1 } else { 0 });
                            let cur = p.env.get(axis);
                            let target = ideal.get(axis);
                            if cur < target {
                                p.env.set(axis, (cur + step).min(target));
                            } else if cur > target {
                                p.env.set(axis, (cur - step).max(target));
                            }
                            let perm_chance = (amt as f32 / 100.0) * 0.001;
                            if perm_chance >= 1.0 || pkt_rng.gen::<f32>() < perm_chance {
                                let orig = p.original_env.get(axis);
                                if orig < target {
                                    p.original_env.set(axis, (orig + 1).min(target));
                                } else if orig > target {
                                    p.original_env.set(axis, (orig - 1).max(target));
                                }
                            }
                        }
                    }
                }

                if let Some(d_owner) = dest_owner {
                    let mass = pkt.minerals.total() as f32 * (1.0 - caught_frac);
                    let spd_diff = (spd_pkt - spd_rcvr).max(if dest_is_it { 12.0 } else { 0.0 });
                    let dmg_raw = spd_diff * mass / 160.0;
                    let cov = dest_emp
                        .as_ref()
                        .map(|de| {
                            defense_coverage_for_race(
                                universe.planets[dest_idx].defenses,
                                &de.tech,
                                &de.race,
                            )
                        })
                        .unwrap_or(0.0);
                    let dmg_eff = dmg_raw * (1.0 - cov);
                    let p = &mut universe.planets[dest_idx];
                    let pop_kill = if dmg_eff <= 0.01 {
                        0
                    } else {
                        ((dmg_eff * p.population as f32 / 1000.0).floor() as u32)
                            .max((dmg_eff * 100.0).floor() as u32)
                            .min(p.population)
                    };
                    let def_kill = ((p.defenses as f32 * dmg_eff / 1000.0).floor() as u32)
                        .max((dmg_eff / 20.0).floor() as u32)
                        .min(p.defenses);
                    p.population -= pop_kill;
                    p.defenses -= def_kill;
                    let wiped = p.population == 0;
                    if wiped {
                        let ca_owner = dest_emp.as_ref().is_some_and(|de| de.race.prt == Prt::Ca);
                        clear_unowned_planet(p);
                        if ca_owner {
                            p.env = p.original_env;
                        }
                    }
                    push_log(
                        universe,
                        d_owner,
                        TurnEvent::PacketStruckOwnPlanet {
                            planet_id: pkt.dest_planet_id,
                            warp: pkt.warp,
                            pop_lost: pop_kill,
                            defenses_lost: def_kill,
                            salvaged: deposited,
                        },
                    );
                    if pkt.owner != d_owner {
                        push_log(
                            universe,
                            pkt.owner,
                            TurnEvent::PacketStruckEnemyPlanet {
                                planet_id: pkt.dest_planet_id,
                                pop_lost: pop_kill,
                                defenses_lost: def_kill,
                                wiped,
                            },
                        );
                    }
                }
            }
            universe.packets.remove(&pid);
        } else {
            pkt.x = scan_x;
            pkt.y = scan_y;
            universe.packets.insert(pid, pkt);
        }
    }
}

struct PatrolScramble {
    fid: FleetId,
    tid: FleetId,
    tx: f32,
    ty: f32,
    warp: u8,
    owner: EmpireId,
    dist: f32,
}

/// Returns nearest visible hostile fleet within `radius` (of `anchor` if given, or fleet pos) and `>= min_dist2`.
fn find_patrol_scramble(
    universe: &UniverseState,
    f_snap: &Fleet,
    radius: u32,
    warp: u8,
    min_dist2: f32,
    anchor: Option<(f32, f32)>,
    vis_cache: &mut BTreeMap<EmpireId, BTreeSet<FleetId>>,
) -> Option<PatrolScramble> {
    let vis = vis_cache
        .entry(f_snap.owner)
        .or_insert_with(|| visible_fleet_ids_for_empire(universe, f_snap.owner));
    let r2 = (radius as f32).powi(2);
    let (ax, ay) = anchor.unwrap_or((f_snap.x, f_snap.y));
    let mut best: Option<(f32, FleetId, f32, f32)> = None;
    for &tid in vis.iter() {
        if let Some(tf) = universe.fleets.get(&tid) {
            if is_hostile(universe, tf.owner, f_snap.owner) && tf.total_ships() > 0 {
                let anchor_d2 = (tf.x - ax).powi(2) + (tf.y - ay).powi(2);
                let fleet_d2 = (tf.x - f_snap.x).powi(2) + (tf.y - f_snap.y).powi(2);
                if anchor_d2 <= r2
                    && fleet_d2 >= min_dist2
                    && best.as_ref().is_none_or(|b| fleet_d2 < b.0)
                {
                    best = Some((fleet_d2, tid, tf.x, tf.y));
                }
            }
        }
    }
    best.map(|(d2, tid, tx, ty)| PatrolScramble {
        fid: f_snap.id,
        tid,
        tx,
        ty,
        warp: warp.clamp(1, 10),
        owner: f_snap.owner,
        dist: d2.sqrt(),
    })
}

/// Inserts Patrol intercept waypoints at index 0 and records scramble notifications.
fn apply_patrol_scrambles(universe: &mut UniverseState, scrambles: Vec<PatrolScramble>) {
    for sc in scrambles {
        if let Some(f) = universe.fleets.get_mut(&sc.fid) {
            f.waypoints.insert(
                0,
                Waypoint {
                    x: sc.tx,
                    y: sc.ty,
                    planet_id: None,
                    target_fleet_id: Some(sc.tid),
                    warp: sc.warp,
                    task: WaypointTask::None,
                },
            );
        }
        push_log(
            universe,
            sc.owner,
            TurnEvent::PatrolScrambled {
                fleet_id: sc.fid,
                target_fleet_id: sc.tid,
                dist: sc.dist.round() as u32,
            },
        );
    }
}

fn active_intercept_target(universe: &UniverseState, fid: FleetId) -> Option<FleetId> {
    universe
        .fleets
        .get(&fid)
        .and_then(|f| f.waypoints.first())
        .and_then(|wp| wp.target_fleet_id)
        .filter(|&tid| tid != fid)
}

#[allow(clippy::too_many_arguments)]
fn move_single_fleet(
    universe: &mut UniverseState,
    fid: FleetId,
    intercept_pass: bool,
    is_intercept: bool,
    moved_fleets: &mut BTreeSet<FleetId>,
    no_repair_fleets: &mut BTreeSet<FleetId>,
    used_warps: &mut BTreeMap<FleetId, u8>,
    mine_rng: &mut ChaCha8Rng,
    wh_jump_rng: &mut ChaCha8Rng,
) {
    if intercept_pass && is_intercept {
        let mut lost_intercept: Option<(EmpireId, String, FleetId)> = None;
        let target_pos = universe.fleets.get(&fid).and_then(|f| {
            let tid = f.waypoints.first().and_then(|wp| wp.target_fleet_id)?;
            if !fleet_visible_to_empire(universe, f.owner, tid) {
                lost_intercept = Some((f.owner, f.name.clone(), tid));
                return None;
            }
            universe.fleets.get(&tid).map(|tf| (tf.x, tf.y))
        });
        if let Some(f) = universe.fleets.get_mut(&fid) {
            if let Some((tx, ty)) = target_pos {
                if let Some(wp) = f.waypoints.first_mut() {
                    wp.x = tx;
                    wp.y = ty;
                }
            } else if f
                .waypoints
                .get(1)
                .is_some_and(|w| matches!(w.task, WaypointTask::Patrol { .. }))
            {
                // Patrol scramble lost sight of target -> return to Patrol waypoint immediately.
                f.waypoints.remove(0);
            } else if let Some(wp) = f.waypoints.first_mut() {
                wp.target_fleet_id = None;
            }
        }
        if let Some((owner, _fname, tid)) = lost_intercept {
            push_log(
                universe,
                owner,
                TurnEvent::InterceptLostTarget {
                    fleet_id: fid,
                    target_fleet_id: tid,
                },
            );
        }
    }

    let Some(f_snap) = universe.fleets.get(&fid).cloned() else {
        return;
    };
    let Some(emp_snap) = universe.empires.get(&f_snap.owner).cloned() else {
        return;
    };
    let free_warp = fleet_free_warp(&f_snap, &emp_snap);

    let mut seg_move: Option<(f32, f32, f32, f32, u8)> = None;
    let mut ran_out_of_fuel = false;
    let mut ce_stalled = false;
    let mut gate_log: Option<(EmpireId, TurnEvent)> = None;
    let mut gate_lost = false;
    let mut gate_dump: Option<(PlanetId, Minerals, u32)> = None;

    // Check if first active waypoint (after zero-dist Task::None cleanup) is a Stargate jump.
    if !intercept_pass {
        let mut pre_wps = f_snap.waypoints.clone();
        let mut cur_x = f_snap.x;
        let mut cur_y = f_snap.y;
        let mut rot = 0usize;
        let max_rot = pre_wps.len();
        while let Some(wp) = pre_wps.first().cloned() {
            let dx = wp.x - cur_x;
            let dy = wp.y - cur_y;
            let d = (dx * dx + dy * dy).sqrt();
            if wp.task == WaypointTask::None
                && (!d.is_finite() || d < 0.5)
                && pre_wps.len() > 1
                && rot < max_rot
            {
                cur_x = wp.x;
                cur_y = wp.y;
                let done = pre_wps.remove(0);
                if f_snap.repeat_orders {
                    pre_wps.push(done);
                }
                rot += 1;
            } else {
                break;
            }
        }
        if let Some(Waypoint {
            task: WaypointTask::Stargate { dest_planet_id },
            ..
        }) = pre_wps.first().cloned()
        {
            let gate_cap = |p: &Planet| -> Option<(u32, u32)> {
                let owner = p.owner?;
                let sb_id = p.starbase?;
                let p_emp = universe.empires.get(&owner)?;
                let d = p_emp.designs.iter().find(|d| d.id == sb_id)?;
                let st = compute_design_stats_for_race(d, &p_emp.tech, &p_emp.race);
                if st.stargate_mass > 0 && st.stargate_range > 0 {
                    Some((st.stargate_mass, st.stargate_range))
                } else {
                    None
                }
            };
            let src_info = universe
                .planets
                .iter()
                .find(|p| {
                    p.owner
                        .is_some_and(|o| same_team(universe, f_snap.owner, o))
                        && coord_key(p.x, p.y) == coord_key(cur_x, cur_y)
                })
                .map(|sp| (sp.id, sp.owner, sp.name.clone(), sp.x, sp.y, gate_cap(sp)));
            let dst_info = universe
                .planets
                .iter()
                .find(|p| {
                    p.id == dest_planet_id
                        && p.owner
                            .is_some_and(|o| same_team(universe, f_snap.owner, o))
                })
                .map(|dp| (dp.id, dp.owner, dp.name.clone(), dp.x, dp.y, gate_cap(dp)));
            if emp_snap.race.prt == Prt::He {
                push_log(
                    universe,
                    f_snap.owner,
                    TurnEvent::StargateFailed {
                        fleet_id: fid,
                        origin_planet_id: src_info.as_ref().map(|s| s.0),
                        reason: StargateFailureReason::HeBarred,
                    },
                );
                if let Some(f) = universe.fleets.get_mut(&fid) {
                    f.waypoints = pre_wps;
                    advance_or_rotate_waypoint(f);
                }
                return;
            }
            if let (
                Some((sp_id, sp_owner, _sp_name, sp_x, sp_y, src_gate)),
                Some((dp_id, _dp_owner, _dpname, dpx, dpy, dst_gate)),
            ) = (src_info, dst_info)
            {
                if sp_owner != Some(f_snap.owner)
                    && emp_snap.race.prt != Prt::It
                    && f_snap.cargo_colonists > 0
                {
                    push_log(
                        universe,
                        f_snap.owner,
                        TurnEvent::StargateFailed {
                            fleet_id: fid,
                            origin_planet_id: Some(sp_id),
                            reason: StargateFailureReason::TeammateColonistsBarred,
                        },
                    );
                    if let Some(f) = universe.fleets.get_mut(&fid) {
                        f.waypoints = pre_wps;
                        advance_or_rotate_waypoint(f);
                    }
                    return;
                }
                if let (Some((sm, sr)), Some((dm, dr))) = (src_gate, dst_gate) {
                    let safe_mass = sm.min(dm);
                    let safe_range = sr.min(dr);
                    let jump_dist = ((dpx - sp_x).powi(2) + (dpy - sp_y).powi(2)).sqrt();
                    if safe_range < 100_000 && jump_dist > safe_range as f32 * 5.0 {
                        gate_lost = true;
                        gate_log = Some((
                            f_snap.owner,
                            TurnEvent::StargateFailed {
                                fleet_id: fid,
                                origin_planet_id: Some(sp_id),
                                reason: StargateFailureReason::RangeExceeded {
                                    dest_planet_id: dp_id,
                                    dist: jump_dist.round() as u32,
                                    safe_range,
                                },
                            },
                        ));
                    } else if let Some(f) = universe.fleets.get_mut(&fid) {
                        f.waypoints = pre_wps;
                        if emp_snap.race.prt != Prt::It
                            && (f.cargo_colonists > 0 || f.cargo_minerals.total() > 0)
                        {
                            gate_dump = Some((sp_id, f.cargo_minerals, f.cargo_colonists));
                            f.cargo_minerals = Minerals::zero();
                            f.cargo_colonists = 0;
                        }
                        let range_frac = if safe_range >= 100_000 || jump_dist <= safe_range as f32
                        {
                            0.0
                        } else {
                            (jump_dist - safe_range as f32) / (4.0 * safe_range as f32)
                        };
                        let mut ship_losses = 0u32;
                        let ship_keys: Vec<DesignId> = f.ships.keys().copied().collect();
                        for did in ship_keys {
                            let cnt = f.ships.get(&did).copied().unwrap_or(0);
                            if cnt == 0 {
                                continue;
                            }
                            if let Some(d) = emp_snap.designs.iter().find(|x| x.id == did) {
                                let st = compute_design_stats_for_race(
                                    d,
                                    &emp_snap.tech,
                                    &emp_snap.race,
                                );
                                if safe_mass < 100_000 && st.mass > safe_mass.saturating_mul(5) {
                                    f.ships.remove(&did);
                                    f.armor_damage.remove(&did);
                                    ship_losses += cnt;
                                } else {
                                    let mass_frac = if safe_mass >= 100_000 || st.mass <= safe_mass
                                    {
                                        0.0
                                    } else {
                                        (st.mass - safe_mass) as f32 / (4.0 * safe_mass as f32)
                                    };
                                    let overload_frac = (range_frac + mass_frac).clamp(0.0, 0.99);
                                    if overload_frac > 0.0 {
                                        let dmg_total = ((cnt * st.armor) as f32 * overload_frac)
                                            .round()
                                            as u32;
                                        let prev = *f.armor_damage.get(&did).unwrap_or(&0);
                                        let rem_arm = (cnt * st.armor)
                                            .saturating_sub(prev)
                                            .saturating_sub(dmg_total);
                                        let new_cnt = if st.armor == 0 {
                                            0
                                        } else {
                                            rem_arm.div_ceil(st.armor)
                                        };
                                        ship_losses += cnt.saturating_sub(new_cnt);
                                        if new_cnt == 0 {
                                            f.ships.remove(&did);
                                            f.armor_damage.remove(&did);
                                        } else {
                                            f.ships.insert(did, new_cnt);
                                            let new_dmg = new_cnt * st.armor - rem_arm;
                                            if new_dmg > 0 {
                                                f.armor_damage.insert(did, new_dmg);
                                            } else {
                                                f.armor_damage.remove(&did);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if f.total_ships() == 0 {
                            gate_lost = true;
                            gate_log = Some((
                                f_snap.owner,
                                TurnEvent::StargateFailed {
                                    fleet_id: fid,
                                    origin_planet_id: Some(sp_id),
                                    reason: StargateFailureReason::CrushedByOverload {
                                        dest_planet_id: dp_id,
                                    },
                                },
                            ));
                        } else {
                            f.x = dpx;
                            f.y = dpy;
                            advance_or_rotate_waypoint(f);
                            clamp_fleet_cargo_and_fuel(f, &emp_snap);
                            moved_fleets.insert(fid);
                            no_repair_fleets.insert(fid);
                            gate_log = Some((
                                f_snap.owner,
                                TurnEvent::StargateJumped {
                                    fleet_id: fid,
                                    dest_planet_id: dp_id,
                                    dist: jump_dist.round() as u32,
                                    ship_losses,
                                },
                            ));
                        }
                    }
                    if let Some((sp_id, mins, cols)) = gate_dump {
                        if let Some(p_mut) = universe.planets.iter_mut().find(|p| p.id == sp_id) {
                            p_mut.surface = p_mut.surface.add(mins);
                            p_mut.population += cols;
                        }
                    }
                    if gate_lost {
                        retire_fleet(universe, fid);
                        universe.fleets.remove(&fid);
                    }
                    if let Some((e, ev)) = gate_log {
                        push_log(universe, e, ev);
                    }
                    return;
                }
            }
            let ev = gate_log
                .map(|(_, e)| e)
                .unwrap_or(TurnEvent::StargateFailed {
                    fleet_id: fid,
                    origin_planet_id: None,
                    reason: StargateFailureReason::MissingGate,
                });
            push_log(universe, f_snap.owner, ev);
            if let Some(f) = universe.fleets.get_mut(&fid) {
                f.waypoints = pre_wps;
                advance_or_rotate_waypoint(f);
            }
            return;
        }
    }

    {
        let Some(f) = universe.fleets.get_mut(&fid) else {
            return;
        };
        let mut rotations = 0usize;
        let max_wps = f.waypoints.len().min(MAX_FLEET_WAYPOINTS);
        while let Some(wp) = f.waypoints.first().cloned() {
            if !wp.x.is_finite() || !wp.y.is_finite() {
                f.waypoints.remove(0);
                continue;
            }
            if !intercept_pass && wp.target_fleet_id.is_some_and(|tid| tid != fid) {
                // Popping a 0-distance placeholder wp[0] exposed an intercept waypoint;
                // yield to Pass 2 so the target moves first and live coordinates refresh.
                break;
            }
            let dx = wp.x - f.x;
            let dy = wp.y - f.y;
            let dist = (dx * dx + dy * dy).sqrt();
            if !dist.is_finite() || dist < 0.5 {
                f.x = wp.x;
                f.y = wp.y;
                if wp.target_fleet_id.is_some() {
                    break;
                }
                if wp.task == WaypointTask::None
                    && wp.planet_id.is_none()
                    && f.waypoints
                        .get(1)
                        .is_some_and(|w| matches!(w.task, WaypointTask::Patrol { .. }))
                {
                    f.waypoints.remove(0);
                    rotations += 1;
                    continue;
                }
                if wp.task == WaypointTask::None && f.waypoints.len() > 1 && rotations < max_wps {
                    advance_or_rotate_waypoint(f);
                    rotations += 1;
                    continue;
                } else {
                    break;
                }
            }
            let req_warp = wp.warp.clamp(1, 10);
            let used_warp = if f.fuel == 0 && req_warp > free_warp {
                free_warp
            } else {
                req_warp
            };
            if emp_snap.race.has_lrt(Lrt::Ce) && used_warp > 6 && mine_rng.gen::<f32>() < 0.10 {
                ce_stalled = true;
                break;
            }
            let max_step = (used_warp as f32).powi(2);
            let planned_dist = dist.min(max_step);
            let leg_fuel = fleet_leg_fuel(f, &emp_snap, used_warp, planned_dist);

            let start_x = f.x;
            let start_y = f.y;
            let actual_dist = if f.fuel >= leg_fuel {
                f.fuel -= leg_fuel;
                planned_dist
            } else if leg_fuel > 0 {
                // Out of fuel mid-flight: burn remaining fuel, then coast remaining year frac at free_warp!
                let d_powered = planned_dist * (f.fuel as f32 / leg_fuel as f32);
                f.fuel = 0;
                ran_out_of_fuel = true;
                let frac_rem = (1.0 - d_powered / max_step.max(1.0)).clamp(0.0, 1.0);
                let d_coast = frac_rem * (free_warp as f32).powi(2);
                dist.min(d_powered + d_coast)
            } else {
                planned_dist
            };

            if dist <= actual_dist + 0.05 {
                f.x = wp.x;
                f.y = wp.y;
            } else {
                f.x += (dx / dist) * actual_dist;
                f.y += (dy / dist) * actual_dist;
            }
            moved_fleets.insert(fid);
            used_warps.insert(fid, used_warp);
            seg_move = Some((start_x, start_y, f.x, f.y, used_warp));
            break;
        }
    }
    if ce_stalled {
        push_log(
            universe,
            f_snap.owner,
            TurnEvent::CheapEngineStalled { fleet_id: fid },
        );
    }
    if ran_out_of_fuel {
        push_log(
            universe,
            f_snap.owner,
            TurnEvent::OutOfFuel {
                fleet_id: fid,
                free_warp,
            },
        );
    }
    if let Some((sx, sy, ex, ey, used_warp)) = seg_move {
        if resolve_mine_hits_along_segment(universe, fid, used_warp, (sx, sy), (ex, ey), mine_rng) {
            no_repair_fleets.insert(fid);
        }
        if let Some(f) = universe.fleets.get(&fid) {
            let mdx = f.x - sx;
            let mdy = f.y - sy;
            let mdist = (mdx * mdx + mdy * mdy).sqrt();
            if mdist.is_finite() && mdist >= 0.5 {
                let obs_warp = if ran_out_of_fuel {
                    mdist.sqrt().round().clamp(1.0, 10.0) as u8
                } else {
                    used_warp
                };
                universe.fleet_motion.insert(
                    fid,
                    FleetMotion {
                        dx: mdx,
                        dy: mdy,
                        warp: obs_warp,
                    },
                );
            }
        }
    }
    // DESIGN §6.1: wormhole jumps resolve in Step 3 Pass 1 only.
    if !intercept_pass {
        try_wormhole_jump(universe, fid, moved_fleets, wh_jump_rng);
    }
}

fn try_wormhole_jump(
    universe: &mut UniverseState,
    fid: FleetId,
    moved_fleets: &mut BTreeSet<FleetId>,
    rng: &mut ChaCha8Rng,
) {
    let Some(f_snap) = universe.fleets.get(&fid) else {
        return;
    };
    if f_snap.total_ships() == 0 {
        return;
    }
    let Some(wp0) = f_snap.waypoints.first() else {
        return;
    };
    if wp0.task != WaypointTask::Wormhole {
        return;
    }
    // The fleet must have actually arrived at its Wormhole waypoint; passing near an
    // unrelated endpoint mid-route must never trigger a jump.
    if (f_snap.x - wp0.x).hypot(f_snap.y - wp0.y) >= 0.5 {
        return;
    }
    let (wx, wy) = (wp0.x, wp0.y);
    let owner = f_snap.owner;

    // Pick the endpoint nearest the waypoint (within 2.0 ly); ties broken by id order.
    let mut matched: Option<(f32, WormholeId, f32, f32, f32, f32)> = None;
    if universe.enable_wormholes {
        for wh in universe.wormholes.values() {
            for (ex, ey, ox, oy) in [(wh.ax, wh.ay, wh.bx, wh.by), (wh.bx, wh.by, wh.ax, wh.ay)] {
                let d = (wx - ex).hypot(wy - ey);
                if d <= 2.0 && matched.is_none_or(|m| d < m.0) {
                    matched = Some((d, wh.id, ex, ey, ox, oy));
                }
            }
        }
    }
    let Some((_, wh_id, from_x, from_y, to_x, to_y)) = matched else {
        // Wormhole collapsed, disabled, or no endpoint at wp0: clear stale Wormhole task
        // so the fleet does not sit idle forever showing "Entering Wormhole".
        if let Some(f) = universe.fleets.get_mut(&fid) {
            if let Some(wp) = f.waypoints.first_mut() {
                wp.task = WaypointTask::None;
            }
            if f.waypoints.len() > 1 {
                advance_or_rotate_waypoint(f);
            }
        }
        return;
    };

    if let Some(f) = universe.fleets.get_mut(&fid) {
        f.x = to_x;
        f.y = to_y;
        advance_or_rotate_waypoint(f);
    }
    // Observers must not see a pre-jump heading attached to the exit endpoint.
    universe.fleet_motion.remove(&fid);
    moved_fleets.insert(fid);
    if let Some(emp) = universe.empires.get_mut(&owner) {
        emp.known_wormhole_links.insert(wh_id);
    }
    if let Some(wh) = universe.wormholes.get_mut(&wh_id) {
        if rng.gen::<f32>() < 0.15 {
            wh.stability = wh.stability.degrade();
        }
    }
    push_log(
        universe,
        owner,
        TurnEvent::WormholeJump {
            fleet_id: fid,
            from_x,
            from_y,
            to_x,
            to_y,
        },
    );
}

fn advance_mystery_traders_and_refresh_intercepts(universe: &mut UniverseState) {
    if universe.mystery_traders.is_empty() {
        return;
    }
    let tids: Vec<TraderId> = universe.mystery_traders.keys().copied().collect();
    for tid in tids {
        if let Some(tr) = universe.mystery_traders.get_mut(&tid) {
            let dx = tr.dest_x - tr.x;
            let dy = tr.dest_y - tr.y;
            let dist = dx.hypot(dy);
            let step = (tr.warp.clamp(1, 13) as f32).powi(2);
            if dist <= step + 0.05 {
                tr.x = tr.dest_x;
                tr.y = tr.dest_y;
            } else if dist > 0.0 {
                tr.x += (dx / dist) * step;
                tr.y += (dy / dist) * step;
            }
        }
    }
    // Refresh any fleet waypoint targeting a Mystery Trader to the Trader's updated coordinates.
    let trader_pos: BTreeMap<TraderId, (f32, f32)> = universe
        .mystery_traders
        .iter()
        .map(|(&id, t)| (id, (t.x, t.y)))
        .collect();
    for f in universe.fleets.values_mut() {
        for wp in &mut f.waypoints {
            if let WaypointTask::InterceptTrader { trader_id } = wp.task {
                if let Some(&(tx, ty)) = trader_pos.get(&trader_id) {
                    wp.x = tx;
                    wp.y = ty;
                    wp.planet_id = None;
                } else {
                    wp.task = WaypointTask::None;
                }
            }
        }
    }
}

fn resolve_mystery_trader_trades(universe: &mut UniverseState) {
    if universe.mystery_traders.is_empty() {
        return;
    }
    let mut mt_rng = ChaCha8Rng::seed_from_u64(
        universe.seed ^ (universe.year as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x4D54_5244,
    );
    let tids: Vec<TraderId> = universe.mystery_traders.keys().copied().collect();
    let mut departed: Vec<TraderId> = Vec::new();

    for tid in tids {
        let Some(tr_snap) = universe.mystery_traders.get(&tid).cloned() else {
            continue;
        };
        let matching_fids: Vec<FleetId> = universe
            .fleets
            .values()
            .filter(|f| {
                f.total_ships() > 0
                    // Only fleets explicitly ordered to meet this Trader trade; stray or AI
                    // freighters passing by are never absorbed.
                    && f.waypoints.first().is_some_and(|wp| {
                        wp.task == WaypointTask::InterceptTrader { trader_id: tid }
                    })
                    && f.cargo_minerals.total() >= tr_snap.min_minerals
                    && (f.x - tr_snap.x).hypot(f.y - tr_snap.y) <= 2.5
                    && !tr_snap.visited_empires.contains(&f.owner)
            })
            .map(|f| f.id)
            .collect();

        for fid in matching_fids {
            let Some(f_snap) = universe.fleets.get(&fid).cloned() else {
                continue;
            };
            let already_visited = universe
                .mystery_traders
                .get(&tid)
                .is_some_and(|t| t.visited_empires.contains(&f_snap.owner));
            if already_visited {
                continue;
            }
            // Absorb fleet and minerals
            retire_fleet(universe, fid);
            universe.fleets.remove(&fid);
            if let Some(tr) = universe.mystery_traders.get_mut(&tid) {
                tr.visited_empires.insert(f_snap.owner);
            }
            let minerals_given = f_snap.cargo_minerals.total();

            let mut unlocked_part = None;
            let mut tech_boosts: Vec<(TechField, u8)> = Vec::new();

            if let Some(emp) = universe.empires.get_mut(&f_snap.owner) {
                let remaining_parts: Vec<crate::state::ComponentId> = MYSTERY_TRADER_COMPONENTS
                    .iter()
                    .copied()
                    .filter(|cid| !emp.unlocked_mt_parts.contains(cid))
                    .collect();
                if !remaining_parts.is_empty() {
                    let pick = remaining_parts[mt_rng.gen_range(0..remaining_parts.len())];
                    emp.unlocked_mt_parts.insert(pick);
                    unlocked_part = Some(pick);
                }
                let boost_count = if unlocked_part.is_some() { 1 } else { 2 };
                for _ in 0..boost_count {
                    let upgradeable: Vec<TechField> = TechField::ALL
                        .iter()
                        .copied()
                        .filter(|&tf| emp.tech.get(tf) < 26)
                        .collect();
                    if upgradeable.is_empty() {
                        break;
                    }
                    let field = upgradeable[mt_rng.gen_range(0..upgradeable.len())];
                    let new_lvl = (emp.tech.get(field) + 1).min(26);
                    emp.tech.set(field, new_lvl);
                    tech_boosts.push((field, new_lvl));
                }
            }

            push_log(
                universe,
                f_snap.owner,
                TurnEvent::MysteryTraderTrade {
                    fleet_name: f_snap.name,
                    minerals_given,
                    unlocked_part,
                    tech_boosts,
                },
            );
        }

        if (tr_snap.x - tr_snap.dest_x).hypot(tr_snap.y - tr_snap.dest_y) <= 0.5 {
            departed.push(tid);
        }
    }

    if !departed.is_empty() {
        let emp_ids: Vec<EmpireId> = universe.empires.keys().copied().collect();
        for tid in departed {
            universe.mystery_traders.remove(&tid);
            for &eid in &emp_ids {
                push_log(
                    universe,
                    eid,
                    TurnEvent::MysteryTraderDeparted { trader_id: tid },
                );
            }
        }
    }
}

fn resolve_wormhole_lifecycle(universe: &mut UniverseState) {
    if !universe.enable_wormholes {
        return;
    }
    let mut wh_rng = ChaCha8Rng::seed_from_u64(
        universe.seed ^ (universe.year as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x574F_524D,
    );
    let margin = 35.0f32
        .min(universe.width * 0.15)
        .min(universe.height * 0.15);
    let max_x = (universe.width - margin).max(margin + 1.0);
    let max_y = (universe.height - margin).max(margin + 1.0);
    let wh_ids: Vec<WormholeId> = universe.wormholes.keys().copied().collect();
    let pre_endpoints: Vec<(WormholeId, crate::state::WormholeSide, f32, f32)> = universe
        .wormholes
        .values()
        .flat_map(|wh| {
            [
                (wh.id, crate::state::WormholeSide::A, wh.ax, wh.ay),
                (wh.id, crate::state::WormholeSide::B, wh.bx, wh.by),
            ]
        })
        .collect();
    let mut collapsed: Vec<(WormholeId, f32, f32)> = Vec::new();

    for wid in wh_ids {
        // Snapshot other wormholes' positions so drifted endpoints keep >=25 ly separation.
        let other_endpoints: Vec<(f32, f32)> = universe
            .wormholes
            .iter()
            .filter(|(&id, _)| id != wid)
            .flat_map(|(_, w)| [(w.ax, w.ay), (w.bx, w.by)])
            .collect();
        let Some(wh) = universe.wormholes.get_mut(&wid) else {
            continue;
        };
        wh.age = wh.age.saturating_add(1);
        // Subtle annual endpoint drift (10% chance per endpoint), respecting planet/wormhole spacing.
        if wh_rng.gen::<f32>() < 0.10 {
            for _ in 0..12 {
                let ang = wh_rng.gen_range(0.0..std::f32::consts::TAU);
                let dist = wh_rng.gen_range(5.0..=14.0);
                let nx = (wh.ax + ang.cos() * dist).clamp(margin, max_x).round();
                let ny = (wh.ay + ang.sin() * dist).clamp(margin, max_y).round();
                let near_planet = universe
                    .planets
                    .iter()
                    .any(|p| (p.x - nx).hypot(p.y - ny) < 20.0);
                let near_other = (wh.bx - nx).hypot(wh.by - ny) < 25.0
                    || other_endpoints
                        .iter()
                        .any(|&(ox, oy)| (ox - nx).hypot(oy - ny) < 25.0);
                if !near_planet && !near_other {
                    wh.ax = nx;
                    wh.ay = ny;
                    break;
                }
            }
        }
        if wh_rng.gen::<f32>() < 0.10 {
            for _ in 0..12 {
                let ang = wh_rng.gen_range(0.0..std::f32::consts::TAU);
                let dist = wh_rng.gen_range(5.0..=14.0);
                let nx = (wh.bx + ang.cos() * dist).clamp(margin, max_x).round();
                let ny = (wh.by + ang.sin() * dist).clamp(margin, max_y).round();
                let near_planet = universe
                    .planets
                    .iter()
                    .any(|p| (p.x - nx).hypot(p.y - ny) < 20.0);
                let near_other = (wh.ax - nx).hypot(wh.ay - ny) < 25.0
                    || other_endpoints
                        .iter()
                        .any(|&(ox, oy)| (ox - nx).hypot(oy - ny) < 25.0);
                if !near_planet && !near_other {
                    wh.bx = nx;
                    wh.by = ny;
                    break;
                }
            }
        }
        if wh_rng.gen::<f32>() < 0.04 {
            wh.stability = wh.stability.degrade();
        }
        if wh.stability == WormholeStability::Volatile && wh_rng.gen::<f32>() < 0.20 {
            collapsed.push((wid, wh.ax, wh.ay));
        }
    }

    for (wid, cx, cy) in collapsed {
        universe.wormholes.remove(&wid);
        let direct_knowers: Vec<EmpireId> = universe
            .empires
            .iter_mut()
            .filter_map(|(&eid, emp)| {
                if emp.known_wormhole_links.remove(&wid) {
                    Some(eid)
                } else {
                    None
                }
            })
            .collect();
        if !direct_knowers.is_empty() {
            let notify_empires: Vec<EmpireId> = universe
                .empires
                .keys()
                .copied()
                .filter(|&eid| {
                    direct_knowers
                        .iter()
                        .any(|&kid| same_team(universe, eid, kid))
                })
                .collect();
            for eid in notify_empires {
                push_log(universe, eid, TurnEvent::WormholeCollapsed { x: cx, y: cy });
            }
        }
    }

    // Refresh fleet Wormhole waypoints after drift/collapse so fleets never fly to stale
    // coordinates or stall at a collapsed endpoint.
    for f in universe.fleets.values_mut() {
        for wp in &mut f.waypoints {
            if wp.task == WaypointTask::Wormhole {
                let mut best: Option<(f32, WormholeId, crate::state::WormholeSide)> = None;
                for &(wid, side, ox, oy) in &pre_endpoints {
                    let d = (wp.x - ox).hypot(wp.y - oy);
                    if d <= 2.5 && best.is_none_or(|b| d < b.0) {
                        best = Some((d, wid, side));
                    }
                }
                if let Some((_, wid, side)) = best {
                    if let Some(wh) = universe.wormholes.get(&wid) {
                        let (nx, ny) = match side {
                            crate::state::WormholeSide::A => (wh.ax, wh.ay),
                            crate::state::WormholeSide::B => (wh.bx, wh.by),
                        };
                        wp.x = nx;
                        wp.y = ny;
                        wp.planet_id = None;
                    } else {
                        wp.task = WaypointTask::None;
                    }
                } else {
                    wp.task = WaypointTask::None;
                }
            }
        }
    }

    let target = crate::galaxy::target_wormhole_count(universe.width, universe.height);
    if universe.wormholes.len() < target && wh_rng.gen::<f32>() < 0.12 {
        crate::galaxy::spawn_single_wormhole(universe, &mut wh_rng);
    }
}

fn resolve_mystery_trader_spawns(universe: &mut UniverseState) {
    if !universe.enable_mystery_trader
        || universe.year < 2415
        || !universe.mystery_traders.is_empty()
    {
        return;
    }
    let mut mt_rng = ChaCha8Rng::seed_from_u64(
        universe.seed ^ (universe.year as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x4D54_5245,
    );
    if mt_rng.gen::<f32>() >= 0.10 {
        return;
    }
    let w = universe.width;
    let h = universe.height;
    let pad = 10.0f32.min(w * 0.05).min(h * 0.05);
    let edge = mt_rng.gen_range(0u8..4);
    let (sx, sy, dx, dy) = match edge {
        0 => (
            pad,
            mt_rng.gen_range(pad..=(h - pad).max(pad + 1.0)),
            (w - pad).max(pad + 1.0),
            mt_rng.gen_range(pad..=(h - pad).max(pad + 1.0)),
        ),
        1 => (
            (w - pad).max(pad + 1.0),
            mt_rng.gen_range(pad..=(h - pad).max(pad + 1.0)),
            pad,
            mt_rng.gen_range(pad..=(h - pad).max(pad + 1.0)),
        ),
        2 => (
            mt_rng.gen_range(pad..=(w - pad).max(pad + 1.0)),
            pad,
            mt_rng.gen_range(pad..=(w - pad).max(pad + 1.0)),
            (h - pad).max(pad + 1.0),
        ),
        _ => (
            mt_rng.gen_range(pad..=(w - pad).max(pad + 1.0)),
            (h - pad).max(pad + 1.0),
            mt_rng.gen_range(pad..=(w - pad).max(pad + 1.0)),
            pad,
        ),
    };
    let warp = mt_rng.gen_range(7u8..=9);
    let min_minerals = 5000u32;
    let tid = universe.next_trader_id;
    universe.next_trader_id = universe.next_trader_id.saturating_add(1);
    let trader = MysteryTrader {
        id: tid,
        x: sx.round(),
        y: sy.round(),
        dest_x: dx.round(),
        dest_y: dy.round(),
        warp,
        min_minerals,
        visited_empires: BTreeSet::new(),
    };
    let ev = TurnEvent::MysteryTraderArrived {
        trader_id: tid,
        x: trader.x,
        y: trader.y,
        dest_x: trader.dest_x,
        dest_y: trader.dest_y,
        warp,
        min_minerals,
    };
    universe.mystery_traders.insert(tid, trader);
    let emp_ids: Vec<EmpireId> = universe.empires.keys().copied().collect();
    for eid in emp_ids {
        push_log(universe, eid, ev.clone());
    }
}

fn move_fleets(universe: &mut UniverseState) -> (BTreeSet<FleetId>, BTreeSet<FleetId>) {
    advance_mystery_traders_and_refresh_intercepts(universe);
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    let mut moved_fleets = BTreeSet::new();
    let mut no_repair_fleets = BTreeSet::new();
    let mut used_warps: BTreeMap<FleetId, u8> = BTreeMap::new();
    let mut mine_rng = ChaCha8Rng::seed_from_u64(
        universe.seed ^ (universe.year as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x4D49_4E45,
    );
    let mut wh_jump_rng = ChaCha8Rng::seed_from_u64(
        universe.seed ^ (universe.year as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5748_4A4D,
    );

    // Pass 1: Move non-intercepting fleets along planned waypoints.
    // Patrol Transition: Stationary Patrol fleets scan visible enemies after Pass 1 (same-turn Pass 2 intercept) or advance multi-point Patrol loops.
    // Pass 2: Topological intercept/rendezvous waves & Patrol scrambles / loop advances.
    let mut patrol_loop_advancers: BTreeSet<FleetId> = BTreeSet::new();
    let mut vis_cache: BTreeMap<EmpireId, BTreeSet<FleetId>> = BTreeMap::new();

    // Returning Patrol pre-Pass-1 check: a Patrol fleet returning toward its post chains immediately
    // into any visible enemy inside the Patrol anchor circle instead of wasting a full turn flying home.
    let mut pre_scrambles: Vec<PatrolScramble> = Vec::new();
    for &fid in &fids {
        let Some(f_snap) = universe.fleets.get(&fid) else {
            continue;
        };
        let Some(Waypoint {
            x,
            y,
            task: WaypointTask::Patrol { radius, warp },
            ..
        }) = f_snap.waypoints.first()
        else {
            continue;
        };
        if (f_snap.x - x).abs() < 0.5 && (f_snap.y - y).abs() < 0.5 {
            continue;
        }
        if let Some(sc) = find_patrol_scramble(
            universe,
            f_snap,
            *radius,
            *warp,
            0.0,
            Some((*x, *y)),
            &mut vis_cache,
        ) {
            pre_scrambles.push(sc);
        }
    }
    if !pre_scrambles.is_empty() {
        apply_patrol_scrambles(universe, pre_scrambles);
        vis_cache.clear();
    }

    // Pass 1: Move non-intercepting fleets first.
    for &fid in &fids {
        if moved_fleets.contains(&fid) || active_intercept_target(universe, fid).is_some() {
            continue;
        }
        move_single_fleet(
            universe,
            fid,
            false,
            false,
            &mut moved_fleets,
            &mut no_repair_fleets,
            &mut used_warps,
            &mut mine_rng,
            &mut wh_jump_rng,
        );
    }

    // Pass 2 setup: Stationary Patrol fleets scan visible enemies or advance multi-point Patrol loops.
    let mut scrambles: Vec<PatrolScramble> = Vec::new();
    for &fid in &fids {
        if moved_fleets.contains(&fid) {
            continue;
        }
        let Some(f_snap) = universe.fleets.get(&fid) else {
            continue;
        };
        let Some(Waypoint {
            x,
            y,
            task: WaypointTask::Patrol { radius, warp },
            ..
        }) = f_snap.waypoints.first()
        else {
            continue;
        };
        if (f_snap.x - x).abs() >= 0.5 || (f_snap.y - y).abs() >= 0.5 {
            continue;
        }
        if let Some(sc) = find_patrol_scramble(
            universe,
            f_snap,
            *radius,
            *warp,
            0.0,
            Some((*x, *y)),
            &mut vis_cache,
        ) {
            scrambles.push(sc);
        } else if f_snap.waypoints.len() > 1 {
            patrol_loop_advancers.insert(fid);
        }
    }
    apply_patrol_scrambles(universe, scrambles);
    for &fid in &patrol_loop_advancers {
        if let Some(f) = universe.fleets.get_mut(&fid) {
            advance_or_rotate_waypoint(f);
        }
    }
    // Recompute Pass 2 target visibility after Pass 1 movement if Patrol scrambles occurred or targets moved.
    vis_cache.clear();

    // Pass 2a: Move non-intercept Patrol loop advancers before intercept/rendezvous waves.
    for &fid in &patrol_loop_advancers {
        if moved_fleets.contains(&fid) || active_intercept_target(universe, fid).is_some() {
            continue;
        }
        move_single_fleet(
            universe,
            fid,
            true,
            false,
            &mut moved_fleets,
            &mut no_repair_fleets,
            &mut used_warps,
            &mut mine_rng,
            &mut wh_jump_rng,
        );
    }

    // Pass 2b: Move intercept/rendezvous fleets in topological target-before-chaser waves
    // so a lower FleetId chaser rendezvousing with a higher FleetId interceptor tracks its post-move position.
    let mut pending: BTreeSet<FleetId> = fids
        .iter()
        .copied()
        .filter(|&fid| {
            !moved_fleets.contains(&fid) && active_intercept_target(universe, fid).is_some()
        })
        .collect();
    while !pending.is_empty() {
        let mut ready: Vec<FleetId> = pending
            .iter()
            .copied()
            .filter(|&fid| {
                active_intercept_target(universe, fid).is_none_or(|tid| !pending.contains(&tid))
            })
            .collect();
        if ready.is_empty() {
            // Walk target pointers from an arbitrary pending fleet until entering a cycle,
            // then break the cycle on its lowest FleetId cycle member (never a non-cycle tail).
            let mut cur = *pending.iter().next().unwrap();
            let mut path: Vec<FleetId> = Vec::new();
            loop {
                if let Some(pos) = path.iter().position(|&id| id == cur) {
                    let breaker = *path[pos..].iter().min().unwrap();
                    ready.push(breaker);
                    break;
                }
                path.push(cur);
                cur = active_intercept_target(universe, cur)
                    .filter(|t| pending.contains(t))
                    .unwrap_or(cur);
            }
        }
        for fid in ready {
            pending.remove(&fid);
            if moved_fleets.contains(&fid) {
                continue;
            }
            let is_int = active_intercept_target(universe, fid).is_some();
            move_single_fleet(
                universe,
                fid,
                true,
                is_int,
                &mut moved_fleets,
                &mut no_repair_fleets,
                &mut used_warps,
                &mut mine_rng,
                &mut wh_jump_rng,
            );
        }
    }

    // Ramscoop & SuperFuelXport generation, radiating colonist mortality, Starbase 100% refuel, En-route Patrol scan.
    let mut patrol_intercepts: Vec<PatrolScramble> = Vec::new();
    let fids_after: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in fids_after {
        let Some(f_snap) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        let Some(emp_snap) = universe.empires.get(&f_snap.owner).cloned() else {
            continue;
        };
        let cap = fleet_fuel_capacity(&f_snap, &emp_snap);
        let used_w = used_warps.get(&fid).copied().unwrap_or(0);
        let mut rad_deaths = 0u32;

        // En-route / post-move Patrol scan for fleets that moved this turn and still have Patrol at wp[0]
        if moved_fleets.contains(&fid) {
            if let Some(Waypoint {
                x,
                y,
                task: WaypointTask::Patrol { radius, warp },
                ..
            }) = f_snap.waypoints.first()
            {
                if let Some(sc) = find_patrol_scramble(
                    universe,
                    &f_snap,
                    *radius,
                    *warp,
                    0.25,
                    Some((*x, *y)),
                    &mut vis_cache,
                )
                .or_else(|| {
                    find_patrol_scramble(
                        universe,
                        &f_snap,
                        *radius,
                        *warp,
                        0.25,
                        None,
                        &mut vis_cache,
                    )
                }) {
                    patrol_intercepts.push(sc);
                }
            }
        }

        let at_refuel_starbase = universe.planets.iter().any(|p| {
            p.owner
                .is_some_and(|o| same_team(universe, f_snap.owner, o))
                && coord_key(p.x, p.y) == coord_key(f_snap.x, f_snap.y)
                && p.starbase.is_some_and(|sb_id| {
                    p.owner
                        .and_then(|o| universe.empires.get(&o))
                        .and_then(|sb_emp| sb_emp.designs.iter().find(|d| d.id == sb_id))
                        .is_some_and(|d| hull_spec(d.hull).dock_capacity != Some(0))
                })
        });

        if let Some(f) = universe.fleets.get_mut(&fid) {
            // Radiating ramscoop kills 50% of colonists carried aboard; otherwise IS grows freighter colonists at 50% rate; AR loses ~3%/yr in transit.
            let is_rad = fleet_has_radiating(f, &emp_snap);
            if is_rad && f.cargo_colonists > 0 {
                let killed = (f.cargo_colonists / 2).max(1);
                f.cargo_colonists -= killed;
                rad_deaths = killed;
            } else if emp_snap.race.prt == Prt::Is && f.cargo_colonists > 0 {
                let max_cargo = fleet_cargo_capacity(f, &emp_snap);
                let free_kt = max_cargo.saturating_sub(f.cargo_minerals.total());
                let max_cols = free_kt * 100;
                if max_cols > f.cargo_colonists {
                    let growth = ((f.cargo_colonists as f32 * emp_snap.race.growth_rate as f32)
                        / 200.0)
                        .round() as u32;
                    f.cargo_colonists = (f.cargo_colonists + growth).min(max_cols);
                }
            } else if emp_snap.race.prt == Prt::Ar && f.cargo_colonists > 0 {
                let deaths = ((f.cargo_colonists * 3 + 33) / 100).min(f.cargo_colonists);
                f.cargo_colonists -= deaths;
            }
            // Hull fuel generation + ramscoop fuel generation when <= free_warp.
            let mut gen = 0u32;
            for (&did, &cnt) in &f.ships {
                if cnt == 0 {
                    continue;
                }
                if let Some(d) = emp_snap.designs.iter().find(|x| x.id == did) {
                    let st = compute_design_stats_for_race(d, &emp_snap.tech, &emp_snap.race);
                    gen += st.fuel_gen_per_year * cnt;
                    if st.is_ramscoop && used_w < st.free_warp {
                        gen += 10 * (st.free_warp - used_w) as u32 * cnt * st.engine_count.max(1);
                    }
                }
            }
            f.fuel = (f.fuel + gen).min(cap);
            if at_refuel_starbase {
                f.fuel = cap;
            }
        }
        if rad_deaths > 0 {
            push_log(
                universe,
                f_snap.owner,
                TurnEvent::RadiationKilledColonists {
                    fleet_id: fid,
                    deaths: rad_deaths,
                },
            );
        }
    }

    apply_patrol_scrambles(universe, patrol_intercepts);

    (moved_fleets, no_repair_fleets)
}

fn coord_key(x: f32, y: f32) -> (i32, i32) {
    ((x * 2.0).round() as i32, (y * 2.0).round() as i32)
}

fn resolve_all_combats(
    universe: &mut UniverseState,
    no_repair_fleets: &mut BTreeSet<FleetId>,
) -> Vec<BattleReplay> {
    let empire_races: BTreeMap<EmpireId, RaceConfig> = universe
        .empires
        .iter()
        .map(|(&id, emp)| (id, emp.race.clone()))
        .collect();
    let mut locations: BTreeMap<(i32, i32), Vec<FleetId>> = BTreeMap::new();
    for (&fid, f) in &universe.fleets {
        if f.total_ships() > 0 {
            locations.entry(coord_key(f.x, f.y)).or_default().push(fid);
        }
    }

    let mut replays = Vec::new();
    for (idx, (&(_kx, _ky), fids)) in locations.iter().enumerate() {
        let mut involved_empires: BTreeSet<EmpireId> = BTreeSet::new();
        let mut involved_teams: BTreeSet<TeamId> = BTreeSet::new();
        let mut bx = 0.0f32;
        let mut by = 0.0f32;
        for &fid in fids {
            if let Some(f) = universe.fleets.get(&fid) {
                involved_empires.insert(f.owner);
                involved_teams.insert(team_of(universe, f.owner));
                bx = f.x;
                by = f.y;
            }
        }
        let orbit_planet = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == (_kx, _ky));
        if let Some(pi) = orbit_planet {
            if let Some(owner) = universe.planets[pi].owner {
                if universe.planets[pi].starbase.is_some() {
                    involved_empires.insert(owner);
                    involved_teams.insert(team_of(universe, owner));
                }
            }
        }
        if involved_teams.len() < 2 {
            continue;
        }

        let mut has_armed_mobile_fleet = false;
        let mut participants = Vec::new();
        for &fid in fids {
            if let Some(f) = universe.fleets.get(&fid) {
                if let Some(emp) = universe.empires.get(&f.owner) {
                    let ships: Vec<_> = f
                        .ships
                        .iter()
                        .filter(|(_, &cnt)| cnt > 0)
                        .filter_map(|(&did, &cnt)| {
                            emp.designs.iter().find(|d| d.id == did).map(|d| {
                                if compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
                                {
                                    has_armed_mobile_fleet = true;
                                }
                                (d.clone(), cnt)
                            })
                        })
                        .collect();
                    participants.push(BattleParticipant {
                        fleet_id: Some(fid),
                        planet_id: None,
                        empire_id: f.owner,
                        tech: emp.tech,
                        battle_plan: f.battle_plan,
                        ships,
                        armor_damage: f.armor_damage.clone(),
                    });
                }
            }
        }
        // Classic Stars! (ssg08.txt): an armed starbase participates once an armed mobile fleet starts combat,
        // but a starbase alone cannot ambush unarmed scouts/freighters.
        if !has_armed_mobile_fleet {
            continue;
        }
        no_repair_fleets.extend(fids.iter().copied());
        if let Some(pi) = orbit_planet {
            let p = &universe.planets[pi];
            if let (Some(owner), Some(sb_id)) = (p.owner, p.starbase) {
                if let Some(emp) = universe.empires.get(&owner) {
                    if let Some(sb_design) = emp.designs.iter().find(|d| d.id == sb_id) {
                        participants.push(BattleParticipant {
                            fleet_id: None,
                            planet_id: Some(p.id),
                            empire_id: owner,
                            tech: emp.tech,
                            battle_plan: crate::state::BattlePlan::default(),
                            ships: vec![(sb_design.clone(), 1)],
                            armor_damage: BTreeMap::new(),
                        });
                    }
                }
            }
        }

        let battle_seed = universe
            .seed
            .wrapping_add((universe.year as u64) * 1009 + idx as u64);
        let mut rng = ChaCha8Rng::seed_from_u64(battle_seed);
        let p_name = orbit_planet.map(|pi| universe.planets[pi].name.clone());
        let (replay, survivors) = combat::resolve_battle_with_teams(
            universe.year,
            bx,
            by,
            p_name.clone(),
            &participants,
            &empire_races,
            &universe.teams,
            &mut rng,
        );

        // Apply survivors and persistent armor damage back to fleets & starbases.
        for &fid in fids {
            if let Some(f) = universe.fleets.get_mut(&fid) {
                let mut new_ships = BTreeMap::new();
                for (&did, &cnt) in survivors.fleet_ships.get(&fid).unwrap_or(&BTreeMap::new()) {
                    if cnt > 0 {
                        new_ships.insert(did, cnt);
                    }
                }
                f.ships = new_ships;
                f.armor_damage = survivors
                    .fleet_armor_damage
                    .get(&fid)
                    .cloned()
                    .unwrap_or_default();
                if let Some(emp) = universe.empires.get(&f.owner) {
                    clamp_fleet_cargo_and_fuel(f, emp);
                }
            }
        }
        let destroyed_fids: BTreeSet<FleetId> = fids
            .iter()
            .copied()
            .filter(|fid| {
                universe
                    .fleets
                    .get(fid)
                    .is_some_and(|f| f.total_ships() == 0)
            })
            .collect();
        for &dfid in &destroyed_fids {
            retire_fleet(universe, dfid);
        }
        universe.fleets.retain(|_, f| f.total_ships() > 0);
        let aware_empires: BTreeSet<EmpireId> = universe
            .empires
            .keys()
            .copied()
            .filter(|&eid| {
                involved_empires.contains(&eid) || involved_teams.contains(&team_of(universe, eid))
            })
            .collect();
        clear_intercepts_for_destroyed_targets(universe, &aware_empires, &destroyed_fids);

        if let Some(pi) = orbit_planet {
            if universe.planets[pi].starbase.is_some()
                && !survivors
                    .surviving_starbases
                    .contains(&universe.planets[pi].id)
            {
                universe.planets[pi].starbase = None;
                if universe.planets[pi].is_orbital_colony {
                    let wiped_owner = universe.planets[pi].owner;
                    let wiped_pid = universe.planets[pi].id;
                    clear_unowned_planet(&mut universe.planets[pi]);
                    if let Some(wo) = wiped_owner {
                        push_log(
                            universe,
                            wo,
                            TurnEvent::OrbitalColonyCollapsed {
                                planet_id: wiped_pid,
                            },
                        );
                    }
                }
            }
            universe.planets[pi].surface = universe.planets[pi].surface.add(replay.salvage);
        } else if replay.salvage.total() > 0 {
            spawn_or_merge_salvage(universe, bx, by, replay.salvage);
        }

        let mut kills_by_stack: BTreeMap<u32, u32> = BTreeMap::new();
        let mut total_shots: u32 = 0;
        let stack_owner: BTreeMap<u32, EmpireId> = replay
            .initial_stacks
            .iter()
            .map(|s| (s.stack_id, s.empire_id))
            .collect();
        let mut disengaged_empires: BTreeSet<EmpireId> = BTreeSet::new();
        for ev in &replay.events {
            match ev {
                BattleEvent::FireBeam { target, kills, .. } => {
                    total_shots = total_shots.saturating_add(1);
                    if *kills > 0 {
                        *kills_by_stack.entry(*target).or_default() += *kills;
                    }
                }
                BattleEvent::FireTorpedo { target, kills, .. } => {
                    total_shots = total_shots.saturating_add(1);
                    if *kills > 0 {
                        *kills_by_stack.entry(*target).or_default() += *kills;
                    }
                }
                BattleEvent::Disengage { stack_id } => {
                    if let Some(&owner) = stack_owner.get(stack_id) {
                        disengaged_empires.insert(owner);
                    }
                }
                BattleEvent::RoundStart { .. }
                | BattleEvent::Move { .. }
                | BattleEvent::BattleEnd { .. } => {}
            }
        }
        let mut ships_lost: BTreeMap<EmpireId, u32> = BTreeMap::new();
        let mut kt_lost: BTreeMap<EmpireId, u32> = BTreeMap::new();
        for s in &replay.initial_stacks {
            let kills = kills_by_stack.get(&s.stack_id).copied().unwrap_or(0);
            if kills > 0 {
                let ship_mass = universe
                    .empires
                    .get(&s.empire_id)
                    .map(|e| compute_design_stats_for_race(&s.design, &e.tech, &e.race).mass)
                    .unwrap_or(0);
                *ships_lost.entry(s.empire_id).or_default() += kills;
                *kt_lost.entry(s.empire_id).or_default() += kills.saturating_mul(ship_mass);
            }
        }
        let battle_planet_id = orbit_planet.map(|pi| universe.planets[pi].id);
        let replay_index = replays.len();
        for &eid in &replay.participants {
            let my_ships = ships_lost.get(&eid).copied().unwrap_or(0);
            let my_kt = kt_lost.get(&eid).copied().unwrap_or(0);
            let enemy_ships: u32 = ships_lost
                .iter()
                .filter(|(&o, _)| is_hostile(universe, eid, o))
                .map(|(_, &c)| c)
                .sum();
            let enemy_kt: u32 = kt_lost
                .iter()
                .filter(|(&o, _)| is_hostile(universe, eid, o))
                .map(|(_, &m)| m)
                .sum();
            let summary = if total_shots == 0 && !disengaged_empires.is_empty() {
                let me_dis = disengaged_empires.contains(&eid);
                let enemy_dis = disengaged_empires
                    .iter()
                    .any(|&o| is_hostile(universe, eid, o));
                match (me_dis, enemy_dis) {
                    (true, true) => BattleSummaryKind::BothDisengaged,
                    (true, false) => BattleSummaryKind::SelfDisengaged,
                    (false, true) => BattleSummaryKind::EnemyDisengaged,
                    (false, false) => BattleSummaryKind::NoShots,
                }
            } else {
                BattleSummaryKind::Resolved {
                    winner_empire: replay.winner_empire,
                    my_ships_lost: my_ships,
                    my_kt_lost: my_kt,
                    enemy_ships_lost: enemy_ships,
                    enemy_kt_lost: enemy_kt,
                }
            };
            push_log(
                universe,
                eid,
                TurnEvent::BattleSummary {
                    planet_id: battle_planet_id,
                    x: bx,
                    y: by,
                    replay_index,
                    summary,
                },
            );
        }
        replays.push(replay);
    }

    replays
}

fn clear_intercepts_for_destroyed_targets(
    universe: &mut UniverseState,
    aware_empires: &BTreeSet<EmpireId>,
    destroyed_fids: &BTreeSet<FleetId>,
) {
    if aware_empires.is_empty() || destroyed_fids.is_empty() {
        return;
    }
    for f in universe.fleets.values_mut() {
        if !aware_empires.contains(&f.owner) {
            continue;
        }
        let mut cleared_first = false;
        for (idx, wp) in f.waypoints.iter_mut().enumerate() {
            if wp
                .target_fleet_id
                .is_some_and(|tid| destroyed_fids.contains(&tid))
            {
                wp.target_fleet_id = None;
                if idx == 0 {
                    cleared_first = true;
                }
            }
        }
        if cleared_first {
            let remove_stale_intercept = f.waypoints.first().is_some_and(|wp| {
                wp.task == WaypointTask::None
                    && (((f.x - wp.x).abs() <= 0.5 && (f.y - wp.y).abs() <= 0.5)
                        || f.waypoints
                            .get(1)
                            .is_some_and(|w| matches!(w.task, WaypointTask::Patrol { .. })))
            });
            if remove_stale_intercept {
                f.waypoints.remove(0);
            }
        }
    }
}

/// Refreshes stored intercept/rendezvous coordinates across all waypoints (`wp[0]` and queued `wp[1+]`)
/// whenever the target fleet is currently visible (or owned) by the plotting empire.
fn refresh_visible_intercept_coords(universe: &mut UniverseState, contact_year: u32) {
    let fleet_pos: BTreeMap<FleetId, (f32, f32)> = universe
        .fleets
        .iter()
        .filter(|(_, f)| f.total_ships() > 0)
        .map(|(&fid, f)| (fid, (f.x, f.y)))
        .collect();
    let mut vis_cache: BTreeMap<EmpireId, BTreeSet<FleetId>> = BTreeMap::new();
    let owners: Vec<EmpireId> = universe.empires.keys().copied().collect();
    for owner in owners {
        vis_cache.insert(
            owner,
            visible_fleet_ids_in_year(universe, owner, contact_year),
        );
    }
    for f in universe.fleets.values_mut() {
        let vis = vis_cache.get(&f.owner);
        for wp in &mut f.waypoints {
            let Some(tid) = wp.target_fleet_id else {
                continue;
            };
            if vis.is_some_and(|set| set.contains(&tid)) {
                if let Some(&(tx, ty)) = fleet_pos.get(&tid) {
                    wp.x = tx;
                    wp.y = ty;
                }
            }
        }
    }
}

fn advance_or_rotate_waypoint(f: &mut Fleet) {
    if f.waypoints.is_empty() {
        return;
    }
    let done = f.waypoints.remove(0);
    if f.repeat_orders {
        f.waypoints.push(done);
    }
}

fn clear_unowned_planet(p: &mut Planet) {
    p.owner = None;
    p.population = 0;
    p.starbase = None;
    p.defenses = 0;
    p.has_scanner = false;
    p.is_orbital_colony = false;
    p.route_target = None;
    p.packet_dest = None;
    p.packet_warp = 0;
    p.queue.clear();
}

fn scrap_fleet_at_opt_planet(
    universe: &mut UniverseState,
    fid: FleetId,
    target_planet_idx: Option<usize>,
    scrap_bonus_res: &mut BTreeMap<PlanetId, u32>,
) -> bool {
    let Some(f) = universe.fleets.get(&fid).cloned() else {
        return false;
    };
    let (hull_minerals, hull_resources, has_ur) = universe
        .empires
        .get(&f.owner)
        .map(|emp| {
            let (mins, res) = f
                .ships
                .iter()
                .filter(|(_, &cnt)| cnt > 0)
                .filter_map(|(did, &cnt)| {
                    emp.designs.iter().find(|d| d.id == *did).map(|d| {
                        let c = compute_design_stats_for_race(d, &emp.tech, &emp.race).cost;
                        (c.minerals.mul_scalar(cnt), c.resources * cnt)
                    })
                })
                .fold((Minerals::zero(), 0u32), |(am, ar), (m, r)| {
                    (am.add(m), ar + r)
                });
            (mins, res, emp.race.has_lrt(Lrt::Ur))
        })
        .unwrap_or((Minerals::zero(), 0, false));
    let at_own_planet = target_planet_idx.filter(|&pi| universe.planets[pi].owner == Some(f.owner));
    let has_own_starbase = at_own_planet.is_some_and(|pi| universe.planets[pi].starbase.is_some());
    let (rec_pct, res_pct) = if has_ur {
        if has_own_starbase {
            (90u32, 70u32)
        } else {
            (45u32, 0u32)
        }
    } else if has_own_starbase {
        (75u32, 0u32)
    } else {
        (33u32, 0u32)
    };
    let recycled = Minerals::new(
        (hull_minerals.ironium * rec_pct) / 100,
        (hull_minerals.boranium * rec_pct) / 100,
        (hull_minerals.germanium * rec_pct) / 100,
    )
    .add(f.cargo_minerals);
    let rec_res = (hull_resources * res_pct) / 100;
    retire_fleet(universe, fid);
    universe.fleets.remove(&fid);

    if let Some(pi) = at_own_planet {
        let p = &mut universe.planets[pi];
        p.surface = p.surface.add(recycled);
        if rec_res > 0 {
            *scrap_bonus_res.entry(p.id).or_insert(0) += rec_res;
        }
        let pid = p.id;
        push_log(
            universe,
            f.owner,
            TurnEvent::FleetScrappedAtPlanet {
                fleet_id: fid,
                planet_id: pid,
                recycled,
                bonus_resources: rec_res,
            },
        );
    } else if let Some(pi) = target_planet_idx {
        let p = &mut universe.planets[pi];
        p.surface = p.surface.add(recycled);
        let pid = p.id;
        push_log(
            universe,
            f.owner,
            TurnEvent::FleetScrappedAtPlanet {
                fleet_id: fid,
                planet_id: pid,
                recycled,
                bonus_resources: 0,
            },
        );
    } else {
        spawn_or_merge_salvage(universe, f.x, f.y, recycled);
        push_log(
            universe,
            f.owner,
            TurnEvent::FleetScrappedInSpace {
                fleet_id: fid,
                x: f.x,
                y: f.y,
                salvaged: recycled,
            },
        );
    }
    true
}

fn execute_transport_order(
    universe: &mut UniverseState,
    fid: FleetId,
    pi: usize,
    order: TransportOrder,
) -> bool {
    let Some(f_snap) = universe.fleets.get(&fid).cloned() else {
        return false;
    };
    let Some(emp) = universe.empires.get(&f_snap.owner).cloned() else {
        return false;
    };
    let p_owner = universe.planets[pi].owner;
    let is_own = p_owner == Some(f_snap.owner);
    let is_unowned = p_owner.is_none();
    let is_teammate =
        p_owner.is_some_and(|o| o != f_snap.owner && same_team(universe, f_snap.owner, o));
    let is_hostile_planet = p_owner.is_some_and(|o| is_hostile(universe, f_snap.owner, o));
    let has_sb = (is_own || is_teammate) && universe.planets[pi].starbase.is_some();

    let cargo_cap = fleet_cargo_capacity(&f_snap, &emp);
    let fuel_cap = fleet_fuel_capacity(&f_snap, &emp);

    let mut f_mins = f_snap.cargo_minerals;
    let mut f_cols = f_snap.cargo_colonists;
    let mut f_fuel = f_snap.fuel;
    let mut enemy_drop_cols = 0u32;
    let mut starbase_blocked_invasion = false;
    let mut ally_blocked_colonists = false;
    let orbit_guarded = is_hostile_planet && has_armed_enemy_orbiters(universe, pi, f_snap.owner);
    let mut orbiter_blocked_invasion = false;

    // Pass 1: Unloads execute first to free cargo capacity for loads!
    {
        let p = &mut universe.planets[pi];
        let unload_amt = |action: CargoAction, f_val: u32, p_val: u32, unit_scale: u32| -> u32 {
            let scaled_n = |n: u32| n.saturating_mul(unit_scale);
            match action {
                CargoAction::UnloadAll => f_val,
                CargoAction::UnloadAmount(n) => scaled_n(n).min(f_val),
                CargoAction::SetAmountTo(n) => f_val.saturating_sub(scaled_n(n)),
                CargoAction::SetWaypointTo(n) if is_own || is_teammate || is_unowned => {
                    scaled_n(n).saturating_sub(p_val).min(f_val)
                }
                _ => 0,
            }
        };

        // Mineral unloads are always allowed onto any planet (own, teammate, enemy, unowned).
        let di = unload_amt(order.ironium, f_mins.ironium, p.surface.ironium, 1);
        f_mins.ironium -= di;
        p.surface.ironium += di;

        let db = unload_amt(order.boranium, f_mins.boranium, p.surface.boranium, 1);
        f_mins.boranium -= db;
        p.surface.boranium += db;

        let dg = unload_amt(order.germanium, f_mins.germanium, p.surface.germanium, 1);
        f_mins.germanium -= dg;
        p.surface.germanium += dg;

        if is_own {
            let dc = unload_amt(order.colonists, f_cols, p.population, 1);
            f_cols -= dc;
            p.population += dc;
        } else if is_teammate {
            let want_drop = match order.colonists {
                CargoAction::UnloadAll => f_cols,
                CargoAction::UnloadAmount(n) => n.min(f_cols),
                CargoAction::SetAmountTo(n) => f_cols.saturating_sub(n),
                _ => 0,
            };
            if want_drop > 0 {
                ally_blocked_colonists = true;
            }
        } else if is_hostile_planet {
            let want_drop = match order.colonists {
                CargoAction::UnloadAll => f_cols,
                CargoAction::UnloadAmount(n) => n.min(f_cols),
                CargoAction::SetAmountTo(n) => f_cols.saturating_sub(n),
                _ => 0,
            };
            if want_drop > 0 {
                if emp.race.prt == Prt::Ar {
                    f_cols -= want_drop;
                    if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                        f_mut.cargo_colonists = f_cols;
                    }
                    let pid = universe.planets[pi].id;
                    push_log(
                        universe,
                        f_snap.owner,
                        TurnEvent::ArSurfaceTroopsPerished {
                            fleet_id: Some(fid),
                            planet_id: pid,
                            troops: want_drop,
                        },
                    );
                } else if p.starbase.is_some() {
                    starbase_blocked_invasion = true;
                } else if orbit_guarded {
                    orbiter_blocked_invasion = true;
                } else {
                    f_cols -= want_drop;
                    enemy_drop_cols = want_drop;
                }
            }
        }
    }

    if ally_blocked_colonists {
        let pid = universe.planets[pi].id;
        push_log(
            universe,
            f_snap.owner,
            TurnEvent::TeammateColonistDropBlocked {
                fleet_id: fid,
                planet_id: pid,
                kept_colonists: None,
            },
        );
    }

    if enemy_drop_cols > 0 {
        if let Some(f_mut) = universe.fleets.get_mut(&fid) {
            f_mut.cargo_colonists = f_cols;
        }
        resolve_ground_invasion(universe, f_snap.owner, pi, enemy_drop_cols);
    } else if starbase_blocked_invasion {
        let pid = universe.planets[pi].id;
        push_log(
            universe,
            f_snap.owner,
            TurnEvent::InvasionBlocked {
                fleet_id: fid,
                planet_id: pid,
                by_starbase: true,
            },
        );
    } else if orbiter_blocked_invasion {
        let pid = universe.planets[pi].id;
        push_log(
            universe,
            f_snap.owner,
            TurnEvent::InvasionBlocked {
                fleet_id: fid,
                planet_id: pid,
                by_starbase: false,
            },
        );
    }

    let mut held = false;
    let wants_load = |a: CargoAction| {
        matches!(
            a,
            CargoAction::LoadAll
                | CargoAction::LoadAmount(_)
                | CargoAction::SetAmountTo(_)
                | CargoAction::SetWaypointTo(_)
                | CargoAction::FillPct(_)
                | CargoAction::WaitForPct(_)
                | CargoAction::LoadDunnage
        )
    };
    if !is_own && !is_unowned {
        if wants_load(order.ironium)
            || wants_load(order.boranium)
            || wants_load(order.germanium)
            || wants_load(order.colonists)
        {
            let pid = universe.planets[pi].id;
            push_log(
                universe,
                f_snap.owner,
                TurnEvent::ForeignCargoLoadBlocked {
                    fleet_id: fid,
                    planet_id: pid,
                },
            );
        }
    } else {
        let mut used_kt = f_mins.total() + f_cols.div_ceil(100);
        let mut free_kt = cargo_cap.saturating_sub(used_kt);
        let p = &mut universe.planets[pi];

        // Pass 2: Explicit loads + Fill/Wait%
        let load_min = |action: CargoAction,
                        f_val: u32,
                        p_val: &mut u32,
                        free_kt: &mut u32,
                        held: &mut bool|
         -> u32 {
            let max_room = *free_kt;
            let req = match action {
                CargoAction::LoadAll => *p_val,
                CargoAction::LoadAmount(n) => n,
                CargoAction::SetAmountTo(n) => n.saturating_sub(f_val),
                CargoAction::SetWaypointTo(n) => p_val.saturating_sub(n),
                CargoAction::FillPct(pct) => {
                    let target = (cargo_cap * (pct.min(100) as u32)) / 100;
                    target.saturating_sub(f_val)
                }
                CargoAction::WaitForPct(pct) => {
                    let target = (cargo_cap * (pct.min(100) as u32)) / 100;
                    target.saturating_sub(f_val)
                }
                _ => 0,
            };
            let take = req.min(*p_val).min(max_room);
            *p_val -= take;
            *free_kt -= take;
            let after = f_val + take;
            if let CargoAction::WaitForPct(pct) = action {
                let target = (cargo_cap * (pct.min(100) as u32)) / 100;
                if after < target {
                    *held = true;
                }
            }
            after
        };

        f_mins.ironium = load_min(
            order.ironium,
            f_mins.ironium,
            &mut p.surface.ironium,
            &mut free_kt,
            &mut held,
        );
        f_mins.boranium = load_min(
            order.boranium,
            f_mins.boranium,
            &mut p.surface.boranium,
            &mut free_kt,
            &mut held,
        );
        f_mins.germanium = load_min(
            order.germanium,
            f_mins.germanium,
            &mut p.surface.germanium,
            &mut free_kt,
            &mut held,
        );

        if is_own {
            let col_cap = cargo_cap * 100;
            let max_col_room = free_kt * 100;
            let avail_pop = p.population.saturating_sub(1_000);
            let col_req = match order.colonists {
                CargoAction::LoadAll => avail_pop,
                CargoAction::LoadAmount(n) => n,
                CargoAction::SetAmountTo(n) => n.saturating_sub(f_cols),
                CargoAction::SetWaypointTo(n) => p.population.saturating_sub(n.max(1_000)),
                CargoAction::FillPct(pct) | CargoAction::WaitForPct(pct) => {
                    let target = (col_cap * (pct.min(100) as u32)) / 100;
                    target.saturating_sub(f_cols)
                }
                _ => 0,
            };
            let take_col = col_req.min(avail_pop).min(max_col_room);
            p.population -= take_col;
            f_cols += take_col;
            used_kt = f_mins.total() + f_cols.div_ceil(100);
            free_kt = cargo_cap.saturating_sub(used_kt);
            if let CargoAction::WaitForPct(pct) = order.colonists {
                let target = (col_cap * (pct.min(100) as u32)) / 100;
                if f_cols < target {
                    held = true;
                }
            }
        }

        // Pass 3: LoadDunnage executes last into any remaining free cargo hold
        if order.ironium == CargoAction::LoadDunnage && free_kt > 0 {
            let take = p.surface.ironium.min(free_kt);
            p.surface.ironium -= take;
            f_mins.ironium += take;
            free_kt -= take;
        }
        if order.boranium == CargoAction::LoadDunnage && free_kt > 0 {
            let take = p.surface.boranium.min(free_kt);
            p.surface.boranium -= take;
            f_mins.boranium += take;
            free_kt -= take;
        }
        if order.germanium == CargoAction::LoadDunnage && free_kt > 0 {
            let take = p.surface.germanium.min(free_kt);
            p.surface.germanium -= take;
            f_mins.germanium += take;
            free_kt -= take;
        }
        if is_own && order.colonists == CargoAction::LoadDunnage && free_kt > 0 {
            let avail_p = p.population.saturating_sub(1_000);
            let take = avail_p.min(free_kt * 100);
            p.population -= take;
            f_cols += take;
        }
        if is_unowned && wants_load(order.colonists) {
            let pid = universe.planets[pi].id;
            push_log(
                universe,
                f_snap.owner,
                TurnEvent::UninhabitedColonistLoadBlocked {
                    fleet_id: fid,
                    planet_id: pid,
                },
            );
        }
    }

    // Apply cargo update before computing LoadOptimal fuel (uses updated cargo mass!).
    if let Some(f_mut) = universe.fleets.get_mut(&fid) {
        f_mut.cargo_minerals = f_mins;
        f_mut.cargo_colonists = f_cols;
    }

    // Pass 4: Fuel channel (Starbases supply fuel cleanly)
    if has_sb {
        if let Some(f_after) = universe.fleets.get(&fid).cloned() {
            let next_wp = f_after
                .waypoints
                .get(1)
                .or_else(|| f_after.waypoints.first());
            match order.fuel {
                CargoAction::LoadOptimal => {
                    if let Some(nwp) = next_wp {
                        let d = ((nwp.x - f_after.x).powi(2) + (nwp.y - f_after.y).powi(2)).sqrt();
                        f_fuel = fleet_leg_fuel(&f_after, &emp, nwp.warp, d).min(fuel_cap);
                    }
                }
                CargoAction::LoadAll => f_fuel = fuel_cap,
                CargoAction::LoadAmount(n) => f_fuel = (f_fuel + n).min(fuel_cap),
                CargoAction::SetAmountTo(n) => f_fuel = n.min(fuel_cap),
                CargoAction::FillPct(pct) | CargoAction::WaitForPct(pct) => {
                    let target = (fuel_cap * (pct.min(100) as u32)) / 100;
                    f_fuel = f_fuel.max(target).min(fuel_cap);
                    if let CargoAction::WaitForPct(_) = order.fuel {
                        if f_fuel < target {
                            held = true;
                        }
                    }
                }
                CargoAction::UnloadAll => f_fuel = 0,
                CargoAction::UnloadAmount(n) => f_fuel = f_fuel.saturating_sub(n),
                _ => {}
            }
            if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                f_mut.fuel = f_fuel;
            }
        }
    }

    held
}

fn clear_first_waypoint_task(universe: &mut UniverseState, fid: FleetId) {
    if let Some(f_mut) = universe.fleets.get_mut(&fid) {
        if let Some(wp) = f_mut.waypoints.first_mut() {
            wp.task = WaypointTask::None;
        }
    }
}

fn find_colocated_salvage_id(
    universe: &UniverseState,
    x: f32,
    y: f32,
) -> Option<crate::state::SalvageId> {
    let key = coord_key(x, y);
    universe
        .salvage
        .iter()
        .find(|(_, s)| s.minerals.total() > 0 && coord_key(s.x, s.y) == key)
        .map(|(&id, _)| id)
}

fn execute_salvage_transport_order(
    universe: &mut UniverseState,
    fid: FleetId,
    sid: crate::state::SalvageId,
    order: TransportOrder,
) -> Minerals {
    let Some(f_snap) = universe.fleets.get(&fid).cloned() else {
        return Minerals::zero();
    };
    let Some(emp) = universe.empires.get(&f_snap.owner).cloned() else {
        return Minerals::zero();
    };
    let Some(s_snap) = universe.salvage.get(&sid).cloned() else {
        return Minerals::zero();
    };
    let cap = fleet_cargo_capacity(&f_snap, &emp);
    let mut f_mins = f_snap.cargo_minerals;
    let mut s_mins = s_snap.minerals;
    let orig_f = f_mins;
    let col_kt = f_snap.cargo_colonists.div_ceil(100);

    let actions = [
        (order.ironium, 0u8),
        (order.boranium, 1u8),
        (order.germanium, 2u8),
    ];
    let ch_get = |m: &Minerals, idx: u8| match idx {
        0 => m.ironium,
        1 => m.boranium,
        _ => m.germanium,
    };
    let ch_set = |m: &mut Minerals, idx: u8, val: u32| match idx {
        0 => m.ironium = val,
        1 => m.boranium = val,
        _ => m.germanium = val,
    };

    for (act, idx) in actions {
        let cur = ch_get(&f_mins, idx);
        let drop = match act {
            CargoAction::UnloadAll => cur,
            CargoAction::UnloadAmount(n) => n.min(cur),
            CargoAction::SetAmountTo(n) if cur > n => cur - n,
            CargoAction::FillPct(pct) => {
                let target = (cap * (pct as u32).min(100)) / 100;
                cur.saturating_sub(target)
            }
            _ => 0,
        };
        if drop > 0 {
            ch_set(&mut f_mins, idx, cur - drop);
            let next_s = ch_get(&s_mins, idx).saturating_add(drop);
            ch_set(&mut s_mins, idx, next_s);
        }
    }

    let mut free_kt = cap.saturating_sub(f_mins.total() + col_kt);
    for (act, idx) in actions {
        if free_kt == 0 {
            break;
        }
        let cur = ch_get(&f_mins, idx);
        let avail = ch_get(&s_mins, idx);
        let want = match act {
            CargoAction::LoadAll | CargoAction::LoadDunnage => avail,
            CargoAction::LoadAmount(n) => n.min(avail),
            CargoAction::SetAmountTo(n) if n > cur => (n - cur).min(avail),
            CargoAction::FillPct(pct) => {
                let target = (cap * (pct as u32).min(100)) / 100;
                target.saturating_sub(cur).min(avail)
            }
            _ => 0,
        };
        let take = want.min(free_kt);
        if take > 0 {
            ch_set(&mut f_mins, idx, cur.saturating_add(take));
            ch_set(&mut s_mins, idx, avail - take);
            free_kt -= take;
        }
    }

    let loaded = Minerals::new(
        f_mins.ironium.saturating_sub(orig_f.ironium),
        f_mins.boranium.saturating_sub(orig_f.boranium),
        f_mins.germanium.saturating_sub(orig_f.germanium),
    );
    if let Some(f_mut) = universe.fleets.get_mut(&fid) {
        f_mut.cargo_minerals = f_mins;
    }
    if s_mins.total() == 0 {
        universe.salvage.remove(&sid);
    } else if let Some(s_mut) = universe.salvage.get_mut(&sid) {
        s_mut.minerals = s_mins;
    }
    loaded
}

fn run_transport_task_for_fleet(
    universe: &mut UniverseState,
    fid: FleetId,
    pi: Option<usize>,
    task: WaypointTask,
    scrap_bonus_res: Option<&mut BTreeMap<PlanetId, u32>>,
) {
    let Some(f) = universe.fleets.get(&fid).cloned() else {
        return;
    };
    match task {
        WaypointTask::Scrap => {
            if let Some(sb) = scrap_bonus_res {
                scrap_fleet_at_opt_planet(universe, fid, pi, sb);
            }
        }
        WaypointTask::LoadMinerals(mins) => {
            if let Some(pi) = pi {
                let pid = universe.planets[pi].id;
                if let Err(err) = apply_fleet_op(
                    universe,
                    f.owner,
                    &FleetOp::TransferCargo {
                        fleet_id: fid,
                        planet_id: pid,
                        ironium: mins.ironium.min(i32::MAX as u32) as i32,
                        boranium: mins.boranium.min(i32::MAX as u32) as i32,
                        germanium: mins.germanium.min(i32::MAX as u32) as i32,
                        colonists: 0,
                    },
                ) {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::CargoOrderFailed {
                            fleet_id: fid,
                            planet_id: Some(pid),
                            failure: map_cargo_err(&err),
                        },
                    );
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else if let Some(sid) = find_colocated_salvage_id(universe, f.x, f.y) {
                let before = f.cargo_minerals;
                let _ = apply_fleet_op(
                    universe,
                    f.owner,
                    &FleetOp::TransferSalvage {
                        fleet_id: fid,
                        salvage_id: sid,
                        ironium: mins.ironium.min(i32::MAX as u32) as i32,
                        boranium: mins.boranium.min(i32::MAX as u32) as i32,
                        germanium: mins.germanium.min(i32::MAX as u32) as i32,
                    },
                );
                if let Some(after) = universe.fleets.get(&fid).map(|fm| fm.cargo_minerals) {
                    let loaded = Minerals::new(
                        after.ironium.saturating_sub(before.ironium),
                        after.boranium.saturating_sub(before.boranium),
                        after.germanium.saturating_sub(before.germanium),
                    );
                    if loaded.total() > 0 {
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::SalvageLoaded {
                                fleet_id: fid,
                                x: f.x,
                                y: f.y,
                                minerals: loaded,
                            },
                        );
                    }
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else {
                push_log(
                    universe,
                    f.owner,
                    TurnEvent::CargoOrderFailed {
                        fleet_id: fid,
                        planet_id: None,
                        failure: CargoOrderFailure::NotInOrbit {
                            kind: CargoOrderKind::Load,
                        },
                    },
                );
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            }
        }
        WaypointTask::UnloadAll => {
            if let Some(pi) = pi {
                let pid = universe.planets[pi].id;
                let is_teammate = universe.planets[pi]
                    .owner
                    .is_some_and(|o| o != f.owner && same_team(universe, f.owner, o));
                let col_delta = if is_teammate {
                    if f.cargo_colonists > 0 {
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::TeammateColonistDropBlocked {
                                fleet_id: fid,
                                planet_id: pid,
                                kept_colonists: Some(f.cargo_colonists),
                            },
                        );
                    }
                    0
                } else {
                    -(f.cargo_colonists.min(i32::MAX as u32) as i32)
                };
                if let Err(err) = apply_fleet_op(
                    universe,
                    f.owner,
                    &FleetOp::TransferCargo {
                        fleet_id: fid,
                        planet_id: pid,
                        ironium: -(f.cargo_minerals.ironium.min(i32::MAX as u32) as i32),
                        boranium: -(f.cargo_minerals.boranium.min(i32::MAX as u32) as i32),
                        germanium: -(f.cargo_minerals.germanium.min(i32::MAX as u32) as i32),
                        colonists: col_delta,
                    },
                ) {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::CargoOrderFailed {
                            fleet_id: fid,
                            planet_id: Some(pid),
                            failure: map_cargo_err(&err),
                        },
                    );
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else if let Some(sid) = find_colocated_salvage_id(universe, f.x, f.y) {
                let _ = apply_fleet_op(
                    universe,
                    f.owner,
                    &FleetOp::TransferSalvage {
                        fleet_id: fid,
                        salvage_id: sid,
                        ironium: -(f.cargo_minerals.ironium.min(i32::MAX as u32) as i32),
                        boranium: -(f.cargo_minerals.boranium.min(i32::MAX as u32) as i32),
                        germanium: -(f.cargo_minerals.germanium.min(i32::MAX as u32) as i32),
                    },
                );
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else {
                push_log(
                    universe,
                    f.owner,
                    TurnEvent::CargoOrderFailed {
                        fleet_id: fid,
                        planet_id: None,
                        failure: CargoOrderFailure::NotInOrbit {
                            kind: CargoOrderKind::Unload,
                        },
                    },
                );
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            }
        }
        WaypointTask::CargoTransfer {
            ironium,
            boranium,
            germanium,
            colonists,
        } => {
            if let Some(pi) = pi {
                let pid = universe.planets[pi].id;
                if let Err(err) = apply_fleet_op(
                    universe,
                    f.owner,
                    &FleetOp::TransferCargo {
                        fleet_id: fid,
                        planet_id: pid,
                        ironium,
                        boranium,
                        germanium,
                        colonists,
                    },
                ) {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::CargoOrderFailed {
                            fleet_id: fid,
                            planet_id: Some(pid),
                            failure: map_cargo_err(&err),
                        },
                    );
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else if let Some(sid) = find_colocated_salvage_id(universe, f.x, f.y) {
                let before = f.cargo_minerals;
                let _ = apply_fleet_op(
                    universe,
                    f.owner,
                    &FleetOp::TransferSalvage {
                        fleet_id: fid,
                        salvage_id: sid,
                        ironium,
                        boranium,
                        germanium,
                    },
                );
                if let Some(after) = universe.fleets.get(&fid).map(|fm| fm.cargo_minerals) {
                    let loaded = Minerals::new(
                        after.ironium.saturating_sub(before.ironium),
                        after.boranium.saturating_sub(before.boranium),
                        after.germanium.saturating_sub(before.germanium),
                    );
                    if loaded.total() > 0 {
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::SalvageLoaded {
                                fleet_id: fid,
                                x: f.x,
                                y: f.y,
                                minerals: loaded,
                            },
                        );
                    }
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else {
                push_log(
                    universe,
                    f.owner,
                    TurnEvent::CargoOrderFailed {
                        fleet_id: fid,
                        planet_id: None,
                        failure: CargoOrderFailure::NotInOrbit {
                            kind: CargoOrderKind::Transfer,
                        },
                    },
                );
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            }
        }
        WaypointTask::Transport(order) => {
            if let Some(pi) = pi {
                let held = execute_transport_order(universe, fid, pi, order);
                if !held {
                    if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                        advance_or_rotate_waypoint(f_mut);
                    }
                }
            } else if let Some(sid) = find_colocated_salvage_id(universe, f.x, f.y) {
                let loaded = execute_salvage_transport_order(universe, fid, sid, order);
                if loaded.total() > 0 {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::SalvageLoaded {
                            fleet_id: fid,
                            x: f.x,
                            y: f.y,
                            minerals: loaded,
                        },
                    );
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            } else {
                push_log(
                    universe,
                    f.owner,
                    TurnEvent::CargoOrderFailed {
                        fleet_id: fid,
                        planet_id: None,
                        failure: CargoOrderFailure::NotInOrbit {
                            kind: CargoOrderKind::Transport,
                        },
                    },
                );
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    advance_or_rotate_waypoint(f_mut);
                }
            }
        }
        _ => {}
    }
}

fn is_pending_enemy_invasion(
    universe: &UniverseState,
    f: &Fleet,
    pi: Option<usize>,
    task: WaypointTask,
) -> bool {
    let is_enemy_orbit = pi.is_some_and(|p_idx| {
        universe.planets[p_idx]
            .owner
            .is_some_and(|o| is_hostile(universe, f.owner, o))
    });
    is_enemy_orbit
        && match task {
            WaypointTask::UnloadAll => f.cargo_colonists > 0,
            WaypointTask::CargoTransfer { colonists, .. } => colonists < 0 && f.cargo_colonists > 0,
            WaypointTask::Transport(order) => {
                f.cargo_colonists > 0
                    && matches!(
                        order.colonists,
                        CargoAction::UnloadAll
                            | CargoAction::UnloadAmount(_)
                            | CargoAction::SetAmountTo(_)
                    )
            }
            _ => false,
        }
}

fn resolve_waypoint0_tasks(
    universe: &mut UniverseState,
    scrap_bonus_res: &mut BTreeMap<PlanetId, u32>,
) {
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        let Some(wp) = f.waypoints.first().cloned() else {
            continue;
        };
        if (f.x - wp.x).abs() > 0.5 || (f.y - wp.y).abs() > 0.5 {
            continue;
        }
        if wp.target_fleet_id.is_some() && coord_key(f.x, f.y) != coord_key(wp.x, wp.y) {
            continue;
        }
        let pi = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == coord_key(f.x, f.y));
        match wp.task {
            WaypointTask::Scrap
            | WaypointTask::LoadMinerals(_)
            | WaypointTask::UnloadAll
            | WaypointTask::CargoTransfer { .. }
            | WaypointTask::Transport(_) => {
                // Ground invasions must never resolve at WP0 before fleet movement, combat & bombardment!
                if !is_pending_enemy_invasion(universe, &f, pi, wp.task) {
                    run_transport_task_for_fleet(universe, fid, pi, wp.task, Some(scrap_bonus_res));
                }
            }
            _ => {}
        }
    }
}

const MINE_YEARS_DECAY_CONST: u32 = 12_500;

/// Extracts one mineral for a single turn and depletes underground concentration
/// by classic mine-years (`12,500 / conc` per -1%, independent of `mine_output`).
fn extract_and_deplete_mineral(
    conc: &mut u32,
    accum_mine_years: &mut u32,
    mine_years: u32,
    output_per_10: u32,
    is_homeworld: bool,
) -> u32 {
    let floor = if is_homeworld { 30 } else { 1 };
    let eff_conc = if is_homeworld { (*conc).max(30) } else { *conc };
    if eff_conc == 0 || mine_years == 0 {
        return 0;
    }
    let amt = ((mine_years as u64 * output_per_10 as u64 * eff_conc as u64) / 1000) as u32;
    if *conc <= floor {
        *accum_mine_years = 0;
        return amt;
    }
    if amt > 0 {
        *accum_mine_years = accum_mine_years.saturating_add(mine_years);
        while *conc > floor {
            let threshold = (MINE_YEARS_DECAY_CONST / *conc).max(1);
            if *accum_mine_years < threshold {
                break;
            }
            *accum_mine_years -= threshold;
            *conc -= 1;
        }
        if *conc <= floor {
            *accum_mine_years = 0;
        }
    }
    amt
}

fn resolve_remote_mining(universe: &mut UniverseState, moved_fleets: &BTreeSet<FleetId>) {
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    let mut planet_miners: BTreeMap<usize, Vec<(FleetId, EmpireId, String, u32)>> = BTreeMap::new();

    for fid in fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        if f.total_ships() == 0 {
            continue;
        }
        let Some(wp) = f.waypoints.first().cloned() else {
            continue;
        };
        if wp.task != WaypointTask::RemoteMine {
            continue;
        }
        if (f.x - wp.x).abs() > 0.5 || (f.y - wp.y).abs() > 0.5 {
            continue;
        }
        if wp.target_fleet_id.is_some() && coord_key(f.x, f.y) != coord_key(wp.x, wp.y) {
            continue;
        }
        let Some(pi) = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == coord_key(f.x, f.y))
        else {
            push_log(
                universe,
                f.owner,
                TurnEvent::RemoteMineFailed {
                    fleet_id: fid,
                    planet_id: None,
                    reason: RemoteMineFailureReason::NotInOrbit,
                },
            );
            clear_first_waypoint_task(universe, fid);
            continue;
        };

        let Some(emp) = universe.empires.get(&f.owner) else {
            continue;
        };
        let is_ar = emp.race.prt == Prt::Ar;
        let allowed_planet = universe.planets[pi].owner.is_none()
            || (is_ar && universe.planets[pi].owner == Some(f.owner));
        if !allowed_planet {
            let pid = universe.planets[pi].id;
            push_log(
                universe,
                f.owner,
                TurnEvent::RemoteMineFailed {
                    fleet_id: fid,
                    planet_id: Some(pid),
                    reason: RemoteMineFailureReason::Colonized,
                },
            );
            clear_first_waypoint_task(universe, fid);
            continue;
        }

        let rate: u32 =
            f.ships
                .iter()
                .filter(|(_, &c)| c > 0)
                .filter_map(|(&did, &c)| {
                    emp.designs.iter().find(|d| d.id == did).map(|d| {
                        compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate * c
                    })
                })
                .sum();
        if rate == 0 {
            let pid = universe.planets[pi].id;
            push_log(
                universe,
                f.owner,
                TurnEvent::RemoteMineFailed {
                    fleet_id: fid,
                    planet_id: Some(pid),
                    reason: RemoteMineFailureReason::NoRoboMiners,
                },
            );
            clear_first_waypoint_task(universe, fid);
            continue;
        }

        if moved_fleets.contains(&fid) {
            let pid = universe.planets[pi].id;
            push_log(
                universe,
                f.owner,
                TurnEvent::RemoteMineArrived {
                    fleet_id: fid,
                    planet_id: pid,
                },
            );
            continue;
        }

        planet_miners
            .entry(pi)
            .or_default()
            .push((fid, f.owner, f.name, rate));
    }

    for (pi, miners) in planet_miners {
        let total_rate: u32 = miners.iter().map(|m| m.3).sum();
        if total_rate == 0 {
            continue;
        }
        let (ei, eb, eg, pid) = {
            let p = &mut universe.planets[pi];
            let is_hw = p.is_homeworld;
            let ei = extract_and_deplete_mineral(
                &mut p.concentrations.ironium,
                &mut p.mining_depletion_accum.ironium,
                total_rate,
                10,
                is_hw,
            );
            let eb = extract_and_deplete_mineral(
                &mut p.concentrations.boranium,
                &mut p.mining_depletion_accum.boranium,
                total_rate,
                10,
                is_hw,
            );
            let eg = extract_and_deplete_mineral(
                &mut p.concentrations.germanium,
                &mut p.mining_depletion_accum.germanium,
                total_rate,
                10,
                is_hw,
            );
            p.surface = p.surface.add(Minerals::new(ei, eb, eg));
            (ei, eb, eg, p.id)
        };

        let mut by_emp: BTreeMap<EmpireId, (Vec<FleetId>, u32)> = BTreeMap::new();
        for (fid, emp_id, _fname, rate) in miners {
            let entry = by_emp.entry(emp_id).or_default();
            entry.0.push(fid);
            entry.1 = entry.1.saturating_add(rate);
        }
        for (emp_id, (fids, emp_rate)) in by_emp {
            let (li, lb, lg) = if emp_rate == total_rate {
                (ei, eb, eg)
            } else {
                (
                    ((ei as u64 * emp_rate as u64) / total_rate as u64) as u32,
                    ((eb as u64 * emp_rate as u64) / total_rate as u64) as u32,
                    ((eg as u64 * emp_rate as u64) / total_rate as u64) as u32,
                )
            };
            push_log(
                universe,
                emp_id,
                TurnEvent::RemoteMined {
                    fleet_id: (fids.len() == 1).then_some(fids[0]),
                    fleet_count: fids.len() as u32,
                    planet_id: pid,
                    extracted: Minerals::new(li, lb, lg),
                },
            );
        }
    }
}

fn resolve_colonization_and_bombardment(
    universe: &mut UniverseState,
    scrap_bonus_res: &mut BTreeMap<PlanetId, u32>,
) {
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    let mut fleets_to_remove = Vec::new();

    for fid in fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        let Some(wp) = f.waypoints.first().cloned() else {
            continue;
        };
        if (f.x - wp.x).abs() > 0.5 || (f.y - wp.y).abs() > 0.5 {
            continue;
        }
        if wp.target_fleet_id.is_some() && coord_key(f.x, f.y) != coord_key(wp.x, wp.y) {
            continue;
        }
        let target_planet_idx = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == coord_key(f.x, f.y));

        if wp.task == WaypointTask::Scrap {
            scrap_fleet_at_opt_planet(universe, fid, target_planet_idx, scrap_bonus_res);
            continue;
        }

        let Some(pi) = target_planet_idx else {
            match wp.task {
                WaypointTask::Colonize => {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::ColonizeFailed {
                            fleet_id: fid,
                            planet_id: None,
                            reason: ColonizeFailureReason::NotInOrbit,
                        },
                    );
                    clear_first_waypoint_task(universe, fid);
                }
                WaypointTask::Bombard => {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::BombardFailed {
                            fleet_id: fid,
                            planet_id: None,
                            reason: BombardFailureReason::NotInOrbit,
                        },
                    );
                    clear_first_waypoint_task(universe, fid);
                }
                _ => {}
            }
            continue;
        };

        match wp.task {
            WaypointTask::Colonize => {
                if let Some(existing_owner) = universe.planets[pi].owner {
                    let pid = universe.planets[pi].id;
                    if existing_owner != f.owner {
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::ColonizeFailed {
                                fleet_id: fid,
                                planet_id: Some(pid),
                                reason: ColonizeFailureReason::OccupiedByEmpire(existing_owner),
                            },
                        );
                    } else {
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::ColonizeFailed {
                                fleet_id: fid,
                                planet_id: Some(pid),
                                reason: ColonizeFailureReason::AlreadyOwned,
                            },
                        );
                    }
                    clear_first_waypoint_task(universe, fid);
                } else {
                    let emp_snap = universe.empires.get(&f.owner).cloned();
                    let col_design: Option<(DesignId, Minerals, bool)> =
                        emp_snap.as_ref().and_then(|emp| {
                            f.ships.iter().find_map(|(&did, &cnt)| {
                                if cnt == 0 {
                                    return None;
                                }
                                emp.designs.iter().find(|d| d.id == did).and_then(|d| {
                                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                                    if st.can_colonize {
                                        let recycled = Minerals::new(
                                            (st.cost.minerals.ironium * 3) / 4,
                                            (st.cost.minerals.boranium * 3) / 4,
                                            (st.cost.minerals.germanium * 3) / 4,
                                        );
                                        Some((did, recycled, st.has_orbital_construction))
                                    } else {
                                        None
                                    }
                                })
                            })
                        });
                    if let Some((col_did, recycled, has_orb_mod)) = col_design {
                        if f.cargo_colonists < 100 {
                            let pid = universe.planets[pi].id;
                            push_log(
                                universe,
                                f.owner,
                                TurnEvent::ColonizeFailed {
                                    fleet_id: fid,
                                    planet_id: Some(pid),
                                    reason: ColonizeFailureReason::InsufficientColonists,
                                },
                            );
                            clear_first_waypoint_task(universe, fid);
                        } else if emp_snap
                            .as_ref()
                            .is_some_and(|e| e.race.prt == Prt::Ar && !has_orb_mod)
                        {
                            let pid = universe.planets[pi].id;
                            push_log(
                                universe,
                                f.owner,
                                TurnEvent::ColonizeFailed {
                                    fleet_id: fid,
                                    planet_id: Some(pid),
                                    reason: ColonizeFailureReason::ArRequiresOrbitalModule,
                                },
                            );
                            clear_first_waypoint_task(universe, fid);
                        } else {
                            let colonists = f.cargo_colonists;
                            let cargo_mins = f.cargo_minerals;
                            let mut remove_fleet = false;
                            if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                                if let Some(c) = f_mut.ships.get_mut(&col_did) {
                                    *c = c.saturating_sub(1);
                                    if *c == 0 {
                                        f_mut.ships.remove(&col_did);
                                    }
                                }
                                f_mut.cargo_colonists = 0;
                                f_mut.cargo_minerals = Minerals::zero();
                                if !f_mut.waypoints.is_empty() {
                                    f_mut.waypoints.remove(0);
                                }
                                if f_mut.total_ships() == 0 {
                                    remove_fleet = true;
                                }
                            }
                            if remove_fleet {
                                fleets_to_remove.push(fid);
                            }
                            let is_ar = emp_snap.as_ref().is_some_and(|e| e.race.prt == Prt::Ar);
                            let is_ca = emp_snap.as_ref().is_some_and(|e| e.race.prt == Prt::Ca);
                            let starter_sb = if is_ar {
                                let existing_fort = emp_snap.as_ref().and_then(|e| {
                                    e.designs
                                        .iter()
                                        .find(|d| {
                                            d.hull == HullId::OrbitalFort && d.slots.is_empty()
                                        })
                                        .map(|d| d.id)
                                });
                                if let Some(did) = existing_fort {
                                    Some(did)
                                } else if let Some(emp_mut) = universe.empires.get_mut(&f.owner) {
                                    let did = universe.next_design_id;
                                    universe.next_design_id =
                                        universe.next_design_id.saturating_add(1);
                                    emp_mut.designs.push(crate::state::ShipDesign {
                                        id: did,
                                        name: "Starter Colony".to_string(),
                                        hull: HullId::OrbitalFort,
                                        slots: Vec::new(),
                                    });
                                    Some(did)
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            let p = &mut universe.planets[pi];
                            p.owner = Some(f.owner);
                            p.population = colonists;
                            p.mines = 0;
                            p.factories = 0;
                            p.defenses = 0;
                            p.has_scanner = false;
                            p.route_target = None;
                            p.packet_dest = None;
                            p.packet_warp = 0;
                            p.is_orbital_colony = is_ar;
                            p.starbase = starter_sb;
                            p.queue.clear();
                            p.surface = p.surface.add(cargo_mins).add(recycled);
                            if is_ca {
                                if let Some(emp) = emp_snap.as_ref() {
                                    p.env = best_terraformed_env(
                                        p.env,
                                        p.original_env,
                                        &emp.tech,
                                        &emp.race,
                                    );
                                }
                            }
                            let pid = p.id;
                            push_log(
                                universe,
                                f.owner,
                                TurnEvent::Colonized {
                                    planet_id: pid,
                                    is_orbital: is_ar,
                                    colonists,
                                    recycled,
                                },
                            );
                        }
                    } else {
                        let pid = universe.planets[pi].id;
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::ColonizeFailed {
                                fleet_id: fid,
                                planet_id: Some(pid),
                                reason: ColonizeFailureReason::NoColonyShip,
                            },
                        );
                        clear_first_waypoint_task(universe, fid);
                    }
                }
            }
            WaypointTask::Bombard => {
                if let Some(def_owner) = universe.planets[pi].owner {
                    if same_team(universe, def_owner, f.owner) {
                        let pid = universe.planets[pi].id;
                        let reason = if def_owner == f.owner {
                            BombardFailureReason::OwnPlanet
                        } else {
                            BombardFailureReason::TeammatePlanet
                        };
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::BombardFailed {
                                fleet_id: fid,
                                planet_id: Some(pid),
                                reason,
                            },
                        );
                        clear_first_waypoint_task(universe, fid);
                    } else if universe.planets[pi].starbase.is_some() {
                        let pid = universe.planets[pi].id;
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::BombardFailed {
                                fleet_id: fid,
                                planet_id: Some(pid),
                                reason: BombardFailureReason::StarbaseBlocks,
                            },
                        );
                    } else if universe.planets[pi].is_orbital_colony {
                        let pid = universe.planets[pi].id;
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::BombardFailed {
                                fleet_id: fid,
                                planet_id: Some(pid),
                                reason: BombardFailureReason::OrbitalColonyImmune,
                            },
                        );
                        clear_first_waypoint_task(universe, fid);
                    } else {
                        let (conv_pop, conv_inst, smart_pop, retro_steps) = universe
                            .empires
                            .get(&f.owner)
                            .map(|emp| {
                                f.ships
                                    .iter()
                                    .fold((0u32, 0u32, 0u32, 0u32), |acc, (did, &cnt)| {
                                        if cnt == 0 {
                                            return acc;
                                        }
                                        emp.designs
                                            .iter()
                                            .find(|d| d.id == *did)
                                            .map(|d| {
                                                let st = compute_design_stats_for_race(
                                                    d, &emp.tech, &emp.race,
                                                );
                                                (
                                                    acc.0 + st.bomb_power * cnt,
                                                    acc.1 + st.bomb_installations * cnt,
                                                    acc.2 + st.bomb_smart_pop * cnt,
                                                    acc.3 + st.bomb_retro * cnt,
                                                )
                                            })
                                            .unwrap_or(acc)
                                    })
                            })
                            .unwrap_or((0, 0, 0, 0));

                        if conv_pop > 0 || conv_inst > 0 || smart_pop > 0 || retro_steps > 0 {
                            let def_emp_opt = universe.empires.get(&def_owner).cloned();
                            let cov = def_emp_opt
                                .as_ref()
                                .map(|de| {
                                    defense_coverage_for_race(
                                        universe.planets[pi].defenses,
                                        &de.tech,
                                        &de.race,
                                    )
                                })
                                .unwrap_or(0.0);
                            let p = &mut universe.planets[pi];
                            let conv_eff = (1.0 - cov).max(0.10);
                            let smart_eff = (1.0 - cov * 0.5).max(0.25);
                            let pop_loss = ((conv_pop as f32 * 25.0 * conv_eff)
                                + (smart_pop as f32 * 25.0 * smart_eff))
                                .round() as u32;
                            let actual_pop_loss = pop_loss.min(p.population);
                            let mines_lost = ((conv_inst as f32 / 40.0) * conv_eff).floor() as u32;
                            let fac_lost = ((conv_inst as f32 / 50.0) * conv_eff).floor() as u32;
                            let def_lost = ((conv_inst as f32 / 80.0) * conv_eff).floor() as u32;

                            p.population -= actual_pop_loss;
                            p.mines = p.mines.saturating_sub(mines_lost);
                            p.factories = p.factories.saturating_sub(fac_lost);
                            p.defenses = p.defenses.saturating_sub(def_lost);
                            if retro_steps > 0 {
                                let step = retro_steps.min(100) as i16;
                                for axis in 0..3 {
                                    let cur = p.env.get(axis);
                                    let orig = p.original_env.get(axis);
                                    if cur > orig {
                                        p.env.set(axis, (cur - step).max(orig));
                                    } else if cur < orig {
                                        p.env.set(axis, (cur + step).min(orig));
                                    }
                                }
                            }
                            let pid = p.id;
                            if p.population == 0 {
                                clear_unowned_planet(p);
                                if def_emp_opt
                                    .as_ref()
                                    .is_some_and(|de| de.race.prt == Prt::Ca)
                                {
                                    p.env = p.original_env;
                                }
                            }
                            push_log(
                                universe,
                                f.owner,
                                TurnEvent::BombardedEnemy {
                                    planet_id: pid,
                                    pop_lost: actual_pop_loss,
                                    mines_lost,
                                    factories_lost: fac_lost,
                                    defenses_lost: def_lost,
                                    defense_cov_pct: (cov * 100.0).round() as u8,
                                },
                            );
                            push_log(
                                universe,
                                def_owner,
                                TurnEvent::PlanetBombarded {
                                    planet_id: pid,
                                    pop_lost: actual_pop_loss,
                                    mines_lost,
                                    factories_lost: fac_lost,
                                    defenses_lost: def_lost,
                                },
                            );
                        } else {
                            let pid = universe.planets[pi].id;
                            push_log(
                                universe,
                                f.owner,
                                TurnEvent::BombardFailed {
                                    fleet_id: fid,
                                    planet_id: Some(pid),
                                    reason: BombardFailureReason::NoBombs,
                                },
                            );
                            clear_first_waypoint_task(universe, fid);
                        }
                    }
                } else {
                    let pid = universe.planets[pi].id;
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::BombardFailed {
                            fleet_id: fid,
                            planet_id: Some(pid),
                            reason: BombardFailureReason::Uninhabited,
                        },
                    );
                    clear_first_waypoint_task(universe, fid);
                }
            }
            WaypointTask::RemoteMine => {
                // Handled prior to colonization/bombardment in resolve_remote_mining.
            }
            WaypointTask::StealCargo => {
                let Some(emp) = universe.empires.get(&f.owner).cloned() else {
                    continue;
                };
                let (can_fleet_steal, can_planet_steal) = f
                    .ships
                    .iter()
                    .filter(|(_, &c)| c > 0)
                    .fold((false, false), |acc, (&did, _)| {
                        emp.designs
                            .iter()
                            .find(|d| d.id == did)
                            .map(|d| {
                                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                                (acc.0 || st.steal_cargo, acc.1 || st.steal_planet)
                            })
                            .unwrap_or(acc)
                    });
                if !can_fleet_steal {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::StealCargoMissingScanner { fleet_id: fid },
                    );
                    clear_first_waypoint_task(universe, fid);
                } else {
                    let cap = fleet_cargo_capacity(&f, &emp);
                    let mut free = cap.saturating_sub(fleet_used_cargo(&f));
                    let mut stolen = Minerals::zero();
                    let mut victims: BTreeSet<EmpireId> = BTreeSet::new();
                    let fk = coord_key(f.x, f.y);
                    let enemy_fids: Vec<FleetId> = universe
                        .fleets
                        .values()
                        .filter(|ef| {
                            is_hostile(universe, ef.owner, f.owner)
                                && ef.total_ships() > 0
                                && coord_key(ef.x, ef.y) == fk
                                && ef.cargo_minerals.total() > 0
                        })
                        .map(|ef| ef.id)
                        .collect();
                    for efid in enemy_fids {
                        if free == 0 {
                            break;
                        }
                        if let Some(ef) = universe.fleets.get_mut(&efid) {
                            let ti = ef.cargo_minerals.ironium.min(free);
                            ef.cargo_minerals.ironium -= ti;
                            free -= ti;
                            let tb = ef.cargo_minerals.boranium.min(free);
                            ef.cargo_minerals.boranium -= tb;
                            free -= tb;
                            let tg = ef.cargo_minerals.germanium.min(free);
                            ef.cargo_minerals.germanium -= tg;
                            free -= tg;
                            if ti + tb + tg > 0 {
                                stolen = stolen.add(Minerals::new(ti, tb, tg));
                                victims.insert(ef.owner);
                            }
                        }
                    }
                    if can_planet_steal && free > 0 {
                        let f_owner = f.owner;
                        let p_owner_opt = universe.planets[pi].owner;
                        if let Some(po) = p_owner_opt {
                            if is_hostile(universe, po, f_owner) {
                                let p = &mut universe.planets[pi];
                                let ti = p.surface.ironium.min(free);
                                p.surface.ironium -= ti;
                                free -= ti;
                                let tb = p.surface.boranium.min(free);
                                p.surface.boranium -= tb;
                                free -= tb;
                                let tg = p.surface.germanium.min(free);
                                p.surface.germanium -= tg;
                                if ti + tb + tg > 0 {
                                    stolen = stolen.add(Minerals::new(ti, tb, tg));
                                    victims.insert(po);
                                }
                            }
                        }
                    }
                    if stolen.total() > 0 {
                        if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                            f_mut.cargo_minerals = f_mut.cargo_minerals.add(stolen);
                        }
                        let pid = universe.planets[pi].id;
                        push_log(
                            universe,
                            f.owner,
                            TurnEvent::StoleCargo {
                                fleet_id: fid,
                                planet_id: pid,
                                stolen,
                            },
                        );
                        for v in victims {
                            push_log(
                                universe,
                                v,
                                TurnEvent::StealthRaidersStoleCargo { planet_id: pid },
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    for fid in fleets_to_remove {
        retire_fleet(universe, fid);
        universe.fleets.remove(&fid);
    }

    // CA Orbital Adjuster: terraforms friendly/uninhabited worlds or deterraforms enemy worlds while stationary in orbit.
    let ca_fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in ca_fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        let is_stationary = f
            .waypoints
            .first()
            .is_none_or(|wp| coord_key(wp.x, wp.y) == coord_key(f.x, f.y));
        if !is_stationary {
            continue;
        }
        let Some(emp) = universe.empires.get(&f.owner).cloned() else {
            continue;
        };
        if emp.race.prt != Prt::Ca {
            continue;
        }
        let Some(pi) = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == coord_key(f.x, f.y))
        else {
            continue;
        };
        let adj_rate: u32 = f
            .ships
            .iter()
            .filter(|(_, &c)| c > 0)
            .filter_map(|(&did, &c)| {
                emp.designs.iter().find(|d| d.id == did).map(|d| {
                    compute_design_stats_for_race(d, &emp.tech, &emp.race).terraform_rate * c
                })
            })
            .sum();
        if adj_rate == 0 {
            continue;
        }
        let p_owner = universe.planets[pi].owner;
        if p_owner.is_none() || p_owner == Some(f.owner) {
            for _ in 0..adj_rate {
                let p = &mut universe.planets[pi];
                if let Some((axis, next_v)) =
                    next_terraform_step(p.env, p.original_env, &emp.tech, &emp.race)
                {
                    p.env.set(axis, next_v);
                } else {
                    break;
                }
            }
        } else if let Some(enemy_ideal) = p_owner
            .filter(|&o| is_hostile(universe, f.owner, o))
            .and_then(|o| universe.empires.get(&o))
            .map(|e| e.race.ideal_env())
        {
            let caps = max_terraform_caps(&emp.tech, &emp.race);
            let p = &mut universe.planets[pi];
            for (axis, &cap) in caps.iter().enumerate() {
                if cap == 0 {
                    continue;
                }
                let orig = p.original_env.get(axis);
                let min_allowed = (orig - cap).max(0);
                let max_allowed = (orig + cap).min(100);
                let cur = p.env.get(axis);
                let tgt = enemy_ideal.get(axis);
                let step = adj_rate.min(3) as i16;
                if cur >= tgt {
                    let hi = max_allowed.max(cur);
                    p.env.set(axis, (cur + step).min(hi));
                } else {
                    let lo = min_allowed.min(cur);
                    p.env.set(axis, (cur - step).max(lo));
                }
            }
        }
    }

    // Ground invasions execute after space combat & bombardment (and before Step 6 colony growth/production).
    let inv_fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in inv_fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        let Some(wp) = f.waypoints.first().cloned() else {
            continue;
        };
        if (f.x - wp.x).abs() > 0.5 || (f.y - wp.y).abs() > 0.5 {
            continue;
        }
        if wp.target_fleet_id.is_some() && coord_key(f.x, f.y) != coord_key(wp.x, wp.y) {
            continue;
        }
        let pi = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == coord_key(f.x, f.y));
        if is_pending_enemy_invasion(universe, &f, pi, wp.task) {
            run_transport_task_for_fleet(universe, fid, pi, wp.task, Some(scrap_bonus_res));
        }
    }
}

fn resolve_waypoint1_transport_and_routes(universe: &mut UniverseState) {
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        let Some(wp) = f.waypoints.first().cloned() else {
            continue;
        };
        if (f.x - wp.x).abs() > 0.5 || (f.y - wp.y).abs() > 0.5 {
            continue;
        }
        if wp.target_fleet_id.is_some() && coord_key(f.x, f.y) != coord_key(wp.x, wp.y) {
            continue;
        }
        let pi = universe
            .planets
            .iter()
            .position(|p| coord_key(p.x, p.y) == coord_key(f.x, f.y));

        match wp.task {
            WaypointTask::Route => {
                let mut next_wp: Option<Waypoint> = None;
                if let Some(pi) = pi {
                    let p = &universe.planets[pi];
                    if p.owner == Some(f.owner) {
                        if let Some(dest_pid) = p.route_target {
                            if dest_pid != p.id
                                && !f
                                    .waypoints
                                    .iter()
                                    .skip(1)
                                    .any(|w| w.planet_id == Some(dest_pid))
                            {
                                if let Some(dest) =
                                    universe.planets.iter().find(|dp| dp.id == dest_pid)
                                {
                                    if let Some(emp) = universe.empires.get(&f.owner) {
                                        let dist = ((dest.x - f.x).powi(2)
                                            + (dest.y - f.y).powi(2))
                                        .sqrt();
                                        let w = route_warp_for_planet(&f, emp, dest, dist);
                                        next_wp = Some(Waypoint {
                                            x: dest.x,
                                            y: dest.y,
                                            planet_id: Some(dest_pid),
                                            target_fleet_id: None,
                                            warp: w,
                                            task: WaypointTask::Route,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    if !f_mut.waypoints.is_empty() {
                        f_mut.waypoints.remove(0);
                    }
                    if let Some(nwp) = next_wp {
                        f_mut.waypoints.insert(0, nwp);
                    }
                }
            }
            WaypointTask::LoadMinerals(_)
            | WaypointTask::UnloadAll
            | WaypointTask::CargoTransfer { .. }
            | WaypointTask::Transport(_) => {
                run_transport_task_for_fleet(universe, fid, pi, wp.task, None);
            }
            WaypointTask::None => {
                if let Some(f_mut) = universe.fleets.get_mut(&fid) {
                    if wp.planet_id.is_none()
                        && f_mut
                            .waypoints
                            .get(1)
                            .is_some_and(|w| matches!(w.task, WaypointTask::Patrol { .. }))
                    {
                        f_mut.waypoints.remove(0);
                    } else if f_mut.repeat_orders || f_mut.waypoints.len() > 1 {
                        advance_or_rotate_waypoint(f_mut);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Resolves ground combat when `colonists_sent` invade an undefended enemy planet.
pub fn resolve_ground_invasion(
    universe: &mut UniverseState,
    attacker_empire: EmpireId,
    planet_idx: usize,
    colonists_sent: u32,
) {
    if colonists_sent == 0 || planet_idx >= universe.planets.len() {
        return;
    }
    let Some(def_owner) = universe.planets[planet_idx].owner else {
        return;
    };
    if same_team(universe, def_owner, attacker_empire)
        || universe.planets[planet_idx].starbase.is_some()
        || universe.planets[planet_idx].is_orbital_colony
    {
        return;
    }

    let att_emp_opt = universe.empires.get(&attacker_empire).cloned();
    if att_emp_opt.as_ref().is_some_and(|e| e.race.prt == Prt::Ar) {
        let pid = universe.planets[planet_idx].id;
        push_log(
            universe,
            attacker_empire,
            TurnEvent::ArSurfaceTroopsPerished {
                fleet_id: None,
                planet_id: pid,
                troops: colonists_sent,
            },
        );
        return;
    }
    let def_emp_opt = universe.empires.get(&def_owner).cloned();
    let cov = def_emp_opt
        .as_ref()
        .map(|de| {
            defense_coverage_for_race(universe.planets[planet_idx].defenses, &de.tech, &de.race)
        })
        .unwrap_or(0.0);
    let cov_pct = (cov * 100.0).round() as u32;
    let wm_mult = if att_emp_opt.as_ref().is_some_and(|e| e.race.prt == Prt::Wm) {
        1.65_f32
    } else {
        1.0_f32
    };
    let is_def_mult = if def_emp_opt.as_ref().is_some_and(|e| e.race.prt == Prt::Is) {
        2.0_f32
    } else {
        1.0_f32
    };
    let def_mult = (1.0 + cov * 1.5) * is_def_mult;
    let atk_unit = 1.1 * wm_mult;
    let atk_power = colonists_sent as f32 * atk_unit;
    let def_before = universe.planets[planet_idx].population;
    let def_power = def_before as f32 * def_mult;
    let pid = universe.planets[planet_idx].id;

    if atk_power > def_power {
        let survivors = ((atk_power - def_power) / atk_unit).round().max(100.0) as u32;
        let was_ca = def_emp_opt.as_ref().is_some_and(|e| e.race.prt == Prt::Ca);
        let new_def = {
            let p = &mut universe.planets[planet_idx];
            p.owner = Some(attacker_empire);
            p.population = survivors;
            p.defenses /= 2;
            p.route_target = None;
            p.packet_dest = None;
            p.packet_warp = 0;
            p.queue.clear();
            if was_ca {
                p.env = p.original_env;
            }
            if let Some(ae) = att_emp_opt.as_ref().filter(|e| e.race.prt == Prt::Ca) {
                p.env = best_terraformed_env(p.env, p.original_env, &ae.tech, &ae.race);
            }
            p.defenses
        };
        push_log(
            universe,
            attacker_empire,
            TurnEvent::GroundInvasionCaptured {
                planet_id: pid,
                troops_sent: colonists_sent,
                defenders_before: def_before,
                defense_cov_pct: cov_pct as u8,
                survivors,
                remaining_defenses: new_def,
            },
        );
        push_log(
            universe,
            def_owner,
            TurnEvent::PlanetFellToInvasion {
                planet_id: pid,
                attacker_empire,
                troops_sent: colonists_sent,
                defenders_before: def_before,
                defense_cov_pct: cov_pct as u8,
                enemy_survivors: survivors,
            },
        );
    } else {
        let def_surv =
            (((def_power - atk_power) / def_mult).round().max(100.0) as u32).min(def_before);
        let def_killed = def_before.saturating_sub(def_surv);
        universe.planets[planet_idx].population = def_surv;
        push_log(
            universe,
            attacker_empire,
            TurnEvent::GroundInvasionRepelled {
                planet_id: pid,
                troops_sent: colonists_sent,
                defenders_killed: def_killed,
                defenders_before: def_before,
                defense_cov_pct: cov_pct as u8,
                defenders_remaining: def_surv,
            },
        );
        push_log(
            universe,
            def_owner,
            TurnEvent::PlanetRepelledInvasion {
                planet_id: pid,
                attacker_empire,
                troops_sent: colonists_sent,
                defense_cov_pct: cov_pct as u8,
                defenders_survived: def_surv,
                defenders_before: def_before,
            },
        );
    }

    // Ground force telemetry: even without orbital scanners, landing troops report live surface intel.
    let (pid, p_owner, p_env, p_orig_env, p_conc, p_surf, p_pop, p_has_sb, p_is_orb, p_def) = {
        let p = &universe.planets[planet_idx];
        (
            p.id,
            p.owner,
            p.env,
            p.original_env,
            p.concentrations,
            p.surface,
            p.population,
            p.starbase.is_some(),
            p.is_orbital_colony,
            p.defenses,
        )
    };
    let year = universe.year;
    if let Some(att_emp) = universe.empires.get_mut(&attacker_empire) {
        att_emp.planet_intel.insert(
            pid,
            PlanetIntel {
                planet_id: pid,
                last_seen_year: year,
                owner: p_owner,
                env: Some(p_env),
                original_env: Some(p_orig_env),
                concentrations: Some(p_conc),
                surface: Some(p_surf),
                estimated_pop: p_owner.map(|_| p_pop),
                has_starbase: p_has_sb,
                is_orbital_colony: p_is_orb,
                defenses: Some(p_def),
            },
        );
    }
}

fn spawn_ship_at_planet(
    universe: &mut UniverseState,
    owner: EmpireId,
    planet_id: PlanetId,
    design_id: DesignId,
    count: u32,
) {
    let count = count.max(1);
    let emp_opt = universe.empires.get(&owner).cloned();
    let stats_opt = emp_opt
        .as_ref()
        .and_then(|e| e.designs.iter().find(|d| d.id == design_id).map(|d| (e, d)))
        .map(|(e, d)| {
            (
                compute_design_stats_for_race(d, &e.tech, &e.race),
                d.name.clone(),
            )
        });
    let ship_fuel = stats_opt
        .as_ref()
        .map(|(st, _)| st.fuel_capacity)
        .unwrap_or(0)
        .saturating_mul(count);
    let dname = stats_opt
        .as_ref()
        .map(|(_, n)| n.clone())
        .unwrap_or_else(|| format!("Design #{}", design_id));

    let (px, py, pname, route_target) = {
        let Some(p) = universe.planets.iter().find(|p| p.id == planet_id) else {
            return;
        };
        (p.x, p.y, p.name.clone(), p.route_target)
    };
    let colonists = 0u32;

    let fid = universe.next_fleet_id;
    universe.next_fleet_id += 1;
    let mut ships = BTreeMap::new();
    ships.insert(design_id, count);

    let mut new_fleet = Fleet {
        id: fid,
        name: format!("{} ({})", dname, pname),
        owner,
        x: px,
        y: py,
        ships,
        armor_damage: BTreeMap::new(),
        cargo_colonists: colonists,
        cargo_minerals: Minerals::zero(),
        fuel: ship_fuel,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: vec![Waypoint {
            x: px,
            y: py,
            planet_id: Some(planet_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        }],
    };

    if let (Some(dest_pid), Some(emp)) = (route_target, emp_opt.as_ref()) {
        if dest_pid != planet_id {
            if let Some(dest) = universe.planets.iter().find(|dp| dp.id == dest_pid) {
                let dist = ((dest.x - px).powi(2) + (dest.y - py).powi(2)).sqrt();
                let rw = route_warp_for_planet(&new_fleet, emp, dest, dist);
                new_fleet.waypoints = vec![Waypoint {
                    x: dest.x,
                    y: dest.y,
                    planet_id: Some(dest_pid),
                    target_fleet_id: None,
                    warp: rw,
                    task: WaypointTask::Route,
                }];
            }
        }
    }

    universe.fleets.insert(fid, new_fleet);
}

struct PacketBatch {
    owner: EmpireId,
    x: f32,
    y: f32,
    dest_id: PlanetId,
    launch_warp: u8,
    safe_warp: u8,
    minerals: Minerals,
}

#[allow(clippy::too_many_arguments)]
fn add_packet_batch(
    packet_batches: &mut BTreeMap<PlanetId, PacketBatch>,
    owner: EmpireId,
    planet_id: PlanetId,
    x: f32,
    y: f32,
    packet_warp: u8,
    drv_warp: u8,
    dest_id: PlanetId,
    payload: Minerals,
) {
    let min_w = drv_warp.min(5);
    let launch_w = if packet_warp == 0 {
        drv_warp
    } else {
        packet_warp.clamp(min_w, drv_warp.saturating_add(3))
    };
    let entry = packet_batches.entry(planet_id).or_insert(PacketBatch {
        owner,
        x,
        y,
        dest_id,
        launch_warp: launch_w,
        safe_warp: drv_warp,
        minerals: Minerals::zero(),
    });
    entry.minerals = entry.minerals.add(payload);
}

fn resolve_planet_economies_and_research(
    universe: &mut UniverseState,
    scrap_bonus_res: &BTreeMap<PlanetId, u32>,
) -> Vec<PacketId> {
    let mut empire_research_pool: BTreeMap<EmpireId, u32> = BTreeMap::new();
    let mut built_ships: BTreeMap<(EmpireId, PlanetId, DesignId), u32> = BTreeMap::new();
    let mut packet_batches: BTreeMap<PlanetId, PacketBatch> = BTreeMap::new();
    let mut economy_logs: Vec<(EmpireId, TurnEvent)> = Vec::new();

    for p in &mut universe.planets {
        let Some(owner) = p.owner else {
            continue;
        };
        let Some(emp) = universe.empires.get(&owner) else {
            continue;
        };

        // 5a. Mining & Resources (AR uses sqrt(pop/100) innate mines & Energy formula; non-AR uses surface mines & factories)
        let is_ar = emp.race.prt == Prt::Ar && p.is_orbital_colony;
        let is_hw = p.is_homeworld;
        let (op_mines, mine_out) = if is_ar {
            (((p.population as f64) / 100.0).sqrt().floor() as u32, 10)
        } else {
            let max_mine_ops = ((p.population * emp.race.mine_operable) / 10_000).max(1);
            (p.mines.min(max_mine_ops), emp.race.mine_output)
        };
        let di = extract_and_deplete_mineral(
            &mut p.concentrations.ironium,
            &mut p.mining_depletion_accum.ironium,
            op_mines,
            mine_out,
            is_hw,
        );
        let db = extract_and_deplete_mineral(
            &mut p.concentrations.boranium,
            &mut p.mining_depletion_accum.boranium,
            op_mines,
            mine_out,
            is_hw,
        );
        let dg = extract_and_deplete_mineral(
            &mut p.concentrations.germanium,
            &mut p.mining_depletion_accum.germanium,
            op_mines,
            mine_out,
            is_hw,
        );
        p.surface = p.surface.add(Minerals::new(di, db, dg));

        // 5b. Population growth: full rate up to 25% cap, quadratic crowding 25%..100%, die-off above 100% or at hostile hab <= 0%
        let hab = planet_habitability(p.env, &emp.race);
        if hab <= 0 {
            let deaths = ((p.population as f32 * (hab.unsigned_abs() as f32 / 1000.0)).ceil()
                as u32)
                .max(if p.population > 0 { 100 } else { 0 });
            p.population = p.population.saturating_sub(deaths);
            if p.population == 0 {
                clear_unowned_planet(p);
                if emp.race.prt == Prt::Ca {
                    p.env = p.original_env;
                }
                economy_logs.push((
                    owner,
                    TurnEvent::ColonyPerishedHostileEnv {
                        planet_id: p.id,
                        hab,
                    },
                ));
                continue;
            }
        } else {
            let max_pop = planet_max_pop(p, emp) as f32;
            let pop_f = p.population as f32;
            let cap_frac = pop_f / max_pop;
            let growth_mult = if emp.race.prt == Prt::He { 2.0 } else { 1.0 };
            let base_rate =
                ((emp.race.growth_rate as f32 * growth_mult) / 100.0) * (hab as f32 / 100.0);
            if cap_frac <= 0.25 {
                let growth = (pop_f * base_rate).max(0.0).round() as u32;
                p.population = (p.population + growth).min(max_pop as u32);
            } else if cap_frac <= 1.0 {
                let crowding = (16.0 / 9.0) * (1.0 - cap_frac).powi(2);
                let growth = (pop_f * base_rate * crowding).max(0.0).round() as u32;
                p.population = (p.population + growth).min(max_pop as u32);
            } else {
                let excess = pop_f - max_pop;
                let deaths = (excess * 0.04).ceil() as u32;
                p.population = p.population.saturating_sub(deaths).max(max_pop as u32);
            }
        }

        // 5c. Annual Resources: standard pop+factories OR Classic AR Energy/hab formula
        let gross_res = planet_gross_resources(p, emp);
        let research_cut = (gross_res * emp.research_pct as u32) / 100;
        let bonus_res = scrap_bonus_res.get(&p.id).copied().unwrap_or(0);
        let mut avail_res = gross_res
            .saturating_sub(research_cut)
            .saturating_add(bonus_res);
        *empire_research_pool.entry(owner).or_insert(0) += research_cut;

        // 5d. Manual Build Queue (top-down with partial build progress persistence)
        let mut drv_warp = planet_driver_warp(p, emp);
        let has_packet_dest = p.packet_dest.is_some();
        let mut i = 0usize;
        let mut manual_blocked = false;
        while i < p.queue.len() {
            if p.queue[i].kind.is_auto() {
                if is_ar
                    && matches!(
                        p.queue[i].kind,
                        QueueItemKind::AutoMine
                            | QueueItemKind::AutoFactory
                            | QueueItemKind::AutoDefense
                    )
                {
                    p.queue.remove(i);
                } else {
                    i += 1;
                }
                continue;
            }
            if let QueueItemKind::Ship(did) = p.queue[i].kind {
                // Ships require a Starbase whose dock_capacity covers the ship's mass.
                let Some(sb_did) = p.starbase else {
                    manual_blocked = true;
                    break;
                };
                let Some(sb_d) = emp.designs.iter().find(|d| d.id == sb_did) else {
                    manual_blocked = true;
                    break;
                };
                let dock_cap = hull_spec(sb_d.hull).dock_capacity;
                if dock_cap == Some(0) {
                    manual_blocked = true;
                    break;
                }
                if let Some(limit) = dock_cap {
                    let ship_mass = emp
                        .designs
                        .iter()
                        .find(|d| d.id == did)
                        .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mass)
                        .unwrap_or(0);
                    if ship_mass > limit {
                        manual_blocked = true;
                        break;
                    }
                }
            }
            let item = &mut p.queue[i];
            if item.count == 0 {
                i += 1;
                continue;
            }
            if is_ar
                && matches!(
                    item.kind,
                    QueueItemKind::Mine
                        | QueueItemKind::Factory
                        | QueueItemKind::Defense
                        | QueueItemKind::Scanner
                )
            {
                p.queue.remove(i);
                continue;
            }
            if item.kind == QueueItemKind::Defense && p.defenses >= 100 {
                p.queue.remove(i);
                continue;
            }
            if item.kind == QueueItemKind::Scanner && p.has_scanner {
                p.queue.remove(i);
                continue;
            }
            if item.kind == QueueItemKind::Terraform
                && next_terraform_step(p.env, p.original_env, &emp.tech, &emp.race).is_none()
            {
                p.queue.remove(i);
                continue;
            }
            let unit_cost = match item.kind {
                QueueItemKind::Mine => mine_cost_for_race(&emp.race),
                QueueItemKind::Factory => factory_cost_for_race(&emp.race),
                QueueItemKind::Defense => defense_cost_for_race(&emp.race),
                QueueItemKind::Scanner => PLANET_SCANNER_COST,
                QueueItemKind::Terraform => terraform_cost_for_race(&emp.race),
                QueueItemKind::MineralAlchemy => alchemy_cost_for_race(&emp.race),
                QueueItemKind::PacketIronium
                | QueueItemKind::PacketBoranium
                | QueueItemKind::PacketGermanium
                | QueueItemKind::PacketMixed => {
                    if drv_warp == 0 || !has_packet_dest {
                        manual_blocked = true;
                        break;
                    }
                    packet_cost_for_race(item.kind, &emp.race)
                        .map(|(c, _)| c)
                        .unwrap()
                }
                QueueItemKind::Ship(did) => match emp.designs.iter().find(|d| d.id == did) {
                    Some(d) => compute_design_stats_for_race(d, &emp.tech, &emp.race).cost,
                    None => {
                        i += 1;
                        continue;
                    }
                },
                QueueItemKind::Starbase(did) => match emp.designs.iter().find(|d| d.id == did) {
                    Some(new_d) => {
                        let old_d = p
                            .starbase
                            .and_then(|old_id| emp.designs.iter().find(|d| d.id == old_id));
                        starbase_upgrade_cost_for_race(old_d, new_d, &emp.tech, &emp.race)
                    }
                    None => {
                        i += 1;
                        continue;
                    }
                },
                QueueItemKind::AutoMine
                | QueueItemKind::AutoFactory
                | QueueItemKind::AutoDefense
                | QueueItemKind::AutoTerraform
                | QueueItemKind::AutoPacketIronium
                | QueueItemKind::AutoPacketBoranium
                | QueueItemKind::AutoPacketGermanium
                | QueueItemKind::AutoPacketMixed => unreachable!(),
            };
            if avail_res == 0 && item.partial_paid.resources < unit_cost.resources {
                manual_blocked = true;
                break;
            }

            let mut built_any = true;
            while item.count > 0 && built_any {
                built_any = false;
                if item.kind == QueueItemKind::Defense && p.defenses >= 100 {
                    item.count = 0;
                    break;
                }
                if item.kind == QueueItemKind::Terraform
                    && next_terraform_step(p.env, p.original_env, &emp.tech, &emp.race).is_none()
                {
                    item.count = 0;
                    break;
                }
                let need_res = unit_cost
                    .resources
                    .saturating_sub(item.partial_paid.resources);
                let need_i = unit_cost
                    .minerals
                    .ironium
                    .saturating_sub(item.partial_paid.minerals.ironium);
                let need_b = unit_cost
                    .minerals
                    .boranium
                    .saturating_sub(item.partial_paid.minerals.boranium);
                let need_g = unit_cost
                    .minerals
                    .germanium
                    .saturating_sub(item.partial_paid.minerals.germanium);

                if need_res > 0 || need_i > 0 || need_b > 0 || need_g > 0 {
                    let pay_res = need_res.min(avail_res);
                    let pay_i = need_i.min(p.surface.ironium);
                    let pay_b = need_b.min(p.surface.boranium);
                    let pay_g = need_g.min(p.surface.germanium);

                    if pay_res == 0 && pay_i == 0 && pay_b == 0 && pay_g == 0 {
                        break;
                    }

                    avail_res -= pay_res;
                    p.surface.ironium -= pay_i;
                    p.surface.boranium -= pay_b;
                    p.surface.germanium -= pay_g;

                    item.partial_paid.resources += pay_res;
                    item.partial_paid.minerals.ironium += pay_i;
                    item.partial_paid.minerals.boranium += pay_b;
                    item.partial_paid.minerals.germanium += pay_g;
                }

                if item.partial_paid.resources >= unit_cost.resources
                    && item.partial_paid.minerals.ironium >= unit_cost.minerals.ironium
                    && item.partial_paid.minerals.boranium >= unit_cost.minerals.boranium
                    && item.partial_paid.minerals.germanium >= unit_cost.minerals.germanium
                {
                    item.count -= 1;
                    item.partial_paid = Cost::zero();
                    built_any = true;
                    match item.kind {
                        QueueItemKind::Mine => p.mines += 1,
                        QueueItemKind::Factory => p.factories += 1,
                        QueueItemKind::Defense => p.defenses = (p.defenses + 1).min(100),
                        QueueItemKind::Terraform => {
                            if let Some((axis, next_val)) =
                                next_terraform_step(p.env, p.original_env, &emp.tech, &emp.race)
                            {
                                p.env.set(axis, next_val);
                            } else {
                                item.count = 0;
                                break;
                            }
                        }
                        QueueItemKind::MineralAlchemy => {
                            p.surface = p.surface.add(Minerals::new(1, 1, 1));
                        }
                        QueueItemKind::Scanner => {
                            p.has_scanner = true;
                            economy_logs
                                .push((owner, TurnEvent::ScannerCompleted { planet_id: p.id }));
                            item.count = 0;
                            break;
                        }
                        QueueItemKind::PacketIronium
                        | QueueItemKind::PacketBoranium
                        | QueueItemKind::PacketGermanium
                        | QueueItemKind::PacketMixed => {
                            if let (Some((_, payload)), Some(dest_id)) =
                                (packet_cost_for_race(item.kind, &emp.race), p.packet_dest)
                            {
                                add_packet_batch(
                                    &mut packet_batches,
                                    owner,
                                    p.id,
                                    p.x,
                                    p.y,
                                    p.packet_warp,
                                    drv_warp,
                                    dest_id,
                                    payload,
                                );
                            }
                        }
                        QueueItemKind::Ship(did) => {
                            *built_ships.entry((owner, p.id, did)).or_insert(0) += 1;
                        }
                        QueueItemKind::Starbase(did) => {
                            let is_upgrade = p.starbase.is_some();
                            p.starbase = Some(did);
                            economy_logs.push((
                                owner,
                                TurnEvent::StarbaseCompleted {
                                    planet_id: p.id,
                                    design_id: did,
                                    is_upgrade,
                                },
                            ));
                            item.count = 0;
                            break;
                        }
                        QueueItemKind::AutoMine
                        | QueueItemKind::AutoFactory
                        | QueueItemKind::AutoDefense
                        | QueueItemKind::AutoTerraform
                        | QueueItemKind::AutoPacketIronium
                        | QueueItemKind::AutoPacketBoranium
                        | QueueItemKind::AutoPacketGermanium
                        | QueueItemKind::AutoPacketMixed => {}
                    }
                }
            }
            if p.queue[i].count == 0 {
                p.queue.remove(i);
                drv_warp = planet_driver_warp(p, emp);
            } else {
                // Blocked on resources or minerals: stop manual queue processing for this planet this year.
                manual_blocked = true;
                break;
            }
        }

        // Standing Auto* queue rules run after manual items finish, using leftover resources without removal.
        if !manual_blocked && avail_res > 0 {
            let auto_rules: Vec<(QueueItemKind, u32)> = p
                .queue
                .iter()
                .filter(|item| item.kind.is_auto() && item.count > 0)
                .map(|item| (item.kind, item.count))
                .collect();
            for (kind, per_turn_cap) in auto_rules {
                if avail_res == 0 {
                    break;
                }
                if kind.is_packet() {
                    if drv_warp == 0 || !has_packet_dest {
                        continue;
                    }
                    let Some((unit_cost, payload)) = packet_cost_for_race(kind, &emp.race) else {
                        continue;
                    };
                    let Some(dest_id) = p.packet_dest else {
                        continue;
                    };
                    for _step in 0..per_turn_cap {
                        if avail_res < unit_cost.resources
                            || p.surface.ironium < unit_cost.minerals.ironium
                            || p.surface.boranium < unit_cost.minerals.boranium
                            || p.surface.germanium < unit_cost.minerals.germanium
                        {
                            break;
                        }
                        avail_res -= unit_cost.resources;
                        p.surface.ironium -= unit_cost.minerals.ironium;
                        p.surface.boranium -= unit_cost.minerals.boranium;
                        p.surface.germanium -= unit_cost.minerals.germanium;
                        add_packet_batch(
                            &mut packet_batches,
                            owner,
                            p.id,
                            p.x,
                            p.y,
                            p.packet_warp,
                            drv_warp,
                            dest_id,
                            payload,
                        );
                    }
                    continue;
                }
                let unit_cost = match kind {
                    QueueItemKind::AutoMine if !is_ar => mine_cost_for_race(&emp.race),
                    QueueItemKind::AutoFactory if !is_ar => factory_cost_for_race(&emp.race),
                    QueueItemKind::AutoDefense if !is_ar => defense_cost_for_race(&emp.race),
                    QueueItemKind::AutoTerraform => terraform_cost_for_race(&emp.race),
                    _ => continue,
                };
                for _step in 0..per_turn_cap {
                    let can_step = match kind {
                        QueueItemKind::AutoMine => {
                            let cap = ((p.population as u64 * emp.race.mine_operable as u64)
                                / 10_000)
                                .max(1) as u32;
                            p.mines < cap
                        }
                        QueueItemKind::AutoFactory => {
                            let cap = ((p.population as u64 * emp.race.factory_operable as u64)
                                / 10_000)
                                .max(1) as u32;
                            p.factories < cap
                        }
                        QueueItemKind::AutoDefense => p.defenses < 100,
                        QueueItemKind::AutoTerraform => {
                            next_terraform_step(p.env, p.original_env, &emp.tech, &emp.race)
                                .is_some()
                        }
                        _ => false,
                    };
                    if !can_step
                        || avail_res < unit_cost.resources
                        || p.surface.ironium < unit_cost.minerals.ironium
                        || p.surface.boranium < unit_cost.minerals.boranium
                        || p.surface.germanium < unit_cost.minerals.germanium
                    {
                        break;
                    }
                    avail_res -= unit_cost.resources;
                    p.surface.ironium -= unit_cost.minerals.ironium;
                    p.surface.boranium -= unit_cost.minerals.boranium;
                    p.surface.germanium -= unit_cost.minerals.germanium;
                    match kind {
                        QueueItemKind::AutoMine => p.mines += 1,
                        QueueItemKind::AutoFactory => p.factories += 1,
                        QueueItemKind::AutoDefense => p.defenses = (p.defenses + 1).min(100),
                        QueueItemKind::AutoTerraform => {
                            if let Some((axis, next_val)) =
                                next_terraform_step(p.env, p.original_env, &emp.tech, &emp.race)
                            {
                                p.env.set(axis, next_val);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // Unspent planetary resources automatically spill over into global research!
        if avail_res > 0 {
            *empire_research_pool.entry(owner).or_insert(0) += avail_res;
        }
    }

    for ((owner, pid, did), count) in built_ships {
        spawn_ship_at_planet(universe, owner, pid, did, count);
    }

    let apply_rp = |emp: &mut Empire,
                    target_field: TechField,
                    pts: u32,
                    follow_policy: bool,
                    logs: &mut Vec<(EmpireId, TurnEvent)>|
     -> bool {
        let eid = emp.id;
        let mut field = target_field;
        *emp.research_progress.entry(field).or_insert(0) += pts;
        let mut leveled = false;
        loop {
            let cur = emp.tech.get(field);
            if cur >= 26 {
                break;
            }
            let needed = tech_level_cost_for_race(field, cur + 1, emp.tech.total(), &emp.race);
            let have = *emp.research_progress.get(&field).unwrap_or(&0);
            if have >= needed {
                let overflow = have - needed;
                emp.research_progress.insert(field, overflow);
                emp.tech.set(field, cur + 1);
                leveled = true;
                logs.push((
                    eid,
                    TurnEvent::ResearchComplete {
                        field,
                        level: cur + 1,
                    },
                ));
                if follow_policy {
                    let next_field = match emp.next_research {
                        NextResearchPolicy::SameField => field,
                        NextResearchPolicy::LowestField => {
                            let nf = TechField::ALL
                                .iter()
                                .copied()
                                .min_by_key(|f| emp.tech.get(*f))
                                .unwrap_or(field);
                            emp.research_field = nf;
                            nf
                        }
                        NextResearchPolicy::Field(next_f) => {
                            emp.research_field = next_f;
                            emp.next_research = NextResearchPolicy::SameField;
                            next_f
                        }
                    };
                    if next_field != field && overflow > 0 {
                        // Carry overflow RP into the newly focused field so it isn't stranded
                        // above 100% in the completed field.
                        emp.research_progress.insert(field, 0);
                        *emp.research_progress.entry(next_field).or_insert(0) += overflow;
                    }
                    field = next_field;
                }
            } else {
                break;
            }
        }
        leveled
    };

    let mut total_field_spend: BTreeMap<TechField, u32> = BTreeMap::new();
    let mut spend_by_empire: BTreeMap<EmpireId, BTreeMap<TechField, u32>> = BTreeMap::new();
    let mut ca_leveled_empires: BTreeSet<EmpireId> = BTreeSet::new();

    for (emp_id, points) in empire_research_pool {
        if let Some(emp) = universe.empires.get_mut(&emp_id) {
            if emp.research_progress.is_empty() && emp.research_invested > 0 {
                emp.research_progress
                    .insert(emp.research_field, emp.research_invested);
            }
            let active = emp.research_field;
            if emp.race.has_lrt(Lrt::Gr) {
                let primary_pts = if points > 0 {
                    ((points * 50) + 50) / 100
                } else {
                    0
                };
                let side_total = if points > 0 {
                    (((points * 125) + 50) / 100)
                        .max(points)
                        .saturating_sub(primary_pts)
                } else {
                    0
                };
                let side_base = side_total / 5;
                let side_rem = (side_total % 5) as usize;
                let mut side_fields: Vec<TechField> = TechField::ALL
                    .iter()
                    .copied()
                    .filter(|&f| f != active)
                    .collect();
                side_fields.sort_by_key(|f| (emp.tech.get(*f), *f as u8));

                if primary_pts > 0 {
                    *total_field_spend.entry(active).or_insert(0) += primary_pts;
                    *spend_by_empire
                        .entry(emp_id)
                        .or_default()
                        .entry(active)
                        .or_insert(0) += primary_pts;
                    if apply_rp(emp, active, primary_pts, true, &mut economy_logs)
                        && emp.race.prt == Prt::Ca
                    {
                        ca_leveled_empires.insert(emp_id);
                    }
                }
                for (s_idx, f) in side_fields.into_iter().enumerate() {
                    let s_pts = side_base + usize::from(s_idx < side_rem) as u32;
                    if s_pts > 0 {
                        *total_field_spend.entry(f).or_insert(0) += s_pts;
                        *spend_by_empire
                            .entry(emp_id)
                            .or_default()
                            .entry(f)
                            .or_insert(0) += s_pts;
                        if apply_rp(emp, f, s_pts, false, &mut economy_logs)
                            && emp.race.prt == Prt::Ca
                        {
                            ca_leveled_empires.insert(emp_id);
                        }
                    }
                }
            } else {
                *total_field_spend.entry(active).or_insert(0) += points;
                *spend_by_empire
                    .entry(emp_id)
                    .or_default()
                    .entry(active)
                    .or_insert(0) += points;
                if apply_rp(emp, active, points, true, &mut economy_logs) && emp.race.prt == Prt::Ca
                {
                    ca_leveled_empires.insert(emp_id);
                }
            }
            emp.research_invested = *emp.research_progress.get(&emp.research_field).unwrap_or(&0);
        }
    }

    // SS Tech Spying: gains 50% of the average RP spent per field across all OTHER living empires.
    let alive_empires: BTreeSet<EmpireId> = universe
        .planets
        .iter()
        .filter_map(|p| p.owner)
        .chain(
            universe
                .fleets
                .values()
                .filter(|f| f.total_ships() > 0)
                .map(|f| f.owner),
        )
        .collect();
    let ss_ids: Vec<EmpireId> = universe
        .empires
        .values()
        .filter(|e| e.race.prt == Prt::Ss)
        .map(|e| e.id)
        .collect();
    for ss_id in ss_ids {
        let other_count = alive_empires.iter().filter(|&&id| id != ss_id).count() as u32;
        if let Some(emp) = universe.empires.get_mut(&ss_id) {
            for f in TechField::ALL {
                let tot = total_field_spend.get(&f).copied().unwrap_or(0);
                let own = spend_by_empire
                    .get(&ss_id)
                    .and_then(|m| m.get(&f).copied())
                    .unwrap_or(0);
                let avg = tot
                    .saturating_sub(own)
                    .checked_div(other_count)
                    .unwrap_or(0);
                let spy_pts = avg / 2;
                if spy_pts > 0 {
                    apply_rp(emp, f, spy_pts, false, &mut economy_logs);
                }
            }
            emp.research_invested = *emp.research_progress.get(&emp.research_field).unwrap_or(&0);
        }
    }

    // Flush any pre-existing stranded research progress that already meets or exceeds the next level cost.
    for emp in universe.empires.values_mut() {
        let mut any_leveled = false;
        for f in TechField::ALL {
            let cur = emp.tech.get(f);
            if cur < 26 {
                let have = emp.research_progress.get(&f).copied().unwrap_or(0);
                let needed = tech_level_cost_for_race(f, cur + 1, emp.tech.total(), &emp.race);
                if have >= needed && apply_rp(emp, f, 0, false, &mut economy_logs) {
                    any_leveled = true;
                }
            }
        }
        if any_leveled {
            if emp.race.prt == Prt::Ca {
                ca_leveled_empires.insert(emp.id);
            }
            emp.research_invested = *emp.research_progress.get(&emp.research_field).unwrap_or(&0);
        }
    }

    // CA automatic instant terraforming when tech caps expand!
    for ca_id in ca_leveled_empires {
        if let Some(emp) = universe.empires.get(&ca_id) {
            for p in &mut universe.planets {
                if p.owner == Some(ca_id) {
                    p.env = best_terraformed_env(p.env, p.original_env, &emp.tech, &emp.race);
                }
            }
        }
    }

    for (eid, msg) in economy_logs {
        push_log(universe, eid, msg);
    }

    let mut launched_packets = Vec::new();
    for (_pid, b) in packet_batches {
        if b.minerals.total() > 0 {
            let pkt_id = universe.next_packet_id;
            universe.next_packet_id += 1;
            universe.packets.insert(
                pkt_id,
                MineralPacket {
                    id: pkt_id,
                    owner: b.owner,
                    x: b.x,
                    y: b.y,
                    dest_planet_id: b.dest_id,
                    warp: b.launch_warp,
                    safe_warp: b.safe_warp,
                    minerals: b.minerals,
                },
            );
            launched_packets.push(pkt_id);
        }
    }
    launched_packets
}

fn resolve_mine_laying(universe: &mut UniverseState, moved_fleets: &BTreeSet<FleetId>) {
    let mut mf_counts: BTreeMap<EmpireId, usize> = BTreeMap::new();
    for mf in universe.minefields.values() {
        if mf.mines > 0 {
            *mf_counts.entry(mf.owner).or_insert(0) += 1;
        }
    }
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in fids {
        let Some(f) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        if f.total_ships() == 0 {
            continue;
        }
        let Some(emp) = universe.empires.get(&f.owner) else {
            continue;
        };
        let is_moving = moved_fleets.contains(&fid);
        if is_moving && emp.race.prt != Prt::Sd {
            continue;
        }
        let Some(wp) = f.waypoints.first() else {
            continue;
        };
        let WaypointTask::LayMines { pct } = wp.task else {
            continue;
        };
        if !is_moving && ((wp.x - f.x).abs() >= 0.5 || (wp.y - f.y).abs() >= 0.5) {
            continue;
        }
        let mut by_type: BTreeMap<MineType, u32> = BTreeMap::new();
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                for &(mt, rate) in &st.mine_layers {
                    *by_type.entry(mt).or_insert(0) += rate * cnt;
                }
            }
        }
        if by_type.is_empty() {
            push_log(
                universe,
                f.owner,
                TurnEvent::MineLayFailed {
                    fleet_id: fid,
                    reason: MineLayFailureReason::NoMinelayers,
                },
            );
            clear_first_waypoint_task(universe, fid);
            continue;
        }
        let clamped_pct = (pct as u32).clamp(1, 100);
        let move_div = if is_moving { 2 } else { 1 };
        for (mt, total_rate) in by_type {
            let add_mines = ((total_rate * clamped_pct) / (100 * move_div)) as u64;
            if add_mines == 0 {
                continue;
            }
            // If inside >= 1 existing friendly field of same type, expand closest center.
            let target_mf = universe
                .minefields
                .iter()
                .filter(|(_, mf)| {
                    mf.owner == f.owner
                        && mf.mine_type == mt
                        && mf.mines > 0
                        && (f.x - mf.x).powi(2) + (f.y - mf.y).powi(2) <= mf.mines as f32
                })
                .min_by(|(_, a), (_, b)| {
                    let da = (f.x - a.x).powi(2) + (f.y - a.y).powi(2);
                    let db = (f.x - b.x).powi(2) + (f.y - b.y).powi(2);
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(&id, _)| id);
            if let Some(mf_id) = target_mf {
                if let Some(mf) = universe.minefields.get_mut(&mf_id) {
                    mf.mines = mf.mines.saturating_add(add_mines);
                }
            } else {
                let cur_cnt = mf_counts.get(&f.owner).copied().unwrap_or(0);
                if cur_cnt < 512 {
                    let mf_id = universe.next_minefield_id;
                    universe.next_minefield_id += 1;
                    universe.minefields.insert(
                        mf_id,
                        Minefield {
                            id: mf_id,
                            owner: f.owner,
                            x: f.x,
                            y: f.y,
                            mine_type: mt,
                            mines: add_mines,
                        },
                    );
                    *mf_counts.entry(f.owner).or_insert(0) += 1;
                } else {
                    push_log(
                        universe,
                        f.owner,
                        TurnEvent::MineLayFailed {
                            fleet_id: fid,
                            reason: MineLayFailureReason::EmpireLimitReached,
                        },
                    );
                }
            }
        }
    }
}

fn resolve_mine_detonation(
    universe: &mut UniverseState,
    orders: &BTreeMap<EmpireId, EmpireOrders>,
) {
    let mut detonate_ids = Vec::new();
    for (&emp_id, ord) in orders {
        if ord.detonate_minefields.is_empty() {
            continue;
        }
        if universe
            .empires
            .get(&emp_id)
            .is_none_or(|e| e.race.prt != Prt::Sd)
        {
            continue;
        }
        for &mf_id in &ord.detonate_minefields {
            if let Some(mf) = universe.minefields.get(&mf_id) {
                if mf.owner == emp_id && mf.mine_type == MineType::Standard && mf.mines > 0 {
                    detonate_ids.push(mf_id);
                }
            }
        }
    }
    for mf_id in detonate_ids {
        let Some((mf_owner, mx, my, r2)) = universe
            .minefields
            .get(&mf_id)
            .map(|mf| (mf.owner, mf.x, mf.y, mf.mines as f32))
        else {
            continue;
        };
        if let Some(mf) = universe.minefields.get_mut(&mf_id) {
            let loss = (mf.mines / 4).max(10).min(mf.mines);
            mf.mines -= loss;
        }
        let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
        let mut hit_count = 0u32;
        for fid in fids {
            let Some((f_owner, _fname, fx, fy)) = universe
                .fleets
                .get(&fid)
                .map(|f| (f.owner, f.name.clone(), f.x, f.y))
            else {
                continue;
            };
            if f_owner != mf_owner && same_team(universe, mf_owner, f_owner) {
                continue;
            }
            if (fx - mx).powi(2) + (fy - my).powi(2) > r2 {
                continue;
            }
            let Some(emp_snap) = universe.empires.get(&f_owner).cloned() else {
                continue;
            };
            let mut ships_lost = 0u32;
            let mut destroyed = false;
            if let Some(f) = universe.fleets.get_mut(&fid) {
                let entries: Vec<(DesignId, u32)> = f
                    .ships
                    .iter()
                    .filter(|(_, &c)| c > 0)
                    .map(|(&d, &c)| (d, c))
                    .collect();
                for (did, cnt) in entries {
                    if let Some(d) = emp_snap.designs.iter().find(|x| x.id == did) {
                        let st = compute_design_stats_for_race(d, &emp_snap.tech, &emp_snap.race);
                        if st.mine_detonate_immune {
                            continue;
                        }
                        let dmg = (cnt * st.engine_count.max(1) * 110).max(500);
                        let shield_abs = (dmg / 2).min(cnt * st.shields);
                        let arm_hit = dmg - shield_abs;
                        let prev = *f.armor_damage.get(&did).unwrap_or(&0);
                        let rem = (cnt * st.armor)
                            .saturating_sub(prev)
                            .saturating_sub(arm_hit);
                        let new_cnt = if st.armor == 0 {
                            0
                        } else {
                            rem.div_ceil(st.armor)
                        };
                        ships_lost += cnt.saturating_sub(new_cnt);
                        if new_cnt == 0 {
                            f.ships.remove(&did);
                            f.armor_damage.remove(&did);
                        } else {
                            f.ships.insert(did, new_cnt);
                            let rem_dmg = new_cnt * st.armor - rem;
                            if rem_dmg > 0 {
                                f.armor_damage.insert(did, rem_dmg);
                            } else {
                                f.armor_damage.remove(&did);
                            }
                        }
                    }
                }
                if ships_lost > 0 {
                    hit_count += 1;
                }
                clamp_fleet_cargo_and_fuel(f, &emp_snap);
                destroyed = f.total_ships() == 0;
            }
            if destroyed {
                retire_fleet(universe, fid);
                universe.fleets.remove(&fid);
                clear_intercepts_for_destroyed_targets(
                    universe,
                    &BTreeSet::from([mf_owner]),
                    &BTreeSet::from([fid]),
                );
            }
            if ships_lost > 0 {
                push_log(
                    universe,
                    f_owner,
                    TurnEvent::MinefieldDetonationHitOwnFleet {
                        fleet_id: fid,
                        ships_lost,
                    },
                );
            }
        }
        push_log(
            universe,
            mf_owner,
            TurnEvent::MinefieldDetonated {
                x: mx,
                y: my,
                fleets_struck: hit_count,
            },
        );
    }
    universe.minefields.retain(|_, mf| mf.mines > 0);
}

fn resolve_mine_decay(universe: &mut UniverseState) {
    let sd_owners: BTreeSet<EmpireId> = universe
        .empires
        .values()
        .filter(|e| e.race.prt == Prt::Sd)
        .map(|e| e.id)
        .collect();
    for mf in universe.minefields.values_mut() {
        if mf.mines == 0 {
            continue;
        }
        let r2 = mf.mines as f32;
        let planets_inside = universe
            .planets
            .iter()
            .filter(|p| (p.x - mf.x).powi(2) + (p.y - mf.y).powi(2) <= r2)
            .count();
        let rate = (0.02 + 0.04 * planets_inside as f32).min(0.50);
        let min_decay = if mf.mine_type == MineType::SpeedTrap {
            2u64
        } else {
            10u64
        };
        let mut decay = ((mf.mines as f32 * rate).floor() as u64).max(min_decay);
        if sd_owners.contains(&mf.owner) {
            decay = (decay / 2).max(1);
        }
        mf.mines = mf.mines.saturating_sub(decay);
    }
    universe.minefields.retain(|_, mf| mf.mines > 0);
}

fn resolve_mine_sweeping(universe: &mut UniverseState) {
    let mut sweepers: Vec<(EmpireId, Option<FleetId>, f32, f32, u64)> = Vec::new();
    for f in universe.fleets.values() {
        if f.total_ships() == 0 || !f.battle_plan.allow_mine_sweep {
            continue;
        }
        let Some(emp) = universe.empires.get(&f.owner) else {
            continue;
        };
        let mut power = 0u64;
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                for w in &st.weapons {
                    if !w.is_torpedo && !w.is_sapper && (w.range >= 1 || w.is_gatling) {
                        let eff_r = if w.is_gatling { 4u64 } else { w.range as u64 };
                        power +=
                            cnt as u64 * w.count as u64 * w.damage_per_shot as u64 * eff_r * eff_r;
                    }
                }
            }
        }
        if power > 0 {
            sweepers.push((f.owner, Some(f.id), f.x, f.y, power));
        }
    }
    for p in &universe.planets {
        let Some(owner) = p.owner else {
            continue;
        };
        let Some(sb_id) = p.starbase else {
            continue;
        };
        let Some(emp) = universe.empires.get(&owner) else {
            continue;
        };
        if let Some(d) = emp.designs.iter().find(|x| x.id == sb_id) {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            let mut power = 0u64;
            for w in &st.weapons {
                if !w.is_torpedo && !w.is_sapper && (w.range >= 1 || w.is_gatling) {
                    let eff_r = if w.is_gatling { 4u64 } else { w.range as u64 };
                    power += w.count as u64 * w.damage_per_shot as u64 * eff_r * eff_r;
                }
            }
            if power > 0 {
                sweepers.push((owner, None, p.x, p.y, power));
            }
        }
    }

    let mut swept_totals: BTreeMap<(u32, EmpireId), u64> = BTreeMap::new();
    let mut contacts: Vec<(EmpireId, FleetId)> = Vec::new();
    for (sw_owner, sw_fid, sx, sy, sweep_power) in sweepers {
        let mut swept_ids = Vec::new();
        for (&mf_id, mf) in &universe.minefields {
            if !is_hostile(universe, mf.owner, sw_owner) || mf.mines == 0 {
                continue;
            }
            if (sx - mf.x).powi(2) + (sy - mf.y).powi(2) <= mf.mines as f32 {
                swept_ids.push(mf_id);
            }
        }
        for mf_id in swept_ids {
            if let Some(mf) = universe.minefields.get_mut(&mf_id) {
                let swept = if mf.mine_type == MineType::SpeedTrap {
                    (sweep_power / 3).max(1)
                } else {
                    sweep_power
                };
                let actual = swept.min(mf.mines);
                if actual > 0 {
                    mf.mines -= actual;
                    *swept_totals.entry((mf.id, sw_owner)).or_insert(0) += actual;
                    if let Some(fid) = sw_fid {
                        contacts.push((mf.owner, fid));
                    }
                }
            }
        }
    }
    for (mf_owner, fid) in contacts {
        universe
            .turn_mine_contacts
            .entry(mf_owner)
            .or_default()
            .insert(fid);
    }

    let mut logs: Vec<(EmpireId, TurnEvent)> = Vec::new();
    for ((mf_id, sw_owner), total_swept) in swept_totals {
        if let Some(mf) = universe.minefields.get(&mf_id) {
            logs.push((
                sw_owner,
                TurnEvent::MinefieldSweptByUs {
                    mine_type: mf.mine_type,
                    x: mf.x,
                    y: mf.y,
                    swept: total_swept,
                    remaining: mf.mines,
                },
            ));
            logs.push((
                mf.owner,
                TurnEvent::MinefieldSweptByEnemy {
                    mine_type: mf.mine_type,
                    x: mf.x,
                    y: mf.y,
                    swept: total_swept,
                    remaining: mf.mines,
                },
            ));
        }
    }
    universe.minefields.retain(|_, mf| mf.mines > 0);
    for (eid, msg) in logs {
        push_log(universe, eid, msg);
    }
}

fn repair_fleets(
    universe: &mut UniverseState,
    moved_fleets: &BTreeSet<FleetId>,
    no_repair_fleets: &BTreeSet<FleetId>,
) {
    let fids: Vec<FleetId> = universe.fleets.keys().copied().collect();
    for fid in fids {
        if no_repair_fleets.contains(&fid) {
            continue;
        }
        let Some(f_snap) = universe.fleets.get(&fid).cloned() else {
            continue;
        };
        if f_snap.armor_damage.is_empty() {
            continue;
        }
        let Some(emp) = universe.empires.get(&f_snap.owner).cloned() else {
            continue;
        };
        let f_key = coord_key(f_snap.x, f_snap.y);
        let orbit_planet = universe
            .planets
            .iter()
            .find(|p| coord_key(p.x, p.y) == f_key);
        let base_pct: u32 = match orbit_planet {
            Some(p)
                if p.owner
                    .is_some_and(|o| same_team(universe, f_snap.owner, o)) =>
            {
                let sb_dock = p.starbase.and_then(|sb_id| {
                    p.owner
                        .and_then(|o| universe.empires.get(&o))
                        .and_then(|sb_emp| sb_emp.designs.iter().find(|d| d.id == sb_id))
                        .map(|d| hull_spec(d.hull).dock_capacity)
                });
                match sb_dock {
                    Some(Some(0)) => 8,                         // OrbitalFort
                    Some(_) => 20, // SpaceDock, OrbitalStarbase, UltraStation, DeathStar
                    None if p.owner == Some(f_snap.owner) => 5, // Own planet without starbase
                    None => 3,     // Teammate planet without starbase
                }
            }
            Some(_) => 3, // Unowned / foreign planet orbit
            None if !moved_fleets.contains(&fid) => 2,
            None => 1,
        };
        let is_mult = if emp.race.prt == Prt::Is { 2 } else { 1 };
        let mut tanker_bonus = 0u32;
        for (&did, &cnt) in &f_snap.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
                match d.hull {
                    HullId::SuperFuelXport => tanker_bonus = tanker_bonus.max(10),
                    HullId::FuelTransport => tanker_bonus = tanker_bonus.max(5),
                    _ => {}
                }
            }
        }
        let repair_pct = (base_pct * is_mult + tanker_bonus).min(100);
        if let Some(f) = universe.fleets.get_mut(&fid) {
            for (&did, dmg) in &mut f.armor_damage {
                let cnt = f.ships.get(&did).copied().unwrap_or(0);
                let max_arm = emp
                    .designs
                    .iter()
                    .find(|d| d.id == did)
                    .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).armor * cnt)
                    .unwrap_or(0);
                if max_arm > 0 && repair_pct > 0 {
                    let repair = ((max_arm * repair_pct).div_ceil(100)).max(1);
                    *dmg = dmg.saturating_sub(repair);
                }
            }
            f.armor_damage.retain(|_, d| *d > 0);
        }
    }
}

pub fn auto_research_next(field: TechField) -> TechField {
    match field {
        TechField::Weapons => TechField::Construction,
        TechField::Construction => TechField::Propulsion,
        TechField::Propulsion => TechField::Energy,
        TechField::Energy => TechField::Electronics,
        TechField::Electronics => TechField::Biotechnology,
        TechField::Biotechnology => TechField::Weapons,
    }
}

#[cfg(test)]
#[path = "turn_tests.rs"]
mod tests;
