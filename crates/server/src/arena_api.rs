use crate::api::{
    build_spectator_state_response, parse_pov_empire, resolve_game_turn_with_bot_orders, AppState,
    CampaignWarTotals, HistoryResponse, ScoreEmpireInfo, ScoreHistoryResponse, ScoreTurnPoint,
    TurnReplaysResponse, TurningPointBattle, VictoryState,
};
use crate::arena_db::{
    ArenaBotRow, ArenaCheckpoint, ArenaDb, ArenaGameRow, ArenaLineageEntry, ArenaSeriesSummaryRow,
    HumanTurnEnvelope, NewSeriesGameSeed, NewSeriesSpec, PlayableWasmBotRow, WasmUploadParams,
    WorkerDbError,
};
use crate::auth::{extract_bearer_token, hash_token, UserInfo};
use crate::db::{SeatInfo, StoredGame, TimelineState, TurnBattleSiteMeta, TurnBattleSummary, TurnNodeMeta};
use arena_core::{
    collect_full_chunks, compress_bytes_zstd, compress_turn_chunk, compress_universe,
    compute_house_ai_orders, constant_time_eq, count_empire_planets,
    decompress_bytes_zstd_bounded, decompress_turn_chunk, decompress_universe,
    evaluate_arena_game_over, parse_stock_prt, prt_code, sha256_hex, spawn_arena_universe,
    summarize_arena_replays, tier_pair_specs, validate_bot_state, validate_orders_strings,
    validate_single_line_str, ArenaBattleSiteSummary, ArenaScorePoint, ArenaTurnBattleSummary,
    ArenaTurnRecord, BotCategory, BotTurnRequest, FailJobRequest, GameResultSummary, GauntletTier,
    HeartbeatResponse, SeatSpawnSpec, SubmitGameResultRequest, SubmitHumanTurnRequest,
    SubmitValidationRequest, ARENA_PROTOCOL_VERSION, DEFAULT_MAX_ARENA_TURNS,
    DEFAULT_TIME_BUDGET_MS, MAX_WASM_ARTIFACT_BYTES, WASM_MAGIC_V1, ZSTD_FRAME_MAGIC,
};
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rand::rngs::OsRng;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sim_core::rules::{compute_empire_turn_stats, team_of};
use sim_core::state::{AiDifficulty, EmpireId, EmpireOrders, Prt, UniverseState};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, Semaphore};

const MAX_BOT_NAME_CHARS: usize = 32;
const MAX_IDEMPOTENCY_KEY_CHARS: usize = 64;
const MAX_ACTIVE_RUNS_IN_RAM: usize = 6;
const DEFAULT_MAX_DAILY_HUMAN_TURNS: i64 = 2000;
const INTERACTIVE_WAKE_DEBOUNCE_SECS: u64 = 5;
const WORKER_LIVE_WINDOW_SECS: u64 = 25;
const MAX_CLAIM_WAIT_SECS: u64 = 25;
const MAX_WORKER_HUMAN_TURN_BODY_BYTES: usize = 4 * 1024 * 1024;
const IDLE_EVICT_SECS: u64 = 10 * 60;
const RATE_BURST_TOKENS: f64 = 20.0;
const RATE_REFILL_PER_SEC: f64 = 10.0;
const RATE_BUCKET_STALE_SECS: u64 = 120;
const RATE_PRUNE_THRESHOLD: usize = 256;
const LOCK_PRUNE_THRESHOLD: usize = 64;
const MAX_CONCURRENT_CHUNK_DECODES: usize = 2;
const MAX_CONCURRENT_WASM_UPLOADS: usize = 2;
const DEFAULT_REPLAY_BUDGET_MB: u64 = 250;
const DEFAULT_MAX_WASM_STORAGE_MB: u64 = 128;
const DEFAULT_MAX_DAILY_WORKER_JOBS: i64 = 200;
const MAX_ARENA_STEP_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKER_CHUNK_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_WORKER_RESULT_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKER_SMALL_JSON_BYTES: usize = 64 * 1024;
const LEASE_SWEEP_INTERVAL_SECS: u64 = 60;
const LEASE_SWEEP_OPPORTUNISTIC_THROTTLE_SECS: u64 = 30;
const BODY_READ_TIMEOUT_SECS: u64 = 30;
const FLY_WAKE_FAILURE_BACKOFF_SECS: u64 = 5;
const FLY_WAKE_TIMEOUT_SECS: u64 = 10;

#[derive(Debug, Clone)]
pub struct ArenaApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ArenaApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    fn from_worker_db_err(e: WorkerDbError) -> Self {
        match e {
            WorkerDbError::NotFound(m) => Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", m),
            WorkerDbError::Forbidden(m) => Self::new(StatusCode::FORBIDDEN, "FORBIDDEN", m),
            WorkerDbError::LeaseLost(m) => Self::new(StatusCode::CONFLICT, "LEASE_LOST", m),
            WorkerDbError::Conflict(m) => Self::new(StatusCode::CONFLICT, "CONFLICT", m),
            WorkerDbError::BadRequest(m) => Self::new(StatusCode::BAD_REQUEST, "VALIDATION", m),
            WorkerDbError::Internal(m) => Self::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", m),
        }
    }
}

impl IntoResponse for ArenaApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({
                "error": self.message,
                "code": self.code,
            })),
        )
            .into_response()
    }
}

fn require_user(state: &AppState, headers: &HeaderMap) -> Result<UserInfo, ArenaApiError> {
    let token = extract_bearer_token(headers).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Authentication required",
        )
    })?;
    let hash = hash_token(token);
    state
        .db
        .find_user_by_token_hash(&hash)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Invalid or expired token",
            )
        })
}

fn optional_user(state: &AppState, headers: &HeaderMap) -> Result<Option<UserInfo>, ArenaApiError> {
    if headers.get(AUTHORIZATION).is_none() {
        return Ok(None);
    }
    require_user(state, headers).map(Some)
}

fn require_worker_auth(state: &AppState, headers: &HeaderMap) -> Result<String, ArenaApiError> {
    let Some(expected) = state.arena.worker_secret.as_deref() else {
        // When ARENA_WORKER_SECRET is unset, Stage 2 internal routes appear nonexistent.
        return Err(ArenaApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Not found",
        ));
    };
    let provided = extract_bearer_token(headers).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Missing worker bearer token",
        )
    })?;
    if !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
        return Err(ArenaApiError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Invalid worker bearer token",
        ));
    }
    let worker_id = headers
        .get("x-arena-worker-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(|c| c.is_control()))
        .unwrap_or("unknown")
        .to_string();
    Ok(worker_id)
}

fn require_lease_token(headers: &HeaderMap) -> Result<String, ArenaApiError> {
    headers
        .get("x-arena-lease-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(|s| s.to_string())
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::CONFLICT,
                "LEASE_LOST",
                "Missing X-Arena-Lease-Token header",
            )
        })
}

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

#[derive(Default)]
struct WakeState {
    in_flight: bool,
    last_success: Option<Instant>,
    last_failure: Option<Instant>,
}

struct WakeFinishGuard {
    state: Arc<Mutex<WakeState>>,
    succeeded: bool,
}

impl Drop for WakeFinishGuard {
    fn drop(&mut self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.in_flight = false;
        let now = Instant::now();
        if self.succeeded {
            st.last_success = Some(now);
        } else {
            st.last_failure = Some(now);
        }
    }
}

fn is_valid_fly_slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn validate_fly_api_base(raw: &str) -> Option<String> {
    let base = raw.trim().trim_end_matches('/');
    if base.is_empty()
        || base.bytes().any(|b| {
            b.is_ascii_control()
                || b.is_ascii_whitespace()
                || matches!(b, b'?' | b'#' | b'@' | b'\\')
        })
    {
        return None;
    }
    let (is_http, rest) = if let Some(r) = base.strip_prefix("https://") {
        (false, r)
    } else {
        (true, base.strip_prefix("http://")?)
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.is_empty() || path.split('/').any(|seg| seg == "..") {
        return None;
    }
    if is_http {
        let host = if let Some(r) = authority.strip_prefix('[') {
            let end = r.find(']')?;
            let port_part = &r[end + 1..];
            if !port_part.is_empty() {
                let port_s = port_part.strip_prefix(':')?;
                if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
            &authority[..=end + 1]
        } else if let Some((h, port_s)) = authority.rsplit_once(':') {
            if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            h
        } else {
            authority
        };
        if !matches!(host, "127.0.0.1" | "[::1]" | "localhost") {
            return None;
        }
    }
    Some(base.to_string())
}

pub struct FlyWakeConfig {
    pub app: String,
    pub machine_id: String,
    pub api_token: String,
    pub api_base: String,
    pub debounce_secs: u64,
}

impl FlyWakeConfig {
    pub fn from_parts(
        app: &str,
        machine_id: &str,
        api_token: &str,
        api_base: &str,
        debounce_secs: u64,
    ) -> Option<Self> {
        let app = app.trim();
        let machine_id = machine_id.trim();
        let api_token = api_token.trim();
        if !is_valid_fly_slug(app) || !is_valid_fly_slug(machine_id) || api_token.is_empty() {
            return None;
        }
        let api_base = validate_fly_api_base(api_base)?;
        Some(Self {
            app: app.to_string(),
            machine_id: machine_id.to_string(),
            api_token: api_token.to_string(),
            api_base,
            debounce_secs,
        })
    }

    pub fn is_valid(&self) -> bool {
        is_valid_fly_slug(&self.app)
            && is_valid_fly_slug(&self.machine_id)
            && !self.api_token.trim().is_empty()
            && validate_fly_api_base(&self.api_base).is_some()
    }

    pub fn from_env() -> Option<Self> {
        let app = std::env::var("ARENA_FLY_WORKER_APP").ok();
        let machine_id = std::env::var("ARENA_FLY_WORKER_MACHINE_ID").ok();
        let api_token = std::env::var("ARENA_FLY_API_TOKEN").ok();
        let app_s = app.as_deref().map(str::trim).unwrap_or("");
        let mid_s = machine_id.as_deref().map(str::trim).unwrap_or("");
        let tok_s = api_token.as_deref().map(str::trim).unwrap_or("");
        if app_s.is_empty() && mid_s.is_empty() && tok_s.is_empty() {
            return None;
        }
        if app_s.is_empty() || mid_s.is_empty() || tok_s.is_empty() {
            let mut missing = Vec::new();
            if app_s.is_empty() {
                missing.push("ARENA_FLY_WORKER_APP");
            }
            if mid_s.is_empty() {
                missing.push("ARENA_FLY_WORKER_MACHINE_ID");
            }
            if tok_s.is_empty() {
                missing.push("ARENA_FLY_API_TOKEN");
            }
            eprintln!(
                "Arena Fly worker wake disabled: incomplete ARENA_FLY_* env vars (missing: {})",
                missing.join(", ")
            );
            return None;
        }
        let api_base = std::env::var("ARENA_FLY_API_BASE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://api.machines.dev".to_string());
        let cfg = Self::from_parts(app_s, mid_s, tok_s, &api_base, 30);
        if cfg.is_none() {
            eprintln!("Arena Fly worker wake disabled: invalid ARENA_FLY_* configuration");
        }
        cfg
    }
}

pub struct ArenaRunManagerConfig {
    pub replay_budget_bytes: u64,
    pub disable_rate_limit: bool,
    pub worker_secret: Option<String>,
    pub max_wasm_storage_bytes: u64,
    pub max_daily_worker_jobs: i64,
    pub fly_wake: Option<FlyWakeConfig>,
}

pub struct ArenaRunManager {
    pub db: Arc<ArenaDb>,
    active_runs: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<ActiveArenaRun>>>>,
    series_locks: Mutex<HashMap<i64, Weak<tokio::sync::Mutex<()>>>>,
    rate_limits: Mutex<HashMap<i64, TokenBucket>>,
    decode_semaphore: Arc<Semaphore>,
    upload_semaphore: Arc<Semaphore>,
    replay_budget_bytes: u64,
    disable_rate_limit: bool,
    pub worker_secret: Option<String>,
    pub max_wasm_storage_bytes: u64,
    pub max_daily_worker_jobs: i64,
    pub max_daily_human_turns: i64,
    fly_wake: Option<FlyWakeConfig>,
    fly_agent: Option<ureq::Agent>,
    wake_state: Arc<Mutex<WakeState>>,
    last_lease_sweep: Mutex<Option<Instant>>,
    job_notify: Arc<Notify>,
    human_turn_waiters: Mutex<HashMap<(i64, i64), Weak<Notify>>>,
    last_worker_seen: Mutex<Option<Instant>>,
}

impl ArenaRunManager {
    pub fn new(db: Arc<ArenaDb>) -> Self {
        let budget_mb = std::env::var("STARS_ARENA_REPLAY_BUDGET_MB")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_REPLAY_BUDGET_MB);
        let wasm_mb = std::env::var("ARENA_MAX_WASM_STORAGE_MB")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MAX_WASM_STORAGE_MB);
        let max_daily_worker_jobs = std::env::var("ARENA_MAX_DAILY_WORKER_JOBS")
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MAX_DAILY_WORKER_JOBS);
        let worker_secret = std::env::var("ARENA_WORKER_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let disable_rate_limit = std::env::var("STARS_ARENA_DISABLE_RATELIMIT")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let fly_wake = FlyWakeConfig::from_env();
        eprintln!(
            "Arena Stage 2 config: internal_api={}, fly_wake={}",
            if worker_secret.is_some() {
                "enabled"
            } else {
                "disabled (ARENA_WORKER_SECRET unset)"
            },
            match &fly_wake {
                Some(w) => format!(
                    "enabled (app={}, machine={}, api_base={})",
                    w.app, w.machine_id, w.api_base
                ),
                None => "disabled".to_string(),
            }
        );
        Self::with_config(
            db,
            ArenaRunManagerConfig {
                replay_budget_bytes: budget_mb.saturating_mul(1024 * 1024),
                disable_rate_limit,
                worker_secret,
                max_wasm_storage_bytes: wasm_mb.saturating_mul(1024 * 1024),
                max_daily_worker_jobs,
                fly_wake,
            },
        )
    }

    pub fn with_options(
        db: Arc<ArenaDb>,
        replay_budget_bytes: u64,
        disable_rate_limit: bool,
    ) -> Self {
        Self::with_config(
            db,
            ArenaRunManagerConfig {
                replay_budget_bytes,
                disable_rate_limit,
                worker_secret: None,
                max_wasm_storage_bytes: DEFAULT_MAX_WASM_STORAGE_MB * 1024 * 1024,
                max_daily_worker_jobs: DEFAULT_MAX_DAILY_WORKER_JOBS,
                fly_wake: None,
            },
        )
    }

    pub fn with_config(db: Arc<ArenaDb>, cfg: ArenaRunManagerConfig) -> Self {
        let fly_wake = cfg.fly_wake.filter(|w| {
            let ok = w.is_valid();
            if !ok {
                eprintln!("Arena Fly worker wake disabled: invalid FlyWakeConfig");
            }
            ok
        });
        let fly_agent = fly_wake.as_ref().map(|_| {
            ureq::AgentBuilder::new()
                .redirects(0)
                .timeout_connect(Duration::from_secs(5))
                .timeout_read(Duration::from_secs(5))
                .timeout_write(Duration::from_secs(5))
                .timeout(Duration::from_secs(FLY_WAKE_TIMEOUT_SECS))
                .build()
        });
        let max_daily_human_turns = std::env::var("ARENA_MAX_DAILY_HUMAN_TURNS")
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(DEFAULT_MAX_DAILY_HUMAN_TURNS);
        Self {
            db,
            active_runs: Mutex::new(HashMap::new()),
            series_locks: Mutex::new(HashMap::new()),
            rate_limits: Mutex::new(HashMap::new()),
            decode_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_CHUNK_DECODES)),
            upload_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_WASM_UPLOADS)),
            replay_budget_bytes: cfg.replay_budget_bytes,
            disable_rate_limit: cfg.disable_rate_limit,
            worker_secret: cfg.worker_secret.filter(|s| !s.trim().is_empty()),
            max_wasm_storage_bytes: cfg.max_wasm_storage_bytes,
            max_daily_worker_jobs: cfg.max_daily_worker_jobs,
            max_daily_human_turns,
            fly_wake,
            fly_agent,
            wake_state: Arc::new(Mutex::new(WakeState::default())),
            last_lease_sweep: Mutex::new(None),
            job_notify: Arc::new(Notify::new()),
            human_turn_waiters: Mutex::new(HashMap::new()),
            last_worker_seen: Mutex::new(None),
        }
    }

    pub fn is_worker_enabled(&self) -> bool {
        self.worker_secret.is_some()
    }

    pub fn notify_job_available(&self) {
        self.job_notify.notify_waiters();
    }

    pub fn mark_worker_seen(&self) {
        let mut last = self.last_worker_seen.lock().unwrap_or_else(|e| e.into_inner());
        *last = Some(Instant::now());
    }

    pub fn human_turn_waiter(&self, game_id: i64, turn_id: i64) -> Arc<Notify> {
        let mut map = self.human_turn_waiters.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&(game_id, turn_id)).and_then(|w| w.upgrade()) {
            return existing;
        }
        map.retain(|_, v| v.strong_count() > 0);
        let notify = Arc::new(Notify::new());
        map.insert((game_id, turn_id), Arc::downgrade(&notify));
        notify
    }

    pub fn notify_human_turn_done(&self, game_id: i64, turn_id: i64) {
        let waiter = {
            let mut map = self.human_turn_waiters.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&(game_id, turn_id)).and_then(|w| w.upgrade())
        };
        if let Some(w) = waiter {
            w.notify_waiters();
        }
    }

    /// Wakes the worker immediately for an interactive human-vs-WASM turn unless it was recently active.
    pub fn maybe_wake_worker_interactive(&self) {
        self.notify_job_available();
        let live = self
            .last_worker_seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() < Duration::from_secs(WORKER_LIVE_WINDOW_SECS));
        if live {
            return;
        }
        self.maybe_wake_worker_with_debounce(INTERACTIVE_WAKE_DEBOUNCE_SECS);
    }

    /// Sweeps expired worker leases and wakes the worker if any `pending` jobs exist.
    pub async fn sweep_expired_leases_and_wake(&self, force: bool) {
        if self.worker_secret.is_none() {
            return;
        }
        let now = Instant::now();
        {
            let mut last = self.last_lease_sweep.lock().unwrap_or_else(|e| e.into_inner());
            if !force {
                if let Some(prev) = *last {
                    if now.duration_since(prev)
                        < Duration::from_secs(LEASE_SWEEP_OPPORTUNISTIC_THROTTLE_SECS)
                    {
                        return;
                    }
                }
            }
            *last = Some(now);
        }
        let db = self.db.clone();
        match tokio::task::spawn_blocking(move || db.sweep_expired_leases_and_has_pending()).await {
            Ok(Ok(true)) => self.maybe_wake_worker(),
            Ok(Ok(false)) => {}
            Ok(Err(e)) => eprintln!("Arena expired lease sweep failed: {}", e),
            Err(e) => eprintln!("Arena expired lease sweep join failed: {}", e),
        }
    }

    /// Spawns a weak-referenced startup + 60 s background timer sweeping expired worker leases.
    pub fn start_background_sweeper(self: &Arc<Self>) {
        if self.worker_secret.is_none() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(self);
        handle.spawn(async move {
            if let Some(mgr) = weak.upgrade() {
                mgr.sweep_expired_leases_and_wake(true).await;
            } else {
                return;
            }
            loop {
                tokio::time::sleep(Duration::from_secs(LEASE_SWEEP_INTERVAL_SECS)).await;
                let Some(mgr) = weak.upgrade() else {
                    break;
                };
                mgr.sweep_expired_leases_and_wake(true).await;
            }
        });
    }

    /// Best-effort debounced Fly Machines wake call (30 s after success, 5 s backoff after failure).
    pub fn maybe_wake_worker(&self) {
        self.notify_job_available();
        let debounce = self
            .fly_wake
            .as_ref()
            .map(|c| c.debounce_secs)
            .unwrap_or(30);
        self.maybe_wake_worker_with_debounce(debounce);
    }

    fn maybe_wake_worker_with_debounce(&self, debounce_secs: u64) {
        let (Some(cfg), Some(agent)) = (self.fly_wake.as_ref(), self.fly_agent.as_ref()) else {
            return;
        };
        let now = Instant::now();
        {
            let mut st = self.wake_state.lock().unwrap_or_else(|e| e.into_inner());
            if st.in_flight {
                return;
            }
            if let Some(prev) = st.last_success {
                if now.duration_since(prev) < Duration::from_secs(debounce_secs) {
                    return;
                }
            }
            if let Some(prev_fail) = st.last_failure {
                if now.duration_since(prev_fail) < Duration::from_secs(FLY_WAKE_FAILURE_BACKOFF_SECS)
                {
                    return;
                }
            }
            st.in_flight = true;
        }
        let url = format!(
            "{}/v1/apps/{}/machines/{}/start",
            cfg.api_base.trim_end_matches('/'),
            cfg.app,
            cfg.machine_id
        );
        let app = cfg.app.clone();
        let machine_id = cfg.machine_id.clone();
        let token = cfg.api_token.clone();
        let agent = agent.clone();
        let wake_state = self.wake_state.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = WakeFinishGuard {
                state: wake_state,
                succeeded: false,
            };
            match agent
                .post(&url)
                .set("Authorization", &format!("Bearer {}", token))
                .call()
            {
                Ok(resp) => {
                    guard.succeeded = true;
                    eprintln!(
                        "Arena Fly worker wake succeeded: app={} machine={} HTTP {}",
                        app,
                        machine_id,
                        resp.status()
                    );
                }
                Err(ureq::Error::Status(code, _)) => {
                    eprintln!(
                        "Arena Fly worker wake request failed (best-effort): app={} machine={} HTTP {}",
                        app, machine_id, code
                    );
                }
                Err(ureq::Error::Transport(err)) => {
                    eprintln!(
                        "Arena Fly worker wake request failed (best-effort): app={} machine={} {:?} ({})",
                        app,
                        machine_id,
                        err.kind(),
                        err.message().unwrap_or("")
                    );
                }
            }
        });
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
        let restored =
            tokio::task::spawn_blocking(move || -> Result<Option<ActiveArenaRun>, String> {
                let Some(cp) = db.load_checkpoint(series_id)? else {
                    return Ok(None);
                };
                let Some(srow) = db.get_series_summary(series_id)? else {
                    return Ok(None);
                };
                if srow.status != "in_progress" || srow.runner != "remote" {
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

fn spawn_arena_game_universe(
    bot_name: &str,
    bot_prt: Prt,
    game: &ArenaGameRow,
) -> Result<UniverseState, String> {
    let opp_prt = parse_stock_prt(&game.opp_prt)
        .ok_or_else(|| format!("Corrupt Arena opp_prt '{}'", game.opp_prt))?;
    let opp_diff = arena_core::parse_difficulty(game.opp_difficulty.as_deref().unwrap_or("Standard"));
    let opp_cheese = arena_core::parse_cheese(game.opp_cheese.as_deref());
    let bot_eid = game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
    Ok(spawn_arena_universe(
        game.seed,
        game.num_planets,
        &game.map_size,
        SeatSpawnSpec {
            empire_id: bot_eid,
            name: bot_name,
            prt: bot_prt,
            difficulty: AiDifficulty::Standard,
            cheese: None,
        },
        SeatSpawnSpec {
            empire_id: opp_eid,
            name: &game.opp_label,
            prt: opp_prt,
            difficulty: opp_diff,
            cheese: opp_cheese,
        },
    ))
}

fn build_bot_turn_request(
    series_id: i64,
    game_index: usize,
    total_games: usize,
    bot_empire_id: EmpireId,
    bot_state: Option<String>,
    u: &UniverseState,
) -> Result<BotTurnRequest, ArenaApiError> {
    let view = build_player_view(u, bot_empire_id).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            "Bot empire missing from arena universe",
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
        fuel_budget: None,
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

fn compute_battle_summaries_from_chunks_sync(
    db: &ArenaDb,
    series_id: i64,
    game_index: usize,
) -> Result<Vec<ArenaTurnBattleSummary>, String> {
    let chunk_indices = db.list_battle_chunk_indices(series_id, game_index)?;
    let mut out = Vec::new();
    for ci in chunk_indices {
        let Some(blob) = db.load_turn_chunk_blob_by_index(series_id, game_index, ci)? else {
            continue;
        };
        let chunk = decompress_turn_chunk(&blob)?;
        for rec in chunk {
            if !rec.replays.is_empty() {
                out.push(ArenaTurnBattleSummary {
                    year: rec.year,
                    battles: summarize_arena_replays(&rec.replays),
                });
            }
        }
    }
    out.sort_by_key(|s| s.year);
    out.dedup_by_key(|s| s.year);
    if db.has_any_turn_chunks(series_id, game_index)? {
        db.save_game_battle_summaries(series_id, game_index, &out)?;
    }
    Ok(out)
}

async fn load_or_compute_arena_battle_summaries(
    state: &AppState,
    series_id: i64,
    game_index: usize,
) -> Result<Vec<ArenaTurnBattleSummary>, ArenaApiError> {
    let db = state.arena.db.clone();
    if let Some(cached) = tokio::task::spawn_blocking(move || db.load_game_battle_summaries(series_id, game_index))
        .await
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
    {
        return Ok(cached);
    }
    let _permit = state
        .arena
        .decode_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Decode semaphore closed",
            )
        })?;
    let db_recheck = state.arena.db.clone();
    if let Some(cached) = tokio::task::spawn_blocking(move || db_recheck.load_game_battle_summaries(series_id, game_index))
        .await
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
    {
        return Ok(cached);
    }
    let db = state.arena.db.clone();
    tokio::task::spawn_blocking(move || compute_battle_summaries_from_chunks_sync(&db, series_id, game_index))
        .await
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))
}

fn project_arena_turn_battles(
    sites: &[ArenaBattleSiteSummary],
    friendly_eid: EmpireId,
) -> TurnBattleSummary {
    let f_is_1 = friendly_eid == 1;
    let mut summary = TurnBattleSummary::default();
    for s in sites {
        let (init_f, init_e, loss_f, loss_e, kt_f, kt_e, sb_f, sb_e) = if f_is_1 {
            (
                s.emp1_initial_ships,
                s.emp2_initial_ships,
                s.emp1_ships_lost,
                s.emp2_ships_lost,
                s.emp1_kt_lost,
                s.emp2_kt_lost,
                s.emp1_starbase_lost,
                s.emp2_starbase_lost,
            )
        } else {
            (
                s.emp2_initial_ships,
                s.emp1_initial_ships,
                s.emp2_ships_lost,
                s.emp1_ships_lost,
                s.emp2_kt_lost,
                s.emp1_kt_lost,
                s.emp2_starbase_lost,
                s.emp1_starbase_lost,
            )
        };
        summary.battle_count = summary.battle_count.saturating_add(1);
        summary.friendly_ships_lost = summary.friendly_ships_lost.saturating_add(loss_f);
        summary.enemy_ships_lost = summary.enemy_ships_lost.saturating_add(loss_e);
        summary.friendly_kt_lost = summary.friendly_kt_lost.saturating_add(kt_f);
        summary.enemy_kt_lost = summary.enemy_kt_lost.saturating_add(kt_e);
        summary.battles.push(TurnBattleSiteMeta {
            replay_index: s.replay_index,
            location_label: s.location_label.clone(),
            winner_empire: s.winner_empire,
            initial_friendly_ships: init_f,
            initial_enemy_ships: init_e,
            friendly_ships_lost: loss_f,
            enemy_ships_lost: loss_e,
            friendly_kt_lost: kt_f,
            enemy_kt_lost: kt_e,
            friendly_starbase_lost: sb_f,
            enemy_starbase_lost: sb_e,
        });
    }
    summary
}

fn require_json_content_type(headers: &HeaderMap) -> Result<(), ArenaApiError> {
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "VALIDATION",
                "Content-Type must be application/json",
            )
        })?;
    let base = ct.split(';').next().unwrap_or("").trim();
    if !base.eq_ignore_ascii_case("application/json") {
        return Err(ArenaApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "VALIDATION",
            "Content-Type must be application/json",
        ));
    }
    Ok(())
}

fn check_content_length_bound(
    headers: &HeaderMap,
    max_bytes: usize,
    label: &str,
) -> Result<(), ArenaApiError> {
    if let Some(cl_raw) = headers.get(CONTENT_LENGTH) {
        if let Ok(cl_str) = cl_raw.to_str() {
            if let Ok(cl) = cl_str.trim().parse::<u64>() {
                if cl > max_bytes as u64 {
                    return Err(ArenaApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "PAYLOAD_TOO_LARGE",
                        format!("{} exceeds {} byte limit", label, max_bytes),
                    ));
                }
            }
        }
    }
    Ok(())
}

async fn read_body_bounded(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
    label: &str,
) -> Result<Bytes, ArenaApiError> {
    check_content_length_bound(headers, max_bytes, label)?;
    let read_res = tokio::time::timeout(
        Duration::from_secs(BODY_READ_TIMEOUT_SECS),
        axum::body::to_bytes(body, max_bytes),
    )
    .await
    .map_err(|_| {
        ArenaApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "REQUEST_TIMEOUT",
            format!("{} read timed out after {}s", label, BODY_READ_TIMEOUT_SECS),
        )
    })?;
    read_res.map_err(|e| {
        let msg = e.to_string().to_ascii_lowercase();
        if msg.contains("length") || msg.contains("limit") {
            ArenaApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PAYLOAD_TOO_LARGE",
                format!("{} exceeds {} byte limit", label, max_bytes),
            )
        } else {
            ArenaApiError::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION",
                format!("Failed to read request body: {}", e),
            )
        }
    })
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
    let opp_is_bot = game.opp_difficulty.is_none();
    let opp_diff_label = game
        .opp_difficulty
        .clone()
        .unwrap_or_else(|| "WASM Bot".to_string());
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
            is_human: opp_is_bot,
            team_id: team_of(&record.universe, opp_eid),
            ai_difficulty: opp_diff_label,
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
        name: format!(
            "Arena #{} G{}: {} vs {}",
            series_id,
            game.game_index + 1,
            bot_name,
            game.opp_label
        ),
        mode: "arena".to_string(),
        status: "finished".to_string(),
        invite_code: None,
        seed: 0,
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
        // Public Stage 1 + Stage 2 endpoints
        .route("/api/arena/v1/bots", get(list_my_bots).post(upsert_bot))
        .route(
            "/api/arena/v1/bots/wasm",
            post(upload_wasm_bot).layer(DefaultBodyLimit::max(MAX_WASM_ARTIFACT_BYTES)),
        )
        .route("/api/arena/v1/bots/:bot_id", get(get_bot_detail))
        .route(
            "/api/arena/v1/bots/:bot_id/versions",
            post(upload_wasm_version).layer(DefaultBodyLimit::max(MAX_WASM_ARTIFACT_BYTES)),
        )
        .route("/api/arena/v1/bots/:bot_id/retire", post(retire_bot))
        .route("/api/arena/v1/leaderboard", get(get_leaderboard))
        .route("/api/arena/v1/playable-bots", get(get_playable_bots))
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
        // Internal Worker API (404 when ARENA_WORKER_SECRET unset)
        .route("/api/arena/internal/v1/jobs/claim", post(worker_claim_job))
        .route(
            "/api/arena/internal/v1/jobs/:job_id/heartbeat",
            post(worker_heartbeat),
        )
        .route(
            "/api/arena/internal/v1/bots/:bot_id/wasm",
            get(worker_get_wasm),
        )
        .route(
            "/api/arena/internal/v1/jobs/:job_id/validation",
            post(worker_submit_validation),
        )
        .route(
            "/api/arena/internal/v1/jobs/:job_id/games/:game_index/chunks/:chunk_index",
            put(worker_put_chunk).layer(DefaultBodyLimit::max(MAX_WORKER_CHUNK_BODY_BYTES)),
        )
        .route(
            "/api/arena/internal/v1/jobs/:job_id/games/:game_index/result",
            post(worker_submit_game_result).layer(DefaultBodyLimit::max(MAX_WORKER_RESULT_BODY_BYTES)),
        )
        .route(
            "/api/arena/internal/v1/jobs/:job_id/complete",
            post(worker_complete_job),
        )
        .route(
            "/api/arena/internal/v1/jobs/:job_id/human-turn",
            post(worker_submit_human_turn)
                .layer(DefaultBodyLimit::max(MAX_WORKER_HUMAN_TURN_BODY_BYTES)),
        )
        .route(
            "/api/arena/internal/v1/jobs/:job_id/fail",
            post(worker_fail_job),
        )
}

#[derive(Deserialize, Default)]
struct MyBotsQuery {
    #[serde(default)]
    include_retired: bool,
}

#[derive(Serialize)]
struct MyBotsResponse {
    bots: Vec<ArenaBotRow>,
    recent_series: Vec<ArenaSeriesSummaryRow>,
    active_series_id: Option<i64>,
}

async fn list_my_bots(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<MyBotsQuery>,
) -> Result<Json<MyBotsResponse>, ArenaApiError> {
    let user = require_user(&state, &headers)?;
    state.arena.sweep_expired_leases_and_wake(false).await;
    let bots = state
        .arena
        .db
        .list_user_bots(user.id, query.include_retired)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    let recent_series = state
        .arena
        .db
        .list_user_recent_series(user.id, 20)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    let active_series_id = state
        .arena
        .db
        .active_series_for_user(user.id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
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
    #[serde(default)]
    prt: Option<String>,
}

async fn upsert_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<ArenaBotRow>), ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    require_json_content_type(&headers)?;
    let bytes = read_body_bounded(&headers, body, MAX_WORKER_SMALL_JSON_BYTES, "Bot payload").await?;
    let req: UpsertBotRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid bot JSON payload: {}", e),
        )
    })?;
    drop(bytes);
    let clean_name = validate_single_line_str(&req.name, "Bot name", false, MAX_BOT_NAME_CHARS)
        .map_err(|e| ArenaApiError::new(StatusCode::BAD_REQUEST, "VALIDATION", e))?;
    if clean_name.chars().count() < 2 {
        return Err(ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            "Bot name must be at least 2 characters",
        ));
    }
    let prt_code_opt = match req.prt.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let p = parse_stock_prt(raw).ok_or_else(|| {
                ArenaApiError::new(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION",
                    "Invalid stock PRT (expected one of: He, Ss, Wm, Ca, Is, Sd, Pp, It, Ar, Joat)",
                )
            })?;
            Some(prt_code(p))
        }
        _ => None,
    };
    let category = match req.category.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(BotCategory::parse(raw).ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION",
                "Invalid category (expected algorithmic, llm, or hybrid)",
            )
        })?),
        _ => None,
    };
    let is_create = req.bot_id.is_none();
    if is_create && prt_code_opt.is_none() {
        return Err(ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            "prt is required when creating a bot",
        ));
    }
    let bot = state
        .arena
        .db
        .upsert_bot(
            req.bot_id,
            user.id,
            &user.username,
            &clean_name,
            category,
            prt_code_opt,
        )
        .map_err(|e| match e.as_str() {
            "FORBIDDEN" => ArenaApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", "You do not own this bot"),
            "NOT_FOUND" => ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"),
            "PRT_LOCKED" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "PRT_LOCKED",
                "Cannot change a bot's PRT while it has an in-progress Arena series",
            ),
            "PRT_IMMUTABLE_FOR_WASM" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "PRT_IMMUTABLE_FOR_WASM",
                "Cannot change PRT on a WASM bot in place; upload a new version instead",
            ),
            "BOT_NOT_EDITABLE" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "BOT_NOT_EDITABLE",
                "Cannot edit a retired or rejected bot",
            ),
            "BOT_LIMIT_REACHED" => ArenaApiError::new(
                StatusCode::BAD_REQUEST,
                "BOT_LIMIT_REACHED",
                "Maximum number of registered remote bots per account (20) reached",
            ),
            "PRT_REQUIRED" => ArenaApiError::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION",
                "prt is required when creating a bot",
            ),
            _ => ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e),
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

fn check_wasm_upload_headers(headers: &HeaderMap) -> Result<Option<String>, ArenaApiError> {
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "VALIDATION",
                "Content-Type must be application/wasm",
            )
        })?;
    let base = ct.split(';').next().unwrap_or("").trim();
    if !base.eq_ignore_ascii_case("application/wasm") {
        return Err(ArenaApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "VALIDATION",
            "Content-Type must be application/wasm",
        ));
    }
    let idem_key = match headers.get("idempotency-key").and_then(|v| v.to_str().ok()) {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.len() > MAX_IDEMPOTENCY_KEY_CHARS
                || trimmed.chars().any(|c| c.is_control())
            {
                return Err(ArenaApiError::new(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION",
                    "Invalid Idempotency-Key header (max 64 single-line chars)",
                ));
            } else {
                Some(trimmed.to_string())
            }
        }
        None => None,
    };
    Ok(idem_key)
}

fn check_wasm_magic(body: &[u8]) -> Result<(), ArenaApiError> {
    if body.len() > MAX_WASM_ARTIFACT_BYTES {
        return Err(ArenaApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PAYLOAD_TOO_LARGE",
            "WASM upload exceeds 4 MiB limit",
        ));
    }
    if body.len() < WASM_MAGIC_V1.len() || body[..WASM_MAGIC_V1.len()] != WASM_MAGIC_V1 {
        return Err(ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "NOT_WASM",
            "Upload does not start with valid WASM v1 magic bytes",
        ));
    }
    Ok(())
}

fn map_wasm_db_err(e: String) -> ArenaApiError {
    match e.as_str() {
        "NOT_FOUND" => ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"),
        "FORBIDDEN" => ArenaApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", "You do not own this WASM bot"),
        "WASM_BOT_LIMIT" => ArenaApiError::new(
            StatusCode::CONFLICT,
            "WASM_BOT_LIMIT",
            "You already have 2 active or pending WASM bot lineages",
        ),
        "VALIDATION_IN_PROGRESS" => ArenaApiError::new(
            StatusCode::CONFLICT,
            "VALIDATION_IN_PROGRESS",
            "Another version in this lineage is already pending validation",
        ),
        "NOT_LATEST_VERSION" => ArenaApiError::new(
            StatusCode::CONFLICT,
            "NOT_LATEST_VERSION",
            "New version must target the active version (or latest version if none is active)",
        ),
        "UPLOAD_LIMIT" => ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "UPLOAD_LIMIT",
            "Maximum of 10 WASM uploads per 24 hours reached",
        ),
        "DAILY_GAUNTLET_LIMIT" => ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "DAILY_GAUNTLET_LIMIT",
            "Daily worker job budget reached; try again later",
        ),
        "STORAGE_LIMIT" => ArenaApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "STORAGE_LIMIT",
            "Arena WASM storage quota is temporarily full",
        ),
        _ => ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e),
    }
}

#[derive(Deserialize)]
struct UploadWasmQuery {
    name: String,
    prt: String,
    #[serde(default)]
    category: Option<String>,
}

async fn upload_wasm_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UploadWasmQuery>,
    body: Body,
) -> Result<(StatusCode, Json<ArenaBotRow>), ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    let idem_key = check_wasm_upload_headers(&headers)?;
    let clean_name = validate_single_line_str(&query.name, "Bot name", false, MAX_BOT_NAME_CHARS)
        .map_err(|e| ArenaApiError::new(StatusCode::BAD_REQUEST, "VALIDATION", e))?;
    if clean_name.chars().count() < 2 {
        return Err(ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            "Bot name must be at least 2 characters",
        ));
    }
    let prt = parse_stock_prt(&query.prt).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            "Invalid stock PRT (expected one of: He, Ss, Wm, Ca, Is, Sd, Pp, It, Ar, Joat)",
        )
    })?;
    let category = match query.category.as_deref() {
        Some(raw) if !raw.trim().is_empty() => BotCategory::parse(raw).ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION",
                "Invalid category (expected algorithmic, llm, or hybrid)",
            )
        })?,
        _ => BotCategory::Algorithmic,
    };

    check_content_length_bound(&headers, MAX_WASM_ARTIFACT_BYTES, "WASM upload")?;
    let _permit = state
        .arena
        .upload_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Upload semaphore closed",
            )
        })?;
    let bytes = read_body_bounded(&headers, body, MAX_WASM_ARTIFACT_BYTES, "WASM upload").await?;
    check_wasm_magic(&bytes)?;
    let raw_size_bytes = bytes.len() as u64;
    let db = state.arena.db.clone();
    let max_wasm_storage_bytes = state.arena.max_wasm_storage_bytes;
    let max_daily_worker_jobs = state.arena.max_daily_worker_jobs;
    let owner_username = user.username;
    let bot = tokio::task::spawn_blocking(move || -> Result<ArenaBotRow, ArenaApiError> {
        let sha = sha256_hex(&bytes);
        let blob_zst = compress_bytes_zstd(&bytes)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
        drop(bytes);
        db.create_wasm_bot(&WasmUploadParams {
            user_id: user.id,
            owner_username: &owner_username,
            name: &clean_name,
            category,
            prt_code: prt_code(prt),
            wasm_sha256: &sha,
            raw_size_bytes,
            wasm_blob_zst: &blob_zst,
            idempotency_key: idem_key.as_deref(),
            max_wasm_storage_bytes,
            max_daily_worker_jobs,
        })
        .map_err(map_wasm_db_err)
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Upload join: {}", e)))??;

    if bot.status == "pending_validation" {
        eprintln!(
            "Arena queued validation for bot #{} (raw_bytes={})",
            bot.id, raw_size_bytes
        );
        state.arena.maybe_wake_worker();
    }
    Ok((StatusCode::ACCEPTED, Json(bot)))
}

#[derive(Deserialize, Default)]
struct UploadWasmVersionQuery {
    #[serde(default)]
    prt: Option<String>,
}

async fn upload_wasm_version(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(bot_id): Path<i64>,
    Query(query): Query<UploadWasmVersionQuery>,
    body: Body,
) -> Result<(StatusCode, Json<ArenaBotRow>), ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    let idem_key = check_wasm_upload_headers(&headers)?;
    let prt_override = match query.prt.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let p = parse_stock_prt(raw).ok_or_else(|| {
                ArenaApiError::new(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION",
                    "Invalid stock PRT (expected one of: He, Ss, Wm, Ca, Is, Sd, Pp, It, Ar, Joat)",
                )
            })?;
            Some(prt_code(p))
        }
        _ => None,
    };

    check_content_length_bound(&headers, MAX_WASM_ARTIFACT_BYTES, "WASM upload")?;
    let _permit = state
        .arena
        .upload_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Upload semaphore closed",
            )
        })?;
    let bytes = read_body_bounded(&headers, body, MAX_WASM_ARTIFACT_BYTES, "WASM upload").await?;
    check_wasm_magic(&bytes)?;
    let raw_size_bytes = bytes.len() as u64;
    let db = state.arena.db.clone();
    let max_wasm_storage_bytes = state.arena.max_wasm_storage_bytes;
    let max_daily_worker_jobs = state.arena.max_daily_worker_jobs;
    let owner_username = user.username;
    let bot = tokio::task::spawn_blocking(move || -> Result<ArenaBotRow, ArenaApiError> {
        let sha = sha256_hex(&bytes);
        let blob_zst = compress_bytes_zstd(&bytes)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
        drop(bytes);
        db.create_wasm_bot_version(
            bot_id,
            user.id,
            &owner_username,
            prt_override,
            &sha,
            raw_size_bytes,
            &blob_zst,
            idem_key.as_deref(),
            max_wasm_storage_bytes,
            max_daily_worker_jobs,
        )
        .map_err(map_wasm_db_err)
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Upload join: {}", e)))??;

    if bot.status == "pending_validation" {
        eprintln!(
            "Arena queued validation for bot #{} new version (parent={}, raw_bytes={})",
            bot.id, bot_id, raw_size_bytes
        );
        state.arena.maybe_wake_worker();
    }
    Ok((StatusCode::ACCEPTED, Json(bot)))
}

async fn retire_bot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(bot_id): Path<i64>,
) -> Result<Json<ArenaBotRow>, ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    let bot = state
        .arena
        .db
        .retire_bot(bot_id, user.id)
        .map_err(|e| match e.as_str() {
            "NOT_FOUND" => ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"),
            "FORBIDDEN" => ArenaApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", "You do not own this bot"),
            "ACTIVE_SERIES" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "ACTIVE_SERIES",
                "Cannot retire a remote bot while it has an in-progress series",
            ),
            "BOT_ALREADY_REJECTED" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "BOT_ALREADY_REJECTED",
                "Rejected bots cannot be retired",
            ),
            _ => ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e),
        })?;
    Ok(Json(bot))
}

#[derive(Serialize)]
struct BotDetailResponse {
    bot: ArenaBotRow,
    recent_series: Vec<ArenaSeriesSummaryRow>,
    lineage: Vec<ArenaLineageEntry>,
}

async fn get_bot_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(bot_id): Path<i64>,
) -> Result<Json<BotDetailResponse>, ArenaApiError> {
    let requester = optional_user(&state, &headers)?;
    let detail = state
        .arena
        .db
        .get_bot_detail(bot_id, requester.map(|u| u.id))
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"))?;
    Ok(Json(BotDetailResponse {
        bot: detail.bot,
        recent_series: detail.recent_series,
        lineage: detail.lineage,
    }))
}

#[derive(Deserialize, Default)]
struct LeaderboardQuery {
    #[serde(default)]
    division: Option<String>,
    #[serde(default)]
    tier: Option<String>,
    #[serde(default)]
    prt: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Serialize)]
struct LeaderboardResponse {
    division: String,
    bots: Vec<ArenaBotRow>,
    replay_storage_bytes: u64,
}

async fn get_leaderboard(
    State(state): State<AppState>,
    Query(query): Query<LeaderboardQuery>,
) -> Result<Json<LeaderboardResponse>, ArenaApiError> {
    let division = match query.division.as_deref() {
        Some(raw) if raw.eq_ignore_ascii_case("league_1v1") => "league_1v1",
        Some(raw) if raw.is_empty() || raw.eq_ignore_ascii_case("gauntlet") => "gauntlet",
        None => "gauntlet",
        Some(_) => {
            return Err(ArenaApiError::new(
                StatusCode::BAD_REQUEST,
                "VALIDATION",
                "Invalid division (expected gauntlet or league_1v1)",
            ))
        }
    };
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
    let kind = query
        .kind
        .as_deref()
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let division_s = division.to_string();
    let tier_o = tier.map(str::to_string);
    let prt_o = prt.map(str::to_string);
    let cat_o = cat.map(str::to_string);
    let kind_o = kind.map(str::to_string);
    let db = state.arena.db.clone();
    let (bots, replay_storage_bytes) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let bots = db.list_leaderboard(
            &division_s,
            tier_o.as_deref(),
            prt_o.as_deref(),
            cat_o.as_deref(),
            kind_o.as_deref(),
        )?;
        let replay_storage_bytes = db.total_chunk_bytes().unwrap_or(0);
        Ok((bots, replay_storage_bytes))
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Leaderboard join: {}", e)))?
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    Ok(Json(LeaderboardResponse {
        division: division.to_string(),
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
struct StartRemoteRunResponse {
    series_id: i64,
    bot_id: i64,
    tier: String,
    ranked: bool,
    game_index: usize,
    total_games: usize,
    max_turns: u32,
    turn_request: BotTurnRequest,
}

#[derive(Serialize)]
struct StartWorkerRunResponse {
    series_id: i64,
    bot_id: i64,
    tier: String,
    ranked: bool,
    total_games: usize,
    max_turns: u32,
    status: &'static str,
    runner: &'static str,
}

async fn start_run(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    require_json_content_type(&headers)?;
    let bytes = read_body_bounded(&headers, body, MAX_WORKER_SMALL_JSON_BYTES, "Start run body").await?;
    let req: StartRunRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid start run JSON payload: {}", e),
        )
    })?;
    drop(bytes);
    let bot = state
        .arena
        .db
        .get_bot(req.bot_id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"))?;
    if bot.user_id != user.id || (bot.kind != "remote_api" && bot.kind != "wasm_v1") {
        return Err(ArenaApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "You can only run your own remote_api or wasm_v1 bots",
        ));
    }
    if bot.status != "active" {
        return Err(ArenaApiError::new(
            StatusCode::FORBIDDEN,
            "BOT_NOT_ACTIVE",
            format!("Bot is {} and cannot start a Gauntlet run", bot.status),
        ));
    }

    let bot_tier = GauntletTier::parse(&bot.current_tier).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Corrupt bot tier '{}'", bot.current_tier),
        )
    })?;
    let tier = match req.tier.as_deref() {
        Some(raw) => {
            let t = GauntletTier::parse(raw).ok_or_else(|| {
                ArenaApiError::new(StatusCode::BAD_REQUEST, "VALIDATION", "Invalid gauntlet tier")
            })?;
            if t.rank() > bot_tier.rank() {
                return Err(ArenaApiError::new(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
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
        return Err(ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("max_turns must be between 10 and {}", DEFAULT_MAX_ARENA_TURNS),
        ));
    }
    let pair_count = match req.practice_pairs {
        Some(p) => {
            if p == 0 || p > all_pairs.len() {
                return Err(ArenaApiError::new(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION",
                    format!("practice_pairs must be between 1 and {}", all_pairs.len()),
                ));
            }
            p
        }
        None => all_pairs.len(),
    };
    let ranked =
        pair_count == all_pairs.len() && max_turns == DEFAULT_MAX_ARENA_TURNS && tier == bot_tier;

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
                opp_difficulty: Some(format!("{:?}", spec.opp_difficulty)),
                opp_cheese,
            });
        }
    }

    if bot.kind == "wasm_v1" {
        let total_games = games.len();
        let series_id = state
            .arena
            .db
            .create_worker_gauntlet_series(
                &NewSeriesSpec {
                    bot_id: bot.id,
                    user_id: user.id,
                    bot_name: &bot.name,
                    bot_prt: &bot.prt,
                    bot_category: &bot.category,
                    tier,
                    ranked,
                    max_turns,
                    games: &games,
                },
                state.arena.max_daily_worker_jobs,
            )
            .map_err(|e| match e.as_str() {
                "NOT_FOUND" => ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"),
                "FORBIDDEN" | "TIER_LOCKED" => ArenaApiError::new(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
                    "Cannot start this Gauntlet tier for the selected bot",
                ),
                "BOT_NOT_ACTIVE" => ArenaApiError::new(
                    StatusCode::FORBIDDEN,
                    "BOT_NOT_ACTIVE",
                    "Bot is no longer active and cannot start a Gauntlet run",
                ),
                "ACTIVE_SERIES" => ArenaApiError::new(
                    StatusCode::CONFLICT,
                    "ACTIVE_SERIES",
                    "You already have a queued or running worker Gauntlet",
                ),
                "DAILY_GAUNTLET_LIMIT" => ArenaApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "DAILY_GAUNTLET_LIMIT",
                    "Daily worker Gauntlet limit reached (12/24h per user or global budget)",
                ),
                _ => ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e),
            })?;
        eprintln!(
            "Arena queued worker Gauntlet series #{} for bot #{} (tier={}, games={}, max_turns={})",
            series_id,
            bot.id,
            tier.as_str(),
            total_games,
            max_turns
        );
        state.arena.maybe_wake_worker();
        return Ok((
            StatusCode::ACCEPTED,
            Json(StartWorkerRunResponse {
                series_id,
                bot_id: bot.id,
                tier: tier.as_str().to_string(),
                ranked,
                total_games,
                max_turns,
                status: "queued",
                runner: "worker",
            }),
        )
            .into_response());
    }

    if let Some(active_id) = state
        .arena
        .db
        .active_series_for_user(user.id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
    {
        return Err(ArenaApiError::new(
            StatusCode::CONFLICT,
            "ACTIVE_SERIES",
            format!(
                "You already have an active Arena series (#{}). Complete or abandon it first.",
                active_id
            ),
        ));
    }

    let bot_prt = parse_stock_prt(&bot.prt).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Corrupt bot prt '{}'", bot.prt),
        )
    })?;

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
            "NOT_FOUND" => ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Bot not found"),
            "FORBIDDEN" | "TIER_LOCKED" => ArenaApiError::new(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "Cannot start this Gauntlet tier for the selected bot",
            ),
            "BOT_NOT_ACTIVE" => ArenaApiError::new(
                StatusCode::FORBIDDEN,
                "BOT_NOT_ACTIVE",
                "Bot is no longer active and cannot start a Gauntlet run",
            ),
            "CONFLICT_ACTIVE_SERIES" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "ACTIVE_SERIES",
                "You already have an active Arena series. Complete or abandon it first.",
            ),
            _ => ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e),
        })?;

    let first_game = state
        .arena
        .db
        .get_series_games(series_id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .into_iter()
        .next()
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Created series has no games",
            )
        })?;
    let total_games = games.len();
    let bot_name_clone = bot.name.clone();
    let db_for_init = state.arena.db.clone();
    let (run, turn_request) = tokio::task::spawn_blocking(
        move || -> Result<(ActiveArenaRun, BotTurnRequest), ArenaApiError> {
            let universe = spawn_arena_game_universe(&bot_name_clone, bot_prt, &first_game)
                .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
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
                .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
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
        },
    )
    .await
    .map_err(|e| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Start worker join: {}", e),
        )
    })??;

    state
        .arena
        .insert_active_run(run)
        .await
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;

    Ok((
        StatusCode::CREATED,
        Json(StartRemoteRunResponse {
            series_id,
            bot_id: bot.id,
            tier: tier.as_str().to_string(),
            ranked,
            game_index: 0,
            total_games,
            max_turns,
            turn_request,
        }),
    )
        .into_response())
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
) -> Result<ArenaSeriesSummaryRow, ArenaApiError> {
    let srow = db
        .get_series_summary(series_id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| {
            ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Arena series not found")
        })?;
    if srow.user_id != user_id {
        return Err(ArenaApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "You do not own this Arena series",
        ));
    }
    Ok(srow)
}

async fn get_active_turn(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(series_id): Path<i64>,
) -> Result<Json<StepRunResponse>, ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    let pre = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if pre.runner != "remote" || pre.status != "in_progress" {
        return Err(ArenaApiError::new(
            StatusCode::CONFLICT,
            "SERIES_NOT_ACTIVE",
            format!("Arena series #{} is not an active interactive run", series_id),
        ));
    }

    let _guard = state.arena.lock_series(series_id).await;
    let srow = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if srow.runner != "remote" || srow.status != "in_progress" {
        return Err(ArenaApiError::new(
            StatusCode::CONFLICT,
            "SERIES_NOT_ACTIVE",
            format!("Arena series #{} is not an active interactive run", series_id),
        ));
    }
    let run_arc = state
        .arena
        .get_or_restore_active_run(series_id)
        .await
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::CONFLICT,
                "SERIES_NOT_ACTIVE",
                "Active Arena run state is unavailable; abandon and restart",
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
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    let cur_game = games.get(game_index).ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Missing series game index {}", game_index),
        )
    })?;
    let bot_eid = cur_game.bot_empire_id;
    let turn_request = tokio::task::spawn_blocking(move || {
        build_bot_turn_request(series_id, game_index, total_games, bot_eid, bot_state, &universe)
    })
    .await
    .map_err(|e| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Turn worker join: {}", e),
        )
    })??;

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
    headers: HeaderMap,
    Path(series_id): Path<i64>,
    body: Body,
) -> Result<Json<StepRunResponse>, ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded (sustained 10 turns/sec, burst 20)",
        ));
    }
    let pre = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if pre.runner != "remote" || pre.status != "in_progress" {
        return Err(ArenaApiError::new(
            StatusCode::CONFLICT,
            "SERIES_NOT_ACTIVE",
            format!("Arena series #{} is not an active interactive run", series_id),
        ));
    }
    require_json_content_type(&headers)?;
    let bytes = read_body_bounded(&headers, body, MAX_ARENA_STEP_BODY_BYTES, "Step body").await?;
    let req: StepRunRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid step JSON payload: {}", e),
        )
    })?;
    drop(bytes);
    if !req.fault {
        validate_bot_state(&req.bot_state)
            .map_err(|e| ArenaApiError::new(StatusCode::BAD_REQUEST, "VALIDATION", e))?;
        validate_orders_strings(&req.orders)
            .map_err(|e| ArenaApiError::new(StatusCode::BAD_REQUEST, "VALIDATION", e))?;
    }

    let _guard = state.arena.lock_series(series_id).await;
    let srow = check_series_ownership(&state.arena.db, series_id, user.id)?;
    if srow.runner != "remote" || srow.status != "in_progress" {
        return Err(ArenaApiError::new(
            StatusCode::CONFLICT,
            "SERIES_NOT_ACTIVE",
            format!("Arena series #{} is not an active interactive run", series_id),
        ));
    }

    let run_arc = state
        .arena
        .get_or_restore_active_run(series_id)
        .await
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| {
            ArenaApiError::new(
                StatusCode::CONFLICT,
                "SERIES_NOT_ACTIVE",
                "Active Arena run state is unavailable; abandon and restart",
            )
        })?;

    let mut run = run_arc.lock().await;
    if req.game_index != run.game_index || req.year != run.universe.year {
        return Err(ArenaApiError::new(
            StatusCode::CONFLICT,
            "TURN_MISMATCH",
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
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    let cur_game = games.get(run.game_index).cloned().ok_or_else(|| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Missing series game index {}", run.game_index),
        )
    })?;
    let bot_eid = cur_game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
    let opp_prt = cur_game.opp_prt.clone();
    let opp_diff = cur_game.opp_difficulty.clone();
    let opp_cheese = cur_game.opp_cheese.clone();

    // Spec §3.4 (M4): fault=true forces empty orders and ignores req.bot_state.
    let bot_orders = if req.fault {
        EmpireOrders::default()
    } else {
        req.orders
    };
    let mut universe = run.universe.clone();
    let seed = cur_game.seed;
    let (next_u, replays, next_stats) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let mut all_orders = BTreeMap::new();
        all_orders.insert(bot_eid, bot_orders);
        let opp_orders = compute_house_ai_orders(
            &universe,
            seed,
            opp_eid,
            &opp_prt,
            opp_diff.as_deref(),
            opp_cheese.as_deref(),
        )?;
        all_orders.insert(opp_eid, opp_orders);
        let replays = resolve_turn(&mut universe, &all_orders);
        let stats = compute_empire_turn_stats(&universe);
        Ok((universe, replays, stats))
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;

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
        let s1 = stats
            .iter()
            .find(|s| s.empire_id == 1)
            .map(|s| s.score as u64)
            .unwrap_or(0);
        let s2 = stats
            .iter()
            .find(|s| s.empire_id == 2)
            .map(|s| s.score as u64)
            .unwrap_or(0);
        Some((Some(opp_eid), s1, s2))
    } else {
        evaluate_arena_game_over(&next_u, run.max_turns, &next_curve)
    };

    if let Some((winner_empire, score_e1, score_e2)) = game_over {
        let (slices, _consumed) = collect_full_chunks(&next_pending, true);
        let cur_game_idx = run.game_index;
        let db_flush = state.arena.db.clone();
        let _decode_permit = state
            .arena
            .decode_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| {
                ArenaApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL",
                    "Decode semaphore closed",
                )
            })?;
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            flush_chunks_sync(&db_flush, series_id, cur_game_idx, &slices)?;
            let _ = compute_battle_summaries_from_chunks_sync(&db_flush, series_id, cur_game_idx)?;
            Ok(())
        })
            .await
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Flush join: {}", e)))?
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;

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
            forfeited: forfeit,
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
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;

        if let Some(next_game_idx) = next_idx {
            let next_game = games.get(next_game_idx).cloned().ok_or_else(|| {
                ArenaApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL",
                    format!("Missing next series game index {}", next_game_idx),
                )
            })?;
            let bot_name_clone = run.bot_name.clone();
            let bot_prt = run.bot_prt;
            let total_games = run.games_total;
            let db_next = state.arena.db.clone();
            let (ng_u, ng_pending, ng_curve, turn_request) = tokio::task::spawn_blocking(
                move || -> Result<(UniverseState, Vec<ArenaTurnRecord>, Vec<ArenaScorePoint>, BotTurnRequest), ArenaApiError> {
                    let nu = spawn_arena_game_universe(&bot_name_clone, bot_prt, &next_game)
                        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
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
                        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
                    Ok((nu, pc, sc, tr))
                },
            )
            .await
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Next game join: {}", e)))??;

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

        let finalized = state
            .arena
            .db
            .complete_series(series_id)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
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
    let turn_request = tokio::task::spawn_blocking(move || -> Result<BotTurnRequest, ArenaApiError> {
        flush_chunks_sync(&db_step, series_id, g_idx, &slices)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
        persist_checkpoint_sync(&db_step, &snap)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
        build_bot_turn_request(
            series_id,
            g_idx,
            total_games,
            bot_eid,
            snap.bot_state,
            &snap.universe,
        )
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Step persist join: {}", e)))??;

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
    headers: HeaderMap,
    Path(series_id): Path<i64>,
) -> Result<Json<ArenaSeriesSummaryRow>, ArenaApiError> {
    let user = require_user(&state, &headers)?;
    if !state.arena.check_rate_limit(user.id) {
        return Err(ArenaApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "Arena rate limit exceeded",
        ));
    }
    let _pre = check_series_ownership(&state.arena.db, series_id, user.id)?;
    let _guard = state.arena.lock_series(series_id).await;
    let row = state
        .arena
        .db
        .abandon_series(series_id, user.id)
        .map_err(|e| match e.as_str() {
            "FORBIDDEN" => ArenaApiError::new(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "You do not own this Arena series",
            ),
            "SERIES_NOT_ACTIVE" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "SERIES_NOT_ACTIVE",
                "Cannot abandon a completed or failed series",
            ),
            "RUN_NOT_ABANDONABLE" => ArenaApiError::new(
                StatusCode::CONFLICT,
                "RUN_NOT_ABANDONABLE",
                "Only queued worker Gauntlets and active interactive runs can be abandoned",
            ),
            _ => ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e),
        })?
        .ok_or_else(|| {
            ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Arena series not found")
        })?;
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
) -> Result<Json<SeriesDetailResponse>, ArenaApiError> {
    state.arena.sweep_expired_leases_and_wake(false).await;
    let series = state
        .arena
        .db
        .get_series_summary(series_id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| {
            ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Arena series not found")
        })?;
    let games = state
        .arena
        .db
        .get_series_games(series_id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    Ok(Json(SeriesDetailResponse { series, games }))
}

fn ensure_replay_unlocked(
    db: &ArenaDb,
    series_id: i64,
    game_index: usize,
) -> Result<(ArenaSeriesSummaryRow, ArenaGameRow), ArenaApiError> {
    let series = db
        .get_series_summary(series_id)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .ok_or_else(|| {
            ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Arena series not found")
        })?;
    let Some((unlocked, game)) = db
        .is_pair_replay_unlocked(series_id, game_index)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
    else {
        return Err(ArenaApiError::new(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Arena game not found",
        ));
    };
    if !unlocked {
        return Err(ArenaApiError::new(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Replay is locked until both games in this mirrored pair complete",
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
) -> Result<Json<crate::api::GameStateResponse>, ArenaApiError> {
    let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)
        .map_err(|e| ArenaApiError::new(e.0, "VALIDATION", e.1))?;
    let (series, game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let target_year = match query.turn_id {
        Some(t) => Some(u32::try_from(t).map_err(|_| {
            ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Turn year not found")
        })?),
        None => None,
    };
    let _permit = state
        .arena
        .decode_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Decode semaphore closed",
            )
        })?;
    let db = state.arena.db.clone();
    let resp = tokio::task::spawn_blocking(
        move || -> Result<crate::api::GameStateResponse, ArenaApiError> {
            let Some(blob) = db
                .load_turn_chunk_blob(series_id, game_index, target_year)
                .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
            else {
                let has_any = db
                    .has_any_turn_chunks(series_id, game_index)
                    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
                if has_any {
                    return Err(ArenaApiError::new(
                        StatusCode::NOT_FOUND,
                        "NOT_FOUND",
                        "Turn year not found",
                    ));
                }
                return Err(ArenaApiError::new(
                    StatusCode::GONE,
                    "REPLAY_PRUNED",
                    "Detailed turn replay chunks for this series have been pruned; score graphs remain available",
                ));
            };
            let chunk = decompress_turn_chunk(&blob)
                .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
            let record = match target_year {
                Some(y) => chunk.into_iter().find(|r| r.year == y),
                None => chunk.into_iter().last(),
            }
            .ok_or_else(|| {
                ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Turn year not found")
            })?;
            let total_turns = game.final_year.saturating_sub(2400) + 1;
            let stored = arena_game_to_stored(series_id, &series.bot_name, &game, record, total_turns);
            build_spectator_state_response(&stored, pov_empire)
                .map_err(|e| ArenaApiError::new(e.0, "INTERNAL", e.1))
        },
    )
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))??;
    Ok(Json(resp))
}

async fn get_arena_game_history(
    State(state): State<AppState>,
    Path((series_id, game_index)): Path<(i64, usize)>,
    Query(query): Query<ArenaGameStateQuery>,
) -> Result<Json<HistoryResponse>, ArenaApiError> {
    let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)
        .map_err(|e| ArenaApiError::new(e.0, "VALIDATION", e.1))?;
    let (_series, game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let metas = state
        .arena
        .db
        .list_chunk_metas(series_id, game_index)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    let summaries = load_or_compute_arena_battle_summaries(&state, series_id, game_index).await?;
    let summary_by_year: BTreeMap<u32, &[ArenaBattleSiteSummary]> = summaries
        .iter()
        .map(|s| (s.year, s.battles.as_slice()))
        .collect();
    let friendly_eid = pov_empire.unwrap_or(game.bot_empire_id);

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
    let created_at = game.completed_at.clone().unwrap_or_default();
    let nodes: Vec<TurnNodeMeta> = years
        .into_iter()
        .map(|y| {
            if let Some(sites) = summary_by_year.get(&y) {
                let proj = project_arena_turn_battles(sites, friendly_eid);
                TurnNodeMeta {
                    id: y as i64,
                    parent_id: if y > 2400 { Some((y - 1) as i64) } else { None },
                    year: y,
                    branch_name: "Main".to_string(),
                    has_battles: proj.battle_count > 0 || battle_years.contains(&y),
                    battle_count: proj.battle_count,
                    friendly_ships_lost: proj.friendly_ships_lost,
                    enemy_ships_lost: proj.enemy_ships_lost,
                    friendly_kt_lost: proj.friendly_kt_lost,
                    enemy_kt_lost: proj.enemy_kt_lost,
                    battles: proj.battles,
                    created_at: created_at.clone(),
                }
            } else {
                let has_b = battle_years.contains(&y);
                TurnNodeMeta {
                    id: y as i64,
                    parent_id: if y > 2400 { Some((y - 1) as i64) } else { None },
                    year: y,
                    branch_name: "Main".to_string(),
                    has_battles: has_b,
                    battle_count: u32::from(has_b),
                    friendly_ships_lost: 0,
                    enemy_ships_lost: 0,
                    friendly_kt_lost: 0,
                    enemy_kt_lost: 0,
                    battles: vec![],
                    created_at: created_at.clone(),
                }
            }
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
) -> Result<Json<TurnReplaysResponse>, ArenaApiError> {
    let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)
        .map_err(|e| ArenaApiError::new(e.0, "VALIDATION", e.1))?;
    let (_series, _game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let target_year = u32::try_from(turn_id).map_err(|_| {
        ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Turn year not found")
    })?;
    let _permit = state
        .arena
        .decode_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Decode semaphore closed",
            )
        })?;
    let db = state.arena.db.clone();
    let replays = tokio::task::spawn_blocking(move || -> Result<_, ArenaApiError> {
        let Some(blob) = db
            .load_turn_chunk_blob(series_id, game_index, Some(target_year))
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        else {
            let has_any = db
                .has_any_turn_chunks(series_id, game_index)
                .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
            if has_any {
                return Err(ArenaApiError::new(
                    StatusCode::NOT_FOUND,
                    "NOT_FOUND",
                    "Turn year not found",
                ));
            }
            return Err(ArenaApiError::new(
                StatusCode::GONE,
                "REPLAY_PRUNED",
                "Replay chunks pruned",
            ));
        };
        let chunk = decompress_turn_chunk(&blob)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
        let record = chunk
            .into_iter()
            .find(|r| r.year == target_year)
            .ok_or_else(|| {
                ArenaApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "Turn year not found")
            })?;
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
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))??;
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
) -> Result<Json<ScoreHistoryResponse>, ArenaApiError> {
    let (series, game) = ensure_replay_unlocked(&state.arena.db, series_id, game_index)?;
    let curve = state
        .arena
        .db
        .load_score_curve(series_id, game_index)
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        .unwrap_or_default();

    let battle_summaries = load_or_compute_arena_battle_summaries(&state, series_id, game_index).await?;
    let bot_eid = game.bot_empire_id;
    let opp_eid: EmpireId = if bot_eid == 1 { 2 } else { 1 };
    let battle_by_year: BTreeMap<u32, TurnBattleSummary> = battle_summaries
        .iter()
        .map(|ts| (ts.year, project_arena_turn_battles(&ts.battles, bot_eid)))
        .collect();

    let mut war_totals = CampaignWarTotals::default();
    let mut battle_candidates: Vec<TurningPointBattle> = Vec::new();
    for (year, proj) in &battle_by_year {
        for site in &proj.battles {
            war_totals.total_battles = war_totals.total_battles.saturating_add(1);
            if site.winner_empire == Some(bot_eid) {
                war_totals.battles_won = war_totals.battles_won.saturating_add(1);
            } else if site.winner_empire.is_some() {
                war_totals.battles_lost = war_totals.battles_lost.saturating_add(1);
            }
            war_totals.friendly_ships_lost = war_totals
                .friendly_ships_lost
                .saturating_add(site.friendly_ships_lost);
            war_totals.enemy_ships_lost = war_totals
                .enemy_ships_lost
                .saturating_add(site.enemy_ships_lost);
            war_totals.friendly_kt_lost = war_totals
                .friendly_kt_lost
                .saturating_add(site.friendly_kt_lost);
            war_totals.enemy_kt_lost = war_totals
                .enemy_kt_lost
                .saturating_add(site.enemy_kt_lost);
            if site.enemy_starbase_lost {
                war_totals.enemy_starbases_destroyed =
                    war_totals.enemy_starbases_destroyed.saturating_add(1);
            }
            if site.friendly_starbase_lost {
                war_totals.friendly_starbases_lost =
                    war_totals.friendly_starbases_lost.saturating_add(1);
            }
            let total_kt_lost = site.friendly_kt_lost.saturating_add(site.enemy_kt_lost);
            battle_candidates.push(TurningPointBattle {
                turn_id: *year as i64,
                year: *year,
                replay_index: site.replay_index,
                location_label: site.location_label.clone(),
                winner_empire: site.winner_empire,
                initial_friendly_ships: site.initial_friendly_ships,
                initial_enemy_ships: site.initial_enemy_ships,
                friendly_ships_lost: site.friendly_ships_lost,
                enemy_ships_lost: site.enemy_ships_lost,
                friendly_kt_lost: site.friendly_kt_lost,
                enemy_kt_lost: site.enemy_kt_lost,
                total_kt_lost,
                friendly_starbase_lost: site.friendly_starbase_lost,
                enemy_starbase_lost: site.enemy_starbase_lost,
            });
        }
    }
    battle_candidates.sort_by(|a, b| {
        let a_sb = a.enemy_starbase_lost || a.friendly_starbase_lost;
        let b_sb = b.enemy_starbase_lost || b.friendly_starbase_lost;
        let a_ships = a.initial_friendly_ships.saturating_add(a.initial_enemy_ships);
        let b_ships = b.initial_friendly_ships.saturating_add(b.initial_enemy_ships);
        b.total_kt_lost
            .cmp(&a.total_kt_lost)
            .then_with(|| b_sb.cmp(&a_sb))
            .then_with(|| b_ships.cmp(&a_ships))
            .then_with(|| b.year.cmp(&a.year))
    });
    let turning_point_battle = battle_candidates.first().cloned();
    let top_battles: Vec<TurningPointBattle> = battle_candidates.into_iter().take(5).collect();

    let opp_is_bot = game.opp_difficulty.is_none();
    let opp_diff_label = game
        .opp_difficulty
        .clone()
        .unwrap_or_else(|| "WASM Bot".to_string());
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
            is_human: opp_is_bot,
            prt_label: Some(game.opp_prt.clone()),
            ai_difficulty: Some(opp_diff_label),
            eliminated_year: if game.opp_planets == 0 {
                Some(game.final_year)
            } else {
                None
            },
        },
    ];
    let points: Vec<ScoreTurnPoint> = curve
        .into_iter()
        .map(|p| {
            let b = battle_by_year.get(&p.year);
            ScoreTurnPoint {
                turn_id: p.year as i64,
                year: p.year,
                empires: p.stats,
                battle_count: b.map(|x| x.battle_count).unwrap_or(0),
                friendly_kt_lost: b.map(|x| x.friendly_kt_lost).unwrap_or(0),
                enemy_kt_lost: b.map(|x| x.enemy_kt_lost).unwrap_or(0),
                friendly_ships_lost: b.map(|x| x.friendly_ships_lost).unwrap_or(0),
                enemy_ships_lost: b.map(|x| x.enemy_ships_lost).unwrap_or(0),
            }
        })
        .collect();
    let branch_tip_year = points.last().map(|p| p.year).unwrap_or(game.final_year);
    Ok(Json(ScoreHistoryResponse {
        game_id: arena_virtual_game_id(series_id, game_index),
        game_name: format!(
            "Arena #{} G{}: {} vs {}",
            series_id,
            game_index + 1,
            series.bot_name,
            game.opp_label
        ),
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
        turning_point_battle,
        top_battles,
        war_totals,
    }))
}

// -----------------------------------------------------------------------------
// Stage 2 Internal Worker API (`/api/arena/internal/v1/*`)
// -----------------------------------------------------------------------------

#[derive(Serialize)]
struct PlayableBotsResponse {
    worker_enabled: bool,
    bots: Vec<PlayableWasmBotRow>,
}

async fn get_playable_bots(
    State(state): State<AppState>,
) -> Result<Json<PlayableBotsResponse>, ArenaApiError> {
    let bots = state
        .arena
        .db
        .list_playable_wasm_bots()
        .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
    Ok(Json(PlayableBotsResponse {
        worker_enabled: state.arena.is_worker_enabled(),
        bots,
    }))
}

#[derive(Deserialize, Default)]
struct ClaimJobQuery {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    wait_secs: Option<u64>,
}

async fn worker_claim_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ClaimJobQuery>,
) -> Result<Response, ArenaApiError> {
    let worker_id = require_worker_auth(&state, &headers)?;
    state.arena.mark_worker_seen();
    let kind_filter = query
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let wait_secs = query.wait_secs.unwrap_or(0).min(MAX_CLAIM_WAIT_SECS);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_secs);
    loop {
        let notified = state.arena.job_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let job = state
            .arena
            .db
            .claim_next_job(&worker_id, kind_filter.as_deref())
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;
        if let Some(payload) = job {
            state.arena.mark_worker_seen();
            eprintln!(
                "Arena worker '{}' claimed job #{} (kind={}, attempt={})",
                worker_id, payload.job_id, payload.kind, payload.attempt
            );
            return Ok((StatusCode::OK, Json(payload)).into_response());
        }
        let now = tokio::time::Instant::now();
        if wait_secs == 0 || now >= deadline {
            break;
        }
        tokio::select! {
            _ = &mut notified => {
                state.arena.mark_worker_seen();
            }
            _ = tokio::time::sleep_until(deadline) => {
                break;
            }
        }
    }
    state.arena.mark_worker_seen();
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn worker_heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<i64>,
) -> Result<Json<HeartbeatResponse>, ArenaApiError> {
    let _worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    state.arena.mark_worker_seen();
    let lease_secs = state
        .arena
        .db
        .heartbeat_job(job_id, &lease_token)
        .map_err(ArenaApiError::from_worker_db_err)?;
    Ok(Json(HeartbeatResponse { lease_secs }))
}

#[derive(Deserialize)]
struct WorkerWasmQuery {
    job_id: i64,
}

async fn worker_get_wasm(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(bot_id): Path<i64>,
    Query(query): Query<WorkerWasmQuery>,
) -> Result<Response, ArenaApiError> {
    let _worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    let (blob_zst, sha256) = state
        .arena
        .db
        .get_wasm_blob_for_job(query.job_id, &lease_token, bot_id)
        .map_err(ArenaApiError::from_worker_db_err)?;
    let _permit = state
        .arena
        .decode_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| {
            ArenaApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL",
                "Decode semaphore closed",
            )
        })?;
    let raw = tokio::task::spawn_blocking(move || {
        decompress_bytes_zstd_bounded(&blob_zst, MAX_WASM_ARTIFACT_BYTES)
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Decompress join: {}", e)))?
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?;

    let mut resp = (StatusCode::OK, raw).into_response();
    resp.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/wasm"));
    if let Ok(val) = HeaderValue::from_str(&sha256) {
        resp.headers_mut().insert("x-wasm-sha256", val);
    }
    Ok(resp)
}

async fn worker_submit_validation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<i64>,
    body: Body,
) -> Result<Json<ArenaBotRow>, ArenaApiError> {
    let worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    require_json_content_type(&headers)?;
    let bytes = read_body_bounded(&headers, body, MAX_WORKER_SMALL_JSON_BYTES, "Validation body").await?;
    let req: SubmitValidationRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid validation JSON payload: {}", e),
        )
    })?;
    drop(bytes);
    let outcome = req.outcome.clone();
    let reject_code = req.reject_code;
    let db = state.arena.db.clone();
    let (bot, has_pending) = tokio::task::spawn_blocking(move || -> Result<_, WorkerDbError> {
        let bot = db.submit_validation(job_id, &lease_token, &req)?;
        let pending = db.has_pending_worker_jobs();
        Ok((bot, pending))
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
    .map_err(ArenaApiError::from_worker_db_err)?;
    eprintln!(
        "Arena worker '{}' submitted validation for job #{} (bot #{} -> {}, outcome={}, reject={:?})",
        worker_id, job_id, bot.id, bot.status, outcome, reject_code
    );
    if has_pending {
        state.arena.maybe_wake_worker();
    }
    Ok(Json(bot))
}

#[derive(Deserialize)]
struct WorkerChunkQuery {
    start_year: u32,
    end_year: u32,
    #[serde(default)]
    battle_years: Option<String>,
}

async fn worker_put_chunk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((job_id, game_index, chunk_index)): Path<(i64, usize, usize)>,
    Query(query): Query<WorkerChunkQuery>,
    body: Body,
) -> Result<StatusCode, ArenaApiError> {
    let _worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    let mut battle_years = Vec::new();
    if let Some(raw) = query.battle_years.as_deref() {
        for part in raw.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let y: u32 = trimmed.parse().map_err(|_| {
                ArenaApiError::new(
                    StatusCode::BAD_REQUEST,
                    "VALIDATION",
                    "Invalid battle_years parameter",
                )
            })?;
            battle_years.push(y);
        }
    }
    let bytes = read_body_bounded(&headers, body, MAX_WORKER_CHUNK_BODY_BYTES, "Turn chunk").await?;
    if bytes.len() < ZSTD_FRAME_MAGIC.len() || bytes[..4] != ZSTD_FRAME_MAGIC {
        return Err(ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            "Turn chunk must be a valid Zstd frame",
        ));
    }
    let db = state.arena.db.clone();
    let start_year = query.start_year;
    let end_year = query.end_year;
    tokio::task::spawn_blocking(move || {
        db.put_worker_chunk(
            job_id,
            &lease_token,
            game_index,
            chunk_index,
            start_year,
            end_year,
            &battle_years,
            &bytes,
        )
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
    .map_err(ArenaApiError::from_worker_db_err)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn worker_submit_game_result(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((job_id, game_index)): Path<(i64, usize)>,
    body: Body,
) -> Result<Json<ArenaSeriesSummaryRow>, ArenaApiError> {
    let worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    require_json_content_type(&headers)?;
    let bytes = read_body_bounded(&headers, body, MAX_WORKER_RESULT_BODY_BYTES, "Game result body").await?;
    let req: SubmitGameResultRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid game result JSON payload: {}", e),
        )
    })?;
    drop(bytes);
    let winner_empire = req.winner_empire;
    let final_year = req.final_year;
    let forfeited = req.forfeited;
    let db = state.arena.db.clone();
    let summary = tokio::task::spawn_blocking(move || {
        db.submit_worker_game_result(job_id, &lease_token, game_index, &req)
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
    .map_err(ArenaApiError::from_worker_db_err)?;
    eprintln!(
        "Arena worker '{}' submitted game {} for job #{} (series #{}, winner={:?}, year={}, forfeited={})",
        worker_id, game_index, job_id, summary.id, winner_empire, final_year, forfeited
    );
    Ok(Json(summary))
}

async fn worker_complete_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<i64>,
) -> Result<Json<ArenaSeriesSummaryRow>, ArenaApiError> {
    let worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    let db = state.arena.db.clone();
    let max_daily_worker_jobs = state.arena.max_daily_worker_jobs;
    let (summary, has_pending) = tokio::task::spawn_blocking(move || -> Result<_, WorkerDbError> {
        let s = db.complete_worker_job(job_id, &lease_token, max_daily_worker_jobs)?;
        let pending = db.has_pending_worker_jobs();
        Ok((s, pending))
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
    .map_err(ArenaApiError::from_worker_db_err)?;
    eprintln!(
        "Arena worker '{}' completed job #{} (series #{} -> {})",
        worker_id, job_id, summary.id, summary.status
    );
    if let Err(err) = state.arena.prune_chunks_async().await {
        eprintln!("Arena chunk pruning failed after worker job #{}: {}", job_id, err);
    }
    if has_pending {
        state.arena.maybe_wake_worker();
    }
    Ok(Json(summary))
}

#[derive(Serialize)]
struct SubmitHumanTurnResponse {
    resolved: bool,
}

async fn worker_submit_human_turn(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<i64>,
    body: Body,
) -> Result<Json<SubmitHumanTurnResponse>, ArenaApiError> {
    let worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    require_json_content_type(&headers)?;
    state.arena.mark_worker_seen();
    let bytes = read_body_bounded(
        &headers,
        body,
        MAX_WORKER_HUMAN_TURN_BODY_BYTES,
        "Human turn result body",
    )
    .await?;
    let req: SubmitHumanTurnRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid human turn JSON payload: {}", e),
        )
    })?;
    drop(bytes);

    let env: HumanTurnEnvelope = {
        let db = state.arena.db.clone();
        let tok = lease_token.clone();
        tokio::task::spawn_blocking(move || db.load_leased_human_turn_envelope(job_id, &tok))
            .await
            .map_err(|e| {
                ArenaApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL",
                    format!("Worker join: {}", e),
                )
            })?
            .map_err(ArenaApiError::from_worker_db_err)?
    };

    let game_id = env.worker.game_id;
    let expected_turn_id = env.worker.turn_id;
    let _game_guard = state.lock_game(game_id).await;

    let db = state.db.clone();
    let arena_db = state.arena.db.clone();
    let tok = lease_token.clone();
    let resolved = tokio::task::spawn_blocking(move || -> Result<bool, ArenaApiError> {
        let Some(stored) = db
            .load_game(game_id, env.viewer_user_id)
            .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", e))?
        else {
            arena_db
                .complete_human_turn_job(job_id, &tok)
                .map_err(ArenaApiError::from_worker_db_err)?;
            return Ok(false);
        };
        if stored.timeline.current_turn_id != expected_turn_id {
            arena_db
                .complete_human_turn_job(job_id, &tok)
                .map_err(ArenaApiError::from_worker_db_err)?;
            return Ok(false);
        }

        let mut precomputed_orders: BTreeMap<EmpireId, EmpireOrders> = BTreeMap::new();
        let mut updated_bot_states: BTreeMap<EmpireId, Option<String>> = BTreeMap::new();
        let mut seat_meta_updates: Vec<(EmpireId, Option<i64>, Option<String>)> = Vec::new();
        let mut notices: Vec<(String, String)> = env.notices.clone();

        for s in &env.worker.seats {
            seat_meta_updates.push((s.empire_id, Some(s.bot_id), Some(s.bot_name.clone())));
        }
        for &fb_eid in &env.fallback_empires {
            seat_meta_updates.push((fb_eid, None, None));
        }

        let mut res_by_eid: HashMap<EmpireId, _> = req
            .results
            .into_iter()
            .map(|r| (r.empire_id, r))
            .collect();

        for seat_req in &env.worker.seats {
            let eid = seat_req.empire_id;
            let emp_label = stored
                .universe
                .empires
                .get(&eid)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| seat_req.bot_name.clone());
            let Some(sr) = res_by_eid.remove(&eid) else {
                precomputed_orders.insert(eid, EmpireOrders::default());
                notices.push((
                    emp_label,
                    "WASM bot returned no result for this turn; skipped orders.".to_string(),
                ));
                continue;
            };
            if let Some(fc) = sr.fault_code {
                precomputed_orders.insert(eid, EmpireOrders::default());
                notices.push((
                    emp_label,
                    format!("WASM bot faulted ({:?}); skipped orders and preserved prior state.", fc),
                ));
                continue;
            }
            if validate_orders_strings(&sr.orders).is_err() {
                precomputed_orders.insert(eid, EmpireOrders::default());
                notices.push((
                    emp_label,
                    "WASM bot returned invalid orders; skipped orders and preserved prior state."
                        .to_string(),
                ));
                continue;
            }
            let design_bad = stored.universe.empires.get(&eid).is_some_and(|emp| {
                sr.orders
                    .new_designs
                    .iter()
                    .any(|nd| sim_core::rules::validate_design_strict_for_empire(nd, emp).is_err())
            });
            if design_bad {
                precomputed_orders.insert(eid, EmpireOrders::default());
                notices.push((
                    emp_label,
                    "WASM bot returned an invalid ship design; skipped orders and preserved prior state.".to_string(),
                ));
                continue;
            }
            if validate_bot_state(&sr.bot_state).is_err() {
                precomputed_orders.insert(eid, EmpireOrders::default());
                notices.push((
                    emp_label,
                    "WASM bot returned invalid bot_state; skipped orders and preserved prior state.".to_string(),
                ));
                continue;
            }
            precomputed_orders.insert(eid, sr.orders);
            updated_bot_states.insert(eid, sr.bot_state);
        }

        resolve_game_turn_with_bot_orders(
            &db,
            game_id,
            env.viewer_user_id,
            stored,
            None,
            env.branch_name.as_deref(),
            &precomputed_orders,
            &updated_bot_states,
            &seat_meta_updates,
            &notices,
        )
        .map_err(|e| ArenaApiError::new(e.0, "TURN_ERROR", e.1))?;

        arena_db
            .complete_human_turn_job(job_id, &tok)
            .map_err(ArenaApiError::from_worker_db_err)?;
        Ok(true)
    })
    .await
    .map_err(|e| {
        ArenaApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL",
            format!("Worker join: {}", e),
        )
    })??;

    drop(_game_guard);
    state.arena.notify_human_turn_done(game_id, expected_turn_id);
    eprintln!(
        "Arena worker '{}' submitted human_turn job #{} (game={}, turn={}, resolved={})",
        worker_id, job_id, game_id, expected_turn_id, resolved
    );
    Ok(Json(SubmitHumanTurnResponse { resolved }))
}

#[derive(Serialize)]
struct FailJobResponse {
    status: String,
}

async fn worker_fail_job(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(job_id): Path<i64>,
    body: Body,
) -> Result<Json<FailJobResponse>, ArenaApiError> {
    let worker_id = require_worker_auth(&state, &headers)?;
    let lease_token = require_lease_token(&headers)?;
    require_json_content_type(&headers)?;
    let bytes = read_body_bounded(&headers, body, MAX_WORKER_SMALL_JSON_BYTES, "Fail job body").await?;
    let req: FailJobRequest = serde_json::from_slice(&bytes).map_err(|e| {
        ArenaApiError::new(
            StatusCode::BAD_REQUEST,
            "VALIDATION",
            format!("Invalid fail job JSON payload: {}", e),
        )
    })?;
    drop(bytes);
    let code = req.code;
    let retryable = req.retryable;
    let db = state.arena.db.clone();
    let (status, ht_target) = tokio::task::spawn_blocking(move || -> Result<_, WorkerDbError> {
        let target = db.lookup_human_turn_target(job_id);
        let st = db.fail_worker_job(job_id, &lease_token, code, retryable)?;
        Ok((st, target))
    })
    .await
    .map_err(|e| ArenaApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", format!("Worker join: {}", e)))?
    .map_err(ArenaApiError::from_worker_db_err)?;
    if status == "failed" {
        if let Some((gid, tid)) = ht_target {
            state.arena.notify_human_turn_done(gid, tid);
        }
    } else if status == "pending" {
        state.arena.notify_job_available();
    }
    eprintln!(
        "Arena worker '{}' failed job #{} (code={:?}, retryable={} -> {})",
        worker_id, job_id, code, retryable, status
    );
    Ok(Json(FailJobResponse { status }))
}
