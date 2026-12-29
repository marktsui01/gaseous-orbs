//! Verdant (`Ca`): out-grows the opponent, then builds battleships its mined-out worlds can afford.

mod arsenal;
mod empire;
mod growth;
mod prospects;
mod yards;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{rhythm, Turn};
use std::collections::BTreeMap;

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut orders = bot_kit::expert_orders(turn);
    growth::expand(&turn.view, &mut orders);
    arsenal::modernise(&turn.view, &mut orders);
    (rhythm::pace(turn, orders, &BTreeMap::new()), None)
}
