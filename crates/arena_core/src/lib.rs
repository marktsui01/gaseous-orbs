//! Shared protocol, gauntlet rules, scoring, Glicko-2, and Zstd turn-chunk storage for the Gaseous Orbs! AI Arena.

pub mod chunks;
pub mod gauntlet;
pub mod protocol;
pub mod scoring;

pub use chunks::{
    compress_bytes_zstd, compress_turn_chunk, compress_universe, decompress_bytes_zstd,
    decompress_turn_chunk, decompress_universe, ArenaScorePoint, ArenaTurnRecord, CHUNK_ZSTD_LEVEL,
};
pub use gauntlet::{
    evaluate_tier_change, parse_stock_prt, prt_code, tier_pair_specs, GauntletPairSpec,
    GauntletTier, DEMOTION_THRESHOLD, PROMOTION_THRESHOLD,
};
pub use protocol::{
    validate_bot_state, BotCategory, BotTurnRequest, BotTurnResponse, GameResultSummary,
    ARENA_PROTOCOL_VERSION, DEFAULT_MAX_ARENA_TURNS, DEFAULT_TIME_BUDGET_MS, MAX_BOT_STATE_BYTES,
    TURN_CHUNK_SIZE,
};
pub use scoring::{
    evaluate_arena_game_over, mirrored_pair_score, normalized_margin, summarize_series_games,
    Glicko2Rating, SeriesScoreSummary,
};

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::galaxy::generate_galaxy;

    fn mk_game(idx: usize, pair: usize, bot_eid: u32, winner: Option<u32>, bs: u64, os: u64) -> GameResultSummary {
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
        assert!(a.rating > 1650.0, "winning 3-0 should raise rating, got {}", a.rating);
        assert!(a.rd < 350.0, "playing should shrink rd, got {}", a.rd);
    }

    #[test]
    fn bot_state_size_cap_enforced() {
        assert!(validate_bot_state(&None).is_ok());
        assert!(validate_bot_state(&Some("a".repeat(MAX_BOT_STATE_BYTES))).is_ok());
        assert!(validate_bot_state(&Some("a".repeat(MAX_BOT_STATE_BYTES + 1))).is_err());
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
        assert!(zst.len() * 5 < raw_len, "expected >5x zstd compression: {} vs {}", zst.len(), raw_len);
        let decoded = decompress_turn_chunk(&zst).unwrap();
        assert_eq!(decoded.len(), 10);
        assert_eq!(decoded[0].year, 2400);
        assert_eq!(decoded[9].year, 2409);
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
            bot_state: None,
            view,
        };
        let val = serde_json::to_value(&req).unwrap();
        assert!(val.get("seed").is_none());
        assert!(val.get("universe_seed").is_none());
        assert!(val.get("bot_rng_seed").is_none());
    }
}
