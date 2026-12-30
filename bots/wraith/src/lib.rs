//! Wraith (`Ss`): the enemy never sees it coming. Magpie's code runs the economy and the colony raids.
//! On top of it, barges keep the big shipyards fed, raiders carry guns, and the war fleet is cloaked.
//! `PLAN.md` lists what comes next.

mod haul;
mod shroud;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{rhythm, Turn};
use magpie::Style;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Raiders shoot their way past the base of any colony this small. Larger ones have real defences.
const RAIDERS: Style = Style {
    storm_below: 250_000,
};
/// Cloak points for each warship: 87.5%, which a fleet at warp 9 needs to arrive unseen.
const SHROUD: u32 = 600;

#[derive(Default, Serialize, Deserialize)]
struct Memory {
    raid: magpie::Memory,
}

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    let view = &turn.view;
    let without_barges = Turn {
        turn_index: turn.turn_index,
        view: magpie::without_designs(view, haul::is_barge),
    };
    let mut orders = magpie::wanted_orders(&without_barges, &mut memory.raid, RAIDERS);
    haul::plan(view, &mut orders);
    shroud::cover(&view.empire, SHROUD, &mut orders);
    let orders = rhythm::pace(turn, orders, &BTreeMap::new());
    (orders, bot_kit::save(&memory))
}
