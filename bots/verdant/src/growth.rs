//! Expansion: settles the worlds that will earn most, and ships colonists and germanium from full
//! worlds to young ones so every colony grows at its best rate.

use crate::empire::{all_ships, dist, is_idle, take_over, unowned};
use crate::prospects::{hab_path, projected_income};
use crate::yards::Yard;
use bot_kit::sim_ai::ai_common::{at_same_pos, DesignIndex};
use bot_kit::sim_ai::ai_t1::planet_can_refuel;
use bot_kit::sim_core::rules::factory_cost_for_race;
use bot_kit::sim_core::state::{
    DesignId, Empire, EmpireOrders, Fleet, FleetId, FleetOp, Minerals, Planet, PlanetId,
    PlayerView, QueueItemKind, Waypoint, WaypointTask,
};
use bot_kit::sim_core::turn::{
    fleet_cargo_capacity, fleet_fuel_capacity, fleet_leg_fuel, fleet_used_cargo,
};
use std::collections::{BTreeMap, BTreeSet};

const SEED: u32 = 2_500;
/// Share of its limit a world grows best at; only colonists above it are shipped out.
const KEEP: f64 = 0.33;
/// Share of its limit a young world is filled up to. Growth slows once a world is a quarter full.
const FILL: f64 = 0.27;
/// Worst habitability, in percent, worth a colony ship.
const MIN_HAB: i32 = 20;
/// Germanium a donor world keeps for its own factories.
const GERMANIUM_KEPT: u32 = 200;
const SLOWEST_CONVOY: u8 = 5;
const FIRST_TRANSPORT_YEAR: u32 = 2_408;
const MAX_COLONY_SHIPS: u32 = 12;
const COLONY_SHIPS_PER_YARD: u32 = 2;
const FREIGHTERS_PER_YARD: u32 = 3;

/// One of our worlds, with what is on its way there and what we have promised away this turn.
struct World<'a> {
    p: &'a Planet,
    cap: u32,
    hab: i32,
    colonists: u32,
    germanium: u32,
    incoming: u32,
    incoming_ge: u32,
}

impl World<'_> {
    fn keep(&self) -> u32 {
        (f64::from(self.cap) * KEEP) as u32
    }
    fn surplus(&self) -> u32 {
        self.colonists.saturating_sub(self.keep())
    }
    /// Colonists it can take in while still growing at the full rate.
    fn room(&self) -> u32 {
        let goal = (f64::from(self.cap) * FILL) as u32;
        goal.saturating_sub(self.colonists.saturating_add(self.incoming))
    }
    /// Germanium wanted for the factories the population can run.
    fn germanium_short(&self, per_factory: u32, factories_per_10k: u32, extra: u32) -> u32 {
        let pop = self
            .colonists
            .saturating_add(self.incoming)
            .saturating_add(extra);
        let target = (u64::from(pop) * u64::from(factories_per_10k) * 3 / 20_000) as u32;
        (target.saturating_sub(self.p.factories) * per_factory)
            .saturating_sub(self.germanium.saturating_add(self.incoming_ge))
    }
}

struct Target {
    id: PlanetId,
    x: f32,
    y: f32,
    habs: [i32; 4],
}

pub fn expand(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let didx = DesignIndex::new(emp);
    let mut worlds = worlds(view, &didx);
    let mut targets = targets(view);
    settle(view, &didx, &mut worlds, &mut targets, orders);
    ferry(view, &didx, &mut worlds, orders);
    build_transports(view, &didx, &worlds, targets.len() as u32, orders);
}

fn worlds<'a>(view: &'a PlayerView, didx: &DesignIndex) -> Vec<World<'a>> {
    let mut incoming: BTreeMap<PlanetId, (u32, u32)> = BTreeMap::new();
    for f in view.owned_fleets.iter().filter(|f| !is_idle(f)) {
        if !all_ships(f, didx, |c| c.is_freighter) {
            continue;
        }
        if let Some(id) = f.waypoints.last().and_then(|w| w.planet_id) {
            let e = incoming.entry(id).or_default();
            e.0 = e.0.saturating_add(f.cargo_colonists);
            e.1 = e.1.saturating_add(f.cargo_minerals.germanium);
        }
    }
    view.owned_planets
        .iter()
        .map(|p| {
            let report = view.planet_reports.iter().find(|r| r.id == p.id);
            let (inc, inc_ge) = incoming.get(&p.id).copied().unwrap_or_default();
            World {
                p,
                cap: report.and_then(|r| r.max_pop).unwrap_or(25_000).max(1),
                hab: report.and_then(|r| r.hab_now).unwrap_or(0),
                colonists: p.population,
                germanium: p.surface.germanium,
                incoming: inc,
                incoming_ge: inc_ge,
            }
        })
        .collect()
}

/// Free worlds worth settling that nobody is flying to yet.
fn targets(view: &PlayerView) -> Vec<Target> {
    let claimed: BTreeSet<PlanetId> = view
        .owned_fleets
        .iter()
        .filter(|f| !is_idle(f) && f.waypoints.iter().any(|w| w.task == WaypointTask::Colonize))
        .filter_map(|f| f.waypoints.last().and_then(|w| w.planet_id))
        .collect();
    let armed: Vec<(f32, f32)> = view
        .scanned_fleets
        .iter()
        .filter(|f| bot_kit::is_enemy(view, f.owner))
        .filter(|f| {
            f.ships_by_design.is_empty()
                || f.ships_by_design.iter().any(|(d, _)| {
                    bot_kit::sim_core::rules::compute_design_stats(d, &view.empire.tech).is_armed()
                })
        })
        .map(|f| (f.x, f.y))
        .collect();
    view.planet_reports
        .iter()
        .filter(|pr| unowned(pr) && !claimed.contains(&pr.id))
        .filter(|pr| !armed.iter().any(|&(x, y)| dist(x, y, pr.x, pr.y) < 60.0))
        .filter_map(|pr| {
            let habs = hab_path(&view.empire, pr)?;
            (habs[1] >= MIN_HAB && habs[0] > 0).then_some(Target {
                id: pr.id,
                x: pr.x,
                y: pr.y,
                habs,
            })
        })
        .collect()
}

/// Sends waiting colony ships to the best targets, together with any freighters at the same dock.
fn settle(
    view: &PlayerView,
    didx: &DesignIndex,
    worlds: &mut [World],
    targets: &mut Vec<Target>,
    orders: &mut EmpireOrders,
) {
    let emp = &view.empire;
    let growth = emp.race.growth_rate as f32 / 100.0;
    let mut used: BTreeSet<FleetId> = BTreeSet::new();
    for f in &view.owned_fleets {
        if !is_idle(f) || !all_ships(f, didx, |c| c.stats.can_colonize) {
            continue;
        }
        let home = worlds
            .iter()
            .position(|w| at_same_pos(w.p.x, w.p.y, f.x, f.y));
        if f.cargo_colonists < 100 && !home.is_some_and(|h| worlds[h].colonists >= 3_500) {
            continue;
        }
        let mut convoy = f.clone();
        split_spare_settlers(&mut convoy, orders);
        let aboard = convoy.cargo_colonists;
        convoy.cargo_colonists = aboard.max(SEED.min(fleet_cargo_capacity(&convoy, emp) * 100));
        let best = targets
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let years = travel_years(&convoy, emp, (t.x, t.y))?;
                Some((i, projected_income(t.habs, 10_000, years, growth)))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((i, _)) = best else { continue };
        let target = targets.swap_remove(i);
        let to = (target.x, target.y);
        take_over(orders, f.id);
        convoy = f.clone();
        split_spare_settlers(&mut convoy, orders);
        if let Some(h) = home {
            let w = &mut worlds[h];
            let best_cap = f64::from(target.habs[1].max(1)) / 100.0 * 1_100_000.0;
            let goal = (best_cap * FILL) as u32;
            for hauler in &view.owned_fleets {
                if used.contains(&hauler.id)
                    || !is_idle(hauler)
                    || !at_same_pos(hauler.x, hauler.y, f.x, f.y)
                    || !all_ships(hauler, didx, |c| c.is_freighter)
                    || w.surplus() < room(&convoy, emp) + room(hauler, emp) / 2
                    || room(&convoy, emp) + room(hauler, emp) / 2 > goal
                {
                    continue;
                }
                let mut joined = convoy.clone();
                join(&mut joined, hauler);
                let mut full = joined.clone();
                full.cargo_colonists += room(&full, emp);
                if cruise_warp(&full, emp, to, 0.0) < SLOWEST_CONVOY {
                    continue;
                }
                used.insert(hauler.id);
                take_over(orders, hauler.id);
                orders.fleet_ops.push(FleetOp::Merge {
                    source_fleet_id: hauler.id,
                    target_fleet_id: f.id,
                });
                convoy = joined;
            }
            let take = room(&convoy, emp)
                .min(w.colonists.saturating_sub(1_000))
                .min(w.surplus().max(SEED));
            if take + convoy.cargo_colonists < 100 {
                continue;
            }
            w.colonists -= take;
            orders.fleet_ops.push(load(f.id, w.p.id, take, 0));
            convoy.cargo_colonists += take;
        }
        let warp = cruise_warp(&convoy, emp, to, 0.0).max(2);
        orders.fleet_waypoints.insert(
            f.id,
            vec![waypoint(
                target.x,
                target.y,
                target.id,
                warp,
                WaypointTask::Colonize,
            )],
        );
    }
}

/// Settling a world uses up one colony ship, so extra ships in the fleet wait for their own target.
fn split_spare_settlers(f: &mut Fleet, orders: &mut EmpireOrders) {
    let mut spare = f.ships.clone();
    spare.retain(|_, n| *n > 0);
    let Some((&keep, _)) = spare.iter().next() else {
        return;
    };
    if spare.values().sum::<u32>() <= 1 {
        return;
    }
    f.ships = BTreeMap::from([(keep, 1)]);
    match spare.get_mut(&keep) {
        Some(n) if *n > 1 => *n -= 1,
        _ => {
            spare.remove(&keep);
        }
    }
    let already = orders
        .fleet_ops
        .iter()
        .any(|op| matches!(op, FleetOp::Split { source_fleet_id, .. } if *source_fleet_id == f.id));
    if !already {
        orders.fleet_ops.push(FleetOp::Split {
            source_fleet_id: f.id,
            ships: spare,
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            new_name: None,
        });
    }
}

fn join(convoy: &mut Fleet, other: &Fleet) {
    for (&d, &n) in &other.ships {
        *convoy.ships.entry(d).or_default() += n;
    }
    convoy.fuel = convoy.fuel.saturating_add(other.fuel);
    convoy.cargo_colonists += other.cargo_colonists;
    convoy.cargo_minerals = convoy.cargo_minerals.add(other.cargo_minerals);
}

/// Years to fly there as loaded, or `None` when the fuel would run out at any useful speed.
fn travel_years(f: &Fleet, emp: &Empire, to: (f32, f32)) -> Option<u32> {
    let warp = cruise_warp(f, emp, to, 0.0);
    (warp >= 4).then(|| (dist(f.x, f.y, to.0, to.1) / f32::from(warp).powi(2)).ceil() as u32)
}

/// How many more colonists fit aboard.
fn room(f: &Fleet, emp: &Empire) -> u32 {
    fleet_cargo_capacity(f, emp)
        .saturating_sub(fleet_used_cargo(f))
        .saturating_mul(100)
}

fn load(fleet_id: FleetId, planet_id: PlanetId, colonists: u32, germanium: u32) -> FleetOp {
    FleetOp::TransferCargo {
        fleet_id,
        planet_id,
        ironium: 0,
        boranium: 0,
        germanium: germanium.min(1_000_000) as i32,
        colonists: colonists.min(1_000_000_000) as i32,
    }
}

fn waypoint(x: f32, y: f32, id: PlanetId, warp: u8, task: WaypointTask) -> Waypoint {
    Waypoint {
        x,
        y,
        planet_id: Some(id),
        target_fleet_id: None,
        warp,
        task,
    }
}

/// Fastest warp whose fuel lasts to `dest` and then `beyond` light years further, empty.
fn cruise_warp(f: &Fleet, emp: &Empire, dest: (f32, f32), beyond: f32) -> u8 {
    let d = dist(f.x, f.y, dest.0, dest.1);
    let mut empty = f.clone();
    empty.cargo_colonists = 0;
    empty.cargo_minerals = Minerals::zero();
    let top = bot_kit::sim_ai::ai_t1::fleet_ideal_warp(f, emp).min(9);
    (2..=top)
        .rev()
        .find(|&w| {
            let fuel = fleet_leg_fuel(f, emp, w, d).saturating_add(fleet_leg_fuel(
                &empty,
                emp,
                w.min(6),
                beyond,
            ));
            fuel <= f.fuel.min(fleet_fuel_capacity(f, emp))
        })
        .unwrap_or(1)
}

/// Keeps fuel for the way back when that costs little speed.
fn haul_warp(f: &Fleet, emp: &Empire, dest: (f32, f32), beyond: f32) -> u8 {
    let round_trip = cruise_warp(f, emp, dest, beyond);
    if round_trip >= 4 {
        round_trip
    } else {
        cruise_warp(f, emp, dest, 0.0).max(2)
    }
}

/// Idle freighters move colonists from full worlds to young ones, then germanium to worlds that
/// have run out of it.
fn ferry(view: &PlayerView, didx: &DesignIndex, worlds: &mut [World], orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let per_factory = factory_cost_for_race(&emp.race).minerals.germanium.max(1);
    let per_10k = emp.race.factory_operable;
    let merged: BTreeSet<FleetId> = orders
        .fleet_ops
        .iter()
        .filter_map(|op| match op {
            FleetOp::Merge {
                source_fleet_id,
                target_fleet_id,
            } if view.owned_fleets.iter().any(|f| {
                f.id == *target_fleet_id && all_ships(f, didx, |c| c.stats.can_colonize)
            }) =>
            {
                Some(*source_fleet_id)
            }
            _ => None,
        })
        .collect();
    for f in &view.owned_fleets {
        if !is_idle(f) || merged.contains(&f.id) || !all_ships(f, didx, |c| c.is_freighter) {
            continue;
        }
        let here = worlds
            .iter()
            .position(|w| at_same_pos(w.p.x, w.p.y, f.x, f.y));
        let room_kt = fleet_cargo_capacity(f, emp).saturating_sub(fleet_used_cargo(f));
        let lift = room_kt.saturating_mul(100);
        let refuels_here = here.is_some_and(|h| planet_can_refuel(worlds[h].p, emp));
        let to_base = |x: f32, y: f32| {
            view.owned_planets
                .iter()
                .filter(|p| planet_can_refuel(p, emp))
                .map(|p| dist(p.x, p.y, x, y))
                .fold(f32::INFINITY, f32::min)
                .min(500.0)
        };
        let has_people = f.cargo_colonists >= 1_000;
        let supply = here.map_or(0, |h| worlds[h].surplus()).min(lift);
        if has_people || supply >= (lift / 2).max(2_000) {
            let load_now = if has_people {
                f.cargo_colonists
            } else {
                supply
            };
            let best = (0..worlds.len())
                .filter(|&i| Some(i) != here && worlds[i].room() >= (load_now / 3).max(2_000))
                .filter_map(|i| {
                    let w = &worlds[i];
                    let mut full = f.clone();
                    full.cargo_colonists = load_now;
                    let years = travel_years(&full, emp, (w.p.x, w.p.y))? as f32 + 2.0;
                    let people = w.room().min(load_now) as f32;
                    Some((i, people * w.hab.max(1) as f32 / years))
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
            if let Some(i) = best {
                let mut loaded = f.clone();
                take_over(orders, f.id);
                if let (Some(h), false) = (here, has_people) {
                    let ge_share = room_kt * 3 / 10;
                    let ge = worlds[i]
                        .germanium_short(per_factory, per_10k, load_now)
                        .min(ge_share)
                        .min(worlds[h].germanium.saturating_sub(GERMANIUM_KEPT));
                    let people = load_now.min(worlds[i].room()).min((room_kt - ge) * 100);
                    orders
                        .fleet_ops
                        .push(load(f.id, worlds[h].p.id, people, ge));
                    worlds[h].colonists -= people;
                    worlds[h].germanium -= ge;
                    worlds[i].incoming_ge += ge;
                    loaded.cargo_colonists += people;
                    loaded.cargo_minerals.germanium += ge;
                }
                worlds[i].incoming += loaded.cargo_colonists;
                let d = worlds[i].p;
                let warp = haul_warp(&loaded, emp, (d.x, d.y), to_base(d.x, d.y));
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![waypoint(d.x, d.y, d.id, warp, WaypointTask::UnloadAll)],
                );
                continue;
            }
        }
        if fleet_used_cargo(f) > 0 {
            continue;
        }
        // Germanium run.
        if let Some(h) = here {
            let spare = worlds[h]
                .germanium
                .saturating_sub(GERMANIUM_KEPT)
                .min(room_kt);
            if spare >= (room_kt / 3).clamp(50, 300) {
                let best = (0..worlds.len())
                    .filter(|&i| i != h)
                    .map(|i| {
                        let w = &worlds[i];
                        let need = w.germanium_short(per_factory, per_10k, 0).min(spare);
                        (
                            i,
                            need,
                            need as f32 / (dist(f.x, f.y, w.p.x, w.p.y) / 36.0 + 3.0),
                        )
                    })
                    .filter(|&(_, need, _)| need >= 50)
                    .max_by(|a, b| a.2.total_cmp(&b.2));
                if let Some((i, need, _)) = best {
                    take_over(orders, f.id);
                    orders.fleet_ops.push(load(f.id, worlds[h].p.id, 0, need));
                    worlds[h].germanium -= need;
                    worlds[i].incoming_ge += need;
                    let mut loaded = f.clone();
                    loaded.cargo_minerals.germanium += need;
                    let d = worlds[i].p;
                    let warp = haul_warp(&loaded, emp, (d.x, d.y), to_base(d.x, d.y));
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![waypoint(d.x, d.y, d.id, warp, WaypointTask::UnloadAll)],
                    );
                    continue;
                }
            }
        }
        // Nothing to load here: fly to the nearest world with people to spare.
        let demand: u64 = worlds.iter().map(|w| u64::from(w.room())).sum();
        if demand < 10_000 {
            continue;
        }
        let donor = worlds
            .iter()
            .enumerate()
            .filter(|(i, w)| Some(*i) != here && w.surplus() >= (lift / 2).max(2_000))
            .min_by(|(_, a), (_, b)| {
                dist(f.x, f.y, a.p.x, a.p.y).total_cmp(&dist(f.x, f.y, b.p.x, b.p.y))
            })
            .map(|(i, _)| i);
        if let Some(i) = donor {
            let d = worlds[i].p;
            worlds[i].colonists = worlds[i].colonists.saturating_sub(lift);
            take_over(orders, f.id);
            let beyond = if planet_can_refuel(d, emp) { 0.0 } else { 60.0 };
            let warp = cruise_warp(f, emp, (d.x, d.y), beyond);
            if warp < 4 && !refuels_here {
                if let Some(b) = view
                    .owned_planets
                    .iter()
                    .filter(|p| planet_can_refuel(p, emp))
                    .min_by(|a, b| dist(f.x, f.y, a.x, a.y).total_cmp(&dist(f.x, f.y, b.x, b.y)))
                {
                    let w = cruise_warp(f, emp, (b.x, b.y), 0.0).max(2);
                    orders
                        .fleet_waypoints
                        .insert(f.id, vec![waypoint(b.x, b.y, b.id, w, WaypointTask::None)]);
                    continue;
                }
            }
            orders.fleet_waypoints.insert(
                f.id,
                vec![waypoint(d.x, d.y, d.id, warp.max(2), WaypointTask::None)],
            );
        }
    }
}

/// Orders the colony ships and freighters the plan above is short of.
fn build_transports(
    view: &PlayerView,
    didx: &DesignIndex,
    worlds: &[World],
    open_targets: u32,
    orders: &mut EmpireOrders,
) {
    let emp = &view.empire;
    if view.year < FIRST_TRANSPORT_YEAR {
        return;
    }
    let queued = |wanted: &dyn Fn(DesignId) -> u32| -> u32 {
        view.owned_planets
            .iter()
            .flat_map(|p| orders.planet_queues.get(&p.id).unwrap_or(&p.queue))
            .map(|i| match i.kind {
                QueueItemKind::Ship(d) => wanted(d) * i.count,
                _ => 0,
            })
            .sum()
    };
    let settlers = |d: DesignId| u32::from(didx.get(d).is_some_and(|c| c.stats.can_colonize));
    let hold = |d: DesignId| {
        didx.get(d)
            .filter(|c| c.is_freighter)
            .map_or(0, |c| c.stats.cargo_capacity)
    };
    let idle_settlers = view
        .owned_fleets
        .iter()
        .filter(|f| is_idle(f) && !orders.fleet_waypoints.contains_key(&f.id))
        .flat_map(|f| &f.ships)
        .map(|(&d, &n)| settlers(d) * n)
        .sum::<u32>();
    let mut ships_wanted = open_targets
        .min(MAX_COLONY_SHIPS)
        .saturating_sub(idle_settlers + queued(&settlers));

    let spare: u64 = worlds
        .iter()
        .map(|w| u64::from(w.surplus()) + u64::from(w.colonists) * 3 / 10)
        .sum();
    let demand: u64 = worlds.iter().map(|w| u64::from(w.room())).sum::<u64>()
        + u64::from(open_targets.min(10)) * 50_000;
    let lift_wanted = (spare.min(demand) / 100) as u32;
    let lift: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|f| &f.ships)
        .map(|(&d, &n)| hold(d) * n)
        .sum::<u32>()
        + queued(&hold);
    let mut lift_short = lift_wanted.saturating_sub(lift);

    let mut yards: Vec<&World> = worlds.iter().filter(|w| w.p.starbase.is_some()).collect();
    yards.sort_by_key(|w| std::cmp::Reverse(w.p.population));
    for w in yards {
        let Some(mut yard) = Yard::open(w.p, emp, orders, didx) else {
            continue;
        };
        if let Some(id) = didx.best_colonizer_id() {
            let n = yard
                .affordable(didx, id, Minerals::zero())
                .min(ships_wanted)
                .min(COLONY_SHIPS_PER_YARD);
            yard.order(didx, orders, id, n);
            ships_wanted -= n;
        }
        let freighter = didx
            .iter()
            .filter(|c| c.is_freighter && yard.affordable(didx, c.design.id, Minerals::zero()) > 0)
            .max_by_key(|c| c.stats.cargo_capacity);
        if let Some(c) = freighter {
            let hold = c.stats.cargo_capacity.max(1);
            let n = yard
                .affordable(didx, c.design.id, Minerals::zero())
                .min(lift_short.div_ceil(hold))
                .min(FREIGHTERS_PER_YARD);
            yard.order(didx, orders, c.design.id, n);
            lift_short = lift_short.saturating_sub(n * hold);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bot_kit::sim_core::state::BattlePlan;

    #[test]
    fn only_one_colony_ship_goes_to_a_world() {
        let mut f = Fleet {
            id: 7,
            name: String::new(),
            owner: 1,
            x: 0.0,
            y: 0.0,
            ships: BTreeMap::from([(3, 2), (4, 1)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 0,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        };
        let mut orders = EmpireOrders::default();
        split_spare_settlers(&mut f, &mut orders);
        assert_eq!(f.ships, BTreeMap::from([(3, 1)]));
        let split: Vec<_> = orders
            .fleet_ops
            .iter()
            .map(|op| match op {
                FleetOp::Split { ships, .. } => ships.clone(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(split, vec![BTreeMap::from([(3, 1), (4, 1)])]);
    }
}
