use serde::{Deserialize, Serialize};
use sim_core::rules::design_combat_tonnage_kt;
use sim_core::state::{BattleEvent, BattleReplay, EmpireId, EmpireTurnStats, UniverseState};
use std::collections::BTreeMap;
use std::io::Read;

pub const CHUNK_ZSTD_LEVEL: i32 = 3;
pub const ZSTD_FRAME_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
pub const MAX_ZSTD_WINDOW_LOG: u32 = 22;
pub const MAX_TURN_CHUNK_UNCOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_UNIVERSE_UNCOMPRESSED_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_WASM_ARTIFACT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ARENA_BATTLE_SUMMARIES_PER_TURN: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaTurnRecord {
    pub year: u32,
    pub universe: UniverseState,
    pub replays: Vec<BattleReplay>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaScorePoint {
    pub year: u32,
    pub stats: Vec<EmpireTurnStats>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArenaBattleSiteSummary {
    pub replay_index: usize,
    pub location_label: String,
    pub winner_empire: Option<EmpireId>,
    pub emp1_initial_ships: u32,
    pub emp2_initial_ships: u32,
    pub emp1_ships_lost: u32,
    pub emp2_ships_lost: u32,
    pub emp1_kt_lost: u32,
    pub emp2_kt_lost: u32,
    #[serde(default)]
    pub emp1_starbase_lost: bool,
    #[serde(default)]
    pub emp2_starbase_lost: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArenaTurnBattleSummary {
    pub year: u32,
    pub battles: Vec<ArenaBattleSiteSummary>,
}

pub fn summarize_arena_replays(replays: &[BattleReplay]) -> Vec<ArenaBattleSiteSummary> {
    let mut out = Vec::with_capacity(replays.len());
    for (idx, replay) in replays.iter().enumerate() {
        // stack_id -> (empire_id, initial_count, remaining_count, unit_kt, is_starbase)
        let mut stacks: BTreeMap<u32, (EmpireId, u32, u32, u32, bool)> = BTreeMap::new();
        for st in &replay.initial_stacks {
            let (unit_kt, is_sb) = design_combat_tonnage_kt(&st.design);
            stacks.insert(
                st.stack_id,
                (st.empire_id, st.count, st.count, unit_kt, is_sb),
            );
        }
        for ev in &replay.events {
            match ev {
                BattleEvent::FireBeam { target, kills, .. }
                | BattleEvent::FireTorpedo { target, kills, .. } => {
                    if let Some(entry) = stacks.get_mut(target) {
                        entry.2 = entry.2.saturating_sub(*kills);
                    }
                }
                _ => {}
            }
        }

        let mut emp1_initial_ships = 0u32;
        let mut emp2_initial_ships = 0u32;
        let mut emp1_ships_lost = 0u32;
        let mut emp2_ships_lost = 0u32;
        let mut emp1_kt_lost = 0u32;
        let mut emp2_kt_lost = 0u32;
        let mut emp1_starbase_lost = false;
        let mut emp2_starbase_lost = false;

        for &(emp_id, init_cnt, rem_cnt, unit_kt, is_sb) in stacks.values() {
            let lost = init_cnt.saturating_sub(rem_cnt);
            let kt_lost = lost.saturating_mul(unit_kt);
            if emp_id == 1 {
                emp1_initial_ships = emp1_initial_ships.saturating_add(init_cnt);
                emp1_ships_lost = emp1_ships_lost.saturating_add(lost);
                emp1_kt_lost = emp1_kt_lost.saturating_add(kt_lost);
                if is_sb && lost > 0 {
                    emp1_starbase_lost = true;
                }
            } else if emp_id == 2 {
                emp2_initial_ships = emp2_initial_ships.saturating_add(init_cnt);
                emp2_ships_lost = emp2_ships_lost.saturating_add(lost);
                emp2_kt_lost = emp2_kt_lost.saturating_add(kt_lost);
                if is_sb && lost > 0 {
                    emp2_starbase_lost = true;
                }
            }
        }

        let location_label = replay.planet_name.clone().unwrap_or_else(|| {
            format!(
                "Deep Space ({:.0}, {:.0})",
                replay.location_x.round(),
                replay.location_y.round()
            )
        });

        out.push(ArenaBattleSiteSummary {
            replay_index: idx,
            location_label,
            winner_empire: replay.winner_empire,
            emp1_initial_ships,
            emp2_initial_ships,
            emp1_ships_lost,
            emp2_ships_lost,
            emp1_kt_lost,
            emp2_kt_lost,
            emp1_starbase_lost,
            emp2_starbase_lost,
        });
    }
    if out.len() > MAX_ARENA_BATTLE_SUMMARIES_PER_TURN {
        out.sort_by(|a, b| {
            let a_kt = a.emp1_kt_lost.saturating_add(a.emp2_kt_lost);
            let b_kt = b.emp1_kt_lost.saturating_add(b.emp2_kt_lost);
            let a_sb = a.emp1_starbase_lost || a.emp2_starbase_lost;
            let b_sb = b.emp1_starbase_lost || b.emp2_starbase_lost;
            let a_sh = a.emp1_initial_ships.saturating_add(a.emp2_initial_ships);
            let b_sh = b.emp1_initial_ships.saturating_add(b.emp2_initial_ships);
            b_kt.cmp(&a_kt)
                .then_with(|| b_sb.cmp(&a_sb))
                .then_with(|| b_sh.cmp(&a_sh))
                .then_with(|| a.replay_index.cmp(&b.replay_index))
        });
        out.truncate(MAX_ARENA_BATTLE_SUMMARIES_PER_TURN);
        out.sort_by_key(|s| s.replay_index);
    }
    out
}

pub fn compress_bytes_zstd(raw: &[u8]) -> Result<Vec<u8>, String> {
    zstd::bulk::compress(raw, CHUNK_ZSTD_LEVEL).map_err(|e| format!("zstd compress failed: {}", e))
}

/// Decompresses Zstd bytes with strict magic, window-log, and output-size bounds to prevent
/// decompression-bomb and window-allocation OOMs.
pub fn decompress_bytes_zstd_bounded(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    if compressed.len() < ZSTD_FRAME_MAGIC.len() || compressed[..4] != ZSTD_FRAME_MAGIC {
        return Err("zstd invalid magic header".to_string());
    }
    let mut decoder =
        zstd::stream::read::Decoder::new(compressed).map_err(|e| format!("zstd init: {}", e))?;
    decoder
        .window_log_max(MAX_ZSTD_WINDOW_LOG)
        .map_err(|e| format!("zstd window_log_max: {}", e))?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut out = Vec::new();
    decoder
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|e| format!("zstd decompress failed: {}", e))?;
    if out.len() > max_bytes {
        return Err(format!(
            "zstd output exceeds maximum allowed size ({} bytes)",
            max_bytes
        ));
    }
    Ok(out)
}

pub fn compress_turn_chunk(records: &[ArenaTurnRecord]) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(records).map_err(|e| format!("serialize chunk failed: {}", e))?;
    compress_bytes_zstd(&raw)
}

pub fn decompress_turn_chunk(data_zst: &[u8]) -> Result<Vec<ArenaTurnRecord>, String> {
    let raw = decompress_bytes_zstd_bounded(data_zst, MAX_TURN_CHUNK_UNCOMPRESSED_BYTES)?;
    serde_json::from_slice(&raw).map_err(|e| format!("deserialize chunk failed: {}", e))
}

pub fn compress_universe(u: &UniverseState) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(u).map_err(|e| format!("serialize universe failed: {}", e))?;
    compress_bytes_zstd(&raw)
}

pub fn decompress_universe(data_zst: &[u8]) -> Result<UniverseState, String> {
    let raw = decompress_bytes_zstd_bounded(data_zst, MAX_UNIVERSE_UNCOMPRESSED_BYTES)?;
    serde_json::from_slice(&raw).map_err(|e| format!("deserialize universe failed: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::state::{
        ComponentId, HullId, Minerals, ShipDesign, SlotAssignment, StackSnapshot,
    };
    use std::io::Write;

    #[test]
    fn decompress_rejects_invalid_magic_and_oversized_window_log() {
        let err_magic = decompress_bytes_zstd_bounded(b"not-zstd", 1024).unwrap_err();
        assert!(err_magic.contains("magic"), "got: {}", err_magic);

        let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 1).expect("encoder");
        enc.window_log(27).expect("window_log");
        enc.write_all(b"tiny payload").expect("write");
        let bomb_frame = enc.finish().expect("finish");
        let err_win = decompress_bytes_zstd_bounded(&bomb_frame, 1024).unwrap_err();
        assert!(
            err_win.to_ascii_lowercase().contains("window")
                || err_win.to_ascii_lowercase().contains("frame"),
            "got: {}",
            err_win
        );

        let valid = compress_bytes_zstd(b"hello arena").expect("compress");
        assert_eq!(
            decompress_bytes_zstd_bounded(&valid, 1024).expect("decompress"),
            b"hello arena"
        );
    }

    #[test]
    fn summarize_arena_replays_counts_both_empires_and_starbases() {
        let scout = ShipDesign {
            id: 1,
            name: "Scout".to_string(),
            hull: HullId::Scout,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::Laser,
                count: 1,
            }],
        };
        let sb = ShipDesign {
            id: 2,
            name: "Orbital Starbase".to_string(),
            hull: HullId::OrbitalStarbase,
            slots: vec![],
        };
        let (scout_kt, scout_is_sb) = design_combat_tonnage_kt(&scout);
        let (sb_kt, sb_is_sb) = design_combat_tonnage_kt(&sb);
        assert!(!scout_is_sb);
        assert!(sb_is_sb);

        let replays = vec![BattleReplay {
            year: 2405,
            planet_name: Some("Alpha".to_string()),
            location_x: 10.0,
            location_y: 20.0,
            participants: vec![1, 2],
            initial_stacks: vec![
                StackSnapshot {
                    stack_id: 1,
                    empire_id: 1,
                    design: scout.clone(),
                    count: 5,
                    start_x: 1,
                    start_y: 5,
                    max_shields: 0,
                    max_armor: 100,
                    battle_speed: 1.0,
                    shields_per_ship: 0,
                    has_shield_regen: false,
                },
                StackSnapshot {
                    stack_id: 2,
                    empire_id: 2,
                    design: scout.clone(),
                    count: 4,
                    start_x: 8,
                    start_y: 5,
                    max_shields: 0,
                    max_armor: 100,
                    battle_speed: 1.0,
                    shields_per_ship: 0,
                    has_shield_regen: false,
                },
                StackSnapshot {
                    stack_id: 3,
                    empire_id: 2,
                    design: sb.clone(),
                    count: 1,
                    start_x: 9,
                    start_y: 5,
                    max_shields: 0,
                    max_armor: 500,
                    battle_speed: 0.0,
                    shields_per_ship: 0,
                    has_shield_regen: false,
                },
            ],
            events: vec![
                BattleEvent::FireBeam {
                    attacker: 1,
                    target: 2,
                    weapon_name: "Laser".to_string(),
                    shield_dmg: 0,
                    armor_dmg: 100,
                    kills: 3,
                },
                BattleEvent::FireTorpedo {
                    attacker: 1,
                    target: 3,
                    weapon_name: "Torp".to_string(),
                    shots: 1,
                    hits: 1,
                    shield_dmg: 0,
                    armor_dmg: 500,
                    kills: 1,
                },
                BattleEvent::FireBeam {
                    attacker: 2,
                    target: 1,
                    weapon_name: "Laser".to_string(),
                    shield_dmg: 0,
                    armor_dmg: 50,
                    kills: 2,
                },
            ],
            winner_empire: Some(1),
            salvage: Minerals::default(),
        }];

        let summary = summarize_arena_replays(&replays);
        assert_eq!(summary.len(), 1);
        let s = &summary[0];
        assert_eq!(s.replay_index, 0);
        assert_eq!(s.location_label, "Alpha");
        assert_eq!(s.winner_empire, Some(1));
        assert_eq!(s.emp1_initial_ships, 5);
        assert_eq!(s.emp2_initial_ships, 5);
        assert_eq!(s.emp1_ships_lost, 2);
        assert_eq!(s.emp2_ships_lost, 4);
        assert_eq!(s.emp1_kt_lost, 2 * scout_kt);
        assert_eq!(s.emp2_kt_lost, 3 * scout_kt + sb_kt);
        assert!(!s.emp1_starbase_lost);
        assert!(s.emp2_starbase_lost);
    }

    #[test]
    fn summarize_arena_replays_caps_at_64_keeping_largest_battles() {
        let scout = ShipDesign {
            id: 1,
            name: "Scout".to_string(),
            hull: HullId::Scout,
            slots: vec![],
        };
        let (scout_kt, _) = design_combat_tonnage_kt(&scout);
        let replays: Vec<BattleReplay> = (0..70u32)
            .map(|i| {
                // Make replay 69 the single biggest battle so it must survive truncation.
                let kills = if i == 69 { 10 } else { 1 };
                BattleReplay {
                    year: 2410,
                    planet_name: Some(format!("P{}", i)),
                    location_x: i as f32,
                    location_y: 0.0,
                    participants: vec![1, 2],
                    initial_stacks: vec![StackSnapshot {
                        stack_id: 1,
                        empire_id: 2,
                        design: scout.clone(),
                        count: 10,
                        start_x: 1,
                        start_y: 1,
                        max_shields: 0,
                        max_armor: 100,
                        battle_speed: 1.0,
                        shields_per_ship: 0,
                        has_shield_regen: false,
                    }],
                    events: vec![BattleEvent::FireBeam {
                        attacker: 9,
                        target: 1,
                        weapon_name: "Laser".to_string(),
                        shield_dmg: 0,
                        armor_dmg: 100,
                        kills,
                    }],
                    winner_empire: Some(1),
                    salvage: Minerals::default(),
                }
            })
            .collect();
        let summaries = summarize_arena_replays(&replays);
        assert_eq!(summaries.len(), MAX_ARENA_BATTLE_SUMMARIES_PER_TURN);
        let biggest = summaries.iter().find(|s| s.replay_index == 69).expect("largest battle kept");
        assert_eq!(biggest.emp2_kt_lost, 10 * scout_kt);
    }
}
