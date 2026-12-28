//! Gatecrasher (`It`). Starts as plain Expert; see `bots/PROPOSALS.md` for the plan.

mod forts;
mod network;

use bot_kit::sim_core::state::{EmpireOrders, FleetOp, Minefield, PlayerView};
use bot_kit::{is_enemy, knob, Turn};
use network::Network;
use std::collections::BTreeSet;

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let expert_turn = Turn { turn_index: turn.turn_index, view: if knob("MASK", 1.0) > 0.0 { forts::hide_forts(&turn.view) } else { turn.view.clone() } };
    let mut orders = bot_kit::expert_orders(&expert_turn);
    if knob("FORTS", 1.0) > 0.0 { forts::build_forts(&turn.view, &mut orders); }
    let network = Network::new(&turn.view);
    if knob("ROUTE", 1.0) > 0.0 {
        route_fleets(&turn.view, &network, &mut orders);
    }
    trace(turn, &network, &orders);
    (orders, None)
}

fn trace(turn: &Turn, network: &Network, orders: &EmpireOrders) {
    use bot_kit::sim_core::state::*;
    if knob("TRACE", 0.0) == 0.0 { return; }
    let v = &turn.view;
    let e = &v.empire;
    if turn.turn_index % 10 != 0 { return; }
    let st = |id: &DesignId| e.designs.iter().find(|d| d.id == *id).map(|d| bot_kit::sim_core::rules::compute_design_stats_for_race(d, &e.tech, &e.race));
    for d in e.designs.iter().filter(|d| d.name.starts_with("Gate Fort")) { eprintln!("  fort {} {:?} used {}", d.name, st(&d.id).unwrap().cost, v.owned_planets.iter().filter(|p| p.starbase == Some(d.id)).count()); }
    let mut stacks: Vec<(u32, u32, String)> = vec![];
    let (mut fr, mut col, mut jumps) = (0, 0, 0);
    for f in &v.owned_fleets {
        let w = orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints);
        if w.iter().any(|w| matches!(w.task, WaypointTask::Stargate{..})) { jumps += 1; }
        let armed: u32 = f.ships.iter().filter(|(d, _)| st(d).is_some_and(|s| s.is_armed())).map(|(_, n)| *n).sum();
        if armed > 0 { stacks.push((armed, network::heaviest_ship(f, e), format!("{:.0},{:.0}", f.x, f.y))); }
        else if f.ships.keys().any(|d| st(d).is_some_and(|s| s.can_colonize)) { col += f.total_ships() }
        else if f.ships.keys().any(|d| st(d).is_some_and(|s| s.cargo_capacity > 0)) { fr += f.total_ships() }
    }
    stacks.sort_by(|a, b| b.cmp(a));
    let en = v.planet_reports.iter().filter(|p| p.intel.as_ref().and_then(|i| i.owner).is_some_and(|o| is_enemy(v, o))).count();
    let es: u32 = v.scanned_fleets.iter().filter(|f| is_enemy(v, f.owner)).map(|f| f.ships_by_design.iter().filter(|(d, _)| d.slots.iter().any(|s| matches!(bot_kit::sim_core::rules::component_spec(s.component).kind, bot_kit::sim_core::rules::ComponentKind::Beam{..} | bot_kit::sim_core::rules::ComponentKind::Torpedo{..}))).map(|x| x.1).sum::<u32>()).sum();
    let res: u32 = v.owned_planets.iter().map(|p| bot_kit::sim_core::rules::planet_gross_resources(p, e)).sum();
    let pop: u32 = v.owned_planets.iter().map(|p| p.population / 1000).sum();
    eprintln!("T{} {:?} w{} pl{} bases{} gates{} res{} pop{} fr{} col{} jump{} enemypl{} enemywar{} tech{:?} war{} {:?}", turn.turn_index, std::thread::current().id(), v.width, v.owned_planets.len(), v.owned_planets.iter().filter(|p| p.starbase.is_some()).count(), network.gates.len(), res, pop, fr, col, jumps, en, es, (e.tech.energy, e.tech.weapons, e.tech.propulsion, e.tech.construction, e.tech.electronics, e.tech.biotechnology), stacks.iter().map(|s| s.0).sum::<u32>(), stacks.iter().take(6).collect::<Vec<_>>());
}

/// Sends every fleet, including those already under way, through the gates where that is quicker.
fn route_fleets(view: &PlayerView, network: &Network, orders: &mut EmpireOrders) {
    let minefields: Vec<&Minefield> = view
        .visible_minefields
        .iter()
        .filter(|m| m.mines > 0 && is_enemy(view, m.owner))
        .collect();
    let merged_away: BTreeSet<_> = orders
        .fleet_ops
        .iter()
        .filter_map(|op| match op {
            FleetOp::Merge {
                source_fleet_id, ..
            } => Some(*source_fleet_id),
            _ => None,
        })
        .collect();
    for fleet in &view.owned_fleets {
        if fleet.repeat_orders || merged_away.contains(&fleet.id) {
            continue;
        }
        let current = orders
            .fleet_waypoints
            .get(&fleet.id)
            .unwrap_or(&fleet.waypoints);
        if let Some(route) = network.reroute(fleet, current, &view.empire, &minefields) {
            orders.fleet_waypoints.insert(fleet.id, route);
        }
    }
}
