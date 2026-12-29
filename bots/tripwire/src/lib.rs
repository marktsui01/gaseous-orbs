//! Tripwire (`Sd`): minefields as a weapon.
//!
//! Small mine layers fly to the enemy's shipyards, then to its colonies, park just outside, and each
//! keeps one minefield that slowly grows until it reaches the planet, then goes off. That destroys
//! ships soon after they are built. The layers' own hull is immune.
//! Everything else (economy, warships, research) is Expert's, planned as if the layers did not exist,
//! and then cut down to what a person might do in a year (`bot_kit::rhythm`).

mod fields;
mod layers;
mod siege;

use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::Turn;

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: siege::Memory = bot_kit::load(state);
    let own = layers::Layers::split_from(&turn.view);
    let rest = Turn {
        turn_index: turn.turn_index,
        view: own.view_without_them(&turn.view),
    };
    let mut orders = bot_kit::expert_orders(&rest);
    let sites = siege::plan_sites(turn);
    own.plan_builds(turn, &sites, &mut orders);
    own.plan_moves(turn, &sites, &mut memory, &mut orders);
    let worth = fields::plan_detonations(turn, &sites, &mut orders);
    let orders = bot_kit::rhythm::pace(turn, orders, &worth);
    (orders, bot_kit::save(&memory))
}
