//! Shared protocol, gauntlet rules, scoring, Glicko-2, crypto, match engine, and bounded Zstd storage for the Gaseous Orbs! AI Arena.

pub mod chunks;
pub mod crypto;
pub mod engine;
pub mod gauntlet;
pub mod protocol;
pub mod scoring;

pub use chunks::{
    compress_bytes_zstd, compress_turn_chunk, compress_universe, decompress_bytes_zstd_bounded,
    decompress_turn_chunk, decompress_universe, summarize_arena_replays, ArenaBattleSiteSummary,
    ArenaScorePoint, ArenaTurnBattleSummary, ArenaTurnRecord, CHUNK_ZSTD_LEVEL,
    MAX_ARENA_BATTLE_SUMMARIES_PER_TURN, MAX_TURN_CHUNK_UNCOMPRESSED_BYTES,
    MAX_UNIVERSE_UNCOMPRESSED_BYTES, MAX_WASM_ARTIFACT_BYTES, MAX_ZSTD_WINDOW_LOG,
    ZSTD_FRAME_MAGIC,
};
pub use crypto::{constant_time_eq, hex_encode, hmac_sha256, sha256, sha256_hex};
pub use engine::{
    collect_full_chunks, compute_house_ai_orders, count_empire_planets, parse_cheese,
    parse_difficulty, parse_universe_size, spawn_arena_universe, SeatSpawnSpec,
};
pub use gauntlet::{
    anchor_rating_for_game, calibration_pair_specs, evaluate_tier_change, house_anchor_by_name,
    parse_stock_prt, prt_code, tier_pair_specs, GauntletPairSpec, GauntletTier, HouseAnchorSpec,
    DEMOTION_THRESHOLD, HOUSE_ANCHORS, PROMOTION_THRESHOLD,
};
pub use protocol::{
    validate_bot_state, validate_orders_strings, validate_single_line_str, BotCategory,
    BotFaultCode, BotTurnRequest, BotTurnResponse, ClaimJobResponse, FailJobRequest, FaultEvent,
    GameResultSummary, HeartbeatResponse, HumanTurnJobPayload, HumanTurnSeatRequest,
    HumanTurnSeatResult, RejectCode, RunSeriesJobPayload, SubmitGameResultRequest,
    SubmitHumanTurnRequest, SubmitValidationRequest, ValidateBotJobPayload, ValidationReport,
    WorkerEmpireMap, WorkerFailCode, WorkerGameSpec, WorkerLimits, WorkerSeatSpec,
    ARENA_PROTOCOL_VERSION, DEFAULT_COMPILE_TIMEOUT_SECS, DEFAULT_MAX_ARENA_TURNS,
    DEFAULT_SERIES_COMPILE_TIMEOUT_SECS, DEFAULT_TIME_BUDGET_MS, MAX_BOT_STATE_BYTES,
    MAX_ORDER_NAME_CHARS, TURN_CHUNK_SIZE, WASM_MAGIC_V1,
};
pub use scoring::{
    evaluate_arena_game_over, mirrored_pair_score, normalized_margin, resource_dominance_winner,
    summarize_series_games, Glicko2Rating, SeriesScoreSummary, EARLY_VICTORY_CONSECUTIVE_TURNS,
    EARLY_VICTORY_RES_RATIO,
};

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::galaxy::generate_galaxy;

    fn mk_game(
        idx: usize,
        pair: usize,
        bot_eid: u32,
        winner: Option<u32>,
        bs: u64,
        os: u64,
    ) -> GameResultSummary {
        GameResultSummary {
            game_index: idx,
            pair_index: pair,
            bot_empire_id: bot_eid,
            opp_prt: "Joat".to_string(),
            opp_label: "Hard (Joat)".to_string(),
            map_size: "small".to_string(),
            winner_empire: winner,
            bot_score: bs,
            opp_score: os,
            final_year: 2500,
            bot_planets: 10,
            opp_planets: 8,
            fault_count: 0,
            forfeited: false,
        }
    }

    #[test]
    fn mirrored_pair_and_partial_series_scoring() {
        let g1 = mk_game(0, 0, 1, Some(1), 500, 100);
        let g2 = mk_game(1, 0, 2, Some(2), 400, 200);
        assert_eq!(mirrored_pair_score(&g1, &g2), 1.0);

        let l1 = mk_game(0, 0, 1, Some(2), 100, 500);
        let l2 = mk_game(1, 0, 2, Some(1), 200, 400);
        assert_eq!(mirrored_pair_score(&l1, &l2), 0.0);

        // 1-1 split with dominant combined score margin => 0.75
        let w_big = mk_game(0, 0, 1, Some(1), 900, 100);
        let l_close = mk_game(1, 0, 2, Some(1), 450, 500);
        assert_eq!(mirrored_pair_score(&w_big, &l_close), 0.75);
        assert_eq!(mirrored_pair_score(&l_close, &w_big), 0.75);

        // Forfeited game in a 1-1 split suppresses the 0.75/0.25 margin bonus => 0.50
        let mut l_forfeit = l_close.clone();
        l_forfeit.forfeited = true;
        assert_eq!(mirrored_pair_score(&w_big, &l_forfeit), 0.50);
        assert_eq!(mirrored_pair_score(&l_forfeit, &w_big), 0.50);

        // 1-1 split with tight combined score margin => 0.50
        let w_tight = mk_game(0, 0, 1, Some(1), 500, 480);
        let l_tight = mk_game(1, 0, 2, Some(1), 480, 500);
        assert_eq!(mirrored_pair_score(&w_tight, &l_tight), 0.50);

        // Partial series with 1 completed pair (1.0) + 1 trailing loss on pair 1 (0.0 weight 0.5) => 1.0 / 1.5
        let l1_p1 = mk_game(2, 1, 1, Some(2), 100, 500);
        let summary = summarize_series_games(&[g1, g2, l1_p1]);
        assert_eq!(summary.games_completed, 3);
        assert_eq!(summary.bot_wins, 2);
        assert_eq!(summary.bot_losses, 1);
        assert!((summary.score_a - (1.0 / 1.5)).abs() < 1e-9);
    }

    #[test]
    fn resource_dominance_requires_10x_for_10_consecutive_turns() {
        use sim_core::state::EmpireTurnStats;
        let mk_pt = |year: u32, r1: u32, r2: u32| ArenaScorePoint {
            year,
            stats: vec![
                EmpireTurnStats {
                    empire_id: 1,
                    annual_resources: r1,
                    ..Default::default()
                },
                EmpireTurnStats {
                    empire_id: 2,
                    annual_resources: r2,
                    ..Default::default()
                },
            ],
        };

        // 9 consecutive turns at 10x is NOT enough
        let nine: Vec<_> = (0..9).map(|i| mk_pt(2450 + i, 1000, 100)).collect();
        assert_eq!(resource_dominance_winner(&nine), None);

        // 10 consecutive turns at exact 10x triggers Empire 1 victory
        let mut ten = nine;
        ten.push(mk_pt(2459, 1000, 100));
        assert_eq!(resource_dominance_winner(&ten), Some(1));

        // 9.99x breaks the streak
        let mut broken = ten.clone();
        broken[5] = mk_pt(2455, 999, 100);
        assert_eq!(resource_dominance_winner(&broken), None);

        // Non-consecutive years do not trigger
        let mut gapped = ten.clone();
        gapped[9] = mk_pt(2461, 1000, 100);
        assert_eq!(resource_dominance_winner(&gapped), None);

        // 0 vs 0 does not trigger
        let zeros: Vec<_> = (0..10).map(|i| mk_pt(2450 + i, 0, 0)).collect();
        assert_eq!(resource_dominance_winner(&zeros), None);

        // Empire 2 dominance works symmetrically (including opponent at 0 res)
        let e2_dom: Vec<_> = (0..10).map(|i| mk_pt(2450 + i, 0, 500)).collect();
        assert_eq!(resource_dominance_winner(&e2_dom), Some(2));
    }

    #[test]
    fn tier_promotion_and_demotion_rules() {
        assert_eq!(
            evaluate_tier_change(GauntletTier::Silver, 0.65),
            (GauntletTier::Gold, Some(GauntletTier::Gold), None)
        );
        assert_eq!(
            evaluate_tier_change(GauntletTier::Silver, 0.30),
            (GauntletTier::Bronze, None, Some(GauntletTier::Bronze))
        );
        assert_eq!(
            evaluate_tier_change(GauntletTier::Silver, 0.50),
            (GauntletTier::Silver, None, None)
        );
        assert_eq!(
            evaluate_tier_change(GauntletTier::Platinum, 1.0),
            (GauntletTier::Platinum, None, None)
        );
        assert_eq!(
            evaluate_tier_change(GauntletTier::Bronze, 0.0),
            (GauntletTier::Bronze, None, None)
        );
        assert_eq!(tier_pair_specs(GauntletTier::Bronze).len(), 4);
        assert_eq!(tier_pair_specs(GauntletTier::Silver).len(), 5);
        assert_eq!(tier_pair_specs(GauntletTier::Gold).len(), 6);
        assert_eq!(tier_pair_specs(GauntletTier::Platinum).len(), 8);
        assert_eq!(calibration_pair_specs().len(), 3);
        assert_eq!(HOUSE_ANCHORS.len(), 7);
    }

    #[test]
    fn glicko2_moves_in_expected_direction() {
        let mut a = Glicko2Rating::default_new();
        let opp = Glicko2Rating {
            rating: 1500.0,
            rd: 80.0,
            vol: 0.06,
        };
        a.update(&[(opp, 1.0), (opp, 1.0), (opp, 1.0)]);
        assert!(
            a.rating > 1650.0,
            "winning 3-0 should raise rating, got {}",
            a.rating
        );
        assert!(a.rd < 350.0, "playing should shrink rd, got {}", a.rd);
    }

    #[test]
    fn bot_state_size_cap_and_order_string_validation() {
        assert!(validate_bot_state(&None).is_ok());
        assert!(validate_bot_state(&Some("a".repeat(MAX_BOT_STATE_BYTES))).is_ok());
        assert!(validate_bot_state(&Some("a".repeat(MAX_BOT_STATE_BYTES + 1))).is_err());

        let mut orders = sim_core::state::EmpireOrders::default();
        orders.fleet_renames.insert(1, "Swift".to_string());
        assert!(validate_orders_strings(&orders).is_ok());
        orders.fleet_renames.insert(1, "Bad\nName".to_string());
        assert!(validate_orders_strings(&orders).is_err());
        orders
            .fleet_renames
            .insert(1, "x".repeat(MAX_ORDER_NAME_CHARS + 1));
        assert!(validate_orders_strings(&orders).is_err());
    }

    #[test]
    fn turn_chunk_zstd_roundtrip_and_compression() {
        let u = generate_galaxy(42, 24, 2);
        let recs: Vec<ArenaTurnRecord> = (0..10)
            .map(|i| ArenaTurnRecord {
                year: 2400 + i,
                universe: u.clone(),
                replays: vec![],
            })
            .collect();
        let raw_len = serde_json::to_vec(&recs).unwrap().len();
        let zst = compress_turn_chunk(&recs).unwrap();
        assert!(
            zst.len() * 5 < raw_len,
            "expected >5x zstd compression: {} vs {}",
            zst.len(),
            raw_len
        );
        let decoded = decompress_turn_chunk(&zst).unwrap();
        assert_eq!(decoded.len(), 10);
        assert_eq!(decoded[0].year, 2400);
        assert_eq!(decoded[9].year, 2409);
    }

    #[test]
    fn zstd_bounded_decoder_rejects_decompression_bomb() {
        let payload = vec![0u8; 64 * 1024];
        let compressed = compress_bytes_zstd(&payload).unwrap();
        assert!(compressed.len() < 1024, "zeros should compress tightly");
        let err = decompress_bytes_zstd_bounded(&compressed, 16 * 1024).unwrap_err();
        assert!(err.contains("exceeds maximum allowed size"), "got: {}", err);
        assert_eq!(
            decompress_bytes_zstd_bounded(&compressed, 64 * 1024)
                .unwrap()
                .len(),
            64 * 1024
        );
    }

    #[test]
    fn wire_request_json_never_contains_seed() {
        let u = generate_galaxy(77, 16, 2);
        let view = sim_core::visibility::build_player_view(&u, 1).unwrap();
        let req = BotTurnRequest {
            protocol_version: ARENA_PROTOCOL_VERSION,
            match_id: "arn_1_0".to_string(),
            game_index: 0,
            total_games: 10,
            turn_index: 0,
            year: 2400,
            time_budget_ms: DEFAULT_TIME_BUDGET_MS,
            fuel_budget: None,
            bot_state: None,
            view,
        };
        let val = serde_json::to_value(&req).unwrap();
        assert!(val.get("seed").is_none());
        assert!(val.get("universe_seed").is_none());
        assert!(val.get("bot_rng_seed").is_none());
        assert!(val.get("fuel_budget").is_none());
    }
}
