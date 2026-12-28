//! Deterministic pure-Rust simulation core for Gaseous Orbs! (Chunk 1).

pub mod ai_legacy;
pub mod combat;
mod fair_start;
pub mod galaxy;
pub mod planet_names;
pub mod rules;
pub mod scenarios;
pub mod spatial;
pub mod state;
pub mod turn;
pub mod turn_log;
pub mod visibility;

/// Public entry point to the frozen legacy AI baseline (used by `sim_ai` benchmarks).
pub fn plan_turn_legacy(
    view: &state::PlayerView,
    rng: &mut rand_chacha::ChaCha8Rng,
) -> state::EmpireOrders {
    ai_legacy::plan_turn_legacy(view, rng)
}
