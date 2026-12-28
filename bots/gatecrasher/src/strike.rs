//! The strike fleet: warships gather at one gate near the enemy, and jump back when a colony is
//! attacked.

use crate::merged_away;
use crate::network::{heaviest_ship, Network};
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_common::DesignIndex;
use bot_kit::sim_ai::ai_t1::{fleet_ideal_warp, planet_can_refuel};
use bot_kit::sim_ai::ai_t4::{
    estimate_owned_fleet_power_with_index, estimate_scanned_fleet_power, scanned_fleet_bomber_count,
};
use bot_kit::sim_core::state::{
    EmpireOrders, Fleet, FleetId, Planet, PlayerView, Waypoint, WaypointTask,
};
use std::collections::BTreeSet;

/// Enemy fleets this close to a colony count as attacking it.
const ALARM_LY: f32 = 50.0;

/// A colony further away than this is not worth breaking off for.
const RESCUE_YEARS: f32 = 3.5;

struct Warfleet<'a> {
    fleet: &'a Fleet,
    power: u32,
    warp: u8,
    mass: u32,
}

/// Adjusts Expert's combat orders. Expert picks the targets; this decides where the fleet waits and
/// which part of it answers an attack.
pub fn command(view: &PlayerView, network: &Network, orders: &mut EmpireOrders) {
    let fleets = warfleets(view, &merged_away(orders));
    let mut busy = BTreeSet::new();
    defend(view, network, &fleets, orders, &mut busy);
    let Some(hub) = hub(view, network) else {
        return;
    };
    for w in fleets.iter().filter(|w| !busy.contains(&w.fleet.id)) {
        let route = route_of(w.fleet, orders);
        let heading_home = match route.last() {
            None => view.owned_planets.iter().any(|p| is_at(w.fleet, p)),
            Some(last) => {
                last.task == WaypointTask::None
                    && last.target_fleet_id.is_none()
                    && view
                        .owned_planets
                        .iter()
                        .any(|p| last.planet_id == Some(p.id))
            }
        };
        if heading_home {
            if is_at(w.fleet, hub) {
                orders.fleet_waypoints.insert(w.fleet.id, Vec::new());
            } else {
                send(orders, w, hub);
            }
        }
    }
}

fn warfleets<'a>(view: &'a PlayerView, gone: &BTreeSet<FleetId>) -> Vec<Warfleet<'a>> {
    let designs = DesignIndex::new(&view.empire);
    view.owned_fleets
        .iter()
        .filter(|f| {
            !gone.contains(&f.id)
                && f.total_ships() > 0
                && f.ships.iter().filter(|(_, &n)| n > 0).all(|(&id, _)| {
                    designs
                        .get(id)
                        .is_some_and(|d| d.stats.is_armed() && !d.is_bomber)
                })
        })
        .map(|fleet| Warfleet {
            fleet,
            power: estimate_owned_fleet_power_with_index(fleet, &designs),
            warp: fleet_ideal_warp(fleet, &view.empire),
            mass: heaviest_ship(fleet, &view.empire),
        })
        .collect()
}

/// The gated shipyard nearest to any known enemy world.
fn hub<'a>(view: &'a PlayerView, network: &Network) -> Option<&'a Planet> {
    let enemy_worlds: Vec<(f32, f32)> = view
        .planet_reports
        .iter()
        .filter(|r| {
            let owner = r.intel.as_ref().and_then(|i| i.owner);
            owner.is_some_and(|o| is_enemy(view, o))
        })
        .map(|r| (r.x, r.y))
        .collect();
    let front = |p: &Planet| {
        enemy_worlds
            .iter()
            .map(|e| (e.0 - p.x).hypot(e.1 - p.y))
            .min_by(f32::total_cmp)
    };
    view.owned_planets
        .iter()
        .filter(|p| planet_can_refuel(p, &view.empire))
        .filter(|p| network.gates.iter().any(|g| g.planet == p.id))
        .filter_map(|p| Some((p, front(p)?)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(p, _)| p)
}

/// Sends the quickest fleet that is strong enough to every colony under attack.
fn defend(
    view: &PlayerView,
    network: &Network,
    fleets: &[Warfleet],
    orders: &mut EmpireOrders,
    busy: &mut BTreeSet<FleetId>,
) {
    for enemy in view
        .scanned_fleets
        .iter()
        .filter(|f| is_enemy(view, f.owner))
    {
        let power = estimate_scanned_fleet_power(enemy, &view.empire);
        if power == 0 && scanned_fleet_bomber_count(enemy, &view.empire) == 0 {
            continue;
        }
        let colony = view
            .owned_planets
            .iter()
            .map(|p| (p, (p.x - enemy.x).hypot(p.y - enemy.y)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((colony, _)) = colony.filter(|c| c.1 <= ALARM_LY) else {
            continue;
        };
        let answered = fleets.iter().any(|w| {
            route_of(w.fleet, orders)
                .iter()
                .any(|l| l.target_fleet_id == Some(enemy.id))
        });
        if answered {
            continue;
        }
        let rescuer = fleets
            .iter()
            .filter(|w| !busy.contains(&w.fleet.id) && w.power / 13 >= power / 10)
            .map(|w| {
                let from = (w.fleet.x, w.fleet.y);
                (
                    w,
                    network
                        .fastest(from, (colony.x, colony.y), w.warp, w.mass)
                        .years,
                )
            })
            .filter(|(_, years)| *years <= RESCUE_YEARS)
            .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.power.cmp(&b.0.power)));
        if let Some((w, _)) = rescuer {
            send(orders, w, colony);
            busy.insert(w.fleet.id);
        }
    }
}

fn is_at(fleet: &Fleet, planet: &Planet) -> bool {
    (fleet.x - planet.x).hypot(fleet.y - planet.y) < 0.5
}

fn route_of<'a>(fleet: &'a Fleet, orders: &'a EmpireOrders) -> &'a [Waypoint] {
    orders
        .fleet_waypoints
        .get(&fleet.id)
        .unwrap_or(&fleet.waypoints)
}

fn send(orders: &mut EmpireOrders, w: &Warfleet, planet: &Planet) {
    let stop = Waypoint {
        x: planet.x,
        y: planet.y,
        planet_id: Some(planet.id),
        target_fleet_id: None,
        warp: w.warp,
        task: WaypointTask::None,
    };
    orders.fleet_waypoints.insert(w.fleet.id, vec![stop]);
}
