//! Locust (`He`): a swarm of small colonies. See `swarm.rs` for the parts that differ from Expert.

mod swarm;
mod trace;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{knob, Turn};

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut profile = bot_kit::expert_profile(turn);
    profile.max_micro_ops_early = 300;
    profile.max_micro_ops_late = 400;
    let mut orders = bot_kit::orders_with_profile(turn, &profile);
    if knob("SWARM", 1.0) > 0.0 {
        swarm::apply(turn, &mut orders);
    }
    if knob("TRACE", 0.0) > 0.0 {
        trace::trace(turn, &orders);
    }
    (orders, None)
}
