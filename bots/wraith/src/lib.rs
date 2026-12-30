//! Wraith (`Ss`): the enemy never sees it coming. Magpie runs the economy and the colony raids;
//! `PLAN.md` lists what is added on top.

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{rhythm, Turn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Serialize, Deserialize)]
struct Memory {
    raid: magpie::Memory,
}

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    let orders = magpie::wanted_orders(turn, &mut memory.raid);
    let orders = rhythm::pace(turn, orders, &BTreeMap::new());
    (orders, bot_kit::save(&memory))
}
