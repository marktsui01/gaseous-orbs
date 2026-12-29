//! Magpie (`Ss`): steals the opponent's nests. Expert runs the economy and the war fleet; cloaked
//! Rogues full of colonists slip past the enemy fleet and take young, unguarded colonies.

mod raid;
mod thief;

use bot_kit::sim_core::state::{EmpireOrders, PlayerView, QueueItemKind};
use bot_kit::{rhythm, Turn};
use raid::Memory;
use std::collections::BTreeMap;

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    let view = &turn.view;
    let expert_turn = Turn {
        turn_index: turn.turn_index,
        view: without_thieves(view),
    };
    let mut orders = bot_kit::expert_orders(&expert_turn);
    raid::plan(view, &mut memory, &mut orders);
    let orders = rhythm::pace(turn, orders, &BTreeMap::new());
    (orders, bot_kit::save(&memory))
}

/// The view Expert plans from. It must not count, command or scrap the thieves.
fn without_thieves(view: &PlayerView) -> PlayerView {
    let mut v = view.clone();
    v.owned_fleets
        .retain(|f| !thief::is_thief_fleet(f, &view.empire));
    let hidden: Vec<_> = view
        .empire
        .designs
        .iter()
        .filter(|d| thief::is_thief(d))
        .map(|d| d.id)
        .collect();
    v.empire.designs.retain(|d| !hidden.contains(&d.id));
    for p in &mut v.owned_planets {
        p.queue
            .retain(|q| !matches!(q.kind, QueueItemKind::Ship(id) if hidden.contains(&id)));
    }
    v
}
