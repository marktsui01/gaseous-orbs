//! Verdant (`Ca`): out-grows the opponent, then builds battleships its mined-out worlds can afford.

mod arsenal;
mod empire;
mod growth;
mod prospects;
mod yards;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::Turn;

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut orders = bot_kit::expert_orders(turn);
    if bot_kit::knob("GROW", 1.0) > 0.0 { growth::expand(&turn.view, &mut orders); }
    if bot_kit::knob("BB", 1.0) > 0.0 { arsenal::modernise(&turn.view, &mut orders); }
    (orders, None)
}
