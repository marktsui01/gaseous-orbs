//! Wraith (`Ss`): the enemy never sees it coming. Magpie's code runs the economy and the colony raids.
//! On top of it, barges keep the big shipyards fed, raiders carry guns, the war fleet is cloaked and only
//! takes fights it should win, attacks come out of the dark, and convoys rob the enemy's stockpiles.
//! `PLAN.md` has what each part gained and what did not work.

mod freight;
mod haul;
mod heist;
mod shroud;
mod veil;

use bot_kit::forecast::Forecaster;
use bot_kit::sim_core::state::EmpireOrders;
use bot_kit::{caution, rhythm, Turn};
use magpie::Style;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Raiders shoot their way past the base of any colony this small. Larger ones have real defences.
const RAIDERS: Style = Style {
    storm_below: 250_000,
};
/// Cloak points for each warship: 87.5%, which a fleet at warp 9 needs to arrive unseen.
const SHROUD: u32 = 600;

/// Battle forecasts per turn, in the units of `Forecaster::charge`. It bounds the bot's fuel.
const FORECAST_BUDGET: u32 = 14_000;

#[derive(Default, Serialize, Deserialize)]
struct Memory {
    raid: magpie::Memory,
    heist: heist::Memory,
}

pub fn plan(turn: &Turn, state: Option<&str>) -> (EmpireOrders, Option<String>) {
    let mut memory: Memory = bot_kit::load(state);
    let view = &turn.view;
    let without_freighters = Turn {
        turn_index: turn.turn_index,
        view: magpie::without_designs(view, |d| haul::is_barge(d) || heist::is_heist(d)),
    };
    let mut orders = magpie::wanted_orders(&without_freighters, &mut memory.raid, RAIDERS);
    haul::plan(view, &mut orders);
    heist::plan(view, &mut memory.heist, &mut orders);
    shroud::cover(&view.empire, SHROUD, &mut orders);
    // Judge the war fleet's attacks. Raiders slip in where a fair fight would fail.
    let war_fleet = magpie::without_designs(view, |d| {
        haul::is_barge(d) || heist::is_heist(d) || magpie::is_thief(d)
    });
    let forecaster = Forecaster::new(&view.empire, FORECAST_BUDGET);
    caution::review(&war_fleet, &mut orders, &forecaster);
    // Expert's fleets and the raiders attack out of the dark. Convoys are hidden well enough already.
    let attackers = magpie::without_designs(view, |d| haul::is_barge(d) || heist::is_heist(d));
    veil::draw(&attackers, &mut orders);
    let orders = rhythm::pace(turn, orders, &BTreeMap::new());
    (orders, bot_kit::save(&memory))
}

#[cfg(test)]
mod tests {
    use bot_kit::sim_core::state::{Empire, PlayerView, Prt, TechLevels};

    /// A Super-Stealth empire with every tech field at `level`.
    pub fn stealthy_empire(level: u8) -> Empire {
        let raw = include_str!("../../../docs/examples/bot_turn_request.json");
        let mut req: serde_json::Value = serde_json::from_str(raw).unwrap();
        let view: PlayerView = serde_json::from_str(&req["view"].take().to_string()).unwrap();
        let mut emp = view.empire;
        emp.race.prt = Prt::Ss;
        emp.tech = TechLevels::new(level, level, level, level, level, level);
        emp
    }

    /// Our view of a 1,000 ly map where the enemy owns a world at each point.
    pub fn view_with_enemies(at: &[(f32, f32)]) -> PlayerView {
        let raw = include_str!("../../../docs/examples/bot_turn_request.json");
        let mut req: serde_json::Value = serde_json::from_str(raw).unwrap();
        let mut view: PlayerView = serde_json::from_str(&req["view"].take().to_string()).unwrap();
        (view.width, view.height) = (1_000.0, 1_000.0);
        view.teams.clear();
        let enemy = view.empire.id + 1;
        let seen = view.planet_reports.iter().find(|p| p.intel.is_some());
        let sample = seen.unwrap().clone();
        let worlds = at.iter().enumerate().map(|(i, &(x, y))| {
            let mut p = sample.clone();
            (p.id, p.x, p.y) = (i as u32 + 1, x, y);
            p.intel.as_mut().unwrap().owner = Some(enemy);
            p
        });
        view.planet_reports = worlds.collect();
        view
    }
}
