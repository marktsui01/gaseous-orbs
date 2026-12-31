//! Shared plumbing for the arena bots in this folder: the turn loop, saved memory, plain Expert
//! orders to build on, remembered enemy sightings, and tuning knobs.

use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sim_ai::ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_ai::ai_profile::AiProfile;
use sim_core::state::{EmpireId, EmpireOrders, FleetId, PlayerView, ScannedFleet};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};

pub mod caution;
pub mod forecast;

/// Plays at a human pace. Bots pass Expert's unpaced orders plus their own.
pub mod rhythm {
    use crate::Turn;
    use sim_ai::rhythm::Attention;
    use sim_core::state::{EmpireOrders, MinefieldId};
    use std::collections::BTreeMap;

    pub fn pace(
        turn: &Turn,
        mut orders: EmpireOrders,
        worth: &BTreeMap<MinefieldId, f32>,
    ) -> EmpireOrders {
        orders.detonate_minefields = worth.keys().copied().collect();
        // The same as the house Expert's.
        let attention = Attention {
            busy: 90,
            quiet: 15,
            expansion: 40,
        };
        sim_ai::rhythm::pace(&turn.view, attention, orders, worth)
    }
}

pub use sim_ai;
pub use sim_core;
pub use sim_core::state::AiDifficulty;

/// Hard protocol limit on `bot_state`, in bytes. Going over it is a fault.
pub const MAX_STATE_BYTES: usize = 65_536;

/// The parts of `BotTurnRequest` a bot plans from.
#[derive(Debug, Clone)]
pub struct Turn {
    /// Years since the start of the game (0 on the first turn).
    pub turn_index: u32,
    pub view: PlayerView,
}

/// A bot: this turn plus last turn's saved state in, orders plus the next saved state out.
pub type PlanFn = fn(&Turn, Option<&str>) -> (EmpireOrders, Option<String>);

// Spelled out rather than `#[serde(flatten)] turn: Turn`: flatten cannot read maps with number keys.
#[derive(Deserialize)]
struct Request {
    turn_index: u32,
    view: PlayerView,
    #[serde(default)]
    bot_state: Option<String>,
}

fn respond(plan: PlanFn, line: &str) -> Response {
    let req: Request = serde_json::from_str(line).expect("valid BotTurnRequest");
    let turn = Turn {
        turn_index: req.turn_index,
        view: req.view,
    };
    let (orders, bot_state) = plan(&turn, req.bot_state.as_deref());
    Response { orders, bot_state }
}

#[derive(Serialize)]
struct Response {
    orders: EmpireOrders,
    bot_state: Option<String>,
}

/// Runs a bot over stdin/stdout. Works for WASM uploads and for `sim_cli arena-local`.
pub fn run(plan: PlanFn) {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.expect("read turn");
        if line.trim().is_empty() {
            continue;
        }
        serde_json::to_writer(&mut out, &respond(plan, &line)).expect("write response");
        out.write_all(b"\n").expect("write newline");
        out.flush().expect("flush");
    }
}

/// Reads saved memory. Missing or unreadable state gives a fresh default, never an error.
pub fn load<M: DeserializeOwned + Default>(state: Option<&str>) -> M {
    state
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}

/// Saves memory, or drops it when it would break the size limit. Trim before it gets that far.
pub fn save<M: Serialize>(memory: &M) -> Option<String> {
    serde_json::to_string(memory)
        .ok()
        .filter(|s| s.len() <= MAX_STATE_BYTES)
}

/// Random generator that is fixed by the year and seat, so games replay exactly.
pub fn turn_rng(turn: &Turn) -> ChaCha8Rng {
    ChaCha8Rng::seed_from_u64((u64::from(turn.turn_index) << 8) | u64::from(turn.view.empire.id))
}

/// A house AI's profile for this bot's race. Adjust it and pass it to [`orders_with_profile`].
pub fn house_profile(turn: &Turn, level: AiDifficulty) -> AiProfile {
    profile_for(AiArchetype::Standard(level), turn.view.empire.race.prt)
}

/// Expert's profile without its yearly limit on actions: a bot adds its own orders first, then calls
/// [`rhythm::pace`] on all of them.
pub fn expert_profile(turn: &Turn) -> AiProfile {
    AiProfile {
        attention: None,
        // Bots that want these have their own.
        frontier_forts: false,
        gate_routes: false,
        lean_battleships: false,
        barges: false,
        ..house_profile(turn, AiDifficulty::Expert)
    }
}

pub fn orders_with_profile(turn: &Turn, profile: &AiProfile) -> EmpireOrders {
    plan_turn_with_profile(&turn.view, profile, &mut turn_rng(turn))
}

/// Exactly what a house AI does this turn.
pub fn house_orders(turn: &Turn, level: AiDifficulty) -> EmpireOrders {
    orders_with_profile(turn, &house_profile(turn, level))
}

/// What Expert would do this turn with no limit on actions. See [`expert_profile`].
pub fn expert_orders(turn: &Turn) -> EmpireOrders {
    orders_with_profile(turn, &expert_profile(turn))
}

/// Plain Expert as a bot: the baseline every bot has to beat.
pub fn plan_expert(turn: &Turn, _state: Option<&str>) -> (EmpireOrders, Option<String>) {
    (house_orders(turn, AiDifficulty::Expert), None)
}

/// A tunable number. Native lab runs can override it with `KNOB_<name>=<value>` without a rebuild.
/// WASM bots always get `default`, because the sandbox has no environment variables. Once a value is
/// settled, make it the default, or a plain constant.
pub fn knob(name: &str, default: f64) -> f64 {
    if cfg!(target_arch = "wasm32") {
        return default;
    }
    std::env::var(format!("KNOB_{name}"))
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// An enemy fleet as last seen. Drop `Sightings` into a bot's memory to remember fleets that have
/// left scanner range.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sighting {
    pub year: u32,
    pub owner: EmpireId,
    pub x: f32,
    pub y: f32,
    pub warp: u8,
    pub heading: (f32, f32),
    pub ships: u32,
    pub mass: u32,
    /// Enemy design id and ship count. Look the design up in `empire.seen_designs`.
    pub designs: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sightings(pub BTreeMap<FleetId, Sighting>);

impl Sightings {
    /// Records every hostile fleet in view and forgets any not seen for `keep_years`.
    pub fn update(&mut self, view: &PlayerView, keep_years: u32) {
        for f in view
            .scanned_fleets
            .iter()
            .filter(|f| is_enemy(view, f.owner))
        {
            self.0.insert(f.id, sighting(view.year, f));
        }
        self.0
            .retain(|_, s| view.year.saturating_sub(s.year) <= keep_years);
    }
}

fn sighting(year: u32, f: &ScannedFleet) -> Sighting {
    Sighting {
        year,
        owner: f.owner,
        x: f.x,
        y: f.y,
        warp: f.warp,
        heading: (f.heading_dx, f.heading_dy),
        ships: f.total_ships,
        mass: f.estimated_mass,
        designs: f.ships_by_design.iter().map(|(d, n)| (d.id, *n)).collect(),
    }
}

pub fn is_enemy(view: &PlayerView, owner: EmpireId) -> bool {
    let me = view.empire.id;
    owner != me
        && (!view.teams.contains_key(&owner) || view.teams.get(&owner) != view.teams.get(&me))
}

#[cfg(test)]
fn test_view() -> PlayerView {
    let raw = include_str!("../../../docs/examples/bot_turn_request.json");
    let mut request: serde_json::Value = serde_json::from_str(raw).unwrap();
    serde_json::from_str(&request["view"].take().to_string()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lab never goes through JSON, so this covers the format the arena really sends.
    #[test]
    fn reads_a_real_arena_request() {
        let raw = include_str!("../../../docs/examples/bot_turn_request.json");
        let mut req: serde_json::Value = serde_json::from_str(raw).unwrap();
        req["bot_state"] = "remembered".into();
        let echo: PlanFn = |t, s| (expert_orders(t), s.map(str::to_string));
        assert_eq!(
            respond(echo, &req.to_string()).bot_state.as_deref(),
            Some("remembered")
        );
    }
}
