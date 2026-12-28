//! Gatecrasher (`It`): a stargate over every colony, every ship travels by gate, and one strike
//! fleet waits at the gate nearest the enemy. Expert supplies the economy and the choice of targets.

mod forts;
mod network;
mod strike;

use bot_kit::sim_core::state::{EmpireOrders, FleetId, FleetOp, Minefield, PlayerView};
use bot_kit::{is_enemy, Turn};
use network::Network;
use std::collections::BTreeSet;

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let view = &turn.view;
    let expert_turn = Turn {
        turn_index: turn.turn_index,
        view: forts::hide_forts(view),
    };
    let mut orders = bot_kit::expert_orders(&expert_turn);
    let me = bot_kit::knob("MIRROR", 0.0) == 0.0 || view.empire.name != "Opponent";
    let k = |n: &str| if me { bot_kit::knob(n, 0.0) } else { 0.0 };
    if k("CON") > 0.0 && turn.turn_index >= k("CON") as u32 && view.empire.tech.construction < 10 {
        orders.research_field = Some(bot_kit::sim_core::state::TechField::Construction);
    }
    forts::build_forts(view, &mut orders);
    let network = Network::new(view);
    strike::command(view, &network, &mut orders);
    route_fleets(view, &network, &mut orders);
    (orders, None)
}

/// Sends every fleet, including those already under way, through the gates where that is quicker.
fn route_fleets(view: &PlayerView, network: &Network, orders: &mut EmpireOrders) {
    let minefields: Vec<&Minefield> = view
        .visible_minefields
        .iter()
        .filter(|m| m.mines > 0 && is_enemy(view, m.owner))
        .collect();
    let merged_away = merged_away(orders);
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
