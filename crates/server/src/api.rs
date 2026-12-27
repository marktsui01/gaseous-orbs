use crate::auth::{self, UserInfo};
use crate::db::{
    next_free_team_id, CreateUserError, Db, DbError, GameSummary, JoinLobbyOutcome, LobbyConfig,
    LobbySeatAction, LobbyState, NewLobbySeat, PublicGameStatus, PublicGameSummary,
    RenameGameOutcome, SeatInfo, SetSpectateOutcome, StoredGame, TimelineState, TurnNodeMeta,
    TurnStatusResponse,
};
use crate::limits::{client_ip, RateLimiter};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Query, State};
use axum::http::header::CONTENT_SECURITY_POLICY;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rand::rngs::OsRng;
use rand::seq::SliceRandom;
use rand::Rng;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use sim_ai::ai;
use sim_core::galaxy::{
    generate_galaxy_full, generate_galaxy_with_custom_races, planet_count_for,
    seed_initial_wormholes, UniverseDensity, UniverseSize,
};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::{
    add_design_to_empire_strict, all_component_specs, all_hull_specs, component_trait_req,
    compute_design_stats_for_race, compute_empire_turn_stats, delete_design_from_empire,
    evaluate_race_points, hull_trait_req, is_hostile, next_terraform_step, packet_cost,
    packet_cost_for_race, planet_gross_resources, race_preset, same_team,
    starbase_upgrade_cost_for_race, team_of, tech_level_cost_for_race,
    validate_design_strict_for_empire, ComponentSpec, HullSpec, RacePointsBreakdown, TraitReq,
    ALCHEMY_COST, DEFENSE_COST, FACTORY_COST, MINE_COST, MYSTERY_TRADER_COMPONENTS,
    PLANET_SCANNER_COST, TERRAFORM_COST,
};
use sim_core::scenarios::{all_scenario_metas, build_scenario, ScenarioMeta};
use sim_core::state::{
    AiCheeseStrategy, AiDifficulty, BattleEvent, ComponentId, ComputedShipStats, Cost, DesignId,
    Empire, EmpireId, EmpireOrders, EmpireTurnStats, Fleet, FleetId, FleetOp, HullId, Minerals,
    Planet, PlanetId, PlayerView, Prt, QueueItemKind, RaceConfig, SalvageId, ShipDesign, TechField,
    TechLevels, UniverseState,
};
use sim_core::turn::{
    apply_fleet_op, fleet_cargo_capacity, proportional_cargo_split, rename_fleet, resolve_turn,
};
use sim_core::visibility::{build_omniscient_view, build_player_view};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

/// Scripts load only from our own origin and never inline, so injected markup cannot run code.
/// Inline `style=""` attributes are used throughout the UI and stay allowed.
const WEB_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'self'; \
     frame-ancestors 'none'";

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Db>,
    pub arena: Arc<crate::arena_api::ArenaRunManager>,
    /// Locks for games with a request in flight; idle entries are dropped on the next lookup.
    game_locks: Arc<Mutex<HashMap<i64, Weak<tokio::sync::Mutex<()>>>>>,
    blocking_permits: Arc<tokio::sync::Semaphore>,
    limits: Arc<RequestLimits>,
}

/// Every game keeps its full history, so unbounded creation would fill the disk.
struct RequestLimits {
    registrations: RateLimiter<IpAddr>,
    new_games: RateLimiter<crate::auth::UserId>,
    max_games_per_user: u32,
    on_fly: bool,
}

const REGISTRATION_BURST: f64 = 10.0;
const REGISTRATIONS_PER_HOUR: f64 = 10.0;
const NEW_GAME_BURST: f64 = 20.0;
const NEW_GAMES_PER_HOUR: f64 = 30.0;
const DEFAULT_MAX_GAMES_PER_USER: u32 = 50;

impl RequestLimits {
    fn from_env() -> Self {
        Self {
            registrations: RateLimiter::new(REGISTRATION_BURST, REGISTRATIONS_PER_HOUR),
            new_games: RateLimiter::new(NEW_GAME_BURST, NEW_GAMES_PER_HOUR),
            max_games_per_user: std::env::var("STARS_MAX_GAMES_PER_USER")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(DEFAULT_MAX_GAMES_PER_USER),
            on_fly: std::env::var_os("FLY_APP_NAME").is_some(),
        }
    }
}

impl AppState {
    pub fn new(db: Arc<Db>, arena: Arc<crate::arena_api::ArenaRunManager>) -> Self {
        Self {
            db,
            arena,
            game_locks: Arc::new(Mutex::new(HashMap::new())),
            blocking_permits: Arc::new(tokio::sync::Semaphore::new(MAX_BLOCKING_REQUESTS)),
            limits: Arc::new(RequestLimits::from_env()),
        }
    }

    pub(crate) async fn lock_game(&self, game_id: i64) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut map = self.game_locks.lock().unwrap_or_else(|e| e.into_inner());
            map.retain(|_, weak| weak.strong_count() > 0);
            let existing = map.get(&game_id).and_then(Weak::upgrade);
            existing.unwrap_or_else(|| {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                map.insert(game_id, Arc::downgrade(&lock));
                lock
            })
        };
        lock.lock_owned().await
    }

    /// Runs database and simulation work on the blocking pool, keeping async threads free.
    ///
    /// Move any `lock_game` guard into `f`: if the client disconnects, this future is dropped but
    /// `f` runs to completion, and the game must stay locked until it does.
    async fn blocking<T, F>(&self, f: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&Db) -> Result<T, ApiError> + Send + 'static,
    {
        let permit = self
            .blocking_permits
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            f(&db)
        })
        .await
        .map_err(|e| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Worker join error: {}", e),
            )
        })?
    }

    /// Call once a request to create a game has been validated, before any expensive work.
    async fn admit_new_game(&self, user_id: crate::auth::UserId) -> Result<(), ApiError> {
        if !self.limits.new_games.allow(user_id) {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "You are creating games too quickly. Try again in a few minutes.".to_string(),
            ));
        }
        let max = self.limits.max_games_per_user;
        let owned = self
            .blocking(move |db| Ok(db.count_owned_games(user_id)?))
            .await?;
        if owned >= max {
            return Err(ApiError(
                StatusCode::CONFLICT,
                format!(
                    "You already have {owned} saved games (the limit is {max}). Delete one first."
                ),
            ));
        }
        Ok(())
    }

    /// Resolves a login token. Skips the `blocking` permits so sign-in checks never queue behind
    /// turn resolution.
    pub(crate) async fn find_user(&self, token_hash: String) -> Result<Option<UserInfo>, DbError> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || db.find_user_by_token_hash(&token_hash))
            .await
            .map_err(|e| DbError::Internal(format!("Worker join error: {}", e)))?
    }
}

/// Whole-game requests allowed in memory at once. A large game is tens of MB once parsed and the
/// production machine has 256 MB, so this must stay far below tokio's default of 512 threads.
const MAX_BLOCKING_REQUESTS: usize = 4;

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

pub struct AuthUser(pub UserInfo);

#[axum::async_trait]
impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = auth::extract_bearer_token(&parts.headers).ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "Authentication required: missing Bearer token".to_string(),
            )
        })?;
        let token_hash = auth::hash_token(token);
        let user = state.find_user(token_hash).await?.ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "Invalid or expired login token".to_string(),
            )
        })?;
        Ok(AuthUser(user))
    }
}

#[derive(Deserialize)]
pub struct RegisterRequest {
    pub username: String,
}

#[derive(Serialize)]
pub struct RegisterResponse {
    pub user: UserInfo,
    pub token: String,
}

#[derive(Deserialize)]
pub struct LoginRequest {
    pub token: String,
}

#[derive(Serialize)]
pub struct UserResponse {
    pub user: UserInfo,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(serde_json::json!({
                "error": self.1,
            })),
        )
            .into_response()
    }
}

#[derive(Serialize)]
struct HealthResponse {
    ok: bool,
    version: &'static str,
}

#[derive(Serialize)]
struct CatalogResponse {
    hulls: &'static [HullSpec],
    components: &'static [ComponentSpec],
    hull_traits: BTreeMap<HullId, TraitReq>,
    component_traits: BTreeMap<ComponentId, TraitReq>,
    race_presets: Vec<RaceConfig>,
    mine_cost: Cost,
    factory_cost: Cost,
    defense_cost: Cost,
    planet_scanner_cost: Cost,
    terraform_cost: Cost,
    alchemy_cost: Cost,
    packet_costs: BTreeMap<&'static str, Cost>,
    tech_fields: [TechField; 6],
    mystery_trader_components: &'static [ComponentId],
}

#[derive(Deserialize)]
pub struct MergeFleetsRequest {
    pub source_fleet_id: FleetId,
    pub target_fleet_id: FleetId,
}

#[derive(Deserialize)]
pub struct SplitFleetRequest {
    pub source_fleet_id: FleetId,
    pub ships: BTreeMap<DesignId, u32>,
    #[serde(default)]
    pub cargo_colonists: Option<u32>,
    #[serde(default)]
    pub cargo_minerals: Option<Minerals>,
    #[serde(default)]
    pub auto_split_cargo: bool,
    #[serde(default)]
    pub new_name: Option<String>,
}

#[derive(Serialize)]
struct SplitFleetResponse {
    new_fleet_id: FleetId,
    state: GameStateResponse,
}

#[derive(Deserialize)]
pub struct TransferCargoRequest {
    pub fleet_id: FleetId,
    pub planet_id: PlanetId,
    #[serde(default)]
    pub ironium: i32,
    #[serde(default)]
    pub boranium: i32,
    #[serde(default)]
    pub germanium: i32,
    #[serde(default)]
    pub colonists: i32,
}

#[derive(Deserialize)]
pub struct RenameFleetRequest {
    pub name: String,
}

#[derive(Deserialize)]
pub struct TransferFuelRequest {
    pub source_fleet_id: FleetId,
    pub target_fleet_id: FleetId,
    pub amount: u32,
}

#[derive(Deserialize)]
pub struct TransferSalvageRequest {
    pub fleet_id: FleetId,
    pub salvage_id: SalvageId,
    #[serde(default)]
    pub ironium: i32,
    #[serde(default)]
    pub boranium: i32,
    #[serde(default)]
    pub germanium: i32,
}

#[derive(Deserialize)]
pub struct LaunchScenarioRequest {
    pub scenario_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub public_spectate: Option<bool>,
}

#[derive(Deserialize)]
pub struct CreateGameRequest {
    pub name: Option<String>,
    pub seed: Option<u64>,
    pub num_planets: Option<usize>,
    pub num_empires: Option<usize>,
    #[serde(default)]
    pub universe_size: Option<String>,
    #[serde(default)]
    pub universe_density: Option<String>,
    #[serde(default)]
    pub name_theme: Option<String>,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub race: Option<RaceConfig>,
    #[serde(default)]
    pub ai_difficulty: Option<String>,
    #[serde(default)]
    pub public_scores: Option<bool>,
    #[serde(default)]
    pub public_spectate: Option<bool>,
    #[serde(default)]
    pub enable_wormholes: Option<bool>,
    #[serde(default)]
    pub enable_mystery_trader: Option<bool>,
}

#[derive(Deserialize)]
pub struct RenameGameRequest {
    pub name: String,
}

#[derive(Serialize)]
pub struct RenameGameResponse {
    pub id: i64,
    pub name: String,
}

#[derive(Deserialize)]
pub struct SetSpectateRequest {
    pub public_spectate: bool,
}

#[derive(Serialize)]
pub struct SetSpectateResponse {
    pub id: i64,
    pub public_spectate: bool,
}

#[derive(Deserialize, Default)]
pub struct PublicGamesQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, rename = "type")]
    pub game_type: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PublicGameStateQuery {
    #[serde(default)]
    pub turn_id: Option<i64>,
    #[serde(default)]
    pub pov: Option<String>,
    #[serde(default)]
    pub empire_id: Option<EmpireId>,
}

#[derive(Deserialize, Default)]
pub struct PublicHistoryQuery {
    #[serde(default)]
    pub pov: Option<String>,
    #[serde(default)]
    pub empire_id: Option<EmpireId>,
}

#[derive(Deserialize, Default)]
pub struct PublicScoreHistoryQuery {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub full_branch: Option<bool>,
    #[serde(default)]
    pub turn_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpectatorEmpireSummary {
    pub id: EmpireId,
    pub name: String,
    pub prt_label: String,
    pub is_human: bool,
    pub team_id: u8,
    pub planets: u32,
    pub population: u64,
    pub fleet_kt: u32,
    pub score: u32,
    pub annual_resources: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct OmniscientSnapshot {
    pub empires: BTreeMap<EmpireId, Empire>,
    pub planets: Vec<Planet>,
    pub fleets: Vec<Fleet>,
    pub design_stats_by_empire: BTreeMap<EmpireId, BTreeMap<DesignId, ComputedShipStats>>,
    pub tech_costs_by_empire: BTreeMap<EmpireId, BTreeMap<TechField, u32>>,
    pub turn_logs_by_empire: BTreeMap<EmpireId, Vec<sim_core::state::RenderedTurnLogEntry>>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub enum VictoryState {
    Playing,
    Victory,
    Defeat,
}

#[derive(Serialize, Deserialize)]
pub struct GameStatus {
    pub year: u32,
    pub owned_planets: usize,
    pub total_pop: u32,
    pub total_ships: u32,
    pub annual_resources_est: u32,
    pub estimated_research_rp_yr: u32,
    pub victory_state: VictoryState,
}

#[derive(Serialize)]
pub struct GameStateResponse {
    pub game_id: i64,
    pub name: String,
    pub mode: String,
    pub status: String,
    pub is_host: bool,
    pub invite_code: Option<String>,
    pub seed: u64,
    pub human_empire_id: EmpireId,
    pub seats: Vec<SeatInfo>,
    pub viewer_submitted: bool,
    pub view: PlayerView,
    pub staged_orders: EmpireOrders,
    pub design_stats: BTreeMap<DesignId, ComputedShipStats>,
    pub starbase_upgrade_costs: BTreeMap<DesignId, BTreeMap<DesignId, Cost>>,
    pub seen_design_stats: BTreeMap<String, ComputedShipStats>,
    pub tech_costs: BTreeMap<TechField, u32>,
    pub game_status: GameStatus,
    pub timeline: TimelineState,
    pub public_spectate: bool,
    pub spectator: bool,
    pub spectator_omniscient: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectator_empires: Option<Vec<SpectatorEmpireSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omniscient: Option<OmniscientSnapshot>,
    #[serde(default)]
    pub has_wasm_bots: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm_turn_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm_turn_error: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateLobbySeatSpec {
    pub is_human: bool,
    #[serde(default)]
    pub team_id: Option<u8>,
    #[serde(default)]
    pub ai_difficulty: Option<String>,
    #[serde(default)]
    pub ai_race_prt: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateLobbyRequest {
    pub name: Option<String>,
    pub seed: Option<u64>,
    pub num_planets: Option<usize>,
    #[serde(default)]
    pub universe_size: Option<String>,
    #[serde(default)]
    pub universe_density: Option<String>,
    #[serde(default)]
    pub name_theme: Option<String>,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub public_scores: Option<bool>,
    #[serde(default)]
    pub public_spectate: Option<bool>,
    #[serde(default)]
    pub enable_wormholes: Option<bool>,
    #[serde(default)]
    pub enable_mystery_trader: Option<bool>,
    #[serde(default)]
    pub num_humans: Option<usize>,
    #[serde(default)]
    pub num_empires: Option<usize>,
    #[serde(default)]
    pub ai_difficulty: Option<String>,
    #[serde(default)]
    pub race: Option<RaceConfig>,
    #[serde(default)]
    pub seats: Option<Vec<CreateLobbySeatSpec>>,
}

#[derive(Deserialize)]
pub struct UpdateLobbyConfigRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub clear_seed: Option<bool>,
    #[serde(default)]
    pub universe_size: Option<String>,
    #[serde(default)]
    pub universe_density: Option<String>,
    #[serde(default)]
    pub name_theme: Option<String>,
    #[serde(default)]
    pub num_planets: Option<usize>,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub public_scores: Option<bool>,
    #[serde(default)]
    pub public_spectate: Option<bool>,
    #[serde(default)]
    pub enable_wormholes: Option<bool>,
    #[serde(default)]
    pub enable_mystery_trader: Option<bool>,
}

#[derive(Deserialize)]
pub struct JoinLobbyRequest {
    pub invite_code: String,
}

#[derive(Serialize)]
pub struct JoinLobbyResponse {
    pub status: String,
    pub game_id: i64,
    pub lobby: Option<LobbyState>,
}

#[derive(Deserialize)]
pub struct UpdateLobbySeatRequest {
    pub action: String,
    #[serde(default)]
    pub empire_id: Option<EmpireId>,
    #[serde(default)]
    pub race: Option<RaceConfig>,
    #[serde(default)]
    pub clear_race: Option<bool>,
    #[serde(default)]
    pub ready: Option<bool>,
    #[serde(default)]
    pub is_human: Option<bool>,
    #[serde(default)]
    pub ai_difficulty: Option<String>,
    #[serde(default)]
    pub ai_race_prt: Option<String>,
    #[serde(default)]
    pub team_id: Option<u8>,
    #[serde(default)]
    pub kick: Option<bool>,
}

#[derive(Deserialize, Default)]
pub struct SubmitTurnRequest {
    /// Turn these orders were written for; a mismatch with the current turn is a 409.
    #[serde(default)]
    pub turn_id: Option<i64>,
    #[serde(default)]
    pub submitted: Option<bool>,
    #[serde(default)]
    pub orders: Option<EmpireOrders>,
}

#[derive(Serialize)]
pub struct SubmitTurnResponse {
    pub resolved: bool,
    #[serde(default)]
    pub wasm_resolving: bool,
    pub turn_status: TurnStatusResponse,
    pub state: Option<GameStateResponse>,
}

#[derive(Serialize)]
pub struct HistoryResponse {
    pub game_id: i64,
    pub current_turn_id: i64,
    pub nodes: Vec<TurnNodeMeta>,
}

#[derive(Serialize)]
pub struct TurnReplaysResponse {
    pub game_id: i64,
    pub turn_id: i64,
    pub year: u32,
    pub replays: Vec<sim_core::state::BattleReplay>,
}

#[derive(Deserialize, Default)]
pub struct ScoreHistoryQuery {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub full_branch: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScoreEmpireInfo {
    pub id: EmpireId,
    pub team_id: u8,
    pub name: String,
    pub is_human: bool,
    pub prt_label: Option<String>,
    pub ai_difficulty: Option<String>,
    pub eliminated_year: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScoreTurnPoint {
    pub turn_id: i64,
    pub year: u32,
    pub empires: Vec<EmpireTurnStats>,
    pub battle_count: u32,
    pub friendly_kt_lost: u32,
    pub enemy_kt_lost: u32,
    pub friendly_ships_lost: u32,
    pub enemy_ships_lost: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct TurningPointBattle {
    pub turn_id: i64,
    pub year: u32,
    pub replay_index: usize,
    pub location_label: String,
    pub winner_empire: Option<EmpireId>,
    pub initial_friendly_ships: u32,
    pub initial_enemy_ships: u32,
    pub friendly_ships_lost: u32,
    pub enemy_ships_lost: u32,
    pub friendly_kt_lost: u32,
    pub enemy_kt_lost: u32,
    pub total_kt_lost: u32,
    pub friendly_starbase_lost: bool,
    pub enemy_starbase_lost: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CampaignWarTotals {
    pub total_battles: u32,
    pub battles_won: u32,
    pub battles_lost: u32,
    pub friendly_ships_lost: u32,
    pub enemy_ships_lost: u32,
    pub friendly_kt_lost: u32,
    pub enemy_kt_lost: u32,
    pub enemy_starbases_destroyed: u32,
    pub friendly_starbases_lost: u32,
}

#[derive(Serialize)]
pub struct ScoreHistoryResponse {
    pub game_id: i64,
    pub game_name: String,
    pub branch_name: String,
    pub current_turn_id: i64,
    pub branch_tip_year: u32,
    pub is_past_turn: bool,
    pub full_branch: bool,
    pub human_empire_id: EmpireId,
    pub victory_state: VictoryState,
    pub public_scores: bool,
    pub reveal_all_empires: bool,
    pub spectator: bool,
    pub empires: Vec<ScoreEmpireInfo>,
    pub points: Vec<ScoreTurnPoint>,
    pub turning_point_battle: Option<TurningPointBattle>,
    pub top_battles: Vec<TurningPointBattle>,
    pub war_totals: CampaignWarTotals,
}

#[derive(Deserialize)]
pub struct CheckoutRequest {
    pub turn_id: i64,
}

#[derive(Deserialize)]
pub struct RenameBranchRequest {
    pub old_name: String,
    pub new_name: String,
}

#[derive(Serialize)]
struct OkResponse {
    ok: bool,
}

#[derive(Serialize)]
struct StagedOrdersResponse {
    ok: bool,
    staged_orders: EmpireOrders,
}

#[derive(Serialize)]
struct PreviewDesignResponse {
    valid: bool,
    error: Option<String>,
    stats: Option<ComputedShipStats>,
}

#[derive(Serialize)]
struct AddDesignResponse {
    design: ShipDesign,
    stats: ComputedShipStats,
    state: GameStateResponse,
}

#[derive(Deserialize)]
pub struct TurnRequest {
    pub orders: Option<EmpireOrders>,
    #[serde(default)]
    pub branch_name: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct ExportSavePayload {
    pub format: String,
    pub name: String,
    pub human_empire_id: EmpireId,
    pub universe: UniverseState,
    pub staged_orders: EmpireOrders,
}

pub fn build_router(db: Arc<Db>, web_dir: impl Into<PathBuf>) -> Router {
    let arena_db = Arc::new(
        crate::arena_db::ArenaDb::open_in_memory().expect("Failed to init in-memory arena db"),
    );
    build_router_with_arena(db, arena_db, web_dir)
}

pub fn build_router_with_arena(
    db: Arc<Db>,
    arena_db: Arc<crate::arena_db::ArenaDb>,
    web_dir: impl Into<PathBuf>,
) -> Router {
    let arena = Arc::new(crate::arena_api::ArenaRunManager::new(arena_db));
    arena.start_background_sweeper();
    let state = AppState::new(db, arena);
    build_router_with_state(state, web_dir)
}

pub fn build_router_with_state(state: AppState, web_dir: impl Into<PathBuf>) -> Router {
    let serve_dir = ServeDir::new(web_dir.into()).append_index_html_on_directories(true);

    Router::new()
        .merge(crate::arena_api::arena_router())
        .route("/api/health", get(health))
        .route("/api/auth/register", post(register_user))
        .route("/api/auth/login", post(login_with_token))
        .route("/api/auth/me", get(auth_me))
        .route("/api/catalog", get(catalog))
        .route("/api/race/preview", post(preview_race))
        .route("/api/scenarios", get(list_scenarios))
        .route("/api/games", get(list_games).post(create_game))
        .route("/api/games/lobby", post(create_lobby_handler))
        .route("/api/games/join", post(join_lobby_handler))
        .route("/api/games/from-scenario", post(create_from_scenario))
        .route(
            "/api/games/import",
            post(import_game).layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/api/games/:id", get(get_game).delete(delete_game))
        .route("/api/games/:id/rename", put(rename_game_handler))
        .route("/api/games/:id/spectate", put(set_game_spectate_handler))
        .route("/api/public/games", get(list_public_games_handler))
        .route("/api/public/games/:id", get(get_public_game_handler))
        .route(
            "/api/public/games/:id/status",
            get(get_public_game_status_handler),
        )
        .route(
            "/api/public/games/:id/history",
            get(get_public_history_handler),
        )
        .route(
            "/api/public/games/:id/history/:turn_id/replays",
            get(get_public_turn_replays_handler),
        )
        .route(
            "/api/public/games/:id/score-history",
            get(get_public_score_history_handler),
        )
        .route("/api/games/:id/lobby", get(get_lobby_handler))
        .route(
            "/api/games/:id/lobby/config",
            put(update_lobby_config_handler),
        )
        .route("/api/games/:id/lobby/seat", put(update_lobby_seat_handler))
        .route("/api/games/:id/lobby/leave", post(leave_lobby_handler))
        .route(
            "/api/games/:id/lobby/invite-code",
            post(regenerate_lobby_code_handler),
        )
        .route("/api/games/:id/start", post(start_lobby_handler))
        .route("/api/games/:id/orders", put(put_orders))
        .route("/api/games/:id/submit-turn", post(submit_turn_handler))
        .route("/api/games/:id/force-turn", post(force_turn_handler))
        .route("/api/games/:id/turn-status", get(get_turn_status_handler))
        .route("/api/games/:id/designs/preview", post(preview_design))
        .route("/api/games/:id/designs", post(create_design))
        .route(
            "/api/games/:id/designs/:design_id",
            axum::routing::delete(remove_design),
        )
        .route("/api/games/:id/fleets/merge", post(merge_fleets))
        .route("/api/games/:id/fleets/split", post(split_fleet))
        .route("/api/games/:id/fleets/cargo", post(transfer_cargo))
        .route("/api/games/:id/fleets/salvage", post(transfer_salvage))
        .route("/api/games/:id/fleets/fuel", post(transfer_fuel))
        .route(
            "/api/games/:id/fleets/:fleet_id/rename",
            put(rename_fleet_handler),
        )
        .route("/api/games/:id/turn", post(advance_turn))
        .route("/api/games/:id/history", get(get_history))
        .route(
            "/api/games/:id/history/:turn_id/replays",
            get(get_turn_replays),
        )
        .route("/api/games/:id/score-history", get(get_score_history))
        .route("/api/games/:id/checkout", post(checkout_turn_handler))
        .route("/api/games/:id/branches/rename", put(rename_branch_handler))
        .route("/api/games/:id/export", get(export_game))
        .fallback_service(serve_dir)
        .layer(SetResponseHeaderLayer::if_not_present(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(WEB_CSP),
        ))
        .with_state(state)
}

fn build_game_state_response(stored: &StoredGame) -> Result<GameStateResponse, ApiError> {
    let view = build_player_view(&stored.universe, stored.human_empire_id).ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Human empire missing from universe".to_string(),
        )
    })?;

    let mut design_stats = BTreeMap::new();
    for d in &view.empire.designs {
        design_stats.insert(
            d.id,
            compute_design_stats_for_race(d, &view.empire.tech, &view.empire.race),
        );
    }

    let sb_designs: Vec<&ShipDesign> = view
        .empire
        .designs
        .iter()
        .filter(|d| design_stats.get(&d.id).is_some_and(|st| st.is_starbase))
        .collect();
    let mut starbase_upgrade_costs: BTreeMap<DesignId, BTreeMap<DesignId, Cost>> = BTreeMap::new();
    for old_sb in &sb_designs {
        let mut row = BTreeMap::new();
        for new_sb in &sb_designs {
            row.insert(
                new_sb.id,
                starbase_upgrade_cost_for_race(
                    Some(old_sb),
                    new_sb,
                    &view.empire.tech,
                    &view.empire.race,
                ),
            );
        }
        starbase_upgrade_costs.insert(old_sb.id, row);
    }

    let base_tech = TechLevels::default();
    let default_race = RaceConfig::default();
    let mut seen_design_stats = BTreeMap::new();
    for (key, d) in &view.empire.seen_designs {
        seen_design_stats.insert(
            key.clone(),
            compute_design_stats_for_race(d, &base_tech, &default_race),
        );
    }

    let mut tech_costs = BTreeMap::new();
    for field in TechField::ALL {
        let cur = view.empire.tech.get(field);
        let next_cost = if cur >= 26 {
            0
        } else {
            tech_level_cost_for_race(field, cur + 1, view.empire.tech.total(), &view.empire.race)
        };
        tech_costs.insert(field, next_cost);
    }

    let owned_planets = view.owned_planets.len();
    let total_pop: u32 = view.owned_planets.iter().map(|p| p.population).sum();
    let total_ships: u32 = view.owned_fleets.iter().map(|f| f.total_ships()).sum();
    let res_pct = stored
        .staged_orders
        .research_pct
        .unwrap_or(view.empire.research_pct)
        .min(100) as u32;
    let mut annual_resources_est: u32 = 0;
    let mut estimated_research_rp_yr: u32 = 0;
    for p in &view.owned_planets {
        let gross = planet_gross_resources(p, &view.empire);
        annual_resources_est += gross;
        let cut = (gross * res_pct) / 100;
        let q = stored
            .staged_orders
            .planet_queues
            .get(&p.id)
            .unwrap_or(&p.queue);
        let is_ar = view.empire.race.prt == Prt::Ar && p.is_orbital_colony;
        let max_auto_m =
            ((p.population as u64 * view.empire.race.mine_operable as u64) / 10_000).max(10) as u32;
        let max_auto_f = ((p.population as u64 * view.empire.race.factory_operable as u64) / 10_000)
            .max(10) as u32;
        let drv_warp = p
            .starbase
            .and_then(|sbid| design_stats.get(&sbid))
            .map(|st| st.driver_warp)
            .unwrap_or(0);
        let pkt_dest = stored
            .staged_orders
            .planet_packet_orders
            .get(&p.id)
            .map(|(d, _)| *d)
            .unwrap_or(p.packet_dest);
        let has_work = q.iter().any(|item| {
            if item.count == 0 {
                return false;
            }
            match item.kind {
                QueueItemKind::AutoMine => !is_ar && p.mines < max_auto_m,
                QueueItemKind::AutoFactory => !is_ar && p.factories < max_auto_f,
                QueueItemKind::AutoDefense => !is_ar && p.defenses < 100,
                QueueItemKind::AutoTerraform => {
                    next_terraform_step(p.env, p.original_env, &view.empire.tech, &view.empire.race)
                        .is_some()
                }
                QueueItemKind::AutoPacketIronium
                | QueueItemKind::AutoPacketBoranium
                | QueueItemKind::AutoPacketGermanium
                | QueueItemKind::AutoPacketMixed => {
                    drv_warp > 0
                        && pkt_dest.is_some()
                        && packet_cost_for_race(item.kind, &view.empire.race).is_some_and(
                            |(c, _)| {
                                p.surface.ironium >= c.minerals.ironium
                                    && p.surface.boranium >= c.minerals.boranium
                                    && p.surface.germanium >= c.minerals.germanium
                            },
                        )
                }
                _ => true,
            }
        });
        if has_work {
            estimated_research_rp_yr += cut;
        } else {
            estimated_research_rp_yr += gross;
        }
    }

    let victory_state = compute_victory_state(&stored.universe, stored.human_empire_id);

    Ok(GameStateResponse {
        game_id: stored.id,
        name: stored.name.clone(),
        mode: stored.mode.clone(),
        status: stored.status.clone(),
        is_host: stored.is_host,
        invite_code: stored.invite_code.clone(),
        seed: stored.seed,
        human_empire_id: stored.human_empire_id,
        seats: stored.seats.clone(),
        viewer_submitted: stored.viewer_submitted,
        view,
        staged_orders: stored.staged_orders.clone(),
        design_stats,
        starbase_upgrade_costs,
        seen_design_stats,
        tech_costs,
        game_status: GameStatus {
            year: stored.universe.year,
            owned_planets,
            total_pop,
            total_ships,
            annual_resources_est,
            estimated_research_rp_yr,
            victory_state,
        },
        timeline: stored.timeline.clone(),
        public_spectate: stored.public_spectate,
        spectator: false,
        spectator_omniscient: false,
        spectator_empires: None,
        omniscient: None,
        has_wasm_bots: stored
            .universe
            .empires
            .values()
            .any(|e| e.ai_wasm_bot_id.is_some()),
        wasm_turn_status: None,
        wasm_turn_error: None,
    })
}

fn empire_display_name_for_spectator(
    emp: &Empire,
    seat_opt: Option<&SeatInfo>,
    is_human: bool,
) -> String {
    if emp.race.name.trim().is_empty() {
        seat_opt
            .and_then(|s| s.username.clone())
            .unwrap_or_else(|| emp.name.clone())
    } else if is_human {
        match seat_opt.and_then(|s| s.username.as_deref()) {
            Some(uname) => format!("{} ({})", uname, emp.race.name),
            None => emp.race.name.clone(),
        }
    } else {
        format!("{} (#{})", emp.name, emp.id)
    }
}

fn build_spectator_empires_summary(stored: &StoredGame) -> Vec<SpectatorEmpireSummary> {
    let stats = compute_empire_turn_stats(&stored.universe);
    let stats_by_eid: BTreeMap<EmpireId, EmpireTurnStats> =
        stats.into_iter().map(|s| (s.empire_id, s)).collect();
    let mut out = Vec::with_capacity(stored.universe.empires.len());
    for (&eid, emp) in &stored.universe.empires {
        let seat_opt = stored.seats.iter().find(|s| s.empire_id == eid);
        let is_human = seat_opt.is_some_and(|s| s.is_human);
        let st = stats_by_eid.get(&eid);
        let annual_resources = stored
            .universe
            .planets
            .iter()
            .filter(|p| p.owner == Some(eid))
            .fold(0u32, |acc, p| {
                acc.saturating_add(planet_gross_resources(p, emp))
            });
        out.push(SpectatorEmpireSummary {
            id: eid,
            name: empire_display_name_for_spectator(emp, seat_opt, is_human),
            prt_label: format!("{:?}", emp.race.prt),
            is_human,
            team_id: team_of(&stored.universe, eid),
            planets: st.map(|s| s.planets).unwrap_or(0),
            population: st.map(|s| s.population).unwrap_or(0),
            fleet_kt: st.map(|s| s.fleet_kt).unwrap_or(0),
            score: st.map(|s| s.score).unwrap_or(0),
            annual_resources,
        });
    }
    out
}

fn sanitize_spectator_seats(seats: &[SeatInfo]) -> Vec<SeatInfo> {
    seats
        .iter()
        .map(|s| SeatInfo {
            empire_id: s.empire_id,
            user_id: None,
            username: s.username.clone(),
            is_human: s.is_human,
            team_id: s.team_id,
            ai_difficulty: s.ai_difficulty.clone(),
            race: None,
            ready: false,
            submitted: false,
        })
        .collect()
}

pub(crate) fn build_spectator_state_response(
    stored: &StoredGame,
    pov_empire_id: Option<EmpireId>,
) -> Result<GameStateResponse, ApiError> {
    let spectator_empires = build_spectator_empires_summary(stored);
    let sanitized_seats = sanitize_spectator_seats(&stored.seats);

    if let Some(eid) = pov_empire_id {
        if !stored.universe.empires.contains_key(&eid) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("Empire {} does not exist in this game", eid),
            ));
        }
        let mut pov_stored = StoredGame {
            id: stored.id,
            owner_user_id: stored.owner_user_id,
            name: stored.name.clone(),
            mode: stored.mode.clone(),
            status: stored.status.clone(),
            invite_code: None,
            seed: stored.seed,
            human_empire_id: eid,
            is_host: false,
            universe: stored.universe.clone(),
            staged_orders: EmpireOrders::default(),
            timeline: stored.timeline.clone(),
            seats: sanitized_seats,
            viewer_submitted: false,
            public_spectate: true,
        };
        let mut resp = build_game_state_response(&pov_stored)?;
        resp.public_spectate = true;
        resp.spectator = true;
        resp.spectator_omniscient = false;
        resp.spectator_empires = Some(spectator_empires);
        resp.omniscient = None;
        let _ = &mut pov_stored;
        return Ok(resp);
    }

    let focus_eid = stored.universe.empires.keys().next().copied().unwrap_or(1);
    let view = build_omniscient_view(&stored.universe, focus_eid).ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Game has no empires to inspect".to_string(),
        )
    })?;

    let mut design_stats_by_empire: BTreeMap<EmpireId, BTreeMap<DesignId, ComputedShipStats>> =
        BTreeMap::new();
    let mut tech_costs_by_empire: BTreeMap<EmpireId, BTreeMap<TechField, u32>> = BTreeMap::new();
    let mut turn_logs_by_empire: BTreeMap<EmpireId, Vec<sim_core::state::RenderedTurnLogEntry>> =
        BTreeMap::new();
    let identity_replay_map: BTreeMap<usize, usize> =
        (0..stored.universe.replays.len()).map(|i| (i, i)).collect();
    for (&eid, emp) in &stored.universe.empires {
        let mut dmap = BTreeMap::new();
        for d in &emp.designs {
            dmap.insert(d.id, compute_design_stats_for_race(d, &emp.tech, &emp.race));
        }
        design_stats_by_empire.insert(eid, dmap);

        let mut tmap = BTreeMap::new();
        for field in TechField::ALL {
            let cur = emp.tech.get(field);
            let next_cost = if cur >= 26 {
                0
            } else {
                tech_level_cost_for_race(field, cur + 1, emp.tech.total(), &emp.race)
            };
            tmap.insert(field, next_cost);
        }
        tech_costs_by_empire.insert(eid, tmap);

        let logs = stored
            .universe
            .turn_logs
            .get(&eid)
            .map(|evs| {
                evs.iter()
                    .map(|ev| {
                        sim_core::turn_log::render_turn_event(
                            &stored.universe,
                            eid,
                            stored.universe.year,
                            ev,
                            Some(&identity_replay_map),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        turn_logs_by_empire.insert(eid, logs);
    }

    let design_stats = design_stats_by_empire
        .get(&view.empire.id)
        .cloned()
        .unwrap_or_default();
    let tech_costs = tech_costs_by_empire
        .get(&view.empire.id)
        .cloned()
        .unwrap_or_default();

    let mut owned_planets = 0usize;
    let mut total_pop = 0u32;
    let mut annual_resources_est = 0u32;
    let mut alive_teams = std::collections::BTreeSet::new();
    for p in &stored.universe.planets {
        if let Some(oid) = p.owner {
            owned_planets += 1;
            total_pop = total_pop.saturating_add(p.population);
            alive_teams.insert(team_of(&stored.universe, oid));
            if let Some(emp) = stored.universe.empires.get(&oid) {
                annual_resources_est =
                    annual_resources_est.saturating_add(planet_gross_resources(p, emp));
            }
        }
    }
    let total_ships: u32 = stored
        .universe
        .fleets
        .values()
        .map(|f| f.total_ships())
        .sum();
    let victory_state = if alive_teams.len() <= 1 {
        VictoryState::Victory
    } else {
        VictoryState::Playing
    };

    let fleets: Vec<Fleet> = stored
        .universe
        .fleets
        .values()
        .filter(|f| f.total_ships() > 0)
        .cloned()
        .collect();

    Ok(GameStateResponse {
        game_id: stored.id,
        name: stored.name.clone(),
        mode: stored.mode.clone(),
        status: stored.status.clone(),
        is_host: false,
        invite_code: None,
        seed: stored.seed,
        human_empire_id: 0,
        seats: sanitized_seats,
        viewer_submitted: false,
        view,
        staged_orders: EmpireOrders::default(),
        design_stats,
        starbase_upgrade_costs: BTreeMap::new(),
        seen_design_stats: BTreeMap::new(),
        tech_costs,
        game_status: GameStatus {
            year: stored.universe.year,
            owned_planets,
            total_pop,
            total_ships,
            annual_resources_est,
            estimated_research_rp_yr: 0,
            victory_state,
        },
        timeline: stored.timeline.clone(),
        public_spectate: true,
        spectator: true,
        spectator_omniscient: true,
        spectator_empires: Some(spectator_empires),
        omniscient: Some(OmniscientSnapshot {
            empires: stored.universe.empires.clone(),
            planets: stored.universe.planets.clone(),
            fleets,
            design_stats_by_empire,
            tech_costs_by_empire,
            turn_logs_by_empire,
        }),
        has_wasm_bots: stored
            .universe
            .empires
            .values()
            .any(|e| e.ai_wasm_bot_id.is_some()),
        wasm_turn_status: None,
        wasm_turn_error: None,
    })
}

pub(crate) fn parse_pov_empire(
    pov: Option<&str>,
    empire_id: Option<EmpireId>,
) -> Result<Option<EmpireId>, ApiError> {
    if let Some(eid) = empire_id {
        if eid == 0 {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "empire_id must be >= 1".to_string(),
            ));
        }
        return Ok(Some(eid));
    }
    let Some(raw) = pov.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.eq_ignore_ascii_case("omniscient") || raw.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    if let Some(num) = raw
        .strip_prefix("empire:")
        .or_else(|| raw.strip_prefix("Empire:"))
    {
        let eid: EmpireId = num
            .parse()
            .map_err(|_| ApiError(StatusCode::BAD_REQUEST, format!("Invalid pov '{}'", raw)))?;
        if eid == 0 {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "empire_id must be >= 1".to_string(),
            ));
        }
        return Ok(Some(eid));
    }
    if let Ok(eid) = raw.parse::<EmpireId>() {
        if eid == 0 {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "empire_id must be >= 1".to_string(),
            ));
        }
        return Ok(Some(eid));
    }
    Err(ApiError(
        StatusCode::BAD_REQUEST,
        format!("Invalid pov '{}'", raw),
    ))
}

fn solo_seats_for_universe(
    owner_user_id: crate::auth::UserId,
    username: &str,
    universe: &UniverseState,
    human_empire_id: EmpireId,
) -> Vec<SeatInfo> {
    universe
        .empires
        .iter()
        .map(|(&eid, emp)| {
            let is_human = eid == human_empire_id;
            SeatInfo {
                empire_id: eid,
                user_id: is_human.then_some(owner_user_id),
                username: is_human.then(|| username.to_string()),
                is_human,
                team_id: sim_core::rules::team_of(universe, eid),
                ai_difficulty: format!("{:?}", emp.ai_difficulty),
                race: None,
                ready: true,
                submitted: false,
            }
        })
        .collect()
}

fn parse_ai_difficulty_opt(raw: Option<&str>) -> Result<AiDifficulty, ApiError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(AiDifficulty::Standard),
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "passive" => Ok(AiDifficulty::Passive),
            "easy" => Ok(AiDifficulty::Easy),
            "standard" | "normal" => Ok(AiDifficulty::Standard),
            "hard" => Ok(AiDifficulty::Hard),
            "expert" => Ok(AiDifficulty::Expert),
            _ => Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown ai_difficulty '{}'; expected passive, easy, standard, hard, or expert",
                    s
                ),
            )),
        },
    }
}

fn parse_wasm_bot_strategy(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix("wasm:")?;
    let id = rest.parse::<i64>().ok()?;
    (id > 0).then_some(id)
}

fn resolve_lobby_seat_strategy(
    arena: &crate::arena_api::ArenaRunManager,
    raw_strategy: Option<&str>,
    raw_race_prt: Option<&str>,
) -> Result<(String, Option<RaceConfig>), ApiError> {
    if let Some(bot_id) = raw_strategy.and_then(parse_wasm_bot_strategy) {
        if !arena.is_worker_enabled() {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "WASM bot games require the Arena worker to be enabled".to_string(),
            ));
        }
        let bot = arena
            .db
            .get_playable_wasm_bot(bot_id)
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
            .ok_or_else(|| {
                ApiError(
                    StatusCode::BAD_REQUEST,
                    format!("WASM bot #{} is not active or has no stored binary", bot_id),
                )
            })?;
        let prt = arena_core::parse_stock_prt(&bot.prt).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!("WASM bot #{} has invalid PRT '{}'", bot_id, bot.prt),
            )
        })?;
        return Ok((format!("wasm:{}", bot.id), Some(race_preset(prt))));
    }
    let (_, cheese, label) = parse_lobby_ai_strategy_opt(raw_strategy)?;
    let parsed_race = match raw_race_prt {
        Some(raw) => parse_ai_race_prt_opt(raw)?,
        None => None,
    };
    let effective_race = match cheese {
        Some(AiCheeseStrategy::PacketSpam) => Some(race_preset(Prt::Pp)),
        Some(AiCheeseStrategy::MineWall) => Some(race_preset(Prt::Sd)),
        _ => parsed_race,
    };
    Ok((label.to_string(), effective_race))
}

fn parse_lobby_ai_strategy_opt(
    raw: Option<&str>,
) -> Result<(AiDifficulty, Option<AiCheeseStrategy>, &'static str), ApiError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok((AiDifficulty::Standard, None, "Standard")),
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "passive" => Ok((AiDifficulty::Passive, None, "Passive")),
            "easy" => Ok((AiDifficulty::Easy, None, "Easy")),
            "standard" | "normal" => Ok((AiDifficulty::Standard, None, "Standard")),
            "hard" => Ok((AiDifficulty::Hard, None, "Hard")),
            "expert" => Ok((AiDifficulty::Expert, None, "Expert")),
            "frigaterush" | "frigate_rush" | "frigate-rush" | "frigate-cheese" => Ok((
                AiDifficulty::Standard,
                Some(AiCheeseStrategy::FrigateRush),
                "FrigateRush",
            )),
            "ecoturtle" | "eco_turtle" | "eco-turtle" | "pureecoturtle" => Ok((
                AiDifficulty::Standard,
                Some(AiCheeseStrategy::EcoTurtle),
                "EcoTurtle",
            )),
            "packetspam" | "packet_spam" | "packet-spam" | "packet-cheese" => Ok((
                AiDifficulty::Standard,
                Some(AiCheeseStrategy::PacketSpam),
                "PacketSpam",
            )),
            "minewall" | "mine_wall" | "mine-wall" | "mine-cheese" => Ok((
                AiDifficulty::Standard,
                Some(AiCheeseStrategy::MineWall),
                "MineWall",
            )),
            _ => Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown AI strategy '{}'; expected passive, easy, standard, hard, expert, FrigateRush, EcoTurtle, PacketSpam, or MineWall",
                    s
                ),
            )),
        },
    }
}

fn parse_ai_race_prt_opt(raw: &str) -> Result<Option<RaceConfig>, ApiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "random" => Ok(None),
        "joat" => Ok(Some(race_preset(Prt::Joat))),
        "he" => Ok(Some(race_preset(Prt::He))),
        "ss" => Ok(Some(race_preset(Prt::Ss))),
        "wm" => Ok(Some(race_preset(Prt::Wm))),
        "ca" => Ok(Some(race_preset(Prt::Ca))),
        "is" => Ok(Some(race_preset(Prt::Is))),
        "sd" => Ok(Some(race_preset(Prt::Sd))),
        "pp" => Ok(Some(race_preset(Prt::Pp))),
        "it" => Ok(Some(race_preset(Prt::It))),
        "ar" => Ok(Some(race_preset(Prt::Ar))),
        other => Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!(
                "Unknown ai_race_prt '{}'; expected random, Joat, He, Ss, Wm, Ca, Is, Sd, Pp, It, or Ar",
                other
            ),
        )),
    }
}

impl From<DbError> for ApiError {
    fn from(err: DbError) -> Self {
        match err {
            DbError::NotFound(m) => ApiError(StatusCode::NOT_FOUND, m),
            DbError::Forbidden(m) => ApiError(StatusCode::FORBIDDEN, m),
            DbError::Conflict(m) => ApiError(StatusCode::CONFLICT, m),
            DbError::BadRequest(m) => ApiError(StatusCode::BAD_REQUEST, m),
            DbError::Internal(m) => ApiError(StatusCode::INTERNAL_SERVER_ERROR, m),
        }
    }
}

const MAX_GAME_NAME_CHARS: usize = 60;
const MAX_BRANCH_NAME_CHARS: usize = 48;
const MAX_ENTITY_NAME_CHARS: usize = 48;
const MAX_SEEN_DESIGN_KEY_CHARS: usize = 32;
const MAX_IMPORTED_FLEET_NAME_CHARS: usize = 110;
const MAX_IMPORTED_RETIRED_FLEETS: usize = 256;
const MAX_IMPORTED_TURN_LOGS_PER_EMPIRE: usize = 1_024;
const MAX_IMPORTED_LOG_HISTORY_PER_EMPIRE: usize = 256;
const MAX_IMPORTED_REPLAYS: usize = 512;
const MAX_IMPORTED_REPLAY_EVENTS: usize = 8_192;

pub(crate) fn validate_single_line_str(
    raw: &str,
    label: &str,
    allow_empty: bool,
    max_chars: usize,
) -> Result<String, String> {
    arena_core::validate_single_line_str(raw, label, allow_empty, max_chars)
}

fn validate_optional_single_line(
    opt: Option<&str>,
    label: &str,
    max_chars: usize,
) -> Result<Option<String>, ApiError> {
    let Some(raw) = opt else {
        return Ok(None);
    };
    if raw.chars().any(|c| c.is_control()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("{} must not contain newlines or control characters", label),
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("{} must be at most {} characters", label, max_chars),
        ));
    }
    Ok(Some(trimmed.to_string()))
}

fn validate_and_normalize_race(race: &mut RaceConfig) -> Result<(), ApiError> {
    let pts = evaluate_race_points(race);
    if !pts.is_valid {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!(
                "Custom race exceeds 1,650 Advantage Point budget (remaining: {})",
                pts.remaining
            ),
        ));
    }
    match validate_optional_single_line(Some(&race.name), "Race name", MAX_ENTITY_NAME_CHARS)? {
        Some(clean) => race.name = clean,
        None => race.name = race_preset(race.prt).name,
    }
    Ok(())
}

pub(crate) fn validate_orders_strings(orders: &EmpireOrders) -> Result<(), ApiError> {
    arena_core::validate_orders_strings(orders).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))
}

/// Rejects orders containing ship designs the empire may not build.
fn validate_order_designs(
    universe: &UniverseState,
    empire_id: EmpireId,
    orders: &EmpireOrders,
) -> Result<(), ApiError> {
    if orders.new_designs.is_empty() {
        return Ok(());
    }
    let emp = universe.empires.get(&empire_id).ok_or_else(|| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Empire {} missing", empire_id),
        )
    })?;
    for design in &orders.new_designs {
        validate_design_strict_for_empire(design, emp)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    }
    Ok(())
}

/// `validate_order_designs` against the stored game, loaded only when the orders add designs.
fn validate_staged_order_designs(
    db: &Db,
    game_id: i64,
    user_id: crate::auth::UserId,
    orders: &EmpireOrders,
) -> Result<(), ApiError> {
    if orders.new_designs.is_empty() {
        return Ok(());
    }
    let stored = db
        .load_game(game_id, user_id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id)))?;
    validate_order_designs(&stored.universe, stored.human_empire_id, orders)
}

fn generate_invite_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = OsRng;
    let mut out = String::with_capacity(8);
    for _ in 0..8 {
        let idx = rng.gen_range(0..ALPHABET.len());
        out.push(ALPHABET[idx] as char);
    }
    out
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn catalog() -> Json<CatalogResponse> {
    let mut packet_costs = BTreeMap::new();
    for (name, kind) in [
        ("PacketIronium", QueueItemKind::PacketIronium),
        ("PacketBoranium", QueueItemKind::PacketBoranium),
        ("PacketGermanium", QueueItemKind::PacketGermanium),
        ("PacketMixed", QueueItemKind::PacketMixed),
    ] {
        if let Some((cost, _)) = packet_cost(kind) {
            packet_costs.insert(name, cost);
        }
    }
    let hull_traits = HullId::ALL
        .iter()
        .copied()
        .map(|id| (id, hull_trait_req(id)))
        .collect();
    let component_traits = ComponentId::ALL
        .iter()
        .copied()
        .map(|id| (id, component_trait_req(id)))
        .collect();
    let race_presets = Prt::ALL.iter().copied().map(race_preset).collect();
    Json(CatalogResponse {
        hulls: all_hull_specs(),
        components: all_component_specs(),
        hull_traits,
        component_traits,
        race_presets,
        mine_cost: MINE_COST,
        factory_cost: FACTORY_COST,
        defense_cost: DEFENSE_COST,
        planet_scanner_cost: PLANET_SCANNER_COST,
        terraform_cost: TERRAFORM_COST,
        alchemy_cost: ALCHEMY_COST,
        packet_costs,
        tech_fields: TechField::ALL,
        mystery_trader_components: &MYSTERY_TRADER_COMPONENTS,
    })
}

async fn preview_race(Json(race): Json<RaceConfig>) -> Json<RacePointsBreakdown> {
    Json(evaluate_race_points(&race))
}

async fn register_user(
    State(state): State<AppState>,
    peer: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<RegisterResponse>), ApiError> {
    let peer = peer.map(|ConnectInfo(addr)| addr);
    if client_ip(&headers, peer, state.limits.on_fly)
        .is_some_and(|ip| !state.limits.registrations.allow(ip))
    {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many new accounts from your network. Try again in a few minutes.".to_string(),
        ));
    }
    state
        .blocking(move |db| {
            let (username, username_norm) =
                auth::validate_username(&req.username).map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
            let token = auth::generate_token();
            let token_hash = auth::hash_token(&token);
            let user = db
                .create_user(&username, &username_norm, &token_hash)
                .map_err(|err| match err {
                    CreateUserError::UsernameTaken => ApiError(
                        StatusCode::CONFLICT,
                        "That username is already taken. Sign in with your token instead if it is yours."
                            .to_string(),
                    ),
                    CreateUserError::Db(msg) => ApiError(StatusCode::INTERNAL_SERVER_ERROR, msg),
                })?;
            Ok((StatusCode::CREATED, Json(RegisterResponse { user, token })))
        })
        .await
}

async fn login_with_token(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<UserResponse>, ApiError> {
    state
        .blocking(move |db| {
            let token = req.token.trim();
            if token.is_empty() || !token.starts_with(auth::TOKEN_PREFIX) {
                return Err(ApiError(
                    StatusCode::UNAUTHORIZED,
                    "Invalid login token".to_string(),
                ));
            }
            let token_hash = auth::hash_token(token);
            let user = db.find_user_by_token_hash(&token_hash)?.ok_or_else(|| {
                ApiError(
                    StatusCode::UNAUTHORIZED,
                    "Invalid or unrecognized login token".to_string(),
                )
            })?;
            Ok(Json(UserResponse { user }))
        })
        .await
}

async fn auth_me(AuthUser(user): AuthUser) -> Json<UserResponse> {
    Json(UserResponse { user })
}

async fn list_scenarios() -> Json<Vec<ScenarioMeta>> {
    Json(all_scenario_metas())
}

async fn create_from_scenario(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<LaunchScenarioRequest>,
) -> Result<(StatusCode, Json<GameStateResponse>), ApiError> {
    let built = build_scenario(&req.scenario_id).ok_or_else(|| {
        ApiError(
            StatusCode::NOT_FOUND,
            format!("Scenario '{}' not found", req.scenario_id),
        )
    })?;
    let game_name =
        validate_optional_single_line(req.name.as_deref(), "Game name", MAX_GAME_NAME_CHARS)?
            .unwrap_or_else(|| built.meta.name.to_string());

    let public_spectate = req.public_spectate.unwrap_or(true);
    state.admit_new_game(user.id).await?;
    state
        .blocking(move |db| {
            let (game_id, timeline) = db.create_game(
                user.id,
                &game_name,
                &built.universe,
                built.human_empire_id,
                &built.staged_orders,
                public_spectate,
            )?;

            let seats = solo_seats_for_universe(
                user.id,
                &user.username,
                &built.universe,
                built.human_empire_id,
            );
            let stored = StoredGame {
                id: game_id,
                owner_user_id: user.id,
                name: game_name,
                mode: "solo".to_string(),
                status: "active".to_string(),
                invite_code: None,
                seed: built.universe.seed,
                human_empire_id: built.human_empire_id,
                is_host: true,
                universe: built.universe,
                staged_orders: built.staged_orders,
                timeline,
                seats,
                viewer_submitted: false,
                public_spectate,
            };

            Ok((
                StatusCode::CREATED,
                Json(build_game_state_response(&stored)?),
            ))
        })
        .await
}

async fn list_games(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> Result<Json<Vec<GameSummary>>, ApiError> {
    state
        .blocking(move |db| {
            let list = db.list_games(user.id)?;
            Ok(Json(list))
        })
        .await
}

async fn create_game(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<CreateGameRequest>,
) -> Result<(StatusCode, Json<GameStateResponse>), ApiError> {
    // Keep random default seeds within IEEE-754 safe integer range (<= 2^53 - 1) for Web UI JSON.
    let seed = req
        .seed
        .unwrap_or_else(|| rand::random::<u64>() & ((1u64 << 53) - 1));
    let size_preset = match req
        .universe_size
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => UniverseSize::from_str_opt(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown universe_size '{}'; expected tiny, small, medium, large, or huge",
                    raw
                ),
            )
        })?,
        None => UniverseSize::Small,
    };
    let density_preset = match req
        .universe_density
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => UniverseDensity::from_str_opt(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown universe_density '{}'; expected sparse, normal, dense, or packed",
                    raw
                ),
            )
        })?,
        None => UniverseDensity::Normal,
    };
    let name_theme = match req
        .name_theme
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => PlanetNameTheme::from_str_opt(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown name_theme '{}'; expected astronomical, sci_fi_survey, or whimsical",
                    raw
                ),
            )
        })?,
        None => PlanetNameTheme::Astronomical,
    };
    let (preset_w, preset_h) = size_preset.dimensions();
    let width = match req.width {
        Some(w) if w.is_finite() => w.clamp(200.0, 2000.0),
        Some(_) => return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid width".into())),
        None => preset_w,
    };
    let height = match req.height {
        Some(h) if h.is_finite() => h.clamp(200.0, 2000.0),
        Some(_) => return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid height".into())),
        None => preset_h,
    };
    let num_empires = req.num_empires.unwrap_or(2).clamp(2, 16);
    let num_planets = req
        .num_planets
        .unwrap_or_else(|| planet_count_for(size_preset, density_preset))
        .clamp(12, 1000);
    let name =
        validate_optional_single_line(req.name.as_deref(), "Game name", MAX_GAME_NAME_CHARS)?
            .unwrap_or_else(|| format!("Sector {}", seed % 10_000));

    let human_empire_id: EmpireId = 1;
    let ai_difficulty = match req
        .ai_difficulty
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => AiDifficulty::Standard,
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "passive" => AiDifficulty::Passive,
            "easy" => AiDifficulty::Easy,
            "standard" | "normal" => AiDifficulty::Standard,
            "hard" => AiDifficulty::Hard,
            "expert" => AiDifficulty::Expert,
            _ => {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    format!(
                    "Unknown ai_difficulty '{}'; expected passive, easy, standard, hard, or expert",
                    raw
                ),
                ))
            }
        },
    };
    let custom_race = if let Some(mut race) = req.race {
        validate_and_normalize_race(&mut race)?;
        Some(race)
    } else {
        None
    };
    state.admit_new_game(user.id).await?;
    let mut universe = state
        .blocking(move |_| {
            Ok(generate_galaxy_full(
                seed,
                num_planets,
                num_empires,
                width,
                height,
                custom_race,
                name_theme,
            ))
        })
        .await?;
    for (&eid, emp) in &mut universe.empires {
        if eid != human_empire_id {
            emp.ai_difficulty = ai_difficulty;
        }
    }
    universe.public_scores = req.public_scores.unwrap_or(true);
    universe.enable_wormholes = req.enable_wormholes.unwrap_or(false);
    universe.enable_mystery_trader = req.enable_mystery_trader.unwrap_or(false);
    if universe.enable_wormholes {
        seed_initial_wormholes(&mut universe);
    }
    let staged_orders = EmpireOrders::default();

    let name_for_db = name.clone();
    let owner_user_id = user.id;
    let owner_username = user.username.clone();
    let public_spectate = req.public_spectate.unwrap_or(true);
    let (game_id, resp) = state
        .blocking(move |db| -> Result<(i64, GameStateResponse), ApiError> {
            let (game_id, timeline) = db.create_game(
                owner_user_id,
                &name_for_db,
                &universe,
                human_empire_id,
                &staged_orders,
                public_spectate,
            )?;

            let seats =
                solo_seats_for_universe(owner_user_id, &owner_username, &universe, human_empire_id);
            let stored = StoredGame {
                id: game_id,
                owner_user_id,
                name: name_for_db,
                mode: "solo".to_string(),
                status: "active".to_string(),
                invite_code: None,
                seed,
                human_empire_id,
                is_host: true,
                universe,
                staged_orders,
                timeline,
                seats,
                viewer_submitted: false,
                public_spectate,
            };
            let resp = build_game_state_response(&stored)?;
            Ok((game_id, resp))
        })
        .await?;
    let _ = game_id;
    Ok((StatusCode::CREATED, Json(resp)))
}

fn parse_lobby_map_params(req: &CreateLobbyRequest) -> Result<LobbyConfig, ApiError> {
    let size_preset = match req
        .universe_size
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => UniverseSize::from_str_opt(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown universe_size '{}'; expected tiny, small, medium, large, or huge",
                    raw
                ),
            )
        })?,
        None => UniverseSize::Small,
    };
    let density_preset = match req
        .universe_density
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => UniverseDensity::from_str_opt(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown universe_density '{}'; expected sparse, normal, dense, or packed",
                    raw
                ),
            )
        })?,
        None => UniverseDensity::Normal,
    };
    let theme = match req
        .name_theme
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => PlanetNameTheme::from_str_opt(raw).ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                format!(
                    "Unknown name_theme '{}'; expected astronomical, sci_fi_survey, or whimsical",
                    raw
                ),
            )
        })?,
        None => PlanetNameTheme::Astronomical,
    };
    let (preset_w, preset_h) = size_preset.dimensions();
    let w = match req.width {
        Some(v) if v.is_finite() => v.clamp(200.0, 2000.0),
        Some(_) => return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid width".into())),
        None => preset_w,
    };
    let h = match req.height {
        Some(v) if v.is_finite() => v.clamp(200.0, 2000.0),
        Some(_) => return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid height".into())),
        None => preset_h,
    };
    let n_planets = req
        .num_planets
        .unwrap_or_else(|| planet_count_for(size_preset, density_preset))
        .clamp(12, 1000);
    let size_str = match size_preset {
        UniverseSize::Tiny => "tiny",
        UniverseSize::Small => "small",
        UniverseSize::Medium => "medium",
        UniverseSize::Large => "large",
        UniverseSize::Huge => "huge",
    };
    let density_str = match density_preset {
        UniverseDensity::Sparse => "sparse",
        UniverseDensity::Normal => "normal",
        UniverseDensity::Dense => "dense",
        UniverseDensity::Packed => "packed",
    };
    let theme_str = match theme {
        PlanetNameTheme::Astronomical => "astronomical",
        PlanetNameTheme::SciFiSurvey => "sci_fi_survey",
        PlanetNameTheme::Whimsical => "whimsical",
    };
    Ok(LobbyConfig {
        seed: req.seed,
        universe_size: size_str.to_string(),
        universe_density: density_str.to_string(),
        name_theme: theme_str.to_string(),
        num_planets: n_planets,
        width: w,
        height: h,
        public_scores: req.public_scores.unwrap_or(true),
        public_spectate: req.public_spectate.unwrap_or(true),
        enable_wormholes: req.enable_wormholes.unwrap_or(false),
        enable_mystery_trader: req.enable_mystery_trader.unwrap_or(false),
    })
}

async fn create_lobby_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<CreateLobbyRequest>,
) -> Result<(StatusCode, Json<LobbyState>), ApiError> {
    let config = parse_lobby_map_params(&req)?;
    let default_diff = parse_ai_difficulty_opt(req.ai_difficulty.as_deref())?;
    let default_diff_str = format!("{:?}", default_diff);
    let host_race = if let Some(mut r) = req.race {
        validate_and_normalize_race(&mut r)?;
        Some(r)
    } else {
        None
    };

    let seats: Vec<NewLobbySeat> = if let Some(specs) = req.seats {
        if !(2..=16).contains(&specs.len()) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "Multiplayer lobby requires 2 to 16 seats".to_string(),
            ));
        }
        if !specs[0].is_human {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "Host seat (#1) must be human".to_string(),
            ));
        }
        let human_cnt = specs.iter().filter(|s| s.is_human).count();
        if human_cnt < 1 {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "Custom game requires at least 1 human seat".to_string(),
            ));
        }
        let mut out = Vec::with_capacity(specs.len());
        let mut used_teams = std::collections::BTreeSet::new();
        for sp in &specs {
            if let Some(tid) = sp.team_id {
                used_teams.insert(tid.clamp(1, 16));
            }
        }
        for (i, sp) in specs.into_iter().enumerate() {
            let eid = (i + 1) as EmpireId;
            let (diff, race) = if sp.is_human {
                (
                    default_diff_str.clone(),
                    if eid == 1 { host_race.clone() } else { None },
                )
            } else {
                resolve_lobby_seat_strategy(
                    &state.arena,
                    sp.ai_difficulty.as_deref(),
                    sp.ai_race_prt.as_deref(),
                )?
            };
            let team_id = if let Some(tid) = sp.team_id {
                tid.clamp(1, 16)
            } else {
                let tid = next_free_team_id(&used_teams, eid as u8);
                used_teams.insert(tid);
                tid
            };
            out.push(NewLobbySeat {
                empire_id: eid,
                user_id: (eid == 1).then_some(user.id),
                is_human: sp.is_human,
                team_id,
                ai_difficulty: diff,
                race,
                ready: false,
            });
        }
        out
    } else {
        let num_humans = req.num_humans.unwrap_or(1).clamp(1, 16);
        let min_empires = num_humans.max(2);
        let num_empires = req
            .num_empires
            .unwrap_or(min_empires)
            .clamp(min_empires, 16);
        (1..=num_empires)
            .map(|idx| {
                let eid = idx as EmpireId;
                let is_human = idx <= num_humans;
                NewLobbySeat {
                    empire_id: eid,
                    user_id: (eid == 1).then_some(user.id),
                    is_human,
                    team_id: eid as u8,
                    ai_difficulty: default_diff_str.clone(),
                    race: if eid == 1 { host_race.clone() } else { None },
                    ready: false,
                }
            })
            .collect()
    };

    let human_total = seats.iter().filter(|s| s.is_human).count();
    let invite_code = generate_invite_code();
    let name =
        validate_optional_single_line(req.name.as_deref(), "Game name", MAX_GAME_NAME_CHARS)?
            .unwrap_or_else(|| {
                if human_total >= 2 {
                    format!("MP Sector {}", &invite_code[..4])
                } else {
                    format!("Custom Sector {}", &invite_code[..4])
                }
            });
    state.admit_new_game(user.id).await?;
    state
        .blocking(move |db| {
            let lobby = db.create_lobby(user.id, &name, &invite_code, &config, &seats)?;
            Ok((StatusCode::CREATED, Json(lobby)))
        })
        .await
}

async fn join_lobby_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<JoinLobbyRequest>,
) -> Result<Json<JoinLobbyResponse>, ApiError> {
    state
        .blocking(move |db| {
            let outcome = db.join_lobby_by_code(&req.invite_code, user.id)?;
            match outcome {
                JoinLobbyOutcome::Joined(lobby) => Ok(Json(JoinLobbyResponse {
                    status: "lobby".to_string(),
                    game_id: lobby.game_id,
                    lobby: Some(*lobby),
                })),
                JoinLobbyOutcome::AlreadyActiveGame(game_id) => Ok(Json(JoinLobbyResponse {
                    status: "active".to_string(),
                    game_id,
                    lobby: None,
                })),
            }
        })
        .await
}

async fn get_lobby_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<LobbyState>, ApiError> {
    state
        .blocking(move |db| {
            let lobby = db.load_lobby(game_id, user.id)?.ok_or_else(|| {
                ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Lobby {} not found", game_id),
                )
            })?;
            Ok(Json(lobby))
        })
        .await
}

async fn update_lobby_seat_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<UpdateLobbySeatRequest>,
) -> Result<Json<LobbyState>, ApiError> {
    let guard = state.lock_game(game_id).await;
    let arena = state.arena.clone();
    state
        .blocking(move |db| {
            let _guard = guard;
            let action = match req.action.trim().to_ascii_lowercase().as_str() {
                "self" => {
                    let race_opt = if req.clear_race.unwrap_or(false) {
                        Some(None)
                    } else if let Some(mut r) = req.race {
                        validate_and_normalize_race(&mut r)?;
                        Some(Some(r))
                    } else {
                        None
                    };
                    LobbySeatAction::UpdateSelf {
                        race: race_opt,
                        ready: req.ready,
                    }
                }
                "add" => {
                    let is_human = req.is_human.unwrap_or(false);
                    let (diff, race) = if is_human {
                        ("Standard".to_string(), None)
                    } else {
                        resolve_lobby_seat_strategy(
                            &arena,
                            req.ai_difficulty.as_deref(),
                            req.ai_race_prt.as_deref(),
                        )?
                    };
                    LobbySeatAction::AddSeat {
                        is_human,
                        ai_difficulty: diff,
                        team_id: req.team_id,
                        race,
                    }
                }
                "remove" => {
                    let eid = req.empire_id.ok_or_else(|| {
                        ApiError(
                            StatusCode::BAD_REQUEST,
                            "empire_id is required to remove a seat".to_string(),
                        )
                    })?;
                    LobbySeatAction::RemoveSeat { empire_id: eid }
                }
                "configure" => {
                    let eid = req.empire_id.ok_or_else(|| {
                        ApiError(
                            StatusCode::BAD_REQUEST,
                            "empire_id is required to configure a seat".to_string(),
                        )
                    })?;
                    let wasm_bot = req.ai_difficulty.as_deref().and_then(parse_wasm_bot_strategy);
                    let (diff, race) = if wasm_bot.is_some() {
                        let (d, r) =
                            resolve_lobby_seat_strategy(&arena, req.ai_difficulty.as_deref(), None)?;
                        (Some(d), Some(r))
                    } else {
                        let d = if req.ai_difficulty.is_some() {
                            let (_, _, label) =
                                parse_lobby_ai_strategy_opt(req.ai_difficulty.as_deref())?;
                            Some(label.to_string())
                        } else {
                            None
                        };
                        let r = match req.ai_race_prt.as_deref() {
                            Some(raw) => Some(parse_ai_race_prt_opt(raw)?),
                            None => None,
                        };
                        (d, r)
                    };
                    LobbySeatAction::ConfigureSeat {
                        empire_id: eid,
                        is_human: req.is_human,
                        ai_difficulty: diff,
                        team_id: req.team_id,
                        race,
                        kick: req.kick.unwrap_or(false),
                    }
                }
                other => {
                    return Err(ApiError(
                        StatusCode::BAD_REQUEST,
                        format!(
                            "Unknown lobby action '{}'; expected self, add, remove, or configure",
                            other
                        ),
                    ))
                }
            };

            let updated = db
                .update_lobby_seat(game_id, user.id, action)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Lobby {} not found", game_id),
                    )
                })?;
            Ok(Json(updated))
        })
        .await
}

async fn update_lobby_config_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<UpdateLobbyConfigRequest>,
) -> Result<Json<LobbyState>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let lobby = db
                .load_lobby(game_id, user.id)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Lobby {} not found", game_id),
                    )
                })?;
            if !lobby.is_host {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "Only the host can edit sector settings".to_string(),
                ));
            }
            if lobby.mode != "multi" || lobby.status != "lobby" {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "Lobby can only be edited before the game starts".to_string(),
                ));
            }

            let size_raw = req
                .universe_size
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&lobby.config.universe_size);
            let size_preset = UniverseSize::from_str_opt(size_raw).ok_or_else(|| {
                ApiError(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "Unknown universe_size '{}'; expected tiny, small, medium, large, or huge",
                        size_raw
                    ),
                )
            })?;
            let size_str = match size_preset {
                UniverseSize::Tiny => "tiny",
                UniverseSize::Small => "small",
                UniverseSize::Medium => "medium",
                UniverseSize::Large => "large",
                UniverseSize::Huge => "huge",
            };

            let density_raw = req
                .universe_density
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&lobby.config.universe_density);
            let density_preset = UniverseDensity::from_str_opt(density_raw).ok_or_else(|| {
                ApiError(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "Unknown universe_density '{}'; expected sparse, normal, dense, or packed",
                        density_raw
                    ),
                )
            })?;
            let density_str = match density_preset {
                UniverseDensity::Sparse => "sparse",
                UniverseDensity::Normal => "normal",
                UniverseDensity::Dense => "dense",
                UniverseDensity::Packed => "packed",
            };

            let theme_raw = req
                .name_theme
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&lobby.config.name_theme);
            let theme = PlanetNameTheme::from_str_opt(theme_raw).ok_or_else(|| {
                ApiError(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "Unknown name_theme '{}'; expected astronomical, sci_fi_survey, or whimsical",
                        theme_raw
                    ),
                )
            })?;
            let theme_str = match theme {
                PlanetNameTheme::Astronomical => "astronomical",
                PlanetNameTheme::SciFiSurvey => "sci_fi_survey",
                PlanetNameTheme::Whimsical => "whimsical",
            };

            let size_changed = size_str != lobby.config.universe_size;
            let density_changed = density_str != lobby.config.universe_density;
            let (preset_w, preset_h) = size_preset.dimensions();
            let width = match req.width {
                Some(v) if v.is_finite() => v.clamp(200.0, 2000.0),
                Some(_) => return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid width".into())),
                None if size_changed => preset_w,
                None => lobby.config.width,
            };
            let height = match req.height {
                Some(v) if v.is_finite() => v.clamp(200.0, 2000.0),
                Some(_) => return Err(ApiError(StatusCode::BAD_REQUEST, "Invalid height".into())),
                None if size_changed => preset_h,
                None => lobby.config.height,
            };
            let num_planets = match req.num_planets {
                Some(n) => n.clamp(12, 1000),
                None if size_changed || density_changed => {
                    planet_count_for(size_preset, density_preset).clamp(12, 1000)
                }
                None => lobby.config.num_planets,
            };
            let seed = if req.clear_seed == Some(true) {
                None
            } else if req.seed.is_some() {
                req.seed
            } else {
                lobby.config.seed
            };
            let public_scores = req.public_scores.unwrap_or(lobby.config.public_scores);
            let public_spectate = req.public_spectate.unwrap_or(lobby.config.public_spectate);
            let enable_wormholes = req
                .enable_wormholes
                .unwrap_or(lobby.config.enable_wormholes);
            let enable_mystery_trader = req
                .enable_mystery_trader
                .unwrap_or(lobby.config.enable_mystery_trader);

            let next_name =
                validate_optional_single_line(req.name.as_deref(), "Game name", MAX_GAME_NAME_CHARS)?
                    .unwrap_or_else(|| lobby.name.clone());
            let next_config = LobbyConfig {
                seed,
                universe_size: size_str.to_string(),
                universe_density: density_str.to_string(),
                name_theme: theme_str.to_string(),
                num_planets,
                width,
                height,
                public_scores,
                public_spectate,
                enable_wormholes,
                enable_mystery_trader,
            };
            let gameplay_changed = next_config.universe_size != lobby.config.universe_size
                || next_config.universe_density != lobby.config.universe_density
                || next_config.num_planets != lobby.config.num_planets
                || (next_config.width - lobby.config.width).abs() > f32::EPSILON
                || (next_config.height - lobby.config.height).abs() > f32::EPSILON
                || next_config.seed != lobby.config.seed
                || next_config.public_scores != lobby.config.public_scores
                || next_config.public_spectate != lobby.config.public_spectate
                || next_config.enable_wormholes != lobby.config.enable_wormholes
                || next_config.enable_mystery_trader != lobby.config.enable_mystery_trader;

            let updated = db
                .update_lobby_config(game_id, user.id, &next_name, &next_config, gameplay_changed)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Lobby {} not found", game_id),
                    )
                })?;
            Ok(Json(updated))
        })
        .await
}

async fn leave_lobby_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let left = db.leave_lobby(game_id, user.id)?;
            if !left {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Lobby {} not found", game_id),
                ));
            }
            Ok(Json(serde_json::json!({
                "ok": true,
                "game_id": game_id,
            })))
        })
        .await
}

async fn regenerate_lobby_code_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<LobbyState>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let code = generate_invite_code();
            let updated = db
                .regenerate_lobby_invite_code(game_id, user.id, &code)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Lobby {} not found", game_id),
                    )
                })?;
            Ok(Json(updated))
        })
        .await
}

async fn start_lobby_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    let lobby = state
        .blocking(move |db| Ok(db.load_lobby(game_id, user.id)?))
        .await?
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("Lobby {} not found", game_id),
            )
        })?;

    if !lobby.is_host {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "Only the host can start the game".to_string(),
        ));
    }
    if lobby.status != "lobby" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Game has already started".to_string(),
        ));
    }
    if lobby.seats.len() < 2 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Game requires at least 2 empires".to_string(),
        ));
    }
    let human_seats: Vec<&SeatInfo> = lobby.seats.iter().filter(|s| s.is_human).collect();
    if human_seats.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Custom game requires at least 1 human seat".to_string(),
        ));
    }
    if human_seats.iter().any(|s| s.user_id.is_none()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "All human seats must be filled before starting".to_string(),
        ));
    }
    if human_seats.iter().any(|s| s.empire_id != 1 && !s.ready) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "All joined players must be Ready before starting".to_string(),
        ));
    }
    let distinct_teams: std::collections::BTreeSet<u8> =
        lobby.seats.iter().map(|s| s.team_id).collect();
    if distinct_teams.len() < 2 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Multiplayer game requires at least 2 distinct teams before starting".to_string(),
        ));
    }

    let seed = lobby
        .config
        .seed
        .unwrap_or_else(|| rand::random::<u64>() & ((1u64 << 53) - 1));
    let name_theme = PlanetNameTheme::from_str_opt(&lobby.config.name_theme)
        .unwrap_or(PlanetNameTheme::Astronomical);
    let mut custom_races: BTreeMap<EmpireId, RaceConfig> = BTreeMap::new();
    let mut empire_names: BTreeMap<EmpireId, String> = BTreeMap::new();

    // Reserve explicitly chosen/strategy-locked AI PRTs so Random AI seats prefer distinct PRTs.
    let mut wasm_bots_by_eid: BTreeMap<EmpireId, crate::arena_db::PlayableWasmBotRow> =
        BTreeMap::new();
    let mut wasm_name_counts: HashMap<String, usize> = HashMap::new();
    let mut used_ai_prts: Vec<Prt> = Vec::new();
    for s in &lobby.seats {
        if !s.is_human {
            if let Some(bot_id) = parse_wasm_bot_strategy(&s.ai_difficulty) {
                if !state.arena.is_worker_enabled() {
                    return Err(ApiError(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "WASM bot games require the Arena worker to be enabled".to_string(),
                    ));
                }
                let bot = state
                    .arena
                    .db
                    .get_playable_wasm_bot(bot_id)
                    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?
                    .ok_or_else(|| {
                        ApiError(
                            StatusCode::BAD_REQUEST,
                            format!(
                                "WASM bot #{} in seat #{} is no longer active; pick another bot or House AI",
                                bot_id, s.empire_id
                            ),
                        )
                    })?;
                if let Some(p) = arena_core::parse_stock_prt(&bot.prt) {
                    if !used_ai_prts.contains(&p) {
                        used_ai_prts.push(p);
                    }
                }
                *wasm_name_counts.entry(bot.name.clone()).or_insert(0) += 1;
                wasm_bots_by_eid.insert(s.empire_id, bot);
            } else {
                let (_, cheese, _) = parse_lobby_ai_strategy_opt(Some(&s.ai_difficulty))?;
                let fixed_prt = match cheese {
                    Some(AiCheeseStrategy::PacketSpam) => Some(Prt::Pp),
                    Some(AiCheeseStrategy::MineWall) => Some(Prt::Sd),
                    _ => s.race.as_ref().map(|r| r.prt),
                };
                if let Some(p) = fixed_prt {
                    if !used_ai_prts.contains(&p) {
                        used_ai_prts.push(p);
                    }
                }
            }
        }
    }
    let mut all_prts = [
        Prt::Joat,
        Prt::He,
        Prt::Ss,
        Prt::Wm,
        Prt::Ca,
        Prt::Is,
        Prt::Sd,
        Prt::Pp,
        Prt::It,
        Prt::Ar,
    ];
    let mut prt_rng = ChaCha8Rng::seed_from_u64(seed ^ 0xA1B2_C3D4_E5F6_0719);
    all_prts.shuffle(&mut prt_rng);
    let random_pool: Vec<Prt> = all_prts
        .iter()
        .copied()
        .filter(|p| !used_ai_prts.contains(p))
        .chain(
            all_prts
                .iter()
                .copied()
                .filter(|p| used_ai_prts.contains(p)),
        )
        .collect();

    let mut ai_num = 0usize;
    let mut rand_idx = 0usize;
    for s in &lobby.seats {
        if s.is_human {
            let r = s.race.clone().unwrap_or_default();
            custom_races.insert(s.empire_id, r);
            if let Some(ref uname) = s.username {
                empire_names.insert(s.empire_id, uname.clone());
            }
        } else if let Some(bot) = wasm_bots_by_eid.get(&s.empire_id) {
            let prt = arena_core::parse_stock_prt(&bot.prt).unwrap_or(Prt::Joat);
            custom_races.insert(s.empire_id, race_preset(prt));
            let dup = wasm_name_counts.get(&bot.name).copied().unwrap_or(0) > 1;
            let disp_name = if dup {
                format!("{} (#{})", bot.name, s.empire_id)
            } else {
                bot.name.clone()
            };
            empire_names.insert(s.empire_id, disp_name);
        } else {
            ai_num += 1;
            let (_, cheese, _) = parse_lobby_ai_strategy_opt(Some(&s.ai_difficulty))?;
            let r = match cheese {
                Some(AiCheeseStrategy::PacketSpam) => race_preset(Prt::Pp),
                Some(AiCheeseStrategy::MineWall) => race_preset(Prt::Sd),
                _ => match &s.race {
                    Some(preset) => preset.clone(),
                    None => {
                        let prt = random_pool[rand_idx % random_pool.len()];
                        rand_idx += 1;
                        race_preset(prt)
                    }
                },
            };
            custom_races.insert(s.empire_id, r);
            empire_names.insert(s.empire_id, format!("AI Syndicate {}", ai_num));
        }
    }

    let num_planets = lobby.config.num_planets;
    let num_empires = lobby.seats.len();
    let width = lobby.config.width;
    let height = lobby.config.height;
    let public_scores = lobby.config.public_scores;
    let seats_clone = lobby.seats.clone();

    let mut universe = state
        .blocking(move |_| {
            Ok(generate_galaxy_with_custom_races(
                seed,
                num_planets,
                num_empires,
                width,
                height,
                &custom_races,
                &empire_names,
                name_theme,
            ))
        })
        .await?;

    for s in &seats_clone {
        universe.teams.insert(s.empire_id, s.team_id);
        if !s.is_human {
            if let Some(emp) = universe.empires.get_mut(&s.empire_id) {
                if let Some(bot) = wasm_bots_by_eid.get(&s.empire_id) {
                    emp.ai_difficulty = AiDifficulty::Hard;
                    emp.ai_cheese = None;
                    emp.ai_wasm_bot_id = Some(bot.id);
                    emp.ai_wasm_lineage_id = Some(bot.lineage_id);
                    emp.ai_wasm_bot_name = Some(bot.name.clone());
                } else {
                    let (diff, cheese, _) = parse_lobby_ai_strategy_opt(Some(&s.ai_difficulty))?;
                    emp.ai_difficulty = diff;
                    emp.ai_cheese = cheese;
                }
            }
        }
    }
    universe.public_scores = public_scores;
    universe.enable_wormholes = lobby.config.enable_wormholes;
    universe.enable_mystery_trader = lobby.config.enable_mystery_trader;
    if universe.enable_wormholes {
        seed_initial_wormholes(&mut universe);
    }
    sim_core::visibility::refresh_all_intel(&mut universe);

    let host_id = user.id;
    let resp = state
        .blocking(move |db| -> Result<GameStateResponse, ApiError> {
            let _guard = guard;
            db.finalize_lobby_start(game_id, host_id, &universe)?;
            let stored = db.load_game(game_id, host_id)?.ok_or_else(|| {
                ApiError(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Started game missing".to_string(),
                )
            })?;
            build_game_state_response(&stored)
        })
        .await?;

    Ok(Json(resp))
}

async fn get_game(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let arena = state.arena.clone();
    state
        .blocking(move |db| {
            let stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;
            let mut resp = build_game_state_response(&stored)?;
            if resp.has_wasm_bots {
                if let Ok(Some((st, err))) = arena
                    .db
                    .get_human_turn_job_status(game_id, stored.timeline.current_turn_id)
                {
                    resp.wasm_turn_status = Some(st);
                    resp.wasm_turn_error = err;
                }
            }
            Ok(Json(resp))
        })
        .await
}

async fn delete_game(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<OkResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            if !db.delete_game(game_id, user.id)? {
                return Err(ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Game {} not found", game_id),
                ));
            }
            Ok(Json(OkResponse { ok: true }))
        })
        .await
}

#[derive(Deserialize, Default)]
pub struct PutOrdersQuery {
    #[serde(default)]
    pub turn_id: Option<i64>,
}

fn stale_turn_error(expected: i64, actual: Option<i64>) -> ApiError {
    ApiError(
        StatusCode::CONFLICT,
        format!(
            "Stale turn_id {} (current HEAD turn is {:?})",
            expected, actual
        ),
    )
}

async fn put_orders(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Query(query): Query<PutOrdersQuery>,
    Json(mut orders): Json<EmpireOrders>,
) -> Result<Json<StagedOrdersResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            validate_orders_strings(&orders)?;
            if let Some(rp) = orders.research_pct.as_mut() {
                *rp = (*rp).min(100);
            }
            validate_staged_order_designs(db, game_id, user.id, &orders)?;
            let outcome = db.save_staged_orders(game_id, user.id, query.turn_id, &orders)?;
            match outcome {
                crate::db::SaveOrdersOutcome::Saved => Ok(Json(StagedOrdersResponse {
                    ok: true,
                    staged_orders: orders,
                })),
                crate::db::SaveOrdersOutcome::NotFound => Err(ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Game {} not found", game_id),
                )),
                crate::db::SaveOrdersOutcome::InLobby => Err(ApiError(
                    StatusCode::CONFLICT,
                    "Game is still in lobby".to_string(),
                )),
                crate::db::SaveOrdersOutcome::TurnMismatch { expected, actual } => {
                    Err(stale_turn_error(expected, actual))
                }
            }
        })
        .await
}

async fn preview_design(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(design): Json<ShipDesign>,
) -> Result<Json<PreviewDesignResponse>, ApiError> {
    state
        .blocking(move |db| {
            let stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;
            let emp = stored
                .universe
                .empires
                .get(&stored.human_empire_id)
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Human empire missing".to_string(),
                    )
                })?;

            match validate_design_strict_for_empire(&design, emp) {
                Ok(()) => Ok(Json(PreviewDesignResponse {
                    valid: true,
                    error: None,
                    stats: Some(compute_design_stats_for_race(&design, &emp.tech, &emp.race)),
                })),
                Err(err) => Ok(Json(PreviewDesignResponse {
                    valid: false,
                    error: Some(err),
                    stats: None,
                })),
            }
        })
        .await
}

async fn create_design(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(mut design): Json<ShipDesign>,
) -> Result<(StatusCode, Json<AddDesignResponse>), ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            design.id = 0;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            let added =
                add_design_to_empire_strict(&mut stored.universe, stored.human_empire_id, design)
                    .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
            let emp = &stored.universe.empires[&stored.human_empire_id];
            let stats = compute_design_stats_for_race(&added, &emp.tech, &emp.race);

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            let game_state = build_game_state_response(&stored)?;
            Ok((
                StatusCode::CREATED,
                Json(AddDesignResponse {
                    design: added,
                    stats,
                    state: game_state,
                }),
            ))
        })
        .await
}

async fn remove_design(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((game_id, design_id)): Path<(i64, DesignId)>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            delete_design_from_empire(&mut stored.universe, stored.human_empire_id, design_id)
                .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

            for queue in stored.staged_orders.planet_queues.values_mut() {
                queue.retain(|item| {
                    !matches!(
                        item.kind,
                        QueueItemKind::Ship(did) | QueueItemKind::Starbase(did) if did == design_id
                    )
                });
            }

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

async fn merge_fleets(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<MergeFleetsRequest>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            apply_fleet_op(
                &mut stored.universe,
                stored.human_empire_id,
                &FleetOp::Merge {
                    source_fleet_id: req.source_fleet_id,
                    target_fleet_id: req.target_fleet_id,
                },
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

            // Clear stale staged orders referencing removed source fleet
            let removed_key = req.source_fleet_id;
            stored.staged_orders.fleet_waypoints.remove(&removed_key);
            stored.staged_orders.fleet_battle_plans.remove(&removed_key);
            stored
                .staged_orders
                .fleet_repeat_orders
                .remove(&removed_key);
            stored.staged_orders.fleet_renames.remove(&removed_key);
            for (&fid, wps) in stored.staged_orders.fleet_waypoints.iter_mut() {
                for wp in wps.iter_mut() {
                    if wp.target_fleet_id == Some(removed_key) {
                        wp.target_fleet_id = if fid == req.target_fleet_id {
                            None
                        } else {
                            Some(req.target_fleet_id)
                        };
                    }
                }
            }

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

async fn split_fleet(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<SplitFleetRequest>,
) -> Result<(StatusCode, Json<SplitFleetResponse>), ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let clean_new_name = validate_optional_single_line(
                req.new_name.as_deref(),
                "Fleet name",
                MAX_ENTITY_NAME_CHARS,
            )?;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            let use_auto_cargo = req.auto_split_cargo
                || (req.cargo_colonists.is_none() && req.cargo_minerals.is_none());
            let (cargo_minerals, cargo_colonists) = if use_auto_cargo {
                if let (Some(src), Some(emp)) = (
                    stored.universe.fleets.get(&req.source_fleet_id),
                    stored.universe.empires.get(&stored.human_empire_id),
                ) {
                    let mut rem_ships = src.ships.clone();
                    let mut valid_move_ships = BTreeMap::new();
                    for (&did, &cnt) in &req.ships {
                        if cnt > 0 {
                            let avail = rem_ships.get(&did).copied().unwrap_or(0);
                            let take = cnt.min(avail);
                            if take > 0 {
                                valid_move_ships.insert(did, take);
                                let left = avail - take;
                                if left == 0 {
                                    rem_ships.remove(&did);
                                } else {
                                    rem_ships.insert(did, left);
                                }
                            }
                        }
                    }
                    let new_probe = Fleet {
                        ships: valid_move_ships,
                        ..src.clone()
                    };
                    let rem_probe = Fleet {
                        ships: rem_ships,
                        ..src.clone()
                    };
                    let new_cap = fleet_cargo_capacity(&new_probe, emp);
                    let rem_cap = fleet_cargo_capacity(&rem_probe, emp);
                    proportional_cargo_split(
                        src.cargo_minerals,
                        src.cargo_colonists,
                        new_cap,
                        rem_cap,
                    )
                } else {
                    (Minerals::zero(), 0)
                }
            } else {
                (
                    req.cargo_minerals.unwrap_or_else(Minerals::zero),
                    req.cargo_colonists.unwrap_or(0),
                )
            };

            let new_fleet_id = apply_fleet_op(
                &mut stored.universe,
                stored.human_empire_id,
                &FleetOp::Split {
                    source_fleet_id: req.source_fleet_id,
                    ships: req.ships,
                    cargo_colonists,
                    cargo_minerals,
                    new_name: clean_new_name,
                },
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?
            .ok_or_else(|| {
                ApiError(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Missing split fleet ID".into(),
                )
            })?;

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            let state_resp = build_game_state_response(&stored)?;
            Ok((
                StatusCode::CREATED,
                Json(SplitFleetResponse {
                    new_fleet_id,
                    state: state_resp,
                }),
            ))
        })
        .await
}

async fn transfer_cargo(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<TransferCargoRequest>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let mut stored = db
                .load_game(game_id, user.id)?
                .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id)))?;

            if req.colonists < 0 {
                if let Some(owner) = stored
                    .universe
                    .planets
                    .iter()
                    .find(|p| p.id == req.planet_id)
                    .and_then(|p| p.owner)
                {
                    if owner != stored.human_empire_id {
                        let msg = if same_team(&stored.universe, stored.human_empire_id, owner) {
                            "Cannot drop colonists onto a teammate's planet"
                        } else {
                            "Use a Waypoint Transport or Unload order to invade an enemy planet on turn resolution."
                        };
                        return Err(ApiError(StatusCode::BAD_REQUEST, msg.to_string()));
                    }
                }
            }

            apply_fleet_op(
                &mut stored.universe,
                stored.human_empire_id,
                &FleetOp::TransferCargo {
                    fleet_id: req.fleet_id,
                    planet_id: req.planet_id,
                    ironium: req.ironium,
                    boranium: req.boranium,
                    germanium: req.germanium,
                    colonists: req.colonists,
                },
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

            stored.timeline = db
                .save_universe(
                    game_id,
                    user.id,
                    &stored.universe,
                    &stored.staged_orders,
                    None,
                    None,
                    None,
                )?;
            stored.viewer_submitted = false;

            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

async fn rename_fleet_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((game_id, fleet_id)): Path<(i64, FleetId)>,
    Json(req): Json<RenameFleetRequest>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            rename_fleet(
                &mut stored.universe,
                stored.human_empire_id,
                fleet_id,
                &req.name,
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

async fn transfer_salvage(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<TransferSalvageRequest>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            apply_fleet_op(
                &mut stored.universe,
                stored.human_empire_id,
                &FleetOp::TransferSalvage {
                    fleet_id: req.fleet_id,
                    salvage_id: req.salvage_id,
                    ironium: req.ironium,
                    boranium: req.boranium,
                    germanium: req.germanium,
                },
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

async fn transfer_fuel(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<TransferFuelRequest>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            apply_fleet_op(
                &mut stored.universe,
                stored.human_empire_id,
                &FleetOp::TransferFuel {
                    source_fleet_id: req.source_fleet_id,
                    target_fleet_id: req.target_fleet_id,
                    amount: req.amount,
                },
            )
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

            stored.timeline = db.save_universe(
                game_id,
                user.id,
                &stored.universe,
                &stored.staged_orders,
                None,
                None,
                None,
            )?;
            stored.viewer_submitted = false;

            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_game_turn_with_bot_orders(
    db: &Db,
    game_id: i64,
    viewer_user_id: crate::auth::UserId,
    mut stored: StoredGame,
    override_viewer_orders: Option<EmpireOrders>,
    branch_name_override: Option<&str>,
    precomputed_wasm_orders: &BTreeMap<EmpireId, EmpireOrders>,
    updated_bot_states: &BTreeMap<EmpireId, Option<String>>,
    seat_meta_updates: &[(EmpireId, Option<i64>, Option<String>)],
    notices: &[(String, String)],
) -> Result<GameStateResponse, ApiError> {
    for &(eid, bot_id_opt, ref name_opt) in seat_meta_updates {
        if let Some(emp) = stored.universe.empires.get_mut(&eid) {
            emp.ai_wasm_bot_id = bot_id_opt;
            emp.ai_wasm_bot_name = name_opt.clone();
            if bot_id_opt.is_none() {
                emp.ai_wasm_lineage_id = None;
            }
        }
        if bot_id_opt.is_none() {
            stored.universe.wasm_bot_states.remove(&eid);
        }
    }
    for (&eid, st_opt) in updated_bot_states {
        match st_opt {
            Some(st) => {
                stored.universe.wasm_bot_states.insert(eid, st.clone());
            }
            None => {
                stored.universe.wasm_bot_states.remove(&eid);
            }
        }
    }

    let mut staged_by_empire =
        db.load_all_staged_orders_for_turn(game_id, stored.timeline.current_turn_id)?;
    if let Some(ord) = override_viewer_orders {
        staged_by_empire.insert(stored.human_empire_id, ord);
    }

    let mut all_orders: BTreeMap<EmpireId, EmpireOrders> = BTreeMap::new();
    for seat in &stored.seats {
        if seat.is_human {
            let mut orders = staged_by_empire.remove(&seat.empire_id).unwrap_or_default();
            validate_orders_strings(&orders)?;
            // Designs are checked when orders are submitted. Drop any that are still illegal
            // instead of failing, so one seat can never block the turn for everyone else.
            if let Some(emp) = stored.universe.empires.get(&seat.empire_id) {
                orders
                    .new_designs
                    .retain(|d| validate_design_strict_for_empire(d, emp).is_ok());
            }
            all_orders.insert(seat.empire_id, orders);
        } else if let Some(bot_ord) = precomputed_wasm_orders.get(&seat.empire_id) {
            all_orders.insert(seat.empire_id, bot_ord.clone());
        } else if let Some(ai_view) = build_player_view(&stored.universe, seat.empire_id) {
            let ai_seed = stored.universe.seed
                ^ ((stored.universe.year as u64) << 16)
                ^ (seat.empire_id as u64);
            let mut rng = ChaCha8Rng::seed_from_u64(ai_seed);
            all_orders.insert(seat.empire_id, ai::plan_turn(&ai_view, &mut rng));
        }
    }

    let replays = resolve_turn(&mut stored.universe, &all_orders);
    if !notices.is_empty() {
        let log_year = stored.universe.year;
        for seat in &stored.seats {
            if !seat.is_human {
                continue;
            }
            for (empire_name, message) in notices {
                let ev = sim_core::state::TurnEvent::WasmBotNotice {
                    empire_name: empire_name.clone(),
                    message: message.clone(),
                };
                stored
                    .universe
                    .turn_logs
                    .entry(seat.empire_id)
                    .or_default()
                    .push(ev.clone());
                stored
                    .universe
                    .log_history
                    .entry(seat.empire_id)
                    .or_default()
                    .push(sim_core::state::TurnLogEntry {
                        year: log_year,
                        event: ev,
                    });
            }
        }
    }
    let mut alive_teams = std::collections::BTreeSet::new();
    for p in &stored.universe.planets {
        if let Some(o) = p.owner {
            alive_teams.insert(team_of(&stored.universe, o));
        }
    }
    let next_status = if alive_teams.len() <= 1 {
        "finished"
    } else {
        "active"
    };

    stored.staged_orders = EmpireOrders::default();
    stored.viewer_submitted = false;
    stored.status = next_status.to_string();
    for s in &mut stored.seats {
        s.submitted = false;
    }

    stored.timeline = db.save_universe(
        game_id,
        viewer_user_id,
        &stored.universe,
        &stored.staged_orders,
        Some(&replays),
        branch_name_override,
        Some(next_status),
    )?;

    build_game_state_response(&stored)
}

#[derive(Serialize)]
struct PendingTurnResponse {
    pending: bool,
    game_id: i64,
    turn_id: i64,
    status: String,
}

enum TurnDispatchOutcome {
    Resolved(Box<GameStateResponse>),
    Pending {
        game_id: i64,
        turn_id: i64,
        status: String,
    },
}

fn empire_is_alive(u: &UniverseState, eid: EmpireId) -> bool {
    u.planets.iter().any(|p| p.owner == Some(eid)) || u.fleets.values().any(|f| f.owner == eid)
}

/// What the Arena worker must do, and what to change in the game, before a turn with WASM bots
/// can resolve.
#[derive(Default)]
struct WasmTurnPlan {
    seat_requests: Vec<arena_core::HumanTurnSeatRequest>,
    seat_meta_updates: Vec<(EmpireId, Option<i64>, Option<String>)>,
    fallback_empires: Vec<EmpireId>,
    notices: Vec<(String, String)>,
}

fn plan_wasm_turn(
    arena_db: &crate::arena_db::ArenaDb,
    game_id: i64,
    stored: &StoredGame,
) -> Result<WasmTurnPlan, ApiError> {
    use crate::arena_db::ResolvedWasmBot;

    let limits = arena_core::WorkerLimits::default();
    let universe = &stored.universe;
    let mut plan = WasmTurnPlan::default();
    for seat in &stored.seats {
        let eid = seat.empire_id;
        if seat.is_human || !empire_is_alive(universe, eid) {
            continue;
        }
        let Some(emp) = universe.empires.get(&eid) else {
            continue;
        };
        let Some(old_bot_id) = emp.ai_wasm_bot_id else {
            continue;
        };
        let resolved = arena_db
            .resolve_playable_wasm_bot(
                old_bot_id,
                emp.ai_wasm_lineage_id,
                arena_core::prt_code(emp.race.prt),
            )
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let (bot_id, bot_name, wasm_sha256) = match resolved {
            ResolvedWasmBot::Exact {
                bot_id,
                name,
                wasm_sha256,
            } => (bot_id, name, wasm_sha256),
            ResolvedWasmBot::UpgradedLineage {
                bot_id,
                name,
                version,
                wasm_sha256,
            } => {
                plan.seat_meta_updates.push((eid, Some(bot_id), Some(name.clone())));
                plan.notices.push((
                    emp.name.clone(),
                    format!(
                        "Prior WASM bot version retired/purged; switched to {} v{} in the same lineage.",
                        name, version
                    ),
                ));
                (bot_id, name, wasm_sha256)
            }
            ResolvedWasmBot::Unavailable => {
                plan.seat_meta_updates.push((eid, None, None));
                plan.fallback_empires.push(eid);
                plan.notices.push((
                    emp.name.clone(),
                    "WASM bot is retired/unavailable with no active replacement in its lineage; switched permanently to House Hard AI."
                        .to_string(),
                ));
                continue;
            }
        };
        if let Some(view) = build_player_view(universe, eid) {
            plan.seat_requests.push(arena_core::HumanTurnSeatRequest {
                empire_id: eid,
                bot_id,
                bot_name,
                wasm_sha256,
                turn_request: arena_core::BotTurnRequest {
                    protocol_version: arena_core::ARENA_PROTOCOL_VERSION,
                    match_id: format!("human_{}", game_id),
                    game_index: 0,
                    total_games: 1,
                    turn_index: universe.year.saturating_sub(2400),
                    year: universe.year,
                    time_budget_ms: limits.wall_ms_per_turn,
                    fuel_budget: Some(limits.fuel_per_turn),
                    bot_state: universe.wasm_bot_states.get(&eid).cloned(),
                    view,
                },
            });
        }
    }
    Ok(plan)
}

enum DispatchStep {
    Resolved(Box<GameStateResponse>),
    /// Waiting on the Arena worker to play this turn's WASM bots.
    Enqueued {
        turn_id: i64,
    },
}

/// Resolves the turn, or queues it for the Arena worker if any living seat is a WASM bot.
/// The caller must hold the game lock.
fn resolve_or_enqueue_turn(
    db: &Db,
    arena: &crate::arena_api::ArenaRunManager,
    game_id: i64,
    viewer_uid: crate::auth::UserId,
    stored: StoredGame,
    override_viewer_orders: Option<EmpireOrders>,
    branch_name: Option<String>,
) -> Result<DispatchStep, ApiError> {
    let plan = plan_wasm_turn(&arena.db, game_id, &stored)?;
    if plan.seat_requests.is_empty() {
        let state = resolve_game_turn_with_bot_orders(
            db,
            game_id,
            viewer_uid,
            stored,
            override_viewer_orders,
            branch_name.as_deref(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            &plan.seat_meta_updates,
            &plan.notices,
        )?;
        return Ok(DispatchStep::Resolved(Box::new(state)));
    }

    if !arena.is_worker_enabled() {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Arena worker is disabled; cannot resolve WASM bot turns".to_string(),
        ));
    }

    let turn_id = stored.timeline.current_turn_id;
    // The worker's result arrives in a later request, which reads the orders back from the database.
    if let Some(mut orders) = override_viewer_orders {
        validate_orders_strings(&orders)?;
        validate_order_designs(&stored.universe, stored.human_empire_id, &orders)?;
        if let Some(rp) = orders.research_pct.as_mut() {
            *rp = (*rp).min(100);
        }
        db.save_staged_orders(game_id, viewer_uid, Some(turn_id), &orders)?;
    }

    let envelope = crate::arena_db::HumanTurnEnvelope {
        worker: arena_core::HumanTurnJobPayload {
            game_id,
            turn_id,
            year: stored.universe.year,
            seats: plan.seat_requests,
        },
        viewer_user_id: viewer_uid,
        branch_name,
        notices: plan.notices,
        fallback_empires: plan.fallback_empires,
    };
    arena
        .db
        .enqueue_human_turn_job(viewer_uid, &envelope, arena.max_daily_human_turns)
        .map_err(|e| match e {
            crate::arena_db::WorkerDbError::Conflict(m) => ApiError(StatusCode::CONFLICT, m),
            other => ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Enqueue human_turn failed: {:?}", other),
            ),
        })?;
    Ok(DispatchStep::Enqueued { turn_id })
}

/// Waits briefly for the Arena worker, so most WASM bot turns still resolve in one request.
async fn await_dispatched_turn(
    state: &AppState,
    game_id: i64,
    viewer_uid: crate::auth::UserId,
    step: DispatchStep,
) -> Result<TurnDispatchOutcome, ApiError> {
    let turn_id = match step {
        DispatchStep::Resolved(gs) => return Ok(TurnDispatchOutcome::Resolved(gs)),
        DispatchStep::Enqueued { turn_id } => turn_id,
    };
    let waiter = state.arena.human_turn_waiter(game_id, turn_id);
    state.arena.maybe_wake_worker_interactive();

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        let notified = waiter.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let arena = state.arena.clone();
        let (fresh, job_status) = state
            .blocking(move |db| {
                let current = db
                    .get_turn_status(game_id, viewer_uid)?
                    .and_then(|ts| ts.current_turn_id);
                if current.is_some() && current != Some(turn_id) {
                    if let Some(stored) = db.load_game(game_id, viewer_uid)? {
                        return Ok((Some(Box::new(build_game_state_response(&stored)?)), None));
                    }
                }
                let job = arena
                    .db
                    .get_human_turn_job_status(game_id, turn_id)
                    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
                Ok((None, job))
            })
            .await?;
        if let Some(gs) = fresh {
            return Ok(TurnDispatchOutcome::Resolved(gs));
        }
        let status = match job_status {
            Some((st, code)) if st == "failed" => {
                return Err(ApiError(
                    StatusCode::BAD_GATEWAY,
                    format!(
                        "WASM bot worker failed to resolve turn ({})",
                        code.unwrap_or_else(|| "WorkerError".to_string())
                    ),
                ))
            }
            Some((st, _)) => st,
            None => "pending".to_string(),
        };

        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Ok(TurnDispatchOutcome::Pending {
                game_id,
                turn_id,
                status,
            });
        }
        tokio::select! {
            _ = &mut notified => (),
            _ = tokio::time::sleep_until(deadline.min(now + std::time::Duration::from_secs(2))) => (),
        };
    }
}

async fn submit_turn_response(
    state: &AppState,
    game_id: i64,
    viewer_uid: crate::auth::UserId,
    outcome: TurnDispatchOutcome,
) -> Result<Json<SubmitTurnResponse>, ApiError> {
    let mut turn_status = state
        .blocking(move |db| {
            db.get_turn_status(game_id, viewer_uid)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })
        })
        .await?;
    Ok(Json(match outcome {
        TurnDispatchOutcome::Resolved(gs) => SubmitTurnResponse {
            resolved: true,
            wasm_resolving: false,
            turn_status,
            state: Some(*gs),
        },
        TurnDispatchOutcome::Pending { status, .. } => {
            turn_status.has_wasm_bots = true;
            turn_status.wasm_turn_status = Some(status);
            SubmitTurnResponse {
                resolved: false,
                wasm_resolving: true,
                turn_status,
                state: None,
            }
        }
    }))
}

async fn advance_turn(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    body: Bytes,
) -> Result<axum::response::Response, ApiError> {
    let guard = state.lock_game(game_id).await;
    let (body_orders, branch_name) = if body.is_empty() {
        (None, None)
    } else {
        let req: TurnRequest = serde_json::from_slice(&body)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("Invalid JSON: {}", e)))?;
        if let Some(ref ord) = req.orders {
            validate_orders_strings(ord)?;
        }
        let clean_branch = validate_optional_single_line(
            req.branch_name.as_deref(),
            "Branch name",
            MAX_BRANCH_NAME_CHARS,
        )?;
        (req.orders, clean_branch)
    };

    let owner_user_id = user.id;
    let arena = state.arena.clone();
    let step = state
        .blocking(move |db| {
            let _guard = guard;
            let stored = db.load_game(game_id, owner_user_id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;
            if stored.mode == "multi" {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "Use /submit-turn or /force-turn in multiplayer games".to_string(),
                ));
            }
            let orders = body_orders.unwrap_or_else(|| stored.staged_orders.clone());
            validate_order_designs(&stored.universe, stored.human_empire_id, &orders)?;
            resolve_or_enqueue_turn(
                db,
                &arena,
                game_id,
                owner_user_id,
                stored,
                Some(orders),
                branch_name,
            )
        })
        .await?;

    match await_dispatched_turn(&state, game_id, owner_user_id, step).await? {
        TurnDispatchOutcome::Resolved(gs) => Ok((StatusCode::OK, Json(*gs)).into_response()),
        TurnDispatchOutcome::Pending {
            game_id,
            turn_id,
            status,
        } => Ok((
            StatusCode::ACCEPTED,
            Json(PendingTurnResponse {
                pending: true,
                game_id,
                turn_id,
                status,
            }),
        )
            .into_response()),
    }
}

async fn submit_turn_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    body: Bytes,
) -> Result<Json<SubmitTurnResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    let req: SubmitTurnRequest = if body.is_empty() {
        SubmitTurnRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("Invalid JSON: {}", e)))?
    };

    if let Some(ref orders) = req.orders {
        validate_orders_strings(orders)?;
    }

    let viewer_uid = user.id;
    let arena = state.arena.clone();
    let step = state
        .blocking(move |db| {
            // Held until the turn resolves or is queued: a repeated submit (double-click, retry)
            // must find the turn already moved on, not resolve a second one.
            let _guard = guard;
            if let Some(expected) = req.turn_id {
                let current = db
                    .get_turn_status(game_id, viewer_uid)?
                    .ok_or_else(|| {
                        ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                    })?
                    .current_turn_id;
                if current != Some(expected) {
                    return Err(stale_turn_error(expected, current));
                }
            }
            if let Some(mut orders) = req.orders {
                if let Some(rp) = orders.research_pct.as_mut() {
                    *rp = (*rp).min(100);
                }
                validate_staged_order_designs(db, game_id, viewer_uid, &orders)?;
                match db.save_staged_orders(game_id, viewer_uid, req.turn_id, &orders)? {
                    crate::db::SaveOrdersOutcome::Saved => {}
                    crate::db::SaveOrdersOutcome::NotFound => {
                        return Err(ApiError(
                            StatusCode::NOT_FOUND,
                            format!("Game {} not found", game_id),
                        ));
                    }
                    crate::db::SaveOrdersOutcome::InLobby => {
                        return Err(ApiError(
                            StatusCode::CONFLICT,
                            "Game is still in lobby".to_string(),
                        ));
                    }
                    crate::db::SaveOrdersOutcome::TurnMismatch { expected, actual } => {
                        return Err(stale_turn_error(expected, actual));
                    }
                }
            }

            let want_sub = req.submitted.unwrap_or(true);
            let (all_submitted, turn_status) = db
                .set_seat_submitted(game_id, viewer_uid, want_sub)?
                .ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;
            if !all_submitted {
                return Ok(Err(turn_status));
            }

            let stored = db.load_game(game_id, viewer_uid)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;
            resolve_or_enqueue_turn(db, &arena, game_id, viewer_uid, stored, None, None).map(Ok)
        })
        .await?;

    let step = match step {
        Ok(step) => step,
        Err(turn_status) => {
            return Ok(Json(SubmitTurnResponse {
                resolved: false,
                wasm_resolving: false,
                turn_status,
                state: None,
            }))
        }
    };
    let outcome = await_dispatched_turn(&state, game_id, viewer_uid, step).await?;
    submit_turn_response(&state, game_id, viewer_uid, outcome).await
}

async fn force_turn_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<SubmitTurnResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    let viewer_uid = user.id;
    let arena = state.arena.clone();
    let step = state
        .blocking(move |db| {
            let _guard = guard;
            let stored = db.load_game(game_id, viewer_uid)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;
            if !stored.is_host {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "Only the host can force turn generation".to_string(),
                ));
            }
            resolve_or_enqueue_turn(db, &arena, game_id, viewer_uid, stored, None, None)
        })
        .await?;
    let outcome = await_dispatched_turn(&state, game_id, viewer_uid, step).await?;
    submit_turn_response(&state, game_id, viewer_uid, outcome).await
}

async fn get_turn_status_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<TurnStatusResponse>, ApiError> {
    let arena = state.arena.clone();
    state
        .blocking(move |db| {
            let mut ts = db.get_turn_status(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;
            if let Some(tid) = ts.current_turn_id {
                if let Ok(Some((st, err))) = arena.db.get_human_turn_job_status(game_id, tid) {
                    ts.has_wasm_bots = true;
                    ts.wasm_turn_status = Some(st);
                    ts.wasm_turn_error = err;
                }
            }
            Ok(Json(ts))
        })
        .await
}

async fn export_game(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<ExportSavePayload>, ApiError> {
    state
        .blocking(move |db| {
            let mut stored = db.load_game(game_id, user.id)?.ok_or_else(|| {
                ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
            })?;

            if stored.mode == "multi" && !(stored.is_host && stored.status == "finished") {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "Active multiplayer saves cannot be exported to preserve fog-of-war"
                        .to_string(),
                ));
            }

            stored.universe.wasm_bot_states.clear();
            Ok(Json(ExportSavePayload {
                format: "stars-reimagined-save-v1".to_string(),
                name: stored.name,
                human_empire_id: stored.human_empire_id,
                universe: stored.universe,
                staged_orders: stored.staged_orders,
            }))
        })
        .await
}

fn validate_import_universe(u: &UniverseState, human_empire_id: EmpireId) -> Result<(), String> {
    if u.empires.is_empty() || !u.empires.contains_key(&human_empire_id) {
        return Err("Save universe does not contain human empire".to_string());
    }
    if u.planets.is_empty()
        || !u.width.is_finite()
        || !u.height.is_finite()
        || u.width <= 0.0
        || u.height <= 0.0
    {
        return Err("Save universe has invalid dimensions or missing planets".to_string());
    }
    if u.next_design_id == 0
        || u.next_fleet_id == 0
        || u.next_minefield_id == 0
        || u.next_packet_id == 0
    {
        return Err("Save universe has zero next_*_id counter".to_string());
    }

    let max_design_id = u
        .empires
        .values()
        .flat_map(|e| e.designs.iter().map(|d| d.id))
        .max()
        .unwrap_or(0);
    if u.next_design_id <= max_design_id {
        return Err(format!(
            "next_design_id ({}) must exceed existing max design id ({})",
            u.next_design_id, max_design_id
        ));
    }
    let max_fleet_id = u.fleets.keys().copied().max().unwrap_or(0);
    if u.next_fleet_id <= max_fleet_id {
        return Err(format!(
            "next_fleet_id ({}) must exceed existing max fleet id ({})",
            u.next_fleet_id, max_fleet_id
        ));
    }
    let max_mf_id = u.minefields.keys().copied().max().unwrap_or(0);
    if u.next_minefield_id <= max_mf_id {
        return Err(format!(
            "next_minefield_id ({}) must exceed existing max minefield id ({})",
            u.next_minefield_id, max_mf_id
        ));
    }
    let max_pkt_id = u.packets.keys().copied().max().unwrap_or(0);
    if u.next_packet_id <= max_pkt_id {
        return Err(format!(
            "next_packet_id ({}) must exceed existing max packet id ({})",
            u.next_packet_id, max_pkt_id
        ));
    }
    let max_salvage_id = u.salvage.keys().copied().max().unwrap_or(0);
    if u.next_salvage_id == 0 || u.next_salvage_id <= max_salvage_id {
        return Err(format!(
            "next_salvage_id ({}) must exceed existing max salvage id ({})",
            u.next_salvage_id, max_salvage_id
        ));
    }

    for emp in u.empires.values() {
        validate_single_line_str(
            &emp.name,
            &format!("Empire {} name", emp.id),
            false,
            MAX_ENTITY_NAME_CHARS,
        )?;
        validate_single_line_str(
            &emp.race.name,
            &format!("Empire {} race name", emp.id),
            true,
            MAX_ENTITY_NAME_CHARS,
        )?;
        for d in &emp.designs {
            validate_single_line_str(
                &d.name,
                &format!("Empire {} design {} name", emp.id, d.id),
                false,
                MAX_ENTITY_NAME_CHARS,
            )?;
        }
        for (key, d) in &emp.seen_designs {
            validate_single_line_str(
                key,
                &format!("Empire {} seen_designs key", emp.id),
                false,
                MAX_SEEN_DESIGN_KEY_CHARS,
            )?;
            validate_single_line_str(
                &d.name,
                &format!("Empire {} seen design name", emp.id),
                false,
                MAX_ENTITY_NAME_CHARS,
            )?;
        }
        for h in [emp.race.grav, emp.race.temp, emp.race.rad] {
            if h.min < 0 || h.max > 100 || h.min > h.max {
                return Err(format!("Empire {} has invalid habitability range", emp.id));
            }
        }
        if emp.race.colonists_per_res == 0 {
            return Err(format!("Empire {} has colonists_per_res = 0", emp.id));
        }
        if emp.race.prt != sim_core::state::Prt::Ar
            && (emp.race.mine_cost == 0
                || emp.race.factory_cost == 0
                || emp.race.mine_operable == 0
                || emp.race.factory_operable == 0)
        {
            return Err(format!(
                "Empire {} has zero mine/factory cost or operable rate",
                emp.id
            ));
        }
    }

    for p in &u.planets {
        validate_single_line_str(
            &p.name,
            &format!("Planet {} name", p.id),
            false,
            MAX_ENTITY_NAME_CHARS,
        )?;
        if !p.x.is_finite() || !p.y.is_finite() {
            return Err(format!("Planet {} has non-finite coordinates", p.id));
        }
        for env in [p.env, p.original_env] {
            if !(0..=100).contains(&env.grav)
                || !(0..=100).contains(&env.temp)
                || !(0..=100).contains(&env.rad)
            {
                return Err(format!("Planet {} has out-of-range environment", p.id));
            }
        }
        if let Some(oid) = p.owner {
            let Some(emp) = u.empires.get(&oid) else {
                return Err(format!("Planet {} references missing owner {}", p.id, oid));
            };
            if let Some(sb_id) = p.starbase {
                if !emp.designs.iter().any(|d| d.id == sb_id) {
                    return Err(format!(
                        "Planet {} references missing starbase design {}",
                        p.id, sb_id
                    ));
                }
            }
        }
    }

    for f in u.fleets.values() {
        validate_single_line_str(
            &f.name,
            &format!("Fleet {} name", f.id),
            false,
            MAX_IMPORTED_FLEET_NAME_CHARS,
        )?;
        if !f.x.is_finite()
            || !f.y.is_finite()
            || f.waypoints
                .iter()
                .any(|w| !w.x.is_finite() || !w.y.is_finite())
        {
            return Err(format!("Fleet {} has non-finite coordinates", f.id));
        }
        let Some(emp) = u.empires.get(&f.owner) else {
            return Err(format!(
                "Fleet {} references missing owner {}",
                f.id, f.owner
            ));
        };
        for &did in f.ships.keys() {
            if !emp.designs.iter().any(|d| d.id == did) {
                return Err(format!(
                    "Fleet {} references missing design {} on empire {}",
                    f.id, did, f.owner
                ));
            }
        }
    }

    for mf in u.minefields.values() {
        if !mf.x.is_finite() || !mf.y.is_finite() || !u.empires.contains_key(&mf.owner) {
            return Err(format!("Minefield {} invalid coords or owner", mf.id));
        }
    }
    for pkt in u.packets.values() {
        if !pkt.x.is_finite() || !pkt.y.is_finite() || !u.empires.contains_key(&pkt.owner) {
            return Err(format!("Packet {} invalid coords or owner", pkt.id));
        }
    }
    for sal in u.salvage.values() {
        if !sal.x.is_finite() || !sal.y.is_finite() {
            return Err(format!("Salvage {} invalid coordinates", sal.id));
        }
    }

    if u.replays.len() > MAX_IMPORTED_REPLAYS {
        return Err(format!(
            "Save universe has too many replays ({} > {})",
            u.replays.len(),
            MAX_IMPORTED_REPLAYS
        ));
    }
    for (idx, rep) in u.replays.iter().enumerate() {
        if let Some(ref pn) = rep.planet_name {
            validate_single_line_str(
                pn,
                &format!("Replay {} planet name", idx),
                false,
                MAX_ENTITY_NAME_CHARS,
            )?;
        }
        for st in &rep.initial_stacks {
            validate_single_line_str(
                &st.design.name,
                &format!("Replay {} stack design name", idx),
                false,
                MAX_ENTITY_NAME_CHARS,
            )?;
        }
        if rep.events.len() > MAX_IMPORTED_REPLAY_EVENTS {
            return Err(format!(
                "Replay {} has too many events ({} > {})",
                idx,
                rep.events.len(),
                MAX_IMPORTED_REPLAY_EVENTS
            ));
        }
        for ev in &rep.events {
            if let BattleEvent::FireBeam { weapon_name, .. }
            | BattleEvent::FireTorpedo { weapon_name, .. } = ev
            {
                validate_single_line_str(
                    weapon_name,
                    &format!("Replay {} weapon name", idx),
                    false,
                    MAX_ENTITY_NAME_CHARS,
                )?;
            }
        }
    }

    if u.retired_fleets.len() > MAX_IMPORTED_RETIRED_FLEETS {
        return Err(format!(
            "Save universe has too many retired fleets ({} > {})",
            u.retired_fleets.len(),
            MAX_IMPORTED_RETIRED_FLEETS
        ));
    }
    for (&fid, name) in &u.retired_fleets {
        validate_single_line_str(
            name,
            &format!("Retired fleet {} name", fid),
            false,
            MAX_IMPORTED_FLEET_NAME_CHARS,
        )?;
    }

    for (&eid, logs) in &u.turn_logs {
        if logs.len() > MAX_IMPORTED_TURN_LOGS_PER_EMPIRE {
            return Err(format!(
                "Empire {} has too many turn log entries ({} > {})",
                eid,
                logs.len(),
                MAX_IMPORTED_TURN_LOGS_PER_EMPIRE
            ));
        }
        for ev in logs {
            if !sim_core::turn_log::event_has_finite_coords(ev) {
                return Err(format!(
                    "Empire {} turn log event has non-finite coordinates",
                    eid
                ));
            }
        }
    }

    for (&eid, hist) in &u.log_history {
        if hist.len() > MAX_IMPORTED_LOG_HISTORY_PER_EMPIRE {
            return Err(format!(
                "Empire {} has too many log history entries ({} > {})",
                eid,
                hist.len(),
                MAX_IMPORTED_LOG_HISTORY_PER_EMPIRE
            ));
        }
        for entry in hist {
            if !sim_core::turn_log::event_has_finite_coords(&entry.event) {
                return Err(format!(
                    "Empire {} log history event has non-finite coordinates",
                    eid
                ));
            }
        }
    }

    Ok(())
}

async fn import_game(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(payload): Json<ExportSavePayload>,
) -> Result<(StatusCode, Json<GameStateResponse>), ApiError> {
    if payload.format != "stars-reimagined-save-v1" {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("Unsupported save format '{}'", payload.format),
        ));
    }
    let clean_name =
        validate_optional_single_line(Some(&payload.name), "Game name", MAX_GAME_NAME_CHARS)?
            .unwrap_or_else(|| "Imported Sector".to_string());
    validate_orders_strings(&payload.staged_orders)?;
    let mut payload = payload;
    payload.universe.wasm_bot_states.clear();
    validate_import_universe(&payload.universe, payload.human_empire_id)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;

    state.admit_new_game(user.id).await?;
    let owner_user_id = user.id;
    let owner_username = user.username.clone();
    let resp = state
        .blocking(move |db| -> Result<GameStateResponse, ApiError> {
            let (game_id, timeline) = db.create_game(
                owner_user_id,
                &clean_name,
                &payload.universe,
                payload.human_empire_id,
                &payload.staged_orders,
                false,
            )?;

            let seats = solo_seats_for_universe(
                owner_user_id,
                &owner_username,
                &payload.universe,
                payload.human_empire_id,
            );
            let stored = StoredGame {
                id: game_id,
                owner_user_id,
                name: clean_name,
                mode: "solo".to_string(),
                status: "active".to_string(),
                invite_code: None,
                seed: payload.universe.seed,
                human_empire_id: payload.human_empire_id,
                is_host: true,
                universe: payload.universe,
                staged_orders: payload.staged_orders,
                timeline,
                seats,
                viewer_submitted: false,
                public_spectate: false,
            };
            build_game_state_response(&stored)
        })
        .await?;

    Ok((StatusCode::CREATED, Json(resp)))
}

async fn get_history(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
) -> Result<Json<HistoryResponse>, ApiError> {
    state
        .blocking(move |db| {
            let (current_turn_id, nodes) =
                db.list_turn_history(game_id, user.id)?.ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;
            Ok(Json(HistoryResponse {
                game_id,
                current_turn_id,
                nodes,
            }))
        })
        .await
}

async fn get_turn_replays(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((game_id, turn_id)): Path<(i64, i64)>,
) -> Result<Json<TurnReplaysResponse>, ApiError> {
    state
        .blocking(move |db| {
            let (year, replays) = db
                .load_turn_replays(game_id, user.id, turn_id)?
                .ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;
            Ok(Json(TurnReplaysResponse {
                game_id,
                turn_id,
                year,
                replays,
            }))
        })
        .await
}

fn compute_victory_state(universe: &UniverseState, human_empire_id: EmpireId) -> VictoryState {
    let mut team_planets = 0usize;
    let mut hostile_planets = 0usize;
    for p in &universe.planets {
        match p.owner {
            Some(o) if same_team(universe, human_empire_id, o) => team_planets += 1,
            Some(o) if is_hostile(universe, human_empire_id, o) => hostile_planets += 1,
            _ => {}
        }
    }
    if team_planets == 0 {
        VictoryState::Defeat
    } else if hostile_planets == 0 {
        VictoryState::Victory
    } else {
        VictoryState::Playing
    }
}

async fn get_score_history(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Query(query): Query<ScoreHistoryQuery>,
) -> Result<Json<ScoreHistoryResponse>, ApiError> {
    let owner_user_id = user.id;
    let branch_req = query.branch;
    let want_full = query.full_branch.unwrap_or(false);
    let resp = state
        .blocking(move |db| -> Result<ScoreHistoryResponse, ApiError> {
            let (stored, branch_name, full_series) = db
                .load_game_score_series(game_id, owner_user_id, branch_req.as_deref())?
                .ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;

            let branch_tip_year = full_series
                .last()
                .map(|(n, _)| n.year)
                .unwrap_or(stored.universe.year);
            let cut_idx = full_series
                .iter()
                .position(|(n, _)| n.id == stored.timeline.current_turn_id);
            let is_past_turn = cut_idx.is_some_and(|idx| idx + 1 < full_series.len());
            let full_branch = want_full || !is_past_turn;
            let series = if let (true, false, Some(idx)) = (is_past_turn, want_full, cut_idx) {
                full_series.into_iter().take(idx + 1).collect()
            } else {
                full_series
            };

            let human_id = stored.human_empire_id;
            let victory_state = compute_victory_state(&stored.universe, human_id);
            let match_over = !matches!(victory_state, VictoryState::Playing);
            let public_scores = stored.universe.public_scores;
            let reveal_all_empires = public_scores || match_over;

            // Detect elimination year along the branch (first turn after owning >=1 planet where planets == 0).
            let mut had_planet: BTreeMap<EmpireId, bool> = BTreeMap::new();
            let mut elim_year: BTreeMap<EmpireId, Option<u32>> = BTreeMap::new();
            for (node, stats_vec) in &series {
                for st in stats_vec {
                    if st.planets > 0 {
                        had_planet.insert(st.empire_id, true);
                        elim_year.insert(st.empire_id, None);
                    } else if *had_planet.get(&st.empire_id).unwrap_or(&false)
                        && elim_year.get(&st.empire_id).and_then(|x| *x).is_none()
                    {
                        elim_year.insert(st.empire_id, Some(node.year));
                    }
                }
            }

            let mut empires = Vec::new();
            for (&eid, emp) in &stored.universe.empires {
                let seat_opt = stored.seats.iter().find(|s| s.empire_id == eid);
                let is_viewer = eid == human_id;
                let is_ally = same_team(&stored.universe, human_id, eid);
                let is_human = seat_opt.map(|s| s.is_human).unwrap_or(is_viewer);
                if !reveal_all_empires && !is_ally {
                    continue;
                }
                let reveal_traits = is_ally || match_over;
                let disp_name = if emp.race.name.trim().is_empty() {
                    seat_opt
                        .and_then(|s| s.username.clone())
                        .unwrap_or_else(|| emp.name.clone())
                } else if is_viewer {
                    emp.race.name.clone()
                } else if is_human {
                    format!(
                        "{} ({})",
                        seat_opt
                            .and_then(|s| s.username.as_deref())
                            .unwrap_or(&emp.name),
                        emp.race.name
                    )
                } else {
                    format!("{} (#{})", emp.name, eid)
                };
                empires.push(ScoreEmpireInfo {
                    id: eid,
                    team_id: team_of(&stored.universe, eid),
                    name: disp_name,
                    is_human,
                    prt_label: reveal_traits.then(|| format!("{:?}", emp.race.prt)),
                    ai_difficulty: (!is_human && reveal_traits).then(|| match emp.ai_cheese {
                        Some(AiCheeseStrategy::FrigateRush) => "Frigate Rush".to_string(),
                        Some(AiCheeseStrategy::EcoTurtle) => "Eco Turtle".to_string(),
                        Some(AiCheeseStrategy::PacketSpam) => "Packet Spam".to_string(),
                        Some(AiCheeseStrategy::MineWall) => "Mine Wall".to_string(),
                        None => format!("{:?}", emp.ai_difficulty),
                    }),
                    eliminated_year: elim_year.get(&eid).copied().flatten(),
                });
            }

            let mut points = Vec::with_capacity(series.len());
            let mut war_totals = CampaignWarTotals::default();
            let mut battle_candidates: Vec<TurningPointBattle> = Vec::new();

            for (node, stats_vec) in series {
                let filtered_stats: Vec<EmpireTurnStats> = if reveal_all_empires {
                    stats_vec
                } else {
                    stats_vec
                        .into_iter()
                        .filter(|s| same_team(&stored.universe, human_id, s.empire_id))
                        .collect()
                };

                for site in &node.battles {
                    war_totals.total_battles += 1;
                    if site
                        .winner_empire
                        .is_some_and(|w| same_team(&stored.universe, human_id, w))
                    {
                        war_totals.battles_won += 1;
                    } else if site.winner_empire.is_some() {
                        war_totals.battles_lost += 1;
                    }
                    war_totals.friendly_ships_lost += site.friendly_ships_lost;
                    war_totals.enemy_ships_lost += site.enemy_ships_lost;
                    war_totals.friendly_kt_lost += site.friendly_kt_lost;
                    war_totals.enemy_kt_lost += site.enemy_kt_lost;
                    if site.enemy_starbase_lost {
                        war_totals.enemy_starbases_destroyed += 1;
                    }
                    if site.friendly_starbase_lost {
                        war_totals.friendly_starbases_lost += 1;
                    }
                    let total_kt_lost = site.friendly_kt_lost.saturating_add(site.enemy_kt_lost);
                    battle_candidates.push(TurningPointBattle {
                        turn_id: node.id,
                        year: node.year,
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

                points.push(ScoreTurnPoint {
                    turn_id: node.id,
                    year: node.year,
                    empires: filtered_stats,
                    battle_count: node.battle_count,
                    friendly_kt_lost: node.friendly_kt_lost,
                    enemy_kt_lost: node.enemy_kt_lost,
                    friendly_ships_lost: node.friendly_ships_lost,
                    enemy_ships_lost: node.enemy_ships_lost,
                });
            }

            battle_candidates.sort_by(|a, b| {
                let a_sb = a.enemy_starbase_lost || a.friendly_starbase_lost;
                let b_sb = b.enemy_starbase_lost || b.friendly_starbase_lost;
                let a_ships = a.initial_friendly_ships + a.initial_enemy_ships;
                let b_ships = b.initial_friendly_ships + b.initial_enemy_ships;
                b.total_kt_lost
                    .cmp(&a.total_kt_lost)
                    .then_with(|| b_sb.cmp(&a_sb))
                    .then_with(|| b_ships.cmp(&a_ships))
                    .then_with(|| b.year.cmp(&a.year))
            });
            let turning_point_battle = battle_candidates.first().cloned();
            let top_battles: Vec<TurningPointBattle> =
                battle_candidates.into_iter().take(5).collect();

            Ok(ScoreHistoryResponse {
                game_id,
                game_name: stored.name,
                branch_name,
                current_turn_id: stored.timeline.current_turn_id,
                branch_tip_year,
                is_past_turn,
                full_branch,
                human_empire_id: human_id,
                victory_state,
                public_scores,
                reveal_all_empires,
                spectator: false,
                empires,
                points,
                turning_point_battle,
                top_battles,
                war_totals,
            })
        })
        .await?;

    Ok(Json(resp))
}

async fn checkout_turn_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<CheckoutRequest>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            let stored = db
                .checkout_turn(game_id, user.id, req.turn_id)?
                .ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;
            Ok(Json(build_game_state_response(&stored)?))
        })
        .await
}

async fn rename_branch_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<RenameBranchRequest>,
) -> Result<Json<HistoryResponse>, ApiError> {
    let old_clean =
        validate_single_line_str(&req.old_name, "Branch name", false, MAX_BRANCH_NAME_CHARS)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    let new_clean =
        validate_single_line_str(&req.new_name, "Branch name", false, MAX_BRANCH_NAME_CHARS)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            db.rename_branch(game_id, user.id, &old_clean, &new_clean)?
                .ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;
            let (current_turn_id, nodes) =
                db.list_turn_history(game_id, user.id)?.ok_or_else(|| {
                    ApiError(StatusCode::NOT_FOUND, format!("Game {} not found", game_id))
                })?;
            Ok(Json(HistoryResponse {
                game_id,
                current_turn_id,
                nodes,
            }))
        })
        .await
}

async fn rename_game_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<RenameGameRequest>,
) -> Result<Json<RenameGameResponse>, ApiError> {
    let clean_name = validate_single_line_str(&req.name, "Game name", false, MAX_GAME_NAME_CHARS)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            match db.rename_game(game_id, user.id, &clean_name)? {
                RenameGameOutcome::Renamed { id, name } => {
                    Ok(Json(RenameGameResponse { id, name }))
                }
                RenameGameOutcome::Forbidden => Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "Only the game owner / host can rename this sector".to_string(),
                )),
                RenameGameOutcome::NotFound => Err(ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Game {} not found", game_id),
                )),
            }
        })
        .await
}

async fn set_game_spectate_handler(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(game_id): Path<i64>,
    Json(req): Json<SetSpectateRequest>,
) -> Result<Json<SetSpectateResponse>, ApiError> {
    let guard = state.lock_game(game_id).await;
    state
        .blocking(move |db| {
            let _guard = guard;
            match db.set_game_public_spectate(game_id, user.id, req.public_spectate)? {
                SetSpectateOutcome::Updated {
                    id,
                    public_spectate,
                } => Ok(Json(SetSpectateResponse {
                    id,
                    public_spectate,
                })),
                SetSpectateOutcome::Forbidden => Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "Only the game owner / host can change spectator visibility".to_string(),
                )),
                SetSpectateOutcome::NotFound => Err(ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Game {} not found", game_id),
                )),
                SetSpectateOutcome::Conflict(msg) => Err(ApiError(StatusCode::CONFLICT, msg)),
            }
        })
        .await
}

async fn list_public_games_handler(
    State(state): State<AppState>,
    Query(query): Query<PublicGamesQuery>,
) -> Result<Json<Vec<PublicGameSummary>>, ApiError> {
    state
        .blocking(move |db| {
            let list = db.list_public_games(query.status.as_deref(), query.game_type.as_deref())?;
            Ok(Json(list))
        })
        .await
}

async fn get_public_game_status_handler(
    State(state): State<AppState>,
    Path(game_id): Path<i64>,
) -> Result<Json<PublicGameStatus>, ApiError> {
    state
        .blocking(move |db| {
            let st = db.load_public_game_status(game_id)?.ok_or_else(|| {
                ApiError(
                    StatusCode::NOT_FOUND,
                    format!("Public game {} not found", game_id),
                )
            })?;
            Ok(Json(st))
        })
        .await
}

async fn get_public_game_handler(
    State(state): State<AppState>,
    Path(game_id): Path<i64>,
    Query(query): Query<PublicGameStateQuery>,
) -> Result<Json<GameStateResponse>, ApiError> {
    let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)?;
    let turn_id = query.turn_id;
    let resp = state
        .blocking(move |db| -> Result<GameStateResponse, ApiError> {
            let stored = db
                .load_public_game_snapshot(game_id, turn_id)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Public game {} snapshot not found", game_id),
                    )
                })?;
            build_spectator_state_response(&stored, pov_empire)
        })
        .await?;
    Ok(Json(resp))
}

async fn get_public_history_handler(
    State(state): State<AppState>,
    Path(game_id): Path<i64>,
    Query(query): Query<PublicHistoryQuery>,
) -> Result<Json<HistoryResponse>, ApiError> {
    state
        .blocking(move |db| {
            let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)?;
            let (current_turn_id, nodes) = db
                .list_public_turn_history(game_id, pov_empire)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Public game {} not found", game_id),
                    )
                })?;
            Ok(Json(HistoryResponse {
                game_id,
                current_turn_id,
                nodes,
            }))
        })
        .await
}

async fn get_public_turn_replays_handler(
    State(state): State<AppState>,
    Path((game_id, turn_id)): Path<(i64, i64)>,
    Query(query): Query<PublicHistoryQuery>,
) -> Result<Json<TurnReplaysResponse>, ApiError> {
    state
        .blocking(move |db| {
            let pov_empire = parse_pov_empire(query.pov.as_deref(), query.empire_id)?;
            let (year, replays) = db
                .load_public_turn_replays(game_id, turn_id, pov_empire)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Public game {} turn {} not found", game_id, turn_id),
                    )
                })?;
            Ok(Json(TurnReplaysResponse {
                game_id,
                turn_id,
                year,
                replays,
            }))
        })
        .await
}

async fn get_public_score_history_handler(
    State(state): State<AppState>,
    Path(game_id): Path<i64>,
    Query(query): Query<PublicScoreHistoryQuery>,
) -> Result<Json<ScoreHistoryResponse>, ApiError> {
    let branch_req = query.branch;
    let turn_id_req = query.turn_id;
    let want_full = query.full_branch.unwrap_or(false);
    let resp = state
        .blocking(move |db| -> Result<ScoreHistoryResponse, ApiError> {
            let (stored, branch_name, full_series) = db
                .load_public_score_series(game_id, branch_req.as_deref(), turn_id_req)?
                .ok_or_else(|| {
                    ApiError(
                        StatusCode::NOT_FOUND,
                        format!("Public game {} not found", game_id),
                    )
                })?;

            let branch_tip_year = full_series
                .last()
                .map(|(n, _)| n.year)
                .unwrap_or(stored.universe.year);
            let cut_idx = full_series
                .iter()
                .position(|(n, _)| n.id == stored.timeline.current_turn_id);
            let is_past_turn = cut_idx.is_some_and(|idx| idx + 1 < full_series.len());
            let full_branch = want_full || !is_past_turn;
            let series = if let (true, false, Some(idx)) = (is_past_turn, want_full, cut_idx) {
                full_series.into_iter().take(idx + 1).collect()
            } else {
                full_series
            };

            let mut alive_teams = std::collections::BTreeSet::new();
            for p in &stored.universe.planets {
                if let Some(o) = p.owner {
                    alive_teams.insert(team_of(&stored.universe, o));
                }
            }
            let victory_state = if !full_branch && is_past_turn {
                if alive_teams.len() <= 1 {
                    VictoryState::Victory
                } else {
                    VictoryState::Playing
                }
            } else if stored.status == "finished" || alive_teams.len() <= 1 {
                VictoryState::Victory
            } else {
                VictoryState::Playing
            };

            let mut had_planet: BTreeMap<EmpireId, bool> = BTreeMap::new();
            let mut elim_year: BTreeMap<EmpireId, Option<u32>> = BTreeMap::new();
            for (node, stats_vec) in &series {
                for st in stats_vec {
                    if st.planets > 0 {
                        had_planet.insert(st.empire_id, true);
                        elim_year.insert(st.empire_id, None);
                    } else if *had_planet.get(&st.empire_id).unwrap_or(&false)
                        && elim_year.get(&st.empire_id).and_then(|x| *x).is_none()
                    {
                        elim_year.insert(st.empire_id, Some(node.year));
                    }
                }
            }

            let mut empires = Vec::new();
            for (&eid, emp) in &stored.universe.empires {
                let seat_opt = stored.seats.iter().find(|s| s.empire_id == eid);
                let is_human = seat_opt.is_some_and(|s| s.is_human);
                let disp_name = empire_display_name_for_spectator(emp, seat_opt, is_human);
                empires.push(ScoreEmpireInfo {
                    id: eid,
                    team_id: team_of(&stored.universe, eid),
                    name: disp_name,
                    is_human,
                    prt_label: Some(format!("{:?}", emp.race.prt)),
                    ai_difficulty: (!is_human).then(|| match emp.ai_cheese {
                        Some(AiCheeseStrategy::FrigateRush) => "Frigate Rush".to_string(),
                        Some(AiCheeseStrategy::EcoTurtle) => "Eco Turtle".to_string(),
                        Some(AiCheeseStrategy::PacketSpam) => "Packet Spam".to_string(),
                        Some(AiCheeseStrategy::MineWall) => "Mine Wall".to_string(),
                        None => format!("{:?}", emp.ai_difficulty),
                    }),
                    eliminated_year: elim_year.get(&eid).copied().flatten(),
                });
            }

            let mut points = Vec::with_capacity(series.len());
            let mut war_totals = CampaignWarTotals::default();
            let mut battle_candidates: Vec<TurningPointBattle> = Vec::new();

            for (node, stats_vec) in series {
                for site in &node.battles {
                    war_totals.total_battles += 1;
                    war_totals.enemy_ships_lost += site.enemy_ships_lost;
                    war_totals.enemy_kt_lost += site.enemy_kt_lost;
                    if site.enemy_starbase_lost {
                        war_totals.enemy_starbases_destroyed += 1;
                    }
                    let total_kt_lost = site.friendly_kt_lost.saturating_add(site.enemy_kt_lost);
                    battle_candidates.push(TurningPointBattle {
                        turn_id: node.id,
                        year: node.year,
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

                points.push(ScoreTurnPoint {
                    turn_id: node.id,
                    year: node.year,
                    empires: stats_vec,
                    battle_count: node.battle_count,
                    friendly_kt_lost: node.friendly_kt_lost,
                    enemy_kt_lost: node.enemy_kt_lost,
                    friendly_ships_lost: node.friendly_ships_lost,
                    enemy_ships_lost: node.enemy_ships_lost,
                });
            }

            battle_candidates.sort_by(|a, b| {
                let a_sb = a.enemy_starbase_lost || a.friendly_starbase_lost;
                let b_sb = b.enemy_starbase_lost || b.friendly_starbase_lost;
                let a_ships = a.initial_friendly_ships + a.initial_enemy_ships;
                let b_ships = b.initial_friendly_ships + b.initial_enemy_ships;
                b.total_kt_lost
                    .cmp(&a.total_kt_lost)
                    .then_with(|| b_sb.cmp(&a_sb))
                    .then_with(|| b_ships.cmp(&a_ships))
                    .then_with(|| b.year.cmp(&a.year))
            });
            let turning_point_battle = battle_candidates.first().cloned();
            let top_battles: Vec<TurningPointBattle> =
                battle_candidates.into_iter().take(5).collect();

            Ok(ScoreHistoryResponse {
                game_id,
                game_name: stored.name,
                branch_name,
                current_turn_id: stored.timeline.current_turn_id,
                branch_tip_year,
                is_past_turn,
                full_branch,
                human_empire_id: 0,
                victory_state,
                public_scores: stored.universe.public_scores,
                reveal_all_empires: true,
                spectator: true,
                empires,
                points,
                turning_point_battle,
                top_battles,
                war_totals,
            })
        })
        .await?;
    Ok(Json(resp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn game_stays_locked_until_abandoned_work_finishes() {
        let db = Arc::new(Db::open(":memory:").unwrap());
        let arena_db = Arc::new(crate::arena_db::ArenaDb::open_in_memory().unwrap());
        let arena = Arc::new(crate::arena_api::ArenaRunManager::new(arena_db));
        let state = AppState::new(db, arena);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();

        let request = tokio::spawn({
            let state = state.clone();
            async move {
                let guard = state.lock_game(7).await;
                state
                    .blocking(move |_| {
                        let _guard = guard;
                        let _ = started_tx.send(());
                        let _ = finish_rx.recv();
                        Ok(())
                    })
                    .await
            }
        });
        // This test runs on one thread, so reaching here proves the work is not blocking it.
        started_rx.await.unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());

        let wait = Duration::from_millis(50);
        assert!(tokio::time::timeout(wait, state.lock_game(7))
            .await
            .is_err());
        finish_tx.send(()).unwrap();
        let _guard = tokio::time::timeout(Duration::from_secs(5), state.lock_game(7))
            .await
            .expect("lock is released once the work finishes");
        drop(state.lock_game(8).await);
        drop(state.lock_game(9).await);
        assert!(state.game_locks.lock().unwrap().len() <= 2);
    }
}
