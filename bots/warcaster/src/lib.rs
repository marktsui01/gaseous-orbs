//! Warcaster (`Wm`).
mod designs;
mod diag;
mod fleets;
mod forecast;
use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{knob, Turn};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct Memory {
    workshop: designs::Workshop,
}

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    if knob("DIAG", 0.0) > 0.0 { diag::battles(turn); }
    let mut orders = bot_kit::expert_orders(turn);
    let fc = forecast::Forecaster::new(&turn.view.empire, knob("SIMS", 12000.0) as u32);
    if knob("DESIGNS", 1.0) > 0.0 { designs::improve(&turn.view, &mut orders, &mut memory.workshop, &fc); }
    if knob("FLEETS", 1.0) > 0.0 { fleets::review(&turn.view, &mut orders, &fc); }
    if knob("DODGE", 0.0) > 0.0 { fleets::dodge(&turn.view, &mut orders, &fc); }
    if knob("LAUNCH", 0.0) > 0.0 { fleets::launch(&turn.view, &mut orders, &fc); }
    if knob("SHELTER", 0.0) > 0.0 { fleets::shelter_bombers(&turn.view, &mut orders, &fc); }
    (orders, bot_kit::save(&memory))
}
