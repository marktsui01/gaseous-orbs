use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use server::{build_router_with_arena, ArenaDb, Db};
use std::sync::Arc;
use tower::ServiceExt;

fn test_app(replay_budget_bytes: u64, disable_rate_limit: bool) -> (axum::Router, Arc<ArenaDb>) {
    let db = Arc::new(Db::open(":memory:").expect("stars memory db"));
    let arena_db = Arc::new(ArenaDb::open_in_memory().expect("arena memory db"));
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_options(
        arena_db.clone(),
        replay_budget_bytes,
        disable_rate_limit,
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .merge(server::arena_api::arena_router())
        .with_state(state);
    (app, arena_db)
}

fn full_app() -> (axum::Router, Arc<ArenaDb>) {
    let db = Arc::new(Db::open(":memory:").expect("stars memory db"));
    let arena_db = Arc::new(ArenaDb::open_in_memory().expect("arena memory db"));
    let app = build_router_with_arena(db, arena_db.clone(), "../../web");
    (app, arena_db)
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = token {
        builder = builder.header("authorization", format!("Bearer {}", tok));
    }
    let req_body = if let Some(v) = body {
        builder = builder.header("content-type", "application/json");
        Body::from(v.to_string())
    } else {
        Body::empty()
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024).await.unwrap();
    let val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, val)
}

async fn register_user(app: &axum::Router, name: &str) -> String {
    let (st, v) = send_json(
        app,
        "POST",
        "/api/auth/register",
        None,
        Some(json!({ "username": name })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "register failed: {}", v);
    v["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn arena_bot_registration_validation_and_silver_default() {
    let (app, _adb) = full_app();
    let tok = register_user(&app, "bot_author_1").await;

    // Invalid PRT rejected
    let (st, _) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "BadPrt", "prt": "Custom", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Control char / newline name rejected
    let (st, _) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "Bad\nName", "prt": "Joat", "category": "llm" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Valid bot starts in Silver
    let (st, bot) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "OrbitMind", "prt": "It", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(bot["current_tier"], "silver");
    assert_eq!(bot["prt"], "It");

    // Public leaderboard returns seeded house anchors + user bot
    let (st, lb) = send_json(&app, "GET", "/api/arena/v1/leaderboard", None, None).await;
    assert_eq!(st, StatusCode::OK);
    let bots = lb["bots"].as_array().unwrap();
    assert!(bots.iter().any(|b| b["name"] == "OrbitMind"));
    assert!(bots.iter().any(|b| b["kind"] == "house_native"));

    // Updating bot bumps version
    let bot_id = bot["id"].as_i64().unwrap();
    let (st, upd) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "bot_id": bot_id, "name": "OrbitMind v2", "prt": "Wm", "category": "hybrid" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(upd["version"], 2);
    assert_eq!(upd["prt"], "Wm");
    assert_eq!(upd["category"], "hybrid");
}

#[tokio::test]
async fn arena_stage1_partial_results_pair_lock_no_seed_leak_and_replay_apis() {
    let (app, _adb) = full_app();
    let tok = register_user(&app, "arena_player").await;

    let (st, bot) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "MirrorBot", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bot_id = bot["id"].as_i64().unwrap();

    // Start a 1-pair (2-game) 10-turn practice run (silver)
    let (st, run) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": bot_id, "max_turns": 10, "practice_pairs": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED, "start run: {}", run);
    let series_id = run["series_id"].as_i64().unwrap();
    assert_eq!(run["total_games"], 2);
    assert_eq!(run["ranked"], false);
    assert!(run["turn_request"].get("seed").is_none());
    assert!(run["turn_request"].get("universe_seed").is_none());

    // Max 1 active series per user -> 409 Conflict
    let (st_dup, _) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": bot_id, "max_turns": 10, "practice_pairs": 1 })),
    )
    .await;
    assert_eq!(st_dup, StatusCode::CONFLICT);

    // Oversized bot_state (>64 KB) rejected
    let mut cur_req = run["turn_request"].clone();
    let big_state = "x".repeat(64 * 1024 + 1);
    let (st_big, _) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", series_id),
        Some(&tok),
        Some(json!({
            "game_index": cur_req["game_index"],
            "year": cur_req["year"],
            "orders": {
                "research_field": "Energy",
                "research_pct": 25,
                "planet_queues": {},
                "fleet_waypoints": {},
                "fleet_battle_plans": {},
                "new_designs": [],
                "delete_designs": []
            },
            "bot_state": big_state,
        })),
    )
    .await;
    assert_eq!(st_big, StatusCode::BAD_REQUEST);

    // Verify GET /runs/:id/turn owner check (M3), PRT lock (M1), and bot_state preservation on fault (M2)
    let tok_other = register_user(&app, "other_player").await;
    let (st_turn_forb, _) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/runs/{}/turn", series_id),
        Some(&tok_other),
        None,
    )
    .await;
    assert_eq!(st_turn_forb, StatusCode::FORBIDDEN);

    let (st_turn_ok, turn_resp) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/runs/{}/turn", series_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_turn_ok, StatusCode::OK);
    assert_eq!(turn_resp["turn_request"]["year"], cur_req["year"]);

    let (st_prt_lock, _) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "bot_id": bot_id, "name": "MirrorBot", "prt": "Wm", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st_prt_lock, StatusCode::CONFLICT);

    // Rename without changing PRT is allowed, and snapshotted series keeps original bot_name
    let (st_ren, _) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "bot_id": bot_id, "name": "RenamedLater", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st_ren, StatusCode::OK);

    // Step 0 with valid bot_state, then step 1 with fault=true & bot_state=null -> state preserved!
    let (st_s0, v_s0) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", series_id),
        Some(&tok),
        Some(json!({
            "game_index": cur_req["game_index"],
            "year": cur_req["year"],
            "orders": {
                "research_field": "Energy",
                "research_pct": 25,
                "planet_queues": {},
                "fleet_waypoints": {},
                "fleet_battle_plans": {},
                "new_designs": [],
                "delete_designs": []
            },
            "bot_state": "{\"keep\":\"me\"}",
        })),
    )
    .await;
    assert_eq!(st_s0, StatusCode::OK, "step 0 failed: {}", v_s0);
    let stale_req = cur_req.clone();
    cur_req = v_s0["turn_request"].clone();

    // Stale year returns 409 without losing active run
    let (st_stale, _) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", series_id),
        Some(&tok),
        Some(json!({
            "game_index": stale_req["game_index"],
            "year": stale_req["year"],
            "orders": {
                "research_field": "Energy",
                "research_pct": 25,
                "planet_queues": {},
                "fleet_waypoints": {},
                "fleet_battle_plans": {},
                "new_designs": [],
                "delete_designs": []
            },
        })),
    )
    .await;
    assert_eq!(st_stale, StatusCode::CONFLICT);

    let (st_fault, v_fault) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", series_id),
        Some(&tok),
        Some(json!({
            "game_index": cur_req["game_index"],
            "year": cur_req["year"],
            "orders": {
                "research_field": "Energy",
                "research_pct": 25,
                "planet_queues": {},
                "fleet_waypoints": {},
                "fleet_battle_plans": {},
                "new_designs": [],
                "delete_designs": []
            },
            "bot_state": null,
            "fault": true,
        })),
    )
    .await;
    assert_eq!(st_fault, StatusCode::OK, "fault step failed: {}", v_fault);
    assert_eq!(v_fault["turn_request"]["bot_state"], "{\"keep\":\"me\"}");
    cur_req = v_fault["turn_request"].clone();

    // Step through remaining turns of Game 0 until next_game (10 turns total)
    let mut step_out = Value::Null;
    for _ in 0..12 {
        let (st, v) = send_json(
            &app,
            "POST",
            &format!("/api/arena/v1/runs/{}/step", series_id),
            Some(&tok),
            Some(json!({
                "game_index": cur_req["game_index"],
                "year": cur_req["year"],
                "orders": {
                    "research_field": "Energy",
                    "research_pct": 25,
                    "planet_queues": {},
                    "fleet_waypoints": {},
                    "fleet_battle_plans": {},
                    "new_designs": [],
                    "delete_designs": []
                },
                "bot_state": "{\"ok\":true}",
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "step failed: {}", v);
        assert!(
            v.get("turn_request")
                .and_then(|t| t.get("seed"))
                .is_none()
        );
        step_out = v.clone();
        if v["status"] == "next_game" {
            cur_req = v["turn_request"].clone();
            break;
        }
        cur_req = v["turn_request"].clone();
    }
    assert_eq!(step_out["status"], "next_game");
    assert_eq!(step_out["games_completed"], 1);
    assert_eq!(step_out["game_index"], 1);

    // Live partial result is visible immediately while Game 0 replay stays LOCKED (403)
    let (st, detail) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}", series_id),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["series"]["games_completed"], 1);
    assert_eq!(detail["series"]["bot_name"], "MirrorBot");
    assert_eq!(detail["games"][0]["status"], "completed");
    assert_eq!(detail["games"][0]["replay_unlocked"], false);
    assert!(detail["games"][0].get("seed").is_none());

    let (st_lock, _) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0", series_id),
        None,
        None,
    )
    .await;
    assert_eq!(st_lock, StatusCode::FORBIDDEN);

    // Step through Game 1 to complete Pair 0 and the series
    for _ in 0..12 {
        let (st, v) = send_json(
            &app,
            "POST",
            &format!("/api/arena/v1/runs/{}/step", series_id),
            Some(&tok),
            Some(json!({
                "game_index": cur_req["game_index"],
                "year": cur_req["year"],
                "orders": {
                    "research_field": "Weapons",
                    "research_pct": 25,
                    "planet_queues": {},
                    "fleet_waypoints": {},
                    "fleet_battle_plans": {},
                    "new_designs": [],
                    "delete_designs": []
                },
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "game 1 step failed: {}", v);
        step_out = v.clone();
        if v["status"] == "completed" {
            break;
        }
        cur_req = v["turn_request"].clone();
    }
    assert_eq!(step_out["status"], "completed");
    assert_eq!(step_out["games_completed"], 2);

    // Both Game 0 and Game 1 replays are now UNLOCKED with seed == 0
    for gidx in [0, 1] {
        let (st_g, gs) = send_json(
            &app,
            "GET",
            &format!("/api/arena/v1/series/{}/games/{}", series_id, gidx),
            None,
            None,
        )
        .await;
        assert_eq!(st_g, StatusCode::OK, "game {} replay: {}", gidx, gs);
        assert_eq!(gs["spectator"], true);
        assert_eq!(gs["spectator_omniscient"], true);
        assert_eq!(gs["seed"], 0);
        assert!(gs["game_id"].as_i64().unwrap() < 0, "arena game_id must be negative");

        let (st_pov, pov) = send_json(
            &app,
            "GET",
            &format!("/api/arena/v1/series/{}/games/{}?pov=empire:1&turn_id=2400", series_id, gidx),
            None,
            None,
        )
        .await;
        assert_eq!(st_pov, StatusCode::OK);
        assert_eq!(pov["spectator_omniscient"], false);
        assert_eq!(pov["seed"], 0);

        let (st_hist, hist) = send_json(
            &app,
            "GET",
            &format!("/api/arena/v1/series/{}/games/{}/history", series_id, gidx),
            None,
            None,
        )
        .await;
        assert_eq!(st_hist, StatusCode::OK);
        assert!(hist["game_id"].as_i64().unwrap() < 0);
        assert!(hist["nodes"].as_array().unwrap().len() >= 11);

        let (st_rep, rep) = send_json(
            &app,
            "GET",
            &format!("/api/arena/v1/series/{}/games/{}/history/2405/replays", series_id, gidx),
            None,
            None,
        )
        .await;
        assert_eq!(st_rep, StatusCode::OK);
        assert!(rep["game_id"].as_i64().unwrap() < 0);

        let (st_sc, sc) = send_json(
            &app,
            "GET",
            &format!("/api/arena/v1/series/{}/games/{}/score-history", series_id, gidx),
            None,
            None,
        )
        .await;
        assert_eq!(st_sc, StatusCode::OK);
        assert!(sc["game_id"].as_i64().unwrap() < 0);
        assert!(sc["points"].as_array().unwrap().len() >= 11);
    }
}

#[tokio::test]
async fn arena_abandon_preserves_partial_games_and_pruning_keeps_score_history() {
    let (app, arena_db) = test_app(0, true);
    let _ = arena_db.upsert_remote_bot(
        None,
        42,
        "pruner",
        "PruneBot",
        arena_core::BotCategory::Algorithmic,
        "Joat",
    );
    let bot = arena_db.list_user_bots(42).unwrap().pop().unwrap();
    let sid = arena_db
        .create_series(&server::arena_db::NewSeriesSpec {
            bot_id: bot.id,
            user_id: 42,
            bot_name: "PruneBot",
            bot_prt: "Joat",
            bot_category: "algorithmic",
            tier: arena_core::GauntletTier::Silver,
            ranked: false,
            max_turns: 10,
            games: &[
                server::arena_db::NewSeriesGameSeed {
                    game_index: 0,
                    pair_index: 0,
                    seed: 123,
                    bot_empire_id: 1,
                    opp_prt: "Joat".to_string(),
                    opp_label: "Hard (Joat)".to_string(),
                    map_size: "small".to_string(),
                    num_planets: 24,
                    opp_difficulty: "Hard".to_string(),
                    opp_cheese: None,
                },
                server::arena_db::NewSeriesGameSeed {
                    game_index: 1,
                    pair_index: 0,
                    seed: 123,
                    bot_empire_id: 2,
                    opp_prt: "Joat".to_string(),
                    opp_label: "Hard (Joat)".to_string(),
                    map_size: "small".to_string(),
                    num_planets: 24,
                    opp_difficulty: "Hard".to_string(),
                    opp_cheese: None,
                },
            ],
        })
        .unwrap();
    let u = sim_core::galaxy::generate_galaxy(123, 24, 2);
    let rec = arena_core::ArenaTurnRecord {
        year: 2400,
        universe: u.clone(),
        replays: vec![],
    };
    let blob = arena_core::compress_turn_chunk(std::slice::from_ref(&rec)).unwrap();
    arena_db.save_turn_chunk(sid, 0, 0, std::slice::from_ref(&rec), &blob).unwrap();
    arena_db.save_turn_chunk(sid, 1, 0, &[rec], &blob).unwrap();
    let pts = vec![arena_core::ArenaScorePoint {
        year: 2400,
        stats: sim_core::rules::compute_empire_turn_stats(&u),
    }];
    for (gi, eid) in [(0usize, 1u32), (1usize, 2u32)] {
        arena_db
            .finalize_game_and_update_partial(
                sid,
                &arena_core::GameResultSummary {
                    game_index: gi,
                    pair_index: 0,
                    bot_empire_id: eid,
                    opp_prt: "Joat".to_string(),
                    opp_label: "Hard (Joat)".to_string(),
                    map_size: "small".to_string(),
                    winner_empire: Some(eid),
                    bot_score: 100,
                    opp_score: 50,
                    final_year: 2410,
                    bot_planets: 5,
                    opp_planets: 2,
                    fault_count: 0,
                },
                &pts,
                if gi == 0 { Some(1) } else { None },
            )
            .unwrap();
    }
    let fin = arena_db.complete_series(sid).unwrap();
    assert_eq!(fin.summary.status, "completed");
    assert!(arena_db.total_chunk_bytes().unwrap() > 0);

    // Prune down to 0 bytes -> chunks deleted (410 Gone), score-history still 200 OK
    let pruned = arena_db.prune_turn_chunks_to_budget(0).unwrap();
    assert_eq!(pruned, 1);
    assert_eq!(arena_db.total_chunk_bytes().unwrap(), 0);

    let (st_gone, _) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0", sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_gone, StatusCode::GONE);

    let (st_sc, sc) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0/score-history", sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_sc, StatusCode::OK);
    assert_eq!(sc["points"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn arena_concurrent_start_run_enforces_one_active_series() {
    let (app, _adb) = full_app();
    let tok = register_user(&app, "racer").await;
    let (st, bot) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "RaceBot", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bot_id = bot["id"].as_i64().unwrap();
    let body = json!({ "bot_id": bot_id, "max_turns": 10, "practice_pairs": 1 });

    let (r1, r2, r3, r4) = tokio::join!(
        send_json(&app, "POST", "/api/arena/v1/runs", Some(&tok), Some(body.clone())),
        send_json(&app, "POST", "/api/arena/v1/runs", Some(&tok), Some(body.clone())),
        send_json(&app, "POST", "/api/arena/v1/runs", Some(&tok), Some(body.clone())),
        send_json(&app, "POST", "/api/arena/v1/runs", Some(&tok), Some(body)),
    );
    let statuses = [r1.0, r2.0, r3.0, r4.0];
    let created = statuses.iter().filter(|&&s| s == StatusCode::CREATED).count();
    let conflicts = statuses.iter().filter(|&&s| s == StatusCode::CONFLICT).count();
    assert_eq!(created, 1, "expected exactly 1 Created, got {:?}", statuses);
    assert_eq!(conflicts, 3, "expected exactly 3 Conflicts, got {:?}", statuses);
}

#[tokio::test]
async fn arena_ranked_abandon_demotes_updates_glicko_and_keeps_pair_locked() {
    let (app, arena_db) = full_app();
    let tok = register_user(&app, "abandon_player").await;
    let (st, bot) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "QuitBot", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bot_id = bot["id"].as_i64().unwrap();
    assert_eq!(bot["rating_1v1"], 1500.0);
    assert_eq!(bot["rd_1v1"], 350.0);

    // Start a full RANKED Silver run (no practice_pairs, default max_turns=220)
    let (st, run) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": bot_id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(run["ranked"], true);
    let sid = run["series_id"].as_i64().unwrap();

    // Abandon immediately -> remaining games forfeited as losses, demoted Silver->Bronze, Glicko updated
    let (st_ab, ab) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/abandon", sid),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_ab, StatusCode::OK);
    assert_eq!(ab["status"], "abandoned");
    assert_eq!(ab["demoted_to"], "bronze");
    assert_eq!(ab["promoted_to"], Value::Null);
    assert_eq!(ab["score_a"], 0.0);

    let updated_bot = arena_db.get_bot(bot_id).unwrap().unwrap();
    assert_eq!(updated_bot.current_tier, "bronze");
    assert_eq!(updated_bot.best_tier, "silver");
    assert_eq!(updated_bot.series_played, 1);
    assert!(updated_bot.rating_1v1 < 1500.0, "expected rating drop, got {}", updated_bot.rating_1v1);
    assert!(updated_bot.rd_1v1 < 350.0, "expected rd shrink, got {}", updated_bot.rd_1v1);

    // Incomplete abandoned pair stays locked (403)
    let (st_lock, _) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0", sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_lock, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn arena_evict_restore_purges_stale_future_chunks() {
    let db = Arc::new(Db::open(":memory:").expect("stars memory db"));
    let arena_db = Arc::new(ArenaDb::open_in_memory().expect("arena memory db"));
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_options(
        arena_db.clone(),
        1024 * 1024,
        true,
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr.clone(),
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .merge(server::arena_api::arena_router())
        .with_state(state.clone());

    // Register user directly in `state.db` so Bearer auth succeeds on `app`.
    let raw_tok = server::auth::generate_token();
    let tok_hash = server::auth::sha256_hex(raw_tok.as_bytes());
    let _ = state
        .db
        .create_user("evict_user", "evict_user", &tok_hash)
        .unwrap();

    let (st, bot) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&raw_tok),
        Some(json!({ "name": "EvictBot", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let bot_id = bot["id"].as_i64().unwrap();

    let (st, run) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&raw_tok),
        Some(json!({ "bot_id": bot_id, "max_turns": 10, "practice_pairs": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sid = run["series_id"].as_i64().unwrap();
    let req0 = run["turn_request"].clone();

    let (st_s1, v_s1) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", sid),
        Some(&raw_tok),
        Some(json!({
            "game_index": req0["game_index"],
            "year": req0["year"],
            "orders": {
                "research_field": "Energy",
                "research_pct": 25,
                "planet_queues": {},
                "fleet_waypoints": {},
                "fleet_battle_plans": {},
                "new_designs": [],
                "delete_designs": []
            },
            "bot_state": "{\"saved\":123}",
        })),
    )
    .await;
    assert_eq!(st_s1, StatusCode::OK, "step 1: {}", v_s1);
    let yr_after_s1 = v_s1["turn_request"]["year"].as_u64().unwrap();

    // Evict run from RAM to SQLite checkpoint
    assert!(arena_mgr.evict_run_to_checkpoint(sid).await.unwrap());
    assert!(!arena_mgr.evict_run_to_checkpoint(sid).await.unwrap());

    // Inject a synthetic orphaned partial-future chunk overlapping restored year (end_year > restored year)
    let u = sim_core::galaxy::generate_galaxy(99, 24, 2);
    let mut c0 = u.clone();
    c0.year = 2400;
    let mut c_future = u;
    c_future.year = 2409;
    let recs = vec![
        arena_core::ArenaTurnRecord {
            year: 2400,
            universe: c0,
            replays: vec![],
        },
        arena_core::ArenaTurnRecord {
            year: 2409,
            universe: c_future,
            replays: vec![],
        },
    ];
    let blob = arena_core::compress_turn_chunk(&recs).unwrap();
    arena_db.save_turn_chunk(sid, 0, 0, &recs, &blob).unwrap();
    assert!(arena_db.total_chunk_bytes().unwrap() > 0);

    // Monotonic checkpoint guard: writing a stale year (2400 < 2401) must NOT overwrite checkpoint
    let stale_cp = server::arena_db::ArenaCheckpoint {
        series_id: sid,
        game_index: 0,
        year: 2400,
        bot_state: Some("{\"stale\":true}".to_string()),
        universe_zst: vec![],
        pending_chunk_zst: vec![],
        score_curve_json: "[]".to_string(),
        fault_count: 0,
        consecutive_faults: 0,
    };
    arena_db.save_checkpoint(&stale_cp).unwrap();
    let cp_after_stale = arena_db.load_checkpoint(sid).unwrap().unwrap();
    assert_eq!(cp_after_stale.year, yr_after_s1 as u32);
    assert_eq!(cp_after_stale.bot_state.as_deref(), Some("{\"saved\":123}"));

    // Calling GET /runs/:id/turn restores from checkpoint and purges the overlapping future chunk
    let (st_res, resumed) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/runs/{}/turn", sid),
        Some(&raw_tok),
        None,
    )
    .await;
    assert_eq!(st_res, StatusCode::OK, "resume failed: {}", resumed);
    assert_eq!(resumed["turn_request"]["year"], yr_after_s1);
    assert_eq!(resumed["turn_request"]["bot_state"], "{\"saved\":123}");
    assert_eq!(arena_db.total_chunk_bytes().unwrap(), 0, "stale future chunk must be purged");

    // Zombie checkpoint guard: after abandon, save_checkpoint must NOT re-insert a row
    let _ = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/abandon", sid),
        Some(&raw_tok),
        None,
    )
    .await;
    let zombie_cp = server::arena_db::ArenaCheckpoint {
        series_id: sid,
        game_index: 9,
        year: 2500,
        bot_state: None,
        universe_zst: vec![],
        pending_chunk_zst: vec![],
        score_curve_json: "[]".to_string(),
        fault_count: 0,
        consecutive_faults: 0,
    };
    arena_db.save_checkpoint(&zombie_cp).unwrap();
    assert!(arena_db.load_checkpoint(sid).unwrap().is_none(), "zombie checkpoint must be ignored");
}

#[tokio::test]
async fn arena_ranked_abandon_half_pair_forfeit_gets_no_margin_bonus() {
    let (_app, arena_db) = full_app();
    let bot = arena_db
        .upsert_remote_bot(None, 88, "halfpair_user", "HalfPairBot", arena_core::BotCategory::Algorithmic, "Joat")
        .unwrap();
    let mut games = Vec::new();
    for pair in 0..5 {
        for seat in 0..2 {
            games.push(server::arena_db::NewSeriesGameSeed {
                game_index: pair * 2 + seat,
                pair_index: pair,
                seed: 800 + pair as u64,
                bot_empire_id: if seat == 0 { 1 } else { 2 },
                opp_prt: "Joat".to_string(),
                opp_label: "Hard (Joat)".to_string(),
                map_size: "small".to_string(),
                num_planets: 24,
                opp_difficulty: "Hard".to_string(),
                opp_cheese: None,
            });
        }
    }
    let sid = arena_db
        .create_series(&server::arena_db::NewSeriesSpec {
            bot_id: bot.id,
            user_id: 88,
            bot_name: "HalfPairBot",
            bot_prt: "Joat",
            bot_category: "algorithmic",
            tier: arena_core::GauntletTier::Silver,
            ranked: true,
            max_turns: 220,
            games: &games,
        })
        .unwrap();
    // Pairs 0-2: losses (0.0), Pair 3: wins (1.0), Pair 4 G0: crushing win (2000 vs 100), then abandon before G1!
    for (gi, g) in games.iter().enumerate().take(9) {
        let bot_eid = g.bot_empire_id;
        let opp_eid = if bot_eid == 1 { 2 } else { 1 };
        let (winner, bs, os) = match g.pair_index {
            0..=2 => (Some(opp_eid), 100, 500),
            3 => (Some(bot_eid), 500, 100),
            4 => (Some(bot_eid), 2000, 100),
            _ => unreachable!(),
        };
        arena_db
            .finalize_game_and_update_partial(
                sid,
                &arena_core::GameResultSummary {
                    game_index: gi,
                    pair_index: g.pair_index,
                    bot_empire_id: bot_eid,
                    opp_prt: "Joat".to_string(),
                    opp_label: "Hard (Joat)".to_string(),
                    map_size: "small".to_string(),
                    winner_empire: winner,
                    bot_score: bs,
                    opp_score: os,
                    final_year: 2460,
                    bot_planets: 10,
                    opp_planets: 2,
                    fault_count: 0,
                },
                &[],
                Some(gi + 1),
            )
            .unwrap();
    }
    let ab = arena_db.abandon_series(sid, 88).unwrap().unwrap();
    // Pair 4 must score 0.50 (NOT 0.75 margin bonus): (0+0+0+1.0+0.50)/5 = 0.30 -> demoted to bronze!
    assert!((ab.score_a - 0.30).abs() < 1e-9, "expected 0.30, got {}", ab.score_a);
    assert_eq!(ab.demoted_to.as_deref(), Some("bronze"));
    assert_eq!(arena_db.get_bot(bot.id).unwrap().unwrap().current_tier, "bronze");
}

#[tokio::test]
async fn arena_ranked_completion_updates_glicko_rating() {
    let (_app, arena_db) = full_app();
    let bot = arena_db
        .upsert_remote_bot(None, 77, "glicko_user", "GlickoBot", arena_core::BotCategory::Algorithmic, "Joat")
        .unwrap();
    assert_eq!(bot.rating_1v1, 1500.0);
    assert_eq!(bot.rd_1v1, 350.0);

    let mut games = Vec::new();
    for pair in 0..5 {
        for seat in 0..2 {
            games.push(server::arena_db::NewSeriesGameSeed {
                game_index: pair * 2 + seat,
                pair_index: pair,
                seed: 500 + pair as u64,
                bot_empire_id: if seat == 0 { 1 } else { 2 },
                opp_prt: "Joat".to_string(),
                opp_label: "Hard (Joat)".to_string(),
                map_size: "small".to_string(),
                num_planets: 24,
                opp_difficulty: "Hard".to_string(),
                opp_cheese: None,
            });
        }
    }
    let sid = arena_db
        .create_series(&server::arena_db::NewSeriesSpec {
            bot_id: bot.id,
            user_id: 77,
            bot_name: "GlickoBot",
            bot_prt: "Joat",
            bot_category: "algorithmic",
            tier: arena_core::GauntletTier::Silver,
            ranked: true,
            max_turns: 220,
            games: &games,
        })
        .unwrap();
    for gi in 0..games.len() {
        let bot_eid = games[gi].bot_empire_id;
        arena_db
            .finalize_game_and_update_partial(
                sid,
                &arena_core::GameResultSummary {
                    game_index: gi,
                    pair_index: games[gi].pair_index,
                    bot_empire_id: bot_eid,
                    opp_prt: "Joat".to_string(),
                    opp_label: "Hard (Joat)".to_string(),
                    map_size: "small".to_string(),
                    winner_empire: Some(bot_eid),
                    bot_score: 500,
                    opp_score: 200,
                    final_year: 2460,
                    bot_planets: 15,
                    opp_planets: 0,
                    fault_count: 0,
                },
                &[],
                if gi + 1 < games.len() { Some(gi + 1) } else { None },
            )
            .unwrap();
    }
    let fin = arena_db.complete_series(sid).unwrap();
    assert_eq!(fin.promoted_to.as_deref(), Some("gold"));
    let updated = arena_db.get_bot(bot.id).unwrap().unwrap();
    assert_eq!(updated.current_tier, "gold");
    assert_eq!(updated.best_tier, "gold");
    assert!(updated.rating_1v1 > 1500.0, "expected rating increase, got {}", updated.rating_1v1);
    assert!(updated.rd_1v1 < 350.0, "expected rd shrink, got {}", updated.rd_1v1);
}
