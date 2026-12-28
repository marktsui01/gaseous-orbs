//! Gatecrasher (`It`). Starts as plain Expert; see `bots/PROPOSALS.md` for the plan.

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::Turn;

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    (bot_kit::expert_orders(turn), None)
}
