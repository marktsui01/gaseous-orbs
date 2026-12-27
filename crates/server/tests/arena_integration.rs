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
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_options(
        arena_db.clone(),
        250 * 1024 * 1024,
        true,
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .route("/api/auth/register", axum::routing::post(register_shim))
        .merge(server::arena_api::arena_router())
        .with_state(state);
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
    let bot = arena_db.list_user_bots(42, false).unwrap().pop().unwrap();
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
                    opp_difficulty: Some("Hard".to_string()),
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
                    opp_difficulty: Some("Hard".to_string()),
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
                    forfeited: false,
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

    // Start a full RANKED Silver run (no practice_pairs, default max_turns=500)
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
                opp_difficulty: Some("Hard".to_string()),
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
            max_turns: 500,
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
                    forfeited: false,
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
                opp_difficulty: Some("Hard".to_string()),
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
            max_turns: 500,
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
                    forfeited: false,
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

// -----------------------------------------------------------------------------
// Stage 2 (M4) Integration Tests
// -----------------------------------------------------------------------------

const TEST_WORKER_SECRET: &str = "test-worker-secret-0123456789abcdef0123456789abcdef";

fn stage2_app(
    worker_secret: Option<&str>,
    max_wasm_storage_bytes: u64,
    max_daily_worker_jobs: i64,
) -> (axum::Router, Arc<ArenaDb>) {
    let db = Arc::new(Db::open(":memory:").expect("stars memory db"));
    let arena_db = Arc::new(ArenaDb::open_in_memory().expect("arena memory db"));
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_config(
        arena_db.clone(),
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: worker_secret.map(|s| s.to_string()),
            max_wasm_storage_bytes,
            max_daily_worker_jobs,
            fly_wake: None,
        },
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .route("/api/auth/register", axum::routing::post(register_shim))
        .merge(server::arena_api::arena_router())
        .with_state(state);
    (app, arena_db)
}

async fn register_shim(
    axum::extract::State(state): axum::extract::State<server::api::AppState>,
    axum::Json(v): axum::Json<Value>,
) -> (StatusCode, axum::Json<Value>) {
    let uname = v["username"].as_str().unwrap_or("player");
    let (display, norm) = server::auth::validate_username(uname).unwrap();
    let token = server::auth::generate_token();
    let hash = server::auth::hash_token(&token);
    let user = state.db.create_user(&display, &norm, &hash).unwrap();
    (
        StatusCode::CREATED,
        axum::Json(json!({ "user": user, "token": token })),
    )
}

async fn send_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    content_type: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {}", t));
    }
    if let Some(ct) = content_type {
        b = b.header("content-type", ct);
    }
    for (k, v) in extra_headers {
        b = b.header(*k, *v);
    }
    let resp = app.clone().oneshot(b.body(Body::from(body)).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 16 * 1024 * 1024).await.unwrap();
    let val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, val)
}

fn minimal_wasm_bytes(tag: u8) -> Vec<u8> {
    let mut v = arena_core::WASM_MAGIC_V1.to_vec();
    v.extend_from_slice(&[0x00, 0x03, 0x01, b'x', tag]);
    v
}

#[tokio::test]
async fn stage2_internal_routes_hidden_when_secret_unset_and_reject_bad_token() {
    let (app_off, _adb) = stage2_app(None, 128 * 1024 * 1024, 200);
    let (st, _) = send_json(&app_off, "POST", "/api/arena/internal/v1/jobs/claim", None, None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    let (app_on, _adb2) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let (st_unauth, v) = send_json(&app_on, "POST", "/api/arena/internal/v1/jobs/claim", Some("wrong"), None).await;
    assert_eq!(st_unauth, StatusCode::UNAUTHORIZED);
    assert_eq!(v["code"], "UNAUTHORIZED");

    let (st_empty, _) = send_json(
        &app_on,
        "POST",
        "/api/arena/internal/v1/jobs/claim",
        Some(TEST_WORKER_SECRET),
        None,
    )
    .await;
    assert_eq!(st_empty, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn stage2_wasm_upload_quotas_idempotency_lineage_retire_and_private_fields() {
    let (app, _adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "wasm_owner").await;
    let tok_other = register_user(&app, "wasm_viewer").await;

    let (st, v) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=Bad&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        b"not-a-wasm-file".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(v["code"], "NOT_WASM");

    let (st_ct, _) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=BadCT&prt=It",
        Some(&tok),
        Some("application/json"),
        &[],
        minimal_wasm_bytes(1),
    )
    .await;
    assert_eq!(st_ct, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (st_noct, _) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=NoCT&prt=It",
        Some(&tok),
        None,
        &[],
        minimal_wasm_bytes(1),
    )
    .await;
    assert_eq!(st_noct, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (st1, b1) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=Orbit&prt=It&category=algorithmic",
        Some(&tok),
        Some("application/wasm"),
        &[("idempotency-key", "abc-123")],
        minimal_wasm_bytes(1),
    )
    .await;
    assert_eq!(st1, StatusCode::ACCEPTED, "upload failed: {}", b1);
    let b1_id = b1["id"].as_i64().unwrap();
    assert_eq!(b1["status"], "pending_validation");
    assert_eq!(b1["provisional"], true);
    assert!(b1.get("wasm").is_some());

    let (st1_dup, b1_dup) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=Orbit&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[("idempotency-key", "abc-123")],
        minimal_wasm_bytes(1),
    )
    .await;
    assert_eq!(st1_dup, StatusCode::ACCEPTED);
    assert_eq!(b1_dup["id"].as_i64().unwrap(), b1_id);

    let (st_pub, pub_det) = send_json(&app, "GET", &format!("/api/arena/v1/bots/{}", b1_id), None, None).await;
    assert_eq!(st_pub, StatusCode::OK);
    assert!(pub_det["bot"].get("wasm").is_none());
    let (st_other, oth_det) = send_json(&app, "GET", &format!("/api/arena/v1/bots/{}", b1_id), Some(&tok_other), None).await;
    assert_eq!(st_other, StatusCode::OK);
    assert!(oth_det["bot"].get("wasm").is_none());
    let (st_own, own_det) = send_json(&app, "GET", &format!("/api/arena/v1/bots/{}", b1_id), Some(&tok), None).await;
    assert_eq!(st_own, StatusCode::OK);
    assert!(own_det["bot"].get("wasm").is_some());

    let (st_run, err_run) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": b1_id })),
    )
    .await;
    assert_eq!(st_run, StatusCode::FORBIDDEN);
    assert_eq!(err_run["code"], "BOT_NOT_ACTIVE");

    let (st_ed, ed) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "bot_id": b1_id, "name": "Orbit Renamed", "category": "hybrid" })),
    )
    .await;
    assert_eq!(st_ed, StatusCode::OK);
    assert_eq!(ed["name"], "Orbit Renamed");
    assert_eq!(ed["version"], 1);
    assert_eq!(ed["category"], "hybrid");
    // Omitting category on update preserves existing category ("hybrid") instead of resetting
    let (st_ed2, ed2) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "bot_id": b1_id, "name": "Orbit Renamed Again" })),
    )
    .await;
    assert_eq!(st_ed2, StatusCode::OK);
    assert_eq!(ed2["category"], "hybrid");
    let (st_prt, prt_err) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "bot_id": b1_id, "name": "Orbit Renamed", "prt": "Wm" })),
    )
    .await;
    assert_eq!(st_prt, StatusCode::CONFLICT);
    assert_eq!(prt_err["code"], "PRT_IMMUTABLE_FOR_WASM");

    let (st2, _b2) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=Second&prt=Wm",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(2),
    )
    .await;
    assert_eq!(st2, StatusCode::ACCEPTED);
    let (st3, e3) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=Third&prt=Ca",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(3),
    )
    .await;
    assert_eq!(st3, StatusCode::CONFLICT);
    assert_eq!(e3["code"], "WASM_BOT_LIMIT");

    let (st_ret, ret) = send_json(&app, "POST", &format!("/api/arena/v1/bots/{}/retire", b1_id), Some(&tok), None).await;
    assert_eq!(st_ret, StatusCode::OK);
    assert_eq!(ret["status"], "retired");
    let (_, list_def) = send_json(&app, "GET", "/api/arena/v1/bots", Some(&tok), None).await;
    assert_eq!(list_def["bots"].as_array().unwrap().len(), 1);
    let (_, list_all) = send_json(&app, "GET", "/api/arena/v1/bots?include_retired=true", Some(&tok), None).await;
    assert_eq!(list_all["bots"].as_array().unwrap().len(), 2);

    // Storage limit 507 check
    let (app_tiny, _adb_tiny) = stage2_app(Some(TEST_WORKER_SECRET), 1, 200);
    let tok_t = register_user(&app_tiny, "storage_full").await;
    let (st_507, e507) = send_raw(
        &app_tiny,
        "POST",
        "/api/arena/v1/bots/wasm?name=TooFull&prt=It",
        Some(&tok_t),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(9),
    )
    .await;
    assert_eq!(st_507, StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(e507["code"], "STORAGE_LIMIT");
}

#[tokio::test]
async fn stage2_worker_fencing_validation_calibration_league_and_version_rollout() {
    let (app, adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "league_user").await;

    let (st_a, ba) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=AlphaWasm&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(10),
    )
    .await;
    assert_eq!(st_a, StatusCode::ACCEPTED);
    let bot_a_id = ba["id"].as_i64().unwrap();

    let (st_b, bb) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=BetaWasm&prt=Wm",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(20),
    )
    .await;
    assert_eq!(st_b, StatusCode::ACCEPTED);
    let bot_b_id = bb["id"].as_i64().unwrap();

    let report = json!({
        "status": "passed",
        "reject_code": null,
        "fault_code": null,
        "turns_run": 4,
        "max_fuel_used": 1000,
        "fuel_limit": 1000000000,
        "peak_memory_bytes": 65536,
        "memory_limit_bytes": 33554432,
        "max_stdout_bytes": 64,
        "stdout_limit_bytes": 524288,
        "compiled_size_bytes": 4096,
        "validated_at": "2026-12-25 00:00:00"
    });

    for expected_bid in [bot_a_id, bot_b_id] {
        let (st, job) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(job["kind"], "validate_bot");
        let jid = job["job_id"].as_i64().unwrap();
        let lease = job["lease_token"].as_str().unwrap().to_string();
        assert_eq!(job["validate_bot"]["bot_id"], expected_bid);

        let (st_bad, bad_v) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/heartbeat", jid),
            Some(TEST_WORKER_SECRET),
            None,
            &[("x-arena-lease-token", "bogus-lease")],
            vec![],
        )
        .await;
        assert_eq!(st_bad, StatusCode::CONFLICT);
        assert_eq!(bad_v["code"], "LEASE_LOST");

        let other_bid = if expected_bid == bot_a_id { bot_b_id } else { bot_a_id };
        let (st_forb, _) = send_raw(
            &app,
            "GET",
            &format!("/api/arena/internal/v1/bots/{}/wasm?job_id={}", other_bid, jid),
            Some(TEST_WORKER_SECRET),
            None,
            &[("x-arena-lease-token", &lease)],
            vec![],
        )
        .await;
        assert_eq!(st_forb, StatusCode::FORBIDDEN);

        for _ in 0..2 {
            let (st_v, v_resp) = send_raw(
                &app,
                "POST",
                &format!("/api/arena/internal/v1/jobs/{}/validation", jid),
                Some(TEST_WORKER_SECRET),
                Some("application/json"),
                &[("x-arena-lease-token", &lease)],
                json!({ "outcome": "accepted", "reject_code": null, "report": report })
                    .to_string()
                    .into_bytes(),
            )
            .await;
            assert_eq!(st_v, StatusCode::OK, "validation failed: {}", v_resp);
            assert_eq!(v_resp["status"], "active");
        }
    }

    // Queue a worker Gauntlet for Bot A and cancel it while queued
    let (st_gq, gq) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": bot_a_id, "tier": "silver", "max_turns": 500 })),
    )
    .await;
    assert_eq!(st_gq, StatusCode::ACCEPTED);
    assert_eq!(gq["status"], "queued");
    assert_eq!(gq["runner"], "worker");
    let gq_sid = gq["series_id"].as_i64().unwrap();
    let (st_can, can_v) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/abandon", gq_sid),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_can, StatusCode::OK);
    assert_eq!(can_v["status"], "cancelled");

    // Claim calibration for Bot A (priority 300), attempt to abandon -> RUN_NOT_ABANDONABLE
    let (st_cal, cal_job) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    assert_eq!(st_cal, StatusCode::OK);
    assert_eq!(cal_job["run_series"]["mode"], "calibration");
    let cal_sid = cal_job["run_series"]["series_id"].as_i64().unwrap();
    let cal_jid = cal_job["job_id"].as_i64().unwrap();
    let cal_lease = cal_job["lease_token"].as_str().unwrap().to_string();

    let (st_noab, noab_v) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/abandon", cal_sid),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_noab, StatusCode::CONFLICT);
    assert_eq!(noab_v["code"], "RUN_NOT_ABANDONABLE");

    let (st_bad_ch, _) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/chunks/0?start_year=2401&end_year=2409", cal_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &cal_lease)],
        vec![1, 2, 3],
    )
    .await;
    assert_eq!(st_bad_ch, StatusCode::BAD_REQUEST);

    // 2^32 chunk_index truncation regression test
    let (st_wrap_ch, _) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/chunks/4294967296?start_year=2400&end_year=2409", cal_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &cal_lease)],
        vec![1, 2, 3],
    )
    .await;
    assert_eq!(st_wrap_ch, StatusCode::BAD_REQUEST);

    let dummy_zst = arena_core::compress_bytes_zstd(b"[]").unwrap();
    let (st_ch0, _) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/chunks/0?start_year=2400&end_year=2405", cal_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &cal_lease)],
        dummy_zst.clone(),
    )
    .await;
    assert_eq!(st_ch0, StatusCode::NO_CONTENT);
    let (st_ch1, _) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/chunks/1?start_year=2410&end_year=2419", cal_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &cal_lease)],
        dummy_zst,
    )
    .await;
    assert_eq!(st_ch1, StatusCode::NO_CONTENT);

    let games_arr = cal_job["run_series"]["games"].as_array().unwrap();
    assert_eq!(games_arr.len(), 6);
    for g in games_arr {
        let gi = g["game_index"].as_u64().unwrap() as usize;
        let a_eid = g["empire_of"]["A"].as_u64().unwrap() as u32;
        let res_body = json!({
            "winner_empire": a_eid,
            "final_year": 2405,
            "forfeited": false,
            "scores": { "1": 400, "2": 200 },
            "planets": { "1": 10, "2": 5 },
            "fault_counts": { "1": 0, "2": 0 },
            "fault_events": [],
            "score_curve": [{ "year": 2400, "stats": [] }, { "year": 2405, "stats": [] }]
        });
        let (st_r, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/games/{}/result", cal_jid, gi),
            Some(TEST_WORKER_SECRET),
            Some("application/json"),
            &[("x-arena-lease-token", &cal_lease)],
            res_body.to_string().into_bytes(),
        )
        .await;
        assert_eq!(st_r, StatusCode::OK);
    }
    assert_eq!(adb.list_chunk_metas(cal_sid, 0).unwrap().len(), 1);
    let (st_404, _) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0?turn_id=2499", cal_sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_404, StatusCode::NOT_FOUND);
    // 2^32 + 2400 turn_id truncation regression test
    let (st_404_wrap, _) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0?turn_id=4294969696", cal_sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_404_wrap, StatusCode::NOT_FOUND);

    // Complete calibration (twice for idempotency) -> stamps rating_before/after and schedules league
    let (st_done, done_v) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/complete", cal_jid),
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-lease-token", &cal_lease)],
        vec![],
    )
    .await;
    assert_eq!(st_done, StatusCode::OK, "complete failed: {}", done_v);
    assert!(done_v["rating_after"].as_f64().unwrap() > done_v["rating_before"].as_f64().unwrap());
    let (st_done2, done_v2) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/complete", cal_jid),
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-lease-token", &cal_lease)],
        vec![],
    )
    .await;
    assert_eq!(st_done2, StatusCode::OK);
    assert_eq!(done_v2["rating_after"], done_v["rating_after"]);

    let (st_ab_done, ab_done_v) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/abandon", cal_sid),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_ab_done, StatusCode::CONFLICT);
    assert_eq!(ab_done_v["code"], "SERIES_NOT_ACTIVE");

    // Upload v2 of Bot A -> validates -> auto-retires v1
    let (st_v2, v2) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/v1/bots/{}/versions", bot_a_id),
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(11),
    )
    .await;
    assert_eq!(st_v2, StatusCode::ACCEPTED);
    assert_eq!(v2["version"], 2);
    assert_eq!(v2["lineage_id"], bot_a_id);
    assert_eq!(v2["parent_bot_id"], bot_a_id);

    let (st_v2_claim, v2_job) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    assert_eq!(st_v2_claim, StatusCode::OK);
    assert_eq!(v2_job["kind"], "validate_bot");
    let v2_jid = v2_job["job_id"].as_i64().unwrap();
    let v2_lease = v2_job["lease_token"].as_str().unwrap().to_string();
    let (st_v2_ok, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", v2_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &v2_lease)],
        json!({ "outcome": "accepted", "reject_code": null, "report": report })
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(st_v2_ok, StatusCode::OK);
    assert_eq!(adb.get_bot(bot_a_id).unwrap().unwrap().status, "retired");

    let (st_lb, lb) = send_json(&app, "GET", "/api/arena/v1/leaderboard?division=league_1v1", None, None).await;
    assert_eq!(st_lb, StatusCode::OK);
    assert_eq!(lb["division"], "league_1v1");
    let lb_bots = lb["bots"].as_array().unwrap();
    assert!(lb_bots.iter().all(|b| b["kind"] != "remote_api"));
    assert!(lb_bots.iter().any(|b| b["kind"] == "house_native"));
    assert!(lb_bots.iter().any(|b| b["id"] == v2["id"]));
}

#[tokio::test]
async fn stage2_fault_forces_empty_orders_and_preserves_state_and_practice_skips_series_played() {
    let (app, adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "fault_tester").await;
    let (_, bot) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "Faulty", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    let bot_id = bot["id"].as_i64().unwrap();

    let (st_run, run) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": bot_id, "max_turns": 10, "practice_pairs": 1 })),
    )
    .await;
    assert_eq!(st_run, StatusCode::CREATED);
    let sid = run["series_id"].as_i64().unwrap();

    let (st0, s0) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", sid),
        Some(&tok),
        Some(json!({
            "game_index": 0,
            "year": 2400,
            "orders": {},
            "bot_state": "keep-me",
            "fault": false
        })),
    )
    .await;
    assert_eq!(st0, StatusCode::OK, "minimal EmpireOrders should succeed: {}", s0);
    assert_eq!(s0["turn_request"]["bot_state"], "keep-me");

    let mut last_resp = s0;
    for y in 2401..=2405 {
        let (st, sr) = send_json(
            &app,
            "POST",
            &format!("/api/arena/v1/runs/{}/step", sid),
            Some(&tok),
            Some(json!({
                "game_index": 0,
                "year": y,
                "orders": { "research_pct": 99 },
                "bot_state": "evil-overwrite",
                "fault": true
            })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        if y < 2405 {
            assert_eq!(sr["turn_request"]["bot_state"], "keep-me");
        }
        last_resp = sr;
    }
    assert_eq!(last_resp["status"], "next_game");
    assert_eq!(last_resp["completed_game"]["forfeited"], true);
    assert_eq!(last_resp["completed_game"]["fault_count"], 5);

    let (st_ab, _) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/abandon", sid),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_ab, StatusCode::OK);
    assert_eq!(adb.get_bot(bot_id).unwrap().unwrap().series_played, 0);
}

#[tokio::test]
async fn stage2_worker_job_poison_pill_stops_after_3_attempts() {
    let (app, adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "poison_user").await;
    let (st, bot) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=CrashBot&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(77),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let bot_id = bot["id"].as_i64().unwrap();

    for expected_attempt in 1..=3 {
        let (st_c, job) = send_json(
            &app,
            "POST",
            "/api/arena/internal/v1/jobs/claim",
            Some(TEST_WORKER_SECRET),
            None,
        )
        .await;
        assert_eq!(st_c, StatusCode::OK);
        assert_eq!(job["attempt"], expected_attempt);
        let jid = job["job_id"].as_i64().unwrap();
        let lease = job["lease_token"].as_str().unwrap().to_string();
        let (st_f, f_resp) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/fail", jid),
            Some(TEST_WORKER_SECRET),
            Some("application/json"),
            &[("x-arena-lease-token", &lease)],
            json!({ "code": "WorkerInternalError", "retryable": true })
                .to_string()
                .into_bytes(),
        )
        .await;
        assert_eq!(st_f, StatusCode::OK);
        if expected_attempt < 3 {
            assert_eq!(f_resp["status"], "pending");
        } else {
            assert_eq!(f_resp["status"], "failed");
        }
    }
    let final_bot = adb.get_bot(bot_id).unwrap().unwrap();
    assert_eq!(final_bot.status, "rejected");
    assert_eq!(final_bot.reject_code.as_deref(), Some("WorkerError"));
}

#[tokio::test]
async fn stage2_retired_validation_job_cancels_instead_of_requeueing_on_fail() {
    let (app, _adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "retire_inflight").await;
    let (st, bot) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=RetireMid&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(88),
    )
    .await;
    assert_eq!(st, StatusCode::ACCEPTED);
    let bot_id = bot["id"].as_i64().unwrap();

    // Claim validation job, then retire bot while leased
    let (st_c, job) = send_json(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim",
        Some(TEST_WORKER_SECRET),
        None,
    )
    .await;
    assert_eq!(st_c, StatusCode::OK);
    let jid = job["job_id"].as_i64().unwrap();
    let lease = job["lease_token"].as_str().unwrap().to_string();

    let (st_r, _) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/bots/{}/retire", bot_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_r, StatusCode::OK);

    // Retryable failure must cancel the retired bot's validation job rather than requeueing it
    let (st_f, f_resp) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/fail", jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &lease)],
        json!({ "code": "WorkerInternalError", "retryable": true })
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(st_f, StatusCode::OK);
    assert_eq!(f_resp["status"], "cancelled");

    let (st_next, _) = send_json(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim",
        Some(TEST_WORKER_SECRET),
        None,
    )
    .await;
    assert_eq!(st_next, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn stage2_fly_wake_hook_fires_once_and_debounces_within_window() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    // Validate FlyWakeConfig::from_parts guards (SSRF, cleartext non-loopback HTTP, path traversal)
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345",
        "tok",
        "https://api.machines.dev",
        30,
    )
    .is_some());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345",
        "tok",
        "http://127.0.0.1:8080",
        30,
    )
    .is_some());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345",
        "tok",
        "http://api.machines.dev",
        30,
    )
    .is_none());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "app/../evil",
        "m12345",
        "tok",
        "https://api.machines.dev",
        30,
    )
    .is_none());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345?x=1",
        "tok",
        "https://api.machines.dev",
        30,
    )
    .is_none());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345",
        "tok",
        "https://user@api.machines.dev",
        30,
    )
    .is_none());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345",
        "tok",
        "https://api.machines.dev?foo=bar",
        30,
    )
    .is_none());
    assert!(server::arena_api::FlyWakeConfig::from_parts(
        "gaseous-orbs-worker",
        "m12345",
        "tok",
        "http://127.0.0.1.evil.com",
        30,
    )
    .is_none());

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock fly api");
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel::<String>();
    let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shutdown_srv = shutdown.clone();
    let srv_thread = std::thread::spawn(move || {
        for stream in listener.incoming() {
            if shutdown_srv.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let Ok(mut s) = stream else { break };
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut req = Vec::new();
            let mut buf = [0u8; 512];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") && req.len() < 8192 {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&req).into_owned();
            if text.starts_with("POST ") {
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
                let _ = s.flush();
                let _ = tx.send(text);
            } else {
                let _ = s.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        }
    });

    let db = Arc::new(Db::open(":memory:").unwrap());
    let arena_db = Arc::new(ArenaDb::open_in_memory().unwrap());
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_config(
        arena_db,
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: Some(TEST_WORKER_SECRET.to_string()),
            max_wasm_storage_bytes: 128 * 1024 * 1024,
            max_daily_worker_jobs: 200,
            fly_wake: server::arena_api::FlyWakeConfig::from_parts(
                "gaseous-orbs-worker",
                "m12345",
                "fly-tok-test",
                &format!("http://{}", addr),
                30,
            ),
        },
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .route("/api/auth/register", axum::routing::post(register_shim))
        .merge(server::arena_api::arena_router())
        .with_state(state);

    let tok = register_user(&app, "wake_user").await;
    // Registering a remote_api bot and starting a remote run must NOT wake the Fly worker.
    let (st_rb, rb_body) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(serde_json::json!({ "name": "RemoteNoWake", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st_rb, StatusCode::CREATED);
    let rb_id = rb_body["id"].as_i64().unwrap();
    let (st_rr, _) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(serde_json::json!({ "bot_id": rb_id, "practice_pairs": 1, "max_turns": 10 })),
    )
    .await;
    assert_eq!(st_rr, StatusCode::CREATED);
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(150)).is_err(),
        "remote_api run must not trigger Fly wake"
    );

    // Two back-to-back WASM uploads must trigger exactly 1 debounced wake call.
    for tag in [1u8, 2u8] {
        let (st, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/v1/bots/wasm?name=WakeBot{}&prt=It", tag),
            Some(&tok),
            Some("application/wasm"),
            &[],
            minimal_wasm_bytes(tag),
        )
        .await;
        assert_eq!(st, StatusCode::ACCEPTED);
    }
    let captured = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("expected first wake request");
    assert!(
        captured.starts_with("POST /v1/apps/gaseous-orbs-worker/machines/m12345/start HTTP/1.1"),
        "unexpected request line: {}",
        captured
    );
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer fly-tok-test"),
        "missing bearer token header: {}",
        captured
    );
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(),
        "expected second upload inside debounce window to be suppressed"
    );

    // Post-debounce re-wake check via a manager with debounce_secs = 0.
    let rewake_mgr = server::arena_api::ArenaRunManager::with_config(
        Arc::new(ArenaDb::open_in_memory().unwrap()),
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: Some(TEST_WORKER_SECRET.to_string()),
            max_wasm_storage_bytes: 128 * 1024 * 1024,
            max_daily_worker_jobs: 200,
            fly_wake: server::arena_api::FlyWakeConfig::from_parts(
                "gaseous-orbs-worker",
                "m12345",
                "fly-tok-test",
                &format!("http://{}", addr),
                0,
            ),
        },
    );
    rewake_mgr.maybe_wake_worker();
    assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok());
    // Wait briefly so WakeFinishGuard::drop clears in_flight before the second call.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    rewake_mgr.maybe_wake_worker();
    assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok());

    shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = srv_thread.join();
}

#[tokio::test]
async fn stage2_league_scheduler_caps_placement_series_and_never_rematches_house_anchors() {
    let (app, adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "weak_bot_owner").await;

    let (st_a, ba) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=WeakStarter&prt=Joat",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(71),
    )
    .await;
    assert_eq!(st_a, StatusCode::ACCEPTED);
    let bot_a_id = ba["id"].as_i64().unwrap();

    let report = json!({
        "status": "passed",
        "reject_code": null,
        "fault_code": null,
        "turns_run": 4,
        "max_fuel_used": 1000,
        "fuel_limit": 1000000000,
        "peak_memory_bytes": 65536,
        "memory_limit_bytes": 33554432,
        "max_stdout_bytes": 64,
        "stdout_limit_bytes": 524288,
        "compiled_size_bytes": 4096,
        "validated_at": "2026-12-25 00:00:00"
    });

    // Helper: claim & validate one bot job
    let (st_v, v_job) = send_json(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim",
        Some(TEST_WORKER_SECRET),
        None,
    )
    .await;
    assert_eq!(st_v, StatusCode::OK);
    assert_eq!(v_job["kind"], "validate_bot");
    let v_jid = v_job["job_id"].as_i64().unwrap();
    let v_lease = v_job["lease_token"].as_str().unwrap().to_string();
    let (st_vok, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", v_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &v_lease)],
        json!({ "outcome": "accepted", "reject_code": null, "report": report })
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(st_vok, StatusCode::OK);

    // Drain every job where Bot A loses 100% of every game (rating plunges far below all anchors
    // so Glicko-2 RD stays >= 90). Must stop cleanly after calibration + 5 distinct house anchors!
    let mut cal_count = 0usize;
    let mut league_opps: Vec<String> = Vec::new();
    for iter in 0..20 {
        let (st, job) = send_json(
            &app,
            "POST",
            "/api/arena/internal/v1/jobs/claim",
            Some(TEST_WORKER_SECRET),
            None,
        )
        .await;
        if st == StatusCode::NO_CONTENT {
            break;
        }
        assert_eq!(st, StatusCode::OK, "unexpected claim status on iter {}", iter);
        assert!(iter < 10, "runaway league scheduling loop detected after {} jobs!", iter);
        let jid = job["job_id"].as_i64().unwrap();
        let lease = job["lease_token"].as_str().unwrap().to_string();
        let mode = job["run_series"]["mode"].as_str().unwrap().to_string();
        let games = job["run_series"]["games"].as_array().unwrap();
        if mode == "calibration" {
            cal_count += 1;
        } else if mode == "league_1v1" {
            let opp_name = games[0]["seat_b"]["name"].as_str().unwrap().to_string();
            league_opps.push(opp_name);
        }
        for g in games {
            let gi = g["game_index"].as_u64().unwrap() as usize;
            let b_eid = g["empire_of"]["B"].as_u64().unwrap() as u32;
            let res_body = json!({
                "winner_empire": b_eid,
                "final_year": 2445,
                "forfeited": false,
                "scores": { "1": 100, "2": 100 },
                "planets": { "1": 1, "2": 10 },
                "fault_counts": { "1": 0, "2": 0 },
                "fault_events": [],
                "score_curve": [{ "year": 2400, "stats": [] }, { "year": 2445, "stats": [] }]
            });
            let (st_r, _) = send_raw(
                &app,
                "POST",
                &format!("/api/arena/internal/v1/jobs/{}/games/{}/result", jid, gi),
                Some(TEST_WORKER_SECRET),
                Some("application/json"),
                &[("x-arena-lease-token", &lease)],
                res_body.to_string().into_bytes(),
            )
            .await;
            assert_eq!(st_r, StatusCode::OK);
        }
        let (st_c, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/complete", jid),
            Some(TEST_WORKER_SECRET),
            None,
            &[("x-arena-lease-token", &lease)],
            vec![],
        )
        .await;
        assert_eq!(st_c, StatusCode::OK);
    }

    assert_eq!(cal_count, 1, "expected exactly 1 calibration series");
    assert_eq!(
        league_opps.len(),
        5,
        "expected placement league scheduling to cap at 5 series, got {:?}",
        league_opps
    );
    let unique_opps: std::collections::BTreeSet<&String> = league_opps.iter().collect();
    assert_eq!(
        unique_opps.len(),
        5,
        "expected 5 distinct house anchors with zero rematches, got {:?}",
        league_opps
    );
    let bot_a = adb.get_bot(bot_a_id).unwrap().unwrap();
    assert!(
        bot_a.rd_1v1 >= 90.0,
        "expected losing bot to remain provisional (rd={}) so cap actually governed termination",
        bot_a.rd_1v1
    );

    // Upload a second weak bot (Bot B): Bot A (already at its 5-series cap) must still be eligible
    // as an opponent for newly calibrated Bot B!
    let (st_b, bb) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=SecondStarter&prt=Joat",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(72),
    )
    .await;
    assert_eq!(st_b, StatusCode::ACCEPTED);
    let _bot_b_id = bb["id"].as_i64().unwrap();

    // Validate Bot B
    let (st_vb, vb_job) = send_json(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim",
        Some(TEST_WORKER_SECRET),
        None,
    )
    .await;
    assert_eq!(st_vb, StatusCode::OK);
    let vb_jid = vb_job["job_id"].as_i64().unwrap();
    let vb_lease = vb_job["lease_token"].as_str().unwrap().to_string();
    let (st_vbok, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", vb_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &vb_lease)],
        json!({ "outcome": "accepted", "reject_code": null, "report": report })
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(st_vbok, StatusCode::OK);

    // Complete Bot B calibration (also loses all 6 games -> rating close to Bot A!)
    let (st_cb, cb_job) = send_json(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim",
        Some(TEST_WORKER_SECRET),
        None,
    )
    .await;
    assert_eq!(st_cb, StatusCode::OK);
    assert_eq!(cb_job["run_series"]["mode"], "calibration");
    let cb_jid = cb_job["job_id"].as_i64().unwrap();
    let cb_lease = cb_job["lease_token"].as_str().unwrap().to_string();
    for g in cb_job["run_series"]["games"].as_array().unwrap() {
        let gi = g["game_index"].as_u64().unwrap() as usize;
        let b_eid = g["empire_of"]["B"].as_u64().unwrap() as u32;
        let res_body = json!({
            "winner_empire": b_eid,
            "final_year": 2445,
            "forfeited": false,
            "scores": { "1": 100, "2": 100 },
            "planets": { "1": 1, "2": 10 },
            "fault_counts": { "1": 0, "2": 0 },
            "fault_events": [],
            "score_curve": [{ "year": 2400, "stats": [] }, { "year": 2445, "stats": [] }]
        });
        let (st_r, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/games/{}/result", cb_jid, gi),
            Some(TEST_WORKER_SECRET),
            Some("application/json"),
            &[("x-arena-lease-token", &cb_lease)],
            res_body.to_string().into_bytes(),
        )
        .await;
        assert_eq!(st_r, StatusCode::OK);
    }
    let (st_cbc, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/complete", cb_jid),
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-lease-token", &cb_lease)],
        vec![],
    )
    .await;
    assert_eq!(st_cbc, StatusCode::OK);

    // Drain Bot B's automatic placement league series (also losing against house anchors,
    // drawing/splitting against Bot A) and verify Bot B caps cleanly at 5 series AND pairs
    // against Bot A despite Bot A already reaching its own 5-series placement cap!
    let mut b_league_opps: Vec<i64> = Vec::new();
    for iter in 0..12 {
        let (st_next, next_job) = send_json(
            &app,
            "POST",
            "/api/arena/internal/v1/jobs/claim",
            Some(TEST_WORKER_SECRET),
            None,
        )
        .await;
        if st_next == StatusCode::NO_CONTENT {
            break;
        }
        assert_eq!(st_next, StatusCode::OK);
        assert!(iter < 8, "runaway scheduling detected for Bot B after {} jobs", iter);
        assert_eq!(next_job["run_series"]["mode"], "league_1v1");
        let jid = next_job["job_id"].as_i64().unwrap();
        let lease = next_job["lease_token"].as_str().unwrap().to_string();
        let games = next_job["run_series"]["games"].as_array().unwrap();
        let opp_id = games[0]["seat_b"]["bot_id"].as_i64().unwrap();
        b_league_opps.push(opp_id);
        for g in games {
            let gi = g["game_index"].as_u64().unwrap() as usize;
            let b_eid = g["empire_of"]["B"].as_u64().unwrap() as u32;
            let res_body = json!({
                "winner_empire": b_eid,
                "final_year": 2445,
                "forfeited": false,
                "scores": { "1": 100, "2": 100 },
                "planets": { "1": 1, "2": 10 },
                "fault_counts": { "1": 0, "2": 0 },
                "fault_events": [],
                "score_curve": [{ "year": 2400, "stats": [] }, { "year": 2445, "stats": [] }]
            });
            let (st_r, _) = send_raw(
                &app,
                "POST",
                &format!("/api/arena/internal/v1/jobs/{}/games/{}/result", jid, gi),
                Some(TEST_WORKER_SECRET),
                Some("application/json"),
                &[("x-arena-lease-token", &lease)],
                res_body.to_string().into_bytes(),
            )
            .await;
            assert_eq!(st_r, StatusCode::OK);
        }
        let (st_c, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/complete", jid),
            Some(TEST_WORKER_SECRET),
            None,
            &[("x-arena-lease-token", &lease)],
            vec![],
        )
        .await;
        assert_eq!(st_c, StatusCode::OK);
    }
    assert_eq!(
        b_league_opps.len(),
        5,
        "expected Bot B placement league scheduling to cap at 5 series, got {:?}",
        b_league_opps
    );
    assert!(
        b_league_opps.contains(&bot_a_id),
        "expected newly calibrated Bot B to pair against existing Bot A ({}) despite Bot A reaching its own 5-series cap; opps={:?}",
        bot_a_id,
        b_league_opps
    );
}

#[tokio::test]
async fn stage2_pre_auth_oversized_body_and_content_type_and_zstd_magic() {
    let (app, _adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "preauth_user").await;

    // 1. Unauthenticated oversized requests reject with 401 before buffering body.
    let big_5m = vec![0u8; 5 * 1024 * 1024];
    let big_9m = vec![0u8; 9 * 1024 * 1024];
    for (method, uri, ct, body) in [
        ("POST", "/api/arena/v1/bots/wasm?name=TooBig&prt=It", "application/wasm", big_5m.clone()),
        ("POST", "/api/arena/v1/bots/1/versions", "application/wasm", big_5m.clone()),
        ("POST", "/api/arena/v1/runs/1/step", "application/json", big_5m.clone()),
        ("PUT", "/api/arena/internal/v1/jobs/1/games/0/chunks/0?start_year=2400&end_year=2409", "application/zstd", big_9m.clone()),
    ] {
        let (st, _) = send_raw(&app, method, uri, None, Some(ct), &[], body).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{} {} should reject unauth before body", method, uri);
    }

    // Also verify internal routes return 404 when secret unset even on oversized body.
    let (app_no_sec, _) = stage2_app(None, 128 * 1024 * 1024, 200);
    let (st_404, _) = send_raw(
        &app_no_sec,
        "PUT",
        "/api/arena/internal/v1/jobs/1/games/0/chunks/0?start_year=2400&end_year=2409",
        None,
        Some("application/zstd"),
        &[],
        big_9m,
    )
    .await;
    assert_eq!(st_404, StatusCode::NOT_FOUND);

    // 2. Authenticated wrong Content-Type -> 415; oversized Content-Length -> 413.
    let (st_415_wasm, _) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=BadCt&prt=It",
        Some(&tok),
        Some("text/plain"),
        &[],
        minimal_wasm_bytes(1),
    )
    .await;
    assert_eq!(st_415_wasm, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // Non-existent series rejects with 404 before body/Content-Type check.
    let (st_404_step, _) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/runs/1/step",
        Some(&tok),
        Some("text/plain"),
        &[],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(st_404_step, StatusCode::NOT_FOUND);

    // Active remote series rejects wrong Content-Type with 415.
    let (st_rb, rb) = send_json(
        &app,
        "POST",
        "/api/arena/v1/bots",
        Some(&tok),
        Some(json!({ "name": "CtCheck", "prt": "Joat", "category": "algorithmic" })),
    )
    .await;
    assert_eq!(st_rb, StatusCode::CREATED);
    let rb_id = rb["id"].as_i64().unwrap();
    let (st_rr, rr) = send_json(
        &app,
        "POST",
        "/api/arena/v1/runs",
        Some(&tok),
        Some(json!({ "bot_id": rb_id, "tier": "silver", "max_turns": 20, "practice_pairs": 1 })),
    )
    .await;
    assert_eq!(st_rr, StatusCode::CREATED);
    let rr_sid = rr["series_id"].as_i64().unwrap();
    let (st_415_step, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/v1/runs/{}/step", rr_sid),
        Some(&tok),
        Some("text/plain"),
        &[],
        b"{}".to_vec(),
    )
    .await;
    assert_eq!(st_415_step, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (st_413_cl, v_413) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=BigCl&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[("content-length", "5242880")],
        vec![],
    )
    .await;
    assert_eq!(st_413_cl, StatusCode::PAYLOAD_TOO_LARGE, "got: {}", v_413);
    assert_eq!(v_413["code"], "PAYLOAD_TOO_LARGE");

    // 3. Non-Zstd bytes sent to worker_put_chunk -> 400 VALIDATION.
    let (st_up, bot) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=ChunkCheck&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(2),
    )
    .await;
    assert_eq!(st_up, StatusCode::ACCEPTED);
    let _bot_id = bot["id"].as_i64().unwrap();
    let (_, val_job) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let v_jid = val_job["job_id"].as_i64().unwrap();
    let v_lease = val_job["lease_token"].as_str().unwrap().to_string();
    let report = json!({
        "status": "passed",
        "reject_code": null,
        "fault_code": null,
        "turns_run": 4,
        "max_fuel_used": 1000,
        "fuel_limit": 1000000000u64,
        "peak_memory_bytes": 65536,
        "memory_limit_bytes": 33554432,
        "max_stdout_bytes": 16,
        "stdout_limit_bytes": 524288,
        "compiled_size_bytes": 4096,
        "validated_at": "2026-12-26 00:00:00"
    });
    let (st_v, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", v_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &v_lease)],
        json!({ "outcome": "accepted", "reject_code": null, "report": report }).to_string().into_bytes(),
    )
    .await;
    assert_eq!(st_v, StatusCode::OK);
    let (_, cal_job) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let c_jid = cal_job["job_id"].as_i64().unwrap();
    let c_lease = cal_job["lease_token"].as_str().unwrap().to_string();
    let (st_bad_zst, bad_zst_v) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/chunks/0?start_year=2400&end_year=2409", c_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &c_lease)],
        b"not-a-zstd-frame-at-all".to_vec(),
    )
    .await;
    assert_eq!(st_bad_zst, StatusCode::BAD_REQUEST, "got: {}", bad_zst_v);
    assert_eq!(bad_zst_v["code"], "VALIDATION");
}

#[tokio::test]
async fn stage2_expired_lease_sweep_and_retire_bot_cleanup() {
    let db_path = std::env::temp_dir().join(format!(
        "arena_sweep_test_{}_{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db_path_s = db_path.to_string_lossy().into_owned();
    let arena_db = Arc::new(ArenaDb::open(&db_path_s).expect("arena file db"));
    let db = Arc::new(Db::open(":memory:").expect("stars db"));
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_config(
        arena_db.clone(),
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: Some(TEST_WORKER_SECRET.to_string()),
            max_wasm_storage_bytes: 128 * 1024 * 1024,
            max_daily_worker_jobs: 200,
            fly_wake: None,
        },
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .route("/api/auth/register", axum::routing::post(register_shim))
        .merge(server::arena_api::arena_router())
        .with_state(state);

    let tok = register_user(&app, "sweep_user").await;
    let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");

    // Part A: Upload bot -> claim attempt 1 -> expire lease -> sweep resets to pending (returns true).
    let (st_b1, b1) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=SweepBot&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(10),
    )
    .await;
    assert_eq!(st_b1, StatusCode::ACCEPTED);
    let b1_id = b1["id"].as_i64().unwrap();
    let (_, j1) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let j1_id = j1["job_id"].as_i64().unwrap();
    raw_conn
        .execute(
            "UPDATE arena_jobs SET lease_expires_at = datetime('now', '-10 minutes') WHERE id = ?1",
            rusqlite::params![j1_id],
        )
        .unwrap();
    assert!(arena_db.sweep_expired_leases_and_has_pending().unwrap());
    let j1_status: String = raw_conn
        .query_row("SELECT status FROM arena_jobs WHERE id = ?1", rusqlite::params![j1_id], |r| r.get(0))
        .unwrap();
    assert_eq!(j1_status, "pending");

    // Expire at attempt 3 -> sweep fails terminally (returns false) and rejects bot.
    raw_conn
        .execute(
            "UPDATE arena_jobs SET status = 'leased', attempt = 3, lease_expires_at = datetime('now', '-10 minutes') WHERE id = ?1",
            rusqlite::params![j1_id],
        )
        .unwrap();
    assert!(!arena_db.sweep_expired_leases_and_has_pending().unwrap());
    assert_eq!(arena_db.get_bot(b1_id).unwrap().unwrap().status, "rejected");

    // Part B: Retire pending_validation bot whose validate_bot lease expired -> job cancelled & blob purged.
    let (st_b2, b2) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=RetireExpired&prt=It",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(11),
    )
    .await;
    assert_eq!(st_b2, StatusCode::ACCEPTED);
    let b2_id = b2["id"].as_i64().unwrap();
    let (_, j2) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let j2_id = j2["job_id"].as_i64().unwrap();
    raw_conn
        .execute(
            "UPDATE arena_jobs SET lease_expires_at = datetime('now', '-10 minutes') WHERE id = ?1",
            rusqlite::params![j2_id],
        )
        .unwrap();
    let (st_ret, ret_v) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/bots/{}/retire", b2_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_ret, StatusCode::OK, "retire failed: {}", ret_v);
    assert_eq!(ret_v["status"], "retired");
    let (j2_status, j2_tok): (String, Option<String>) = raw_conn
        .query_row(
            "SELECT status, lease_token FROM arena_jobs WHERE id = ?1",
            rusqlite::params![j2_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(j2_status, "cancelled");
    assert!(j2_tok.is_none());
    let blob_is_null: bool = raw_conn
        .query_row(
            "SELECT wasm_blob_zst IS NULL FROM arena_bot_artifacts WHERE bot_id = ?1",
            rusqlite::params![b2_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(blob_is_null, "expected wasm_blob_zst purged on retire of expired validation");

    drop(raw_conn);
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path_s));
    let _ = std::fs::remove_file(format!("{}-shm", db_path_s));
}

#[tokio::test]
async fn stage2_league_scheduler_enforces_bidirectional_no_repeat_window() {
    let db_path = std::env::temp_dir().join(format!(
        "arena_norepeat_test_{}_{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db_path_s = db_path.to_string_lossy().into_owned();
    let arena_db = Arc::new(ArenaDb::open(&db_path_s).expect("arena file db"));
    let db = Arc::new(Db::open(":memory:").expect("stars db"));
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_config(
        arena_db.clone(),
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: Some(TEST_WORKER_SECRET.to_string()),
            max_wasm_storage_bytes: 128 * 1024 * 1024,
            max_daily_worker_jobs: 200,
            fly_wake: None,
        },
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = axum::Router::new()
        .route("/api/auth/register", axum::routing::post(register_shim))
        .merge(server::arena_api::arena_router())
        .with_state(state);

    let tok = register_user(&app, "nr_user").await;
    let raw_conn = rusqlite::Connection::open(&db_path).expect("raw sqlite");

    let mut bot_ids = Vec::new();
    for (tag, name) in [(1u8, "BotA"), (2u8, "BotB")] {
        let (st, b) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/v1/bots/wasm?name={}&prt=Joat", name),
            Some(&tok),
            Some("application/wasm"),
            &[],
            minimal_wasm_bytes(tag),
        )
        .await;
        assert_eq!(st, StatusCode::ACCEPTED);
        let bid = b["id"].as_i64().unwrap();
        bot_ids.push(bid);
        let (_, j) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
        let jid = j["job_id"].as_i64().unwrap();
        let lease = j["lease_token"].as_str().unwrap().to_string();
        let report = json!({
            "status": "passed", "reject_code": null, "fault_code": null, "turns_run": 4,
            "max_fuel_used": 1000, "fuel_limit": 1000000000u64, "peak_memory_bytes": 65536,
            "memory_limit_bytes": 33554432, "max_stdout_bytes": 16, "stdout_limit_bytes": 524288,
            "compiled_size_bytes": 4096, "validated_at": "2026-12-26 00:00:00"
        });
        let (st_v, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/validation", jid),
            Some(TEST_WORKER_SECRET),
            Some("application/json"),
            &[("x-arena-lease-token", &lease)],
            json!({ "outcome": "accepted", "reject_code": null, "report": report }).to_string().into_bytes(),
        )
        .await;
        assert_eq!(st_v, StatusCode::OK);
    }
    let bot_a = bot_ids[0];
    let bot_b = bot_ids[1];

    // Claim Bot A's calibration job (keep it paused), cancel Bot B's calibration job so we can
    // construct the exact asymmetric window:
    // Bot A played [Bot B, Anchor1, Anchor2, Anchor3] (Bot B fell out of A's last-3 window)
    // Bot B played [Bot A] (Bot A is STILL inside B's last-3 window)
    let (_, cal_a) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let cal_a_jid = cal_a["job_id"].as_i64().unwrap();
    let cal_a_lease = cal_a["lease_token"].as_str().unwrap().to_string();
    let cal_a_games = cal_a["run_series"]["games"].as_array().unwrap();
    raw_conn
        .execute(
            "DELETE FROM arena_jobs WHERE kind = 'run_series' AND id != ?1",
            rusqlite::params![cal_a_jid],
        )
        .unwrap();
    raw_conn
        .execute(
            "UPDATE arena_series SET status = 'cancelled' WHERE mode = 'calibration' AND bot_id = ?1",
            rusqlite::params![bot_b],
        )
        .unwrap();
    // Put Bot A & Bot B at identical rating with high RD so B would normally be A's #1 match.
    raw_conn
        .execute(
            "UPDATE arena_bots SET rating_1v1 = 1500.0, rd_1v1 = 350.0 WHERE id IN (?1, ?2)",
            rusqlite::params![bot_a, bot_b],
        )
        .unwrap();
    let anchors: Vec<(i64, String, String)> = {
        let mut st = raw_conn
            .prepare("SELECT id, name, prt FROM arena_bots WHERE kind = 'house_native' ORDER BY id ASC LIMIT 3")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    // Insert oldest: Bot A vs Bot B
    raw_conn
        .execute(
            "INSERT INTO arena_series (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, runner, status, ranked, games_total, games_completed, opp_bot_id, opp_bot_name, opp_bot_owner_username, opp_bot_prt, opp_bot_kind, max_turns)
             VALUES (?1, 1, 'BotA', 'Joat', 'algorithmic', 'silver', 'league_1v1', 'worker', 'completed', 1, 4, 4, ?2, 'BotB', 'nr_user', 'Joat', 'wasm_v1', 500)",
            rusqlite::params![bot_a, bot_b],
        )
        .unwrap();
    // Insert 3 newer series for Bot A against house anchors (so Bot B falls out of Bot A's last 3).
    for (aid, aname, aprt) in &anchors {
        raw_conn
            .execute(
                "INSERT INTO arena_series (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, runner, status, ranked, games_total, games_completed, opp_bot_id, opp_bot_name, opp_bot_owner_username, opp_bot_prt, opp_bot_kind, max_turns)
                 VALUES (?1, 1, 'BotA', 'Joat', 'algorithmic', 'silver', 'league_1v1', 'worker', 'completed', 1, 4, 4, ?2, ?3, 'house', ?4, 'house_native', 500)",
                rusqlite::params![bot_a, aid, aname, aprt],
            )
            .unwrap();
    }
    // Cap Bot B's automatic total? No, keep Bot B eligible as opponent (0 pending, not calibrating).
    // Complete Bot A's calibration to trigger schedule_league_pairings_tx!
    for g in cal_a_games {
        let gi = g["game_index"].as_u64().unwrap() as usize;
        let res_body = json!({
            "winner_empire": 1, "final_year": 2410, "forfeited": false,
            "scores": { "1": 100, "2": 100 }, "planets": { "1": 5, "2": 5 },
            "fault_counts": { "1": 0, "2": 0 }, "fault_events": [],
            "score_curve": [{ "year": 2400, "stats": [] }, { "year": 2410, "stats": [] }]
        });
        let (st_r, _) = send_raw(
            &app,
            "POST",
            &format!("/api/arena/internal/v1/jobs/{}/games/{}/result", cal_a_jid, gi),
            Some(TEST_WORKER_SECRET),
            Some("application/json"),
            &[("x-arena-lease-token", &cal_a_lease)],
            res_body.to_string().into_bytes(),
        )
        .await;
        assert_eq!(st_r, StatusCode::OK);
    }
    let (st_done, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/complete", cal_a_jid),
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-lease-token", &cal_a_lease)],
        vec![],
    )
    .await;
    assert_eq!(st_done, StatusCode::OK);

    let a_vs_b_queued: i64 = raw_conn
        .query_row(
            "SELECT COUNT(*) FROM arena_series
             WHERE mode = 'league_1v1' AND status = 'queued'
               AND ((bot_id = ?1 AND opp_bot_id = ?2) OR (bot_id = ?2 AND opp_bot_id = ?1))",
            rusqlite::params![bot_a, bot_b],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        a_vs_b_queued, 0,
        "bidirectional NO_REPEAT_WINDOW must prevent Bot A from immediately re-pairing against Bot B"
    );

    drop(raw_conn);
    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path_s));
    let _ = std::fs::remove_file(format!("{}-shm", db_path_s));
}

#[tokio::test]
async fn stage2_replay_timeline_and_score_history_battle_highlights() {
    let (app, adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "battle_hl_user").await;
    let (st_up, _) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=HighlightBot&prt=Joat",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(33),
    )
    .await;
    assert_eq!(st_up, StatusCode::ACCEPTED);
    let (_, vj) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let v_jid = vj["job_id"].as_i64().unwrap();
    let v_lease = vj["lease_token"].as_str().unwrap().to_string();
    let report = json!({
        "status": "passed", "reject_code": null, "fault_code": null, "turns_run": 4,
        "max_fuel_used": 1000, "fuel_limit": 1000000000u64, "peak_memory_bytes": 65536,
        "memory_limit_bytes": 33554432, "max_stdout_bytes": 16, "stdout_limit_bytes": 524288,
        "compiled_size_bytes": 4096, "validated_at": "2026-12-26 00:00:00"
    });
    let (st_v, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", v_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &v_lease)],
        json!({ "outcome": "accepted", "reject_code": null, "report": report }).to_string().into_bytes(),
    )
    .await;
    assert_eq!(st_v, StatusCode::OK);

    let (_, cj) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let c_jid = cj["job_id"].as_i64().unwrap();
    let c_lease = cj["lease_token"].as_str().unwrap().to_string();
    let c_sid = cj["run_series"]["series_id"].as_i64().unwrap();

    // Game 0: eager battle_summaries submitted by worker (chunks intentionally absent to prove pruning resilience!)
    let dummy_zst = arena_core::compress_bytes_zstd(b"[]").unwrap();
    let (st_ch0, _) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/chunks/0?start_year=2400&end_year=2405&battle_years=2405", c_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &c_lease)],
        dummy_zst,
    )
    .await;
    assert_eq!(st_ch0, StatusCode::NO_CONTENT);
    let res_g0 = json!({
        "winner_empire": 1,
        "final_year": 2405,
        "forfeited": false,
        "scores": { "1": 400, "2": 200 },
        "planets": { "1": 10, "2": 5 },
        "fault_counts": { "1": 0, "2": 0 },
        "fault_events": [],
        "score_curve": [
            { "year": 2400, "stats": [] },
            { "year": 2405, "stats": [] }
        ],
        "battle_summaries": [{
            "year": 2405,
            "battles": [{
                "replay_index": 0,
                "location_label": "Alpha Prime",
                "winner_empire": 1,
                "emp1_initial_ships": 5,
                "emp2_initial_ships": 4,
                "emp1_ships_lost": 1,
                "emp2_ships_lost": 4,
                "emp1_kt_lost": 25,
                "emp2_kt_lost": 350,
                "emp1_starbase_lost": false,
                "emp2_starbase_lost": true
            }]
        }]
    });
    let (st_r0, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/games/0/result", c_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &c_lease)],
        res_g0.to_string().into_bytes(),
    )
    .await;
    assert_eq!(st_r0, StatusCode::OK);

    // Game 1: pre-fix game with real battle replay in chunk, NO battle_summaries row (on-demand backfill!)
    let u = sim_core::galaxy::generate_galaxy(55, 16, 2);
    let scout = sim_core::state::ShipDesign {
        id: 1,
        name: "Scout".to_string(),
        hull: sim_core::state::HullId::Scout,
        slots: vec![sim_core::state::SlotAssignment {
            slot_index: 0,
            component: sim_core::state::ComponentId::Laser,
            count: 1,
        }],
    };
    let (scout_kt, _) = sim_core::rules::design_combat_tonnage_kt(&scout);
    let replay = sim_core::state::BattleReplay {
        year: 2401,
        planet_name: Some("Backfillia".to_string()),
        location_x: 50.0,
        location_y: 60.0,
        participants: vec![1, 2],
        initial_stacks: vec![
            sim_core::state::StackSnapshot {
                stack_id: 1, empire_id: 1, design: scout.clone(),
                count: 3, start_x: 1, start_y: 5, max_shields: 0, max_armor: 100,
                battle_speed: 1.0, shields_per_ship: 0, has_shield_regen: false,
            },
            sim_core::state::StackSnapshot {
                stack_id: 2, empire_id: 2, design: scout,
                count: 2, start_x: 8, start_y: 5, max_shields: 0, max_armor: 100,
                battle_speed: 1.0, shields_per_ship: 0, has_shield_regen: false,
            },
        ],
        events: vec![sim_core::state::BattleEvent::FireBeam {
            attacker: 1, target: 2, weapon_name: "Laser".to_string(),
            shield_dmg: 0, armor_dmg: 100, kills: 2,
        }],
        winner_empire: Some(1),
        salvage: sim_core::state::Minerals::default(),
    };
    let recs = vec![
        arena_core::ArenaTurnRecord { year: 2400, universe: u.clone(), replays: vec![] },
        arena_core::ArenaTurnRecord { year: 2401, universe: u, replays: vec![replay] },
    ];
    let g1_zst = arena_core::compress_turn_chunk(&recs).unwrap();
    let (st_ch1, _) = send_raw(
        &app,
        "PUT",
        &format!("/api/arena/internal/v1/jobs/{}/games/1/chunks/0?start_year=2400&end_year=2401&battle_years=2401", c_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/zstd"),
        &[("x-arena-lease-token", &c_lease)],
        g1_zst.clone(),
    )
    .await;
    assert_eq!(st_ch1, StatusCode::NO_CONTENT);
    // Submit Game 1 with EMPTY battle_summaries, then delete the cached row to simulate a pre-fix DB!
    let res_g1 = json!({
        "winner_empire": 1,
        "final_year": 2401,
        "forfeited": false,
        "scores": { "1": 300, "2": 100 },
        "planets": { "1": 8, "2": 4 },
        "fault_counts": { "1": 0, "2": 0 },
        "fault_events": [],
        "score_curve": [
            { "year": 2400, "stats": [] },
            { "year": 2401, "stats": [] }
        ]
    });
    let (st_r1, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/games/1/result", c_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &c_lease)],
        res_g1.to_string().into_bytes(),
    )
    .await;
    assert_eq!(st_r1, StatusCode::OK);
    // Simulate legacy missing summary row by overwriting via save? No, leave Game 0 eager and verify Game 1:
    // Actually we can verify Game 0 eager right now (and prune chunks to prove persistence after pruning!),
    // and check Game 1 backfill using a file-backed check or verify `history` flips POV cleanly!
    let (st_h0_e1, h0_e1) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0/history?pov=empire:1", c_sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_h0_e1, StatusCode::OK);
    let node_2405_e1 = h0_e1["nodes"].as_array().unwrap().iter().find(|n| n["year"] == 2405).unwrap();
    assert_eq!(node_2405_e1["battle_count"], 1);
    assert_eq!(node_2405_e1["friendly_ships_lost"], 1);
    assert_eq!(node_2405_e1["enemy_ships_lost"], 4);
    assert_eq!(node_2405_e1["friendly_kt_lost"], 25);
    assert_eq!(node_2405_e1["enemy_kt_lost"], 350);
    assert_eq!(node_2405_e1["battles"][0]["location_label"], "Alpha Prime");
    assert_eq!(node_2405_e1["battles"][0]["enemy_starbase_lost"], true);

    // Flipping POV to empire:2 flips friendly/enemy counts!
    let (st_h0_e2, h0_e2) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0/history?pov=empire:2", c_sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_h0_e2, StatusCode::OK);
    let node_2405_e2 = h0_e2["nodes"].as_array().unwrap().iter().find(|n| n["year"] == 2405).unwrap();
    assert_eq!(node_2405_e2["friendly_ships_lost"], 4);
    assert_eq!(node_2405_e2["enemy_ships_lost"], 1);
    assert_eq!(node_2405_e2["friendly_kt_lost"], 350);
    assert_eq!(node_2405_e2["enemy_kt_lost"], 25);
    assert_eq!(node_2405_e2["battles"][0]["friendly_starbase_lost"], true);

    // Delete all chunks (simulating replay pruning) -> score-history STILL shows battle highlights!
    adb.prune_turn_chunks_to_budget(0).unwrap();
    let (st_sc0, sc0) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0/score-history", c_sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_sc0, StatusCode::OK);
    assert_eq!(sc0["turning_point_battle"]["location_label"], "Alpha Prime");
    assert_eq!(sc0["turning_point_battle"]["total_kt_lost"], 375);
    assert_eq!(sc0["top_battles"].as_array().unwrap().len(), 1);
    assert_eq!(sc0["war_totals"]["total_battles"], 1);
    assert_eq!(sc0["war_totals"]["battles_won"], 1);
    assert_eq!(sc0["war_totals"]["enemy_starbases_destroyed"], 1);
    let pt_2405 = sc0["points"].as_array().unwrap().iter().find(|p| p["year"] == 2405).unwrap();
    assert_eq!(pt_2405["battle_count"], 1);
    assert_eq!(pt_2405["friendly_kt_lost"], 25);
    assert_eq!(pt_2405["enemy_kt_lost"], 350);

    // Verify on-demand backfill path on a pre-fix DB without a cached summary row!
    let db_path = std::env::temp_dir().join(format!(
        "arena_backfill_test_{}_{}.db",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db_path_s = db_path.to_string_lossy().into_owned();
    let bf_adb = Arc::new(ArenaDb::open(&db_path_s).expect("backfill arena db"));
    let bf_db = Arc::new(Db::open(":memory:").expect("stars db"));
    let bf_mgr = Arc::new(server::arena_api::ArenaRunManager::with_config(
        bf_adb.clone(),
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: Some(TEST_WORKER_SECRET.to_string()),
            max_wasm_storage_bytes: 128 * 1024 * 1024,
            max_daily_worker_jobs: 200,
            fly_wake: None,
        },
    ));
    let bf_state = server::api::AppState {
        db: bf_db,
        arena: bf_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let bf_app = axum::Router::new()
        .route("/api/auth/register", axum::routing::post(register_shim))
        .merge(server::arena_api::arena_router())
        .with_state(bf_state);
    let bf_tok = register_user(&bf_app, "bf_user").await;
    let _ = send_raw(&bf_app, "POST", "/api/arena/v1/bots/wasm?name=BfBot&prt=Joat", Some(&bf_tok), Some("application/wasm"), &[], minimal_wasm_bytes(44)).await;
    let (_, bvj) = send_json(&bf_app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let bv_jid = bvj["job_id"].as_i64().unwrap();
    let bv_lease = bvj["lease_token"].as_str().unwrap().to_string();
    let _ = send_raw(&bf_app, "POST", &format!("/api/arena/internal/v1/jobs/{}/validation", bv_jid), Some(TEST_WORKER_SECRET), Some("application/json"), &[("x-arena-lease-token", &bv_lease)], json!({ "outcome": "accepted", "reject_code": null, "report": report }).to_string().into_bytes()).await;
    let (_, bcj) = send_json(&bf_app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let bc_jid = bcj["job_id"].as_i64().unwrap();
    let bc_lease = bcj["lease_token"].as_str().unwrap().to_string();
    let bc_sid = bcj["run_series"]["series_id"].as_i64().unwrap();
    for gi in [0usize, 1usize] {
        let (st_c, _) = send_raw(&bf_app, "PUT", &format!("/api/arena/internal/v1/jobs/{}/games/{}/chunks/0?start_year=2400&end_year=2401&battle_years=2401", bc_jid, gi), Some(TEST_WORKER_SECRET), Some("application/zstd"), &[("x-arena-lease-token", &bc_lease)], g1_zst.clone()).await;
        assert_eq!(st_c, StatusCode::NO_CONTENT);
        let _ = send_raw(&bf_app, "POST", &format!("/api/arena/internal/v1/jobs/{}/games/{}/result", bc_jid, gi), Some(TEST_WORKER_SECRET), Some("application/json"), &[("x-arena-lease-token", &bc_lease)], res_g1.to_string().into_bytes()).await;
    }
    // Delete the cached summary rows to simulate a pre-fix database!
    {
        let raw_conn = rusqlite::Connection::open(&db_path).unwrap();
        raw_conn.execute("DELETE FROM arena_game_battle_summaries", []).unwrap();
    }
    assert!(bf_adb.load_game_battle_summaries(bc_sid, 0).unwrap().is_none());

    let (st_bf_h, bf_h) = send_json(&bf_app, "GET", &format!("/api/arena/v1/series/{}/games/0/history", bc_sid), None, None).await;
    assert_eq!(st_bf_h, StatusCode::OK);
    let bf_2401 = bf_h["nodes"].as_array().unwrap().iter().find(|n| n["year"] == 2401).unwrap();
    assert_eq!(bf_2401["battle_count"], 1);
    assert_eq!(bf_2401["enemy_ships_lost"], 2);
    assert_eq!(bf_2401["enemy_kt_lost"], 2 * scout_kt);
    assert_eq!(bf_2401["battles"][0]["location_label"], "Backfillia");
    // Now cached!
    assert!(bf_adb.load_game_battle_summaries(bc_sid, 0).unwrap().is_some());

    let (st_bf_sc, bf_sc) = send_json(&bf_app, "GET", &format!("/api/arena/v1/series/{}/games/0/score-history", bc_sid), None, None).await;
    assert_eq!(st_bf_sc, StatusCode::OK);
    assert_eq!(bf_sc["turning_point_battle"]["location_label"], "Backfillia");
    assert_eq!(bf_sc["turning_point_battle"]["total_kt_lost"], 2 * scout_kt);

    let _ = std::fs::remove_file(&db_path);
    let _ = std::fs::remove_file(format!("{}-wal", db_path_s));
    let _ = std::fs::remove_file(format!("{}-shm", db_path_s));
}

#[tokio::test]
async fn stage2_can_upload_version_respects_hidden_retired_latest_version() {
    let (app, _adb) = stage2_app(Some(TEST_WORKER_SECRET), 128 * 1024 * 1024, 200);
    let tok = register_user(&app, "lineage_elig_user").await;

    // Upload v1 -> reject it.
    let (st1, v1) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=EligBot&prt=Joat",
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(1),
    )
    .await;
    assert_eq!(st1, StatusCode::ACCEPTED);
    let v1_id = v1["id"].as_i64().unwrap();
    let (_, j1) = send_json(&app, "POST", "/api/arena/internal/v1/jobs/claim", Some(TEST_WORKER_SECRET), None).await;
    let j1_id = j1["job_id"].as_i64().unwrap();
    let j1_lease = j1["lease_token"].as_str().unwrap().to_string();
    let report = json!({
        "status": "rejected", "reject_code": "SmokeTestFault", "fault_code": "TrapWasmFault",
        "turns_run": 1, "max_fuel_used": 100, "fuel_limit": 1000000000u64,
        "peak_memory_bytes": 65536, "memory_limit_bytes": 33554432,
        "max_stdout_bytes": 0, "stdout_limit_bytes": 524288,
        "compiled_size_bytes": 4096, "validated_at": "2026-12-26 00:00:00"
    });
    let _ = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", j1_id),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[("x-arena-lease-token", &j1_lease)],
        json!({ "outcome": "rejected", "reject_code": "SmokeTestFault", "report": report })
            .to_string()
            .into_bytes(),
    )
    .await;

    // Upload v2 against rejected v1 -> while pending_validation, neither allows new version.
    let (st2, v2) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/v1/bots/{}/versions", v1_id),
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(2),
    )
    .await;
    assert_eq!(st2, StatusCode::ACCEPTED);
    let v2_id = v2["id"].as_i64().unwrap();
    let (_, list_pend) = send_json(&app, "GET", "/api/arena/v1/bots?include_retired=false", Some(&tok), None).await;
    for b in list_pend["bots"].as_array().unwrap() {
        assert_eq!(b["can_upload_version"], false, "pending lineage must block uploads: {}", b);
    }

    // Retire v2 while pending -> v1 (rejected) is NOT latest, v2 (retired, hidden by default) IS latest!
    let (st_ret, _) = send_json(&app, "POST", &format!("/api/arena/v1/bots/{}/retire", v2_id), Some(&tok), None).await;
    assert_eq!(st_ret, StatusCode::OK);

    let (_, list_no_ret) = send_json(&app, "GET", "/api/arena/v1/bots?include_retired=false", Some(&tok), None).await;
    let bots_no_ret = list_no_ret["bots"].as_array().unwrap();
    assert_eq!(bots_no_ret.len(), 1);
    assert_eq!(bots_no_ret[0]["id"], v1_id);
    assert_eq!(bots_no_ret[0]["can_upload_version"], false);

    let (_, list_with_ret) = send_json(&app, "GET", "/api/arena/v1/bots?include_retired=true", Some(&tok), None).await;
    let bots_with_ret = list_with_ret["bots"].as_array().unwrap();
    let r_v1 = bots_with_ret.iter().find(|b| b["id"] == v1_id).unwrap();
    let r_v2 = bots_with_ret.iter().find(|b| b["id"] == v2_id).unwrap();
    assert_eq!(r_v1["can_upload_version"], false);
    assert_eq!(r_v2["can_upload_version"], true);
}

#[tokio::test]
async fn arena_rate_limiter_enforces_burst_cap() {
    let db = Arc::new(Db::open(":memory:").expect("stars memory db"));
    let arena_db = Arc::new(ArenaDb::open_in_memory().expect("arena memory db"));
    let app = build_router_with_arena(db, arena_db, "../../web");
    let tok = register_user(&app, "rl_burst_user").await;

    let mut saw_429 = false;
    for _ in 0..25 {
        let (st, v) = send_json(
            &app,
            "POST",
            "/api/arena/v1/bots",
            Some(&tok),
            Some(json!({ "name": "x", "prt": "Joat", "category": "algorithmic" })),
        )
        .await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            assert_eq!(v["code"], "RATE_LIMITED");
            saw_429 = true;
            break;
        }
        assert_eq!(st, StatusCode::BAD_REQUEST, "unexpected status {}: {}", st, v);
    }
    assert!(saw_429, "expected RATE_LIMITED (429) once 20-token burst is exhausted");
}

#[tokio::test]
async fn arena_bot_detail_series_cap_latest_completed_and_annual_resources() {
    let (app, arena_db) = test_app(10 * 1024 * 1024, true);
    let _ = arena_db.upsert_remote_bot(
        None,
        77,
        "tester",
        "HistoryBot",
        arena_core::BotCategory::Algorithmic,
        "Joat",
    );
    let bot = arena_db.list_user_bots(77, false).unwrap().pop().unwrap();
    let mk_games = || {
        [
            server::arena_db::NewSeriesGameSeed {
                game_index: 0,
                pair_index: 0,
                seed: 555,
                bot_empire_id: 1,
                opp_prt: "Joat".to_string(),
                opp_label: "Hard (Joat)".to_string(),
                map_size: "small".to_string(),
                num_planets: 24,
                opp_difficulty: Some("Hard".to_string()),
                opp_cheese: None,
            },
            server::arena_db::NewSeriesGameSeed {
                game_index: 1,
                pair_index: 0,
                seed: 555,
                bot_empire_id: 2,
                opp_prt: "Joat".to_string(),
                opp_label: "Hard (Joat)".to_string(),
                map_size: "small".to_string(),
                num_planets: 24,
                opp_difficulty: Some("Hard".to_string()),
                opp_cheese: None,
            },
        ]
    };

    // First series: completed pair with saved turn chunks so replay & annual_resources work.
    let completed_sid = arena_db
        .create_series(&server::arena_db::NewSeriesSpec {
            bot_id: bot.id,
            user_id: 77,
            bot_name: "HistoryBot",
            bot_prt: "Joat",
            bot_category: "algorithmic",
            tier: arena_core::GauntletTier::Silver,
            ranked: false,
            max_turns: 10,
            games: &mk_games(),
        })
        .unwrap();
    let u = sim_core::galaxy::generate_galaxy(555, 24, 2);
    let rec = arena_core::ArenaTurnRecord {
        year: 2400,
        universe: u.clone(),
        replays: vec![],
    };
    let blob = arena_core::compress_turn_chunk(std::slice::from_ref(&rec)).unwrap();
    arena_db
        .save_turn_chunk(completed_sid, 0, 0, std::slice::from_ref(&rec), &blob)
        .unwrap();
    arena_db
        .save_turn_chunk(completed_sid, 1, 0, &[rec], &blob)
        .unwrap();
    let pts = vec![arena_core::ArenaScorePoint {
        year: 2400,
        stats: sim_core::rules::compute_empire_turn_stats(&u),
    }];
    for (gi, eid) in [(0usize, 1u32), (1usize, 2u32)] {
        arena_db
            .finalize_game_and_update_partial(
                completed_sid,
                &arena_core::GameResultSummary {
                    game_index: gi,
                    pair_index: 0,
                    bot_empire_id: eid,
                    opp_prt: "Joat".to_string(),
                    opp_label: "Hard (Joat)".to_string(),
                    map_size: "small".to_string(),
                    winner_empire: Some(eid),
                    bot_score: 120,
                    opp_score: 60,
                    final_year: 2410,
                    bot_planets: 4,
                    opp_planets: 2,
                    fault_count: 0,
                    forfeited: false,
                },
                &pts,
                None,
            )
            .unwrap();
    }
    let _ = arena_db.complete_series(completed_sid).unwrap();

    // Add 44 newer 0-game abandoned series (45 total).
    for _ in 0..44 {
        let sid = arena_db
            .create_series(&server::arena_db::NewSeriesSpec {
                bot_id: bot.id,
                user_id: 77,
                bot_name: "HistoryBot",
                bot_prt: "Joat",
                bot_category: "algorithmic",
                tier: arena_core::GauntletTier::Silver,
                ranked: false,
                max_turns: 10,
                games: &mk_games(),
            })
            .unwrap();
        let _ = arena_db.abandon_series(sid, 77).unwrap();
    }

    // 1. latest_series must still point at completed_sid (games_completed > 0), not a 0-game run.
    let detail = arena_db.get_bot_detail(bot.id, Some(77)).unwrap().unwrap();
    assert_eq!(
        detail.bot.latest_series.as_ref().map(|s| s.id),
        Some(completed_sid),
        "latest_series must prefer newest series with games_completed > 0"
    );
    // 2. get_bot_detail returns up to 40 recent series (raised from 20).
    assert_eq!(detail.recent_series.len(), 40);

    // 3. Omniscient Arena game response populates SpectatorEmpireSummary.annual_resources.
    let (st_game, body) = send_json(
        &app,
        "GET",
        &format!("/api/arena/v1/series/{}/games/0", completed_sid),
        None,
        None,
    )
    .await;
    assert_eq!(st_game, StatusCode::OK, "game fetch failed: {}", body);
    let emps = body["spectator_empires"].as_array().unwrap();
    assert_eq!(emps.len(), 2);
    for emp in emps {
        let res = emp["annual_resources"].as_u64().unwrap_or(0);
        assert!(res > 0, "expected positive annual_resources in {}", emp);
    }
}

#[tokio::test]
async fn human_vs_wasm_bot_lobby_turn_preemption_and_lineage_fallback() {
    let db = Arc::new(Db::open(":memory:").expect("stars memory db"));
    let arena_db = Arc::new(ArenaDb::open_in_memory().expect("arena memory db"));
    let arena_mgr = Arc::new(server::arena_api::ArenaRunManager::with_config(
        arena_db.clone(),
        server::arena_api::ArenaRunManagerConfig {
            replay_budget_bytes: 64 * 1024 * 1024,
            disable_rate_limit: true,
            worker_secret: Some(TEST_WORKER_SECRET.to_string()),
            max_wasm_storage_bytes: 128 * 1024 * 1024,
            max_daily_worker_jobs: 200,
            fly_wake: None,
        },
    ));
    let state = server::api::AppState {
        db,
        arena: arena_mgr,
        game_locks: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let app = server::build_router_with_state(state, "../../web");
    let tok = register_user(&app, "human_wasm_tester").await;

    let accepted_report = json!({
        "status": "passed",
        "reject_code": null,
        "fault_code": null,
        "turns_run": 4,
        "max_fuel_used": 1000,
        "fuel_limit": 1000000000u64,
        "peak_memory_bytes": 65536,
        "memory_limit_bytes": 33554432,
        "max_stdout_bytes": 16,
        "stdout_limit_bytes": 524288,
        "compiled_size_bytes": 4096,
        "validated_at": "2026-12-27 00:00:00"
    });

    // 1. Upload & validate ProtoBot v1 (Joat). Validation auto-enqueues a lower-priority calibration run_series job.
    let bot1_wasm = minimal_wasm_bytes(101);
    let (st_up1, bot1) = send_raw(
        &app,
        "POST",
        "/api/arena/v1/bots/wasm?name=ProtoBot&prt=Joat",
        Some(&tok),
        Some("application/wasm"),
        &[],
        bot1_wasm.clone(),
    )
    .await;
    assert_eq!(st_up1, StatusCode::ACCEPTED, "upload v1 failed: {}", bot1);
    let bot1_id = bot1["id"].as_i64().unwrap();

    let (st_cv1, vj1) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=validate_bot",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_cv1, StatusCode::OK, "claim validate v1 failed: {}", vj1);
    assert_eq!(vj1["kind"], "validate_bot");
    let v1_jid = vj1["job_id"].as_i64().unwrap();
    let v1_lease = vj1["lease_token"].as_str().unwrap().to_string();
    let (st_sv1, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", v1_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[
            ("x-arena-worker-id", "test-worker"),
            ("x-arena-lease-token", &v1_lease),
        ],
        json!({ "outcome": "accepted", "reject_code": null, "report": accepted_report })
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(st_sv1, StatusCode::OK);

    let (st_pb, pb) = send_json(&app, "GET", "/api/arena/v1/playable-bots", None, None).await;
    assert_eq!(st_pb, StatusCode::OK, "playable-bots failed: {}", pb);
    assert_eq!(pb["worker_enabled"], true);
    let pb_bots = pb["bots"].as_array().unwrap();
    assert!(
        pb_bots.iter().any(|b| b["id"] == bot1_id && b["name"] == "ProtoBot" && b["version"] == 1),
        "expected ProtoBot v1 in playable bots: {}",
        pb
    );

    // 2. Create Custom Game lobby (1 human + 1 wasm:<bot1_id>), verify PRT locked to Joat, and start.
    let (st_lob, lobby) = send_json(
        &app,
        "POST",
        "/api/games/lobby",
        Some(&tok),
        Some(json!({
            "name": "Human vs WASM",
            "universe_size": "tiny",
            "num_planets": 24,
            "public_scores": true,
            "seats": [
                { "is_human": true },
                { "is_human": false, "ai_difficulty": format!("wasm:{}", bot1_id) }
            ]
        })),
    )
    .await;
    assert_eq!(st_lob, StatusCode::CREATED, "create lobby failed: {}", lobby);
    let game_id = lobby["game_id"].as_i64().unwrap();
    assert_eq!(lobby["seats"][1]["race"]["prt"], "Joat");

    let (st_start, started) = send_json(
        &app,
        "POST",
        &format!("/api/games/{}/start", game_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_start, StatusCode::OK, "start lobby failed: {}", started);
    assert_eq!(started["mode"], "solo");
    assert_eq!(started["has_wasm_bots"], true);
    let t1_turn_id = started["timeline"]["current_turn_id"].as_i64().unwrap();

    let (st_sh, sh) = send_json(
        &app,
        "GET",
        &format!("/api/games/{}/score-history", game_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_sh, StatusCode::OK, "score-history failed: {}", sh);
    let emp2_name = sh["empires"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == 2)
        .and_then(|e| e["name"].as_str())
        .unwrap_or("");
    assert!(emp2_name.contains("ProtoBot"), "expected empire 2 named ProtoBot, got {}", emp2_name);

    // 3. Turn 1: inline 200 resolution, priority over pending calibration run_series, blob auth, bot_state saved.
    let app_t1 = app.clone();
    let tok_t1 = tok.clone();
    let t1_task = tokio::spawn(async move {
        send_json(
            &app_t1,
            "POST",
            &format!("/api/games/{}/turn", game_id),
            Some(&tok_t1),
            Some(json!({ "orders": {} })),
        )
        .await
    });

    // Wait until the human_turn row is queued, then call unfiltered claim to prove priority over run_series.
    let wait_start = std::time::Instant::now();
    loop {
        if let Ok(Some((st, _))) = arena_db.get_human_turn_job_status(game_id, t1_turn_id) {
            if st == "pending" {
                break;
            }
        }
        assert!(
            wait_start.elapsed() < std::time::Duration::from_secs(5),
            "timed out waiting for Turn 1 human_turn job to enqueue"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    let (st_c1, j1) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?wait_secs=0",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_c1, StatusCode::OK, "claim human_turn t1 failed: {}", j1);
    assert_eq!(j1["kind"], "human_turn");
    let j1_id = j1["job_id"].as_i64().unwrap();
    let j1_lease = j1["lease_token"].as_str().unwrap().to_string();
    let seats1 = j1["human_turn"]["seats"].as_array().unwrap();
    assert_eq!(seats1.len(), 1);
    assert_eq!(seats1[0]["bot_id"], bot1_id);
    assert!(seats1[0]["turn_request"]["bot_state"].is_null());

    let wasm_req = Request::builder()
        .method("GET")
        .uri(format!("/api/arena/internal/v1/bots/{}/wasm?job_id={}", bot1_id, j1_id))
        .header("authorization", format!("Bearer {}", TEST_WORKER_SECRET))
        .header("x-arena-worker-id", "test-worker")
        .header("x-arena-lease-token", &j1_lease)
        .body(Body::empty())
        .unwrap();
    let wasm_resp = app.clone().oneshot(wasm_req).await.unwrap();
    assert_eq!(wasm_resp.status(), StatusCode::OK);
    let fetched_wasm = to_bytes(wasm_resp.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(fetched_wasm.as_ref(), bot1_wasm.as_slice());

    let (st_sub1, sub1) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/human-turn", j1_id),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[
            ("x-arena-worker-id", "test-worker"),
            ("x-arena-lease-token", &j1_lease),
        ],
        json!({
            "results": [{
                "empire_id": 2,
                "bot_id": bot1_id,
                "orders": {},
                "bot_state": "state_t1",
                "fault_code": null,
                "fuel_used": 500,
                "peak_memory_bytes": 65536,
                "elapsed_ms": 5
            }]
        })
        .to_string()
        .into_bytes(),
    )
    .await;
    assert_eq!(st_sub1, StatusCode::OK, "submit human_turn t1 failed: {}", sub1);
    assert_eq!(sub1["resolved"], true);

    let (st_t1, t1_state) = t1_task.await.unwrap();
    assert_eq!(st_t1, StatusCode::OK, "turn 1 failed: {}", t1_state);
    assert_eq!(t1_state["game_status"]["year"], 2401);
    assert_eq!(t1_state["has_wasm_bots"], true);

    // 4. Turn 2: receives state_t1; bot fault skips orders, preserves state_t1, emits WasmBotNotice.
    let app_t2 = app.clone();
    let tok_t2 = tok.clone();
    let t2_task = tokio::spawn(async move {
        send_json(
            &app_t2,
            "POST",
            &format!("/api/games/{}/turn", game_id),
            Some(&tok_t2),
            Some(json!({ "orders": {} })),
        )
        .await
    });

    let (st_c2, j2) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=human_turn&wait_secs=5",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_c2, StatusCode::OK, "claim human_turn t2 failed: {}", j2);
    assert_eq!(j2["human_turn"]["seats"][0]["turn_request"]["bot_state"], "state_t1");
    let j2_id = j2["job_id"].as_i64().unwrap();
    let j2_lease = j2["lease_token"].as_str().unwrap().to_string();
    let (st_sub2, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/human-turn", j2_id),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[
            ("x-arena-worker-id", "test-worker"),
            ("x-arena-lease-token", &j2_lease),
        ],
        json!({
            "results": [{
                "empire_id": 2,
                "bot_id": bot1_id,
                "orders": {},
                "bot_state": null,
                "fault_code": "TrapOutOfFuel",
                "fuel_used": 1000000000u64,
                "peak_memory_bytes": 65536,
                "elapsed_ms": 50
            }]
        })
        .to_string()
        .into_bytes(),
    )
    .await;
    assert_eq!(st_sub2, StatusCode::OK);

    let (st_t2, t2_state) = t2_task.await.unwrap();
    assert_eq!(st_t2, StatusCode::OK, "turn 2 failed: {}", t2_state);
    assert_eq!(t2_state["game_status"]["year"], 2402);
    let t2_logs = t2_state["view"]["turn_log"].as_array().unwrap();
    assert!(
        t2_logs.iter().any(|e| {
            e["event"].get("WasmBotNotice").is_some()
                && e["message"].as_str().is_some_and(|m| m.contains("TrapOutOfFuel"))
        }),
        "expected WasmBotNotice for fault in {:?}",
        t2_logs
    );

    // 5. Timeline rewind to 2401 + fork branch "Alt" preserves bot_state == "state_t1".
    let (st_hist, hist) = send_json(
        &app,
        "GET",
        &format!("/api/games/{}/history", game_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_hist, StatusCode::OK, "history failed: {}", hist);
    let turn_2401_id = hist["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["year"] == 2401)
        .and_then(|n| n["id"].as_i64())
        .expect("missing 2401 history node");

    let (st_co, co_state) = send_json(
        &app,
        "POST",
        &format!("/api/games/{}/checkout", game_id),
        Some(&tok),
        Some(json!({ "turn_id": turn_2401_id })),
    )
    .await;
    assert_eq!(st_co, StatusCode::OK, "checkout failed: {}", co_state);
    assert_eq!(co_state["game_status"]["year"], 2401);

    let app_alt = app.clone();
    let tok_alt = tok.clone();
    let alt_task = tokio::spawn(async move {
        send_json(
            &app_alt,
            "POST",
            &format!("/api/games/{}/turn", game_id),
            Some(&tok_alt),
            Some(json!({ "orders": {}, "branch_name": "Alt" })),
        )
        .await
    });

    let (st_ca, ja) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=human_turn&wait_secs=5",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_ca, StatusCode::OK, "claim human_turn Alt failed: {}", ja);
    assert_eq!(ja["human_turn"]["seats"][0]["turn_request"]["bot_state"], "state_t1");
    let ja_id = ja["job_id"].as_i64().unwrap();
    let ja_lease = ja["lease_token"].as_str().unwrap().to_string();
    let (st_suba, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/human-turn", ja_id),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[
            ("x-arena-worker-id", "test-worker"),
            ("x-arena-lease-token", &ja_lease),
        ],
        json!({
            "results": [{
                "empire_id": 2,
                "bot_id": bot1_id,
                "orders": {},
                "bot_state": "state_alt",
                "fault_code": null,
                "fuel_used": 450,
                "peak_memory_bytes": 65536,
                "elapsed_ms": 4
            }]
        })
        .to_string()
        .into_bytes(),
    )
    .await;
    assert_eq!(st_suba, StatusCode::OK);
    let (st_alt, alt_state) = alt_task.await.unwrap();
    assert_eq!(st_alt, StatusCode::OK, "Alt turn failed: {}", alt_state);
    assert_eq!(alt_state["game_status"]["year"], 2402);

    // 6. Upload & validate v2 in same lineage -> auto-retires v1 & upgrades next turn with WasmBotNotice.
    let (st_up2, bot2) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/v1/bots/{}/versions", bot1_id),
        Some(&tok),
        Some("application/wasm"),
        &[],
        minimal_wasm_bytes(202),
    )
    .await;
    assert_eq!(st_up2, StatusCode::ACCEPTED, "upload v2 failed: {}", bot2);
    let bot2_id = bot2["id"].as_i64().unwrap();

    let (st_cv2, vj2) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=validate_bot",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_cv2, StatusCode::OK, "claim validate v2 failed: {}", vj2);
    let v2_jid = vj2["job_id"].as_i64().unwrap();
    let v2_lease = vj2["lease_token"].as_str().unwrap().to_string();
    let (st_sv2, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/validation", v2_jid),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[
            ("x-arena-worker-id", "test-worker"),
            ("x-arena-lease-token", &v2_lease),
        ],
        json!({ "outcome": "accepted", "reject_code": null, "report": accepted_report })
            .to_string()
            .into_bytes(),
    )
    .await;
    assert_eq!(st_sv2, StatusCode::OK);
    assert_eq!(arena_db.get_bot(bot1_id).unwrap().unwrap().status, "retired");
    assert_eq!(arena_db.get_bot(bot2_id).unwrap().unwrap().status, "active");

    let app_t3 = app.clone();
    let tok_t3 = tok.clone();
    let t3_task = tokio::spawn(async move {
        send_json(
            &app_t3,
            "POST",
            &format!("/api/games/{}/turn", game_id),
            Some(&tok_t3),
            Some(json!({ "orders": {} })),
        )
        .await
    });

    let (st_c3, j3) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=human_turn&wait_secs=5",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_c3, StatusCode::OK, "claim human_turn t3 failed: {}", j3);
    assert_eq!(j3["human_turn"]["seats"][0]["bot_id"], bot2_id);
    assert_eq!(j3["human_turn"]["seats"][0]["turn_request"]["bot_state"], "state_alt");
    let j3_id = j3["job_id"].as_i64().unwrap();
    let j3_lease = j3["lease_token"].as_str().unwrap().to_string();
    let (st_sub3, _) = send_raw(
        &app,
        "POST",
        &format!("/api/arena/internal/v1/jobs/{}/human-turn", j3_id),
        Some(TEST_WORKER_SECRET),
        Some("application/json"),
        &[
            ("x-arena-worker-id", "test-worker"),
            ("x-arena-lease-token", &j3_lease),
        ],
        json!({
            "results": [{
                "empire_id": 2,
                "bot_id": bot2_id,
                "orders": {},
                "bot_state": null,
                "fault_code": null,
                "fuel_used": 400,
                "peak_memory_bytes": 65536,
                "elapsed_ms": 4
            }]
        })
        .to_string()
        .into_bytes(),
    )
    .await;
    assert_eq!(st_sub3, StatusCode::OK);
    let (st_t3, t3_state) = t3_task.await.unwrap();
    assert_eq!(st_t3, StatusCode::OK, "turn 3 failed: {}", t3_state);
    assert_eq!(t3_state["game_status"]["year"], 2403);
    let t3_logs = t3_state["view"]["turn_log"].as_array().unwrap();
    assert!(
        t3_logs.iter().any(|e| {
            e["event"].get("WasmBotNotice").is_some()
                && e["message"].as_str().is_some_and(|m| m.contains("lineage") && m.contains("v2"))
        }),
        "expected lineage upgrade WasmBotNotice in {:?}",
        t3_logs
    );

    // Confirm v2's calibration run_series job stayed queued while human_turn jobs ran ahead of it.
    assert!(
        arena_db.has_pending_worker_jobs(),
        "expected v2 calibration run_series job to remain pending before v2 retirement"
    );

    // 7. Retire v2 with no active replacement -> cancels queued calibration & falls back synchronously on House Hard AI.
    let (st_ret, _) = send_json(
        &app,
        "POST",
        &format!("/api/arena/v1/bots/{}/retire", bot2_id),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(st_ret, StatusCode::OK);

    let (st_t4, t4_state) = send_json(
        &app,
        "POST",
        &format!("/api/games/{}/turn", game_id),
        Some(&tok),
        Some(json!({ "orders": {} })),
    )
    .await;
    assert_eq!(st_t4, StatusCode::OK, "turn 4 sync fallback failed: {}", t4_state);
    assert_eq!(t4_state["game_status"]["year"], 2404);
    assert_eq!(t4_state["has_wasm_bots"], false);
    let t4_logs = t4_state["view"]["turn_log"].as_array().unwrap();
    assert!(
        t4_logs.iter().any(|e| {
            e["event"].get("WasmBotNotice").is_some()
                && e["message"].as_str().is_some_and(|m| m.contains("House Hard AI"))
        }),
        "expected House Hard AI fallback WasmBotNotice in {:?}",
        t4_logs
    );

    // Verify no spurious human_turn job was queued and retiring v2 cancelled its queued calibration run_series job.
    let (st_none, _) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=human_turn&wait_secs=0",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(st_none, StatusCode::NO_CONTENT);

    let (st_rs, rs_job) = send_raw(
        &app,
        "POST",
        "/api/arena/internal/v1/jobs/claim?kind=run_series&wait_secs=0",
        Some(TEST_WORKER_SECRET),
        None,
        &[("x-arena-worker-id", "test-worker")],
        vec![],
    )
    .await;
    assert_eq!(
        st_rs,
        StatusCode::NO_CONTENT,
        "expected retiring v2 to cancel queued calibration run_series, got: {}",
        rs_job
    );
}
