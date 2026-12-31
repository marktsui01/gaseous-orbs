//! Magpie (`Ss`): steals the opponent's nests. Expert runs the economy and the war fleet; cloaked
//! Rogues full of colonists slip past the enemy fleet and take young, unguarded colonies.

mod raid;
mod thief;

use bot_kit::sim_ai::ai_common::without_designs;
use bot_kit::sim_core::state::{EmpireOrders, PlayerView};
use bot_kit::{rhythm, Turn};
pub use raid::{Memory, Style};
use std::collections::BTreeMap;
pub use thief::is_thief;

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    let orders = wanted_orders(turn, &mut memory, Style::SNEAKY);
    let orders = rhythm::pace(turn, orders, &BTreeMap::new());
    (orders, bot_kit::save(&memory))
}

/// Every order Magpie would like to give, before pacing. Wraith builds on this.
pub fn wanted_orders(turn: &Turn, memory: &mut Memory, style: Style) -> EmpireOrders {
    let view = &turn.view;
    let expert_turn = Turn {
        turn_index: turn.turn_index,
        view: without_thieves(view),
    };
    let mut orders = bot_kit::expert_orders(&expert_turn);
    raid::plan(view, memory, style, &mut orders);
    orders
}

/// The view Expert plans from. It must not count, command or scrap the thieves.
fn without_thieves(view: &PlayerView) -> PlayerView {
    without_designs(view, thief::is_thief)
}
