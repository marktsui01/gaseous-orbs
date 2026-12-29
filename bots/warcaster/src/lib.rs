//! Warcaster (`Wm`): only takes fights it expects to win. It starts from Expert's orders, then uses
//! the real combat code to design warships and to call off attacks that would be bad trades.

mod designs;
mod fleets;
mod forecast;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{rhythm, Turn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Forecast budget per turn, in the units of `Forecaster::charge`. It bounds the bot's fuel.
const FORECAST_BUDGET: u32 = 14_000;

#[derive(Default, Serialize, Deserialize)]
struct Memory {
    workshop: designs::Workshop,
}

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    let mut orders = bot_kit::expert_orders(turn);
    let forecaster = forecast::Forecaster::new(&turn.view.empire, FORECAST_BUDGET);
    designs::improve(&turn.view, &mut orders, &mut memory.workshop, &forecaster);
    fleets::review(&turn.view, &mut orders, &forecaster);
    let orders = rhythm::pace(turn, orders, &BTreeMap::new());
    (orders, bot_kit::save(&memory))
}

#[cfg(test)]
fn test_view() -> bot_kit::sim_core::state::PlayerView {
    let raw = include_str!("../../../docs/examples/bot_turn_request.json");
    let request: serde_json::Value = serde_json::from_str(raw).unwrap();
    serde_json::from_value(request["view"].clone()).unwrap()
}
