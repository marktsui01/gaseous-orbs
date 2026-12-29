//! Locust (`He`): a swarm of small colonies. See `swarm.rs` for the parts that differ from Expert.

mod swarm;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{rhythm, Turn};
use std::collections::BTreeMap;

pub fn plan(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut profile = bot_kit::expert_profile(turn);
    // Expert stops giving orders past a yearly limit, which a swarm of small fleets would use up.
    profile.max_micro_ops_early = 300;
    profile.max_micro_ops_late = 400;
    let mut orders = bot_kit::orders_with_profile(turn, &profile);
    swarm::apply(turn, &mut orders);
    (rhythm::pace(turn, orders, &BTreeMap::new()), None)
}
