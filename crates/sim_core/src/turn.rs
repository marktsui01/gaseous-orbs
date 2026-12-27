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
    fleet_visible_to_empire, pp_packet_scan_range, refresh_all_intel, starbase_cloak_pct,
    visible_fleet_ids_for_empire,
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
    refresh_all_intel(universe);
    refresh_visible_intercept_coords(universe);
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
fn refresh_visible_intercept_coords(universe: &mut UniverseState) {
    let fleet_pos: BTreeMap<FleetId, (f32, f32)> = universe
        .fleets
        .iter()
        .filter(|(_, f)| f.total_ships() > 0)
        .map(|(&fid, f)| (fid, (f.x, f.y)))
        .collect();
    let mut vis_cache: BTreeMap<EmpireId, BTreeSet<FleetId>> = BTreeMap::new();
    let owners: Vec<EmpireId> = universe.empires.keys().copied().collect();
    for owner in owners {
        vis_cache.insert(owner, visible_fleet_ids_for_empire(universe, owner));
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
mod tests {
    use super::*;
    use crate::galaxy::generate_galaxy;
    use crate::rules::{compute_design_stats, starbase_upgrade_cost};
    use crate::state::{
        BuildQueueItem, ComponentId, HullId, ShipDesign, SlotAssignment, TechLevels,
    };

    #[test]
    fn manual_factory_queue_respects_germanium_bottleneck_and_persists_partial() {
        let mut g = generate_galaxy(11, 16, 2);
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.surface = Minerals::new(50, 50, 4); // Only enough Germanium for 1 Factory!
        p.concentrations = Minerals::new(0, 0, 0); // No new mining
        p.queue = vec![BuildQueueItem::new(QueueItemKind::Factory, 3)];

        let mut orders = BTreeMap::new();
        orders.insert(
            1,
            EmpireOrders {
                research_pct: Some(0),
                ..Default::default()
            },
        );
        resolve_turn(&mut g, &orders);

        let p_after = g.planets.iter().find(|p| p.id == pid).unwrap();
        assert_eq!(p_after.factories, 11); // Built 1 Factory from 10->11
        assert_eq!(p_after.queue[0].count, 2);
        // Paid resources toward Factory #2, but blocked on Germanium (0 left!)
        assert_eq!(p_after.surface.germanium, 0);
        assert!(p_after.queue[0].partial_paid.resources > 0);
    }

    #[test]
    fn colonize_order_creates_new_colony_and_research_advances() {
        let mut g = generate_galaxy(21, 18, 2);
        let e1_race = g.empires[&1].race.clone();
        let target_id = g
            .planets
            .iter()
            .find(|p| p.owner.is_none() && crate::rules::planet_habitability(p.env, &e1_race) >= 40)
            .unwrap()
            .id;
        let (tx, ty) = {
            let tp = &g.planets[target_id as usize];
            (tp.x, tp.y)
        };
        let col_fid = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists > 0)
            .unwrap()
            .id;

        // Place colony ship within 1 turn warp-5 jump
        if let Some(f) = g.fleets.get_mut(&col_fid) {
            f.x = (tx - 20.0).max(0.0);
            f.y = ty;
        }
        let mut orders = BTreeMap::new();
        let mut o1 = EmpireOrders {
            research_pct: Some(100),
            ..Default::default()
        };
        o1.fleet_waypoints.insert(
            col_fid,
            vec![Waypoint {
                x: tx,
                y: ty,
                planet_id: Some(target_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        );
        orders.insert(1, o1);

        resolve_turn(&mut g, &orders);
        let tp = &g.planets[target_id as usize];
        assert_eq!(tp.owner, Some(1));
        assert!(tp.population >= 2_500);
        assert!(!g.fleets.contains_key(&col_fid));
    }

    #[test]
    fn apply_orders_ignores_spoofed_partial_paid_and_invalid_designs() {
        let mut g = generate_galaxy(31, 16, 2);
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.surface = Minerals::new(0, 0, 0);
        p.concentrations = Minerals::new(0, 0, 0);
        // Existing item already paid 4 resources.
        p.queue = vec![BuildQueueItem {
            kind: QueueItemKind::Factory,
            count: 2,
            partial_paid: Cost::new(4, 0, 0, 2),
        }];

        let valid_ship_id = g.empires[&1].designs[0].id;
        let sb_id = g.empires[&1]
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase)
            .unwrap()
            .id;

        let mut orders = BTreeMap::new();
        let mut o1 = EmpireOrders::default();
        o1.planet_queues.insert(
            pid,
            vec![
                BuildQueueItem {
                    kind: QueueItemKind::Factory,
                    count: 2,
                    partial_paid: Cost::new(999, 999, 999, 999),
                },
                BuildQueueItem {
                    kind: QueueItemKind::Mine,
                    count: 1,
                    partial_paid: Cost::new(50, 50, 50, 50),
                },
                // Invalid: starbase design queued as Ship + nonexistent design ID
                BuildQueueItem::new(QueueItemKind::Ship(sb_id), 1),
                BuildQueueItem::new(QueueItemKind::Ship(99999), 1),
                BuildQueueItem::new(QueueItemKind::Ship(valid_ship_id), 1),
            ],
        );
        orders.insert(1, o1);

        apply_orders(&mut g, &orders);
        let q = &g.planets.iter().find(|p| p.id == pid).unwrap().queue;
        assert_eq!(q.len(), 3);
        assert_eq!(q[0].kind, QueueItemKind::Factory);
        assert_eq!(q[0].partial_paid, Cost::new(4, 0, 0, 2));
        assert_eq!(q[1].kind, QueueItemKind::Mine);
        assert_eq!(q[1].partial_paid, Cost::zero());
        assert_eq!(q[2].kind, QueueItemKind::Ship(valid_ship_id));
    }

    #[test]
    fn scrap_order_recycles_minerals_to_co_located_planet() {
        let mut g = generate_galaxy(41, 16, 2);
        let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (hx, hy, pid) = (
            g.planets[home_idx].x,
            g.planets[home_idx].y,
            g.planets[home_idx].id,
        );
        let before_surface = g.planets[home_idx].surface;
        let scout_fid = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists == 0)
            .unwrap()
            .id;

        if let Some(f) = g.fleets.get_mut(&scout_fid) {
            f.x = hx;
            f.y = hy;
            f.waypoints = vec![Waypoint {
                x: hx,
                y: hy,
                planet_id: Some(pid),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Scrap,
            }];
        }

        let mut orders = BTreeMap::new();
        orders.insert(1, EmpireOrders::default());
        resolve_turn(&mut g, &orders);

        assert!(!g.fleets.contains_key(&scout_fid));
        let after_surface = g.planets[home_idx].surface;
        assert!(after_surface.ironium > before_surface.ironium);
    }

    #[test]
    fn non_finite_waypoints_sanitized_and_100pct_research_finishes_paid_item() {
        let mut g = generate_galaxy(47, 16, 2);
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.factories = 10;
        p.surface = Minerals::new(10, 10, 4);
        p.concentrations = Minerals::new(0, 0, 0);
        // Resources already paid in full (10), only needs 4 Germanium -> should complete even at 100% research!
        p.queue = vec![BuildQueueItem {
            kind: QueueItemKind::Factory,
            count: 1,
            partial_paid: Cost::new(10, 0, 0, 0),
        }];

        let scout_fid = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists == 0)
            .unwrap()
            .id;

        let mut orders = BTreeMap::new();
        let mut o1 = EmpireOrders {
            research_pct: Some(100),
            ..Default::default()
        };
        o1.fleet_waypoints.insert(
            scout_fid,
            vec![
                Waypoint {
                    x: f32::INFINITY,
                    y: 50.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: 9999.0,
                    y: -50.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 25,
                    task: WaypointTask::None,
                },
            ],
        );
        orders.insert(1, o1);

        resolve_turn(&mut g, &orders);

        let p_after = g.planets.iter().find(|p| p.id == pid).unwrap();
        assert_eq!(p_after.factories, 11);
        assert!(p_after.queue.is_empty());

        let f_after = &g.fleets[&scout_fid];
        assert!(f_after.x.is_finite() && f_after.y.is_finite());
        assert_eq!(f_after.waypoints.len(), 1);
        assert!(f_after.waypoints[0].x <= g.width && f_after.waypoints[0].y >= 0.0);
    }

    #[test]
    fn crowding_cliff_and_overcrowding() {
        let mut g = generate_galaxy(51, 16, 2);
        g.empires.get_mut(&1).unwrap().race.prt = Prt::Ca; // 1M base max_pop
        let ideal = g.empires[&1].race.ideal_env();
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.env = ideal;
        p.original_env = ideal;
        p.population = 200_000; // 20% of 1M cap -> full 15% growth (+30,000)
        resolve_turn(&mut g, &BTreeMap::new());
        let after_low = g.planets.iter().find(|p| p.id == pid).unwrap().population;
        assert_eq!(after_low, 230_000);

        let p2 = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
        p2.population = 800_000; // 80% cap -> strongly throttled by crowding
        resolve_turn(&mut g, &BTreeMap::new());
        let after_high = g.planets.iter().find(|p| p.id == pid).unwrap().population;
        let delta_high = after_high - 800_000;
        assert!(delta_high > 0 && delta_high < 12_000);

        let p3 = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
        p3.population = 1_100_000; // 110% cap -> overcrowding die-off (-4% of 100k excess = -4,000)
        resolve_turn(&mut g, &BTreeMap::new());
        let after_over = g.planets.iter().find(|p| p.id == pid).unwrap().population;
        assert_eq!(after_over, 1_096_000);
    }

    #[test]
    fn leftover_res_funds_research_and_per_field_policy() {
        let mut g = generate_galaxy(52, 16, 2);
        g.empires.get_mut(&1).unwrap().tech = TechLevels::new(1, 1, 1, 1, 1, 0);
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        p.population = 300_000; // 300 pop res + 10 fac res = 310 res (> 260 cost for L2 Propulsion)
        p.factories = 10;
        p.queue.clear();

        let mut orders = BTreeMap::new();
        orders.insert(
            1,
            EmpireOrders {
                research_field: Some(TechField::Propulsion),
                research_pct: Some(0), // 0% tax, yet 100% leftover res goes to research!
                next_research: Some(NextResearchPolicy::Field(TechField::Construction)),
                ..Default::default()
            },
        );
        resolve_turn(&mut g, &orders);

        let emp = &g.empires[&1];
        assert!(
            emp.tech.propulsion >= 2,
            "Propulsion should level from leftover Res"
        );
        assert_eq!(emp.research_field, TechField::Construction);
        assert_eq!(emp.next_research, NextResearchPolicy::SameField);
    }

    #[test]
    fn research_overflow_carries_over_on_policy_switch_and_flushes_stranded() {
        let mut g = generate_galaxy(52, 16, 2);
        {
            let emp = g.empires.get_mut(&1).unwrap();
            emp.tech = TechLevels::new(1, 1, 1, 1, 0, 0);
            emp.research_field = TechField::Electronics;
            emp.next_research = NextResearchPolicy::Field(TechField::Construction);
            emp.research_progress.clear();
        }
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        p.population = 1_000_000;
        p.factories = 100;
        p.queue.clear();

        resolve_turn(&mut g, &BTreeMap::new());

        let emp = &g.empires[&1];
        assert!(
            emp.tech.electronics >= 1,
            "Electronics should have leveled up"
        );
        assert_eq!(emp.research_field, TechField::Construction);
        assert_eq!(
            emp.research_progress
                .get(&TechField::Electronics)
                .copied()
                .unwrap_or(0),
            0,
            "Completed field should not retain stranded overflow RP after policy switch"
        );
        assert!(
            emp.tech.construction > 1
                || emp
                    .research_progress
                    .get(&TechField::Construction)
                    .copied()
                    .unwrap_or(0)
                    > 0,
            "Overflow RP should have carried over into Construction"
        );

        // Also verify pre-existing stranded RP (>100%) in an unfocused field is flushed on turn resolution.
        {
            let emp = g.empires.get_mut(&1).unwrap();
            let el_cur = emp.tech.electronics;
            let needed = tech_level_cost_for_race(
                TechField::Electronics,
                el_cur + 1,
                emp.tech.total(),
                &emp.race,
            );
            emp.research_progress
                .insert(TechField::Electronics, needed + 50);
            emp.research_field = TechField::Construction;
            emp.next_research = NextResearchPolicy::SameField;
        }
        let el_before = g.empires[&1].tech.electronics;
        resolve_turn(&mut g, &BTreeMap::new());
        let emp = &g.empires[&1];
        assert_eq!(
            emp.tech.electronics,
            el_before + 1,
            "Stranded RP above 100% in an unfocused field should level up on turn resolution"
        );
    }

    #[test]
    fn starbase_gating_upgrade_discount_and_defenses() {
        let mut g = generate_galaxy(53, 16, 2);
        let emp_tech = g.empires[&1].tech;
        let sb_old = g.empires[&1].designs[3].clone();
        let sb_new = ShipDesign {
            id: 99,
            name: "Starbase Beta".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::Laser,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::MoleSkinShield,
                    count: 4,
                },
            ],
        };
        let full_sb = compute_design_stats(&sb_new, &emp_tech).cost;
        let upg_sb = starbase_upgrade_cost(Some(&sb_old), &sb_new, &emp_tech);
        assert!(upg_sb.resources < full_sb.resources);

        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.starbase = None; // Remove starbase -> Ship queue must NOT build!
        let ship_id = g.empires[&1].designs[0].id;
        p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(ship_id), 1)];

        let fleets_before = g.fleets.len();
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets.len(), fleets_before);
        assert_eq!(
            g.planets.iter().find(|p| p.id == pid).unwrap().queue.len(),
            1
        );

        // Queue defenses
        let p = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
        p.queue = vec![BuildQueueItem::new(QueueItemKind::Defense, 2)];
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets.iter().find(|p| p.id == pid).unwrap().defenses, 2);
    }

    #[test]
    fn bombs_smart_vs_lbu_and_ground_invasion() {
        let mut g = generate_galaxy(54, 16, 2);
        let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        g.planets[e2_idx].population = 10_000;
        g.planets[e2_idx].mines = 20;
        g.planets[e2_idx].factories = 15;
        g.planets[e2_idx].defenses = 25;
        g.planets[e2_idx].starbase = None;

        // Ground invasion with 25,000 colonists beats 10,000 defended by 25 defenses -> captures mines/factories intact!
        resolve_ground_invasion(&mut g, 1, e2_idx, 25_000);
        assert_eq!(g.planets[e2_idx].owner, Some(1));
        assert_eq!(g.planets[e2_idx].mines, 20);
        assert_eq!(g.planets[e2_idx].factories, 15);
    }

    #[test]
    fn small_colony_depletion_accumulator() {
        let mut g = generate_galaxy(56, 16, 2);
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.population = 20_000;
        p.mines = 10;
        p.concentrations = Minerals::new(50, 50, 50); // 12,500 / 50 = 250 mine-years per -1%
        p.mining_depletion_accum = Minerals::new(245, 0, 0); // +10 => 255 -> depletes Ironium by 1%, remainder 5
        p.queue.clear();

        resolve_turn(&mut g, &BTreeMap::new());
        let p_after = g.planets.iter().find(|p| p.id == pid).unwrap();
        assert_eq!(p_after.concentrations.ironium, 49);
        assert_eq!(p_after.mining_depletion_accum.ironium, 5);
    }

    #[test]
    fn mining_depletion_defects_fixed_mine_years_hw_floor_and_multidrop() {
        // 1. mine_output independence: 10 vs 25 output with 250 mines at conc=50 both drop 50->49 (accum=0),
        //    while output=25 extracts 312 kT vs 125 kT (2.5x).
        let (mut c10, mut a10) = (50, 0);
        let (mut c25, mut a25) = (50, 0);
        let amt10 = extract_and_deplete_mineral(&mut c10, &mut a10, 250, 10, false);
        let amt25 = extract_and_deplete_mineral(&mut c25, &mut a25, 250, 25, false);
        assert_eq!(amt10, 125);
        assert_eq!(amt25, 312);
        assert_eq!((c10, a10), (49, 0));
        assert_eq!((c25, a25), (49, 0));

        // 2. Homeworld floor stops stored conc at 30 and resets accum to 0; non-HW resets accum to 0 at 1.
        let (mut hw_c, mut hw_a) = (31, 400);
        let hw_amt = extract_and_deplete_mineral(&mut hw_c, &mut hw_a, 5_000, 10, true);
        assert_eq!(hw_amt, 1550);
        assert_eq!((hw_c, hw_a), (30, 0));
        let hw_amt2 = extract_and_deplete_mineral(&mut hw_c, &mut hw_a, 5_000, 10, true);
        assert_eq!(hw_amt2, 1500);
        assert_eq!((hw_c, hw_a), (30, 0));

        let (mut col_c, mut col_a) = (2, 100);
        let col_amt = extract_and_deplete_mineral(&mut col_c, &mut col_a, 10_000, 10, false);
        assert_eq!(col_amt, 200);
        assert_eq!((col_c, col_a), (1, 0));
        let col_amt2 = extract_and_deplete_mineral(&mut col_c, &mut col_a, 10_000, 10, false);
        assert_eq!(col_amt2, 100);
        assert_eq!((col_c, col_a), (1, 0));

        // 3. Multi-drop step-by-step recalculation: 2,000 mines at conc=10 drops 10->9 with accum=750
        //    (threshold@10 = 1,250, threshold@9 = 1,388; 1,250 + 1,388 = 2,638 > 2,000).
        let (mut mc, mut ma) = (10, 0);
        let m_amt = extract_and_deplete_mineral(&mut mc, &mut ma, 2_000, 10, false);
        assert_eq!(m_amt, 200);
        assert_eq!((mc, ma), (9, 750));

        // 4. Remote mining via resolve_turn accumulates total_rate mine-years, stops HW at 30, zeroes accum.
        let mut g = generate_galaxy(58, 16, 2);
        let hw_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (hw_id, hwx, hwy) = {
            let hw = &mut g.planets[hw_idx];
            hw.concentrations = Minerals::new(31, 30, 50);
            hw.mining_depletion_accum = Minerals::new(0, 99, 0);
            hw.surface = Minerals::zero();
            hw.population = 0;
            hw.mines = 0;
            hw.owner = None;
            (hw.id, hw.x, hw.y)
        };
        let miner_design = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "TestMiner".into(),
                hull: HullId::MiniMiner,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::RoboMiniMiner,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::RoboMiniMiner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        let rate_per_ship =
            compute_design_stats_for_race(&miner_design, &g.empires[&1].tech, &g.empires[&1].race)
                .mining_rate;
        assert!(rate_per_ship > 0);
        let ship_count = (500 / rate_per_ship).max(1);
        g.fleets.insert(
            9901,
            Fleet {
                id: 9901,
                name: "HWTestMiner".into(),
                owner: 1,
                x: hwx,
                y: hwy,
                ships: [(miner_design.id, ship_count)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hwx,
                    y: hwy,
                    planet_id: Some(hw_id),
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::RemoteMine,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        let hw_after = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        assert_eq!(
            hw_after.concentrations.ironium, 30,
            "HW ironium must stop at 30"
        );
        assert_eq!(
            hw_after.mining_depletion_accum.ironium, 0,
            "HW accum must reset at floor 30"
        );
        assert_eq!(
            hw_after.concentrations.boranium, 30,
            "HW boranium must stay at 30"
        );
        assert_eq!(
            hw_after.mining_depletion_accum.boranium, 0,
            "HW accum must reset when already at floor"
        );
        assert_eq!(
            hw_after.concentrations.germanium, 49,
            "500+ mine-years at conc=50 drops 50->49"
        );
    }

    #[test]
    fn merge_split_cargo_transfer_and_ground_invasion() {
        let mut g = generate_galaxy(57, 16, 2);
        let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (hx, hy, pid) = (
            g.planets[home_idx].x,
            g.planets[home_idx].y,
            g.planets[home_idx].id,
        );
        let freighter_id = g.empires[&1].designs[2].id; // Medium Freighter (200 kT)
        spawn_ship_at_planet(&mut g, 1, pid, freighter_id, 1);
        spawn_ship_at_planet(&mut g, 1, pid, freighter_id, 1);

        let f_ids: Vec<FleetId> = g
            .fleets
            .values()
            .filter(|f| f.owner == 1 && f.ships.contains_key(&freighter_id))
            .map(|f| f.id)
            .collect();
        assert_eq!(f_ids.len(), 2);

        // Merge second freighter into first -> 2 freighters (400 kT capacity)
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::Merge {
                source_fleet_id: f_ids[1],
                target_fleet_id: f_ids[0],
            },
        )
        .unwrap();
        assert!(!g.fleets.contains_key(&f_ids[1]));
        assert_eq!(g.fleets[&f_ids[0]].ships[&freighter_id], 2);

        // Load 50 Germanium and 10,000 colonists (100 kT) from homeworld
        let germ_before = g.planets[home_idx].surface.germanium;
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: f_ids[0],
                planet_id: pid,
                ironium: 0,
                boranium: 0,
                germanium: 50,
                colonists: 10_000,
            },
        )
        .unwrap();
        assert_eq!(g.planets[home_idx].surface.germanium, germ_before - 50);
        assert_eq!(g.fleets[&f_ids[0]].cargo_minerals.germanium, 50);
        assert_eq!(g.fleets[&f_ids[0]].cargo_colonists, 10_000);

        // Split 1 freighter + 20 Germanium off into new fleet
        let mut sp_ships = BTreeMap::new();
        sp_ships.insert(freighter_id, 1);
        let split_fid = apply_fleet_op(
            &mut g,
            1,
            &FleetOp::Split {
                source_fleet_id: f_ids[0],
                ships: sp_ships,
                cargo_colonists: 0,
                cargo_minerals: Minerals::new(0, 0, 20),
                new_name: Some("Germ Shuttle".into()),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(g.fleets[&split_fid].name, "Germ Shuttle");
        assert_eq!(g.fleets[&split_fid].cargo_minerals.germanium, 20);
        assert_eq!(g.fleets[&f_ids[0]].cargo_minerals.germanium, 30);

        // Test Ground Invasion via CargoTransfer waypoint on undefended enemy world
        let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let (ex, ey, eid) = (
            g.planets[e2_idx].x,
            g.planets[e2_idx].y,
            g.planets[e2_idx].id,
        );
        g.planets[e2_idx].population = 4_000;
        g.planets[e2_idx].starbase = None;
        g.planets[e2_idx].factories = 12;
        if let Some(f) = g.fleets.get_mut(&f_ids[0]) {
            f.x = hx;
            f.y = hy;
            f.x = ex;
            f.y = ey;
            f.waypoints = vec![Waypoint {
                x: ex,
                y: ey,
                planet_id: Some(eid),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::CargoTransfer {
                    ironium: 0,
                    boranium: 0,
                    germanium: 0,
                    colonists: -10_000,
                },
            }];
        }
        // Clear other fleets at e2 so no battle occurs before invasion
        let f_keep = f_ids[0];
        g.fleets.retain(|&id, f| f.owner == 1 || id == f_keep);
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[e2_idx].owner, Some(1));
        assert_eq!(g.planets[e2_idx].factories, 12);
    }

    #[test]
    fn two_pass_intercept_tracks_moving_fleet() {
        let mut g = generate_galaxy(58, 16, 2);
        let scout1 = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists == 0)
            .unwrap()
            .id;
        let scout2 = g
            .fleets
            .values()
            .find(|f| f.owner == 2 && f.cargo_colonists == 0)
            .unwrap()
            .id;

        if let Some(f2) = g.fleets.get_mut(&scout2) {
            f2.x = 100.0;
            f2.y = 100.0;
            f2.waypoints = vec![Waypoint {
                x: 120.0,
                y: 100.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }];
        }
        if let Some(f1) = g.fleets.get_mut(&scout1) {
            f1.x = 100.0;
            f1.y = 110.0;
            f1.waypoints = vec![Waypoint {
                x: 100.0,
                y: 100.0,
                planet_id: None,
                target_fleet_id: Some(scout2),
                warp: 5,
                task: WaypointTask::None,
            }];
        }

        move_fleets(&mut g);
        // f2 moved to (120, 100); f1 (warp 5 => 25 ly/yr) intercepts f2 cleanly at (120, 100)!
        assert!((g.fleets[&scout2].x - 120.0).abs() < 0.01);
        assert!((g.fleets[&scout1].x - 120.0).abs() < 0.01);
        assert!((g.fleets[&scout1].y - 100.0).abs() < 0.01);
    }

    #[test]
    fn starbase_does_not_initiate_against_unarmed_scout() {
        let mut g = generate_galaxy(59, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            assert!(hp.starbase.is_some());
            (hp.x, hp.y)
        };
        // Leave only Empire 2's unarmed scout over Empire 1's armed Starbase
        let e2_scout = g
            .fleets
            .values()
            .find(|f| f.owner == 2 && f.cargo_colonists == 0)
            .unwrap()
            .id;
        g.fleets.retain(|&id, _| id == e2_scout);
        if let Some(f) = g.fleets.get_mut(&e2_scout) {
            f.x = hx;
            f.y = hy;
            f.waypoints.clear();
        }
        let replays = resolve_turn(&mut g, &BTreeMap::new());
        assert!(replays.is_empty(), "Starbase must not ambush unarmed scout");
        assert!(g.fleets.contains_key(&e2_scout));
    }

    #[test]
    fn persistent_armor_damage_and_starbase_repair() {
        let mut g = generate_galaxy(60, 16, 2);
        let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (hx, hy, pid) = (
            g.planets[home_idx].x,
            g.planets[home_idx].y,
            g.planets[home_idx].id,
        );
        let ship_id = g.empires[&1].designs[0].id;
        spawn_ship_at_planet(&mut g, 1, pid, ship_id, 1);
        let fid = g
            .fleets
            .values()
            .filter(|f| f.owner == 1)
            .map(|f| f.id)
            .max()
            .unwrap();

        // Inject 10 armor damage while stopped in deep space -> repairs 2% (10 -> 9 on 20-armor Scout)
        if let Some(f) = g.fleets.get_mut(&fid) {
            f.x = 1.0;
            f.y = 1.0;
            f.waypoints.clear();
            f.armor_damage.insert(ship_id, 10);
        }
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets[&fid].armor_damage[&ship_id], 9);

        // Move back to homeworld with OrbitalStarbase -> repairs 20%/yr (4 HP/yr on 20-armor Scout: 9 -> 5 -> 1 -> 0)
        if let Some(f) = g.fleets.get_mut(&fid) {
            f.x = hx;
            f.y = hy;
        }
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets[&fid].armor_damage[&ship_id], 5);
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets[&fid].armor_damage[&ship_id], 1);
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(g.fleets[&fid].armor_damage.is_empty());
    }

    #[test]
    fn audit_fixes_split_cap_i32_min_and_unscanned_intercept() {
        let mut g = generate_galaxy(61, 16, 2);
        let scout1 = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists == 0)
            .unwrap()
            .id;
        let col1 = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists > 0)
            .unwrap()
            .id;
        let col_did = *g.fleets[&col1].ships.keys().next().unwrap();
        let home_id = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
        let e2_far = g
            .fleets
            .values()
            .find(|f| f.owner == 2 && f.cargo_colonists == 0)
            .unwrap()
            .id;

        // 1. Merge Scout + Colony Ship (colony carries 2500 col = 25 kT), then try splitting Colony Ship out
        // leaving Scout (0 kT cap) with the colonists -> MUST return Err!
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::Merge {
                source_fleet_id: scout1,
                target_fleet_id: col1,
            },
        )
        .unwrap();
        let mut mv = BTreeMap::new();
        mv.insert(col_did, 1);
        let err = apply_fleet_op(
            &mut g,
            1,
            &FleetOp::Split {
                source_fleet_id: col1,
                ships: mv,
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                new_name: None,
            },
        );
        assert!(
            err.is_err(),
            "Cannot leave source fleet over cargo capacity"
        );

        // 2. TransferCargo with i32::MIN must not panic and safely unloads all available cargo
        let res = apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: col1,
                planet_id: home_id,
                ironium: i32::MIN,
                boranium: i32::MIN,
                germanium: i32::MIN,
                colonists: i32::MIN,
            },
        );
        assert!(res.is_ok());
        assert_eq!(g.fleets[&col1].cargo_colonists, 0);

        // 3. Ordering intercept of unscanned enemy fleet across map clears target_fleet_id
        if let Some(f2) = g.fleets.get_mut(&e2_far) {
            f2.x = 500.0;
            f2.y = 500.0;
        }
        let mut ord = EmpireOrders::default();
        ord.fleet_waypoints.insert(
            col1,
            vec![Waypoint {
                x: 50.0,
                y: 50.0,
                planet_id: None,
                target_fleet_id: Some(e2_far),
                warp: 5,
                task: WaypointTask::None,
            }],
        );
        let mut all_ord = BTreeMap::new();
        all_ord.insert(1, ord);
        apply_orders(&mut g, &all_ord);
        assert_eq!(g.fleets[&col1].waypoints[0].target_fleet_id, None);
    }

    #[test]
    fn mine_laying_closest_merge_decay_hits_and_sweeping() {
        let mut g = generate_galaxy(62, 16, 2);
        for eid in [1, 2] {
            if let Some(emp) = g.empires.get_mut(&eid) {
                emp.tech = crate::state::TechLevels::new(10, 14, 10, 10, 10, 10);
            }
        }
        let ml_design = add_design_to_empire(
            &mut g,
            1,
            crate::state::ShipDesign {
                id: 0,
                name: "Minelayer".into(),
                hull: crate::state::HullId::Scout,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: crate::state::ComponentId::QuickJump5,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 2,
                        component: crate::state::ComponentId::MineDispenser50,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();

        let ml_fid = 801;
        g.fleets.insert(
            ml_fid,
            Fleet {
                id: ml_fid,
                name: "ML-1".into(),
                owner: 1,
                x: 200.0,
                y: 200.0,
                ships: [(ml_design.id, 10)].into_iter().collect(), // 500 mines/yr
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 2000,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 200.0,
                    y: 200.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::LayMines { pct: 100 },
                }],
            },
        );

        // Stationary minelayer lays 500 mines then decays 2% (10 mines) -> 490 mines
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.minefields.len(), 1);
        let mf_id = *g.minefields.keys().next().unwrap();
        assert_eq!(g.minefields[&mf_id].mines, 490);

        // Turn 2: expands existing overlapping field (+500 = 990, minus 2% = 971 mines)
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.minefields.len(), 1);
        assert_eq!(g.minefields[&mf_id].mines, 971);

        // Add SpeedTrap field + sweeper inside with allow_mine_sweep: false (no sweep!) then true (sweeps at 1/3x!)
        let gatling_design = add_design_to_empire(
            &mut g,
            2,
            crate::state::ShipDesign {
                id: 0,
                name: "Sweeper".into(),
                hull: crate::state::HullId::Frigate,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::GatlingLaser, // dmg 31, eff_r=4 -> 31*16 = 496 sweep power
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        g.fleets.insert(
            802,
            Fleet {
                id: 802,
                name: "Sweep-2".into(),
                owner: 2,
                x: 200.0,
                y: 200.0,
                ships: [(gatling_design.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 2000,
                repeat_orders: false,
                battle_plan: BattlePlan {
                    allow_mine_sweep: false,
                    ..BattlePlan::default()
                },
                waypoints: vec![],
            },
        );
        // Park at 200,200? Wait: ml_fid is at 200,200 (unarmed, so no battle!). Check silent running!
        let before_silent = g.minefields[&mf_id].mines;
        // Stop minelayer first
        g.fleets.get_mut(&ml_fid).unwrap().waypoints.clear();
        resolve_turn(&mut g, &BTreeMap::new());
        // Only 2% decay (971 - 19 = 952), no sweep!
        assert_eq!(
            g.minefields[&mf_id].mines,
            before_silent - (before_silent * 2 / 100)
        );

        // Now turn allow_mine_sweep: true -> sweeps 496 mines on top of decay!
        let pre_sweep = g.minefields[&mf_id].mines;
        g.fleets.get_mut(&802).unwrap().battle_plan.allow_mine_sweep = true;
        resolve_turn(&mut g, &BTreeMap::new());
        let after_decay = pre_sweep - (pre_sweep * 2 / 100).max(10);
        assert_eq!(g.minefields[&mf_id].mines, after_decay.saturating_sub(496));

        // Now launch a huge Emp 1 Standard minefield (2500 mines = rad 50) at (300,300)
        // and send an Emp 2 TransGalactic Warp-9 fleet across (260,300)->(340,300) at Warp 9.
        g.minefields.insert(
            99,
            Minefield {
                id: 99,
                owner: 1,
                x: 300.0,
                y: 300.0,
                mine_type: MineType::Standard,
                mines: 2500,
            },
        );
        if let Some(emp2) = g.empires.get_mut(&2) {
            emp2.tech = crate::state::TechLevels::new(10, 10, 10, 10, 10, 10);
        }
        let runner_d = add_design_to_empire(
            &mut g,
            2,
            crate::state::ShipDesign {
                id: 0,
                name: "Fast Runner".into(),
                hull: crate::state::HullId::Frigate,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::MoleSkinShield,
                        count: 2,
                    },
                ],
            },
        )
        .unwrap();
        g.fleets.insert(
            803,
            Fleet {
                id: 803,
                name: "Runner".into(),
                owner: 2,
                x: 260.0,
                y: 300.0,
                ships: [(runner_d.id, 1)].into_iter().collect(), // 50 shields, 60 armor; min hit 500 -> 250 shd + 250 arm! Wait: 6 Frigates survive with damage!
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 2000,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 340.0,
                    y: 300.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 9,
                    task: WaypointTask::None,
                }],
            },
        );
        g.fleets.get_mut(&803).unwrap().ships.insert(runner_d.id, 6);
        let m_before = g.minefields[&99].mines;
        resolve_turn(&mut g, &BTreeMap::new());
        // With 80 ly inside 1.5%/ly minefield (Warp 9 over Safe Warp 4 = 5 * 0.3% = 1.5%/ly), hit is ~70%+;
        // if hit occurred, runner stopped before 340, took armor damage/kills, and removed mines!
        if g.fleets.get(&803).map(|f| f.x < 339.9).unwrap_or(true) {
            assert!(g.minefields[&99].mines < m_before);
        }
    }

    #[test]
    fn fuel_warp2_out_of_fuel_ramscoop_radiating_and_transfer_fuel() {
        let mut g = generate_galaxy(71, 16, 2);
        if let Some(emp) = g.empires.get_mut(&1) {
            emp.tech = crate::state::TechLevels::new(10, 10, 10, 10, 10, 10);
        }
        // Check Privateer fuel curve math: 65 base + 250 cap + ... -> test estimate_ship_fuel directly
        // TransGalacticDrive W9 eff=100%, W10 eff=120%: 100kT ship flying 81 ly at W9 uses ceil(100*100*81/20000) = 41 mg
        assert_eq!(estimate_ship_fuel(100, 100, 81.0), 41);

        // Build Radiating Hydro-Ram Scout carrying colonists? Use SmallFreighter (70 cap) + RadiatingHydroRam (free W6)!
        let rad_freighter = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Rad Freighter".into(),
                hull: HullId::SmallFreighter,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::RadiatingHydroRam,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::FuelTank,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        let st_rad = compute_design_stats(&rad_freighter, &g.empires[&1].tech);
        assert_eq!(st_rad.fuel_capacity, 130 + 250);
        assert_eq!(st_rad.free_warp, 6);
        assert!(st_rad.is_ramscoop);
        assert!(st_rad.is_radiating);

        g.fleets.insert(
            910,
            Fleet {
                id: 910,
                name: "Rad-Cargo".into(),
                owner: 1,
                x: 10.0,
                y: 10.0,
                ships: [(rad_freighter.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 1000,
                cargo_minerals: Minerals::zero(),
                fuel: 10, // Only 10 mg, flies at W4 <= free W6 -> generates fuel and kills half colonists!
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 26.0,
                    y: 10.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 4, // dist 16 == 4^2 -> moves all 16 ly with 0 fuel burned + generates 10*(6-4) = +20 mg!
                    task: WaypointTask::None,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert!((g.fleets[&910].x - 26.0).abs() < 0.1);
        assert_eq!(g.fleets[&910].fuel, 30); // 10 + 20 generated
        assert_eq!(g.fleets[&910].cargo_colonists, 500); // 50% radiation mortality

        // Out-of-fuel test on standard QuickJump5 Scout (20 kT mass with FuelTank, W5=100% eff -> 25 ly uses 3 mg)
        let scout1 = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.cargo_colonists == 0)
            .unwrap()
            .id;
        if let Some(f) = g.fleets.get_mut(&scout1) {
            f.x = 10.0;
            f.y = 50.0;
            f.fuel = 1; // W5 full 25 ly needs ceil(20*100*25/20000) = 3 mg -> partial powered + coast at W1!
            f.waypoints = vec![Waypoint {
                x: 50.0,
                y: 50.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }];
        }
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets[&scout1].fuel, 0);
        // Moved partial W5 + W1 coast (stopped around ~19 ly from x=10, NOT 35.0 or 50.0)!
        assert!(g.fleets[&scout1].x > 16.0 && g.fleets[&scout1].x < 26.0);

        // Co-located TransferFuel test
        g.fleets.insert(
            911,
            Fleet {
                id: 911,
                name: "Tanker".into(),
                owner: 1,
                x: g.fleets[&scout1].x,
                y: g.fleets[&scout1].y,
                ships: [(rad_freighter.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferFuel {
                source_fleet_id: 911,
                target_fleet_id: scout1,
                amount: 30,
            },
        )
        .unwrap();
        assert_eq!(g.fleets[&scout1].fuel, 30);
        assert_eq!(g.fleets[&911].fuel, 170);
    }

    #[test]
    fn transport_order_modes_repeat_orders_patrol_and_route() {
        let mut g = generate_galaxy(72, 16, 2);
        let owned_p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let pid_a = g.planets[owned_p_idx].id;
        let (ax, ay) = (g.planets[owned_p_idx].x, g.planets[owned_p_idx].y);

        // Claim a 2nd nearby world for Emp 1 within 16 ly (W4 = 16 ly)
        let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let pid_b = g.planets[p2_idx].id;
        g.planets[p2_idx].x = ax + 16.0;
        g.planets[p2_idx].y = ay;
        g.planets[p2_idx].owner = Some(1);
        g.planets[p2_idx].population = 10_000;
        g.planets[p2_idx].surface = Minerals::new(200, 0, 0);
        g.planets[owned_p_idx].surface = Minerals::new(300, 0, 0);

        let fr_d = g.empires[&1].designs[2].id; // MediumFreighter (200 cap, 450 fuel)
        g.fleets.insert(
            920,
            Fleet {
                id: 920,
                name: "Shuttle".into(),
                owner: 1,
                x: ax,
                y: ay,
                ships: [(fr_d, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 450,
                repeat_orders: true,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: ax,
                        y: ay,
                        planet_id: Some(pid_a),
                        target_fleet_id: None,
                        warp: 4,
                        // Keep at least 250 Ironium at A -> loads up to 50 Ironium (plus mining)!
                        task: WaypointTask::Transport(TransportOrder {
                            ironium: CargoAction::SetWaypointTo(250),
                            ..Default::default()
                        }),
                    },
                    Waypoint {
                        x: ax + 16.0,
                        y: ay,
                        planet_id: Some(pid_b),
                        target_fleet_id: None,
                        warp: 4,
                        task: WaypointTask::Transport(TransportOrder {
                            ironium: CargoAction::UnloadAll,
                            ..Default::default()
                        }),
                    },
                ],
            },
        );
        // Turn 1: WP0 runs (loads excess >250 from A = 50 I), rotates [B, A], flies 16 ly to B, arrives at B -> WP1 UnloadAll runs at B!
        resolve_turn(&mut g, &BTreeMap::new());
        let sh = &g.fleets[&920];
        assert!((sh.x - (ax + 16.0)).abs() < 0.1);
        assert_eq!(sh.cargo_minerals.ironium, 0);
        assert!(g.planets[p2_idx].surface.ironium >= 250);
        assert_eq!(sh.waypoints.len(), 2); // Rotated back to [A, B]!

        // Route chaining test on Planet B -> Planet A
        g.planets[p2_idx].route_target = Some(pid_a);
        let scout_did = g.empires[&1].designs[0].id;
        spawn_ship_at_planet(&mut g, 1, pid_b, scout_did, 1);
        let spawned_fid = g.next_fleet_id - 1;
        assert_eq!(
            g.fleets[&spawned_fid].waypoints[0].task,
            WaypointTask::Route
        );
        assert_eq!(g.fleets[&spawned_fid].waypoints[0].planet_id, Some(pid_a));
    }

    #[test]
    fn mass_driver_dual_bonus_decay_kinetic_impact_wp0_dodge_and_point_blank() {
        let mut g = generate_galaxy(73, 16, 2);
        for eid in [1, 2] {
            if let Some(emp) = g.empires.get_mut(&eid) {
                emp.tech = crate::state::TechLevels::new(15, 10, 10, 10, 10, 10);
            }
        }
        // Build Dual Super Driver 7 Starbase (+1 -> effective Warp 8!)
        let dual_sb = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Dual Driver SB".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![
                    SlotAssignment {
                        slot_index: 10,
                        component: ComponentId::SuperDriver7,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 11,
                        component: ComponentId::SuperDriver7,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        let st_sb = compute_design_stats(&dual_sb, &g.empires[&1].tech);
        assert_eq!(st_sb.driver_warp, 8);

        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let pid1 = g.planets[p1_idx].id;
        let pid2 = g.planets[p2_idx].id;
        let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);
        // Put enemy Planet 2 at point-blank distance 50 ly (Warp 11 overfling: 0.5 * 11^2 = 60.5 ly -> hits SAME TURN!).
        g.planets[p2_idx].x = x1 + 50.0;
        g.planets[p2_idx].y = y1;
        g.planets[p2_idx].starbase = None;
        g.planets[p2_idx].defenses = 0;
        g.planets[p2_idx].population = 10_000;

        g.planets[p1_idx].starbase = Some(dual_sb.id);
        g.planets[p1_idx].surface = Minerals::new(1000, 1000, 1000);
        g.planets[p1_idx].population = 500_000;
        g.planets[p1_idx].factories = 100;
        g.planets[p1_idx].packet_dest = Some(pid2);
        g.planets[p1_idx].packet_warp = 11; // Overflung +3 over Warp 8 -> 50%/yr decay * 0.413 yr!
        g.planets[p1_idx].queue = vec![BuildQueueItem::new(QueueItemKind::PacketIronium, 3)]; // 300 kT launched same turn

        let mut ord = BTreeMap::new();
        ord.insert(
            1,
            EmpireOrders {
                research_pct: Some(0),
                ..Default::default()
            },
        );
        resolve_turn(&mut g, &ord);
        // Point-blank Warp 11 packet hits Emp 2 same turn and wipes out the 10k colony!
        assert_eq!(g.planets[p2_idx].population, 0);
        assert_eq!(g.planets[p2_idx].owner, None);
        assert!(g.packets.is_empty());

        // Test Waypoint-0 colonist dodge before incoming prior-turn packet impacts!
        let p1_pop_before = g.planets[p1_idx].population;
        g.planets[p1_idx].starbase = None; // Unprotected!
        g.planets[p1_idx].defenses = 0;
        g.planets[p1_idx].population = 20_000;
        let fr_d = g.empires[&1].designs[2].id;
        g.fleets.insert(
            930,
            Fleet {
                id: 930,
                name: "Evac Ship".into(),
                owner: 1,
                x: x1,
                y: y1,
                ships: [(fr_d, 1)].into_iter().collect(), // 200 cap = 20,000 col
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 450,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: x1,
                    y: y1,
                    planet_id: Some(pid1),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Transport(TransportOrder {
                        colonists: CargoAction::LoadAll,
                        ..Default::default()
                    }),
                }],
            },
        );
        // Enemy incoming Warp 10 packet 20 ly away -> strikes after Waypoint-0 evac!
        g.packets.insert(
            900,
            MineralPacket {
                id: 900,
                owner: 2,
                x: x1 + 20.0,
                y: y1,
                dest_planet_id: pid1,
                warp: 10,
                safe_warp: 10,
                minerals: Minerals::new(500, 0, 0),
            },
        );
        let _ = p1_pop_before;
        resolve_turn(&mut g, &BTreeMap::new());
        // Evac ship saved 19,000 colonists on Waypoint-0 BEFORE the packet wiped the remaining 1,000!
        assert_eq!(g.fleets[&930].cargo_colonists, 19_000);
        assert_eq!(g.planets[p1_idx].population, 0);
    }

    #[test]
    fn audit_fixes_repeat_none_waypoints_and_cargo_fuel_clamp_on_losses() {
        let mut g = generate_galaxy(88, 16, 2);
        let p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (px, py) = (g.planets[p_idx].x, g.planets[p_idx].y);
        let fr_d = g.empires[&1].designs[2].id; // MediumFreighter: 200 cargo, 450 fuel

        // 1. Repeat orders on WaypointTask::None loop [A(px,py), B(px+10,py)] rotates A to end without dropping
        g.fleets.insert(
            940,
            Fleet {
                id: 940,
                name: "Patrol Loop".into(),
                owner: 1,
                x: px,
                y: py,
                ships: [(fr_d, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 10_000,
                cargo_minerals: Minerals::new(300, 0, 0),
                fuel: 900,
                repeat_orders: true,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: px,
                        y: py,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: px + 10.0,
                        y: py,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    },
                ],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        let fl = &g.fleets[&940];
        assert_eq!(fl.waypoints.len(), 2);
        assert!((fl.x - (px + 10.0)).abs() < 0.01);
        assert!((fl.waypoints[0].x - px).abs() < 0.01);

        // 2. Clamp cargo & fuel cleanly if one of the 2 Freighters is destroyed
        let emp1 = g.empires[&1].clone();
        let f_mut = g.fleets.get_mut(&940).unwrap();
        f_mut.ships.insert(fr_d, 1);
        clamp_fleet_cargo_and_fuel(f_mut, &emp1);
        assert_eq!(f_mut.fuel, 450);
        assert!(fleet_used_cargo(f_mut) <= fleet_cargo_capacity(f_mut, &emp1));
    }

    #[test]
    fn colony_ship_spawns_unloaded_requires_100_colonists_and_lands_exact_count() {
        let mut g = generate_galaxy(55, 16, 2);
        let p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let home_id = g.planets[p_idx].id;
        let (hx, hy) = (g.planets[p_idx].x, g.planets[p_idx].y);
        let target_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let target_id = g.planets[target_idx].id;
        let (tx, ty) = (hx + 10.0, hy);
        g.planets[target_idx].x = tx;
        g.planets[target_idx].y = ty;

        // Clear enemy starter ships to avoid interference and give home plenty of resources
        g.fleets.retain(|_, f| f.owner == 1);
        g.planets[p_idx].factories = 30;
        g.planets[p_idx].population = 50_000;
        g.planets[p_idx].surface = Minerals::new(500, 500, 500);
        let col_did = g.empires[&1].designs[1].id; // Santa Maria ColonyShip

        let mut orders = BTreeMap::new();
        let mut o1 = EmpireOrders {
            research_pct: Some(0),
            ..Default::default()
        };
        o1.planet_queues.insert(
            home_id,
            vec![BuildQueueItem::new(QueueItemKind::Ship(col_did), 1)],
        );
        orders.insert(1, o1);
        resolve_turn(&mut g, &orders);

        // Built Colony Ship spawns UNLOADED (0 colonists) without draining homeworld pop
        let built_fid = g
            .fleets
            .values()
            .filter(|f| f.owner == 1 && f.ships.contains_key(&col_did))
            .map(|f| f.id)
            .max()
            .expect("built colony ship");
        assert!(built_fid > 2);
        assert_eq!(g.fleets[&built_fid].cargo_colonists, 0);
        assert!(g.planets[p_idx].population >= 50_000);

        // Sending an empty Colony Ship (0 colonists) or < 100 colonists fails to colonize
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: built_fid,
                planet_id: home_id,
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: 50,
            },
        )
        .unwrap();
        assert_eq!(g.fleets[&built_fid].cargo_colonists, 50);

        let mut orders2 = BTreeMap::new();
        let mut o2 = EmpireOrders::default();
        o2.fleet_waypoints.insert(
            built_fid,
            vec![Waypoint {
                x: tx,
                y: ty,
                planet_id: Some(target_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        );
        orders2.insert(1, o2);
        resolve_turn(&mut g, &orders2);

        // Target remains unowned and Colony Ship survives in orbit
        assert_eq!(g.planets[target_idx].owner, None);
        assert!(g.fleets.contains_key(&built_fid));

        // Return home, load 650 more colonists (total 700), and colonize -> exact 700 landed!
        let f_mut = g.fleets.get_mut(&built_fid).unwrap();
        f_mut.x = hx;
        f_mut.y = hy;
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: built_fid,
                planet_id: home_id,
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: 650,
            },
        )
        .unwrap();
        assert_eq!(g.fleets[&built_fid].cargo_colonists, 700);
        resolve_turn(&mut g, &orders2);

        assert_eq!(g.planets[target_idx].owner, Some(1));
        assert!(
            g.turn_logs[&1]
                .iter()
                .any(|ev| crate::turn_log::format_turn_event(&g, 1, ev)
                    .contains("with 700 colonists"))
        );
        assert!(
            g.planets[target_idx].population >= 700 && g.planets[target_idx].population < 1_000
        );
        assert!(!g.fleets.contains_key(&built_fid));
    }

    #[test]
    fn log_history_persists_across_turns_and_logs_scout_surveys() {
        let mut g = generate_galaxy(56, 16, 2);
        let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (hx, hy) = (g.planets[home_idx].x, g.planets[home_idx].y);
        let target_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let target_id = g.planets[target_idx].id;
        let target_name = g.planets[target_idx].name.clone();
        let e1_race = g.empires[&1].race.clone();
        let (tx, ty) = (hx + 20.0, hy);
        g.planets[target_idx].x = tx;
        g.planets[target_idx].y = ty;
        let t_env = crate::rules::env_for_approx_hab(72, &e1_race);
        g.planets[target_idx].env = t_env;
        g.planets[target_idx].original_env = t_env;
        g.empires
            .get_mut(&1)
            .unwrap()
            .planet_intel
            .remove(&target_id);

        let scout_did = g.empires[&1].designs[0].id;
        let scout_fid = g
            .fleets
            .values()
            .find(|f| f.owner == 1 && f.ships.contains_key(&scout_did))
            .unwrap()
            .id;
        let mut orders = BTreeMap::new();
        let mut o1 = EmpireOrders::default();
        o1.fleet_waypoints.insert(
            scout_fid,
            vec![Waypoint {
                x: tx,
                y: ty,
                planet_id: Some(target_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        );
        orders.insert(1, o1);

        // Turn 1 (2400 -> 2401): Scout surveys target planet.
        resolve_turn(&mut g, &orders);
        assert_eq!(g.year, 2401);
        assert!(g.log_history[&1].iter().any(|e| {
            let msg = crate::turn_log::format_turn_event(&g, 1, &e.event);
            e.year == 2401 && msg.contains("Surveyed ") && msg.contains(&target_name)
        }));

        // Turn 2 (2401 -> 2402): Quiet turn clears turn_logs, but log_history and PlayerView keep Year 2401.
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.year, 2402);
        let pv = crate::visibility::build_player_view(&g, 1).unwrap();
        assert!(pv.log_history.iter().any(|e| e.year == 2401
            && e.message.contains("Surveyed ")
            && e.message.contains(&target_name)));
    }

    #[test]
    fn orbital_fort_and_space_dock_enforce_shipyard_mass_limits() {
        let mut g = generate_galaxy(57, 16, 2);
        let fort = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Outpost Fort".into(),
                hull: HullId::OrbitalFort,
                slots: vec![],
            },
        )
        .unwrap();
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech.set(TechField::Construction, 9);
        e1.race.lrts.insert(Lrt::Isb);
        let dock = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Repair Dock".into(),
                hull: HullId::SpaceDock,
                slots: vec![],
            },
        )
        .unwrap();
        let cruiser = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Heavy Cruiser".into(),
                hull: HullId::Cruiser,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 2,
                }],
            },
        )
        .unwrap();
        let scout_did = g.empires[&1].designs[0].id;

        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.factories = 60;
        p.population = 100_000;
        p.surface = Minerals::new(1000, 1000, 1000);
        p.starbase = Some(fort.id);
        p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(scout_did), 1)];

        let fleets_before = g.fleets.len();
        resolve_turn(&mut g, &BTreeMap::new());
        // Orbital Fort has dock_capacity = Some(0) -> cannot build even a Scout.
        assert_eq!(g.fleets.len(), fleets_before);
        assert_eq!(
            g.planets.iter().find(|p| p.id == pid).unwrap().queue.len(),
            1
        );

        // Switch to Space Dock (200 kT max): Scout builds, Cruiser (> 200 kT? wait: 160 + 8 = 168 kT -> add 100kT mass? Let's use Battleship hull or test 168 <= 200 and Battleship > 200!).
        // Check: Cruiser base 160 + 2*4 = 168 kT fits 200 kT Space Dock; Battleship Con 13 (>200 kT) does not!
        g.empires
            .get_mut(&1)
            .unwrap()
            .tech
            .set(TechField::Construction, 13);
        let bb = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "BB".into(),
                hull: HullId::Battleship,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 4,
                }],
            },
        )
        .unwrap();
        let p = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
        p.starbase = Some(dock.id);
        p.queue = vec![
            BuildQueueItem::new(QueueItemKind::Ship(cruiser.id), 1),
            BuildQueueItem::new(QueueItemKind::Ship(bb.id), 1),
        ];

        resolve_turn(&mut g, &BTreeMap::new());
        // Cruiser (168 kT <= 200 kT) builds cleanly; Battleship (336 kT > 200 kT) stays blocked in queue.
        assert!(g
            .fleets
            .values()
            .any(|f| f.owner == 1 && f.ships.contains_key(&cruiser.id)));
        assert!(!g
            .fleets
            .values()
            .any(|f| f.owner == 1 && f.ships.contains_key(&bb.id)));
        let rem_q = &g.planets.iter().find(|p| p.id == pid).unwrap().queue;
        assert_eq!(rem_q.len(), 1);
        assert_eq!(rem_q[0].kind, QueueItemKind::Ship(bb.id));
    }

    #[test]
    fn same_turn_multi_ship_build_batches_into_single_fleet() {
        let mut g = generate_galaxy(58, 16, 2);
        let scout_did = g.empires[&1].designs[0].id;
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        let pid = p.id;
        p.factories = 120;
        p.population = 120_000;
        p.surface = Minerals::new(500, 500, 500);
        p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(scout_did), 3)];

        let fleets_before = g.fleets.len();
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets.len(), fleets_before + 1);
        assert!(g
            .planets
            .iter()
            .find(|p| p.id == pid)
            .unwrap()
            .queue
            .is_empty());
        let spawned = g
            .fleets
            .values()
            .filter(|f| f.owner == 1 && f.ships.get(&scout_did) == Some(&3))
            .collect::<Vec<_>>();
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].fuel, 900);
    }

    #[test]
    fn friendly_fleet_intercept_tracks_moving_tanker_for_deep_space_refuel() {
        let mut g = generate_galaxy(59, 16, 2);
        g.fleets.retain(|_, f| f.owner == 1);
        g.empires
            .get_mut(&1)
            .unwrap()
            .tech
            .set(TechField::Construction, 7);
        let tanker_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Deep Tanker".into(),
                hull: HullId::SuperFuelXport,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 2,
                }],
            },
        )
        .unwrap()
        .id;
        let scout_did = g.empires[&1].designs[0].id;
        let tanker_id = g.next_fleet_id;
        g.next_fleet_id += 1;
        g.fleets.insert(
            tanker_id,
            Fleet {
                id: tanker_id,
                name: "Deep Tanker".into(),
                owner: 1,
                x: 200.0,
                y: 200.0,
                ships: BTreeMap::from([(tanker_did, 1)]),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 2250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 215.0,
                    y: 200.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        let scout_id = g.next_fleet_id;
        g.next_fleet_id += 1;
        g.fleets.insert(
            scout_id,
            Fleet {
                id: scout_id,
                name: "Thirsty Scout".into(),
                owner: 1,
                x: 200.0,
                y: 190.0,
                ships: BTreeMap::from([(scout_did, 1)]),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 10,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 200.0,
                    y: 200.0,
                    planet_id: None,
                    target_fleet_id: Some(tanker_id),
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let tanker = &g.fleets[&tanker_id];
        let scout = &g.fleets[&scout_id];
        assert!((tanker.x - 215.0).abs() < 0.01 && (tanker.y - 200.0).abs() < 0.01);
        assert!((scout.x - tanker.x).abs() < 0.01 && (scout.y - tanker.y).abs() < 0.01);

        let before_scout_fuel = scout.fuel;
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferFuel {
                source_fleet_id: tanker_id,
                target_fleet_id: scout_id,
                amount: 20,
            },
        )
        .unwrap();
        assert!(g.fleets[&scout_id].fuel > before_scout_fuel);
    }

    #[test]
    fn proportional_cargo_split_conserves_cargo_within_both_fleet_capacities() {
        // 1. Two Medium Freighters carrying 400 kT Ironium -> 200 / 200
        let (mv_m, mv_c) = proportional_cargo_split(Minerals::new(400, 0, 0), 0, 200, 200);
        assert_eq!(mv_m, Minerals::new(200, 0, 0));
        assert_eq!(mv_c, 0);

        // 2. Two Colony Ships carrying 5,000 colonists -> 2,500 / 2,500
        let (mv_m, mv_c) = proportional_cargo_split(Minerals::zero(), 5_000, 25, 25);
        assert_eq!(mv_m, Minerals::zero());
        assert_eq!(mv_c, 2_500);

        // 3. Mixed full cargo with non-100-multiple colonists across 2x25 kT ships:
        //    25 kT Ironium + 2,450 colonists (25 kT) = 50 kT total across 25 + 25 cap
        let (mv_m, mv_c) = proportional_cargo_split(Minerals::new(25, 0, 0), 2_450, 25, 25);
        let rem_i = 25 - mv_m.ironium;
        let rem_col = 2_450 - mv_c;
        let new_used = mv_m.ironium + mv_m.boranium + mv_m.germanium + mv_c.div_ceil(100);
        let rem_used = rem_i + rem_col.div_ceil(100);
        assert!(new_used <= 25, "new_used={} exceeded 25", new_used);
        assert!(rem_used <= 25, "rem_used={} exceeded 25", rem_used);
        assert_eq!(mv_m.ironium + rem_i, 25);
        assert_eq!(mv_c + rem_col, 2_450);

        // 4. Splitting loaded Colony Ship away from 0-cap Scout (25 vs 0) moves all colonists
        let (mv_m, mv_c) = proportional_cargo_split(Minerals::zero(), 2_500, 25, 0);
        assert_eq!(mv_m, Minerals::zero());
        assert_eq!(mv_c, 2_500);

        // 5. End-to-end FleetOp::Split using proportional_cargo_split on merged Scout + Colony Ship
        let mut g = generate_galaxy(123, 16, 2);
        let f_ids: Vec<FleetId> = g
            .fleets
            .values()
            .filter(|f| f.owner == 1)
            .map(|f| f.id)
            .collect();
        let (scout_id, col_id) = (f_ids[0], f_ids[1]);
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::Merge {
                source_fleet_id: col_id,
                target_fleet_id: scout_id,
            },
        )
        .unwrap();
        let emp = g.empires[&1].clone();
        let src = g.fleets[&scout_id].clone();
        let col_did = *src.ships.keys().max().unwrap();
        let mv_ships = BTreeMap::from([(col_did, 1)]);
        let scout_only = Fleet {
            ships: src
                .ships
                .iter()
                .filter_map(|(&d, &c)| if d == col_did { None } else { Some((d, c)) })
                .collect(),
            ..src.clone()
        };
        let col_only = Fleet {
            ships: mv_ships.clone(),
            ..src.clone()
        };
        let new_cap = fleet_cargo_capacity(&col_only, &emp);
        let rem_cap = fleet_cargo_capacity(&scout_only, &emp);
        let (mv_minerals, mv_colonists) =
            proportional_cargo_split(src.cargo_minerals, src.cargo_colonists, new_cap, rem_cap);
        let split_id = apply_fleet_op(
            &mut g,
            1,
            &FleetOp::Split {
                source_fleet_id: scout_id,
                ships: mv_ships,
                cargo_colonists: mv_colonists,
                cargo_minerals: mv_minerals,
                new_name: Some("Colonizer Split".into()),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(g.fleets[&scout_id].cargo_colonists, 0);
        assert_eq!(g.fleets[&split_id].cargo_colonists, 2_500);
    }

    #[test]
    fn impossible_fleet_orders_log_warnings_and_clear_blocked_tasks() {
        let mut g = generate_galaxy(202, 16, 2);
        let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let (e2_id, e2_x, e2_y) = (
            g.planets[e2_idx].id,
            g.planets[e2_idx].x,
            g.planets[e2_idx].y,
        );
        // Strip Empire 2 fleets & starbase so no battle distracts from colonization check
        g.planets[e2_idx].starbase = None;
        g.fleets.retain(|_, f| f.owner == 1);

        let f_ids: Vec<FleetId> = g.fleets.keys().copied().collect();
        let scout_id = f_ids[0];
        let col_id = f_ids[1];

        // 1. Colony ship attempts to colonize already-occupied Empire 2 planet
        if let Some(cf) = g.fleets.get_mut(&col_id) {
            cf.x = e2_x;
            cf.y = e2_y;
        }
        // 2. Unarmed Scout (no colony/bombs/minelayers) attempts impossible Bombard and LayMines
        let unowned_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let (u_id, u_x, u_y) = (
            g.planets[unowned_idx].id,
            g.planets[unowned_idx].x,
            g.planets[unowned_idx].y,
        );
        if let Some(sf) = g.fleets.get_mut(&scout_id) {
            sf.x = u_x;
            sf.y = u_y;
        }

        let mut ord = EmpireOrders::default();
        ord.fleet_waypoints.insert(
            col_id,
            vec![Waypoint {
                x: e2_x,
                y: e2_y,
                planet_id: Some(e2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        );
        ord.fleet_waypoints.insert(
            scout_id,
            vec![Waypoint {
                x: u_x,
                y: u_y,
                planet_id: Some(u_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        );
        let mut all_orders = BTreeMap::new();
        all_orders.insert(1, ord);
        resolve_turn(&mut g, &all_orders);

        let logs: Vec<String> = g.turn_logs[&1]
            .iter()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        assert!(
            logs.iter()
                .any(|m| m.contains("cannot colonize")
                    && m.contains("already occupied by Empire #2")),
            "expected occupied-planet colonize failure log, got: {:?}",
            logs
        );
        assert!(
            logs.iter()
                .any(|m| m.contains("cannot colonize") && m.contains("no colony ship")),
            "expected missing-colony-ship log, got: {:?}",
            logs
        );
        assert_eq!(g.planets[e2_idx].owner, Some(2));
        assert_eq!(g.fleets[&col_id].waypoints[0].task, WaypointTask::None);
        assert_eq!(g.fleets[&scout_id].waypoints[0].task, WaypointTask::None);

        // 3. Scout attempts Bombard on Empire 2 planet & fleet without minelayer attempts LayMines
        if let Some(sf) = g.fleets.get_mut(&scout_id) {
            sf.x = e2_x;
            sf.y = e2_y;
        }
        let mut ord2 = EmpireOrders::default();
        ord2.fleet_waypoints.insert(
            scout_id,
            vec![Waypoint {
                x: e2_x,
                y: e2_y,
                planet_id: Some(e2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Bombard,
            }],
        );
        ord2.fleet_waypoints.insert(
            col_id,
            vec![Waypoint {
                x: e2_x,
                y: e2_y,
                planet_id: Some(e2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::LayMines { pct: 100 },
            }],
        );
        let mut all_orders2 = BTreeMap::new();
        all_orders2.insert(1, ord2);
        resolve_turn(&mut g, &all_orders2);

        let logs2: Vec<String> = g.turn_logs[&1]
            .iter()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        assert!(
            logs2
                .iter()
                .any(|m| m.contains("cannot bombard") && m.contains("no bombs aboard")),
            "expected no-bombs log, got: {:?}",
            logs2
        );
        assert!(
            logs2
                .iter()
                .any(|m| m.contains("cannot lay mines") && m.contains("no minelayer modules")),
            "expected no-minelayer log, got: {:?}",
            logs2
        );
        assert_eq!(g.fleets[&scout_id].waypoints[0].task, WaypointTask::None);
        assert_eq!(g.fleets[&col_id].waypoints[0].task, WaypointTask::None);
    }

    #[test]
    fn ground_invasion_logs_detailed_casualties_updates_intel_and_logs_starbase_block() {
        let mut g = generate_galaxy(211, 16, 2);
        let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let (e2_id, e2_x, e2_y) = (
            g.planets[e2_idx].id,
            g.planets[e2_idx].x,
            g.planets[e2_idx].y,
        );
        // Strip Empire 2 fleets & starbase so ground combat happens directly
        g.planets[e2_idx].starbase = None;
        g.planets[e2_idx].population = 10_000;
        g.planets[e2_idx].defenses = 10;
        g.fleets.retain(|_, f| f.owner == 1);

        // Give Empire 1 a scannerless Freighter design carrying colonists
        let freight_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Scannerless Dropship".into(),
                hull: HullId::MediumFreighter,
                slots: vec![crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::QuickJump5,
                    count: 1,
                }],
            },
        )
        .unwrap()
        .id;

        if let Some(e1) = g.empires.get_mut(&1) {
            e1.planet_intel.clear();
        }
        if let Some(e2) = g.empires.get_mut(&2) {
            e2.tech.set(TechField::Energy, 5); // Missile Defense (0.0199/def -> 18% cov at 10 def)
        }
        let drop_fid = g.next_fleet_id;
        g.next_fleet_id += 1;
        g.fleets.insert(
            drop_fid,
            Fleet {
                id: drop_fid,
                name: "Drop Transport #1".into(),
                owner: 1,
                x: e2_x,
                y: e2_y,
                ships: BTreeMap::from([(freight_did, 1)]),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 18_000,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );

        // 1. Small repelled wave (4,000 colonists vs 10,000 defenders) -> detailed casualty log + intel
        let mut ord1 = EmpireOrders::default();
        ord1.fleet_waypoints.insert(
            drop_fid,
            vec![Waypoint {
                x: e2_x,
                y: e2_y,
                planet_id: Some(e2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Transport(TransportOrder {
                    colonists: CargoAction::UnloadAmount(4_000),
                    ..Default::default()
                }),
            }],
        );
        let mut all1 = BTreeMap::new();
        all1.insert(1, ord1);
        resolve_turn(&mut g, &all1);

        let att_logs1: Vec<String> = g.turn_logs[&1]
            .iter()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        assert!(
            att_logs1.iter().any(|m| m.contains("was repelled!")
                && m.contains("4000 troops")
                && m.contains("6544 defenders remain")),
            "expected detailed repelled log, got: {:?}",
            att_logs1
        );
        let intel1 = g.empires[&1]
            .planet_intel
            .get(&e2_id)
            .expect("ground force should report intel even without orbital scanners");
        assert_eq!(intel1.estimated_pop, Some(6544));
        assert_eq!(intel1.defenses, Some(10));

        // 2. Remaining 14,000 colonists overpower remaining defenders -> capture log with halved defenses
        let mut ord2 = EmpireOrders::default();
        ord2.fleet_waypoints.insert(
            drop_fid,
            vec![Waypoint {
                x: e2_x,
                y: e2_y,
                planet_id: Some(e2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Transport(TransportOrder {
                    colonists: CargoAction::UnloadAll,
                    ..Default::default()
                }),
            }],
        );
        let mut all2 = BTreeMap::new();
        all2.insert(1, ord2);
        resolve_turn(&mut g, &all2);
        assert_eq!(g.planets[e2_idx].owner, Some(1));
        assert_eq!(g.planets[e2_idx].defenses, 5);
        assert!(
            g.turn_logs[&1].iter().any(|ev| {
                let m = crate::turn_log::format_turn_event(&g, 1, ev);
                m.contains("Ground invasion captured") && m.contains("defenses -> 5")
            }),
            "expected detailed capture log, got: {:?}",
            g.turn_logs[&1]
        );

        // 3. Transport unload against an enemy planet with an active Starbase logs block warning
        let e2_sb_id = g.empires[&2]
            .designs
            .iter()
            .find(|d| {
                compute_design_stats(d, &crate::state::TechLevels::new(1, 1, 1, 1, 1, 0))
                    .is_starbase
            })
            .unwrap()
            .id;
        g.planets[e2_idx].owner = Some(2);
        g.planets[e2_idx].starbase = Some(e2_sb_id);
        g.planets[e2_idx].population = 5_000;
        if let Some(df) = g.fleets.get_mut(&drop_fid) {
            df.cargo_colonists = 2_000;
        }
        let mut ord3 = EmpireOrders::default();
        ord3.fleet_waypoints.insert(
            drop_fid,
            vec![Waypoint {
                x: e2_x,
                y: e2_y,
                planet_id: Some(e2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Transport(TransportOrder {
                    colonists: CargoAction::UnloadAll,
                    ..Default::default()
                }),
            }],
        );
        let mut all3 = BTreeMap::new();
        all3.insert(1, ord3);
        resolve_turn(&mut g, &all3);
        assert!(
            g.turn_logs[&1].iter().any(|ev| {
                let m = crate::turn_log::format_turn_event(&g, 1, ev);
                m.contains("cannot invade") && m.contains("enemy starbase")
            }),
            "expected starbase-blocked log, got: {:?}",
            g.turn_logs[&1]
        );
    }

    #[test]
    fn phase4a_terraform_alchemy_homeworld_floor_and_hostile_dieoff() {
        let mut g = generate_galaxy(99, 18, 2);
        // Set Emp 1 tech high enough to allow +-3% terraforming on all 3 axes (Prop/Ene/Wea >= 1, Bio >= 1).
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.tech = crate::state::TechLevels::new(1, 1, 1, 1, 1, 1);
        }

        // Test Homeworld 30% minimum mining floor when underground concentration is depleted to 10%.
        let hw_id = {
            let hw = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
            hw.concentrations = Minerals::new(10, 10, 10);
            hw.mines = 100;
            hw.population = 100_000;
            hw.surface = Minerals::zero();
            hw.queue = vec![BuildQueueItem::new(QueueItemKind::MineralAlchemy, 1)];
            hw.id
        };

        // Also seed a hostile/marginal colony at Grav=13 (hab = -2%), plus a yellow colony to terraform.
        let unowned_ids: Vec<PlanetId> = g
            .planets
            .iter()
            .filter(|p| p.owner.is_none())
            .map(|p| p.id)
            .collect();
        let hostile_id = unowned_ids[0];
        let terra_id = unowned_ids[1];
        {
            let hp = g.planets.iter_mut().find(|p| p.id == hostile_id).unwrap();
            hp.owner = Some(1);
            hp.population = 500;
            hp.env = crate::state::Environment::new(13, 50, 50); // 2 ticks below default min 15 -> -2% hab
            hp.original_env = hp.env;
        }
        {
            let tp = g.planets.iter_mut().find(|p| p.id == terra_id).unwrap();
            tp.owner = Some(1);
            tp.population = 450_000;
            tp.factories = 0;
            tp.env = crate::state::Environment::new(12, 50, 50); // -3% hab, can terraform +3 -> 15 (green!)
            tp.original_env = tp.env;
            tp.queue = vec![BuildQueueItem::new(QueueItemKind::Terraform, 5)];
        }

        let mut orders = BTreeMap::new();
        orders.insert(
            1,
            EmpireOrders {
                research_pct: Some(0),
                ..Default::default()
            },
        );
        resolve_turn(&mut g, &orders);

        // Homeworld extracted 100 * 30 / 100 = 30 kT per mineral (NOT 10!) + 1 Alchemy bonus = 31 kT!
        let hw_after = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        assert_eq!(hw_after.surface.ironium, 31);
        assert_eq!(hw_after.surface.boranium, 31);
        assert_eq!(hw_after.surface.germanium, 31);

        // Terraform queued 5 steps, tech cap = +3 -> Grav moved 12 -> 15, remaining capped items dropped cleanly.
        let tp_after = g.planets.iter().find(|p| p.id == terra_id).unwrap();
        assert_eq!(tp_after.env.grav, 15);
        assert!(tp_after.queue.is_empty());
        let tp_hab = planet_habitability(tp_after.env, &g.empires[&1].race);
        assert!(
            tp_hab > 0,
            "Expected green hab after terraforming, got {}",
            tp_hab
        );

        // Hostile colony suffered die-off (500 -> <= 400).
        let hp_after = g.planets.iter().find(|p| p.id == hostile_id).unwrap();
        assert!(hp_after.population <= 400);
    }

    #[test]
    fn phase_4b_prts_lrts_stargates_remote_mine_ar_and_ca() {
        use crate::rules::{race_preset, starter_designs_for_race};

        // 1. Stargate 1-turn jump + overload damage + HE blocked
        let mut g_it = generate_galaxy(71, 24, 2);
        {
            let e1 = g_it.empires.get_mut(&1).unwrap();
            e1.race = race_preset(Prt::It);
            e1.tech = TechLevels::new(6, 6, 8, 8, 6, 6);
            e1.designs = starter_designs_for_race(1, 100, &e1.race);
        }
        let sb_did = g_it.empires[&1]
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase)
            .unwrap()
            .id;
        let own_pids: Vec<PlanetId> = g_it
            .planets
            .iter()
            .filter(|p| p.owner != Some(2))
            .take(2)
            .map(|p| p.id)
            .collect();
        let (src_id, dst_id) = (own_pids[0], own_pids[1]);
        for (idx, &pid) in own_pids.iter().enumerate() {
            let p = g_it.planets.iter_mut().find(|p| p.id == pid).unwrap();
            p.owner = Some(1);
            p.population = 50_000;
            p.starbase = Some(sb_did);
            p.x = 100.0 + (idx as f32) * 120.0;
            p.y = 100.0;
        }
        let (dst_x, dst_y) = {
            let dp = g_it.planets.iter().find(|p| p.id == dst_id).unwrap();
            (dp.x, dp.y)
        };
        let freighter_id = g_it.empires[&1].designs[2].id;
        let fid_gate = 9001;
        g_it.fleets.insert(
            fid_gate,
            Fleet {
                id: fid_gate,
                name: "Gate Jumper".into(),
                owner: 1,
                x: 100.0,
                y: 100.0,
                ships: [(freighter_id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 500,
                cargo_minerals: Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: dst_x,
                    y: dst_y,
                    planet_id: Some(dst_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Stargate {
                        dest_planet_id: dst_id,
                    },
                }],
            },
        );
        resolve_turn(&mut g_it, &BTreeMap::new());
        let jumped = &g_it.fleets[&fid_gate];
        assert!((jumped.x - dst_x).abs() < 0.1);
        assert_eq!(jumped.fuel, 450); // arrives intact at dest starbase without gate fuel loss
        assert_eq!(jumped.cargo_colonists, 500); // IT keeps cargo through gate!

        // 2. AR orbital colonization, Energy resources, remote mine own world, & wipe on SB destruction
        let mut g_ar = generate_galaxy(72, 24, 2);
        {
            let e1 = g_ar.empires.get_mut(&1).unwrap();
            e1.race = race_preset(Prt::Ar);
            e1.tech = TechLevels::new(9, 4, 4, 4, 4, 4);
            e1.designs = starter_designs_for_race(1, 200, &e1.race);
        }
        let miner_d = add_design_to_empire(
            &mut g_ar,
            1,
            ShipDesign {
                id: 0,
                name: "AR MiniMiner".into(),
                hull: HullId::MiniMiner,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::RoboMiniMiner,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::RoboMiniMiner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        let unowned_id = g_ar.planets.iter().find(|p| p.owner.is_none()).unwrap().id;
        let (ux, uy) = {
            let up = g_ar
                .planets
                .iter_mut()
                .find(|p| p.id == unowned_id)
                .unwrap();
            up.concentrations = Minerals::new(100, 100, 100);
            (up.x, up.y)
        };
        let ar_col_did = g_ar.empires[&1].designs[1].id;
        g_ar.fleets.insert(
            9002,
            Fleet {
                id: 9002,
                name: "AR Seeder".into(),
                owner: 1,
                x: ux,
                y: uy,
                ships: [(ar_col_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 1_000,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ux,
                    y: uy,
                    planet_id: Some(unowned_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Colonize,
                }],
            },
        );
        resolve_turn(&mut g_ar, &BTreeMap::new());
        let orb_col = g_ar.planets.iter().find(|p| p.id == unowned_id).unwrap();
        assert_eq!(orb_col.owner, Some(1));
        assert!(orb_col.is_orbital_colony);
        assert!(orb_col.starbase.is_some());

        // AR remote-mines its own colonized world!
        g_ar.fleets.insert(
            9003,
            Fleet {
                id: 9003,
                name: "Orbital Drill".into(),
                owner: 1,
                x: ux,
                y: uy,
                ships: [(miner_d.id, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ux,
                    y: uy,
                    planet_id: Some(unowned_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::RemoteMine,
                }],
            },
        );
        let surf_before = g_ar
            .planets
            .iter()
            .find(|p| p.id == unowned_id)
            .unwrap()
            .surface
            .ironium;
        resolve_turn(&mut g_ar, &BTreeMap::new());
        let surf_after = g_ar
            .planets
            .iter()
            .find(|p| p.id == unowned_id)
            .unwrap()
            .surface
            .ironium;
        assert!(surf_after > surf_before);

        // 3. CA instant auto-terraform & SD detonation & SS spying & GR 125% RP
        let mut g_mix = generate_galaxy(73, 24, 3);
        g_mix.empires.get_mut(&1).unwrap().race = race_preset(Prt::Sd);
        g_mix.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Gr);
        g_mix.empires.get_mut(&2).unwrap().race = race_preset(Prt::Ss);
        g_mix.empires.get_mut(&3).unwrap().race = race_preset(Prt::Ca);
        g_mix.empires.get_mut(&3).unwrap().tech = TechLevels::new(5, 5, 5, 5, 5, 5);
        g_mix.minefields.insert(
            555,
            Minefield {
                id: 555,
                owner: 1,
                x: 200.0,
                y: 200.0,
                mine_type: MineType::Standard,
                mines: 1_000,
            },
        );
        let mut mix_orders = BTreeMap::new();
        mix_orders.insert(
            1,
            EmpireOrders {
                detonate_minefields: [555].into_iter().collect(),
                research_pct: Some(100),
                ..Default::default()
            },
        );
        resolve_turn(&mut g_mix, &mix_orders);
        // SD remote detonation reduces minefield by 25% + halved SD decay
        assert!(g_mix.minefields[&555].mines < 800);
        // SS earned positive spying research points into its fields!
        assert!(
            g_mix.empires[&2]
                .research_progress
                .values()
                .copied()
                .sum::<u32>()
                > 0
                || g_mix.empires[&2].tech.total() > 5
        );
        let _ = src_id;
    }

    #[test]
    fn phase_4_5_auto_queue_persistence_and_caps() {
        let mut g = generate_galaxy(99, 16, 2);
        let pid = g
            .planets
            .iter()
            .position(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        let hw = &mut g.planets[pid];
        hw.population = 100_000;
        hw.mines = 10;
        hw.factories = 10;
        hw.defenses = 0;
        hw.surface = Minerals::new(500, 500, 500);
        // Manual mine runs first, then standing AutoFactory & AutoMine spend leftovers & persist!
        hw.queue = vec![
            BuildQueueItem::new(QueueItemKind::Mine, 1),
            BuildQueueItem::new(QueueItemKind::AutoFactory, 4),
            BuildQueueItem::new(QueueItemKind::AutoMine, 3),
        ];

        resolve_turn(&mut g, &BTreeMap::new());
        let after = &g.planets[pid];
        assert!(
            after.mines >= 14,
            "expected 1 manual + 3 auto mines, got {}",
            after.mines
        );
        assert!(
            after.factories >= 14,
            "expected 4 auto factories, got {}",
            after.factories
        );
        // Manual Mine removed, both Auto* standing rules persisted!
        assert_eq!(after.queue.len(), 2);
        assert_eq!(after.queue[0].kind, QueueItemKind::AutoFactory);
        assert_eq!(after.queue[1].kind, QueueItemKind::AutoMine);
    }

    #[test]
    fn phase_4_5_audit_fixes_ur_ss_ar_and_wipeout_cleanup() {
        use crate::rules::race_preset;

        // 1. UR scrap bonus resources feed into planet economy even with AutoMine queue.
        let mut g = generate_galaxy(101, 16, 2);
        let mut ur_race = race_preset(Prt::Joat);
        ur_race.lrts.insert(Lrt::Ur);
        g.empires.get_mut(&1).unwrap().race = ur_race;
        let p_idx = g
            .planets
            .iter()
            .position(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        let pid = g.planets[p_idx].id;
        let (px, py) = (g.planets[p_idx].x, g.planets[p_idx].y);
        let col_did = g.empires[&1].designs[1].id; // Santa Maria
        g.planets[p_idx].population = 10_000;
        g.planets[p_idx].mines = 0;
        g.planets[p_idx].factories = 0;
        g.planets[p_idx].queue = vec![BuildQueueItem::new(QueueItemKind::AutoMine, 10)];
        let scrap_fid = 9100;
        g.fleets.insert(
            scrap_fid,
            Fleet {
                id: scrap_fid,
                name: "Scrapper".into(),
                owner: 1,
                x: px,
                y: py,
                ships: [(col_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 100,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: px,
                    y: py,
                    planet_id: Some(pid),
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::Scrap,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        // Standard gross res = 10; UR 70% of 57-res Santa Maria adds ~39 res -> builds 9 mines!
        assert!(
            g.planets[p_idx].mines >= 6,
            "expected UR bonus res to build mines via AutoMine, got {}",
            g.planets[p_idx].mines
        );

        // 2. SS tech spying does not self-refund when enemies spend 0 RP.
        let mut g_ss = generate_galaxy(102, 16, 2);
        g_ss.empires.get_mut(&1).unwrap().race = race_preset(Prt::Ss);
        for p in &mut g_ss.planets {
            if p.owner == Some(2) {
                p.owner = None;
                p.population = 0;
                p.starbase = None;
            }
        }
        let mut ord_ss = BTreeMap::new();
        ord_ss.insert(
            1,
            EmpireOrders {
                research_pct: Some(100),
                research_field: Some(TechField::Weapons),
                ..Default::default()
            },
        );
        resolve_turn(&mut g_ss, &ord_ss);
        assert_eq!(
            g_ss.empires[&1]
                .research_progress
                .get(&TechField::Energy)
                .copied()
                .unwrap_or(0),
            0,
            "SS should gain 0 spying RP on fields where enemies spent 0 RP"
        );
    }

    #[test]
    fn h1_and_h5_ar_invasion_custom_spacedock_and_post_combat_invasion_order() {
        use crate::rules::race_preset;

        // 1. AR deleting starter habitat & keeping a custom armed SpaceDock still colonizes with empty Orbital Habitat
        let mut ar_race = race_preset(Prt::Ar);
        ar_race.lrts.insert(Lrt::Isb);
        let mut g = crate::galaxy::generate_galaxy_with_races(201, 24, 2, 400.0, 400.0, ar_race);
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.designs.retain(|d| d.hull != HullId::SpaceDock);
            e1.designs.push(ShipDesign {
                id: 999,
                name: "Custom Armed Dock".into(),
                hull: HullId::SpaceDock,
                slots: vec![crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::Laser,
                    count: 4,
                }],
            });
        }
        let target_idx = g
            .planets
            .iter()
            .position(|p| p.owner.is_none())
            .expect("unowned planet");
        let (tx, ty, tid) = (
            g.planets[target_idx].x,
            g.planets[target_idx].y,
            g.planets[target_idx].id,
        );
        let col_did = g.empires[&1].designs[1].id;
        let col_fid = g.next_fleet_id;
        g.next_fleet_id += 1;
        g.fleets.insert(
            col_fid,
            Fleet {
                id: col_fid,
                name: "AR Colonizer".into(),
                owner: 1,
                x: tx,
                y: ty,
                ships: [(col_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 2500,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: tx,
                    y: ty,
                    planet_id: Some(tid),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Colonize,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        let sb_id = g.planets[target_idx].starbase.expect("AR habitat");
        assert_ne!(
            sb_id, 999,
            "AR colonization must not deploy custom armed SpaceDock for free"
        );
        let ar_colony_design = g.empires[&1]
            .designs
            .iter()
            .find(|d| d.id == sb_id)
            .unwrap();
        assert_eq!(ar_colony_design.hull, HullId::OrbitalFort);
        assert!(ar_colony_design.slots.is_empty());

        // 2. AR ground invasion is fatal to dropped colonists and never captures surface colonies
        let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        g.planets[e2_idx].starbase = None;
        g.planets[e2_idx].population = 100;
        let (ex, ey, eid) = (
            g.planets[e2_idx].x,
            g.planets[e2_idx].y,
            g.planets[e2_idx].id,
        );
        let fr_did = g.empires[&1].designs[2].id;
        let inv_fid = g.next_fleet_id;
        g.next_fleet_id += 1;
        g.fleets.insert(
            inv_fid,
            Fleet {
                id: inv_fid,
                name: "AR Dropship".into(),
                owner: 1,
                x: ex,
                y: ey,
                ships: [(fr_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 5000,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ex,
                    y: ey,
                    planet_id: Some(eid),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::UnloadAll,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[e2_idx].owner, Some(2));
        assert!(g.turn_logs[&1].iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev)
                .contains("Alternate Reality colonists cannot survive")
        }));

        // 3. Standard empire WP0 invasion defers until after orbital space combat
        let mut g2 = generate_galaxy(202, 16, 2);
        let e2_i = g2.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        g2.planets[e2_i].starbase = None;
        g2.planets[e2_i].population = 500;
        let (ex2, ey2, eid2) = (g2.planets[e2_i].x, g2.planets[e2_i].y, g2.planets[e2_i].id);
        // Spawn heavy armed Empire 2 defender fleet over enemy planet
        if let Some(e2) = g2.empires.get_mut(&2) {
            e2.tech.set(TechField::Weapons, 6);
            e2.tech.set(TechField::Propulsion, 5);
            e2.tech.set(TechField::Construction, 4);
        }
        let def_did = add_design_to_empire(
            &mut g2,
            2,
            ShipDesign {
                id: 0,
                name: "Guard Destroyer".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: crate::state::ComponentId::DaddyLongLegs7,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 1,
                        component: crate::state::ComponentId::BetaTorpedo,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let def_fid = g2.next_fleet_id;
        g2.next_fleet_id += 1;
        g2.fleets.insert(
            def_fid,
            Fleet {
                id: def_fid,
                name: "Guard Fleet".into(),
                owner: 2,
                x: ex2,
                y: ey2,
                ships: [(def_did, 5)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        let t_did = g2.empires[&1].designs[2].id; // unarmed freighter
        let t_fid = g2.next_fleet_id;
        g2.next_fleet_id += 1;
        g2.fleets.insert(
            t_fid,
            Fleet {
                id: t_fid,
                name: "Invader".into(),
                owner: 1,
                x: ex2,
                y: ey2,
                ships: [(t_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 5000,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ex2,
                    y: ey2,
                    planet_id: Some(eid2),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::UnloadAll,
                }],
            },
        );
        resolve_turn(&mut g2, &BTreeMap::new());
        assert_eq!(
            g2.planets[e2_i].owner,
            Some(2),
            "WP0 troopship must not bypass orbital defenders before combat"
        );
        assert!(!g2.fleets.contains_key(&t_fid));
    }

    #[test]
    fn m3_m4_m5_m6_stargate_abort_gr_ss_auto_cap_and_ca_deterraform() {
        use crate::rules::race_preset;

        // 1. M3: Failed Stargate jump aborts cleanly without falling through to sublight flight
        let mut g = generate_galaxy(401, 16, 2);
        let fid = *g.fleets.keys().next().unwrap();
        let (sx, sy) = {
            let f = &g.fleets[&fid];
            (f.x, f.y)
        };
        let target_p = g
            .planets
            .iter()
            .find(|p| p.owner.is_none())
            .cloned()
            .unwrap();
        g.fleets.get_mut(&fid).unwrap().waypoints = vec![Waypoint {
            x: target_p.x,
            y: target_p.y,
            planet_id: Some(target_p.id),
            target_fleet_id: None,
            warp: 9,
            task: WaypointTask::Stargate {
                dest_planet_id: target_p.id,
            },
        }];
        resolve_turn(&mut g, &BTreeMap::new());
        let f_after = &g.fleets[&fid];
        assert!((f_after.x - sx).abs() < 0.01 && (f_after.y - sy).abs() < 0.01);
        assert!(g.turn_logs.get(&1).is_some_and(|ls| ls.iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev).contains("Stargate jump aborted")
        })));

        // 2. M3: Lrt::Ce out-of-fuel fleet ordered at W9 clamps down to free_warp before stall check
        for seed in 500..525 {
            let mut g_ce = generate_galaxy(seed, 16, 2);
            g_ce.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Ce);
            let ce_fid = *g_ce.fleets.keys().next().unwrap();
            let dest_p = g_ce
                .planets
                .iter()
                .find(|p| p.owner.is_none())
                .cloned()
                .unwrap();
            {
                let f = g_ce.fleets.get_mut(&ce_fid).unwrap();
                f.fuel = 0;
                f.waypoints = vec![Waypoint {
                    x: dest_p.x,
                    y: dest_p.y,
                    planet_id: Some(dest_p.id),
                    target_fleet_id: None,
                    warp: 9,
                    task: WaypointTask::None,
                }];
            }
            resolve_turn(&mut g_ce, &BTreeMap::new());
            assert!(
                !g_ce.turn_logs.get(&1).is_some_and(|ls| ls.iter().any(|ev| {
                    crate::turn_log::format_turn_event(&g_ce, 1, ev)
                        .contains("cheap engines stalled")
                })),
                "Out-of-fuel Ce fleet clamped to free_warp should never stall"
            );
        }

        // 3. M4 + M5: Gr preserves small RP; Ss ignores dead empire 3; AutoMine caps by pop
        let mut g2 = generate_galaxy(402, 18, 3);
        for p in &mut g2.planets {
            if p.owner == Some(3) {
                p.owner = None;
                p.population = 0;
            }
        }
        g2.fleets.retain(|_, f| f.owner != 3);
        g2.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Gr);
        g2.empires.get_mut(&1).unwrap().research_pct = 100;
        g2.empires.get_mut(&2).unwrap().race = race_preset(Prt::Ss);
        let hw1_idx = g2.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        g2.planets[hw1_idx].population = 1000;
        g2.planets[hw1_idx].mines = 0;
        g2.planets[hw1_idx].factories = 0;
        g2.planets[hw1_idx].queue = vec![BuildQueueItem::new(QueueItemKind::AutoMine, 10)];
        g2.empires.get_mut(&1).unwrap().race.colonists_per_res = 250; // 1000/250 = 4 res/yr
        g2.empires.get_mut(&1).unwrap().research_progress.clear();
        g2.empires.get_mut(&2).unwrap().research_progress.clear();
        resolve_turn(&mut g2, &BTreeMap::new());
        let e1_total_prog: u32 = g2.empires[&1].research_progress.values().sum();
        assert!(
            e1_total_prog >= 5,
            "Gr small RP should give ~125% (expected >=5 on 4 RP, got {})",
            e1_total_prog
        );
        // Tiny 1k pop colony must cap AutoMine at 1 instead of 10!
        assert!(
            g2.planets[hw1_idx].mines <= 1,
            "AutoMine overbuilt tiny colony: {} mines",
            g2.planets[hw1_idx].mines
        );
        // Ss spying should not divide by dead empire 3 (4 RP on emp 1 -> primary 2 + side 3 across fields -> >0)
        let e2_spy_prog: u32 = g2.empires[&2].research_progress.values().sum();
        assert!(
            e2_spy_prog >= 2,
            "Ss spying should count only living empires, got {}",
            e2_spy_prog
        );

        // 4. M6: CA deterraforming extreme enemy world (> max_allowed) does not pull cur closer to enemy ideal
        let mut g_ca = crate::galaxy::generate_galaxy_with_races(
            403,
            16,
            2,
            400.0,
            400.0,
            race_preset(Prt::Ca),
        );
        let e2_idx = g_ca
            .planets
            .iter()
            .position(|p| p.owner == Some(2))
            .unwrap();
        g_ca.planets[e2_idx].original_env = crate::state::Environment::new(50, 50, 50);
        g_ca.planets[e2_idx].env = crate::state::Environment::new(90, 90, 90);
        g_ca.empires.get_mut(&2).unwrap().race.grav = crate::state::HabRange::new(55, 85); // ideal = 70
        let (ex, ey) = (g_ca.planets[e2_idx].x, g_ca.planets[e2_idx].y);
        let adj_did = g_ca.next_design_id;
        g_ca.next_design_id += 1;
        g_ca.empires.get_mut(&1).unwrap().designs.push(ShipDesign {
            id: adj_did,
            name: "Orbital Adjuster".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::QuickJump5,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: crate::state::ComponentId::OrbitalAdjuster,
                    count: 1,
                },
            ],
        });
        let adj_fid = g_ca.next_fleet_id;
        g_ca.next_fleet_id += 1;
        g_ca.fleets.insert(
            adj_fid,
            Fleet {
                id: adj_fid,
                name: "CA Adjuster".into(),
                owner: 1,
                x: ex,
                y: ey,
                ships: [(adj_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        resolve_turn(&mut g_ca, &BTreeMap::new());
        assert!(
            g_ca.planets[e2_idx].env.grav >= 90,
            "CA deterraforming pulled extreme planet from 90 down toward enemy ideal 70: {}",
            g_ca.planets[e2_idx].env.grav
        );
    }

    #[test]
    fn prt_niche_components_retro_bomb_ar_red_orbit_and_balanced_presets() {
        use crate::rules::{
            component_trait_req, evaluate_race_points, race_preset, trait_req_satisfied,
        };
        use crate::state::{ComponentId, Environment, HullId, SlotAssignment};

        // 1. All 10 upgraded race presets spend points cleanly (15..=50 leftover AP).
        for prt in Prt::ALL {
            let r = race_preset(prt);
            let bd = evaluate_race_points(&r);
            assert!(
                bd.is_valid && (15..=50).contains(&bd.remaining),
                "preset {:?} out of target 15..=50 remaining AP: {:?}",
                prt,
                bd
            );
        }

        // 2. PRT-exclusive parts enforce Classic trait gating.
        let is_r = race_preset(Prt::Is);
        let sd_r = race_preset(Prt::Sd);
        let pp_r = race_preset(Prt::Pp);
        let ca_r = race_preset(Prt::Ca);
        let ss_r = race_preset(Prt::Ss);
        let joat_r = race_preset(Prt::Joat);
        assert!(
            trait_req_satisfied(&component_trait_req(ComponentId::Overthruster), &joat_r).is_ok()
        );
        for cid in [ComponentId::Jammer10, ComponentId::TachyonDetector] {
            assert!(trait_req_satisfied(&component_trait_req(cid), &is_r).is_ok());
            assert!(trait_req_satisfied(&component_trait_req(cid), &joat_r).is_err());
        }
        for cid in [
            ComponentId::MineDispenser40,
            ComponentId::MineDispenser80,
            ComponentId::MineDispenser130,
        ] {
            assert!(trait_req_satisfied(&component_trait_req(cid), &sd_r).is_ok());
            assert!(trait_req_satisfied(&component_trait_req(cid), &joat_r).is_err());
        }
        for cid in [
            ComponentId::MassDriver6,
            ComponentId::SuperDriver8,
            ComponentId::SuperDriver9,
            ComponentId::UltraDriver11,
            ComponentId::UltraDriver12,
            ComponentId::UltraDriver13,
        ] {
            assert!(trait_req_satisfied(&component_trait_req(cid), &pp_r).is_ok());
            assert!(trait_req_satisfied(&component_trait_req(cid), &joat_r).is_err());
        }
        assert!(trait_req_satisfied(&component_trait_req(ComponentId::RetroBomb), &ca_r).is_ok());
        assert!(
            trait_req_satisfied(&component_trait_req(ComponentId::RetroBomb), &joat_r).is_err()
        );
        assert!(trait_req_satisfied(&component_trait_req(ComponentId::HushABoom), &ss_r).is_ok());
        assert!(
            trait_req_satisfied(&component_trait_req(ComponentId::HushABoom), &joat_r).is_err()
        );

        // 3. RetroBomb reverts terraformed enemy environment back toward original_env even through defenses.
        let mut g = crate::galaxy::generate_galaxy_with_races(312, 20, 2, 400.0, 400.0, ca_r);
        g.empires.get_mut(&1).unwrap().tech = TechLevels::new(12, 12, 12, 12, 12, 12);
        let retro_bomber = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "CA Retro Bomber".into(),
                hull: HullId::Bomber,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticScoop,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::RetroBomb,
                        count: 2,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let e2_idx = g
            .planets
            .iter()
            .position(|p| p.owner == Some(2) && p.is_homeworld)
            .unwrap();
        let (ex, ey, epid) = (
            g.planets[e2_idx].x,
            g.planets[e2_idx].y,
            g.planets[e2_idx].id,
        );
        g.planets[e2_idx].original_env = Environment::new(20, 20, 20);
        g.planets[e2_idx].env = Environment::new(50, 50, 50);
        g.planets[e2_idx].defenses = 80;
        g.planets[e2_idx].starbase = None;
        g.fleets.retain(|_, f| f.owner != 2);
        let r_fid = g.next_fleet_id;
        g.next_fleet_id += 1;
        g.fleets.insert(
            r_fid,
            Fleet {
                id: r_fid,
                name: "Retro Strike".into(),
                owner: 1,
                x: ex,
                y: ey,
                ships: [(retro_bomber, 3)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ex,
                    y: ey,
                    planet_id: Some(epid),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Bombard,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[e2_idx].env.grav, 44);
        assert_eq!(g.planets[e2_idx].env.temp, 44);

        // 4. AR starts Turn 0 with 2 ARM MidgetMiners, mines innately via floor(sqrt(pop/100)),
        //    and follows Classic ChgPopFromPlanet die-off on negative-hab red worlds.
        let ar_r = race_preset(Prt::Ar);
        let mut g_ar = crate::galaxy::generate_galaxy_with_races(313, 20, 2, 400.0, 400.0, ar_r);
        let ar_miners: u32 = g_ar
            .fleets
            .values()
            .filter(|f| f.owner == 1 && f.name.contains("Miner"))
            .map(|f| f.total_ships())
            .sum();
        assert_eq!(
            ar_miners, 2,
            "AR+ARM preset must spawn 2 starter MidgetMiners"
        );
        let ar_hw_idx = g_ar
            .planets
            .iter()
            .position(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        let surf_before = g_ar.planets[ar_hw_idx].surface.ironium;
        g_ar.planets[ar_hw_idx].env = Environment::new(1, 99, 99);
        g_ar.planets[ar_hw_idx].population = 8_000;
        resolve_turn(&mut g_ar, &BTreeMap::new());
        assert!(
            g_ar.planets[ar_hw_idx].population < 8_000,
            "AR colonists should follow standard Classic red-planet die-off: {}",
            g_ar.planets[ar_hw_idx].population
        );
        assert!(
            g_ar.planets[ar_hw_idx].surface.ironium > surf_before,
            "AR orbital colony should innately mine via sqrt(pop/100)"
        );
    }

    #[test]
    fn mine_sweeping_reveals_sweeper_fleet_and_logs_exact_coordinates() {
        use crate::rules::race_preset;
        use crate::state::{ComponentId, HullId, MineType, Minefield, SlotAssignment};
        use crate::visibility::build_player_view;

        let mut g = crate::galaxy::generate_galaxy_with_races(
            612,
            16,
            2,
            800.0,
            800.0,
            race_preset(Prt::Sd),
        );
        // Move all Empire 1 planets & fleets far away (50, 50) so only the minefield at (620, 640) is near Emp 2.
        for p in &mut g.planets {
            if p.owner == Some(1) {
                p.x = 50.0;
                p.y = 50.0;
            }
        }
        g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);

        g.empires.get_mut(&2).unwrap().tech = TechLevels::new(6, 8, 6, 8, 6, 4);
        let sweeper_did = add_design_to_empire(
            &mut g,
            2,
            ShipDesign {
                id: 0,
                name: "Beam Sweeper".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::DaddyLongLegs7,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::PhaserBazooka,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::PhaserBazooka,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;

        // Place Emp 1 Standard minefield at (620, 640) with 300 mines: first turn partial sweep, second turn full clear!
        g.minefields.insert(
            701,
            Minefield {
                id: 701,
                owner: 1,
                x: 620.0,
                y: 640.0,
                mine_type: MineType::Standard,
                mines: 300,
            },
        );
        let sw_fid = 8801;
        g.fleets.insert(
            sw_fid,
            Fleet {
                id: sw_fid,
                name: "Enemy Sweeper".into(),
                owner: 2,
                x: 623.0,
                y: 640.0,
                ships: [(sweeper_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan {
                    allow_mine_sweep: true,
                    ..BattlePlan::default()
                },
                waypoints: vec![],
            },
        );

        // Turn 1: partial sweep (2 * 26 * 2^2 = 208 swept, ~86 left after decay) -> logs "(620, 640)" AND reveals sw_fid!
        resolve_turn(&mut g, &BTreeMap::new());
        let v1_part = build_player_view(&g, 1).unwrap();
        assert!(
            v1_part.scanned_fleets.iter().any(|sf| sf.id == sw_fid),
            "Sweeper fleet must be visible to minefield owner after partial sweep"
        );
        assert!(
            v1_part
                .turn_log
                .iter()
                .any(|e| e.message.contains("swept") && e.message.contains("(620, 640)")),
            "Partial mine-sweep log must include exact coordinates (620, 640): {:?}",
            v1_part.turn_log
        );

        // Turn 2: full clear down to 0 mines (minefield deleted!) -> STILL reveals sw_fid on the turn it cleared the field!
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(g.minefields.is_empty());
        let v1_clear = build_player_view(&g, 1).unwrap();
        assert!(
            v1_clear.scanned_fleets.iter().any(|sf| sf.id == sw_fid),
            "Sweeper fleet must remain visible on the turn it clears the minefield to 0"
        );
        assert!(
            v1_clear.turn_log.iter().any(
                |e| e.message.contains("swept and cleared") && e.message.contains("(620, 640)")
            ),
            "Cleared mine-sweep log must include exact coordinates (620, 640): {:?}",
            v1_clear.turn_log
        );
    }

    #[test]
    fn scanned_fleet_reports_observed_velocity_vector_and_warp_after_move() {
        use crate::visibility::build_player_view;
        let mut g = generate_galaxy(41, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.tech = crate::state::TechLevels::new(6, 6, 6, 6, 12, 6);
        }
        g.fleets.retain(|_, f| f.owner == 1);

        let e2_did = g
            .empires
            .get(&2)
            .unwrap()
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        let fid = 9101;
        g.fleets.insert(
            fid,
            Fleet {
                id: fid,
                name: "Enemy Scout".into(),
                owner: 2,
                x: hx + 10.0,
                y: hy,
                ships: [(e2_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 110.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let v1_moving = build_player_view(&g, 1).unwrap();
        let sf = v1_moving
            .scanned_fleets
            .iter()
            .find(|s| s.id == fid)
            .expect("Empire 1 should scan moving Empire 2 scout");
        assert_eq!(sf.warp, 6);
        assert!((sf.heading_dx - 36.0).abs() < 0.2, "dx={}", sf.heading_dx);
        assert!(sf.heading_dy.abs() < 0.2, "dy={}", sf.heading_dy);

        // Next turn clear its waypoints -> stationary fleet reports warp=0, heading=0
        g.fleets.get_mut(&fid).unwrap().waypoints.clear();
        resolve_turn(&mut g, &BTreeMap::new());
        let v1_still = build_player_view(&g, 1).unwrap();
        let sf_still = v1_still
            .scanned_fleets
            .iter()
            .find(|s| s.id == fid)
            .expect("Empire 1 should still scan stationary Empire 2 scout");
        assert_eq!(sf_still.warp, 0);
        assert_eq!(sf_still.heading_dx, 0.0);
        assert_eq!(sf_still.heading_dy, 0.0);
    }

    #[test]
    fn destroying_intercepted_target_clears_intercept_without_lost_track_log() {
        let mut g = generate_galaxy(53, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.tech = crate::state::TechLevels::new(8, 8, 8, 8, 8, 8);
        }
        g.fleets.retain(|_, f| f.owner == 1);

        let destroyer_design = crate::state::ShipDesign {
            id: 901,
            name: "Hunter".into(),
            hull: HullId::Destroyer,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 1,
                    component: crate::state::ComponentId::BetaTorpedo,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: crate::state::ComponentId::XRayLaser,
                    count: 1,
                },
            ],
        };
        let hunter_did = add_design_to_empire(&mut g, 1, destroyer_design)
            .unwrap()
            .id;
        let e2_scout_did = g
            .empires
            .get(&2)
            .unwrap()
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;

        let target_fid = 9501;
        g.fleets.insert(
            target_fid,
            Fleet {
                id: target_fid,
                name: "Prey".into(),
                owner: 2,
                x: hx + 20.0,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan {
                    tactic: crate::state::BattleTactic::MaximizeDamage,
                    ..BattlePlan::default()
                },
                waypoints: vec![],
            },
        );

        let killer_fid = 9502;
        g.fleets.insert(
            killer_fid,
            Fleet {
                id: killer_fid,
                name: "Hunter One".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(hunter_did, 4)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 800,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 20.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: Some(target_fid),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );

        let trailing_fid = 9503;
        g.fleets.insert(
            trailing_fid,
            Fleet {
                id: trailing_fid,
                name: "Hunter Backup".into(),
                owner: 1,
                x: hx - 80.0,
                y: hy,
                ships: [(hunter_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 800,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 20.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: Some(target_fid),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );

        // Turn 1: Hunter One catches and destroys Prey -> Battle clears intercept on both friendly fleets
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            !g.fleets.contains_key(&target_fid),
            "Prey should be destroyed"
        );
        assert!(
            g.fleets[&killer_fid].waypoints.is_empty(),
            "Completed intercept waypoint must clear after destroying target: {:?}",
            g.fleets[&killer_fid].waypoints
        );
        assert_eq!(
            g.fleets[&trailing_fid].waypoints[0].target_fleet_id, None,
            "Trailing friendly intercept targeting destroyed battle enemy must clear target_fleet_id"
        );

        // Turn 2: No bogus "lost track of target Fleet" log for Empire 1
        resolve_turn(&mut g, &BTreeMap::new());
        let emp1_logs: Vec<String> = g
            .turn_logs
            .get(&1)
            .into_iter()
            .flatten()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        assert!(
            !emp1_logs.iter().any(|m| m.contains("lost track of target")),
            "Must NOT log 'lost track' when Empire 1 destroyed the target: {:?}",
            emp1_logs
        );

        // Contrast: if a fleet genuinely vanishes / escapes outside our battle, "lost track" still fires
        let ghost_fid = 9599;
        g.fleets.insert(
            ghost_fid,
            Fleet {
                id: ghost_fid,
                name: "Escaped Ghost".into(),
                owner: 2,
                x: hx + 20.0,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        g.fleets
            .get_mut(&killer_fid)
            .unwrap()
            .waypoints
            .push(Waypoint {
                x: hx + 20.0,
                y: hy,
                planet_id: None,
                target_fleet_id: Some(ghost_fid),
                warp: 6,
                task: WaypointTask::None,
            });
        g.fleets.remove(&ghost_fid);
        resolve_turn(&mut g, &BTreeMap::new());
        let emp1_escape_logs: Vec<String> = g
            .turn_logs
            .get(&1)
            .into_iter()
            .flatten()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        assert!(
            emp1_escape_logs
                .iter()
                .any(|m| m.contains("lost track of target Fleet #9599")),
            "Genuine loss of unscanned/escaped target must still log 'lost track': {:?}",
            emp1_escape_logs
        );
    }

    #[test]
    fn patrol_same_turn_intercept_loop_cleanup_and_sd_sweeper_contact() {
        let mut g = generate_galaxy(97, 20, 2);
        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        g.planets[p1_idx].has_scanner = true;
        let (hx, hy) = (g.planets[p1_idx].x, g.planets[p1_idx].y);
        for p in &mut g.planets {
            if p.owner == Some(2) {
                p.x = hx + 350.0;
                p.y = hy;
            }
        }
        g.fleets.clear();

        if let Some(e1) = g.empires.get_mut(&1) {
            e1.tech = crate::state::TechLevels::new(8, 8, 8, 8, 8, 8);
        }
        let frigate_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Patrol Destroyer".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::DaddyLongLegs7,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::XRayLaser,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::XRayLaser,
                        count: 1,
                    },
                ],
            },
        )
        .expect("Patrol Destroyer design valid")
        .id;
        let emp2 = g.empires[&2].clone();
        let e2_scout_did = emp2.designs[0].id; // Scout

        // 1. Stationary Patrol intercepts a moving enemy on Turn 1 (same turn) and returns cleanly to Patrol post.
        let patrol_fid = 9701;
        let raider_fid = 9702;
        g.fleets.insert(
            patrol_fid,
            Fleet {
                id: patrol_fid,
                name: "Interceptor".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(frigate_did, 3)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 900,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::Patrol {
                        radius: 100,
                        warp: 7,
                    },
                }],
            },
        );
        g.fleets.insert(
            raider_fid,
            Fleet {
                id: raider_fid,
                name: "Raider".into(),
                owner: 2,
                x: hx + 40.0,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 40.0,
                    y: hy + 25.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            !g.fleets.contains_key(&raider_fid),
            "Patrol fleet must intercept on Turn 1 (same turn) before raider escapes"
        );
        let p_fl = &g.fleets[&patrol_fid];
        assert_eq!(p_fl.waypoints.len(), 1);
        assert!(matches!(
            p_fl.waypoints[0].task,
            WaypointTask::Patrol {
                radius: 100,
                warp: 7
            }
        ));
        assert!(
            g.turn_logs.get(&1).is_some_and(|l| l.iter().any(|ev| {
                crate::turn_log::format_turn_event(&g, 1, ev).contains("scrambled to intercept")
            })),
            "Patrol scramble should be logged"
        );

        // 2. Multi-point Patrol loop [A, B] with repeat_orders=true advances cleanly and drops temp intercepts.
        let loop_fid = 9703;
        g.fleets.insert(
            loop_fid,
            Fleet {
                id: loop_fid,
                name: "Loop Guard".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(frigate_did, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 900,
                repeat_orders: true,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: hx,
                        y: hy,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 6,
                        task: WaypointTask::Patrol {
                            radius: 80,
                            warp: 7,
                        },
                    },
                    Waypoint {
                        x: hx + 30.0,
                        y: hy,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 6,
                        task: WaypointTask::Patrol {
                            radius: 80,
                            warp: 7,
                        },
                    },
                ],
            },
        );
        // Clear turn: loop advances A -> B and moves to B!
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            (g.fleets[&loop_fid].x - (hx + 30.0)).abs() < 0.5,
            "Multi-point Patrol loop should advance from A to B when clear"
        );
        // Enemy spawns inside B's radius at (hx+30, hy+20); another own fleet destroys it mid-turn after loop scrambles -> temp None wp cleaned without polluting loop.
        let dead_tgt_fid = 9704;
        g.fleets.insert(
            dead_tgt_fid,
            Fleet {
                id: dead_tgt_fid,
                name: "Bounty".into(),
                owner: 2,
                x: hx + 30.0,
                y: hy + 20.0,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        let killer2_fid = 9705;
        g.fleets.insert(
            killer2_fid,
            Fleet {
                id: killer2_fid,
                name: "Executioner".into(),
                owner: 1,
                x: hx + 30.0,
                y: hy + 20.0,
                ships: [(frigate_did, 3)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 900,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        g.fleets.get_mut(&loop_fid).unwrap().waypoints.insert(
            0,
            Waypoint {
                x: hx + 30.0,
                y: hy + 80.0,
                planet_id: None,
                target_fleet_id: Some(dead_tgt_fid),
                warp: 2, // Too slow to reach on T1; Executioner kills Bounty first
                task: WaypointTask::None,
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        let l_wps = &g.fleets[&loop_fid].waypoints;
        assert_eq!(
            l_wps.len(),
            2,
            "Repeat Patrol loop must not retain temp None waypoints: {:?}",
            l_wps
        );
        assert!(
            l_wps
                .iter()
                .all(|w| matches!(w.task, WaypointTask::Patrol { .. })),
            "Every waypoint in Patrol repeat loop should remain a Patrol waypoint: {:?}",
            l_wps
        );

        // 3. En-route Patrol fleet heading toward Patrol post spots enemy inside radius and queues intercept.
        g.fleets.remove(&loop_fid);
        g.fleets.remove(&killer2_fid);
        if let Some(pf) = g.fleets.get_mut(&patrol_fid) {
            pf.waypoints.clear();
        }
        let enroute_fid = 9706;
        let spot_fid = 9707;
        g.fleets.insert(
            enroute_fid,
            Fleet {
                id: enroute_fid,
                name: "Transit Guard".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(frigate_did, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 900,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 80.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5, // Moves 25 ly to hx+25 on Turn 1
                    task: WaypointTask::Patrol {
                        radius: 60,
                        warp: 7,
                    },
                }],
            },
        );
        g.fleets.insert(
            spot_fid,
            Fleet {
                id: spot_fid,
                name: "Flanker".into(),
                owner: 2,
                x: hx + 25.0,
                y: hy + 40.0,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(
            g.fleets[&enroute_fid].waypoints[0].target_fleet_id,
            Some(spot_fid),
            "En-route Patrol fleet should scramble toward enemy inside radius after moving"
        );

        // 4. SD minefield sweeper contact remains targetable by player Intercept order next turn.
        let hidden_sweeper_fid = 9708;
        g.fleets.insert(
            hidden_sweeper_fid,
            Fleet {
                id: hidden_sweeper_fid,
                name: "Dark Sweeper".into(),
                owner: 2,
                x: hx + 450.0,
                y: hy + 450.0,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        g.turn_mine_contacts
            .entry(1)
            .or_default()
            .insert(hidden_sweeper_fid);
        let mut sd_orders = BTreeMap::new();
        let mut o1 = EmpireOrders::default();
        o1.fleet_waypoints.insert(
            patrol_fid,
            vec![Waypoint {
                x: hx + 450.0,
                y: hy + 450.0,
                planet_id: None,
                target_fleet_id: Some(hidden_sweeper_fid),
                warp: 6,
                task: WaypointTask::None,
            }],
        );
        sd_orders.insert(1, o1);
        resolve_turn(&mut g, &sd_orders);
        let p_after = &g.fleets[&patrol_fid];
        assert!(
            (p_after.x - hx).abs() > 0.5 || (p_after.y - hy).abs() > 0.5,
            "Intercept order targeting prior-turn turn_mine_contacts sweeper must execute cleanly"
        );
    }

    #[test]
    fn patrol_chains_consecutive_kills_without_wasted_return_turn() {
        let mut g = generate_galaxy(83, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.tech = crate::state::TechLevels::new(10, 10, 10, 10, 10, 10);
        }
        g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);

        let hunter_did = add_design_to_empire(
            &mut g,
            1,
            crate::state::ShipDesign {
                id: 950,
                name: "Chain Hunter".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: crate::state::ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 1,
                        component: crate::state::ComponentId::BetaTorpedo,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 2,
                        component: crate::state::ComponentId::XRayLaser,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let e2_scout_did = g.empires[&2].designs[0].id;

        let patrol_fid = 9801;
        g.fleets.insert(
            patrol_fid,
            Fleet {
                id: patrol_fid,
                name: "Chainer".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(hunter_did, 4)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 2_000,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 7,
                    task: WaypointTask::Patrol {
                        radius: 80,
                        warp: 9,
                    },
                }],
            },
        );
        // Enemy 1 (25 ly E) and Enemy 2 (25 ly W) are both inside Patrol radius 80;
        // Enemy 3 (95 ly E) is outside the 80 ly anchor circle (must be ignored).
        for (eid_f, dx) in [(9802, 25.0f32), (9803, -25.0), (9804, 95.0)] {
            g.fleets.insert(
                eid_f,
                Fleet {
                    id: eid_f,
                    name: format!("Target {}", eid_f),
                    owner: 2,
                    x: hx + dx,
                    y: hy,
                    ships: [(e2_scout_did, 1)].into_iter().collect(),
                    armor_damage: BTreeMap::new(),
                    cargo_colonists: 0,
                    cargo_minerals: Minerals::zero(),
                    fuel: 400,
                    repeat_orders: false,
                    battle_plan: BattlePlan::default(),
                    waypoints: vec![],
                },
            );
        }

        // Turn 1: Patrol scrambles from (hx, hy), kills closer/tie Enemy 1 at (hx+25 or hx-25).
        resolve_turn(&mut g, &BTreeMap::new());
        let alive_after_t1 = [9802u32, 9803]
            .into_iter()
            .filter(|id| g.fleets.contains_key(id))
            .count();
        assert_eq!(alive_after_t1, 1, "Turn 1 must destroy first intruder");

        // Turn 2: Returning Patrol at (+-25, 0) must chain immediately onto the second intruder
        // WITHOUT wasting Turn 2 returning to (hx, hy) first!
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            !g.fleets.contains_key(&9802) && !g.fleets.contains_key(&9803),
            "Turn 2 must chain-kill second intruder immediately instead of flying home idle"
        );

        // Turn 3: Only outside-radius 9804 (95 ly > 80 ly) remains -> Patrol returns toward (hx, hy) without chasing it.
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            g.fleets.contains_key(&9804),
            "Patrol must NOT drift outside anchor radius 80 ly to chase 9804 at 95 ly"
        );
        assert!(
            (g.fleets[&patrol_fid].x - hx).abs() < 0.5
                && (g.fleets[&patrol_fid].y - hy).abs() < 0.5,
            "Once anchor zone is clear, Patrol returns to post ({}, {}): {:?}",
            hx,
            hy,
            g.fleets[&patrol_fid]
        );
    }

    #[test]
    fn patrol_intercept_under_half_ly_snaps_and_fights_without_bouncing_home() {
        let mut g = generate_galaxy(911, 16, 2);
        let (hx, hy) = {
            let p1 = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (p1.x, p1.y)
        };
        g.fleets.clear();
        {
            let e1 = g.empires.get_mut(&1).unwrap();
            e1.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        }
        let hunter_did = add_design_to_empire(
            &mut g,
            1,
            crate::state::ShipDesign {
                id: 951,
                name: "Snap Hunter".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: crate::state::ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 1,
                        component: crate::state::ComponentId::BetaTorpedo,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 2,
                        component: crate::state::ComponentId::XRayLaser,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let e2_scout_did = g.empires[&2].designs[0].id;

        // Case 1: Stationary enemy 81.4 ly E of anchor (Warp 9 = 81.0 ly/yr -> lands 0.4 ly short on Turn 1).
        let patrol_fid = 9811;
        let enemy_fid = 9812;
        g.fleets.insert(
            patrol_fid,
            Fleet {
                id: patrol_fid,
                name: "Snap Patrol".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(hunter_did, 4)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 2_000,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 9,
                    task: WaypointTask::Patrol {
                        radius: 100,
                        warp: 9,
                    },
                }],
            },
        );
        g.fleets.insert(
            enemy_fid,
            Fleet {
                id: enemy_fid,
                name: "Near Miss Target".into(),
                owner: 2,
                x: hx + 81.4,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );

        // Turn 1: Patrol scrambles at Warp 9 (81.0 ly), landing 0.4 ly short; intercept wp[0] must stay intact.
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            g.fleets.contains_key(&enemy_fid),
            "Target at 81.4 ly should still be 0.4 ly ahead after a Warp 9 (81 ly) leg"
        );
        assert_eq!(
            g.fleets[&patrol_fid].waypoints[0].target_fleet_id,
            Some(enemy_fid),
            "Near-miss (<0.5 ly but different coord_key) must keep intercept wp[0] for next turn"
        );

        // Turn 2: Patrol snaps the remaining 0.4 ly onto the target and kills it WITHOUT bouncing home.
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            !g.fleets.contains_key(&enemy_fid),
            "Turn 2 must snap onto the <0.5 ly target and destroy it instead of bouncing back to Patrol post"
        );
        assert_eq!(
            g.fleets[&patrol_fid].waypoints.len(),
            1,
            "Temporary intercept waypoint must be cleared after killing the target"
        );
        assert!(
            matches!(
                g.fleets[&patrol_fid].waypoints[0].task,
                WaypointTask::Patrol { .. }
            ),
            "Patrol waypoint must remain after killing target"
        );
        let t2_scrambles = g
            .turn_logs
            .get(&1)
            .map(|v| {
                v.iter()
                    .filter(|ev| matches!(ev, TurnEvent::PatrolScrambled { .. }))
                    .count()
            })
            .unwrap_or(0);
        assert_eq!(
            t2_scrambles, 0,
            "Continuing existing intercept must not emit duplicate scramble logs"
        );

        // Case 2: Returning patrol fleet (40 ly away from post) starts 0.3 ly from a fresh stationary enemy.
        let enemy2_fid = 9813;
        g.fleets.get_mut(&patrol_fid).unwrap().x = hx + 40.0;
        g.fleets.get_mut(&patrol_fid).unwrap().y = hy;
        g.fleets.insert(
            enemy2_fid,
            Fleet {
                id: enemy2_fid,
                name: "Point Blank Target".into(),
                owner: 2,
                x: hx + 40.3,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            !g.fleets.contains_key(&enemy2_fid),
            "Returning patrol scrambling on a <0.5 ly stationary target must snap and fight instead of flying home"
        );
        assert!(
            (g.fleets[&patrol_fid].x - (hx + 40.3)).abs() < 0.05,
            "Patrol fleet must remain at combat coordinates this turn, not bounce to anchor"
        );
    }

    #[test]
    fn classic_repair_rates_fort_no_refuel_zero_cost_sb_upgrade_and_sb_sweep() {
        let mut g = generate_galaxy(907, 16, 2);
        {
            let e1 = g.empires.get_mut(&1).unwrap();
            e1.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
            e1.race = crate::rules::race_preset(Prt::Is);
            e1.race.lrts.insert(Lrt::Isb);
        }

        // 1. OrbitalFort does NOT refuel ships, repairs 8% (16% for IS); SuperFuelXport adds +10%
        let fort_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Repair Fort".into(),
                hull: HullId::OrbitalFort,
                slots: vec![],
            },
        )
        .unwrap()
        .id;
        let dd_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Test DD".into(),
                hull: HullId::Destroyer,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            },
        )
        .unwrap()
        .id; // Destroyer armor = 160 in Milestone A
        let sfx_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Test SFX".into(),
                hull: HullId::SuperFuelXport,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 2,
                }],
            },
        )
        .unwrap()
        .id;

        let p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let (hx, hy) = (g.planets[p_idx].x, g.planets[p_idx].y);
        g.planets[p_idx].starbase = Some(fort_d);
        g.planets[p_idx].queue.clear();
        g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);

        let fid_fort = 9901;
        g.fleets.insert(
            fid_fort,
            Fleet {
                id: fid_fort,
                name: "Damaged DD".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(dd_d, 1), (sfx_d, 1)].into_iter().collect(),
                armor_damage: [(dd_d, 100)].into_iter().collect(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 10,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        // OrbitalFort must NOT refuel to fleet cap (2500); only SuperFuelXport's 200 fuel_gen/yr applies (10 -> 210).
        assert_eq!(
            g.fleets[&fid_fort].fuel, 210,
            "OrbitalFort must not refuel fleet above SFX 200 fuel_gen"
        );
        // IS + OrbitalFort = 16% + SuperFuelXport +10% = 26% of 200 (Destroyer base armor) = 52 HP repaired -> 100 - 52 = 48 left
        let expected_dmg = 100 - ((200 * 26usize).div_ceil(100) as u32);
        assert_eq!(g.fleets[&fid_fort].armor_damage[&dd_d], expected_dmg);

        // 2. Zero-cost same-hull starbase downgrade completes immediately without blocking queue!
        let bare_sb = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Light SB".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![],
            },
        )
        .unwrap()
        .id;
        let armed_sb = g.empires[&1]
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalStarbase && !d.slots.is_empty())
            .unwrap()
            .id;
        g.planets[p_idx].starbase = Some(armed_sb);
        g.planets[p_idx].surface = Minerals::zero();
        g.planets[p_idx].population = 1000;
        g.planets[p_idx].factories = 0;
        g.planets[p_idx].queue = vec![
            BuildQueueItem::new(QueueItemKind::Starbase(bare_sb), 1),
            BuildQueueItem::new(QueueItemKind::AutoMine, 1),
        ];
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[p_idx].starbase, Some(bare_sb));
        assert_eq!(g.planets[p_idx].queue.len(), 1);
        assert_eq!(g.planets[p_idx].queue[0].kind, QueueItemKind::AutoMine);

        // 3. Starbase mine sweep does NOT double-count +1 range and skips Sappers
        let sweep_sb = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Laser+Sapper SB".into(),
                hull: HullId::OrbitalFort,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::Laser, // 10 dmg, SB range 1+1 = 2 -> 4x = 40 (not 3^2 = 90!)
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::PulsedSapper, // sapper must NOT sweep mines
                        count: 10,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        g.planets[p_idx].starbase = Some(sweep_sb);
        g.minefields.insert(
            999,
            Minefield {
                id: 999,
                owner: 2,
                x: hx,
                y: hy,
                mine_type: MineType::Standard,
                mines: 1000,
            },
        );
        let planets_inside = g
            .planets
            .iter()
            .filter(|p| (p.x - hx).powi(2) + (p.y - hy).powi(2) <= 1000.0)
            .count();
        let decay_rate = (0.02 + 0.04 * planets_inside as f32).min(0.50);
        let expected_decay = ((1000.0f32 * decay_rate).floor() as u64).max(10);
        resolve_turn(&mut g, &BTreeMap::new());
        // 1000 - decay - 40 swept (10 * 2^2, 0 sapper)
        assert_eq!(g.minefields[&999].mines, 1000 - expected_decay - 40);
    }

    #[test]
    fn pp_packet_half_decay_and_launch_half_turn_parity() {
        use crate::rules::race_preset;

        let run_case = |prt: Prt| -> (u32, u32) {
            let mut g = generate_galaxy(921, 20, 2);
            if let Some(e1) = g.empires.get_mut(&1) {
                e1.race = race_preset(prt);
            }
            let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
            let p2_id = g.planets[p2_idx].id;
            g.planets[p2_idx].x = 593.0;
            g.planets[p2_idx].y = 553.0;
            g.planets[p2_idx].starbase = None;
            g.planets[p2_idx].defenses = 0;
            g.planets[p2_idx].population = 117_178;
            // Launch 100 kT Boranium packet at Warp 12 (safe W9 -> +3 overfling) from 86.93 ly away.
            g.packets.insert(
                501,
                MineralPacket {
                    id: 501,
                    owner: 1,
                    x: 513.0,
                    y: 519.0,
                    dest_planet_id: p2_id,
                    warp: 12,
                    safe_warp: 9,
                    minerals: Minerals::new(0, 100, 0),
                },
            );
            // Turn 1: launch half-turn (72 ly) -> stops 14.93 ly short
            move_and_resolve_packets(&mut g, &[501], true);
            let after_launch_kt = g.packets[&501].minerals.boranium;
            // Turn 2: arrival leg (14.93 ly) -> hits Lower Cove
            move_and_resolve_packets(&mut g, &[501], false);
            assert!(g.packets.is_empty());
            let pop_lost = 117_178 - g.planets[p2_idx].population;
            (after_launch_kt, pop_lost)
        };

        let (joat_mid, joat_kill) = run_case(Prt::Joat);
        let (pp_mid, pp_kill) = run_case(Prt::Pp);

        assert_eq!(
            joat_mid, 75,
            "Non-PP +3 overfling loses 25 kT on 0.5 yr launch leg"
        );
        assert_eq!(joat_kill, 7_487, "Non-PP 71 kT W12 impact kills 7,487 pop");
        assert_eq!(
            pp_mid, 87,
            "PP half-decay loses round(12.5) = 13 kT on 0.5 yr launch leg"
        );
        assert_eq!(pp_kill, 8_964, "PP 85 kT W12 impact kills 8,964 pop");
    }

    #[test]
    fn combat_turn_log_reports_ships_and_kt_lost_and_zero_shot_disengage() {
        let mut g = generate_galaxy(922, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        for eid in [1, 2] {
            if let Some(emp) = g.empires.get_mut(&eid) {
                emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
            }
        }
        g.fleets.clear();

        let killer_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 960,
                name: "Torp Destroyer".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::BetaTorpedo,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::BetaTorpedo,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let slow_beam_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 961,
                name: "Slow Beam Frigate".into(),
                hull: HullId::Frigate,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::XRayLaser,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let e2_scout_did = g.empires[&2]
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .clone();
        let e2_scout_mass = {
            let e2 = &g.empires[&2];
            compute_design_stats_for_race(&e2_scout_did, &e2.tech, &e2.race).mass
        };

        // Case 1: Lethal battle at (hx + 30, hy)
        g.fleets.insert(
            9601,
            Fleet {
                id: 9601,
                name: "Lethal Hunter".into(),
                owner: 1,
                x: hx + 30.0,
                y: hy,
                ships: [(killer_did, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        g.fleets.insert(
            9602,
            Fleet {
                id: 9602,
                name: "Doomed Scout".into(),
                owner: 2,
                x: hx + 30.0,
                y: hy,
                ships: [(e2_scout_did.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );

        // Case 2: Zero-shot disengage battle at (hx - 40, hy) (WM/faster scout outruns QuickJump5 range-1 frigate)
        g.fleets.insert(
            9603,
            Fleet {
                id: 9603,
                name: "Slow Patrol".into(),
                owner: 1,
                x: hx - 40.0,
                y: hy,
                ships: [(slow_beam_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        // Warp 7 unarmed scout vs Warp 5 range-1 frigate -> higher battle speed, flees 7 steps with 0 shots.
        let fast_scout_did = add_design_to_empire(
            &mut g,
            2,
            ShipDesign {
                id: 962,
                name: "Runner Scout".into(),
                hull: HullId::Scout,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                }],
            },
        )
        .unwrap()
        .id;
        g.fleets.insert(
            9604,
            Fleet {
                id: 9604,
                name: "Runner".into(),
                owner: 2,
                x: hx - 40.0,
                y: hy,
                ships: [(fast_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let e1_logs: Vec<String> = g
            .turn_logs
            .get(&1)
            .into_iter()
            .flatten()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        let lethal_expected = format!(
            "Won — Lost 0 ships (0 kT), Enemy lost 1 ship ({} kT).",
            e2_scout_mass
        );
        assert!(
            e1_logs
                .iter()
                .any(|m| m.starts_with("Battle at ") && m.contains(&lethal_expected)),
            "Expected concise lethal battle summary '{}', got logs: {:?}",
            lethal_expected,
            e1_logs
        );
        assert!(
            e1_logs
                .iter()
                .any(|m| m.starts_with("Battle at ") && m.contains("Enemy disengaged (0 shots).")),
            "Expected zero-shot disengage log instead of false win, got logs: {:?}",
            e1_logs
        );
        let e2_logs: Vec<String> = g
            .turn_logs
            .get(&2)
            .into_iter()
            .flatten()
            .map(|ev| crate::turn_log::format_turn_event(&g, 2, ev))
            .collect();
        assert!(
            e2_logs
                .iter()
                .any(|m| m.starts_with("Battle at ") && m.contains("Disengaged (0 shots).")),
            "Fleeing side should log 'Disengaged (0 shots).', got: {:?}",
            e2_logs
        );
    }

    #[test]
    fn queued_wp1_intercept_refreshes_coords_for_visible_moving_target() {
        let mut g = generate_galaxy(923, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        for eid in [1, 2] {
            if let Some(emp) = g.empires.get_mut(&eid) {
                emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
            }
        }
        g.fleets.clear();

        let scout_hunter = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 970,
                name: "AWACS Chaser".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::RhinoScanner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        // Replace Possum zero-slot above with clean RhinoScanner on Destroyer utility slot 3.
        let e2_scout_did = g.empires[&2].designs[0].id;

        let ally_awacs = 9701;
        g.fleets.insert(
            ally_awacs,
            Fleet {
                id: ally_awacs,
                name: "AWACS".into(),
                owner: 1,
                x: hx + 80.0,
                y: hy,
                ships: [(scout_hunter, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        // Visible moving enemy E_vis: starts at (hx + 80, hy + 20) -> flies 25 ly East to (hx + 105, hy + 20)
        let e_vis = 9702;
        g.fleets.insert(
            e_vis,
            Fleet {
                id: e_vis,
                name: "Visible Mover".into(),
                owner: 2,
                x: hx + 80.0,
                y: hy + 20.0,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 200.0,
                    y: hy + 20.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        // Dark unseen enemy E_dark far outside all scanners: stays hidden, queued wp coords must NOT leak!
        let e_dark = 9703;
        g.fleets.insert(
            e_dark,
            Fleet {
                id: e_dark,
                name: "Hidden Mover".into(),
                owner: 2,
                x: hx + 600.0,
                y: hy + 600.0,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 700.0,
                    y: hy + 600.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );

        let chaser_fid = 9704;
        g.fleets.insert(
            chaser_fid,
            Fleet {
                id: chaser_fid,
                name: "Queued Interceptor".into(),
                owner: 1,
                x: hx,
                y: hy + 20.0,
                ships: [(scout_hunter, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: hx + 16.0,
                        y: hy + 20.0,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 7,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: hx + 80.0,
                        y: hy + 20.0,
                        planet_id: None,
                        target_fleet_id: Some(e_vis),
                        warp: 7,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: hx + 600.0,
                        y: hy + 600.0,
                        planet_id: None,
                        target_fleet_id: Some(e_dark),
                        warp: 7,
                        task: WaypointTask::None,
                    },
                ],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let chaser = &g.fleets[&chaser_fid];
        let e_vis_after = &g.fleets[&e_vis];
        assert!(
            (e_vis_after.x - (hx + 105.0)).abs() < 0.05,
            "Enemy should have moved 25 ly East"
        );
        // wp[0] finished and popped; promoted wp[0] (formerly wp[1]) must now point to e_vis_after's NEW coords!
        assert_eq!(chaser.waypoints[0].target_fleet_id, Some(e_vis));
        assert!(
            (chaser.waypoints[0].x - e_vis_after.x).abs() < 0.01
                && (chaser.waypoints[0].y - e_vis_after.y).abs() < 0.01,
            "Promoted wp[0] must refresh to visible target's Turn-1 position ({}, {}), got ({}, {})",
            e_vis_after.x,
            e_vis_after.y,
            chaser.waypoints[0].x,
            chaser.waypoints[0].y
        );
        // Hidden target wp[1] must NOT leak new coordinates while invisible!
        assert_eq!(chaser.waypoints[1].target_fleet_id, Some(e_dark));
        assert!(
            (chaser.waypoints[1].x - (hx + 600.0)).abs() < 0.01,
            "Unseen target queued wp coords must NOT leak updated position: {:?}",
            chaser.waypoints[1]
        );
    }

    #[test]
    fn dummy_zero_dist_wp0_before_intercept_yields_to_pass2_and_tracks_live_target() {
        let mut g = generate_galaxy(924, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        for eid in [1, 2] {
            if let Some(emp) = g.empires.get_mut(&eid) {
                emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
            }
        }
        g.fleets.clear();

        let hunter_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 980,
                name: "Hunter DD".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::BetaTorpedo,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::XRayLaser,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::RhinoScanner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let e2_scout_did = g.empires[&2].designs[0].id;

        // Case 1 (#306 pattern): Dummy 0-ly wp[0] + INT wp[1] + Patrol wp[2]; visible target moves 25 ly North.
        let e1_fid = 9801;
        g.fleets.insert(
            e1_fid,
            Fleet {
                id: e1_fid,
                name: "Moving Target 1".into(),
                owner: 2,
                x: hx + 60.0,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 60.0,
                    y: hy + 25.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        let c1_fid = 9811;
        g.fleets.insert(
            c1_fid,
            Fleet {
                id: c1_fid,
                name: "Dummy Chaser 1".into(),
                owner: 1,
                x: hx,
                y: hy,
                ships: [(hunter_did, 4)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 1_500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: hx,
                        y: hy,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: hx + 60.0,
                        y: hy,
                        planet_id: None,
                        target_fleet_id: Some(e1_fid),
                        warp: 10,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: hx + 10.0,
                        y: hy,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 7,
                        task: WaypointTask::Patrol {
                            radius: 150,
                            warp: 9,
                        },
                    },
                ],
            },
        );

        // Case 2 (#307 pattern): Target starts 25 ly East and flies West ONTO interceptor's starting coords.
        let base2_x = hx + 200.0;
        let base2_y = hy;
        let e2_fid = 9802;
        g.fleets.insert(
            e2_fid,
            Fleet {
                id: e2_fid,
                name: "Inbound Target 2".into(),
                owner: 2,
                x: base2_x + 25.0,
                y: base2_y,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: base2_x,
                    y: base2_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        let c2_fid = 9812;
        g.fleets.insert(
            c2_fid,
            Fleet {
                id: c2_fid,
                name: "SwapChaser 2".into(),
                owner: 1,
                x: base2_x,
                y: base2_y,
                ships: [(hunter_did, 4)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 1_500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: base2_x,
                        y: base2_y,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: base2_x + 25.0,
                        y: base2_y,
                        planet_id: None,
                        target_fleet_id: Some(e2_fid),
                        warp: 10,
                        task: WaypointTask::None,
                    },
                ],
            },
        );

        // Case 3: Invisible target behind dummy wp[0] + Patrol -> Pass 2 logs lost track and falls back to Patrol.
        let base3_x = hx + 400.0;
        let base3_y = hy;
        let hidden_fid = 9803;
        g.fleets.insert(
            hidden_fid,
            Fleet {
                id: hidden_fid,
                name: "Hidden Target 3".into(),
                owner: 2,
                x: base3_x + 500.0,
                y: base3_y + 500.0,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        let c3_fid = 9813;
        g.fleets.insert(
            c3_fid,
            Fleet {
                id: c3_fid,
                name: "Blind Dummy Patrol 3".into(),
                owner: 1,
                x: base3_x,
                y: base3_y,
                ships: [(hunter_did, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 1_500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: base3_x,
                        y: base3_y,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: base3_x + 500.0,
                        y: base3_y + 500.0,
                        planet_id: None,
                        target_fleet_id: Some(hidden_fid),
                        warp: 10,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: base3_x + 20.0,
                        y: base3_y,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 7,
                        task: WaypointTask::Patrol {
                            radius: 50,
                            warp: 7,
                        },
                    },
                ],
            },
        );

        // Case 4: repeat_orders = true with [Dummy(0 ly), INT #e4] rotates Dummy and tracks live target in Pass 2.
        let base4_x = hx - 200.0;
        let base4_y = hy;
        let e4_fid = 9804;
        g.fleets.insert(
            e4_fid,
            Fleet {
                id: e4_fid,
                name: "Repeat Target 4".into(),
                owner: 2,
                x: base4_x - 40.0,
                y: base4_y,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: base4_x - 40.0,
                    y: base4_y + 25.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        let c4_fid = 9814;
        g.fleets.insert(
            c4_fid,
            Fleet {
                id: c4_fid,
                name: "Repeat Dummy Chaser 4".into(),
                owner: 1,
                x: base4_x,
                y: base4_y,
                ships: [(hunter_did, 4)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 1_500,
                repeat_orders: true,
                battle_plan: BattlePlan::default(),
                waypoints: vec![
                    Waypoint {
                        x: base4_x,
                        y: base4_y,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: base4_x - 40.0,
                        y: base4_y,
                        planet_id: None,
                        target_fleet_id: Some(e4_fid),
                        warp: 10,
                        task: WaypointTask::None,
                    },
                ],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());

        // Case 1 assertions
        assert!(
            !g.fleets.contains_key(&e1_fid),
            "Chaser 1 must track e1 to (hx+60, hy+25) and destroy it instead of hitting phantom (hx+60, hy)"
        );
        let c1 = &g.fleets[&c1_fid];
        assert!(
            (c1.x - (hx + 60.0)).abs() < 0.05 && (c1.y - (hy + 25.0)).abs() < 0.05,
            "Chaser 1 ended at ({}, {}), expected ({}, {})",
            c1.x,
            c1.y,
            hx + 60.0,
            hy + 25.0
        );
        assert_eq!(c1.waypoints.len(), 1);
        assert!(matches!(c1.waypoints[0].task, WaypointTask::Patrol { .. }));

        // Case 2 assertions
        assert!(
            !g.fleets.contains_key(&e2_fid),
            "Chaser 2 must stay at base2 and kill inbound e2 instead of flying to phantom (base2+25, base2)"
        );
        let c2 = &g.fleets[&c2_fid];
        assert!(
            (c2.x - base2_x).abs() < 0.05 && (c2.y - base2_y).abs() < 0.05,
            "Chaser 2 ended at ({}, {}), expected ({}, {})",
            c2.x,
            c2.y,
            base2_x,
            base2_y
        );

        // Case 3 assertions
        let emp1_logs: Vec<String> = g
            .turn_logs
            .get(&1)
            .into_iter()
            .flatten()
            .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
            .collect();
        assert!(
            emp1_logs
                .iter()
                .any(|m| m.contains("lost track of target Fleet #9803")),
            "Invisible target behind dummy wp[0] must trigger lost-track in Pass 2: {:?}",
            emp1_logs
        );
        let c3 = &g.fleets[&c3_fid];
        assert!(
            (c3.x - (base3_x + 20.0)).abs() < 0.05 && (c3.y - base3_y).abs() < 0.05,
            "Blind Dummy Patrol 3 should advance immediately to Patrol post ({}, {}), got ({}, {})",
            base3_x + 20.0,
            base3_y,
            c3.x,
            c3.y
        );
        assert_eq!(c3.waypoints.len(), 1);
        assert!(matches!(c3.waypoints[0].task, WaypointTask::Patrol { .. }));

        // Case 4 assertions
        assert!(
            !g.fleets.contains_key(&e4_fid),
            "Repeat-orders chaser 4 must yield to Pass 2 and destroy moving e4"
        );
        let c4 = &g.fleets[&c4_fid];
        assert!(
            (c4.x - (base4_x - 40.0)).abs() < 0.05 && (c4.y - (base4_y + 25.0)).abs() < 0.05,
            "Repeat Chaser 4 ended at ({}, {}), expected ({}, {})",
            c4.x,
            c4.y,
            base4_x - 40.0,
            base4_y + 25.0
        );
    }

    #[test]
    fn classic_remote_mining_stationary_surface_pooling_and_unowned_hauling() {
        let mut g = generate_galaxy(121, 24, 2);
        {
            let e1 = g.empires.get_mut(&1).unwrap();
            e1.tech = TechLevels::new(4, 4, 4, 4, 4, 4);
            e1.race = crate::rules::race_preset(Prt::Joat);
        }
        {
            let e2 = g.empires.get_mut(&2).unwrap();
            e2.tech = TechLevels::new(4, 4, 4, 4, 4, 4);
            e2.race = crate::rules::race_preset(Prt::Joat);
        }

        // Design a MiniMiner with 2x Robo-Mini Miner (rate 8/ship) and a Medium Freighter (200 kT cargo)
        let miner_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Test MiniMiner".into(),
                hull: HullId::MiniMiner,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::RoboMiniMiner,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::RoboMiniMiner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        let freight_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Test Freighter".into(),
                hull: HullId::MediumFreighter,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            },
        )
        .unwrap();
        let e2_freight_d = add_design_to_empire(
            &mut g,
            2,
            ShipDesign {
                id: 0,
                name: "Raider Freighter".into(),
                hull: HullId::MediumFreighter,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            },
        )
        .unwrap();

        let unowned_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let unowned_id = g.planets[unowned_idx].id;
        let (ux, uy) = {
            let p = &mut g.planets[unowned_idx];
            p.concentrations = Minerals::new(50, 20, 10);
            p.mining_depletion_accum = Minerals::zero();
            p.surface = Minerals::zero();
            (p.x, p.y)
        };
        let start_x = if ux > 20.0 { ux - 10.0 } else { ux + 10.0 };

        // Fleet 9101: Mixed MiniMiner + Medium Freighter flying in from 10 ly away -> must NOT mine on arrival turn!
        g.fleets.insert(
            9101,
            Fleet {
                id: 9101,
                name: "Moving Miner+Hauler".into(),
                owner: 1,
                x: start_x,
                y: uy,
                ships: [(miner_d.id, 1), (freight_d.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ux,
                    y: uy,
                    planet_id: Some(unowned_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::RemoteMine,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(
            g.planets[unowned_idx].surface,
            Minerals::zero(),
            "Moving miner must NOT remote-mine on arrival turn"
        );
        assert!(
            g.turn_logs[&1].iter().any(|ev| {
                crate::turn_log::format_turn_event(&g, 1, ev)
                    .contains("will begin remote mining next year")
            }),
            "Expected arrival-wait log, got: {:?}",
            g.turn_logs[&1]
        );
        assert_eq!(
            g.fleets[&9101].waypoints[0].task,
            WaypointTask::RemoteMine,
            "RemoteMine order must remain active for stationary turn"
        );

        // Turn 2 (stationary): rate=8 at 50/20/10% => floor(4.0)=4, floor(1.6)=1, floor(0.8)=0 (no .max(1)!)
        // Must go 100% to planet surface (NOT loaded into the paired Freighter's cargo hold).
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[unowned_idx].surface, Minerals::new(4, 1, 0));
        assert_eq!(g.fleets[&9101].cargo_minerals, Minerals::zero());
        assert!(
            g.turn_logs[&1].iter().any(|ev| {
                crate::turn_log::format_turn_event(&g, 1, ev).contains("+I:4 B:1 G:0 kT to surface")
            }),
            "Expected surface deposit log, got: {:?}",
            g.turn_logs[&1]
        );

        // Multi-fleet pooling & no split exploit: split 10 single-ship fleets at 10% conc -> total_rate=80 -> 8/8/8
        let p2_idx = g
            .planets
            .iter()
            .position(|p| p.owner.is_none() && p.id != unowned_id)
            .unwrap();
        let p2_id = g.planets[p2_idx].id;
        let (p2x, p2y) = {
            let p = &mut g.planets[p2_idx];
            p.concentrations = Minerals::new(10, 10, 10);
            p.mining_depletion_accum = Minerals::zero();
            p.surface = Minerals::zero();
            (p.x, p.y)
        };
        for i in 0..10u32 {
            g.fleets.insert(
                9200 + i,
                Fleet {
                    id: 9200 + i,
                    name: format!("SplitMiner {}", i),
                    owner: 1,
                    x: p2x,
                    y: p2y,
                    ships: [(miner_d.id, 1)].into_iter().collect(), // rate 8 each -> total 80
                    armor_damage: BTreeMap::new(),
                    cargo_colonists: 0,
                    cargo_minerals: Minerals::zero(),
                    fuel: 200,
                    repeat_orders: false,
                    battle_plan: BattlePlan::default(),
                    waypoints: vec![Waypoint {
                        x: p2x,
                        y: p2y,
                        planet_id: Some(p2_id),
                        target_fleet_id: None,
                        warp: 1,
                        task: WaypointTask::RemoteMine,
                    }],
                },
            );
        }
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(
            g.planets[p2_idx].surface,
            Minerals::new(8, 8, 8),
            "10 pooled rate-8 fleets at 10% conc must yield 8/8/8 (not 10x1=10)"
        );

        // Deep-space RemoteMine logs warning and clears task
        let (ds_x, ds_y) = (10..((g.width as i32) - 10))
            .map(|x| (x as f32, 15.0))
            .find(|&(x, y)| {
                !g.planets
                    .iter()
                    .any(|p| (p.x - x).abs() < 2.0 && (p.y - y).abs() < 2.0)
            })
            .unwrap();
        g.fleets.insert(
            9300,
            Fleet {
                id: 9300,
                name: "Space Miner".into(),
                owner: 1,
                x: ds_x,
                y: ds_y,
                ships: [(miner_d.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ds_x,
                    y: ds_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::RemoteMine,
                }],
            },
        );
        // Any empire (here Empire 2!) can load surface minerals from unowned planets via TransferCargo AND Transport!
        g.planets[p2_idx].surface = Minerals::new(50, 40, 30);
        g.fleets.insert(
            9400,
            Fleet {
                id: 9400,
                name: "E2 Hauler".into(),
                owner: 2,
                x: p2x,
                y: p2y,
                ships: [(e2_freight_d.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        // Manual FleetOp::TransferCargo load on unowned planet updates cargo AND empire planet_intel.surface immediately
        apply_fleet_op(
            &mut g,
            2,
            &FleetOp::TransferCargo {
                fleet_id: 9400,
                planet_id: p2_id,
                ironium: 20,
                boranium: 10,
                germanium: 5,
                colonists: 0,
            },
        )
        .unwrap();
        assert_eq!(g.fleets[&9400].cargo_minerals, Minerals::new(20, 10, 5));
        assert_eq!(g.planets[p2_idx].surface, Minerals::new(30, 30, 25));
        assert_eq!(
            g.empires[&2].planet_intel[&p2_id].surface,
            Some(Minerals::new(30, 30, 25))
        );

        // Waypoint Transport LoadAll + LoadDunnage on unowned planet loads minerals for Empire 2,
        // while Colonist LoadAll on unowned planet logs uninhabited warning without blocking mineral haul.
        let mut ord = BTreeMap::new();
        let mut o2 = EmpireOrders::default();
        o2.fleet_waypoints.insert(
            9400,
            vec![Waypoint {
                x: p2x,
                y: p2y,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::Transport(TransportOrder {
                    ironium: CargoAction::LoadAll,
                    boranium: CargoAction::LoadDunnage,
                    germanium: CargoAction::LoadAmount(15),
                    colonists: CargoAction::LoadAll,
                    fuel: CargoAction::NoAction,
                }),
            }],
        );
        ord.insert(2, o2);
        resolve_turn(&mut g, &ord);
        assert!(g.turn_logs[&1].iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev).contains("not in orbit of any planet")
        }));
        assert_eq!(g.fleets[&9300].waypoints[0].task, WaypointTask::None);
        assert!(
            g.fleets[&9400].cargo_minerals.ironium >= 50
                && g.fleets[&9400].cargo_minerals.boranium >= 40
                && g.fleets[&9400].cargo_minerals.germanium >= 20,
            "E2 hauler should load unowned surface minerals: {:?}",
            g.fleets[&9400].cargo_minerals
        );
        assert!(g.turn_logs[&2].iter().any(|ev| {
            let m = crate::turn_log::format_turn_event(&g, 2, ev);
            m.contains("cannot load colonists") && m.contains("uninhabited")
        }));
    }

    #[test]
    fn remote_mine_runs_before_colonize_regardless_of_fleet_id() {
        let mut g = generate_galaxy(122, 20, 2);
        {
            let e1 = g.empires.get_mut(&1).unwrap();
            e1.tech = TechLevels::new(4, 4, 4, 4, 4, 4);
            e1.race = crate::rules::race_preset(Prt::Joat);
        }
        let miner_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Miner".into(),
                hull: HullId::MiniMiner,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::RoboMiner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap();
        let col_did = g.empires[&1]
            .designs
            .iter()
            .find(|d| {
                compute_design_stats_for_race(d, &g.empires[&1].tech, &g.empires[&1].race)
                    .can_colonize
            })
            .unwrap()
            .id;
        let p_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let pid = g.planets[p_idx].id;
        let (px, py) = {
            let p = &mut g.planets[p_idx];
            p.x = 400.0;
            p.y = 400.0;
            p.env = g.empires[&1].race.ideal_env();
            p.original_env = p.env;
            p.concentrations = Minerals::new(100, 100, 100);
            p.surface = Minerals::zero();
            (p.x, p.y)
        };
        // Give Colonizer a LOWER FleetId (9001) than stationary Miner (9999)
        g.fleets.insert(
            9001,
            Fleet {
                id: 9001,
                name: "Colonizer".into(),
                owner: 1,
                x: px,
                y: py,
                ships: [(col_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 500,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: px,
                    y: py,
                    planet_id: Some(pid),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Colonize,
                }],
            },
        );
        g.fleets.insert(
            9999,
            Fleet {
                id: 9999,
                name: "Stationary Miner".into(),
                owner: 1,
                x: px,
                y: py,
                ships: [(miner_d.id, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: px,
                    y: py,
                    planet_id: Some(pid),
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::RemoteMine,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[p_idx].owner, Some(1));
        assert!(
            g.turn_logs[&1].iter().any(|ev| {
                let m = crate::turn_log::format_turn_event(&g, 1, ev);
                m.contains("Stationary Miner remote-mined")
                    && m.contains("+I:12 B:12 G:12 kT to surface")
            }),
            "Stationary miner (higher FleetId) must extract before Colonize (lower FleetId): {:?}",
            g.turn_logs[&1]
        );
        assert!(g.planets[p_idx].surface.ironium >= 12);
    }

    #[test]
    fn mass_driver_slower_fling_to_lower_catcher_is_safe() {
        let mut g = generate_galaxy(101, 16, 2);
        if let Some(emp) = g.empires.get_mut(&1) {
            emp.tech = TechLevels::new(15, 10, 10, 10, 10, 10);
        }
        let sb_w7 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Driver W7 SB".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::SuperDriver7,
                    count: 1,
                }],
            },
        )
        .unwrap();
        assert_eq!(
            compute_design_stats(&sb_w7, &g.empires[&1].tech).driver_warp,
            7
        );

        let sb_w5 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Driver W5 SB".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::MassDriver5,
                    count: 1,
                }],
            },
        )
        .unwrap();
        assert_eq!(
            compute_design_stats(&sb_w5, &g.empires[&1].tech).driver_warp,
            5
        );

        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let pid1 = g.planets[p1_idx].id;
        let pid2 = g.planets[p2_idx].id;
        let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);

        g.planets[p1_idx].starbase = Some(sb_w7.id);
        g.planets[p1_idx].population = 500_000;
        g.planets[p1_idx].factories = 100;
        g.planets[p1_idx].surface = Minerals::new(2000, 2000, 2000);
        g.planets[p1_idx].queue.clear();

        g.planets[p2_idx].owner = Some(1);
        g.planets[p2_idx].x = x1 + 30.0;
        g.planets[p2_idx].y = y1;
        g.planets[p2_idx].starbase = Some(sb_w5.id);
        g.planets[p2_idx].population = 100_000;
        g.planets[p2_idx].defenses = 20;
        g.planets[p2_idx].surface = Minerals::zero();

        // Check clamping edge cases: 0 -> drv (7), <5 -> 5, >drv+3 -> 10
        for (req_w, expected_w) in [(0u8, 7u8), (2u8, 5u8), (15u8, 10u8), (5u8, 5u8)] {
            let mut ord_clamp = BTreeMap::new();
            let mut eo = EmpireOrders::default();
            eo.planet_packet_orders.insert(pid1, (Some(pid2), req_w));
            ord_clamp.insert(1, eo);
            apply_orders(&mut g, &ord_clamp);
            assert_eq!(
                g.planets[p1_idx].packet_warp, expected_w,
                "req_warp={req_w} should clamp to {expected_w}"
            );
        }

        // Launch 100kT Ironium at Warp 5 from W7 driver onto W5 catcher 30 ly away.
        let mut ord = BTreeMap::new();
        let mut eo = EmpireOrders {
            research_pct: Some(0),
            ..Default::default()
        };
        eo.planet_packet_orders.insert(pid1, (Some(pid2), 5));
        eo.planet_queues.insert(
            pid1,
            vec![BuildQueueItem::new(QueueItemKind::PacketIronium, 1)],
        );
        ord.insert(1, eo);

        resolve_turn(&mut g, &ord);
        assert_eq!(g.planets[p1_idx].packet_warp, 5);
        assert_eq!(g.packets.len(), 1);
        let pkt = g.packets.values().next().unwrap();
        assert_eq!(pkt.warp, 5);
        assert_eq!(pkt.safe_warp, 7);
        assert_eq!(
            pkt.minerals.ironium, 100,
            "Slower launch must suffer 0% decay"
        );

        // Turn 2: packet arrives at W5 catcher (12.5 + 25.0 = 37.5 >= 30.0) and is caught 100% safely!
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(g.packets.is_empty());
        assert!(g.planets[p2_idx].population >= 100_000);
        assert_eq!(g.planets[p2_idx].defenses, 20);
        assert!(
            g.planets[p2_idx].surface.ironium >= 100,
            "Expected >=100 Ironium safely caught, got {}",
            g.planets[p2_idx].surface.ironium
        );
        assert!(
            g.turn_logs[&1].iter().any(|ev| {
                crate::turn_log::format_turn_event(&g, 1, ev)
                    .contains("safely caught mineral packet")
            }),
            "Expected safe-catch log, got: {:?}",
            g.turn_logs[&1]
        );
    }

    #[test]
    fn chained_rendezvous_onto_intercepting_fleet_avoids_phantom_chase() {
        // Case A: Lower-ID Scout (F#7) rendezvousing with higher-ID Destroyer (F#14) intercepting Enemy (F#3).
        let mut g = generate_galaxy(102, 16, 2);
        for eid in [1, 2] {
            if let Some(emp) = g.empires.get_mut(&eid) {
                emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
            }
        }
        g.fleets.clear();
        let scanner_pid = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        g.planets[scanner_pid].x = 320.0;
        g.planets[scanner_pid].y = 235.0;
        g.planets[scanner_pid].has_scanner = true;

        let e1_scout = g.empires[&1].designs[0].id;
        let e2_scout = g.empires[&2].designs[0].id;
        let e1_dd = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Interceptor DD".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticDrive,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::RhinoScanner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;

        g.fleets.insert(
            3,
            Fleet {
                id: 3,
                name: "Enemy Scout".into(),
                owner: 2,
                x: 302.0,
                y: 245.0,
                ships: [(e2_scout, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 357.0,
                    y: 219.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        g.fleets.insert(
            14,
            Fleet {
                id: 14,
                name: "Destroyer".into(),
                owner: 1,
                x: 285.6,
                y: 239.9,
                ships: [(e1_dd, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 500,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 302.0,
                    y: 245.0,
                    planet_id: None,
                    target_fleet_id: Some(3),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );
        g.fleets.insert(
            7,
            Fleet {
                id: 7,
                name: "Friendly Scout".into(),
                owner: 1,
                x: 302.0,
                y: 245.0,
                ships: [(e1_scout, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 285.6,
                    y: 239.9,
                    planet_id: None,
                    target_fleet_id: Some(14),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let f14 = &g.fleets[&14];
        let f7 = &g.fleets[&7];
        assert!(
            f14.x > 315.0,
            "Destroyer F#14 should advance east toward moving Enemy F#3, got ({}, {})",
            f14.x,
            f14.y
        );
        let sep_a = (f7.x - f14.x).hypot(f7.y - f14.y);
        assert!(
            sep_a < 0.05,
            "Scout F#7 must rendezvous directly with F#14's post-move coords ({}, {}), got ({}, {}), sep={sep_a}",
            f14.x,
            f14.y,
            f7.x,
            f7.y
        );

        // Case B: Out-of-fuel Destroyer F#14 coasting at Warp 1 toward F#3, chased by Scout F#11.
        g.fleets.remove(&7);
        if let Some(f3) = g.fleets.get_mut(&3) {
            f3.x = 357.0;
            f3.y = 219.0;
            f3.waypoints = vec![Waypoint {
                x: 410.0,
                y: 219.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }];
        }
        if let Some(f14_mut) = g.fleets.get_mut(&14) {
            f14_mut.x = 335.1;
            f14_mut.y = 228.8;
            f14_mut.fuel = 0;
            f14_mut.waypoints = vec![Waypoint {
                x: 357.0,
                y: 219.0,
                planet_id: None,
                target_fleet_id: Some(3),
                warp: 7,
                task: WaypointTask::None,
            }];
        }
        g.fleets.insert(
            11,
            Fleet {
                id: 11,
                name: "Catcher Scout".into(),
                owner: 1,
                x: 357.0,
                y: 219.0,
                ships: [(e1_scout, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 335.1,
                    y: 228.8,
                    planet_id: None,
                    target_fleet_id: Some(14),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let f14_b = &g.fleets[&14];
        let f11_b = &g.fleets[&11];
        let sep_b = (f11_b.x - f14_b.x).hypot(f11_b.y - f14_b.y);
        assert!(
            sep_b < 0.05,
            "Scout F#11 must catch coasting Destroyer F#14 at ({}, {}) in 1 turn, got ({}, {}), sep={sep_b}",
            f14_b.x,
            f14_b.y,
            f11_b.x,
            f11_b.y
        );
    }

    #[test]
    fn mutual_intercept_cycle_with_lower_id_tail_resolves_deterministically() {
        let mut g = generate_galaxy(103, 16, 2);
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        g.fleets.clear();
        let scout = g.empires[&1].designs[0].id;

        g.fleets.insert(
            10,
            Fleet {
                id: 10,
                name: "Cycle A".into(),
                owner: 1,
                x: hx + 20.0,
                y: hy,
                ships: [(scout, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 40.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: Some(20),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );
        g.fleets.insert(
            20,
            Fleet {
                id: 20,
                name: "Cycle B".into(),
                owner: 1,
                x: hx + 40.0,
                y: hy,
                ships: [(scout, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 20.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: Some(10),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );
        g.fleets.insert(
            1,
            Fleet {
                id: 1,
                name: "Tail X".into(),
                owner: 1,
                x: hx + 20.0,
                y: hy + 10.0,
                ships: [(scout, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 250,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: hx + 20.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: Some(10),
                    warp: 6,
                    task: WaypointTask::None,
                }],
            },
        );

        resolve_turn(&mut g, &BTreeMap::new());
        let fa = &g.fleets[&10];
        let fb = &g.fleets[&20];
        let fx = &g.fleets[&1];
        assert!(
            (fa.x - fb.x).hypot(fa.y - fb.y) < 0.05,
            "Mutual intercept A ({}, {}) and B ({}, {}) must meet",
            fa.x,
            fa.y,
            fb.x,
            fb.y
        );
        assert!(
            (fx.x - fa.x).hypot(fx.y - fa.y) < 0.05,
            "Lower-ID tail X ({}, {}) must land on A's post-move pos ({}, {})",
            fx.x,
            fx.y,
            fa.x,
            fa.y
        );
    }

    #[test]
    fn auto_packet_standing_rules_repeat_every_turn_batch_and_preserve_priority() {
        let mut g = generate_galaxy(104, 16, 2);
        if let Some(emp) = g.empires.get_mut(&1) {
            emp.tech = TechLevels::new(15, 10, 10, 10, 10, 10);
            emp.research_pct = 0;
        }
        let sb_w7 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "AutoHub W7".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::SuperDriver7,
                    count: 1,
                }],
            },
        )
        .unwrap();
        let sb_w5 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "AutoCatch W5".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::MassDriver5,
                    count: 1,
                }],
            },
        )
        .unwrap();

        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let pid2 = g.planets[p2_idx].id;
        let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);

        g.planets[p1_idx].starbase = Some(sb_w7.id);
        g.planets[p1_idx].population = 1_000_000;
        g.planets[p1_idx].factories = 100;
        g.planets[p1_idx].mines = 0;
        g.planets[p1_idx].surface = Minerals::new(300, 50, 56);
        g.planets[p1_idx].packet_dest = Some(pid2);
        g.planets[p1_idx].packet_warp = 5;
        g.planets[p1_idx].queue = vec![
            BuildQueueItem::new(QueueItemKind::AutoFactory, 3),
            BuildQueueItem::new(QueueItemKind::AutoPacketMixed, 5),
            BuildQueueItem::new(QueueItemKind::AutoPacketIronium, 2),
        ];

        g.planets[p2_idx].owner = Some(1);
        g.planets[p2_idx].x = x1 + 30.0;
        g.planets[p2_idx].y = y1;
        g.planets[p2_idx].starbase = Some(sb_w5.id);
        g.planets[p2_idx].population = 100_000;
        g.planets[p2_idx].defenses = 15;
        g.planets[p2_idx].mines = 0;
        g.planets[p2_idx].factories = 0;
        g.planets[p2_idx].surface = Minerals::zero();

        // Turn 1: AutoFactory builds 3 (-12 G -> 44 G), AutoPacketMixed builds 1 (-44/44/44 -> 40/40/40),
        // AutoPacketIronium builds 2 (-220 I -> 200/0/0), merged into ONE packet (240/40/40) at W5!
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.planets[p1_idx].factories, 103);
        assert_eq!(g.planets[p1_idx].surface, Minerals::new(36, 6, 0));
        assert_eq!(g.planets[p1_idx].queue.len(), 3);
        assert_eq!(g.planets[p1_idx].queue[1].count, 5);
        assert_eq!(g.planets[p1_idx].queue[2].count, 2);
        assert_eq!(g.packets.len(), 1);
        let pkt1 = g.packets.values().next().unwrap();
        assert_eq!(pkt1.warp, 5);
        assert_eq!(pkt1.safe_warp, 7);
        assert_eq!(pkt1.minerals, Minerals::new(240, 40, 40));

        // Turn 2: Insufficient minerals on p1 -> skips cleanly without drain; Turn-1 packet caught safely at p2!
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(g.packets.is_empty());
        assert_eq!(g.planets[p2_idx].surface, Minerals::new(240, 40, 40));
        assert_eq!(g.planets[p2_idx].defenses, 15);
        assert!(g.planets[p2_idx].population >= 100_000);
        assert_eq!(g.planets[p1_idx].queue.len(), 3);

        // Turn 3: Replenish Ironium -> AutoPacketIronium automatically flings 100 I without new orders!
        g.planets[p1_idx].surface.ironium += 150;
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.packets.len(), 1);
        let pkt3 = g.packets.values().next().unwrap();
        assert_eq!(pkt3.minerals, Minerals::new(100, 0, 0));
        assert_eq!(pkt3.warp, 5);
    }

    #[test]
    fn auto_packet_skips_without_driver_or_dest_and_works_for_ar_and_same_turn_starbase() {
        let mut g = generate_galaxy(105, 16, 2);
        if let Some(emp) = g.empires.get_mut(&1) {
            emp.race = crate::rules::race_preset(Prt::Ar);
            emp.tech = TechLevels::new(20, 10, 10, 10, 10, 10);
            emp.research_pct = 0;
        }
        let sb_w5 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "AR Driver W5".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::MassDriver5,
                    count: 1,
                }],
            },
        )
        .unwrap();

        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let pid1 = g.planets[p1_idx].id;
        let pid2 = g.planets[p2_idx].id;
        let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);

        g.planets[p2_idx].owner = Some(1);
        g.planets[p2_idx].x = x1 + 30.0;
        g.planets[p2_idx].y = y1;
        g.planets[p2_idx].starbase = Some(sb_w5.id);
        g.planets[p2_idx].is_orbital_colony = true;
        g.planets[p2_idx].population = 100_000;

        // AR planet initially has no starbase; same-turn queue builds Starbase + runs AutoPacketIronium!
        g.planets[p1_idx].starbase = None;
        g.planets[p1_idx].is_orbital_colony = true;
        g.planets[p1_idx].population = 1_000_000;
        g.planets[p1_idx].env = crate::state::Environment::new(
            (g.empires[&1].race.ideal_env().grav + 10).min(100),
            g.empires[&1].race.ideal_env().temp,
            g.empires[&1].race.ideal_env().rad,
        );
        g.planets[p1_idx].surface = Minerals::new(2000, 2000, 2000);
        g.planets[p1_idx].packet_dest = None;

        // First verify apply_orders accepts AutoPacket* for AR, and skips safely without blocking AutoTerraform when dest is None.
        let mut ord_nodest = BTreeMap::new();
        let mut eo1 = EmpireOrders::default();
        eo1.planet_queues.insert(
            pid1,
            vec![
                BuildQueueItem::new(QueueItemKind::Starbase(sb_w5.id), 1),
                BuildQueueItem::new(QueueItemKind::AutoPacketIronium, 2),
                BuildQueueItem::new(QueueItemKind::AutoTerraform, 1),
            ],
        );
        ord_nodest.insert(1, eo1);
        resolve_turn(&mut g, &ord_nodest);
        assert_eq!(g.planets[p1_idx].starbase, Some(sb_w5.id));
        assert!(
            g.packets.is_empty(),
            "Must skip AutoPacket when packet_dest is None"
        );
        assert_eq!(
            g.planets[p1_idx].env.grav,
            g.empires[&1].race.ideal_env().grav + 9,
            "AutoPacket with no destination must not block subsequent AutoTerraform"
        );
        assert!(
            g.planets[p1_idx]
                .queue
                .iter()
                .any(|it| it.kind == QueueItemKind::AutoPacketIronium),
            "AR apply_orders & turn resolution must preserve standing AutoPacketIronium"
        );

        // Now reset starbase to None, set packet_dest, and verify same-turn Starbase completion + AutoPacket launch!
        g.planets[p1_idx].starbase = None;
        g.planets[p1_idx].population = 1_000_000;
        g.planets[p1_idx].surface = Minerals::new(2000, 2000, 2000);
        let mut ord_same_turn = BTreeMap::new();
        let mut eo2 = EmpireOrders::default();
        eo2.planet_packet_orders.insert(pid1, (Some(pid2), 5));
        eo2.planet_queues.insert(
            pid1,
            vec![
                BuildQueueItem::new(QueueItemKind::Starbase(sb_w5.id), 1),
                BuildQueueItem::new(QueueItemKind::AutoPacketIronium, 2),
            ],
        );
        ord_same_turn.insert(1, eo2);
        resolve_turn(&mut g, &ord_same_turn);
        assert_eq!(g.planets[p1_idx].starbase, Some(sb_w5.id));
        assert_eq!(
            g.packets.len(),
            1,
            "Same-turn Starbase completion must unlock AutoPacket launch"
        );
        assert_eq!(
            g.packets.values().next().unwrap().minerals,
            Minerals::new(200, 0, 0)
        );
    }

    #[test]
    fn t1_mineral_gifts_foreign_load_block_and_teammate_colonist_block() {
        let mut g = generate_galaxy(31, 18, 3);
        g.teams.insert(1, 1);
        g.teams.insert(2, 1);
        g.teams.insert(3, 3);

        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let p2_id = g.planets[p2_idx].id;
        let (p2x, p2y) = (g.planets[p2_idx].x, g.planets[p2_idx].y);
        g.planets[p2_idx].surface = Minerals::new(100, 100, 100);
        g.planets[p2_idx].concentrations = Minerals::zero();
        g.planets[p2_idx].is_homeworld = false;
        g.empires.get_mut(&2).unwrap().race.growth_rate = 0;
        let p2_pop_before = g.planets[p2_idx].population;

        let p3_idx = g.planets.iter().position(|p| p.owner == Some(3)).unwrap();
        let p3_id = g.planets[p3_idx].id;
        let (p3x, p3y) = (g.planets[p3_idx].x, g.planets[p3_idx].y);
        g.planets[p3_idx].surface = Minerals::new(100, 100, 100);
        g.planets[p3_idx].concentrations = Minerals::zero();
        g.planets[p3_idx].is_homeworld = false;
        g.planets[p3_idx].starbase = Some(
            g.empires[&3]
                .designs
                .iter()
                .find(|d| hull_spec(d.hull).is_starbase)
                .unwrap()
                .id,
        );

        let pu_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let pu_id = g.planets[pu_idx].id;
        let (pux, puy) = (g.planets[pu_idx].x, g.planets[pu_idx].y);
        g.planets[pu_idx].surface = Minerals::new(50, 50, 50);

        let fr_did = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Test Freighter".into(),
                hull: HullId::SmallFreighter,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            },
        )
        .unwrap()
        .id;

        // Place freighters at Ally p2, Enemy p3, and Unowned pu
        g.fleets.retain(|_, f| f.owner == 1);
        let mk_fleet = |id: FleetId, x: f32, y: f32| Fleet {
            id,
            name: format!("Cargo {}", id),
            owner: 1,
            x,
            y,
            ships: [(fr_did, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 1_000,
            cargo_minerals: Minerals::new(30, 20, 10),
            fuel: 100,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        };
        g.fleets.insert(5001, mk_fleet(5001, p2x, p2y));
        g.fleets.insert(5002, mk_fleet(5002, p3x, p3y));
        g.fleets.insert(5003, mk_fleet(5003, pux, puy));

        // 1. Immediate TransferCargo:
        //    - Teammate colonist drop rejected with clear error and state preserved
        let err_ally_col = apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: 5001,
                planet_id: p2_id,
                ironium: -5,
                boranium: 0,
                germanium: 0,
                colonists: -500,
            },
        )
        .unwrap_err();
        assert!(err_ally_col.contains("teammate"));
        assert_eq!(g.planets[p2_idx].population, p2_pop_before);
        assert_eq!(g.fleets[&5001].cargo_colonists, 1_000);
        assert_eq!(g.planets[p2_idx].surface.ironium, 100);

        //    - Loading from teammate planet rejected
        assert!(apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: 5001,
                planet_id: p2_id,
                ironium: 10,
                boranium: 0,
                germanium: 0,
                colonists: 0,
            }
        )
        .is_err());

        //    - Loading from enemy planet rejected
        assert!(apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: 5002,
                planet_id: p3_id,
                ironium: 10,
                boranium: 0,
                germanium: 0,
                colonists: 0,
            }
        )
        .is_err());

        //    - Mineral gift unload onto teammate planet, enemy planet, and unowned planet succeed
        assert!(apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: 5001,
                planet_id: p2_id,
                ironium: -10,
                boranium: -5,
                germanium: 0,
                colonists: 0,
            }
        )
        .is_ok());
        assert_eq!(g.planets[p2_idx].surface.ironium, 110);
        assert_eq!(g.planets[p2_idx].surface.boranium, 105);

        assert!(apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: 5002,
                planet_id: p3_id,
                ironium: -15,
                boranium: 0,
                germanium: 0,
                colonists: 0,
            }
        )
        .is_ok());
        assert_eq!(g.planets[p3_idx].surface.ironium, 115);

        assert!(apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferCargo {
                fleet_id: 5003,
                planet_id: pu_id,
                ironium: -5,
                boranium: 0,
                germanium: 0,
                colonists: 0,
            }
        )
        .is_ok());
        assert_eq!(g.planets[pu_idx].surface.ironium, 55);

        // 2. Waypoint Transport & UnloadAll on teammate planet:
        //    - UnloadAll at Ally p2 unloads remaining minerals as gift & keeps colonists aboard
        //    - Transport LoadAll at Ally p2 is blocked
        let mut orders = BTreeMap::new();
        let mut eo1 = EmpireOrders::default();
        eo1.fleet_waypoints.insert(
            5001,
            vec![Waypoint {
                x: p2x,
                y: p2y,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::UnloadAll,
            }],
        );
        eo1.fleet_waypoints.insert(
            5002,
            vec![Waypoint {
                x: p3x,
                y: p3y,
                planet_id: Some(p3_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Transport(TransportOrder {
                    ironium: CargoAction::UnloadAmount(5),
                    boranium: CargoAction::LoadAll,
                    germanium: CargoAction::NoAction,
                    colonists: CargoAction::NoAction,
                    fuel: CargoAction::NoAction,
                }),
            }],
        );
        orders.insert(1, eo1);
        resolve_turn(&mut g, &orders);

        assert_eq!(g.planets[p2_idx].surface.ironium, 130); // +20 remaining ironium gifted
        assert_eq!(g.planets[p2_idx].surface.boranium, 120); // +15 remaining boranium gifted
        assert_eq!(g.planets[p2_idx].surface.germanium, 110); // +10 germanium gifted
        assert_eq!(
            g.fleets[&5001].cargo_colonists, 1_000,
            "Teammate UnloadAll must keep colonists aboard"
        );
        assert_eq!(
            g.planets[p3_idx].surface.ironium, 120,
            "Enemy Transport mineral unload must succeed"
        );
        assert_eq!(
            g.planets[p3_idx].surface.boranium, 100,
            "Enemy planet load must stay blocked"
        );

        // Also confirm Transport colonist drop and LoadAll at teammate planet are blocked
        g.fleets.get_mut(&5001).unwrap().cargo_minerals = Minerals::new(10, 0, 0);
        let mut orders2 = BTreeMap::new();
        let mut eo2 = EmpireOrders::default();
        eo2.fleet_waypoints.insert(
            5001,
            vec![Waypoint {
                x: p2x,
                y: p2y,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Transport(TransportOrder {
                    ironium: CargoAction::LoadAll,
                    boranium: CargoAction::NoAction,
                    germanium: CargoAction::NoAction,
                    colonists: CargoAction::UnloadAll,
                    fuel: CargoAction::NoAction,
                }),
            }],
        );
        orders2.insert(1, eo2);
        resolve_turn(&mut g, &orders2);
        assert_eq!(g.fleets[&5001].cargo_colonists, 1_000);
        assert_eq!(
            g.fleets[&5001].cargo_minerals.ironium, 10,
            "Teammate planet LoadAll must be blocked"
        );
        assert_eq!(g.planets[p2_idx].population, p2_pop_before);
    }

    #[test]
    fn t1_hazards_combats_stargates_refuel_repair_patrols_and_packets() {
        let mut g = generate_galaxy(45, 24, 3);
        g.teams.insert(1, 1);
        g.teams.insert(2, 1);
        g.teams.insert(3, 3);

        // Make Empire 1 normal JOAT, Empire 2 CA (for CA adjust check) or SD, Empire 3 normal
        g.empires.get_mut(&1).unwrap().tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        g.empires.get_mut(&2).unwrap().tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        g.empires.get_mut(&2).unwrap().race.prt = Prt::Sd;

        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let p3_idx = g.planets.iter().position(|p| p.owner == Some(3)).unwrap();
        let p1_id = g.planets[p1_idx].id;
        let p2_id = g.planets[p2_idx].id;
        g.planets[p1_idx].x = 50.0;
        g.planets[p1_idx].y = 50.0;
        g.planets[p2_idx].x = 180.0;
        g.planets[p2_idx].y = 50.0;
        g.planets[p3_idx].x = 340.0;
        g.planets[p3_idx].y = 340.0;
        for (i, p) in g.planets.iter_mut().enumerate() {
            if i != p1_idx && i != p2_idx && i != p3_idx {
                p.owner = None;
                p.x = 380.0;
                p.y = 20.0;
            }
        }

        // Stargates + Starbases on p1 (Empire 1) & p2 (Ally Empire 2)
        let gate_sb_1 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Gate SB 1".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::Stargate100To250,
                    count: 1,
                }],
            },
        )
        .unwrap()
        .id;
        let gate_sb_2 = add_design_to_empire(
            &mut g,
            2,
            ShipDesign {
                id: 0,
                name: "Gate SB 2".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![
                    SlotAssignment {
                        slot_index: 10,
                        component: ComponentId::Stargate100To250,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 11,
                        component: ComponentId::MassDriver5,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        g.planets[p1_idx].starbase = Some(gate_sb_1);
        g.planets[p2_idx].starbase = Some(gate_sb_2);
        g.planets[p2_idx].surface = Minerals::new(500, 500, 500);
        g.planets[p2_idx].concentrations = Minerals::zero();
        g.planets[p2_idx].is_homeworld = false;
        let p2_pop_before = g.planets[p2_idx].population;
        let p2_fac_before = g.planets[p2_idx].factories;
        let p2_env_before = g.planets[p2_idx].env;

        // Warship + Bomber + Minefield Sweeper on Empire 1 & Ally Empire 2
        let warship_1 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "DD Beam 1".into(),
                hull: HullId::Destroyer, // 200 base armor
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::Laser,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let bomber_1 = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Allied Bomber".into(),
                hull: HullId::Bomber,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::LadyFingerBomb,
                        count: 2,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        let warship_2 = add_design_to_empire(
            &mut g,
            2,
            ShipDesign {
                id: 0,
                name: "DD Beam 2".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::Laser,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;

        g.fleets.clear();
        // Fleet 6001: gates own p1 -> ally p2 (carrying minerals only, non-IT dumps on p1 origin)
        g.fleets.insert(
            6001,
            Fleet {
                id: 6001,
                name: "OwnToAllyGate".into(),
                owner: 1,
                x: 50.0,
                y: 50.0,
                ships: [(warship_1, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 180.0,
                    y: 50.0,
                    planet_id: Some(p2_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Stargate {
                        dest_planet_id: p2_id,
                    },
                }],
            },
        );
        // Fleet 6002: non-IT carrying colonists trying to gate off ally p2 -> own p1 MUST block cleanly without dumping colonists
        g.fleets.insert(
            6002,
            Fleet {
                id: 6002,
                name: "NonItColonistAllyGate".into(),
                owner: 1,
                x: 180.0,
                y: 50.0,
                ships: [(warship_1, 1)].into_iter().collect(),
                armor_damage: [(warship_1, 100)].into_iter().collect(), // damaged: tests ally SB repair too!
                cargo_colonists: 500,
                cargo_minerals: Minerals::zero(),
                fuel: 5, // tests ally SB refuel!
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 50.0,
                    y: 50.0,
                    planet_id: Some(p1_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Stargate {
                        dest_planet_id: p1_id,
                    },
                }],
            },
        );
        // Fleet 6003: Bomber at bare/defended ally world trying Bombard -> blocked
        // Fleet 6004: Patrol ship at ally world -> must NOT scramble on Ally Fleet 6005 flying nearby
        g.fleets.insert(
            6003,
            Fleet {
                id: 6003,
                name: "FriendlyBomber".into(),
                owner: 1,
                x: 180.0,
                y: 50.0,
                ships: [(bomber_1, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 180.0,
                    y: 50.0,
                    planet_id: Some(p2_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Bombard,
                }],
            },
        );
        g.fleets.insert(
            6004,
            Fleet {
                id: 6004,
                name: "AllyPatrol".into(),
                owner: 1,
                x: 180.0,
                y: 50.0,
                ships: [(warship_1, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 100,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 180.0,
                    y: 50.0,
                    planet_id: Some(p2_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Patrol {
                        radius: 200,
                        warp: 5,
                    },
                }],
            },
        );
        // Ally fleet flying fast through SD ally minefield 7701 (and SD will ALSO detonate 7702 on top of 6005)
        g.fleets.insert(
            6005,
            Fleet {
                id: 6005,
                name: "MineImmuneAlly".into(),
                owner: 1,
                x: 100.0,
                y: 120.0,
                ships: [(warship_1, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 100,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 160.0,
                    y: 120.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 9,
                    task: WaypointTask::None,
                }],
            },
        );
        // Ally Fleet 6006 orbiting ally minefield center should NOT sweep ally mines
        g.fleets.insert(
            6006,
            Fleet {
                id: 6006,
                name: "AllySweeper".into(),
                owner: 2,
                x: 180.0,
                y: 50.0,
                ships: [(warship_2, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 100,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        // Teammate minefield (Empire 2) at (130, 120) and overlapping Empire 1 patrol/sweeper
        g.minefields.insert(
            7701,
            Minefield {
                id: 7701,
                owner: 2,
                x: 130.0,
                y: 120.0,
                mine_type: MineType::Heavy,
                mines: 2500, // r=50
            },
        );
        g.minefields.insert(
            7702,
            Minefield {
                id: 7702,
                owner: 2,
                x: 160.0,
                y: 120.0,
                mine_type: MineType::Standard,
                mines: 2500, // r=50; detonated right on 6005!
            },
        );
        // Mineral packet sent from p1 -> ally p2
        g.packets.insert(
            7801,
            MineralPacket {
                id: 7801,
                owner: 1,
                x: 170.0,
                y: 50.0,
                dest_planet_id: p2_id,
                warp: 5,
                safe_warp: 5,
                minerals: Minerals::new(40, 20, 10),
            },
        );

        let mut orders = BTreeMap::new();
        orders.insert(
            2,
            EmpireOrders {
                detonate_minefields: [7702].into_iter().collect(),
                ..Default::default()
            },
        );
        let replays = resolve_turn(&mut g, &orders);

        assert!(
            replays.is_empty(),
            "Teammates at the same planet must never enter space combat"
        );
        // Own -> Ally stargate jump succeeded
        assert!((g.fleets[&6001].x - 180.0).abs() < 0.5 && (g.fleets[&6001].y - 50.0).abs() < 0.5);
        // Non-IT carrying colonists off ally starbase stayed at ally p2, kept colonists, AND got refueled & repaired (20%) at ally starbase!
        assert!(
            (g.fleets[&6002].x - 180.0).abs() < 0.5,
            "Non-IT carrying colonists must not gate off ally SB"
        );
        assert_eq!(g.fleets[&6002].cargo_colonists, 500);
        assert!(g.fleets[&6002].fuel > 5, "Ally Starbase must refuel fleet");
        assert!(
            g.fleets[&6002]
                .armor_damage
                .get(&warship_1)
                .copied()
                .unwrap_or(0)
                < 100,
            "Ally Starbase must repair teammate fleet"
        );
        // Ally Bombard blocked (population & factories unharmed; Note growth increases pop, never decreases)
        assert!(g.planets[p2_idx].population >= p2_pop_before);
        assert_eq!(g.planets[p2_idx].factories, p2_fac_before);
        assert_eq!(g.planets[p2_idx].env, p2_env_before);
        // Patrol did not scramble against ally
        assert_eq!(g.fleets[&6004].waypoints.len(), 1);
        assert!(g.fleets[&6004].waypoints[0].target_fleet_id.is_none());
        // Minefield 7701 was neither hit by 6005 nor swept by 6006; 7702 detonation did 0 damage to teammate 6005
        assert_eq!(g.fleets[&6005].total_ships(), 1);
        assert!(g.fleets[&6005].armor_damage.is_empty());
        assert_eq!(g.minefields[&7701].mines, 2475); // only natural 1% decay (SD half decay), zero sweeps/hits
                                                     // Mineral packet delivered minerals onto ally planet p2
        assert_eq!(g.planets[p2_idx].surface.ironium, 540);
        assert_eq!(g.planets[p2_idx].surface.boranium, 520);
        assert_eq!(g.planets[p2_idx].surface.germanium, 510);

        // Also test StealCargo (SS RobberBaron), bare-planet Bombard, and CA Orbital Adjuster blocked on teammates
        g.planets[p2_idx].starbase = None;
        g.planets[p2_idx].env = crate::state::Environment::new(
            (g.empires[&2].race.ideal_env().grav + 10).min(100),
            g.empires[&2].race.ideal_env().temp,
            g.empires[&2].race.ideal_env().rad,
        );
        let p2_env_shift = g.planets[p2_idx].env;
        g.empires.get_mut(&1).unwrap().race.prt = Prt::Ss;
        g.empires.get_mut(&1).unwrap().tech = TechLevels::new(15, 15, 15, 15, 15, 15);
        let ss_spy = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Ally Spy".into(),
                hull: HullId::Privateer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::RobberBaronScanner,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        g.fleets.get_mut(&6006).unwrap().cargo_minerals = Minerals::new(60, 60, 60);
        g.fleets.insert(
            6010,
            Fleet {
                id: 6010,
                name: "RaiderTest".into(),
                owner: 1,
                x: 180.0,
                y: 50.0,
                ships: [(ss_spy, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: 180.0,
                    y: 50.0,
                    planet_id: Some(p2_id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::StealCargo,
                }],
            },
        );
        // Re-arm bomber on bare teammate planet p2
        g.fleets.get_mut(&6003).unwrap().waypoints = vec![Waypoint {
            x: 180.0,
            y: 50.0,
            planet_id: Some(p2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Bombard,
        }];
        let p2_mins_pre = g.planets[p2_idx].surface;
        let p2_fac_pre = g.planets[p2_idx].factories;
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(
            g.planets[p2_idx].surface.ironium, p2_mins_pre.ironium,
            "StealCargo must not steal from ally planet"
        );
        assert_eq!(
            g.fleets[&6010].cargo_minerals.total(),
            0,
            "StealCargo must not steal from ally fleets/planet"
        );
        assert_eq!(
            g.fleets[&6006].cargo_minerals.ironium, 60,
            "StealCargo must not steal from ally fleet"
        );
        assert_eq!(
            g.planets[p2_idx].factories, p2_fac_pre,
            "Bombard on bare ally planet must stay blocked"
        );

        // Now CA Orbital Adjuster orbiting ally p2 must NOT deterraform teammate planet
        g.empires.get_mut(&1).unwrap().race.prt = Prt::Ca;
        let ca_terr = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "CA Adjuster".into(),
                hull: HullId::MiniMiner,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::OrbitalAdjuster,
                        count: 1,
                    },
                ],
            },
        )
        .unwrap()
        .id;
        g.fleets.insert(
            6011,
            Fleet {
                id: 6011,
                name: "AdjusterTest".into(),
                owner: 1,
                x: 180.0,
                y: 50.0,
                ships: [(ca_terr, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(
            g.planets[p2_idx].env, p2_env_shift,
            "CA Orbital Adjuster must not deterraform ally planet"
        );
    }

    #[test]
    fn deep_space_salvage_spawn_merge_transfer_waypoint_and_decay() {
        use crate::state::ComponentId;
        let mut g = generate_galaxy(313, 18, 2);
        let ds_x = 123.0_f32;
        let ds_y = 456.0_f32;
        // Make sure no planet sits at (ds_x, ds_y)
        assert!(!g
            .planets
            .iter()
            .any(|p| coord_key(p.x, p.y) == coord_key(ds_x, ds_y)));

        // Add a simple scout design and freighter design for empire 1
        let scout_did = g.empires[&1].designs[0].id;
        let freighter_did = {
            let d_id = g.next_design_id;
            g.next_design_id += 1;
            g.empires
                .get_mut(&1)
                .unwrap()
                .designs
                .push(crate::state::ShipDesign {
                    id: d_id,
                    name: "Salvager".to_string(),
                    hull: HullId::SmallFreighter,
                    slots: vec![crate::state::SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    }],
                });
            d_id
        };
        let scout_cost = {
            let e1 = &g.empires[&1];
            let sd = e1.designs.iter().find(|d| d.id == scout_did).unwrap();
            compute_design_stats_for_race(sd, &e1.tech, &e1.race).cost
        };

        // 1. Two fleets scrapped in deep space merge into ONE salvage pile (33% hull + carried cargo)
        let f1 = 9101;
        let f2 = 9102;
        let mut ships1 = BTreeMap::new();
        ships1.insert(scout_did, 2u32);
        let mut ships2 = BTreeMap::new();
        ships2.insert(scout_did, 1u32);
        g.fleets.insert(
            f1,
            Fleet {
                id: f1,
                name: "Alpha Scrap".to_string(),
                owner: 1,
                x: ds_x,
                y: ds_y,
                ships: ships1,
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::new(20, 10, 5),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ds_x,
                    y: ds_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::Scrap,
                }],
            },
        );
        g.fleets.insert(
            f2,
            Fleet {
                id: f2,
                name: "Beta Scrap".to_string(),
                owner: 1,
                x: ds_x,
                y: ds_y,
                ships: ships2,
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::new(30, 0, 15),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: ds_x,
                    y: ds_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::Scrap,
                }],
            },
        );
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(
            g.salvage.len(),
            1,
            "co-located scraps must merge into one pile"
        );
        let (&sid, sal) = g.salvage.iter().next().unwrap();
        let exp_i = (scout_cost.minerals.ironium * 2 * 33) / 100
            + 20
            + (scout_cost.minerals.ironium * 33) / 100
            + 30;
        let exp_b = (scout_cost.minerals.boranium * 2 * 33) / 100
            + 10
            + (scout_cost.minerals.boranium * 33) / 100;
        let exp_g = (scout_cost.minerals.germanium * 2 * 33) / 100
            + 5
            + (scout_cost.minerals.germanium * 33) / 100
            + 15;
        assert_eq!(sal.minerals, Minerals::new(exp_i, exp_b, exp_g));
        // Retired fleet names preserved for TurnEvent rendering
        assert_eq!(
            g.retired_fleets.get(&f1).map(String::as_str),
            Some("Alpha Scrap")
        );
        assert!(g.turn_logs[&1]
            .iter()
            .any(|ev| { crate::turn_log::format_turn_event(&g, 1, ev).contains("Alpha Scrap") }));

        // 2. FleetOp::TransferSalvage loads up to free hold & removes empty salvage
        let hauler = 9103;
        let mut hships = BTreeMap::new();
        hships.insert(freighter_did, 1u32);
        g.fleets.insert(
            hauler,
            Fleet {
                id: hauler,
                name: "Hauler".to_string(),
                owner: 1,
                x: ds_x,
                y: ds_y,
                ships: hships,
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        apply_fleet_op(
            &mut g,
            1,
            &FleetOp::TransferSalvage {
                fleet_id: hauler,
                salvage_id: sid,
                ironium: 10,
                boranium: 5,
                germanium: 5,
            },
        )
        .unwrap();
        assert_eq!(g.fleets[&hauler].cargo_minerals, Minerals::new(10, 5, 5));

        // 3. Waypoint LoadMinerals picks up remaining salvage and emits SalvageLoaded
        g.salvage.get_mut(&sid).unwrap().minerals = Minerals::new(7, 0, 0);
        g.fleets.get_mut(&hauler).unwrap().waypoints = vec![Waypoint {
            x: ds_x,
            y: ds_y,
            planet_id: None,
            target_fleet_id: None,
            warp: 1,
            task: WaypointTask::LoadMinerals(Minerals::new(20, 0, 0)),
        }];
        resolve_turn(&mut g, &BTreeMap::new());
        // 7 ironium decayed to 0 at turn step 4 BEFORE waypoint-1? No! Waypoint-0 ran at step 1!
        assert!(
            !g.salvage.contains_key(&sid),
            "emptied salvage must be removed"
        );
        assert_eq!(g.fleets[&hauler].cargo_minerals, Minerals::new(17, 5, 5));
        assert!(g.turn_logs[&1].iter().any(
            |ev| matches!(ev, TurnEvent::SalvageLoaded { fleet_id, .. } if *fleet_id == hauler)
        ));

        // 4. Annual decay reduces each mineral by max(10, 10%) and removes depleted piles
        spawn_or_merge_salvage(&mut g, 200.0, 200.0, Minerals::new(200, 50, 9));
        resolve_salvage_decay(&mut g, None);
        let decayed = g.salvage.values().next().unwrap();
        assert_eq!(decayed.minerals, Minerals::new(180, 40, 0));
        spawn_or_merge_salvage(&mut g, 300.0, 300.0, Minerals::new(5, 8, 10));
        let small_id = *g
            .salvage
            .iter()
            .find(|(_, s)| s.minerals.ironium == 5)
            .unwrap()
            .0;
        resolve_salvage_decay(&mut g, None);
        assert!(
            !g.salvage.contains_key(&small_id),
            "pile reduced to 0 across all channels must be deleted"
        );
    }

    #[test]
    fn hold_task_keeps_fleet_stationary_and_persists_across_turns() {
        let mut g = generate_galaxy(7711, 8, 2);
        let hw = g
            .planets
            .iter()
            .find(|p| p.owner == Some(1) && p.starbase.is_some())
            .expect("empire 1 homeworld with starbase")
            .clone();
        let fid = *g
            .fleets
            .iter()
            .find(|(_, f)| f.owner == 1 && !f.ships.is_empty())
            .expect("empire 1 starting fleet")
            .0;
        let (&did, _) = g.fleets[&fid].ships.iter().next().unwrap();
        let start_fuel;
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.x = hw.x;
            f.y = hw.y;
            f.armor_damage.insert(did, 1);
            f.waypoints = vec![];
            start_fuel = f.fuel;
        }
        let mut orders = BTreeMap::new();
        orders.insert(
            1,
            EmpireOrders {
                fleet_waypoints: BTreeMap::from([(
                    fid,
                    vec![Waypoint {
                        x: hw.x,
                        y: hw.y,
                        planet_id: Some(hw.id),
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::Hold,
                    }],
                )]),
                ..Default::default()
            },
        );
        resolve_turn(&mut g, &orders);
        let f1 = &g.fleets[&fid];
        assert_eq!(coord_key(f1.x, f1.y), coord_key(hw.x, hw.y));
        assert!(f1.fuel >= start_fuel, "Hold must not burn fuel");
        assert!(
            f1.armor_damage.is_empty(),
            "Hold at starbase must repair armor"
        );
        assert_eq!(f1.waypoints.len(), 1);
        assert_eq!(f1.waypoints[0].task, WaypointTask::Hold);
        assert_eq!(f1.waypoints[0].planet_id, Some(hw.id));

        let fuel_after_t1 = f1.fuel;
        resolve_turn(&mut g, &BTreeMap::new());
        let f2 = &g.fleets[&fid];
        assert_eq!(coord_key(f2.x, f2.y), coord_key(hw.x, hw.y));
        assert_eq!(
            f2.fuel, fuel_after_t1,
            "Hold must burn 0 fuel on subsequent turn"
        );
        assert_eq!(f2.waypoints.len(), 1);
        assert_eq!(f2.waypoints[0].task, WaypointTask::Hold);
    }

    #[test]
    fn hold_task_at_remote_destination_moves_then_holds() {
        let mut g = generate_galaxy(7712, 8, 2);
        let hw = g
            .planets
            .iter()
            .find(|p| p.owner == Some(1))
            .expect("empire 1 homeworld")
            .clone();
        let fid = *g
            .fleets
            .iter()
            .find(|(_, f)| f.owner == 1 && !f.ships.is_empty())
            .expect("empire 1 starting fleet")
            .0;
        let dest = g
            .planets
            .iter()
            .filter(|p| p.id != hw.id)
            .min_by(|a, b| {
                let da = (a.x - hw.x).hypot(a.y - hw.y);
                let db = (b.x - hw.x).hypot(b.y - hw.y);
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .expect("remote destination")
            .clone();
        let dest_dist = (dest.x - hw.x).hypot(dest.y - hw.y);
        // Place fleet within one turn of dest at warp 6 (36 ly) so it arrives cleanly.
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            if dest_dist > 25.0 {
                f.x = dest.x - 10.0;
                f.y = dest.y;
            } else {
                f.x = hw.x;
                f.y = hw.y;
            }
            f.fuel = f.fuel.max(200);
            f.waypoints = vec![];
        }
        let mut orders = BTreeMap::new();
        orders.insert(
            1,
            EmpireOrders {
                fleet_waypoints: BTreeMap::from([(
                    fid,
                    vec![Waypoint {
                        x: dest.x,
                        y: dest.y,
                        planet_id: Some(dest.id),
                        target_fleet_id: None,
                        warp: 6,
                        task: WaypointTask::Hold,
                    }],
                )]),
                ..Default::default()
            },
        );
        resolve_turn(&mut g, &orders);
        let f1 = &g.fleets[&fid];
        assert_eq!(coord_key(f1.x, f1.y), coord_key(dest.x, dest.y));
        assert_eq!(f1.waypoints.len(), 1);
        assert_eq!(f1.waypoints[0].task, WaypointTask::Hold);
        let fuel_on_arrival = f1.fuel;

        resolve_turn(&mut g, &BTreeMap::new());
        let f2 = &g.fleets[&fid];
        assert_eq!(coord_key(f2.x, f2.y), coord_key(dest.x, dest.y));
        assert_eq!(
            f2.fuel, fuel_on_arrival,
            "Hold after arrival must burn 0 fuel"
        );
        assert_eq!(f2.waypoints.len(), 1);
        assert_eq!(f2.waypoints[0].task, WaypointTask::Hold);
    }

    #[test]
    fn wormhole_fog_of_war_and_traversal_and_toggle() {
        let mut g = generate_galaxy(42, 24, 2);
        // Default off: no wormholes initially or after turns
        assert!(!g.enable_wormholes);
        assert!(g.wormholes.is_empty());
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(g.wormholes.is_empty());

        // Enable wormholes and place a known pair with A near Empire 1's homeworld and B far away
        g.enable_wormholes = true;
        let hw = g
            .planets
            .iter()
            .find(|p| p.owner == Some(1))
            .unwrap()
            .clone();
        let ax = (hw.x + 15.0).min(g.width - 10.0);
        let ay = hw.y;
        let bx = (g.width - 40.0).max(ax + 120.0).min(g.width - 10.0);
        let by = (g.height - 40.0).max(40.0);
        g.wormholes.insert(
            1,
            crate::state::Wormhole {
                id: 1,
                ax,
                ay,
                bx,
                by,
                stability: WormholeStability::RockSolid,
                age: 0,
            },
        );
        g.next_wormhole_id = 2;

        // Before traversal: scanning A reveals A with dest_x == None (never leaks B!)
        let v_before = crate::visibility::build_player_view(&g, 1).unwrap();
        let vis_a = v_before
            .visible_wormholes
            .iter()
            .find(|w| w.wormhole_id == 1 && w.side == crate::state::WormholeSide::A)
            .expect("Endpoint A within homeworld scanner range must be visible");
        assert_eq!(vis_a.dest_x, None);
        assert_eq!(vis_a.dest_y, None);

        // Send a fleet to Endpoint A with WaypointTask::Wormhole
        let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.x = ax;
            f.y = ay;
            f.waypoints = vec![Waypoint {
                x: ax,
                y: ay,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Wormhole,
            }];
        }
        resolve_turn(&mut g, &BTreeMap::new());

        // Fleet jumped to B, empire recorded link, and PlayerView now exposes dest coords
        let f_after = &g.fleets[&fid];
        assert!(
            (f_after.x - bx).hypot(f_after.y - by) <= 15.0,
            "Fleet should have jumped to Endpoint B (allowing for optional Step 9 drift)"
        );
        assert!(g.empires[&1].known_wormhole_links.contains(&1));
        let v_after = crate::visibility::build_player_view(&g, 1).unwrap();
        let vis_a_after = v_after
            .visible_wormholes
            .iter()
            .find(|w| w.wormhole_id == 1 && w.side == crate::state::WormholeSide::A)
            .unwrap();
        assert!(vis_a_after.dest_x.is_some());
        assert!(vis_a_after.dest_y.is_some());
    }

    #[test]
    fn mystery_trader_intercept_trade_unlocks_part_and_gates_designer() {
        let mut g = generate_galaxy(77, 24, 2);
        // Default off: no mystery traders
        assert!(!g.enable_mystery_trader);
        assert!(g.mystery_traders.is_empty());

        // Before trading: LangstonShell is rejected even at max tech
        let mut test_emp = g.empires[&1].clone();
        test_emp.tech = crate::state::TechLevels::new(26, 26, 26, 26, 26, 26);
        let mt_design = crate::state::ShipDesign {
            id: 0,
            name: "Langston Test".to_string(),
            hull: HullId::Destroyer,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::QuickJump5,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 4,
                    component: crate::state::ComponentId::LangstonShell,
                    count: 1,
                },
            ],
        };
        assert!(
            crate::rules::validate_design_strict_for_empire(&mt_design, &test_emp).is_err(),
            "Un-unlocked Mystery Trader part must be rejected"
        );

        // Spawn a Mystery Trader and send a mineral-laden fleet to intercept it
        g.enable_mystery_trader = true;
        let hw = g
            .planets
            .iter()
            .find(|p| p.owner == Some(1))
            .unwrap()
            .clone();
        g.mystery_traders.insert(
            1,
            MysteryTrader {
                id: 1,
                x: hw.x,
                y: hw.y,
                dest_x: hw.x + 20.0,
                dest_y: hw.y,
                warp: 5,
                min_minerals: 5000,
                visited_empires: BTreeSet::new(),
            },
        );
        let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.x = hw.x;
            f.y = hw.y;
            f.fuel = 500;
            f.cargo_minerals = Minerals::new(2000, 2000, 1500);
            f.waypoints = vec![Waypoint {
                x: hw.x,
                y: hw.y,
                planet_id: None,
                target_fleet_id: None,
                warp: 6,
                task: WaypointTask::InterceptTrader { trader_id: 1 },
            }];
        }

        resolve_turn(&mut g, &BTreeMap::new());

        // Fleet absorbed, MT part unlocked, tech boosted, and trade logged
        assert!(
            !g.fleets.contains_key(&fid),
            "Traded fleet must be absorbed"
        );
        assert_eq!(g.empires[&1].unlocked_mt_parts.len(), 1);
        assert!(
            g.turn_logs[&1]
                .iter()
                .any(|e| matches!(e, TurnEvent::MysteryTraderTrade { .. })),
            "Expected MysteryTraderTrade event in turn_logs"
        );

        // Once unlocked, validate_design_strict_for_empire accepts LangstonShell even at tech 0
        test_emp.tech = crate::state::TechLevels::new(0, 0, 0, 5, 0, 0);
        test_emp
            .unlocked_mt_parts
            .insert(crate::state::ComponentId::LangstonShell);
        assert!(
            crate::rules::validate_design_strict_for_empire(&mt_design, &test_emp).is_ok(),
            "Unlocked Mystery Trader part must be accepted"
        );
    }

    #[test]
    fn wormhole_no_jump_mid_route_through_unrelated_endpoint() {
        let mut g = generate_galaxy(42, 24, 2);
        g.enable_wormholes = true;
        let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
        let (fx, fy) = (g.fleets[&fid].x, g.fleets[&fid].y);
        let dir = if fx + 200.0 < g.width { 1.0 } else { -1.0 };
        // Unrelated endpoint lying on the route 25 ly ahead; target wormhole #2 far away.
        g.wormholes.insert(
            1,
            crate::state::Wormhole {
                id: 1,
                ax: fx + dir * 25.0,
                ay: fy,
                bx: 5.0,
                by: 5.0,
                stability: WormholeStability::RockSolid,
                age: 0,
            },
        );
        g.wormholes.insert(
            2,
            crate::state::Wormhole {
                id: 2,
                ax: (fx + dir * 200.0).clamp(10.0, g.width - 10.0),
                ay: fy,
                bx: 15.0,
                by: 15.0,
                stability: WormholeStability::RockSolid,
                age: 0,
            },
        );
        g.next_wormhole_id = 3;
        let wp_x = g.wormholes[&2].ax;
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.fuel = 5000;
            f.waypoints = vec![Waypoint {
                x: wp_x,
                y: fy,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Wormhole,
            }];
        }
        resolve_turn(&mut g, &BTreeMap::new());
        let f = &g.fleets[&fid];
        assert!(
            (f.x - 5.0).hypot(f.y - 5.0) > 20.0,
            "Fleet must not jump through an endpoint it merely passed"
        );
        assert_eq!(
            f.waypoints.first().map(|w| &w.task),
            Some(&WaypointTask::Wormhole)
        );
        assert!(!g.empires[&1].known_wormhole_links.contains(&1));
    }

    #[test]
    fn mystery_trader_ignores_fleets_without_intercept_order() {
        let mut g = generate_galaxy(77, 24, 2);
        g.enable_mystery_trader = true;
        let hw = g
            .planets
            .iter()
            .find(|p| p.owner == Some(2))
            .unwrap()
            .clone();
        g.mystery_traders.insert(
            1,
            MysteryTrader {
                id: 1,
                x: hw.x,
                y: hw.y,
                dest_x: hw.x,
                dest_y: hw.y + 200.0,
                warp: 1,
                min_minerals: 5000,
                visited_empires: BTreeSet::new(),
            },
        );
        let fid = *g.fleets.iter().find(|(_, f)| f.owner == 2).unwrap().0;
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.x = hw.x;
            f.y = hw.y + 1.0;
            f.cargo_minerals = Minerals::new(2000, 2000, 1500);
            f.waypoints.clear();
        }
        resolve_turn(&mut g, &BTreeMap::new());
        assert!(
            g.fleets.contains_key(&fid),
            "A laden fleet without an InterceptTrader order must never be absorbed"
        );
        assert!(g.empires[&2].unlocked_mt_parts.is_empty());
    }

    #[test]
    fn wormhole_collapse_clears_fleet_task_and_notifies_team() {
        let mut g = generate_galaxy(55, 24, 3);
        g.enable_wormholes = true;
        g.teams.insert(1, 1);
        g.teams.insert(2, 1);
        g.teams.insert(3, 2);
        // Pick a seed/year where Volatile has a 20% chance to collapse; iterate years until collapse
        g.wormholes.insert(
            1,
            crate::state::Wormhole {
                id: 1,
                ax: 50.0,
                ay: 50.0,
                bx: 350.0,
                by: 350.0,
                stability: WormholeStability::Volatile,
                age: 10,
            },
        );
        g.next_wormhole_id = 2;
        g.empires.get_mut(&1).unwrap().known_wormhole_links.insert(1);
        let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
        {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.x = 50.0;
            f.y = 50.0;
            f.waypoints = vec![Waypoint {
                x: 50.0,
                y: 50.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Wormhole,
            }];
        }
        // Run resolve_wormhole_lifecycle directly across years until collapse triggers
        let mut collapsed = false;
        for _ in 0..40 {
            resolve_wormhole_lifecycle(&mut g);
            if !g.wormholes.contains_key(&1) {
                collapsed = true;
                break;
            }
            g.year += 1;
        }
        assert!(collapsed, "Volatile wormhole should collapse within 40 years");
        assert!(
            g.turn_logs
                .get(&1)
                .is_some_and(|l| l.iter().any(|e| matches!(e, TurnEvent::WormholeCollapsed { .. }))),
            "Knower empire must be notified on collapse"
        );
        assert!(
            g.turn_logs
                .get(&2)
                .is_some_and(|l| l.iter().any(|e| matches!(e, TurnEvent::WormholeCollapsed { .. }))),
            "Teammate must also be notified on collapse"
        );
        assert!(
            !g.turn_logs
                .get(&3)
                .is_some_and(|l| l.iter().any(|e| matches!(e, TurnEvent::WormholeCollapsed { .. }))),
            "Enemy empire must not be notified on collapse"
        );
        assert_eq!(
            g.fleets[&fid].waypoints[0].task,
            WaypointTask::None,
            "Collapsed wormhole waypoint must be cleared so fleet does not stall"
        );
    }

    #[test]
    fn mystery_trader_view_hides_visited_and_allows_one_trade_per_empire() {
        let mut g = generate_galaxy(88, 24, 2);
        g.enable_mystery_trader = true;
        let hw = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().clone();
        g.mystery_traders.insert(
            1,
            MysteryTrader {
                id: 1,
                x: hw.x,
                y: hw.y,
                dest_x: hw.x + 100.0,
                dest_y: hw.y,
                warp: 5,
                min_minerals: 5000,
                visited_empires: BTreeSet::new(),
            },
        );
        let emp1_fids: Vec<FleetId> = g
            .fleets
            .iter()
            .filter(|(_, f)| f.owner == 1)
            .map(|(&id, _)| id)
            .collect();
        assert!(emp1_fids.len() >= 2);
        for &fid in &emp1_fids[..2] {
            let f = g.fleets.get_mut(&fid).unwrap();
            f.x = hw.x;
            f.y = hw.y;
            f.fuel = 500;
            f.cargo_minerals = Minerals::new(2000, 2000, 1500);
            f.waypoints = vec![Waypoint {
                x: hw.x,
                y: hw.y,
                planet_id: None,
                target_fleet_id: None,
                warp: 6,
                task: WaypointTask::InterceptTrader { trader_id: 1 },
            }];
        }
        resolve_turn(&mut g, &BTreeMap::new());
        // Only one of the two fleets from Empire 1 should be absorbed
        let absorbed = emp1_fids[..2]
            .iter()
            .filter(|fid| !g.fleets.contains_key(fid))
            .count();
        assert_eq!(absorbed, 1, "Only one fleet per empire may trade with the same trader");

        // Empire 1 sees you_traded == true; Empire 2 sees you_traded == false
        let v1 = crate::visibility::build_player_view(&g, 1).unwrap();
        let v2 = crate::visibility::build_player_view(&g, 2).unwrap();
        assert!(v1.mystery_traders[0].you_traded);
        assert!(!v2.mystery_traders[0].you_traded);
    }

    #[test]
    fn wormholes_and_mystery_trader_deterministic_replay() {
        let mut g1 = generate_galaxy(123, 24, 2);
        g1.enable_wormholes = true;
        g1.enable_mystery_trader = true;
        g1.year = 2415;
        crate::galaxy::seed_initial_wormholes(&mut g1);

        let mut g2 = g1.clone();
        for _ in 0..5 {
            resolve_turn(&mut g1, &BTreeMap::new());
            resolve_turn(&mut g2, &BTreeMap::new());
        }
        assert_eq!(g1, g2, "Wormholes + Mystery Trader simulation must be strictly deterministic");
    }

    #[test]
    fn apply_orders_caps_oversized_collections() {
        let mut g = generate_galaxy(77, 16, 2);
        let emp_id = 1;
        let planet_id = g
            .planets
            .iter()
            .find(|p| p.owner == Some(emp_id))
            .expect("emp1 planet")
            .id;
        let fleet_id = g
            .fleets
            .values()
            .find(|f| f.owner == emp_id)
            .expect("emp1 fleet")
            .id;

        let mut ord = EmpireOrders {
            fleet_ops: (0..(MAX_ORDER_FLEET_OPS + 10))
                .map(|_| FleetOp::Merge {
                    source_fleet_id: fleet_id,
                    target_fleet_id: fleet_id,
                })
                .collect(),
            new_designs: (0..(MAX_ORDER_NEW_DESIGNS + 5))
                .map(|i| ShipDesign {
                    id: 0,
                    name: format!("D{}", i),
                    hull: HullId::Scout,
                    slots: vec![],
                })
                .collect(),
            ..Default::default()
        };
        ord.planet_queues.insert(
            planet_id,
            vec![
                BuildQueueItem {
                    kind: QueueItemKind::Factory,
                    count: 1,
                    partial_paid: Cost::zero(),
                };
                MAX_PLANET_QUEUE_ITEMS + 20
            ],
        );
        ord.fleet_waypoints.insert(
            fleet_id,
            vec![
                Waypoint {
                    x: 100.0,
                    y: 100.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                };
                MAX_FLEET_WAYPOINTS + 25
            ],
        );

        let designs_before = g.empires[&emp_id].designs.len();
        let mut orders = BTreeMap::new();
        orders.insert(emp_id, ord);
        resolve_turn(&mut g, &orders);

        let p = g.planets.iter().find(|p| p.id == planet_id).unwrap();
        assert!(p.queue.len() <= MAX_PLANET_QUEUE_ITEMS);
        let f = g.fleets.get(&fleet_id).unwrap();
        assert!(f.waypoints.len() <= MAX_FLEET_WAYPOINTS);
        assert!(g.empires[&emp_id].designs.len() <= designs_before + MAX_ORDER_NEW_DESIGNS);
    }

    #[test]
    fn order_design_ids_are_kept_when_near_and_reassigned_when_far() {
        let mut g = generate_galaxy(77, 16, 2);
        let next = g.next_design_id;
        let scout = |id, name: &str| ShipDesign {
            id,
            name: name.to_string(),
            hull: HullId::Scout,
            slots: g.empires[&1].designs[0].slots.clone(),
        };
        let near_id = next + 5;
        let ord = EmpireOrders {
            new_designs: vec![scout(near_id, "Near"), scout(u32::MAX, "Far")],
            ..Default::default()
        };
        resolve_turn(&mut g, &BTreeMap::from([(1, ord)]));

        let id_of = |name: &str| {
            g.empires[&1]
                .designs
                .iter()
                .find(|d| d.name == name)
                .expect("design added")
                .id
        };
        assert_eq!(id_of("Near"), near_id);
        assert_eq!(id_of("Far"), near_id + 1);
        assert_eq!(g.next_design_id, near_id + 2);
    }
}
