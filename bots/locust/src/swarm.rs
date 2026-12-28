//! Keeps people moving outward: claims every livable world with cheap colony ships, then floods
//! the new colonies with settlers from worlds that are getting crowded.

use bot_kit::sim_ai::ai_common::{at_same_pos, fleet_is_moving, is_hostile_empire, DesignIndex};
use bot_kit::sim_ai::ai_t1::{fleet_ideal_warp, planet_has_unlimited_dock, safe_fuel_warp_t1};
use bot_kit::sim_core::rules::{compute_design_stats_for_race, planet_gross_resources};
use bot_kit::sim_core::state::*;
use bot_kit::sim_core::turn::{fleet_cargo_capacity, fleet_used_cargo};
use bot_kit::Turn;
use std::collections::{BTreeMap, BTreeSet};

/// Below this a fleet counts as empty.
const MIN_LOAD: u32 = 100;
/// Settlers go to a world until it is this full; growth slows above a quarter.
const FILL: f64 = 0.25;
/// Crowded worlds send away everyone above this share of capacity...
const KEEP: f64 = 0.3;
/// ...or above what their factories need, up to this share.
const KEEP_FOR_FACTORIES: f64 = 0.45;
const MIN_HAB: i32 = 5;
/// Light years of extra flight that one point of habitability is worth to a colony ship.
const HAB_PULL: f32 = 2.0;
/// Years a freighter loses on each trip besides flying.
const TURNAROUND: f32 = 0.5;
const SCOUTS: u32 = 11;
/// Share of a shipyard's income the swarm may spend on its own ships.
const SHIP_SHARE: f64 = 0.4;
const EARLY_SHIP_SHARE: f64 = 0.5;
const EARLY_YEARS: u32 = 6;
const COLONY_SHIPS_PER_YARD: u32 = 4;
const FREIGHTERS_PER_YARD: u32 = 6;
/// Extra warships start late and only on battleship hulls: older ones cost more than they win.
const WAR_YEAR: u32 = 40;
const WAR_HULL_CONSTRUCTION: u8 = 13;
/// Construction level of the medium freighter.
const FREIGHTER_CONSTRUCTION: u8 = 3;
const FREIGHTER_RESEARCH_PCT: u8 = 30;
/// Most mines built ahead of factories in one year, while a world has fewer mines than factories.
const MINES_FIRST: u32 = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Colony,
    Freighter,
}

/// A world that people can be sent to.
#[derive(Clone, Copy)]
struct World {
    id: PlanetId,
    x: f32,
    y: f32,
    hab: i32,
    /// Colonists it can still take before growth slows down.
    room: u32,
}

struct Donor {
    id: PlanetId,
    x: f32,
    y: f32,
    surplus: u32,
}

struct Swarm<'a> {
    view: &'a PlayerView,
    emp: &'a Empire,
    designs: DesignIndex<'a>,
    hostile_mines: Vec<&'a Minefield>,
    /// Free worlds worth claiming that no colony ship is heading for.
    targets: Vec<World>,
    settle: Vec<World>,
    donors: Vec<Donor>,
}

pub fn apply(turn: &Turn, orders: &mut EmpireOrders) {
    let mut s = Swarm::new(&turn.view);
    let mine: Vec<(&Fleet, Role)> = turn
        .view
        .owned_fleets
        .iter()
        .filter_map(|f| s.role(f).map(|r| (f, r)))
        .collect();
    let spare_colony_ships = s.send_colony_ships(&mine, orders);
    let spare_seats = s.send_settlers(&mine, orders);
    s.build(turn, spare_colony_ships, spare_seats, orders);
}

fn dist(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    (ax - bx).hypot(ay - by)
}

/// Stops Expert from using or merging a fleet the swarm has taken over.
fn take_over(orders: &mut EmpireOrders, id: FleetId) {
    orders.fleet_waypoints.remove(&id);
    orders.fleet_ops.retain(|op| match op {
        FleetOp::Merge {
            source_fleet_id,
            target_fleet_id,
        }
        | FleetOp::TransferFuel {
            source_fleet_id,
            target_fleet_id,
            ..
        } => *source_fleet_id != id && *target_fleet_id != id,
        FleetOp::Split {
            source_fleet_id, ..
        } => *source_fleet_id != id,
        FleetOp::TransferCargo { fleet_id, .. } | FleetOp::TransferSalvage { fleet_id, .. } => {
            *fleet_id != id
        }
    });
}

impl<'a> Swarm<'a> {
    fn new(view: &'a PlayerView) -> Self {
        let emp = &view.empire;
        let reports: BTreeMap<PlanetId, &PlanetReportView> =
            view.planet_reports.iter().map(|r| (r.id, r)).collect();
        let mut claimed = BTreeSet::new();
        let mut inbound: BTreeMap<PlanetId, u32> = BTreeMap::new();
        for f in &view.owned_fleets {
            let Some(pid) = f.waypoints.last().and_then(|w| w.planet_id) else {
                continue;
            };
            if f.waypoints.iter().any(|w| w.task == WaypointTask::Colonize) {
                claimed.insert(pid);
            }
            *inbound.entry(pid).or_default() += f.cargo_colonists;
        }
        let room = |id: PlanetId, max: u32, pop: u32| {
            ((f64::from(max) * FILL) as u32)
                .saturating_sub(pop)
                .saturating_sub(inbound.get(&id).copied().unwrap_or(0))
        };

        let mut settle = Vec::new();
        let mut donors = Vec::new();
        for p in &view.owned_planets {
            let Some(r) = reports.get(&p.id) else {
                continue;
            };
            let (hab, max) = (r.hab_now.unwrap_or(0), r.max_pop.unwrap_or(0));
            let keep = people_to_keep(max, p.factories, emp.race.factory_operable);
            if p.population > keep + 2_000 && hab > 0 {
                donors.push(Donor {
                    id: p.id,
                    x: p.x,
                    y: p.y,
                    surplus: p.population - keep,
                });
            } else if hab > 0 {
                settle.push(World {
                    id: p.id,
                    x: p.x,
                    y: p.y,
                    hab,
                    room: room(p.id, max, p.population),
                });
            }
        }
        let mut targets = Vec::new();
        for r in &view.planet_reports {
            let free = r.intel.as_ref().is_some_and(|i| i.owner.is_none());
            let hab = r.hab_now.unwrap_or(-45);
            if !free || hab < MIN_HAB || Self::enemy_near(view, r.x, r.y) {
                continue;
            }
            let w = World {
                id: r.id,
                x: r.x,
                y: r.y,
                hab,
                room: room(r.id, r.max_pop.unwrap_or(0), 0),
            };
            if claimed.contains(&r.id) {
                settle.push(w);
            } else {
                targets.push(w);
            }
        }
        Self {
            view,
            emp,
            designs: DesignIndex::new(emp),
            hostile_mines: view
                .visible_minefields
                .iter()
                .filter(|m| is_hostile_empire(view, m.owner) && m.mines > 0)
                .collect(),
            targets,
            settle,
            donors,
        }
    }

    fn enemy_near(view: &PlayerView, x: f32, y: f32) -> bool {
        view.scanned_fleets.iter().any(|f| {
            is_hostile_empire(view, f.owner)
                && dist(f.x, f.y, x, y) <= 60.0
                && (f
                    .ships_by_design
                    .iter()
                    .any(|(d, _)| is_armed(d, &view.empire))
                    || (f.ships_by_design.is_empty() && f.estimated_mass >= 60))
        })
    }

    fn role(&self, f: &Fleet) -> Option<Role> {
        let mut role = None;
        for (id, n) in &f.ships {
            if *n == 0 {
                continue;
            }
            let d = self.designs.get(*id)?;
            let r = if d.stats.can_colonize {
                Role::Colony
            } else if d.is_freighter {
                Role::Freighter
            } else {
                return None;
            };
            if role.is_some_and(|old| old != r) {
                return None;
            }
            role = Some(r);
        }
        role
    }

    fn go(&self, f: &Fleet, w: (f32, f32), id: PlanetId, task: WaypointTask) -> Vec<Waypoint> {
        let warp = fleet_ideal_warp(f, self.emp);
        vec![Waypoint {
            x: w.0,
            y: w.1,
            planet_id: Some(id),
            target_fleet_id: None,
            warp: safe_fuel_warp_t1(f, self.emp, &self.hostile_mines, w, warp),
            task,
        }]
    }

    fn load(&mut self, f: &mut Fleet, donor: usize, want: u32, orders: &mut EmpireOrders) -> u32 {
        let free = fleet_cargo_capacity(f, self.emp)
            .saturating_sub(fleet_used_cargo(f))
            .saturating_mul(100);
        let d = &mut self.donors[donor];
        let n = want.min(free).min(d.surplus);
        if n > 0 {
            d.surplus -= n;
            f.cargo_colonists += n;
            orders.fleet_ops.push(FleetOp::TransferCargo {
                fleet_id: f.id,
                planet_id: d.id,
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: n as i32,
            });
        }
        n
    }

    fn donor_at(&self, f: &Fleet) -> Option<usize> {
        self.donors
            .iter()
            .position(|d| at_same_pos(d.x, d.y, f.x, f.y))
    }

    /// Splits all but one ship off into single-ship fleets, which get their own orders next year.
    fn split_up(&self, f: &Fleet, orders: &mut EmpireOrders) -> Option<Fleet> {
        let (&did, _) = f.ships.iter().find(|(_, n)| **n > 0)?;
        for _ in 1..f.total_ships().min(30) {
            orders.fleet_ops.push(FleetOp::Split {
                source_fleet_id: f.id,
                ships: BTreeMap::from([(did, 1)]),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                new_name: None,
            });
        }
        let mut one = f.clone();
        one.ships = BTreeMap::from([(did, 1)]);
        Some(one)
    }

    /// Returns how many colony ships are left without a target.
    fn send_colony_ships(&mut self, mine: &[(&Fleet, Role)], orders: &mut EmpireOrders) -> u32 {
        let mut spare = 0;
        for (f, _) in mine.iter().filter(|(_, r)| *r == Role::Colony) {
            if fleet_is_moving(f) {
                let lost = f.waypoints.last().is_some_and(|w| {
                    w.task == WaypointTask::Colonize
                        && self.view.planet_reports.iter().any(|r| {
                            Some(r.id) == w.planet_id
                                && r.intel.as_ref().is_some_and(|i| i.owner.is_some())
                        })
                });
                if !lost {
                    continue;
                }
            }
            take_over(orders, f.id);
            let mut ship = if f.total_ships() > 1 && f.cargo_colonists == 0 && f.ships.len() == 1 {
                spare += f.total_ships() - 1;
                match self.split_up(f, orders) {
                    Some(one) => one,
                    None => continue,
                }
            } else {
                (*f).clone()
            };
            if ship.cargo_colonists < MIN_LOAD {
                match self.donor_at(f) {
                    Some(d) => {
                        self.load(&mut ship, d, 2_500, orders);
                    }
                    None if self.donors.is_empty() => {
                        let own = self.view.owned_planets.iter().position(|p| {
                            at_same_pos(p.x, p.y, f.x, f.y) && p.population >= 10_000
                        });
                        if let Some(p) = own.and_then(|i| self.view.owned_planets.get(i)) {
                            let n = 100 * fleet_cargo_capacity(&ship, self.emp).min(25);
                            ship.cargo_colonists = n;
                            orders.fleet_ops.push(FleetOp::TransferCargo {
                                fleet_id: f.id,
                                planet_id: p.id,
                                ironium: 0,
                                boranium: 0,
                                germanium: 0,
                                colonists: n as i32,
                            });
                        }
                    }
                    None => {
                        if let Some(d) = nearest(&self.donors, |d| dist(d.x, d.y, f.x, f.y)) {
                            let d = &self.donors[d];
                            let wps = self.go(f, (d.x, d.y), d.id, WaypointTask::None);
                            orders.fleet_waypoints.insert(f.id, wps);
                        }
                    }
                }
            }
            if ship.cargo_colonists < MIN_LOAD {
                spare += 1;
                continue;
            }
            let Some(t) = nearest(&self.targets, |t| {
                dist(t.x, t.y, f.x, f.y) - t.hab as f32 * HAB_PULL
            }) else {
                spare += 1;
                continue;
            };
            let t = self.targets.swap_remove(t);
            let wps = self.go(&ship, (t.x, t.y), t.id, WaypointTask::Colonize);
            orders.fleet_waypoints.insert(f.id, wps);
            self.settle.push(t);
        }
        spare
    }

    /// Returns how many colonists the freighters left at crowded worlds could still carry.
    fn send_settlers(&mut self, mine: &[(&Fleet, Role)], orders: &mut EmpireOrders) -> u32 {
        let mut spare = 0;
        for (f, _) in mine.iter().filter(|(_, r)| *r == Role::Freighter) {
            if fleet_is_moving(f) || (f.cargo_minerals.total() > 0 && f.cargo_colonists == 0) {
                continue;
            }
            let mut ship = (*f).clone();
            let cap = fleet_cargo_capacity(f, self.emp).saturating_mul(100);
            if f.cargo_colonists < MIN_LOAD {
                let Some(d) = self
                    .donor_at(f)
                    .filter(|&d| self.donors[d].surplus >= 2_000)
                else {
                    // Fly to the crowded world that fills the ship soonest.
                    let best = nearest(&self.donors, |d| {
                        dist(d.x, d.y, f.x, f.y) + if d.surplus * 2 < cap { 150.0 } else { 0.0 }
                    });
                    if let Some(d) = best.filter(|&d| self.donors[d].surplus >= 2_000) {
                        let d = &mut self.donors[d];
                        d.surplus = d.surplus.saturating_sub(cap);
                        let (at, id) = ((d.x, d.y), d.id);
                        take_over(orders, f.id);
                        let wps = self.go(f, at, id, WaypointTask::None);
                        orders.fleet_waypoints.insert(f.id, wps);
                    }
                    continue;
                };
                let load = cap.min(self.donors[d].surplus);
                let Some(t) = self.pick_settlement(f, load) else {
                    spare += cap;
                    continue;
                };
                take_over(orders, f.id);
                let want = self.settle[t].room.max(2_000);
                self.load(&mut ship, d, want, orders);
                self.deliver(&ship, t, orders);
            } else if let Some(t) = self.pick_settlement(f, f.cargo_colonists) {
                take_over(orders, f.id);
                self.deliver(&ship, t, orders);
            }
        }
        spare
    }

    fn pick_settlement(&self, f: &Fleet, load: u32) -> Option<usize> {
        let speed = f32::from(fleet_ideal_warp(f, self.emp)).powi(2).max(1.0);
        let value = |w: &World| {
            let years = dist(w.x, w.y, f.x, f.y) / speed + TURNAROUND;
            load.min(w.room) as f32 * (0.2 + w.hab as f32 / 100.0) / years
        };
        self.settle
            .iter()
            .enumerate()
            .filter(|(_, w)| w.room >= 1_000)
            .max_by(|a, b| value(a.1).total_cmp(&value(b.1)))
            .map(|(i, _)| i)
    }

    fn deliver(&mut self, ship: &Fleet, t: usize, orders: &mut EmpireOrders) {
        let w = self.settle[t];
        let n = ship.cargo_colonists.min(w.room.max(1_000));
        self.settle[t].room = w.room.saturating_sub(n);
        let task = WaypointTask::Transport(TransportOrder {
            colonists: CargoAction::UnloadAmount(n),
            ..TransportOrder::default()
        });
        let wps = self.go(ship, (w.x, w.y), w.id, task);
        orders.fleet_waypoints.insert(ship.id, wps);
    }

    fn build(
        &self,
        turn: &Turn,
        spare_colony_ships: u32,
        spare_seats: u32,
        orders: &mut EmpireOrders,
    ) {
        let colony = self.designs.best_colonizer_id();
        let scout = self.designs.best_scout_id();
        let freighter = self.designs.best_freighter_id();
        let cost = |id: Option<DesignId>| {
            id.and_then(|i| self.designs.get(i))
                .map_or(Cost::zero(), |d| d.stats.cost)
        };
        let year = turn.turn_index;
        let mut colony_need = (self.targets.len() as u32).saturating_sub(spare_colony_ships);
        let scouts: u32 = self
            .view
            .owned_fleets
            .iter()
            .flat_map(|f| &f.ships)
            .filter(|(d, _)| self.designs.get(**d).is_some_and(|c| c.is_pure_scout))
            .map(|(_, n)| n)
            .sum();
        let unknown = self
            .view
            .planet_reports
            .iter()
            .filter(|r| r.intel.as_ref().and_then(|i| i.env).is_none())
            .count();
        let mut scout_need = if unknown > 10 {
            SCOUTS.saturating_sub(scouts)
        } else {
            0
        };
        let room: u32 = self.settle.iter().map(|w| w.room).sum();
        let mut seats_need = room.saturating_sub(spare_seats);

        let mut yards: Vec<&Planet> = self
            .view
            .owned_planets
            .iter()
            .filter(|p| planet_has_unlimited_dock(p, self.emp))
            .collect();
        yards.sort_by_key(|p| std::cmp::Reverse(p.factories));
        let mine_output = self.emp.race.mine_output;
        for p in yards {
            let income = planet_gross_resources(p, self.emp);
            let share = if year < EARLY_YEARS {
                EARLY_SHIP_SHARE
            } else {
                SHIP_SHARE
            };
            let mut budget = (f64::from(income) * share) as u32;
            // What this year's mining adds, so that factories do not always get to it first.
            let dug = |conc: u32| {
                let dug = u64::from(p.mines) * u64::from(mine_output) * u64::from(conc) / 1_000;
                u32::try_from(dug).unwrap_or(0)
            };
            let mut left = p.surface.add(Minerals::new(
                dug(p.concentrations.ironium),
                dug(p.concentrations.boranium),
                dug(p.concentrations.germanium),
            ));
            let mut take = |id: Option<DesignId>, want: u32| -> u32 {
                let c = cost(id);
                if id.is_none() || c.resources == 0 {
                    return 0;
                }
                let m = c.minerals;
                let n = want.min(affordable(&c, budget, left));
                budget -= n * c.resources;
                left.ironium -= n * m.ironium;
                left.boranium -= n * m.boranium;
                left.germanium -= n * m.germanium;
                n
            };
            let mut ships = Vec::new();
            let n = take(scout, scout_need.min(2));
            scout_need -= n;
            ships.push((scout, n));
            let n = take(colony, colony_need.min(COLONY_SHIPS_PER_YARD));
            colony_need -= n;
            ships.push((colony, n));
            // Freighters already at this world have taken their share of the surplus.
            let surplus = self
                .donors
                .iter()
                .find(|d| d.id == p.id)
                .map_or(0, |d| d.surplus);
            let seats = freighter
                .and_then(|i| self.designs.get(i))
                .map_or(0, |d| d.stats.cargo_capacity * 100);
            if seats > 0 && year >= 2 {
                let want = surplus.min(seats_need) / seats.min(20_000);
                let n = take(freighter, want.min(FREIGHTERS_PER_YARD));
                seats_need = seats_need.saturating_sub(n * seats);
                ships.push((freighter, n));
            }
            let old = orders.planet_queues.get(&p.id).unwrap_or(&p.queue).clone();
            let mut q: Vec<BuildQueueItem> = ships
                .into_iter()
                .filter(|(_, n)| *n > 0)
                .filter_map(|(d, n)| d.map(|d| BuildQueueItem::new(QueueItemKind::Ship(d), n)))
                .collect();
            q.extend(old.into_iter().filter(|i| !self.is_swarm_ship(i.kind)));
            // Expert would have waited for its colony ships and freighters; use the yard for war.
            let idle = !q.iter().any(|i| {
                matches!(i.kind, QueueItemKind::Ship(_)) && !self.is_swarm_ship(i.kind)
                    || matches!(i.kind, QueueItemKind::Starbase(_))
            });
            if idle && year >= WAR_YEAR && p.factories >= 40 {
                if let Some((d, n)) = self.warships(income, left) {
                    let at = q.iter().position(|i| i.kind.is_auto()).unwrap_or(q.len());
                    q.insert(at, BuildQueueItem::new(QueueItemKind::Ship(d), n));
                }
            }
            orders.planet_queues.insert(p.id, q);
        }
        self.tune_standing_orders(orders);
        self.research(orders);
    }

    /// Medium freighters carry three times as many settlers for the same Germanium.
    fn research(&self, orders: &mut EmpireOrders) {
        if self.emp.tech.construction < FREIGHTER_CONSTRUCTION {
            orders.research_field = Some(TechField::Construction);
            if self.view.year >= 2400 + EARLY_YEARS {
                orders.research_pct = Some(FREIGHTER_RESEARCH_PCT);
            }
        }
    }

    /// The best warship these minerals can pay for, and how many a year's income buys.
    fn warships(&self, income: u32, have: Minerals) -> Option<(DesignId, u32)> {
        let count = |c: &Cost| affordable(c, income.saturating_mul(2), have);
        self.designs
            .iter()
            .filter(|c| {
                c.is_main_warship
                    && c.hull_spec.req_construction >= WAR_HULL_CONSTRUCTION
                    && count(&c.stats.cost) > 0
            })
            .max_by_key(|c| {
                (
                    c.hull_spec.req_construction,
                    c.stats.is_ramscoop,
                    c.stats.cost.resources,
                    c.design.id,
                )
            })
            .map(|c| (c.design.id, count(&c.stats.cost).min(8)))
    }

    fn is_swarm_ship(&self, k: QueueItemKind) -> bool {
        matches!(k, QueueItemKind::Ship(d) if self.designs.get(d).is_some_and(|c| {
            c.stats.can_colonize || c.is_freighter || c.is_pure_scout
        }))
    }

    /// Expert builds at most 50 factories a year and starts mining too late for its Germanium.
    fn tune_standing_orders(&self, orders: &mut EmpireOrders) {
        for p in &self.view.owned_planets {
            let old = orders.planet_queues.get(&p.id).unwrap_or(&p.queue);
            let is_growth = |k| matches!(k, QueueItemKind::AutoFactory | QueueItemKind::AutoMine);
            let mut q: Vec<_> = old.iter().filter(|i| !is_growth(i.kind)).cloned().collect();
            let at = q.iter().position(|i| i.kind.is_auto()).unwrap_or(q.len());
            let first = p.factories.saturating_sub(p.mines).min(MINES_FIRST);
            let growth = [
                (QueueItemKind::AutoMine, first),
                (QueueItemKind::AutoFactory, 250),
                (QueueItemKind::AutoMine, 250),
            ];
            q.splice(
                at..at,
                growth
                    .into_iter()
                    .filter(|(_, n)| *n > 0)
                    .map(|(k, n)| BuildQueueItem::new(k, n)),
            );
            if q != p.queue {
                orders.planet_queues.insert(p.id, q);
            }
        }
    }
}

fn is_armed(d: &ShipDesign, emp: &Empire) -> bool {
    compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
}

/// How many colonists stay behind when a world sends settlers away.
fn people_to_keep(max_pop: u32, factories: u32, factories_per_10k: u32) -> u32 {
    let crew = u64::from(factories) * 10_000 / u64::from(factories_per_10k.max(1));
    let most = (f64::from(max_pop) * KEEP_FOR_FACTORIES) as u32;
    let least = (f64::from(max_pop) * KEEP) as u32;
    u32::try_from(crew).unwrap_or(most).clamp(least, most)
}

fn affordable(c: &Cost, resources: u32, have: Minerals) -> u32 {
    (resources / c.resources.max(1))
        .min(have.ironium / c.minerals.ironium.max(1))
        .min(have.boranium / c.minerals.boranium.max(1))
        .min(have.germanium / c.minerals.germanium.max(1))
}

fn nearest<T>(xs: &[T], key: impl Fn(&T) -> f32) -> Option<usize> {
    xs.iter()
        .enumerate()
        .min_by(|a, b| key(a.1).total_cmp(&key(b.1)))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crowded_worlds_keep_a_crew_for_their_factories() {
        assert_eq!(people_to_keep(500_000, 0, 12), 150_000);
        assert_eq!(people_to_keep(500_000, 240, 12), 200_000);
        assert_eq!(people_to_keep(500_000, 600, 12), 225_000);
        assert_eq!(people_to_keep(0, 5, 0), 0);
    }

    #[test]
    fn the_scarcest_input_limits_a_batch() {
        let c = Cost::new(15, 15, 0, 13);
        assert_eq!(affordable(&c, 100, Minerals::new(100, 100, 100)), 6);
        assert_eq!(affordable(&c, 100, Minerals::new(100, 100, 30)), 2);
        assert_eq!(affordable(&c, 100, Minerals::zero()), 0);
    }

    #[test]
    fn taking_over_a_fleet_drops_only_its_own_orders() {
        let mut o = EmpireOrders::default();
        for id in [1, 2] {
            o.fleet_waypoints.insert(id, Vec::new());
        }
        let merge = |a, b| FleetOp::Merge {
            source_fleet_id: a,
            target_fleet_id: b,
        };
        o.fleet_ops = vec![merge(1, 2), merge(3, 1), merge(2, 3)];
        take_over(&mut o, 1);
        assert_eq!(o.fleet_ops, vec![merge(2, 3)]);
        assert_eq!(o.fleet_waypoints.keys().collect::<Vec<_>>(), [&2]);
    }
}
