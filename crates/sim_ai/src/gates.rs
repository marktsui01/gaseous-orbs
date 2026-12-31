//! The stargate network: which gates a fleet can use, and the fastest way anywhere through them.

use crate::ai_common::is_hostile_empire;
use crate::ai_t1::{fleet_ideal_warp, safe_fuel_warp_t1};
use crate::ai_t3::collect_gated_planets;
use sim_core::rules::compute_design_stats_for_race;
use sim_core::state::{
    Empire, EmpireOrders, Fleet, FleetId, FleetOp, Minefield, PlanetId, PlayerView, Prt, Waypoint,
    WaypointTask,
};
use std::collections::BTreeSet;

/// Longest safe jump and heaviest safe ship above which a gate counts as unlimited.
const UNLIMITED: u32 = 100_000;

#[derive(Debug, Clone, Copy)]
pub struct Gate {
    pub planet: PlanetId,
    pub x: f32,
    pub y: f32,
    pub max_mass: u32,
    pub range: u32,
}

impl Gate {
    fn distance(&self, (x, y): (f32, f32)) -> f32 {
        (self.x - x).hypot(self.y - y)
    }

    /// A jump that damages nothing. The weaker gate of the two sets the limits.
    fn reaches(&self, other: &Gate, ship_mass: u32) -> bool {
        let mass = self.max_mass.min(other.max_mass);
        let range = self.range.min(other.range);
        (mass >= UNLIMITED || ship_mass <= mass)
            && (range >= UNLIMITED || self.distance((other.x, other.y)) <= range as f32)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Network {
    pub gates: Vec<Gate>,
}

/// A trip: the gates to pass through in order (none for a direct flight) and how long it takes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trip {
    pub years: f32,
    /// Indexes into `Network::gates`. The first is where the fleet enters.
    pub gates: Vec<usize>,
}

fn flight_years(distance: f32, warp: u8) -> f32 {
    if distance < 0.5 {
        return 0.0;
    }
    (distance / f32::from(warp.max(1)).powi(2)).ceil()
}

impl Network {
    pub fn new(view: &PlayerView) -> Self {
        let gates = collect_gated_planets(view)
            .into_iter()
            .map(|(planet, x, y, max_mass, range)| Gate {
                planet,
                x,
                y,
                max_mass,
                range,
            })
            .collect();
        Self { gates }
    }

    /// The quickest trip from `from` to `to`. A jump takes a year whatever its length. Between
    /// equally quick trips the one that flies least wins, because it burns less fuel.
    pub fn fastest(&self, from: (f32, f32), to: (f32, f32), warp: u8, ship_mass: u32) -> Trip {
        const PER_LY: f32 = 1e-4;
        let direct = (from.0 - to.0).hypot(from.1 - to.1);
        let fly = |d: f32| flight_years(d, warp) + d * PER_LY;
        let mut cost: Vec<f32> = self.gates.iter().map(|g| fly(g.distance(from))).collect();
        let mut previous: Vec<Option<usize>> = vec![None; self.gates.len()];
        let mut done = vec![false; self.gates.len()];
        while let Some(here) = (0..self.gates.len())
            .filter(|&i| !done[i])
            .min_by(|&a, &b| cost[a].total_cmp(&cost[b]))
        {
            done[here] = true;
            for next in 0..self.gates.len() {
                if !done[next]
                    && cost[here] + 1.0 < cost[next]
                    && self.gates[here].reaches(&self.gates[next], ship_mass)
                {
                    cost[next] = cost[here] + 1.0;
                    previous[next] = Some(here);
                }
            }
        }
        let exit = (0..self.gates.len())
            .filter(|&i| previous[i].is_some())
            .map(|i| (i, cost[i] + fly(self.gates[i].distance(to))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|&(_, total)| total < fly(direct));
        let Some((exit, total)) = exit else {
            return Trip {
                years: fly(direct),
                gates: Vec::new(),
            };
        };
        let mut gates = vec![exit];
        while let Some(before) = previous[gates[gates.len() - 1]] {
            gates.push(before);
        }
        gates.reverse();
        Trip {
            years: total,
            gates,
        }
    }

    /// `waypoints` with every leg sent through the network where that is quicker, or `None` if the
    /// route is already right.
    pub fn reroute(
        &self,
        fleet: &Fleet,
        waypoints: &[Waypoint],
        emp: &Empire,
        minefields: &[&Minefield],
        any_cargo: bool,
    ) -> Option<Vec<Waypoint>> {
        let cruise = fleet_ideal_warp(fleet, emp);
        let mass = heaviest_ship(fleet, emp);
        let mut at = fleet.clone();
        let mut routed: Vec<Waypoint> = Vec::new();
        for (i, leg) in destinations(waypoints).into_iter().enumerate() {
            let Some(stop) = leg.last() else { continue };
            if i > 0 && !any_cargo {
                // It may be loaded by then.
                routed.extend(leg);
                continue;
            }
            let warp_from = |f: &Fleet, to: (f32, f32), wanted: u8| {
                safe_fuel_warp_t1(f, emp, minefields, to, wanted.max(cruise))
            };
            let trip = self.fastest((at.x, at.y), (stop.x, stop.y), cruise, mass);
            if let Some((&entry, hops)) = trip.gates.split_first() {
                let entry = &self.gates[entry];
                if entry.distance((at.x, at.y)) >= 0.5 {
                    let warp = warp_from(&at, (entry.x, entry.y), 1);
                    routed.push(gate_waypoint(entry, warp, WaypointTask::None));
                }
                for &hop in hops {
                    let gate = &self.gates[hop];
                    let task = WaypointTask::Stargate {
                        dest_planet_id: gate.planet,
                    };
                    routed.push(gate_waypoint(gate, 1, task));
                    (at.x, at.y) = (gate.x, gate.y);
                }
                routed.push(Waypoint {
                    warp: warp_from(&at, (stop.x, stop.y), stop.warp),
                    ..stop.clone()
                });
            } else {
                routed.extend(leg.iter().cloned());
            }
            (at.x, at.y) = (stop.x, stop.y);
        }
        (routed != waypoints).then_some(routed)
    }
}

fn gate_waypoint(gate: &Gate, warp: u8, task: WaypointTask) -> Waypoint {
    Waypoint {
        x: gate.x,
        y: gate.y,
        planet_id: Some(gate.planet),
        target_fleet_id: None,
        warp,
        task,
    }
}

pub fn heaviest_ship(fleet: &Fleet, emp: &Empire) -> u32 {
    fleet
        .ships
        .iter()
        .filter(|(_, &n)| n > 0)
        .filter_map(|(id, _)| emp.designs.iter().find(|d| d.id == *id))
        .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mass)
        .max()
        .unwrap_or(0)
}

/// Splits a route into the places the fleet really has business at. Each group ends in such a stop
/// and starts with the deep-space points on the way to it. Old gate hops are dropped.
fn destinations(waypoints: &[Waypoint]) -> Vec<Vec<Waypoint>> {
    let is_jump = |w: &Waypoint| matches!(w.task, WaypointTask::Stargate { .. });
    let mut legs = Vec::new();
    let mut leg: Vec<Waypoint> = Vec::new();
    for (i, w) in waypoints.iter().enumerate() {
        let last = i + 1 == waypoints.len();
        let entry = w.task == WaypointTask::None && waypoints.get(i + 1).is_some_and(is_jump);
        if !last && (is_jump(w) || entry) {
            continue;
        }
        leg.push(w.clone());
        let on_the_way =
            w.task == WaypointTask::None && w.planet_id.is_none() && w.target_fleet_id.is_none();
        if last || !on_the_way {
            legs.push(std::mem::take(&mut leg));
        }
    }
    legs
}

/// Sends every fleet, including those already under way, through the gates where that is quicker.
pub fn route_fleets(view: &PlayerView, orders: &mut EmpireOrders) {
    let network = Network::new(view);
    if network.gates.len() < 2 {
        return;
    }
    // Only this race can jump with something in the hold.
    let any_cargo = view.empire.race.prt == Prt::It;
    let minefields: Vec<&Minefield> = view
        .visible_minefields
        .iter()
        .filter(|m| m.mines > 0 && is_hostile_empire(view, m.owner))
        .collect();
    let merged_away = merged_away(orders);
    for fleet in &view.owned_fleets {
        if fleet.repeat_orders || merged_away.contains(&fleet.id) {
            continue;
        }
        if !any_cargo && (carries_cargo(fleet) || moves_cargo(orders, fleet.id)) {
            continue;
        }
        let current = orders
            .fleet_waypoints
            .get(&fleet.id)
            .unwrap_or(&fleet.waypoints);
        if let Some(route) = network.reroute(fleet, current, &view.empire, &minefields, any_cargo) {
            orders.fleet_waypoints.insert(fleet.id, route);
        }
    }
}

fn carries_cargo(fleet: &Fleet) -> bool {
    fleet.cargo_colonists > 0 || fleet.cargo_minerals.total() > 0
}

fn moves_cargo(orders: &EmpireOrders, id: FleetId) -> bool {
    orders.fleet_ops.iter().any(|op| {
        matches!(op, FleetOp::TransferCargo { fleet_id, .. } | FleetOp::TransferSalvage { fleet_id, .. } if *fleet_id == id)
    })
}

/// Fleets that will have joined another one before anything moves.
fn merged_away(orders: &EmpireOrders) -> BTreeSet<FleetId> {
    orders
        .fleet_ops
        .iter()
        .filter_map(|op| match op {
            FleetOp::Merge {
                source_fleet_id, ..
            } => Some(*source_fleet_id),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(planet: PlanetId, x: f32, max_mass: u32, range: u32) -> Gate {
        Gate {
            planet,
            x,
            y: 0.0,
            max_mass,
            range,
        }
    }

    fn stop(x: f32, planet_id: Option<PlanetId>, task: WaypointTask) -> Waypoint {
        Waypoint {
            x,
            y: 0.0,
            planet_id,
            target_fleet_id: None,
            warp: 5,
            task,
        }
    }

    #[test]
    fn chains_jumps_that_are_each_in_range() {
        let gates = vec![
            gate(1, 0.0, 100, 250),
            gate(2, 200.0, 100, 250),
            gate(3, 400.0, 100, 250),
        ];
        let net = Network { gates };
        let trip = net.fastest((0.0, 0.0), (410.0, 0.0), 5, 90);
        assert_eq!(trip.gates, vec![0, 1, 2]);
        assert_eq!(trip.years.floor(), 3.0);
    }

    #[test]
    fn heavy_ships_fly_when_a_gate_would_damage_them() {
        let gates = vec![gate(1, 0.0, u32::MAX, 300), gate(2, 200.0, 100, 250)];
        let net = Network { gates };
        let to = (200.0, 0.0);
        assert!(net.fastest((0.0, 0.0), to, 5, 200).gates.is_empty());
        assert_eq!(net.fastest((0.0, 0.0), to, 5, 100).gates, vec![0, 1]);
    }

    #[test]
    fn flies_without_gates_and_saves_fuel_when_a_jump_takes_as_long() {
        let direct = Network::default().fastest((0.0, 0.0), (50.0, 0.0), 5, 10);
        assert!(direct.gates.is_empty() && direct.years.floor() == 2.0);
        let gates = vec![gate(1, 0.0, 100, 250), gate(2, 20.0, 100, 250)];
        let hop = Network { gates }.fastest((0.0, 0.0), (20.0, 0.0), 5, 10);
        assert_eq!(hop.gates, vec![0, 1]);
    }

    #[test]
    fn rerouting_drops_old_jumps_but_keeps_every_errand() {
        let jump = WaypointTask::Stargate { dest_planet_id: 2 };
        let route = [
            stop(0.0, Some(1), WaypointTask::None),
            stop(200.0, Some(2), jump),
            stop(230.0, None, WaypointTask::None),
            stop(260.0, Some(3), WaypointTask::UnloadAll),
            stop(300.0, Some(4), WaypointTask::Colonize),
        ];
        let legs = destinations(&route);
        assert_eq!(legs, vec![route[2..4].to_vec(), route[4..].to_vec()]);
    }
}
