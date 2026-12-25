//! Shared match spawning, house-AI stepping, and chunking helpers used by `server`, `sim_cli`, and `arena_worker`.

use crate::chunks::ArenaTurnRecord;
use crate::gauntlet::parse_stock_prt;
use crate::protocol::TURN_CHUNK_SIZE;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use sim_ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_core::galaxy::{generate_galaxy_with_custom_races, UniverseSize};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::race_preset;
use sim_core::state::{
    AiCheeseStrategy, AiDifficulty, EmpireId, EmpireOrders, Prt, UniverseState,
};
use sim_core::visibility::build_player_view;
use std::collections::BTreeMap;

pub fn parse_difficulty(s: &str) -> AiDifficulty {
    match s.trim().to_ascii_lowercase().as_str() {
        "passive" => AiDifficulty::Passive,
        "easy" => AiDifficulty::Easy,
        "hard" => AiDifficulty::Hard,
        "expert" => AiDifficulty::Expert,
        _ => AiDifficulty::Standard,
    }
}

pub fn parse_cheese(s: Option<&str>) -> Option<AiCheeseStrategy> {
    match s?.trim().to_ascii_lowercase().as_str() {
        "frigaterush" | "frigate_rush" => Some(AiCheeseStrategy::FrigateRush),
        "ecoturtle" | "eco_turtle" => Some(AiCheeseStrategy::EcoTurtle),
        "packetspam" | "packet_spam" => Some(AiCheeseStrategy::PacketSpam),
        "minewall" | "mine_wall" => Some(AiCheeseStrategy::MineWall),
        _ => None,
    }
}

pub fn parse_universe_size(s: &str) -> UniverseSize {
    match s.trim().to_ascii_lowercase().as_str() {
        "tiny" => UniverseSize::Tiny,
        "medium" => UniverseSize::Medium,
        "large" => UniverseSize::Large,
        "huge" => UniverseSize::Huge,
        _ => UniverseSize::Small,
    }
}

#[derive(Debug, Clone)]
pub struct SeatSpawnSpec<'a> {
    pub empire_id: EmpireId,
    pub name: &'a str,
    pub prt: Prt,
    pub difficulty: AiDifficulty,
    pub cheese: Option<AiCheeseStrategy>,
}

pub fn spawn_arena_universe(
    seed: u64,
    num_planets: usize,
    map_size_str: &str,
    seat_a: SeatSpawnSpec<'_>,
    seat_b: SeatSpawnSpec<'_>,
) -> UniverseState {
    let map_size = parse_universe_size(map_size_str);
    let (w, h) = map_size.dimensions();
    let mut races = BTreeMap::new();
    races.insert(seat_a.empire_id, race_preset(seat_a.prt));
    races.insert(seat_b.empire_id, race_preset(seat_b.prt));

    let mut names = BTreeMap::new();
    names.insert(seat_a.empire_id, seat_a.name.to_string());
    names.insert(seat_b.empire_id, seat_b.name.to_string());

    let mut u = generate_galaxy_with_custom_races(
        seed,
        num_planets,
        2,
        w,
        h,
        &races,
        &names,
        PlanetNameTheme::Astronomical,
    );
    if let Some(ea) = u.empires.get_mut(&seat_a.empire_id) {
        ea.ai_difficulty = seat_a.difficulty;
        ea.ai_cheese = seat_a.cheese;
    }
    if let Some(eb) = u.empires.get_mut(&seat_b.empire_id) {
        eb.ai_difficulty = seat_b.difficulty;
        eb.ai_cheese = seat_b.cheese;
    }
    u
}

pub fn compute_house_ai_orders(
    u: &UniverseState,
    seed: u64,
    opp_eid: EmpireId,
    opp_prt_str: &str,
    opp_difficulty: Option<&str>,
    opp_cheese: Option<&str>,
) -> Result<EmpireOrders, String> {
    let opp_prt = parse_stock_prt(opp_prt_str)
        .ok_or_else(|| format!("Corrupt Arena opp_prt '{}'", opp_prt_str))?;
    let diff = parse_difficulty(opp_difficulty.unwrap_or("Standard"));
    let cheese = parse_cheese(opp_cheese);
    let Some(opp_view) = build_player_view(u, opp_eid) else {
        return Ok(EmpireOrders::default());
    };
    let arch = match cheese {
        Some(AiCheeseStrategy::FrigateRush) => AiArchetype::FrigateRushCheese,
        Some(AiCheeseStrategy::EcoTurtle) => AiArchetype::PureEcoTurtle,
        Some(AiCheeseStrategy::PacketSpam) => AiArchetype::PacketSpamCheese,
        Some(AiCheeseStrategy::MineWall) => AiArchetype::MineWallCheese,
        None => AiArchetype::Standard(diff),
    };
    let profile = profile_for(arch, opp_prt);
    let ai_seed = seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((u.year as u64) << 12)
        ^ (opp_eid as u64);
    let mut rng = ChaCha8Rng::seed_from_u64(ai_seed);
    Ok(plan_turn_with_profile(&opp_view, &profile, &mut rng))
}

pub fn count_empire_planets(u: &UniverseState, eid: EmpireId) -> u32 {
    u.planets.iter().filter(|p| p.owner == Some(eid)).count() as u32
}

pub fn collect_full_chunks(
    pending: &[ArenaTurnRecord],
    force_flush: bool,
) -> (Vec<Vec<ArenaTurnRecord>>, usize) {
    let mut slices = Vec::new();
    let mut consumed = 0usize;
    while pending.len().saturating_sub(consumed) >= TURN_CHUNK_SIZE
        || (force_flush && consumed < pending.len())
    {
        let take = pending.len().saturating_sub(consumed).min(TURN_CHUNK_SIZE);
        slices.push(pending[consumed..consumed + take].to_vec());
        consumed += take;
    }
    (slices, consumed)
}
