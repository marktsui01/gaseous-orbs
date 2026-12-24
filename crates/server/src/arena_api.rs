use crate::api::{
    build_spectator_state_response, parse_pov_empire, validate_orders_strings,
    validate_single_line_str, ApiError, AppState, AuthUser, HistoryResponse, ScoreEmpireInfo,
    ScoreHistoryResponse, ScoreTurnPoint, TurnReplaysResponse, VictoryState,
};
use crate::arena_db::{
    ArenaBotRow, ArenaCheckpoint, ArenaDb, ArenaGameRow, ArenaSeriesSummaryRow,
    NewSeriesGameSeed, NewSeriesSpec,
};
use crate::db::{SeatInfo, StoredGame, TimelineState, TurnNodeMeta};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use arena_core::{
    compress_turn_chunk, compress_universe, decompress_turn_chunk, decompress_universe,
    evaluate_arena_game_over, parse_stock_prt, prt_code, tier_pair_specs, validate_bot_state,
    ArenaScorePoint, ArenaTurnRecord, BotCategory, BotTurnRequest, GameResultSummary, GauntletTier,
    ARENA_PROTOCOL_VERSION, DEFAULT_MAX_ARENA_TURNS, DEFAULT_TIME_BUDGET_MS, TURN_CHUNK_SIZE,
};
use rand::rngs::OsRng;
use rand::Rng;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use sim_ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_core::galaxy::{generate_galaxy_with_custom_races, UniverseSize};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::{compute_empire_turn_stats, race_preset, team_of};
use sim_core::state::{
    AiCheeseStrategy, AiDifficulty, EmpireId, EmpireOrders, Prt, UniverseState,
};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use tokio::sync::Semaphore;

const MAX_BOT_NAME_CHARS: usize = 32;
const MAX_ACTIVE_RUNS_IN_RAM: usize = 6;
const IDLE_EVICT_SECS: u64 = 10 * 60;
const RATE_BURST_TOKENS: f64 = 20.0;
const RATE_REFILL_PER_SEC: f64 = 10.0;
const RATE_BUCKET_STALE_SECS: u64 = 120;
const RATE_PRUNE_THRESHOLD: usize = 256;
const LOCK_PRUNE_THRESHOLD: usize = 64;
const MAX_CONCURRENT_CHUNK_DECODES: usize = 2;
const DEFAULT_REPLAY_BUDGET_MB: u64 = 250;
const MAX_ARENA_STEP_BODY_BYTES: usize = 4 * 1024 * 1024;

pub struct ActiveArenaRun {
    pub series_id: i64,
    pub user_id: i64,
    pub bot_id: i64,
    pub bot_name: String,
    pub bot_prt: Prt,
    pub tier: GauntletTier,
    pub max_turns: u32,
    pub games_total: usize,
    pub game_index: usize,
    pub universe: UniverseState,
    pub bot_state: Option<String>,
    pub pending_chunk: Vec<ArenaTurnRecord>,
    pub score_curve: Vec<ArenaScorePoint>,
    pub fault_count: u32,
    pub consecutive_faults: u32,
    pub last_touched: Instant,
}

struct CheckpointSnapshot {
    series_id: i64,
    game_index: usize,
    bot_state: Option<String>,
    universe: UniverseState,
    pending_chunk: Vec<ArenaTurnRecord>,
    score_curve: Vec<ArenaScorePoint>,
    fault_count: u32,
    consecutive_faults: u32,
}

impl CheckpointSnapshot {
    fn from_run(run: &ActiveArenaRun, pending_slice: &[ArenaTurnRecord]) -> Self {
        Self {
            series_id: run.series_id,
            game_index: run.game_index,
            bot_state: run.bot_state.clone(),
            universe: run.universe.clone(),
            pending_chunk: pending_slice.to_vec(),
            score_curve: run.score_curve.clone(),
            fault_count: run.fault_count,
            consecutive_faults: run.consecutive_faults,
        }
    }
}

fn persist_checkpoint_sync(db: &ArenaDb, snap: &CheckpointSnapshot) -> Result<(), String> {
    let universe_zst = compress_universe(&snap.universe)?;
    let pending_chunk_zst = compress_turn_chunk(&snap.pending_chunk)?;
    let score_curve_json = serde_json::to_string(&snap.score_curve)
        .map_err(|e| format!("Serialize score curve: {}", e))?;
    db.save_checkpoint(&ArenaCheckpoint {
        series_id: snap.series_id,
        game_index: snap.game_index,
        year: snap.universe.year,
        bot_state: snap.bot_state.clone(),
        universe_zst,
        pending_chunk_zst,
        score_curve_json,
        fault_count: snap.fault_count,
        consecutive_faults: snap.consecutive_faults,
    })
}

async fn persist_checkpoint_blocking(
    db: Arc<ArenaDb>,
    snap: CheckpointSnapshot,
) -> Result<(), String> {
    tokio::task::spawn_blocking(move || persist_checkpoint_sync(&db, &snap))
        .await
        .map_err(|e| format!("Checkpoint worker join: {}", e))?
}

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

pub struct ArenaRunManager {
    pub db: Arc<ArenaDb>,
    active_runs: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<ActiveArenaRun>>>>,
    series_locks: Mutex<HashMap<i64, Weak<tokio::sync::Mutex<()>>>>,
    rate_limits: Mutex<HashMap<i64, TokenBucket>>,
    decode_semaphore: Arc<Semaphore>,
    replay_budget_bytes: u64,
    disable_rate_limit: bool,
}

impl ArenaRunManager {
    pub fn new(db: Arc<ArenaDb>) -> Self {
        let budget_mb = std::env::var("STARS_ARENA_REPLAY_BUDGET_MB")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_REPLAY_BUDGET_MB);
        let disable_rate_limit = std::env::var("STARS_ARENA_DISABLE_RATELIMIT")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        Self {
            db,
            active_runs: Mutex::new(HashMap::new()),
            series_locks: Mutex::new(HashMap::new()),
            rate_limits: Mutex::new(HashMap::new()),
            decode_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_CHUNK_DECODES)),
            replay_budget_bytes: budget_mb.saturating_mul(1024 * 1024),
            disable_rate_limit,
        }
    }

    pub fn with_options(
        db: Arc<ArenaDb>,
        replay_budget_bytes: u64,
        disable_rate_limit: bool,
    ) -> Self {
        Self {
            db,
            active_runs: Mutex::new(HashMap::new()),
            series_locks: Mutex::new(HashMap::new()),
            rate_limits: Mutex::new(HashMap::new()),
            decode_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_CHUNK_DECODES)),
            replay_budget_bytes,
            disable_rate_limit,
        }
    }

    pub async fn lock_series(&self, series_id: i64) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut map = self.series_locks.lock().unwrap_or_else(|e| e.into_inner());
            if map.len() > LOCK_PRUNE_THRESHOLD {
                map.retain(|_, w| w.strong_count() > 0);
            }
            if let Some(existing) = map.get(&series_id).and_then(|w| w.upgrade()) {
                existing
            } else {
                let arc = Arc::new(tokio::sync::Mutex::new(()));
                map.insert(series_id, Arc::downgrade(&arc));
                arc
            }
        };
        lock.lock_owned().await
    }

    pub fn check_rate_limit(&self, user_id: i64) -> bool {
        if self.disable_rate_limit {
            return true;
        }
        let now = Instant::now();
        let mut map = self.rate_limits.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > RATE_PRUNE_THRESHOLD {
            map.retain(|_, b| now.duration_since(b.last_refill).as_secs() < RATE_BUCKET_STALE_SECS);
        }
        let bucket = map.entry(user_id).or_insert(TokenBucket {
            tokens: RATE_BURST_TOKENS,
            last_refill: now,
        });
        let elapsed = now.duration_since(bucket.last_refill).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * RATE_REFILL_PER_SEC).min(RATE_BURST_TOKENS);
        bucket.last_refill = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    pub async fn insert_active_run(
        &self,
        run: ActiveArenaRun,
    ) -> Result<Arc<tokio::sync::Mutex<ActiveArenaRun>>, String> {
        let run_arc = Arc::new(tokio::sync::Mutex::new(run));
        let evicted = {
            let mut map = self.active_runs.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let mut to_evict = Vec::new();
            for (&sid, arc) in map.iter() {
                if let Ok(guard) = arc.try_lock() {
                    if now.duration_since(guard.last_touched).as_secs() >= IDLE_EVICT_SECS {
                        to_evict.push(sid);
                    }
                }
            }
            let mut out = Vec::new();
            for sid in to_evict {
                if let Some(ev) = map.remove(&sid) {
                    out.push(ev);
                }
            }
            let target_sid = run_arc.try_lock().map(|g| g.series_id).unwrap_or(-1);
            while map.len() >= MAX_ACTIVE_RUNS_IN_RAM {
                // Only evict unlocked runs; active turns already checkpoint synchronously every step.
                let oldest = map
                    .iter()
                    .filter(|(&sid, _)| sid != target_sid)
                    .filter_map(|(&sid, arc)| arc.try_lock().ok().map(|g| (sid, g.last_touched)))
                    .min_by_key(|(_, touched)| *touched)
                    .map(|(sid, _)| sid);
                if let Some(sid) = oldest {
                    if let Some(ev) = map.remove(&sid) {
                        out.push(ev);
                    }
                } else {
                    break;
                }
            }
            map.insert(target_sid, run_arc.clone());
            out
        };
        for ev in evicted {
            let (ev_sid, snap) = {
                let guard = ev.lock().await;
                (
                    guard.series_id,
                    CheckpointSnapshot::from_run(&guard, &guard.pending_chunk),
                )
            };
            if let Err(err) = persist_checkpoint_blocking(self.db.clone(), snap).await {
                eprintln!(
                    "Failed to persist evicted Arena checkpoint for series #{}: {}",
                    ev_sid, err
                );
            }
        }
        Ok(run_arc)
    }

    /// Force-evicts a single active run to SQLite checkpoint (used by tests).
    pub async fn evict_run_to_checkpoint(&self, series_id: i64) -> Result<bool, String> {
        let ev = {
            let mut map = self.active_runs.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&series_id)
        };
        let Some(ev_arc) = ev else {
            return Ok(false);
        };
        let snap = {
            let guard = ev_arc.lock().await;
            CheckpointSnapshot::from_run(&guard, &guard.pending_chunk)
        };
        persist_checkpoint_blocking(self.db.clone(), snap).await?;
        Ok(true)
    }

    pub async fn get_or_restore_active_run(
        &self,
        series_id: i64,
    ) -> Result<Option<Arc<tokio::sync::Mutex<ActiveArenaRun>>>, String> {
        let existing = {
            let map = self.active_runs.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&series_id).cloned()
        };
        if existing.is_some() {
            return Ok(existing);
        }

        let db = self.db.clone();
        let restored = tokio::task::spawn_blocking(move || -> Result<Option<ActiveArenaRun>, String> {
            let Some(cp) = db.load_checkpoint(series_id)? else {
                return Ok(None);
            };
            let Some(srow) = db.get_series_summary(series_id)? else {
                return Ok(None);
            };
            if srow.status != "in_progress" {
                return Ok(None);
            }
            let universe = decompress_universe(&cp.universe_zst)?;
            let pending_chunk = decompress_turn_chunk(&cp.pending_chunk_zst)?;
            let score_curve: Vec<ArenaScorePoint> = serde_json::from_str(&cp.score_curve_json)
                .map_err(|e| format!("Corrupt Arena score_curve_json: {}", e))?;
            let bot_prt = parse_stock_prt(&srow.bot_prt)
                .ok_or_else(|| format!("Corrupt Arena bot_prt '{}'", srow.bot_prt))?;
            let tier = GauntletTier::parse(&srow.tier)
                .ok_or_else(|| format!("Corrupt Arena tier '{}'", srow.tier))?;
            // Purge any orphaned future chunks left behind if a prior process crashed after flushing a chunk.
            db.delete_chunks_after_year(series_id, cp.game_index, universe.year)?;
            Ok(Some(ActiveArenaRun {
                series_id,
                user_id: srow.user_id,
                bot_id: srow.bot_id,
                bot_name: srow.bot_name,
                bot_prt,
                tier,
                max_turns: srow.max_turns,
                games_total: srow.games_total,
                game_index: cp.game_index,
                universe,
                bot_state: cp.bot_state,
                pending_chunk,
                score_curve,
                fault_count: cp.fault_count,
                consecutive_faults: cp.consecutive_faults,
                last_touched: Instant::now(),
            }))
        })
        .await
        .map_err(|e| format!("Restore checkpoint join: {}", e))??;

        let Some(run) = restored else {
            return Ok(None);
        };
        let arc = self.insert_active_run(run).await?;
        Ok(Some(arc))
    }

    pub fn remove_active_run(&self, series_id: i64) {
        let mut map = self.active_runs.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&series_id);
    }

    pub async fn prune_chunks_async(&self) -> Result<usize, String> {
        let db = self.db.clone();
        let budget = self.replay_budget_bytes;
        tokio::task::spawn_blocking(move || db.prune_turn_chunks_to_budget(budget))
            .await
            .map_err(|e| format!("Prune chunks join: {}", e))?
    }
}

fn parse_difficulty(s: &str) -> AiDifficulty {
    match s.trim().to_ascii_lowercase().as_str() {
        "passive" => AiDifficulty::Passive,
        "easy" => AiDifficulty::Easy,
        "hard" => AiDifficulty::Hard,
        "expert" => AiDifficulty::Expert,
        _ => AiDifficulty::Standard,
    }
}

fn parse_cheese(s: Option<&str>) -> Option<AiCheeseStrategy> {
    match s?.trim().to_ascii_lowercase().as_str() {
        "frigaterush" | "frigate_rush" => Some(AiCheeseStrategy::FrigateRush),
        "ecoturtle" | "eco_turtle" => Some(AiCheeseStrategy::EcoTurtle),
        "packetspam" | "packet_spam" => Some(AiCheeseStrategy::PacketSpam),
        "minewall" | "mine_wall" => Some(AiCheeseStrategy::MineWall),
        _ => None,
    }
}

fn parse_universe_size(s: &str) -> UniverseSize {
    match s.trim().to_ascii_lowercase().as_str() {
        "tiny" => UniverseSize::Tiny,
        "medium" => UniverseSize::Medium,
        "large" => UniverseSize::Large,
        "huge" => UniverseSize::Huge,
        _ => UniverseSize::Small,
    }
}

fn spawn_arena_game_universe(
    bot_name: &str,
    bot_prt: Prt,
    game: &ArenaGameRow,
) -> Result<UniverseState, String> {
    let opp_prt = parse_stock_prt(&game.opp_prt)
        .ok_or_else(|| format!("Corrupt Arena opp_prt '{}'", game.opp_prt))?;
    let opp_diff = parse_difficulty(&game.opp_difficulty);
    let opp_cheese = parse_cheese(game.opp_cheese.as_deref());
    let map_size = parse_universe_size(&game.map_size);
    let (w, h) = map_size.dimensions();
    let bot_eid = game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };

    let mut races = BTreeMap::new();
    races.insert(bot_eid, race_preset(bot_prt));
    races.insert(opp_eid, race_preset(opp_prt));

    let mut names = BTreeMap::new();
    names.insert(bot_eid, bot_name.to_string());
    names.insert(opp_eid, game.opp_label.clone());

    let mut u = generate_galaxy_with_custom_races(
        game.seed,
        game.num_planets,
        2,
        w,
        h,
        &races,
        &names,
        PlanetNameTheme::Astronomical,
    );
    if let Some(opp_emp) = u.empires.get_mut(&opp_eid) {
        opp_emp.ai_difficulty = opp_diff;
        opp_emp.ai_cheese = opp_cheese;
    }
    if let Some(bot_emp) = u.empires.get_mut(&bot_eid) {
        bot_emp.ai_difficulty = AiDifficulty::Standard;
        bot_emp.ai_cheese = None;
    }
    Ok(u)
}

fn build_bot_turn_request(
    series_id: i64,
    game_index: usize,
    total_games: usize,
    bot_empire_id: EmpireId,
    bot_state: Option<String>,
    u: &UniverseState,
) -> Result<BotTurnRequest, ApiError> {
    let view = build_player_view(u, bot_empire_id).ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Bot empire missing from arena universe".to_string(),
        )
    })?;
    let turn_index = u.year.saturating_sub(2400);
    Ok(BotTurnRequest {
        protocol_version: ARENA_PROTOCOL_VERSION,
        match_id: format!("arn_{}_{}", series_id, game_index),
        game_index,
        total_games,
        turn_index,
        year: u.year,
        time_budget_ms: DEFAULT_TIME_BUDGET_MS,
        bot_state,
        view,
    })
}

fn arena_virtual_game_id(series_id: i64, game_index: usize) -> i64 {
    -(series_id
        .saturating_mul(100)
        .saturating_add(game_index as i64)
        .saturating_add(1))
}

fn flush_chunks_sync(
    db: &ArenaDb,
    series_id: i64,
    game_index: usize,
    slices: &[Vec<ArenaTurnRecord>],
) -> Result<(), String> {
    for slice in slices {
        if slice.is_empty() {
            continue;
        }
        let start_turn_idx = slice[0].year.saturating_sub(2400) as usize;
        let chunk_idx = ArenaDb::chunk_index_for_turn_index(start_turn_idx);
        let blob = compress_turn_chunk(slice)?;
        db.save_turn_chunk(series_id, game_index, chunk_idx, slice, &blob)?;
    }
    Ok(())
}

fn collect_full_chunks(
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

fn count_empire_planets(u: &UniverseState, eid: EmpireId) -> u32 {
    u.planets.iter().filter(|p| p.owner == Some(eid)).count() as u32
}

fn arena_game_to_stored(
    series_id: i64,
    bot_name: &str,
    game: &ArenaGameRow,
    record: ArenaTurnRecord,
    total_turns: u32,
) -> StoredGame {
    let bot_eid = game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
    let seats = vec![
        SeatInfo {
            empire_id: bot_eid,
            user_id: None,
            username: Some(bot_name.to_string()),
            is_human: true,
            team_id: team_of(&record.universe, bot_eid),
            ai_difficulty: "Bot".to_string(),
            race: record.universe.empires.get(&bot_eid).map(|e| e.race.clone()),
            ready: true,
            submitted: false,
        },
        SeatInfo {
            empire_id: opp_eid,
            user_id: None,
            username: Some(game.opp_label.clone()),
            is_human: false,
            team_id: team_of(&record.universe, opp_eid),
            ai_difficulty: game.opp_difficulty.clone(),
            race: record.universe.empires.get(&opp_eid).map(|e| e.race.clone()),
            ready: true,
            submitted: false,
        },
    ];
    let mut u = record.universe;
    u.replays = record.replays;
    StoredGame {
        id: arena_virtual_game_id(series_id, game.game_index),
        owner_user_id: 0,
        name: format!("Arena #{} G{}: {} vs {}", series_id, game.game_index + 1, bot_name, game.opp_label),
        mode: "arena".to_string(),
        status: "finished".to_string(),
        invite_code: None,
        seed: 0, // Never expose hidden arena galaxy seed!
        human_empire_id: bot_eid,
        is_host: false,
        universe: u,
        staged_orders: EmpireOrders::default(),
        timeline: TimelineState {
            current_turn_id: record.year as i64,
            parent_turn_id: if record.year > 2400 {
                Some((record.year - 1) as i64)
            } else {
                None
            },
            child_turn_ids: if record.year < game.final_year {
                vec![(record.year + 1) as i64]
            } else {
                vec![]
            },
            branch_name: "Main".to_string(),
            is_leaf: record.year >= game.final_year,
            total_nodes: total_turns as usize,
            branch_count: 1,
        },
        seats,
        viewer_submitted: false,
        public_spectate: true,
    }
}

pub fn arena_router() -> Router<AppState> {
    Router::new()
        .route("/api/arena/v1/bots", get(list_my_bots).post(upsert_bot))
        .route("/api/arena/v1/leaderboard", get(get_leaderboard))
        .route("/api/arena/v1/runs", post(start_run))
        .route("/api/arena/v1/runs/:series_id/turn", get(get_active_turn))
        .route(
            "/api/arena/v1/runs/:series_id/step",
            post(step_run).layer(DefaultBodyLimit::max(MAX_ARENA_STEP_BODY_BYTES)),
        )
        .route("/api/arena/v1/runs/:series_id/abandon", post(abandon_run))
        .route("/api/arena/v1/series/:series_id", get(get_series_detail))
        .route(
            "/api/arena/v1/series/:series_id/games/:game_index",
            get(get_arena_game_state),
        )
        .route(
            "/api/arena/v1/series/:series_id/games/:game_index/history",
            get(get_arena_game_history),
        )
        .route(
            "/api/arena/v1/series/:series_id/games/:game_index/history/:turn_id/replays",
            get(get_arena_game_replays),
        )
        .route(
            "/api/arena/v1/series/:series_id/games/:game_index/score-history",
            get(get_arena_game_score_history),
        )
}

#[derive(Serialize)]
struct MyBotsResponse {
    bots: Vec<ArenaBotRow>,
    recent_series: Vec<ArenaSeriesSummaryRow>,
    active_series_id: Option<i64>,
}

async fn list_my_bots(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> Result<Json<MyBotsResponse>, ApiError> {
    let bots = state
        .arena
        .db
        .list_user_bots(user.id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let recent_series = state
        .arena
        .db
        .list_user_recent_series(user.id, 20)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let active_series_id = state
        .arena
        .db
        .active_series_for_user(user.id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(MyBotsResponse {
        bots,
        recent_series,
        active_series_id,
    }))
}

#[derive(Deserialize)]
struct UpsertBotRequest {
    #[serde(default)]
    bot_id: Option<i64>,
    name: String,
    #[serde(default)]
    category: Option<String>,
    prt: String,
}

async fn upsert_bot(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpsertBotRequest>,
) -> Result<(StatusCode, Json<ArenaBotRow>), ApiError> {
    if !state.arena.check_rate_limit(user.id) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Arena rate limit exceeded".to_string(),
        ));
    }
    let clean_name = validate_single_line_str(&req.name, "Bot name", false, MAX_BOT_NAME_CHARS)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    if clean_name.chars().count() < 2 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Bot name must be at least 2 characters".to_string(),
        ));
    }
    let prt = parse_stock_prt(&req.prt).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "Invalid stock PRT (expected one of: He, Ss, Wm, Ca, Is, Sd, Pp, It, Ar, Joat)"
                .to_string(),
        )
    })?;
    let category = match req.category.as_deref() {
        Some(raw) => BotCategory::parse(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "Invalid category (expected algorithmic, llm, or hybrid)".to_string(),
            )
        })?,
        None => BotCategory::Algorithmic,
    };
    let is_create = req.bot_id.is_none();
    let bot = state
        .arena
        .db
        .upsert_remote_bot(
            req.bot_id,
            user.id,
            &user.username,
            &clean_name,
            category,
            prt_code(prt),
        )
        .map_err(|e| match e.as_str() {
            "FORBIDDEN" => ApiError(StatusCode::FORBIDDEN, "You do not own this bot".to_string()),
            "NOT_FOUND" => ApiError(StatusCode::NOT_FOUND, "Bot not found".to_string()),
            "ACTIVE_SERIES_PRT_LOCKED" => ApiError(
                StatusCode::CONFLICT,
                "Cannot change a bot's PRT while it has an in-progress Arena series".to_string(),
            ),
            "BOT_LIMIT_REACHED" => ApiError(
                StatusCode::BAD_REQUEST,
                "Maximum number of registered bots per account reached".to_string(),
            ),
            _ => ApiError(StatusCode::INTERNAL_SERVER_ERROR, e),
        })?;
    Ok((
        if is_create {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(bot),
    ))
}

#[derive(Deserialize, Default)]
struct LeaderboardQuery {
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    prt: Option<String>,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Serialize)]
struct LeaderboardResponse {
    bots: Vec<ArenaBotRow>,
    replay_storage_bytes: u64,
}

async fn get_leaderboard(
    State(state): State<AppState>,
    Query(query): Query<LeaderboardQuery>,
) -> Result<Json<LeaderboardResponse>, ApiError> {
    let tier = query
        .tier
        .as_deref()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let prt = query
        .prt
        .as_deref()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let cat = query
        .category
        .as_deref()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let bots = state
        .arena
        .db
        .list_leaderboard(tier, prt, cat)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let replay_storage_bytes = state.arena.db.total_chunk_bytes().unwrap_or(0);
    Ok(Json(LeaderboardResponse {
        bots,
        replay_storage_bytes,
    }))
}

#[derive(Deserialize)]
struct StartRunRequest {
    bot_id: i64,
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    max_turns: Option<u32>,
    #[serde(default)]
    practice_pairs: Option<usize>,
}

#[derive(Serialize)]
struct StartRunResponse {
    series_id: i64,
    bot_id: i64,
    tier: String,
    ranked: bool,
    game_index: usize,
    total_games: usize,
    max_turns: u32,
    turn_request: BotTurnRequest,
}

async fn start_run(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<StartRunRequest>,
) -> Result<(StatusCode, Json<StartRunResponse>), ApiError> {
    if !state.arena.check_rate_limit(user.id) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Arena rate limit exceeded".to_string(),
        ));
    }
    let bot = state
        .arena
        .db
        .get_bot(req.bot_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Bot not found".to_string()))?;
    if bot.user_id != user.id || bot.kind != "remote_api" {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "You can only run your own remote_api bots".to_string(),
        ));
    }
    if let Some(active_id) = state
        .arena
        .db
        .active_series_for_user(user.id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "You already have an active Arena series (#{}). Complete or abandon it first.",
                active_id
            ),
        ));
    }

    let bot_tier = GauntletTier::parse(&bot.current_tier)
        .ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Corrupt bot tier '{}'", bot.current_tier)))?;
    let tier = match req.tier.as_deref() {
        Some(raw) => {
            let t = GauntletTier::parse(raw).ok_or_else(|| {
                ApiError(StatusCode::BAD_REQUEST, "Invalid gauntlet tier".to_string())
            })?;
            if t.rank() > bot_tier.rank() {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    format!(
                        "Bot is currently in {} tier; promote before running {}",
                        bot_tier.display_name(),
                        t.display_name()
                    ),
                ));
            }
            t
        }
        None => bot_tier,
    };

    let all_pairs = tier_pair_specs(tier);
    let max_turns = req.max_turns.unwrap_or(DEFAULT_MAX_ARENA_TURNS);
    if !(10..=DEFAULT_MAX_ARENA_TURNS).contains(&max_turns) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("max_turns must be between 10 and {}", DEFAULT_MAX_ARENA_TURNS),
        ));
    }
    let pair_count = match req.practice_pairs {
        Some(p) => {
            if p == 0 || p > all_pairs.len() {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    format!("practice_pairs must be between 1 and {}", all_pairs.len()),
                ));
            }
            p
        }
        None => all_pairs.len(),
    };
    let ranked = pair_count == all_pairs.len() && max_turns == DEFAULT_MAX_ARENA_TURNS && tier == bot_tier;

    let mut games = Vec::with_capacity(pair_count * 2);
    for (pair_idx, spec) in all_pairs.iter().take(pair_count).enumerate() {
        let pair_seed: u64 = OsRng.gen();
        for seat in 0..2 {
            let game_index = pair_idx * 2 + seat;
            let bot_empire_id: EmpireId = if seat == 0 { 1 } else { 2 };
            let opp_cheese = spec.opp_cheese.map(|c| format!("{:?}", c));
            games.push(NewSeriesGameSeed {
                game_index,
                pair_index: pair_idx,
                seed: pair_seed,
                bot_empire_id,
                opp_prt: prt_code(spec.opp_prt).to_string(),
                opp_label: spec.opp_label.to_string(),
                map_size: spec.map_size_str().to_string(),
                num_planets: spec.num_planets,
                opp_difficulty: format!("{:?}", spec.opp_difficulty),
                opp_cheese,
            });
        }
    }

    let bot_prt = parse_stock_prt(&bot.prt)
        .ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Corrupt bot prt '{}'", bot.prt)))?;

    let series_id = state
        .arena
        .db
        .create_series(&NewSeriesSpec {
            bot_id: bot.id,
            user_id: user.id,
            bot_name: &bot.name,
            bot_prt: &bot.prt,
            bot_category: &bot.category,
            tier,
            ranked,
            max_turns,
            games: &games,
        })
        .map_err(|e| match e.as_str() {
            "CONFLICT_ACTIVE_SERIES" => ApiError(
                StatusCode::CONFLICT,
                "You already have an active Arena series. Complete or abandon it first.".to_string(),
            ),
            _ => ApiError(StatusCode::INTERNAL_SERVER_ERROR, e),
        })?;

    let first_game = state
        .arena
        .db
        .get_series_games(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .into_iter()
        .next()
        .ok_or_else(|| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Created series has no games".to_string(),
            )
        })?;
    let total_games = games.len();
    let bot_name_clone = bot.name.clone();
    let db_for_init = state.arena.db.clone();
    let (run, turn_request) = tokio::task::spawn_blocking(move || -> Result<(ActiveArenaRun, BotTurnRequest), ApiError> {
        let universe = spawn_arena_game_universe(&bot_name_clone, bot_prt, &first_game)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let init_stats = compute_empire_turn_stats(&universe);
        let pending_chunk = vec![ArenaTurnRecord {
            year: universe.year,
            universe: universe.clone(),
            replays: vec![],
        }];
        let score_curve = vec![ArenaScorePoint {
            year: universe.year,
            stats: init_stats,
        }];
        let turn_request = build_bot_turn_request(
            series_id,
            0,
            total_games,
            first_game.bot_empire_id,
            None,
            &universe,
        )?;
        let snap = CheckpointSnapshot {
            series_id,
            game_index: 0,
            bot_state: None,
            universe: universe.clone(),
            pending_chunk: pending_chunk.clone(),
            score_curve: score_curve.clone(),
            fault_count: 0,
            consecutive_faults: 0,
        };
        persist_checkpoint_sync(&db_for_init, &snap)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let run = ActiveArenaRun {
            series_id,
            user_id: user.id,
            bot_id: bot.id,
            bot_name: bot_name_clone,
            bot_prt,
            tier,
            max_turns,
            games_total: total_games,
            game_index: 0,
            universe,
            bot_state: None,
            pending_chunk,
            score_curve,
            fault_count: 0,
            consecutive_faults: 0,
            last_touched: Instant::now(),
        };
        Ok((run, turn_request))
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Start worker join: {}", e)))??;

    state
        .arena
        .insert_active_run(run)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    Ok((
        StatusCode::CREATED,
        Json(StartRunResponse {
            series_id,
            bot_id: bot.id,
            tier: tier.as_str().to_string(),
            ranked,
            game_index: 0,
            total_games,
            max_turns,
            turn_request,
        }),
    ))
}

#[derive(Deserialize)]
struct StepRunRequest {
    game_index: usize,
    year: u32,
    #[serde(default)]
    orders: EmpireOrders,
    #[serde(default)]
    bot_state: Option<String>,
    #[serde(default)]
    fault: bool,
}

#[derive(Serialize)]
struct StepRunResponse {
    status: &'static str,
    series_id: i64,
    game_index: usize,
    total_games: usize,
    games_completed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    completed_game: Option<GameResultSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    series_summary: Option<ArenaSeriesSummaryRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    promoted_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    demoted_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_request: Option<BotTurnRequest>,
}

fn check_series_ownership(
    db: &ArenaDb,
    series_id: i64,
    user_id: i64,
) -> Result<ArenaSeriesSummaryRow, ApiError> {
    let srow = db
        .get_series_summary(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Arena series not found".to_string()))?;
    if srow.user_id != user_id {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "You do not own this Arena series".to_string(),
        ));
    }
    Ok(srow)
}

async fn get_active_turn(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(series_id): Path<i64>,
) -> Result<Json<StepRunResponse>, ApiError> {
    if !state.arena.check_rate_limit(user.id) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Arena rate limit exceeded".to_string(),
        ));
    }
    let pre = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if pre.status != "in_progress" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("Arena series #{} is already {}", series_id, pre.status),
        ));
    }

    let _guard = state.arena.lock_series(series_id).await;
    let srow = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if srow.status != "in_progress" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("Arena series #{} is already {}", series_id, srow.status),
        ));
    }
    let run_arc = state
        .arena
        .get_or_restore_active_run(series_id)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| {
            ApiError(
                StatusCode::CONFLICT,
                "Active Arena run state is unavailable; abandon and restart".to_string(),
            )
        })?;
    let (game_index, total_games, bot_state, universe) = {
        let mut run = run_arc.lock().await;
        run.last_touched = Instant::now();
        (
            run.game_index,
            run.games_total,
            run.bot_state.clone(),
            run.universe.clone(),
        )
    };
    let games = state
        .arena
        .db
        .get_series_games(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let cur_game = games.get(game_index).ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Missing series game index {}", game_index),
        )
    })?;
    let bot_eid = cur_game.bot_empire_id;
    let turn_request = tokio::task::spawn_blocking(move || {
        build_bot_turn_request(series_id, game_index, total_games, bot_eid, bot_state, &universe)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Turn worker join: {}", e)))??;

    Ok(Json(StepRunResponse {
        status: "playing",
        series_id,
        game_index,
        total_games,
        games_completed: srow.games_completed,
        completed_game: None,
        series_summary: None,
        promoted_to: None,
        demoted_to: None,
        turn_request: Some(turn_request),
    }))
}

async fn step_run(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(series_id): Path<i64>,
    Json(req): Json<StepRunRequest>,
) -> Result<Json<StepRunResponse>, ApiError> {
    if !state.arena.check_rate_limit(user.id) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Arena rate limit exceeded (sustained 10 turns/sec, burst 20)".to_string(),
        ));
    }
    validate_bot_state(&req.bot_state).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    validate_orders_strings(&req.orders)?;

    // Ownership/existence check BEFORE acquiring series_locks so arbitrary ids cannot allocate lock entries.
    let pre = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if pre.status != "in_progress" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("Arena series #{} is already {}", series_id, pre.status),
        ));
    }

    let _guard = state.arena.lock_series(series_id).await;
    let srow = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if srow.status != "in_progress" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("Arena series #{} is already {}", series_id, srow.status),
        ));
    }

    let run_arc = state
        .arena
        .get_or_restore_active_run(series_id)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| {
            ApiError(
                StatusCode::CONFLICT,
                "Active Arena run state is unavailable; abandon and restart".to_string(),
            )
        })?;

    let mut run = run_arc.lock().await;
    if req.game_index != run.game_index || req.year != run.universe.year {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "Expected (game_index={}, year={}), got ({}, {})",
                run.game_index, run.universe.year, req.game_index, req.year
            ),
        ));
    }

    let games = state
        .arena
        .db
        .get_series_games(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let cur_game = games.get(run.game_index).cloned().ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Missing series game index {}", run.game_index),
        )
    })?;
    let bot_eid = cur_game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
    let opp_diff = parse_difficulty(&cur_game.opp_difficulty);
    let opp_cheese = parse_cheese(cur_game.opp_cheese.as_deref());
    let opp_prt = parse_stock_prt(&cur_game.opp_prt).ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Corrupt opp_prt '{}'", cur_game.opp_prt),
        )
    })?;

    let bot_orders = req.orders;
    let mut universe = run.universe.clone();
    let seed = cur_game.seed;
    let (next_u, replays, next_stats) = tokio::task::spawn_blocking(move || {
        let mut all_orders = BTreeMap::new();
        all_orders.insert(bot_eid, bot_orders);
        if let Some(opp_view) = build_player_view(&universe, opp_eid) {
            let arch = match opp_cheese {
                Some(AiCheeseStrategy::FrigateRush) => AiArchetype::FrigateRushCheese,
                Some(AiCheeseStrategy::EcoTurtle) => AiArchetype::PureEcoTurtle,
                Some(AiCheeseStrategy::PacketSpam) => AiArchetype::PacketSpamCheese,
                Some(AiCheeseStrategy::MineWall) => AiArchetype::MineWallCheese,
                None => AiArchetype::Standard(opp_diff),
            };
            let profile = profile_for(arch, opp_prt);
            let ai_seed = seed
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                .wrapping_add((universe.year as u64) << 12)
                ^ (opp_eid as u64);
            let mut rng = ChaCha8Rng::seed_from_u64(ai_seed);
            let opp_orders = plan_turn_with_profile(&opp_view, &profile, &mut rng);
            all_orders.insert(opp_eid, opp_orders);
        }
        let replays = resolve_turn(&mut universe, &all_orders);
        let stats = compute_empire_turn_stats(&universe);
        (universe, replays, stats)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Worker join: {}", e)))?;

    let next_fault_count = if req.fault {
        run.fault_count + 1
    } else {
        run.fault_count
    };
    let next_consec_faults = if req.fault {
        run.consecutive_faults + 1
    } else {
        0
    };
    // Preserve previous bot_state when a turn faults (matches arena-local).
    let next_bot_state = if req.fault {
        run.bot_state.clone()
    } else {
        req.bot_state.clone()
    };

    let mut next_pending = run.pending_chunk.clone();
    next_pending.push(ArenaTurnRecord {
        year: next_u.year,
        universe: next_u.clone(),
        replays,
    });
    let mut next_curve = run.score_curve.clone();
    next_curve.push(ArenaScorePoint {
        year: next_u.year,
        stats: next_stats,
    });

    let forfeit = next_consec_faults >= 5;
    let game_over = if forfeit {
        let stats = compute_empire_turn_stats(&next_u);
        let s1 = stats.iter().find(|s| s.empire_id == 1).map(|s| s.score as u64).unwrap_or(0);
        let s2 = stats.iter().find(|s| s.empire_id == 2).map(|s| s.score as u64).unwrap_or(0);
        Some((Some(opp_eid), s1, s2))
    } else {
        evaluate_arena_game_over(&next_u, run.max_turns)
    };

    if let Some((winner_empire, score_e1, score_e2)) = game_over {
        let (slices, _consumed) = collect_full_chunks(&next_pending, true);
        let cur_game_idx = run.game_index;
        let db_flush = state.arena.db.clone();
        tokio::task::spawn_blocking(move || flush_chunks_sync(&db_flush, series_id, cur_game_idx, &slices))
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Flush join: {}", e)))?
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;

        let (bot_score, opp_score) = if bot_eid == 1 {
            (score_e1, score_e2)
        } else {
            (score_e2, score_e1)
        };
        let completed_game = GameResultSummary {
            game_index: cur_game_idx,
            pair_index: cur_game.pair_index,
            bot_empire_id: bot_eid,
            opp_prt: cur_game.opp_prt.clone(),
            opp_label: cur_game.opp_label.clone(),
            map_size: cur_game.map_size.clone(),
            winner_empire,
            bot_score,
            opp_score,
            final_year: next_u.year,
            bot_planets: count_empire_planets(&next_u, bot_eid),
            opp_planets: count_empire_planets(&next_u, opp_eid),
            fault_count: next_fault_count,
        };

        let next_idx = if cur_game_idx + 1 < run.games_total {
            Some(cur_game_idx + 1)
        } else {
            None
        };
        let partial_summary = state
            .arena
            .db
            .finalize_game_and_update_partial(series_id, &completed_game, &next_curve, next_idx)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;

        if let Some(next_game_idx) = next_idx {
            let next_game = games.get(next_game_idx).cloned().ok_or_else(|| {
                ApiError(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Missing next series game index {}", next_game_idx),
                )
            })?;
            let bot_name_clone = run.bot_name.clone();
            let bot_prt = run.bot_prt;
            let total_games = run.games_total;
            let db_next = state.arena.db.clone();
            let (ng_u, ng_pending, ng_curve, turn_request) = tokio::task::spawn_blocking(
                move || -> Result<(UniverseState, Vec<ArenaTurnRecord>, Vec<ArenaScorePoint>, BotTurnRequest), ApiError> {
                    let nu = spawn_arena_game_universe(&bot_name_clone, bot_prt, &next_game)
                        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                    let init_stats = compute_empire_turn_stats(&nu);
                    let pc = vec![ArenaTurnRecord {
                        year: nu.year,
                        universe: nu.clone(),
                        replays: vec![],
                    }];
                    let sc = vec![ArenaScorePoint {
                        year: nu.year,
                        stats: init_stats,
                    }];
                    let tr = build_bot_turn_request(
                        series_id,
                        next_game_idx,
                        total_games,
                        next_game.bot_empire_id,
                        None,
                        &nu,
                    )?;
                    let snap = CheckpointSnapshot {
                        series_id,
                        game_index: next_game_idx,
                        bot_state: None,
                        universe: nu.clone(),
                        pending_chunk: pc.clone(),
                        score_curve: sc.clone(),
                        fault_count: 0,
                        consecutive_faults: 0,
                    };
                    persist_checkpoint_sync(&db_next, &snap)
                        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                    Ok((nu, pc, sc, tr))
                },
            )
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Next game join: {}", e)))??;

            run.game_index = next_game_idx;
            run.universe = ng_u;
            run.bot_state = None;
            run.pending_chunk = ng_pending;
            run.score_curve = ng_curve;
            run.fault_count = 0;
            run.consecutive_faults = 0;
            run.last_touched = Instant::now();

            return Ok(Json(StepRunResponse {
                status: "next_game",
                series_id,
                game_index: next_game_idx,
                total_games: partial_summary.games_total,
                games_completed: partial_summary.games_completed,
                completed_game: Some(completed_game),
                series_summary: Some(partial_summary),
                promoted_to: None,
                demoted_to: None,
                turn_request: Some(turn_request),
            }));
        }

        // Last game completed: finalize series, apply Glicko-2 & tier change, prune old chunks.
        let finalized = state
            .arena
            .db
            .complete_series(series_id)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        drop(run);
        state.arena.remove_active_run(series_id);
        if let Err(err) = state.arena.prune_chunks_async().await {
            eprintln!("Arena chunk pruning failed after series #{}: {}", series_id, err);
        }

        return Ok(Json(StepRunResponse {
            status: "completed",
            series_id,
            game_index: completed_game.game_index,
            total_games: finalized.summary.games_total,
            games_completed: finalized.summary.games_completed,
            completed_game: Some(completed_game),
            series_summary: Some(finalized.summary),
            promoted_to: finalized.promoted_to,
            demoted_to: finalized.demoted_to,
            turn_request: None,
        }));
    }

    // Normal mid-game step: flush any full chunks + save per-turn checkpoint + build next request off async threads.
    let (slices, consumed) = collect_full_chunks(&next_pending, false);
    let remaining_pending = next_pending[consumed..].to_vec();
    let g_idx = run.game_index;
    let total_games = run.games_total;
    let snap = CheckpointSnapshot {
        series_id,
        game_index: g_idx,
        bot_state: next_bot_state.clone(),
        universe: next_u.clone(),
        pending_chunk: remaining_pending.clone(),
        score_curve: next_curve.clone(),
        fault_count: next_fault_count,
        consecutive_faults: next_consec_faults,
    };
    let db_step = state.arena.db.clone();
    let turn_request = tokio::task::spawn_blocking(move || -> Result<BotTurnRequest, ApiError> {
        flush_chunks_sync(&db_step, series_id, g_idx, &slices)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        persist_checkpoint_sync(&db_step, &snap)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        build_bot_turn_request(series_id, g_idx, total_games, bot_eid, snap.bot_state, &snap.universe)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Step persist join: {}", e)))??;

    run.universe = next_u;
    run.bot_state = next_bot_state;
    run.pending_chunk = remaining_pending;
    run.score_curve = next_curve;
    run.fault_count = next_fault_count;
    run.consecutive_faults = next_consec_faults;
    run.last_touched = Instant::now();

    Ok(Json(StepRunResponse {
        status: "playing",
        series_id,
        game_index: g_idx,
        total_games,
        games_completed: srow.games_completed,
        completed_game: None,
        series_summary: None,
        promoted_to: None,
        demoted_to: None,
        turn_request: Some(turn_request),
    }))
}

async fn abandon_run(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(series_id): Path<i64>,
) -> Result<Json<ArenaSeriesSummaryRow>, ApiError> {
    if !state.arena.check_rate_limit(user.id) {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Arena rate limit exceeded".to_string(),
        ));
    }
    let _pre = check_series_ownership(&state.arena.db, series_id, user.id)?;
    let _guard = state.arena.lock_series(series_id).await;
    let row = state
        .arena
        .db
        .abandon_series(series_id, user.id)
        .map_err(|e| match e.as_str() {
            "FORBIDDEN" => ApiError(
                StatusCode::FORBIDDEN,
                "You do not own this Arena series".to_string(),
            ),
            _ => ApiError(StatusCode::INTERNAL_SERVER_ERROR, e),
        })?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Arena series not found".to_string()))?;
    state.arena.remove_active_run(series_id);
    Ok(Json(row))
}

#[derive(Serialize)]
struct SeriesDetailResponse {
    series: ArenaSeriesSummaryRow,
    games: Vec<ArenaGameRow>,
}

async fn get_series_detail(
    State(state): State<AppState>,
    Path(series_id): Path<i64>,
) -> Result<Json<SeriesDetailResponse>, ApiError> {
    let series = state
        .arena
        .db
        .get_series_summary(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Arena series not found".to_string()))?;
    let games = state
        .arena
        .db
        .get_series_games(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(SeriesDetailResponse { series, games }))
}

fn ensure_replay_unlocked(
    db: &ArenaDb,
    series_id: i64,
    game_index: usize,
) -> Result<(ArenaSeriesSummaryRow, ArenaGameRow), ApiError> {
    let series = db
        .get_series_summary(series_id)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Arena series not found".to_string()))?;
    let Some((unlocked, game)) = db
        .is_pair_replay_unlocked(series_id, game_index)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
    else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "Arena game not found".to_string(),
        ));
    };
    if !unlocked {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Replay is locked until both games in this mirrored pair complete".to_string(),
        ));
    }
    Ok((series, game))
}

#[derive(Deserialize, Default)]
struct ArenaGameStateQuery {
    #[serde(default)]
    pov: Option<String>,
    #[serde(default)]
    empire_id: Option<EmpireId>,
    #[serde(default)]
    turn_id: Option<i64>,
}

async fn get_arena_game_state(
    State(state): State<AppState>,
    Path((series_id, game_index)): Path<(i64, usize)>,
    Query(query): Query<ArenaGameStateQuery>,
) -> Result<Json<crate::api::GameStateResponse>, ApiError> {
    let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)?;
    let (series, game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let target_year = query.turn_id.map(|t| t.max(0) as u32);
    let _permit = state
        .arena
        .decode_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Decode semaphore closed".to_string()))?;
    let db = state.arena.db.clone();
    let resp = tokio::task::spawn_blocking(move || -> Result<crate::api::GameStateResponse, ApiError> {
        let Some(blob) = db
            .load_turn_chunk_blob(series_id, game_index, target_year)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        else {
            return Err(ApiError(
                StatusCode::GONE,
                "Detailed turn replay chunks for this series have been pruned; score graphs remain available".to_string(),
            ));
        };
        let chunk = decompress_turn_chunk(&blob)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let record = match target_year {
            Some(y) => chunk.into_iter().find(|r| r.year == y),
            None => chunk.into_iter().last(),
        }
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Turn year not found".to_string()))?;
        let total_turns = game.final_year.saturating_sub(2400) + 1;
        let stored = arena_game_to_stored(series_id, &series.bot_name, &game, record, total_turns);
        build_spectator_state_response(&stored, pov_empire)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Worker join: {}", e)))??;
    Ok(Json(resp))
}

async fn get_arena_game_history(
    State(state): State<AppState>,
    Path((series_id, game_index)): Path<(i64, usize)>,
) -> Result<Json<HistoryResponse>, ApiError> {
    let (_series, game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let metas = state
        .arena
        .db
        .list_chunk_metas(series_id, game_index)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let mut battle_years = std::collections::BTreeSet::new();
    let mut years = Vec::new();
    for m in metas {
        for by in m.battle_years {
            battle_years.insert(by);
        }
        for y in m.start_year..=m.end_year {
            years.push(y);
        }
    }
    let nodes: Vec<TurnNodeMeta> = years
        .into_iter()
        .map(|y| TurnNodeMeta {
            id: y as i64,
            parent_id: if y > 2400 { Some((y - 1) as i64) } else { None },
            year: y,
            branch_name: "Main".to_string(),
            has_battles: battle_years.contains(&y),
            battle_count: u32::from(battle_years.contains(&y)),
            friendly_ships_lost: 0,
            enemy_ships_lost: 0,
            friendly_kt_lost: 0,
            enemy_kt_lost: 0,
            battles: vec![],
            created_at: game.completed_at.clone().unwrap_or_default(),
        })
        .collect();
    let current_turn_id = nodes
        .last()
        .map(|n| n.id)
        .unwrap_or(game.final_year as i64);
    Ok(Json(HistoryResponse {
        game_id: arena_virtual_game_id(series_id, game_index),
        current_turn_id,
        nodes,
    }))
}

async fn get_arena_game_replays(
    State(state): State<AppState>,
    Path((series_id, game_index, turn_id)): Path<(i64, usize, i64)>,
    Query(query): Query<ArenaGameStateQuery>,
) -> Result<Json<TurnReplaysResponse>, ApiError> {
    let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)?;
    let (_series, _game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let target_year = turn_id.max(0) as u32;
    let _permit = state
        .arena
        .decode_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Decode semaphore closed".to_string()))?;
    let db = state.arena.db.clone();
    let replays = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let Some(blob) = db
            .load_turn_chunk_blob(series_id, game_index, Some(target_year))
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        else {
            return Err(ApiError(
                StatusCode::GONE,
                "Replay chunks pruned".to_string(),
            ));
        };
        let chunk = decompress_turn_chunk(&blob)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let record = chunk
            .into_iter()
            .find(|r| r.year == target_year)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Turn year not found".to_string()))?;
        let filtered = match pov_empire {
            Some(eid) => record
                .replays
                .into_iter()
                .filter(|r| r.participants.contains(&eid))
                .collect(),
            None => record.replays,
        };
        Ok(filtered)
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("Worker join: {}", e)))??;
    Ok(Json(TurnReplaysResponse {
        game_id: arena_virtual_game_id(series_id, game_index),
        turn_id,
        year: target_year,
        replays,
    }))
}

async fn get_arena_game_score_history(
    State(state): State<AppState>,
    Path((series_id, game_index)): Path<(i64, usize)>,
) -> Result<Json<ScoreHistoryResponse>, ApiError> {
    let (series, game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let curve = state
        .arena
        .db
        .load_score_curve(series_id, game_index)
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
        .unwrap_or_default();

    let bot_eid = game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
    let empires = vec![
        ScoreEmpireInfo {
            id: bot_eid,
            team_id: bot_eid as u8,
            name: series.bot_name.clone(),
            is_human: true,
            prt_label: Some(series.bot_prt.clone()),
            ai_difficulty: Some("Bot".to_string()),
            eliminated_year: if game.bot_planets == 0 {
                Some(game.final_year)
            } else {
                None
            },
        },
        ScoreEmpireInfo {
            id: opp_eid,
            team_id: opp_eid as u8,
            name: game.opp_label.clone(),
            is_human: false,
            prt_label: Some(game.opp_prt.clone()),
            ai_difficulty: Some(game.opp_difficulty.clone()),
            eliminated_year: if game.opp_planets == 0 {
                Some(game.final_year)
            } else {
                None
            },
        },
    ];
    let points: Vec<ScoreTurnPoint> = curve
        .into_iter()
        .map(|p| ScoreTurnPoint {
            turn_id: p.year as i64,
            year: p.year,
            empires: p.stats,
            battle_count: 0,
            friendly_kt_lost: 0,
            enemy_kt_lost: 0,
            friendly_ships_lost: 0,
            enemy_ships_lost: 0,
        })
        .collect();
    let branch_tip_year = points.last().map(|p| p.year).unwrap_or(game.final_year);
    Ok(Json(ScoreHistoryResponse {
        game_id: arena_virtual_game_id(series_id, game_index),
        game_name: format!("Arena #{} G{}: {} vs {}", series_id, game_index + 1, series.bot_name, game.opp_label),
        branch_name: "Main".to_string(),
        current_turn_id: branch_tip_year as i64,
        branch_tip_year,
        is_past_turn: false,
        full_branch: true,
        human_empire_id: bot_eid,
        victory_state: VictoryState::Victory,
        public_scores: true,
        reveal_all_empires: true,
        spectator: true,
        empires,
        points,
        turning_point_battle: None,
        top_battles: vec![],
        war_totals: crate::api::CampaignWarTotals::default(),
    }))
}
