use arena_core::{
    anchor_rating_for_game, calibration_pair_specs, constant_time_eq, evaluate_tier_change,
    hex_encode, house_anchor_by_name, mirrored_pair_score, summarize_series_games,
    ArenaScorePoint, ArenaTurnBattleSummary, ArenaTurnRecord, BotCategory, ClaimJobResponse,
    FaultEvent, GameResultSummary, GauntletTier, Glicko2Rating, HumanTurnJobPayload,
    RunSeriesJobPayload, SeriesScoreSummary, SubmitGameResultRequest, SubmitValidationRequest,
    ValidateBotJobPayload, ValidationReport, WorkerEmpireMap, WorkerFailCode, WorkerGameSpec,
    WorkerLimits, WorkerSeatSpec, DEFAULT_MAX_ARENA_TURNS, HOUSE_ANCHORS,
    MAX_ARENA_BATTLE_SUMMARIES_PER_TURN, TURN_CHUNK_SIZE,
};
use rand::rngs::OsRng;
use rand::{Rng, RngCore};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

const MAX_REMOTE_BOTS_PER_USER: i64 = 20;
const MAX_WASM_LINEAGES_PER_USER: i64 = 2;
const MAX_WASM_UPLOADS_PER_24H: i64 = 10;
const MAX_WORKER_GAUNTLETS_PER_24H: i64 = 12;
const LEADERBOARD_LIMIT: i64 = 200;
const PROVISIONAL_RD_THRESHOLD: f64 = 90.0;
const LEASE_DURATION_SECS: u64 = 120;
const MAX_JOB_ATTEMPTS: u32 = 3;
const MAX_LEAGUE_PAIRINGS_PER_EVENT: usize = 8;
const MAX_PENDING_LEAGUE_PER_BOT: i64 = 2;
const MAX_AUTO_LEAGUE_SERIES_PER_BOT: i64 = 5;
const GLOBAL_QUEUE_CAP: i64 = 32;
const NO_REPEAT_WINDOW: i64 = 3;

type TargetBotMetaRow = (i64, String, Option<i64>, String, String, String, String);
type ExpiredJobRow = (i64, String, Option<i64>, Option<i64>, u32);
type ClaimableJobRow = (i64, String, Option<i64>, Option<i64>, String, u32);
type JobLeaseRow = (String, Option<String>, Option<i64>, Option<i64>, u32);

pub const PRIORITY_HUMAN_TURN: i64 = 500;
pub const PRIORITY_VALIDATE_BOT: i64 = 400;
pub const PRIORITY_CALIBRATION: i64 = 300;
pub const PRIORITY_GAUNTLET: i64 = 200;
pub const PRIORITY_LEAGUE_1V1: i64 = 100;
const MAX_ACTIVE_HUMAN_TURNS_PER_USER: i64 = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayableWasmBotRow {
    pub id: i64,
    pub name: String,
    pub version: i64,
    pub lineage_id: i64,
    pub owner_username: String,
    pub prt: String,
    pub category: String,
    pub current_tier: String,
    pub rating_1v1: f64,
    pub rd_1v1: f64,
    pub provisional: bool,
}

#[derive(Debug, Clone)]
pub enum ResolvedWasmBot {
    Exact {
        bot_id: i64,
        name: String,
        wasm_sha256: String,
    },
    UpgradedLineage {
        bot_id: i64,
        name: String,
        version: i64,
        wasm_sha256: String,
    },
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanTurnEnvelope {
    pub worker: HumanTurnJobPayload,
    pub viewer_user_id: i64,
    pub branch_name: Option<String>,
    #[serde(default)]
    pub notices: Vec<(String, String)>,
    #[serde(default)]
    pub fallback_empires: Vec<sim_core::state::EmpireId>,
}

pub struct ArenaDb {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaBotWasmMeta {
    pub sha256: String,
    pub size_bytes: u64,
    pub uploaded_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaLineageEntry {
    pub id: i64,
    pub version: i64,
    pub status: String,
    pub prt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaSeriesOpponent {
    pub bot_id: i64,
    pub bot_name: String,
    pub owner_username: String,
    pub prt: String,
    pub kind: String,
    pub rating_before: Option<f64>,
    pub rating_after: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaBotRow {
    pub id: i64,
    pub user_id: i64,
    pub owner_username: String,
    pub name: String,
    pub version: i64,
    pub lineage_id: Option<i64>,
    pub parent_bot_id: Option<i64>,
    pub kind: String,
    pub category: String,
    pub prt: String,
    pub current_tier: String,
    pub best_tier: String,
    pub status: String,
    pub reject_code: Option<String>,
    pub rating_1v1: f64,
    pub rd_1v1: f64,
    pub provisional: bool,
    pub series_played: i64,
    pub best_series_score: f64,
    pub best_margin: f64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub active_series: Option<ArenaSeriesSummaryRow>,
    #[serde(default)]
    pub latest_series: Option<ArenaSeriesSummaryRow>,
    #[serde(default)]
    pub can_upload_version: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm: Option<ArenaBotWasmMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<ValidationReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaSeriesSummaryRow {
    pub id: i64,
    pub bot_id: i64,
    pub user_id: i64,
    pub bot_name: String,
    pub owner_username: String,
    pub bot_prt: String,
    pub bot_category: String,
    pub tier: String,
    pub mode: String,
    pub runner: String,
    pub status: String,
    pub ranked: bool,
    pub games_total: usize,
    pub games_completed: usize,
    pub bot_wins: u32,
    pub bot_losses: u32,
    pub draws: u32,
    pub score_a: f64,
    pub mean_margin: f64,
    pub promoted_to: Option<String>,
    pub demoted_to: Option<String>,
    pub rating_before: Option<f64>,
    pub rating_after: Option<f64>,
    pub opponent: Option<ArenaSeriesOpponent>,
    pub max_turns: u32,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaGameRow {
    pub series_id: i64,
    pub game_index: usize,
    pub pair_index: usize,
    #[serde(skip_serializing)]
    pub seed: u64,
    pub bot_empire_id: u32,
    pub opp_prt: String,
    pub opp_label: String,
    pub map_size: String,
    pub num_planets: usize,
    pub opp_difficulty: Option<String>,
    pub opp_cheese: Option<String>,
    pub status: String,
    pub winner_empire: Option<u32>,
    pub bot_score: u64,
    pub opp_score: u64,
    pub final_year: u32,
    pub bot_planets: u32,
    pub opp_planets: u32,
    pub fault_count: u32,
    pub opp_fault_count: u32,
    pub forfeited: bool,
    pub fault_events: Vec<FaultEvent>,
    pub replay_unlocked: bool,
    pub has_turn_chunks: bool,
    pub has_score_curve: bool,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ArenaCheckpoint {
    pub series_id: i64,
    pub game_index: usize,
    pub year: u32,
    pub bot_state: Option<String>,
    pub universe_zst: Vec<u8>,
    pub pending_chunk_zst: Vec<u8>,
    pub score_curve_json: String,
    pub fault_count: u32,
    pub consecutive_faults: u32,
}

#[derive(Debug, Clone)]
pub struct ArenaChunkMeta {
    pub start_year: u32,
    pub end_year: u32,
    pub battle_years: Vec<u32>,
}

pub struct NewSeriesGameSeed {
    pub game_index: usize,
    pub pair_index: usize,
    pub seed: u64,
    pub bot_empire_id: u32,
    pub opp_prt: String,
    pub opp_label: String,
    pub map_size: String,
    pub num_planets: usize,
    pub opp_difficulty: Option<String>,
    pub opp_cheese: Option<String>,
}

pub struct NewSeriesSpec<'a> {
    pub bot_id: i64,
    pub user_id: i64,
    pub bot_name: &'a str,
    pub bot_prt: &'a str,
    pub bot_category: &'a str,
    pub tier: GauntletTier,
    pub ranked: bool,
    pub max_turns: u32,
    pub games: &'a [NewSeriesGameSeed],
}

pub struct FinalizedSeriesOutcome {
    pub summary: ArenaSeriesSummaryRow,
    pub promoted_to: Option<String>,
    pub demoted_to: Option<String>,
}

pub struct WasmUploadParams<'a> {
    pub user_id: i64,
    pub owner_username: &'a str,
    pub name: &'a str,
    pub category: BotCategory,
    pub prt_code: &'a str,
    pub wasm_sha256: &'a str,
    pub raw_size_bytes: u64,
    pub wasm_blob_zst: &'a [u8],
    pub idempotency_key: Option<&'a str>,
    pub max_wasm_storage_bytes: u64,
    pub max_daily_worker_jobs: i64,
}

pub struct BotDetailResult {
    pub bot: ArenaBotRow,
    pub recent_series: Vec<ArenaSeriesSummaryRow>,
    pub lineage: Vec<ArenaLineageEntry>,
}

#[derive(Debug, Clone)]
pub enum WorkerDbError {
    NotFound(String),
    Forbidden(String),
    LeaseLost(String),
    Conflict(String),
    BadRequest(String),
    Internal(String),
}

fn generate_lease_token() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

fn compute_pair_glicko_results(
    games: &[ArenaGameRow],
    treat_incomplete_as_forfeit: bool,
) -> (SeriesScoreSummary, Vec<(Glicko2Rating, f64)>) {
    let mut entries: Vec<GameResultSummary> = Vec::with_capacity(games.len());
    let mut pair_anchor: BTreeMap<usize, Glicko2Rating> = BTreeMap::new();
    for g in games {
        pair_anchor
            .entry(g.pair_index)
            .or_insert_with(|| anchor_rating_for_game(g.opp_difficulty.as_deref(), g.opp_cheese.as_deref()));
        if g.status == "completed" {
            entries.push(GameResultSummary {
                game_index: g.game_index,
                pair_index: g.pair_index,
                bot_empire_id: g.bot_empire_id,
                opp_prt: g.opp_prt.clone(),
                opp_label: g.opp_label.clone(),
                map_size: g.map_size.clone(),
                winner_empire: g.winner_empire,
                bot_score: g.bot_score,
                opp_score: g.opp_score,
                final_year: g.final_year,
                bot_planets: g.bot_planets,
                opp_planets: g.opp_planets,
                fault_count: g.fault_count,
                forfeited: g.forfeited,
            });
        } else if treat_incomplete_as_forfeit {
            let opp_eid = if g.bot_empire_id == 1 { 2 } else { 1 };
            entries.push(GameResultSummary {
                game_index: g.game_index,
                pair_index: g.pair_index,
                bot_empire_id: g.bot_empire_id,
                opp_prt: g.opp_prt.clone(),
                opp_label: g.opp_label.clone(),
                map_size: g.map_size.clone(),
                winner_empire: Some(opp_eid),
                bot_score: 0,
                opp_score: 1000,
                final_year: g.final_year,
                bot_planets: 0,
                opp_planets: 1,
                fault_count: g.fault_count,
                forfeited: true,
            });
        }
    }
    let agg = summarize_series_games(&entries);

    let outcome_score = |g: &GameResultSummary| -> f64 {
        match g.winner_empire {
            Some(w) if w == g.bot_empire_id => 1.0,
            Some(_) => 0.0,
            None => 0.5,
        }
    };

    let mut by_pair: BTreeMap<usize, Vec<&GameResultSummary>> = BTreeMap::new();
    for entry in &entries {
        by_pair.entry(entry.pair_index).or_default().push(entry);
    }
    let mut glicko_results = Vec::with_capacity(by_pair.len());
    for (pair_idx, pair) in by_pair {
        let anchor = pair_anchor
            .get(&pair_idx)
            .copied()
            .unwrap_or_else(|| anchor_rating_for_game(Some("Standard"), None));
        let score = if pair.len() >= 2 {
            mirrored_pair_score(pair[0], pair[1])
        } else {
            outcome_score(pair[0])
        };
        glicko_results.push((anchor, score));
    }
    (agg, glicko_results)
}

fn compute_league_pair_scores(games: &[ArenaGameRow]) -> Vec<f64> {
    let mut by_pair: BTreeMap<usize, Vec<GameResultSummary>> = BTreeMap::new();
    for g in games {
        if g.status != "completed" {
            continue;
        }
        by_pair.entry(g.pair_index).or_default().push(GameResultSummary {
            game_index: g.game_index,
            pair_index: g.pair_index,
            bot_empire_id: g.bot_empire_id,
            opp_prt: g.opp_prt.clone(),
            opp_label: g.opp_label.clone(),
            map_size: g.map_size.clone(),
            winner_empire: g.winner_empire,
            bot_score: g.bot_score,
            opp_score: g.opp_score,
            final_year: g.final_year,
            bot_planets: g.bot_planets,
            opp_planets: g.opp_planets,
            fault_count: g.fault_count,
            forfeited: g.forfeited,
        });
    }
    let mut out = Vec::with_capacity(by_pair.len());
    for pair in by_pair.values() {
        if pair.len() >= 2 {
            out.push(mirrored_pair_score(&pair[0], &pair[1]));
        } else if let Some(only) = pair.first() {
            let s = match only.winner_empire {
                Some(w) if w == only.bot_empire_id => 1.0,
                Some(_) => 0.0,
                None => 0.5,
            };
            out.push(s);
        }
    }
    out
}

impl ArenaDb {
    pub fn open(path: &str) -> Result<Self, String> {
        let conn = if path == ":memory:" {
            Connection::open_in_memory().map_err(|e| format!("Open arena sqlite: {}", e))?
        } else {
            if let Some(parent) = std::path::Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            let c = Connection::open(path)
                .map_err(|e| format!("Open arena sqlite {}: {}", path, e))?;
            c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
                .map_err(|e| format!("Enable WAL on arena db: {}", e))?;
            c
        };
        Self::init_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        Self::open(":memory:")
    }

    fn init_conn(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS arena_bots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER NOT NULL,
                owner_username TEXT NOT NULL,
                name TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                lineage_id INTEGER,
                parent_bot_id INTEGER,
                kind TEXT NOT NULL,
                category TEXT NOT NULL,
                prt TEXT NOT NULL,
                current_tier TEXT NOT NULL DEFAULT 'silver',
                best_tier TEXT NOT NULL DEFAULT 'silver',
                status TEXT NOT NULL DEFAULT 'active',
                reject_code TEXT,
                validation_json TEXT,
                rating_1v1 REAL NOT NULL DEFAULT 1500.0,
                rd_1v1 REAL NOT NULL DEFAULT 350.0,
                vol_1v1 REAL NOT NULL DEFAULT 0.06,
                series_played INTEGER NOT NULL DEFAULT 0,
                best_series_score REAL NOT NULL DEFAULT 0.0,
                best_margin REAL NOT NULL DEFAULT 0.0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS arena_bot_artifacts (
                bot_id INTEGER PRIMARY KEY REFERENCES arena_bots(id) ON DELETE CASCADE,
                wasm_sha256 TEXT NOT NULL,
                raw_size_bytes INTEGER NOT NULL,
                wasm_blob_zst BLOB,
                uploaded_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS arena_upload_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id INTEGER NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS arena_idempotency_keys (
                user_id INTEGER NOT NULL,
                scope TEXT NOT NULL,
                key TEXT NOT NULL,
                bot_id INTEGER NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY (user_id, scope, key)
            );

            CREATE TABLE IF NOT EXISTS arena_series (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                bot_id INTEGER NOT NULL REFERENCES arena_bots(id),
                user_id INTEGER NOT NULL,
                bot_name TEXT NOT NULL,
                bot_prt TEXT NOT NULL,
                bot_category TEXT NOT NULL,
                tier TEXT NOT NULL,
                mode TEXT NOT NULL,
                runner TEXT NOT NULL DEFAULT 'remote',
                status TEXT NOT NULL,
                ranked INTEGER NOT NULL DEFAULT 1,
                games_total INTEGER NOT NULL,
                games_completed INTEGER NOT NULL DEFAULT 0,
                bot_wins INTEGER NOT NULL DEFAULT 0,
                bot_losses INTEGER NOT NULL DEFAULT 0,
                draws INTEGER NOT NULL DEFAULT 0,
                score_a REAL NOT NULL DEFAULT 0.0,
                mean_margin REAL NOT NULL DEFAULT 0.0,
                promoted_to TEXT,
                demoted_to TEXT,
                rating_before REAL,
                rating_after REAL,
                opp_bot_id INTEGER,
                opp_bot_name TEXT,
                opp_bot_owner_username TEXT,
                opp_bot_prt TEXT,
                opp_bot_kind TEXT,
                opp_rating_before REAL,
                opp_rating_after REAL,
                max_turns INTEGER NOT NULL DEFAULT 500,
                started_at TEXT NOT NULL DEFAULT (datetime('now')),
                completed_at TEXT,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS arena_series_games (
                series_id INTEGER NOT NULL REFERENCES arena_series(id) ON DELETE CASCADE,
                game_index INTEGER NOT NULL,
                pair_index INTEGER NOT NULL,
                seed INTEGER NOT NULL,
                bot_empire_id INTEGER NOT NULL,
                opp_prt TEXT NOT NULL,
                opp_label TEXT NOT NULL,
                map_size TEXT NOT NULL,
                num_planets INTEGER NOT NULL,
                opp_difficulty TEXT,
                opp_cheese TEXT,
                status TEXT NOT NULL,
                winner_empire INTEGER,
                bot_score INTEGER NOT NULL DEFAULT 0,
                opp_score INTEGER NOT NULL DEFAULT 0,
                final_year INTEGER NOT NULL DEFAULT 2400,
                bot_planets INTEGER NOT NULL DEFAULT 0,
                opp_planets INTEGER NOT NULL DEFAULT 0,
                fault_count INTEGER NOT NULL DEFAULT 0,
                opp_fault_count INTEGER NOT NULL DEFAULT 0,
                forfeited INTEGER NOT NULL DEFAULT 0,
                fault_events_json TEXT NOT NULL DEFAULT '[]',
                score_curve_json TEXT NOT NULL DEFAULT '[]',
                summary_json TEXT NOT NULL DEFAULT '{}',
                completed_at TEXT,
                PRIMARY KEY (series_id, game_index)
            );

            CREATE TABLE IF NOT EXISTS arena_turn_chunks (
                series_id INTEGER NOT NULL REFERENCES arena_series(id) ON DELETE CASCADE,
                game_index INTEGER NOT NULL,
                chunk_index INTEGER NOT NULL,
                start_year INTEGER NOT NULL,
                end_year INTEGER NOT NULL,
                turn_count INTEGER NOT NULL,
                has_battles INTEGER NOT NULL DEFAULT 0,
                battle_years_json TEXT NOT NULL DEFAULT '[]',
                byte_len INTEGER NOT NULL,
                data_zst BLOB NOT NULL,
                PRIMARY KEY (series_id, game_index, chunk_index)
            );

            CREATE TABLE IF NOT EXISTS arena_active_checkpoints (
                series_id INTEGER PRIMARY KEY REFERENCES arena_series(id) ON DELETE CASCADE,
                game_index INTEGER NOT NULL,
                year INTEGER NOT NULL DEFAULT 2400,
                bot_state TEXT,
                universe_zst BLOB NOT NULL,
                pending_chunk_zst BLOB NOT NULL,
                score_curve_json TEXT NOT NULL,
                fault_count INTEGER NOT NULL DEFAULT 0,
                consecutive_faults INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS arena_jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                priority INTEGER NOT NULL,
                status TEXT NOT NULL,
                series_id INTEGER REFERENCES arena_series(id) ON DELETE CASCADE,
                bot_id INTEGER REFERENCES arena_bots(id) ON DELETE CASCADE,
                payload_json TEXT NOT NULL,
                attempt INTEGER NOT NULL DEFAULT 0,
                lease_token TEXT,
                claimed_by TEXT,
                lease_expires_at TEXT,
                fail_code TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS arena_game_battle_summaries (
                series_id INTEGER NOT NULL,
                game_index INTEGER NOT NULL,
                battles_json TEXT NOT NULL,
                PRIMARY KEY (series_id, game_index),
                FOREIGN KEY (series_id, game_index) REFERENCES arena_series_games(series_id, game_index) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_arena_bots_lineage ON arena_bots(lineage_id, version DESC);
            CREATE INDEX IF NOT EXISTS idx_arena_series_bot ON arena_series(bot_id, id DESC);
            CREATE INDEX IF NOT EXISTS idx_arena_series_opp_bot ON arena_series(opp_bot_id, id DESC);
            CREATE INDEX IF NOT EXISTS idx_arena_series_user_status ON arena_series(user_id, status);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_arena_series_one_active_remote
                ON arena_series(user_id) WHERE runner = 'remote' AND status = 'in_progress';
            CREATE UNIQUE INDEX IF NOT EXISTS idx_arena_series_one_active_worker_gauntlet
                ON arena_series(user_id) WHERE runner = 'worker' AND mode LIKE 'gauntlet_%' AND status IN ('queued', 'in_progress');
            CREATE INDEX IF NOT EXISTS idx_arena_chunks_series ON arena_turn_chunks(series_id);
            CREATE INDEX IF NOT EXISTS idx_arena_uploads_user_time ON arena_upload_events(user_id, created_at);
            CREATE INDEX IF NOT EXISTS idx_arena_jobs_queue ON arena_jobs(status, priority DESC, id ASC);
            CREATE INDEX IF NOT EXISTS idx_arena_jobs_lease ON arena_jobs(status, lease_expires_at);
            CREATE INDEX IF NOT EXISTS idx_arena_jobs_series ON arena_jobs(series_id);
            CREATE INDEX IF NOT EXISTS idx_arena_jobs_bot ON arena_jobs(bot_id);
            CREATE INDEX IF NOT EXISTS idx_arena_jobs_created ON arena_jobs(created_at);
            ",
        )
        .map_err(|e| format!("Init arena schema: {}", e))?;

        let db = Self {
            conn: Mutex::new(conn),
        };
        db.seed_house_anchors()?;
        Ok(db)
    }

    fn seed_house_anchors(&self) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        for anchor in &HOUSE_ANCHORS {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM arena_bots WHERE user_id = 0 AND kind = 'house_native' AND name = ?1",
                    params![anchor.name],
                    |r| r.get(0),
                )
                .map_err(|e| format!("Check house anchor: {}", e))?;
            if exists == 0 {
                conn.execute(
                    "INSERT INTO arena_bots (user_id, owner_username, name, version, kind, category, prt, current_tier, best_tier, status, rating_1v1, rd_1v1)
                     VALUES (0, 'Gaseous Orbs', ?1, 1, 'house_native', 'algorithmic', ?2, ?3, ?3, 'active', ?4, 30.0)",
                    params![anchor.name, anchor.prt, anchor.tier, anchor.rating],
                )
                .map_err(|e| format!("Seed house anchor {}: {}", anchor.name, e))?;
            }
        }
        Ok(())
    }

    const BOT_SELECT: &'static str =
        "SELECT id, user_id, owner_username, name, version, lineage_id, parent_bot_id, kind, category, prt, current_tier, best_tier, status, reject_code, rating_1v1, rd_1v1, series_played, best_series_score, best_margin, created_at, updated_at, validation_json FROM arena_bots";

    const SERIES_SELECT: &'static str =
        "SELECT s.id, s.bot_id, s.user_id, s.bot_name, b.owner_username, s.bot_prt, s.bot_category, s.tier, s.mode, s.runner, s.ranked, s.status, s.games_total, s.games_completed, s.bot_wins, s.bot_losses, s.draws, s.score_a, s.mean_margin, s.promoted_to, s.demoted_to, s.rating_before, s.rating_after, s.opp_bot_id, s.opp_bot_name, s.opp_bot_owner_username, s.opp_bot_prt, s.opp_bot_kind, s.opp_rating_before, s.opp_rating_after, s.max_turns, s.started_at, s.completed_at, s.updated_at
         FROM arena_series s
         JOIN arena_bots b ON b.id = s.bot_id";

    fn map_bot_row(r: &rusqlite::Row<'_>, include_private: bool) -> rusqlite::Result<ArenaBotRow> {
        let rd_1v1: f64 = r.get(15)?;
        let validation_json: Option<String> = r.get(21)?;
        let validation = if include_private {
            validation_json.and_then(|s| serde_json::from_str::<ValidationReport>(&s).ok())
        } else {
            None
        };
        Ok(ArenaBotRow {
            id: r.get(0)?,
            user_id: r.get(1)?,
            owner_username: r.get(2)?,
            name: r.get(3)?,
            version: r.get(4)?,
            lineage_id: r.get(5)?,
            parent_bot_id: r.get(6)?,
            kind: r.get(7)?,
            category: r.get(8)?,
            prt: r.get(9)?,
            current_tier: r.get(10)?,
            best_tier: r.get(11)?,
            status: r.get(12)?,
            reject_code: r.get(13)?,
            rating_1v1: r.get(14)?,
            rd_1v1,
            provisional: rd_1v1 >= PROVISIONAL_RD_THRESHOLD,
            series_played: r.get(16)?,
            best_series_score: r.get(17)?,
            best_margin: r.get(18)?,
            created_at: r.get(19)?,
            updated_at: r.get(20)?,
            active_series: None,
            latest_series: None,
            can_upload_version: false,
            wasm: None,
            validation,
        })
    }

    fn map_series_summary_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ArenaSeriesSummaryRow> {
        let ranked_i: i64 = r.get(10)?;
        let opp_bot_id: Option<i64> = r.get(23)?;
        let opponent = opp_bot_id.map(|id| ArenaSeriesOpponent {
            bot_id: id,
            bot_name: r.get::<_, Option<String>>(24).unwrap_or(None).unwrap_or_default(),
            owner_username: r.get::<_, Option<String>>(25).unwrap_or(None).unwrap_or_default(),
            prt: r.get::<_, Option<String>>(26).unwrap_or(None).unwrap_or_default(),
            kind: r.get::<_, Option<String>>(27).unwrap_or(None).unwrap_or_default(),
            rating_before: r.get(28).unwrap_or(None),
            rating_after: r.get(29).unwrap_or(None),
        });
        Ok(ArenaSeriesSummaryRow {
            id: r.get(0)?,
            bot_id: r.get(1)?,
            user_id: r.get(2)?,
            bot_name: r.get(3)?,
            owner_username: r.get(4)?,
            bot_prt: r.get(5)?,
            bot_category: r.get(6)?,
            tier: r.get(7)?,
            mode: r.get(8)?,
            runner: r.get(9)?,
            ranked: ranked_i != 0,
            status: r.get(11)?,
            games_total: r.get::<_, i64>(12)?.max(0) as usize,
            games_completed: r.get::<_, i64>(13)?.max(0) as usize,
            bot_wins: r.get::<_, i64>(14)?.max(0) as u32,
            bot_losses: r.get::<_, i64>(15)?.max(0) as u32,
            draws: r.get::<_, i64>(16)?.max(0) as u32,
            score_a: r.get(17)?,
            mean_margin: r.get(18)?,
            promoted_to: r.get(19)?,
            demoted_to: r.get(20)?,
            rating_before: r.get(21)?,
            rating_after: r.get(22)?,
            opponent,
            max_turns: r.get::<_, i64>(30)?.max(1) as u32,
            started_at: r.get(31)?,
            completed_at: r.get(32)?,
            updated_at: r.get(33)?,
        })
    }

    fn attach_wasm_meta(conn: &Connection, bot: &mut ArenaBotRow) -> Result<(), String> {
        if bot.kind != "wasm_v1" {
            return Ok(());
        }
        bot.wasm = conn
            .query_row(
                "SELECT wasm_sha256, raw_size_bytes, uploaded_at FROM arena_bot_artifacts WHERE bot_id = ?1",
                params![bot.id],
                |r| {
                    Ok(ArenaBotWasmMeta {
                        sha256: r.get(0)?,
                        size_bytes: r.get::<_, i64>(1)?.max(0) as u64,
                        uploaded_at: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Load wasm metadata: {}", e))?;
        Ok(())
    }

    fn attach_series_to_bots(conn: &Connection, bots: &mut [ArenaBotRow]) -> Result<(), String> {
        let sql_active = format!(
            "{} WHERE (s.bot_id = ?1 OR s.opp_bot_id = ?1) AND s.status = 'in_progress' ORDER BY s.id DESC LIMIT 1",
            Self::SERIES_SELECT
        );
        let sql_latest = format!(
            "{} WHERE (s.bot_id = ?1 OR s.opp_bot_id = ?1) ORDER BY CASE WHEN s.games_completed > 0 THEN 0 ELSE 1 END, s.id DESC LIMIT 1",
            Self::SERIES_SELECT
        );
        for bot in bots.iter_mut() {
            bot.active_series = conn
                .query_row(&sql_active, params![bot.id], Self::map_series_summary_row)
                .optional()
                .map_err(|e| format!("Load active series: {}", e))?;
            bot.latest_series = conn
                .query_row(&sql_latest, params![bot.id], Self::map_series_summary_row)
                .optional()
                .map_err(|e| format!("Load latest series: {}", e))?;
        }
        Ok(())
    }

    fn load_bot_conn(
        conn: &Connection,
        bot_id: i64,
        include_private: bool,
    ) -> Result<Option<ArenaBotRow>, String> {
        let sql = format!("{} WHERE id = ?1", Self::BOT_SELECT);
        let mut bot = conn
            .query_row(&sql, params![bot_id], |r| Self::map_bot_row(r, include_private))
            .optional()
            .map_err(|e| format!("Get bot: {}", e))?;
        if let Some(ref mut b) = bot {
            if include_private {
                Self::attach_wasm_meta(conn, b)?;
            }
        }
        Ok(bot)
    }

    pub fn upsert_bot(
        &self,
        bot_id: Option<i64>,
        user_id: i64,
        owner_username: &str,
        name: &str,
        category: Option<BotCategory>,
        prt_opt: Option<&str>,
    ) -> Result<ArenaBotRow, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = bot_id {
            let existing: Option<(i64, String, String, String, String)> = conn
                .query_row(
                    "SELECT user_id, kind, prt, status, category FROM arena_bots WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(|e| format!("Lookup bot: {}", e))?;
            match existing {
                None => return Err("NOT_FOUND".to_string()),
                Some((uid, _, _, _, _)) if uid != user_id => return Err("FORBIDDEN".to_string()),
                Some((_, kind, _, _, _)) if kind == "house_native" => {
                    return Err("FORBIDDEN".to_string())
                }
                Some((_, _, _, status, _)) if status == "retired" || status == "rejected" => {
                    return Err("BOT_NOT_EDITABLE".to_string())
                }
                Some((_, kind, existing_prt, _, existing_cat)) if kind == "wasm_v1" => {
                    if let Some(req_prt) = prt_opt {
                        if req_prt != existing_prt {
                            return Err("PRT_IMMUTABLE_FOR_WASM".to_string());
                        }
                    }
                    let next_cat = category.map(|c| c.as_str()).unwrap_or(&existing_cat);
                    conn.execute(
                        "UPDATE arena_bots
                         SET owner_username = ?1, name = ?2, category = ?3, updated_at = datetime('now')
                         WHERE id = ?4",
                        params![owner_username, name, next_cat, id],
                    )
                    .map_err(|e| format!("Update wasm bot metadata: {}", e))?;
                    return Self::load_bot_conn(&conn, id, true)?
                        .ok_or_else(|| "NOT_FOUND".to_string());
                }
                Some((_, _, existing_prt, _, existing_cat)) => {
                    let target_prt = prt_opt.unwrap_or(&existing_prt);
                    let next_cat = category.map(|c| c.as_str()).unwrap_or(&existing_cat);
                    if existing_prt != target_prt {
                        let has_active: bool = conn
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM arena_series WHERE bot_id = ?1 AND status = 'in_progress')",
                                params![id],
                                |r| r.get(0),
                            )
                            .map_err(|e| format!("Check active series for PRT lock: {}", e))?;
                        if has_active {
                            return Err("PRT_LOCKED".to_string());
                        }
                    }
                    conn.execute(
                        "UPDATE arena_bots
                         SET owner_username = ?1, name = ?2, category = ?3, prt = ?4, version = version + 1, updated_at = datetime('now')
                         WHERE id = ?5",
                        params![owner_username, name, next_cat, target_prt, id],
                    )
                    .map_err(|e| format!("Update bot: {}", e))?;
                    return Self::load_bot_conn(&conn, id, true)?
                        .ok_or_else(|| "NOT_FOUND".to_string());
                }
            }
        }
        let prt_code = prt_opt.ok_or_else(|| "PRT_REQUIRED".to_string())?;
        let cat = category.unwrap_or(BotCategory::Algorithmic);
        let existing_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM arena_bots WHERE user_id = ?1 AND kind = 'remote_api' AND status != 'retired'",
                params![user_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count user bots: {}", e))?;
        if existing_count >= MAX_REMOTE_BOTS_PER_USER {
            return Err("BOT_LIMIT_REACHED".to_string());
        }
        conn.execute(
            "INSERT INTO arena_bots (user_id, owner_username, name, version, kind, category, prt, current_tier, best_tier, status)
             VALUES (?1, ?2, ?3, 1, 'remote_api', ?4, ?5, 'silver', 'silver', 'active')",
            params![user_id, owner_username, name, cat.as_str(), prt_code],
        )
        .map_err(|e| format!("Create bot: {}", e))?;
        let new_id = conn.last_insert_rowid();
        Self::load_bot_conn(&conn, new_id, true)?.ok_or_else(|| "NOT_FOUND".to_string())
    }

    pub fn upsert_remote_bot(
        &self,
        bot_id: Option<i64>,
        user_id: i64,
        owner_username: &str,
        name: &str,
        category: BotCategory,
        prt_code: &str,
    ) -> Result<ArenaBotRow, String> {
        self.upsert_bot(bot_id, user_id, owner_username, name, Some(category), Some(prt_code))
    }

    fn check_upload_quotas_tx(
        tx: &Connection,
        user_id: i64,
        blob_len: usize,
        max_wasm_storage_bytes: u64,
        max_daily_worker_jobs: i64,
    ) -> Result<(), String> {
        let recent_uploads: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_upload_events WHERE user_id = ?1 AND created_at >= datetime('now', '-24 hours')",
                params![user_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count recent uploads: {}", e))?;
        if recent_uploads >= MAX_WASM_UPLOADS_PER_24H {
            return Err("UPLOAD_LIMIT".to_string());
        }
        let stored_bytes: i64 = tx
            .query_row(
                "SELECT COALESCE(SUM(LENGTH(wasm_blob_zst)), 0) FROM arena_bot_artifacts WHERE wasm_blob_zst IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Sum wasm bytes: {}", e))?;
        if (stored_bytes.max(0) as u64).saturating_add(blob_len as u64) > max_wasm_storage_bytes {
            return Err("STORAGE_LIMIT".to_string());
        }
        let daily_jobs: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_jobs WHERE created_at >= datetime('now', '-24 hours')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count daily worker jobs: {}", e))?;
        if daily_jobs >= max_daily_worker_jobs {
            return Err("DAILY_GAUNTLET_LIMIT".to_string());
        }
        Ok(())
    }

    fn lookup_idempotency_tx(
        tx: &Connection,
        user_id: i64,
        scope: &str,
        key: &str,
    ) -> Result<Option<i64>, String> {
        tx.execute(
            "DELETE FROM arena_idempotency_keys WHERE created_at < datetime('now', '-10 minutes')",
            [],
        )
        .map_err(|e| format!("Prune idempotency keys: {}", e))?;
        tx.query_row(
            "SELECT bot_id FROM arena_idempotency_keys WHERE user_id = ?1 AND scope = ?2 AND key = ?3",
            params![user_id, scope, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Lookup idempotency key: {}", e))
    }

    fn count_active_wasm_lineages_tx(tx: &Connection, user_id: i64) -> Result<i64, String> {
        tx.query_row(
            "SELECT COUNT(DISTINCT lineage_id) FROM arena_bots
             WHERE user_id = ?1 AND kind = 'wasm_v1' AND status IN ('active', 'pending_validation')",
            params![user_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Count wasm lineages: {}", e))
    }

    fn enqueue_validate_job_tx(
        tx: &Connection,
        bot_id: i64,
        prt_code: &str,
        wasm_sha256: &str,
        raw_size_bytes: u64,
    ) -> Result<i64, String> {
        let smoke_seed: u64 = OsRng.gen();
        let payload = ValidateBotJobPayload {
            bot_id,
            prt: prt_code.to_string(),
            wasm_sha256: wasm_sha256.to_string(),
            wasm_size_bytes: raw_size_bytes,
            smoke_turns: 4,
            smoke_seed,
        };
        let payload_json = serde_json::to_string(&payload)
            .map_err(|e| format!("Serialize validate payload: {}", e))?;
        tx.execute(
            "INSERT INTO arena_jobs (kind, priority, status, bot_id, payload_json)
             VALUES ('validate_bot', ?1, 'pending', ?2, ?3)",
            params![PRIORITY_VALIDATE_BOT, bot_id, payload_json],
        )
        .map_err(|e| format!("Insert validate_bot job: {}", e))?;
        Ok(tx.last_insert_rowid())
    }

    pub fn create_wasm_bot(&self, p: &WasmUploadParams<'_>) -> Result<ArenaBotRow, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        if let Some(key) = p.idempotency_key {
            if let Some(existing_id) =
                Self::lookup_idempotency_tx(&tx, p.user_id, "create_wasm", key)?
            {
                let bot = Self::load_bot_conn(&tx, existing_id, true)?
                    .ok_or_else(|| "NOT_FOUND".to_string())?;
                tx.commit().map_err(|e| format!("Commit tx: {}", e))?;
                return Ok(bot);
            }
        }
        Self::check_upload_quotas_tx(
            &tx,
            p.user_id,
            p.wasm_blob_zst.len(),
            p.max_wasm_storage_bytes,
            p.max_daily_worker_jobs,
        )?;
        if Self::count_active_wasm_lineages_tx(&tx, p.user_id)? >= MAX_WASM_LINEAGES_PER_USER {
            return Err("WASM_BOT_LIMIT".to_string());
        }
        tx.execute(
            "INSERT INTO arena_bots (user_id, owner_username, name, version, kind, category, prt, current_tier, best_tier, status)
             VALUES (?1, ?2, ?3, 1, 'wasm_v1', ?4, ?5, 'silver', 'silver', 'pending_validation')",
            params![p.user_id, p.owner_username, p.name, p.category.as_str(), p.prt_code],
        )
        .map_err(|e| format!("Insert wasm bot: {}", e))?;
        let bot_id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE arena_bots SET lineage_id = ?1 WHERE id = ?1",
            params![bot_id],
        )
        .map_err(|e| format!("Set lineage_id: {}", e))?;
        tx.execute(
            "INSERT INTO arena_bot_artifacts (bot_id, wasm_sha256, raw_size_bytes, wasm_blob_zst)
             VALUES (?1, ?2, ?3, ?4)",
            params![bot_id, p.wasm_sha256, p.raw_size_bytes as i64, p.wasm_blob_zst],
        )
        .map_err(|e| format!("Insert wasm artifact: {}", e))?;
        tx.execute(
            "INSERT INTO arena_upload_events (user_id) VALUES (?1)",
            params![p.user_id],
        )
        .map_err(|e| format!("Insert upload event: {}", e))?;
        if let Some(key) = p.idempotency_key {
            tx.execute(
                "INSERT INTO arena_idempotency_keys (user_id, scope, key, bot_id) VALUES (?1, 'create_wasm', ?2, ?3)",
                params![p.user_id, key, bot_id],
            )
            .map_err(|e| format!("Insert idempotency key: {}", e))?;
        }
        Self::enqueue_validate_job_tx(&tx, bot_id, p.prt_code, p.wasm_sha256, p.raw_size_bytes)?;
        let bot = Self::load_bot_conn(&tx, bot_id, true)?.ok_or_else(|| "NOT_FOUND".to_string())?;
        tx.commit().map_err(|e| format!("Commit create_wasm_bot: {}", e))?;
        Ok(bot)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_wasm_bot_version(
        &self,
        target_bot_id: i64,
        user_id: i64,
        owner_username: &str,
        prt_override: Option<&str>,
        wasm_sha256: &str,
        raw_size_bytes: u64,
        wasm_blob_zst: &[u8],
        idempotency_key: Option<&str>,
        max_wasm_storage_bytes: u64,
        max_daily_worker_jobs: i64,
    ) -> Result<ArenaBotRow, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let scope = format!("version_{}", target_bot_id);
        if let Some(key) = idempotency_key {
            if let Some(existing_id) = Self::lookup_idempotency_tx(&tx, user_id, &scope, key)? {
                let bot = Self::load_bot_conn(&tx, existing_id, true)?
                    .ok_or_else(|| "NOT_FOUND".to_string())?;
                tx.commit().map_err(|e| format!("Commit tx: {}", e))?;
                return Ok(bot);
            }
        }
        let target: Option<TargetBotMetaRow> = tx
            .query_row(
                "SELECT user_id, kind, lineage_id, name, category, prt, status FROM arena_bots WHERE id = ?1",
                params![target_bot_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Lookup target bot: {}", e))?;
        let (lineage_id, bot_name, bot_cat, target_prt, target_status) = match target {
            None => return Err("NOT_FOUND".to_string()),
            Some((uid, _, _, _, _, _, _)) if uid != user_id => return Err("FORBIDDEN".to_string()),
            Some((_, kind, _, _, _, _, _)) if kind != "wasm_v1" => {
                return Err("FORBIDDEN".to_string())
            }
            Some((_, _, lin, name, cat, prt, status)) => {
                (lin.unwrap_or(target_bot_id), name, cat, prt, status)
            }
        };

        let pending_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM arena_bots WHERE lineage_id = ?1 AND status = 'pending_validation')",
                params![lineage_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("Check pending validation: {}", e))?;
        if pending_exists {
            return Err("VALIDATION_IN_PROGRESS".to_string());
        }

        let active_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM arena_bots WHERE lineage_id = ?1 AND status = 'active' LIMIT 1",
                params![lineage_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Lookup active in lineage: {}", e))?;

        let (max_ver, latest_id): (i64, i64) = tx
            .query_row(
                "SELECT version, id FROM arena_bots WHERE lineage_id = ?1 ORDER BY version DESC, id DESC LIMIT 1",
                params![lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| format!("Lookup latest version: {}", e))?;

        if let Some(aid) = active_id {
            if target_bot_id != aid {
                return Err("NOT_LATEST_VERSION".to_string());
            }
        } else {
            if target_bot_id != latest_id && target_status != "active" {
                return Err("NOT_LATEST_VERSION".to_string());
            }
            // Resurrecting a non-active lineage must satisfy the 2-lineage cap.
            if Self::count_active_wasm_lineages_tx(&tx, user_id)? >= MAX_WASM_LINEAGES_PER_USER {
                return Err("WASM_BOT_LIMIT".to_string());
            }
        }

        Self::check_upload_quotas_tx(
            &tx,
            user_id,
            wasm_blob_zst.len(),
            max_wasm_storage_bytes,
            max_daily_worker_jobs,
        )?;

        let chosen_prt = prt_override.unwrap_or(&target_prt);
        let next_version = max_ver + 1;
        tx.execute(
            "INSERT INTO arena_bots (user_id, owner_username, name, version, lineage_id, parent_bot_id, kind, category, prt, current_tier, best_tier, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'wasm_v1', ?7, ?8, 'silver', 'silver', 'pending_validation')",
            params![
                user_id,
                owner_username,
                bot_name,
                next_version,
                lineage_id,
                target_bot_id,
                bot_cat,
                chosen_prt
            ],
        )
        .map_err(|e| format!("Insert new wasm version: {}", e))?;
        let new_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO arena_bot_artifacts (bot_id, wasm_sha256, raw_size_bytes, wasm_blob_zst)
             VALUES (?1, ?2, ?3, ?4)",
            params![new_id, wasm_sha256, raw_size_bytes as i64, wasm_blob_zst],
        )
        .map_err(|e| format!("Insert new wasm artifact: {}", e))?;
        tx.execute(
            "INSERT INTO arena_upload_events (user_id) VALUES (?1)",
            params![user_id],
        )
        .map_err(|e| format!("Insert upload event: {}", e))?;
        if let Some(key) = idempotency_key {
            tx.execute(
                "INSERT INTO arena_idempotency_keys (user_id, scope, key, bot_id) VALUES (?1, ?2, ?3, ?4)",
                params![user_id, scope, key, new_id],
            )
            .map_err(|e| format!("Insert idempotency key: {}", e))?;
        }
        Self::enqueue_validate_job_tx(&tx, new_id, chosen_prt, wasm_sha256, raw_size_bytes)?;
        let bot = Self::load_bot_conn(&tx, new_id, true)?.ok_or_else(|| "NOT_FOUND".to_string())?;
        tx.commit().map_err(|e| format!("Commit create_wasm_bot_version: {}", e))?;
        Ok(bot)
    }

    fn cancel_queued_series_for_bot_tx(tx: &Connection, bot_id: i64) -> Result<(), String> {
        let mut stmt = tx
            .prepare(
                "SELECT id FROM arena_series WHERE status = 'queued' AND (bot_id = ?1 OR opp_bot_id = ?1)",
            )
            .map_err(|e| format!("Prepare queued series cancel: {}", e))?;
        let ids: Vec<i64> = stmt
            .query_map(params![bot_id], |r| r.get(0))
            .map_err(|e| format!("Query queued series cancel: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read queued series id: {}", e))?;
        drop(stmt);
        for sid in ids {
            tx.execute(
                "UPDATE arena_series SET status = 'cancelled', completed_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1",
                params![sid],
            )
            .map_err(|e| format!("Cancel queued series: {}", e))?;
            tx.execute(
                "UPDATE arena_series_games SET status = 'cancelled' WHERE series_id = ?1 AND status = 'pending'",
                params![sid],
            )
            .map_err(|e| format!("Cancel pending series games: {}", e))?;
            tx.execute(
                "UPDATE arena_jobs SET status = 'cancelled', updated_at = datetime('now') WHERE series_id = ?1 AND status = 'pending'",
                params![sid],
            )
            .map_err(|e| format!("Cancel pending job: {}", e))?;
        }
        Ok(())
    }

    fn purge_retired_blob_if_idle_tx(tx: &Connection, bot_id: i64) -> Result<(), String> {
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Check bot status for purge: {}", e))?;
        if status.as_deref() != Some("retired") {
            return Ok(());
        }
        let busy: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM arena_series WHERE (bot_id = ?1 OR opp_bot_id = ?1) AND status IN ('queued', 'in_progress'))",
                params![bot_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("Check active series for purge: {}", e))?;
        if !busy {
            tx.execute(
                "UPDATE arena_bot_artifacts SET wasm_blob_zst = NULL WHERE bot_id = ?1",
                params![bot_id],
            )
            .map_err(|e| format!("Purge retired wasm blob: {}", e))?;
        }
        Ok(())
    }

    pub fn retire_bot(&self, bot_id: i64, user_id: i64) -> Result<ArenaBotRow, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let existing: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT user_id, kind, status FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Lookup bot to retire: {}", e))?;
        let (kind, status) = match existing {
            None => return Err("NOT_FOUND".to_string()),
            Some((uid, _, _)) if uid != user_id => return Err("FORBIDDEN".to_string()),
            Some((_, kind, _)) if kind == "house_native" => return Err("FORBIDDEN".to_string()),
            Some((_, kind, status)) => (kind, status),
        };
        if status == "rejected" {
            return Err("BOT_ALREADY_REJECTED".to_string());
        }
        if status == "retired" {
            let bot = Self::load_bot_conn(&tx, bot_id, true)?
                .ok_or_else(|| "NOT_FOUND".to_string())?;
            tx.commit().map_err(|e| format!("Commit tx: {}", e))?;
            return Ok(bot);
        }
        if kind == "remote_api" {
            let active: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM arena_series WHERE bot_id = ?1 AND status = 'in_progress')",
                    params![bot_id],
                    |r| r.get(0),
                )
                .map_err(|e| format!("Check active series on remote retire: {}", e))?;
            if active {
                return Err("ACTIVE_SERIES".to_string());
            }
            tx.execute(
                "UPDATE arena_bots SET status = 'retired', updated_at = datetime('now') WHERE id = ?1",
                params![bot_id],
            )
            .map_err(|e| format!("Retire remote bot: {}", e))?;
        } else {
            tx.execute(
                "UPDATE arena_bots SET status = 'retired', updated_at = datetime('now') WHERE id = ?1",
                params![bot_id],
            )
            .map_err(|e| format!("Retire wasm bot: {}", e))?;
            if status == "pending_validation" {
                let cancelled = tx
                    .execute(
                        "UPDATE arena_jobs
                         SET status = 'cancelled', lease_token = NULL, claimed_by = NULL, lease_expires_at = NULL, updated_at = datetime('now')
                         WHERE bot_id = ?1 AND kind = 'validate_bot'
                           AND (status = 'pending' OR (status = 'leased' AND lease_expires_at IS NOT NULL AND lease_expires_at < datetime('now')))",
                        params![bot_id],
                    )
                    .map_err(|e| format!("Cancel pending validate job: {}", e))?;
                if cancelled > 0 {
                    tx.execute(
                        "UPDATE arena_bot_artifacts SET wasm_blob_zst = NULL WHERE bot_id = ?1",
                        params![bot_id],
                    )
                    .map_err(|e| format!("Purge cancelled validation blob: {}", e))?;
                }
            } else {
                Self::sweep_expired_leases_tx(&tx)?;
                Self::cancel_queued_series_for_bot_tx(&tx, bot_id)?;
                Self::purge_retired_blob_if_idle_tx(&tx, bot_id)?;
            }
        }
        let bot = Self::load_bot_conn(&tx, bot_id, true)?.ok_or_else(|| "NOT_FOUND".to_string())?;
        tx.commit().map_err(|e| format!("Commit retire_bot: {}", e))?;
        Ok(bot)
    }

    pub fn get_bot(&self, bot_id: i64) -> Result<Option<ArenaBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::load_bot_conn(&conn, bot_id, false)
    }

    pub fn get_bot_detail(
        &self,
        bot_id: i64,
        requester_user_id: Option<i64>,
    ) -> Result<Option<BotDetailResult>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let Some(owner_uid): Option<i64> = conn
            .query_row(
                "SELECT user_id FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Lookup bot owner: {}", e))?
        else {
            return Ok(None);
        };
        let include_private = requester_user_id.is_some_and(|uid| uid == owner_uid);
        let Some(mut bot) = Self::load_bot_conn(&conn, bot_id, include_private)? else {
            return Ok(None);
        };
        Self::attach_series_to_bots(&conn, std::slice::from_mut(&mut bot))?;

        let series_sql = format!(
            "{} WHERE (s.bot_id = ?1 OR s.opp_bot_id = ?1) ORDER BY s.id DESC LIMIT 40",
            Self::SERIES_SELECT
        );
        let mut stmt = conn
            .prepare(&series_sql)
            .map_err(|e| format!("Prepare bot recent series: {}", e))?;
        let recent_series = stmt
            .query_map(params![bot_id], Self::map_series_summary_row)
            .map_err(|e| format!("Query bot recent series: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read bot recent series: {}", e))?;

        let lineage = if let Some(lid) = bot.lineage_id {
            let mut lstmt = conn
                .prepare(
                    "SELECT id, version, status, prt FROM arena_bots WHERE lineage_id = ?1 ORDER BY version DESC, id DESC",
                )
                .map_err(|e| format!("Prepare lineage: {}", e))?;
            let entries = lstmt
                .query_map(params![lid], |r| {
                    Ok(ArenaLineageEntry {
                        id: r.get(0)?,
                        version: r.get(1)?,
                        status: r.get(2)?,
                        prt: r.get(3)?,
                    })
                })
                .map_err(|e| format!("Query lineage: {}", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Read lineage entry: {}", e))?;
            entries
        } else {
            vec![]
        };

        Ok(Some(BotDetailResult {
            bot,
            recent_series,
            lineage,
        }))
    }

    pub fn list_user_bots(
        &self,
        user_id: i64,
        include_retired: bool,
    ) -> Result<Vec<ArenaBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = if include_retired {
            format!(
                "{} WHERE user_id = ?1 AND kind != 'house_native' ORDER BY updated_at DESC, id DESC",
                Self::BOT_SELECT
            )
        } else {
            format!(
                "{} WHERE user_id = ?1 AND kind != 'house_native' AND status != 'retired' ORDER BY updated_at DESC, id DESC",
                Self::BOT_SELECT
            )
        };
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Prepare bots: {}", e))?;
        let mut rows: Vec<ArenaBotRow> = stmt
            .query_map(params![user_id], |r| Self::map_bot_row(r, true))
            .map_err(|e| format!("Query bots: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read bot row: {}", e))?;
        for bot in &mut rows {
            Self::attach_wasm_meta(&conn, bot)?;
        }
        Self::attach_lineage_version_eligibility(&conn, user_id, &mut rows)?;
        Self::attach_series_to_bots(&conn, &mut rows)?;
        Ok(rows)
    }

    fn attach_lineage_version_eligibility(
        conn: &Connection,
        user_id: i64,
        bots: &mut [ArenaBotRow],
    ) -> Result<(), String> {
        let mut stmt = conn
            .prepare(
                "SELECT id, lineage_id, version, status
                 FROM arena_bots
                 WHERE user_id = ?1 AND kind = 'wasm_v1'",
            )
            .map_err(|e| format!("Prepare lineage eligibility: {}", e))?;
        let all_rows: Vec<(i64, Option<i64>, i64, String)> = stmt
            .query_map(params![user_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(|e| format!("Query lineage eligibility: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read lineage eligibility row: {}", e))?;

        struct LineageEligibility {
            has_pending: bool,
            active_id: Option<i64>,
            latest_version: i64,
            latest_id: i64,
            latest_status: String,
        }
        let mut by_lineage: BTreeMap<i64, LineageEligibility> = BTreeMap::new();
        for (id, lineage_opt, version, status) in all_rows {
            let key = lineage_opt.unwrap_or(id);
            let entry = by_lineage.entry(key).or_insert_with(|| LineageEligibility {
                has_pending: false,
                active_id: None,
                latest_version: version,
                latest_id: id,
                latest_status: status.clone(),
            });
            if status == "pending_validation" {
                entry.has_pending = true;
            }
            if status == "active" {
                entry.active_id = Some(id);
            }
            if (version, id) > (entry.latest_version, entry.latest_id) {
                entry.latest_version = version;
                entry.latest_id = id;
                entry.latest_status = status;
            }
        }
        for bot in bots {
            if bot.kind != "wasm_v1" {
                bot.can_upload_version = false;
                continue;
            }
            let key = bot.lineage_id.unwrap_or(bot.id);
            bot.can_upload_version = match by_lineage.get(&key) {
                Some(e) if e.has_pending => false,
                Some(e) if e.active_id.is_some() => Some(bot.id) == e.active_id,
                Some(e) => {
                    bot.id == e.latest_id
                        && (e.latest_status == "rejected" || e.latest_status == "retired")
                }
                None => false,
            };
        }
        Ok(())
    }

    pub fn list_user_recent_series(
        &self,
        user_id: i64,
        limit: i64,
    ) -> Result<Vec<ArenaSeriesSummaryRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!(
            "{} WHERE (s.user_id = ?1 OR s.opp_bot_id IN (SELECT id FROM arena_bots WHERE user_id = ?1)) ORDER BY s.id DESC LIMIT ?2",
            Self::SERIES_SELECT
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Prepare series: {}", e))?;
        let rows = stmt
            .query_map(params![user_id, limit], Self::map_series_summary_row)
            .map_err(|e| format!("Query series: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read series row: {}", e))?;
        Ok(rows)
    }

    pub fn list_leaderboard(
        &self,
        division: &str,
        tier_filter: Option<&str>,
        prt_filter: Option<&str>,
        category_filter: Option<&str>,
        kind_filter: Option<&str>,
    ) -> Result<Vec<ArenaBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!("{} WHERE status = 'active'", Self::BOT_SELECT);
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Prepare lb: {}", e))?;
        let mut rows: Vec<ArenaBotRow> = stmt
            .query_map([], |r| Self::map_bot_row(r, false))
            .map_err(|e| format!("Query lb: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read lb row: {}", e))?;
        let is_league = division == "league_1v1";
        rows.retain(|b| {
            if is_league && b.kind == "remote_api" {
                return false;
            }
            if !is_league {
                if let Some(t) = tier_filter {
                    if !b.current_tier.eq_ignore_ascii_case(t) {
                        return false;
                    }
                }
            }
            if let Some(p) = prt_filter {
                if !b.prt.eq_ignore_ascii_case(p) {
                    return false;
                }
            }
            if let Some(c) = category_filter {
                if !b.category.eq_ignore_ascii_case(c) {
                    return false;
                }
            }
            if let Some(k) = kind_filter {
                if !b.kind.eq_ignore_ascii_case(k) {
                    return false;
                }
            }
            true
        });
        if is_league {
            rows.sort_by(|a, b| {
                b.rating_1v1
                    .partial_cmp(&a.rating_1v1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        a.rd_1v1
                            .partial_cmp(&b.rd_1v1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
        } else {
            rows.sort_by(|a, b| {
                let ta = GauntletTier::parse(&a.current_tier).map(|t| t.rank()).unwrap_or(0);
                let tb = GauntletTier::parse(&b.current_tier).map(|t| t.rank()).unwrap_or(0);
                tb.cmp(&ta)
                    .then_with(|| (a.kind == "house_native").cmp(&(b.kind == "house_native")))
                    .then_with(|| {
                        b.best_series_score
                            .partial_cmp(&a.best_series_score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| {
                        b.best_margin
                            .partial_cmp(&a.best_margin)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| {
                        b.rating_1v1
                            .partial_cmp(&a.rating_1v1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        rows.truncate(LEADERBOARD_LIMIT as usize);
        Self::attach_series_to_bots(&conn, &mut rows)?;
        Ok(rows)
    }

    pub fn active_series_for_user(&self, user_id: i64) -> Result<Option<i64>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT id FROM arena_series WHERE user_id = ?1 AND runner = 'remote' AND status = 'in_progress' ORDER BY id DESC LIMIT 1",
            params![user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Query active series: {}", e))
    }

    fn verify_bot_active_for_run_tx(
        tx: &Connection,
        bot_id: i64,
        user_id: i64,
        expected_kind: &str,
        requested_tier: GauntletTier,
    ) -> Result<(String, String, String, GauntletTier), String> {
        let row: Option<(i64, String, String, String, String, String, String)> = tx
            .query_row(
                "SELECT user_id, kind, status, current_tier, name, prt, category FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Verify bot for run: {}", e))?;
        match row {
            None => Err("NOT_FOUND".to_string()),
            Some((uid, kind, _, _, _, _, _)) if uid != user_id || kind != expected_kind => {
                Err("FORBIDDEN".to_string())
            }
            Some((_, _, status, _, _, _, _)) if status != "active" => {
                Err("BOT_NOT_ACTIVE".to_string())
            }
            Some((_, _, _, cur_tier_s, name, prt, cat)) => {
                let bot_tier = GauntletTier::parse(&cur_tier_s)
                    .ok_or_else(|| format!("Corrupt bot tier '{}'", cur_tier_s))?;
                if requested_tier.rank() > bot_tier.rank() {
                    return Err("TIER_LOCKED".to_string());
                }
                Ok((name, prt, cat, bot_tier))
            }
        }
    }

    pub fn create_series(&self, spec: &NewSeriesSpec<'_>) -> Result<i64, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let (bot_name, bot_prt, bot_cat, bot_tier) =
            Self::verify_bot_active_for_run_tx(&tx, spec.bot_id, spec.user_id, "remote_api", spec.tier)?;
        let ranked = spec.ranked && spec.tier == bot_tier;
        let mode = format!("gauntlet_{}", spec.tier.as_str());
        let insert_res = tx.execute(
            "INSERT INTO arena_series (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, runner, status, ranked, games_total, max_turns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'remote', 'in_progress', ?8, ?9, ?10)",
            params![
                spec.bot_id,
                spec.user_id,
                bot_name,
                bot_prt,
                bot_cat,
                spec.tier.as_str(),
                mode,
                if ranked { 1 } else { 0 },
                spec.games.len() as i64,
                spec.max_turns as i64,
            ],
        );
        if let Err(err) = insert_res {
            if let rusqlite::Error::SqliteFailure(ffi, _) = &err {
                if ffi.code == ErrorCode::ConstraintViolation {
                    return Err("CONFLICT_ACTIVE_SERIES".to_string());
                }
            }
            return Err(format!("Insert arena_series: {}", err));
        }
        let series_id = tx.last_insert_rowid();
        for g in spec.games {
            let status = if g.game_index == 0 {
                "in_progress"
            } else {
                "pending"
            };
            tx.execute(
                "INSERT INTO arena_series_games
                 (series_id, game_index, pair_index, seed, bot_empire_id, opp_prt, opp_label, map_size, num_planets, opp_difficulty, opp_cheese, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    series_id,
                    g.game_index as i64,
                    g.pair_index as i64,
                    g.seed as i64,
                    g.bot_empire_id as i64,
                    g.opp_prt,
                    g.opp_label,
                    g.map_size,
                    g.num_planets as i64,
                    g.opp_difficulty,
                    g.opp_cheese,
                    status,
                ],
            )
            .map_err(|e| format!("Insert arena_series_game: {}", e))?;
        }
        tx.commit().map_err(|e| format!("Commit create_series: {}", e))?;
        Ok(series_id)
    }

    pub fn create_worker_gauntlet_series(
        &self,
        spec: &NewSeriesSpec<'_>,
        max_daily_worker_jobs: i64,
    ) -> Result<i64, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let (bot_name, bot_prt, bot_cat, bot_tier) =
            Self::verify_bot_active_for_run_tx(&tx, spec.bot_id, spec.user_id, "wasm_v1", spec.tier)?;
        let ranked = spec.ranked && spec.tier == bot_tier;
        let user_daily: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_series
                 WHERE user_id = ?1 AND runner = 'worker' AND mode LIKE 'gauntlet_%'
                   AND started_at >= datetime('now', '-24 hours')",
                params![spec.user_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count user daily gauntlets: {}", e))?;
        if user_daily >= MAX_WORKER_GAUNTLETS_PER_24H {
            return Err("DAILY_GAUNTLET_LIMIT".to_string());
        }
        let global_daily: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_jobs WHERE created_at >= datetime('now', '-24 hours')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count global daily worker jobs: {}", e))?;
        if global_daily >= max_daily_worker_jobs {
            return Err("DAILY_GAUNTLET_LIMIT".to_string());
        }
        let mode = format!("gauntlet_{}", spec.tier.as_str());
        let insert_res = tx.execute(
            "INSERT INTO arena_series (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, runner, status, ranked, games_total, max_turns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'worker', 'queued', ?8, ?9, ?10)",
            params![
                spec.bot_id,
                spec.user_id,
                bot_name,
                bot_prt,
                bot_cat,
                spec.tier.as_str(),
                mode,
                if ranked { 1 } else { 0 },
                spec.games.len() as i64,
                spec.max_turns as i64,
            ],
        );
        if let Err(err) = insert_res {
            if let rusqlite::Error::SqliteFailure(ffi, _) = &err {
                if ffi.code == ErrorCode::ConstraintViolation {
                    return Err("ACTIVE_SERIES".to_string());
                }
            }
            return Err(format!("Insert worker gauntlet series: {}", err));
        }
        let series_id = tx.last_insert_rowid();
        for g in spec.games {
            tx.execute(
                "INSERT INTO arena_series_games
                 (series_id, game_index, pair_index, seed, bot_empire_id, opp_prt, opp_label, map_size, num_planets, opp_difficulty, opp_cheese, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending')",
                params![
                    series_id,
                    g.game_index as i64,
                    g.pair_index as i64,
                    g.seed as i64,
                    g.bot_empire_id as i64,
                    g.opp_prt,
                    g.opp_label,
                    g.map_size,
                    g.num_planets as i64,
                    g.opp_difficulty,
                    g.opp_cheese,
                ],
            )
            .map_err(|e| format!("Insert worker gauntlet game: {}", e))?;
        }
        let job_payload = serde_json::json!({ "series_id": series_id }).to_string();
        tx.execute(
            "INSERT INTO arena_jobs (kind, priority, status, series_id, bot_id, payload_json)
             VALUES ('run_series', ?1, 'pending', ?2, ?3, ?4)",
            params![PRIORITY_GAUNTLET, series_id, spec.bot_id, job_payload],
        )
        .map_err(|e| format!("Insert worker gauntlet job: {}", e))?;
        tx.commit().map_err(|e| format!("Commit worker gauntlet: {}", e))?;
        Ok(series_id)
    }

    pub fn save_turn_chunk(
        &self,
        series_id: i64,
        game_index: usize,
        chunk_index: usize,
        records: &[ArenaTurnRecord],
        data_zst: &[u8],
    ) -> Result<(), String> {
        if records.is_empty() {
            return Ok(());
        }
        let start_year = records.first().map(|r| r.year).unwrap_or(2400);
        let end_year = records.last().map(|r| r.year).unwrap_or(start_year);
        let battle_years: Vec<u32> = records
            .iter()
            .filter(|r| !r.replays.is_empty())
            .map(|r| r.year)
            .collect();
        let has_battles = if battle_years.is_empty() { 0 } else { 1 };
        let battle_years_json =
            serde_json::to_string(&battle_years).unwrap_or_else(|_| "[]".to_string());
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT OR REPLACE INTO arena_turn_chunks
             (series_id, game_index, chunk_index, start_year, end_year, turn_count, has_battles, battle_years_json, byte_len, data_zst)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                series_id,
                game_index as i64,
                chunk_index as i64,
                start_year as i64,
                end_year as i64,
                records.len() as i64,
                has_battles,
                battle_years_json,
                data_zst.len() as i64,
                data_zst,
            ],
        )
        .map_err(|e| format!("Save turn chunk: {}", e))?;
        Ok(())
    }

    pub fn save_checkpoint(&self, cp: &ArenaCheckpoint) -> Result<(), String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO arena_active_checkpoints
             (series_id, game_index, year, bot_state, universe_zst, pending_chunk_zst, score_curve_json, fault_count, consecutive_faults, updated_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, datetime('now')
             WHERE EXISTS (SELECT 1 FROM arena_series WHERE id = ?1 AND status = 'in_progress')
             ON CONFLICT(series_id) DO UPDATE SET
               game_index = excluded.game_index,
               year = excluded.year,
               bot_state = excluded.bot_state,
               universe_zst = excluded.universe_zst,
               pending_chunk_zst = excluded.pending_chunk_zst,
               score_curve_json = excluded.score_curve_json,
               fault_count = excluded.fault_count,
               consecutive_faults = excluded.consecutive_faults,
               updated_at = datetime('now')
             WHERE excluded.game_index > arena_active_checkpoints.game_index
                OR (excluded.game_index = arena_active_checkpoints.game_index
                    AND excluded.year >= arena_active_checkpoints.year)",
            params![
                cp.series_id,
                cp.game_index as i64,
                cp.year as i64,
                cp.bot_state,
                cp.universe_zst,
                cp.pending_chunk_zst,
                cp.score_curve_json,
                cp.fault_count as i64,
                cp.consecutive_faults as i64,
            ],
        )
        .map_err(|e| format!("Save checkpoint: {}", e))?;
        Ok(())
    }

    pub fn load_checkpoint(&self, series_id: i64) -> Result<Option<ArenaCheckpoint>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT series_id, game_index, year, bot_state, universe_zst, pending_chunk_zst, score_curve_json, fault_count, consecutive_faults
             FROM arena_active_checkpoints WHERE series_id = ?1",
            params![series_id],
            |r| {
                Ok(ArenaCheckpoint {
                    series_id: r.get(0)?,
                    game_index: r.get::<_, i64>(1)?.max(0) as usize,
                    year: r.get::<_, i64>(2)?.max(0) as u32,
                    bot_state: r.get(3)?,
                    universe_zst: r.get(4)?,
                    pending_chunk_zst: r.get(5)?,
                    score_curve_json: r.get(6)?,
                    fault_count: r.get::<_, i64>(7)?.max(0) as u32,
                    consecutive_faults: r.get::<_, i64>(8)?.max(0) as u32,
                })
            },
        )
        .optional()
        .map_err(|e| format!("Load checkpoint: {}", e))
    }

    pub fn delete_chunks_after_year(
        &self,
        series_id: i64,
        game_index: usize,
        max_year: u32,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let deleted = conn
            .execute(
                "DELETE FROM arena_turn_chunks WHERE series_id = ?1 AND game_index = ?2 AND end_year > ?3",
                params![series_id, game_index as i64, max_year as i64],
            )
            .map_err(|e| format!("Delete stale future chunks: {}", e))?;
        Ok(deleted)
    }

    pub fn get_series_summary(&self, series_id: i64) -> Result<Option<ArenaSeriesSummaryRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
        conn.query_row(&sql, params![series_id], Self::map_series_summary_row)
            .optional()
            .map_err(|e| format!("Get series summary: {}", e))
    }

    pub fn get_series_games(&self, series_id: i64) -> Result<Vec<ArenaGameRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        Self::load_games_for_series_conn(&conn, series_id)
    }

    fn load_games_for_series_conn(
        conn: &Connection,
        series_id: i64,
    ) -> Result<Vec<ArenaGameRow>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT g.series_id, g.game_index, g.pair_index, g.seed, g.bot_empire_id, g.opp_prt, g.opp_label, g.map_size, g.num_planets, g.opp_difficulty, g.opp_cheese, g.status, g.winner_empire, g.bot_score, g.opp_score, g.final_year, g.bot_planets, g.opp_planets, g.fault_count, g.opp_fault_count, g.forfeited, g.fault_events_json, g.score_curve_json, g.completed_at,
                        EXISTS(SELECT 1 FROM arena_turn_chunks c WHERE c.series_id = g.series_id AND c.game_index = g.game_index)
                 FROM arena_series_games g
                 WHERE g.series_id = ?1
                 ORDER BY g.game_index ASC",
            )
            .map_err(|e| format!("Prepare series games: {}", e))?;
        let mut rows: Vec<ArenaGameRow> = stmt
            .query_map(params![series_id], |r| {
                let forfeited_i: i64 = r.get(20)?;
                let fault_events_json: String = r.get(21)?;
                let score_curve_json: String = r.get(22)?;
                let has_chunks: i64 = r.get(24)?;
                let fault_events: Vec<FaultEvent> =
                    serde_json::from_str(&fault_events_json).unwrap_or_default();
                Ok(ArenaGameRow {
                    series_id: r.get(0)?,
                    game_index: r.get::<_, i64>(1)?.max(0) as usize,
                    pair_index: r.get::<_, i64>(2)?.max(0) as usize,
                    seed: r.get::<_, i64>(3)? as u64,
                    bot_empire_id: r.get::<_, i64>(4)?.max(1) as u32,
                    opp_prt: r.get(5)?,
                    opp_label: r.get(6)?,
                    map_size: r.get(7)?,
                    num_planets: r.get::<_, i64>(8)?.max(1) as usize,
                    opp_difficulty: r.get(9)?,
                    opp_cheese: r.get(10)?,
                    status: r.get(11)?,
                    winner_empire: r.get::<_, Option<i64>>(12)?.map(|v| v as u32),
                    bot_score: r.get::<_, i64>(13)?.max(0) as u64,
                    opp_score: r.get::<_, i64>(14)?.max(0) as u64,
                    final_year: r.get::<_, i64>(15)?.max(0) as u32,
                    bot_planets: r.get::<_, i64>(16)?.max(0) as u32,
                    opp_planets: r.get::<_, i64>(17)?.max(0) as u32,
                    fault_count: r.get::<_, i64>(18)?.max(0) as u32,
                    opp_fault_count: r.get::<_, i64>(19)?.max(0) as u32,
                    forfeited: forfeited_i != 0,
                    fault_events,
                    replay_unlocked: false,
                    has_turn_chunks: has_chunks != 0,
                    has_score_curve: score_curve_json.len() > 4,
                    completed_at: r.get(23)?,
                })
            })
            .map_err(|e| format!("Query series games: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read series game: {}", e))?;

        let mut pair_done: BTreeMap<usize, bool> = BTreeMap::new();
        for g in &rows {
            let done = g.status == "completed";
            pair_done
                .entry(g.pair_index)
                .and_modify(|v| *v = *v && done)
                .or_insert(done);
        }
        for g in &mut rows {
            g.replay_unlocked = pair_done.get(&g.pair_index).copied().unwrap_or(false);
        }
        Ok(rows)
    }

    pub fn finalize_game_and_update_partial(
        &self,
        series_id: i64,
        result: &GameResultSummary,
        score_curve: &[ArenaScorePoint],
        next_game_index: Option<usize>,
    ) -> Result<ArenaSeriesSummaryRow, String> {
        let score_curve_json =
            serde_json::to_string(score_curve).map_err(|e| format!("Serialize score curve: {}", e))?;
        let summary_json =
            serde_json::to_string(result).map_err(|e| format!("Serialize game summary: {}", e))?;

        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        tx.execute(
            "UPDATE arena_series_games
             SET status = 'completed', winner_empire = ?1, bot_score = ?2, opp_score = ?3,
                 final_year = ?4, bot_planets = ?5, opp_planets = ?6, fault_count = ?7,
                 forfeited = ?8, score_curve_json = ?9, summary_json = ?10, completed_at = datetime('now')
             WHERE series_id = ?11 AND game_index = ?12",
            params![
                result.winner_empire.map(|v| v as i64),
                result.bot_score as i64,
                result.opp_score as i64,
                result.final_year as i64,
                result.bot_planets as i64,
                result.opp_planets as i64,
                result.fault_count as i64,
                if result.forfeited { 1 } else { 0 },
                score_curve_json,
                summary_json,
                series_id,
                result.game_index as i64,
            ],
        )
        .map_err(|e| format!("Update completed game: {}", e))?;

        if let Some(next_idx) = next_game_index {
            tx.execute(
                "UPDATE arena_series_games SET status = 'in_progress' WHERE series_id = ?1 AND game_index = ?2",
                params![series_id, next_idx as i64],
            )
            .map_err(|e| format!("Mark next game in_progress: {}", e))?;
        }

        let row = Self::update_partial_series_tx(&tx, series_id)?;
        tx.commit().map_err(|e| format!("Commit finalize_game: {}", e))?;
        Ok(row)
    }

    fn update_partial_series_tx(
        tx: &Connection,
        series_id: i64,
    ) -> Result<ArenaSeriesSummaryRow, String> {
        let games = Self::load_games_for_series_conn(tx, series_id)?;
        let completed_summaries: Vec<GameResultSummary> = games
            .iter()
            .filter(|g| g.status == "completed")
            .map(|g| GameResultSummary {
                game_index: g.game_index,
                pair_index: g.pair_index,
                bot_empire_id: g.bot_empire_id,
                opp_prt: g.opp_prt.clone(),
                opp_label: g.opp_label.clone(),
                map_size: g.map_size.clone(),
                winner_empire: g.winner_empire,
                bot_score: g.bot_score,
                opp_score: g.opp_score,
                final_year: g.final_year,
                bot_planets: g.bot_planets,
                opp_planets: g.opp_planets,
                fault_count: g.fault_count,
                forfeited: g.forfeited,
            })
            .collect();
        let agg = summarize_series_games(&completed_summaries);
        tx.execute(
            "UPDATE arena_series
             SET games_completed = ?1, bot_wins = ?2, bot_losses = ?3, draws = ?4,
                 score_a = ?5, mean_margin = ?6, updated_at = datetime('now')
             WHERE id = ?7",
            params![
                agg.games_completed as i64,
                agg.bot_wins as i64,
                agg.bot_losses as i64,
                agg.draws as i64,
                agg.score_a,
                agg.mean_margin,
                series_id,
            ],
        )
        .map_err(|e| format!("Update partial series: {}", e))?;

        let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
        tx.query_row(&sql, params![series_id], Self::map_series_summary_row)
            .map_err(|e| format!("Reload series summary: {}", e))
    }

    pub fn complete_series(&self, series_id: i64) -> Result<FinalizedSeriesOutcome, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
        let srow = tx
            .query_row(&sql, params![series_id], Self::map_series_summary_row)
            .map_err(|e| format!("Load series for completion: {}", e))?;

        let (cur_tier_str, best_tier_str, rating_1v1, rd_1v1, vol_1v1, best_score, best_margin): (
            String,
            String,
            f64,
            f64,
            f64,
            f64,
            f64,
        ) = tx
            .query_row(
                "SELECT current_tier, best_tier, rating_1v1, rd_1v1, vol_1v1, best_series_score, best_margin FROM arena_bots WHERE id = ?1",
                params![srow.bot_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .map_err(|e| format!("Load bot for completion: {}", e))?;

        let cur_tier = GauntletTier::parse(&cur_tier_str)
            .ok_or_else(|| format!("Corrupt bot current_tier '{}'", cur_tier_str))?;
        let best_tier = GauntletTier::parse(&best_tier_str)
            .ok_or_else(|| format!("Corrupt bot best_tier '{}'", best_tier_str))?;
        let series_tier = GauntletTier::parse(&srow.tier)
            .ok_or_else(|| format!("Corrupt series tier '{}'", srow.tier))?;

        let rating_before = rating_1v1;
        let mut next_rating = Glicko2Rating {
            rating: rating_1v1,
            rd: rd_1v1,
            vol: vol_1v1,
        };
        let (next_tier, promoted_to, demoted_to, next_best_score, next_best_margin, series_inc) =
            if srow.ranked {
                let games = Self::load_games_for_series_conn(&tx, series_id)?;
                let (agg, glicko_pairs) = compute_pair_glicko_results(&games, false);
                next_rating.update(&glicko_pairs);
                let (nt, pt, dt) = if series_tier == cur_tier {
                    evaluate_tier_change(cur_tier, agg.score_a)
                } else {
                    (cur_tier, None, None)
                };
                let bs = if agg.score_a > best_score {
                    agg.score_a
                } else {
                    best_score
                };
                let bm = if agg.mean_margin > best_margin {
                    agg.mean_margin
                } else {
                    best_margin
                };
                (nt, pt, dt, bs, bm, 1i64)
            } else {
                (cur_tier, None, None, best_score, best_margin, 0i64)
            };
        let next_best_tier = if next_tier.rank() > best_tier.rank() {
            next_tier
        } else {
            best_tier
        };

        let promo_s = promoted_to.map(|t| t.as_str().to_string());
        let demo_s = demoted_to.map(|t| t.as_str().to_string());
        let (rb_opt, ra_opt) = if srow.ranked {
            (Some(rating_before), Some(next_rating.rating))
        } else {
            (None, None)
        };

        tx.execute(
            "UPDATE arena_series
             SET status = 'completed', promoted_to = ?1, demoted_to = ?2,
                 rating_before = ?3, rating_after = ?4,
                 completed_at = datetime('now'), updated_at = datetime('now')
             WHERE id = ?5",
            params![promo_s, demo_s, rb_opt, ra_opt, series_id],
        )
        .map_err(|e| format!("Complete series: {}", e))?;

        tx.execute(
            "UPDATE arena_bots
             SET current_tier = ?1, best_tier = ?2, rating_1v1 = ?3, rd_1v1 = ?4, vol_1v1 = ?5,
                 series_played = series_played + ?6, best_series_score = ?7, best_margin = ?8,
                 updated_at = datetime('now')
             WHERE id = ?9",
            params![
                next_tier.as_str(),
                next_best_tier.as_str(),
                next_rating.rating,
                next_rating.rd,
                next_rating.vol,
                series_inc,
                next_best_score,
                next_best_margin,
                srow.bot_id,
            ],
        )
        .map_err(|e| format!("Update bot tier/stats: {}", e))?;

        tx.execute(
            "DELETE FROM arena_active_checkpoints WHERE series_id = ?1",
            params![series_id],
        )
        .map_err(|e| format!("Remove checkpoint: {}", e))?;

        let updated_summary = tx
            .query_row(&sql, params![series_id], Self::map_series_summary_row)
            .map_err(|e| format!("Reload completed series: {}", e))?;
        tx.commit().map_err(|e| format!("Commit complete_series: {}", e))?;

        Ok(FinalizedSeriesOutcome {
            summary: updated_summary,
            promoted_to: promo_s,
            demoted_to: demo_s,
        })
    }

    pub fn abandon_series(
        &self,
        series_id: i64,
        user_id: i64,
    ) -> Result<Option<ArenaSeriesSummaryRow>, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let owner: Option<(i64, String, String, String, i64, i64, String)> = tx
            .query_row(
                "SELECT user_id, status, runner, mode, ranked, bot_id, tier FROM arena_series WHERE id = ?1",
                params![series_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Lookup series: {}", e))?;
        let (runner, mode, ranked_i, bot_id, series_tier_str) = match owner {
            None => return Ok(None),
            Some((uid, _, _, _, _, _, _)) if uid != user_id => return Err("FORBIDDEN".to_string()),
            Some((_, status, _, _, _, _, _)) if status == "abandoned" || status == "cancelled" => {
                let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
                let row = tx
                    .query_row(&sql, params![series_id], Self::map_series_summary_row)
                    .map_err(|e| format!("Reload series: {}", e))?;
                return Ok(Some(row));
            }
            Some((_, status, _, _, _, _, _)) if status == "completed" || status == "failed" => {
                return Err("SERIES_NOT_ACTIVE".to_string());
            }
            Some((_, status, runner, mode, _, _, _)) if runner == "worker" => {
                if mode.starts_with("gauntlet_") && status == "queued" {
                    tx.execute(
                        "UPDATE arena_series SET status = 'cancelled', completed_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1",
                        params![series_id],
                    )
                    .map_err(|e| format!("Cancel queued worker gauntlet: {}", e))?;
                    tx.execute(
                        "UPDATE arena_series_games SET status = 'cancelled' WHERE series_id = ?1 AND status = 'pending'",
                        params![series_id],
                    )
                    .map_err(|e| format!("Cancel queued worker games: {}", e))?;
                    tx.execute(
                        "UPDATE arena_jobs SET status = 'cancelled', updated_at = datetime('now') WHERE series_id = ?1 AND status = 'pending'",
                        params![series_id],
                    )
                    .map_err(|e| format!("Cancel queued worker job: {}", e))?;
                    let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
                    let row = tx
                        .query_row(&sql, params![series_id], Self::map_series_summary_row)
                        .map_err(|e| format!("Reload cancelled series: {}", e))?;
                    tx.commit().map_err(|e| format!("Commit abandon queued: {}", e))?;
                    return Ok(Some(row));
                }
                return Err("RUN_NOT_ABANDONABLE".to_string());
            }
            Some((_, _, runner, mode, ranked_i, bot_id, tier)) => {
                (runner, mode, ranked_i, bot_id, tier)
            }
        };
        let _ = (runner, mode);

        tx.execute(
            "UPDATE arena_series_games SET status = 'abandoned' WHERE series_id = ?1 AND status IN ('pending', 'in_progress')",
            params![series_id],
        )
        .map_err(|e| format!("Abandon pending games: {}", e))?;
        tx.execute(
            "DELETE FROM arena_active_checkpoints WHERE series_id = ?1",
            params![series_id],
        )
        .map_err(|e| format!("Clear checkpoint: {}", e))?;

        if ranked_i != 0 {
            let games = Self::load_games_for_series_conn(&tx, series_id)?;
            let (forfeit_agg, glicko_pairs) = compute_pair_glicko_results(&games, true);
            let (cur_tier_str, rating_1v1, rd_1v1, vol_1v1): (String, f64, f64, f64) = tx
                .query_row(
                    "SELECT current_tier, rating_1v1, rd_1v1, vol_1v1 FROM arena_bots WHERE id = ?1",
                    params![bot_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|e| format!("Load bot for ranked abandon: {}", e))?;
            let cur_tier = GauntletTier::parse(&cur_tier_str)
                .ok_or_else(|| format!("Corrupt bot current_tier '{}'", cur_tier_str))?;
            let series_tier = GauntletTier::parse(&series_tier_str)
                .ok_or_else(|| format!("Corrupt series tier '{}'", series_tier_str))?;

            let rating_before = rating_1v1;
            let mut next_rating = Glicko2Rating {
                rating: rating_1v1,
                rd: rd_1v1,
                vol: vol_1v1,
            };
            next_rating.update(&glicko_pairs);

            let (next_tier, demoted_to) = if series_tier == cur_tier {
                let (evaluated, _promo, demo) = evaluate_tier_change(cur_tier, forfeit_agg.score_a);
                if evaluated.rank() < cur_tier.rank() {
                    (evaluated, demo)
                } else {
                    (cur_tier, None)
                }
            } else {
                (cur_tier, None)
            };
            let demo_s = demoted_to.map(|t| t.as_str().to_string());

            tx.execute(
                "UPDATE arena_series
                 SET status = 'abandoned', score_a = ?1, mean_margin = ?2, demoted_to = ?3,
                     rating_before = ?4, rating_after = ?5,
                     completed_at = datetime('now'), updated_at = datetime('now')
                 WHERE id = ?6",
                params![
                    forfeit_agg.score_a,
                    forfeit_agg.mean_margin,
                    demo_s,
                    rating_before,
                    next_rating.rating,
                    series_id
                ],
            )
            .map_err(|e| format!("Abandon ranked series: {}", e))?;
            tx.execute(
                "UPDATE arena_bots
                 SET current_tier = ?1, rating_1v1 = ?2, rd_1v1 = ?3, vol_1v1 = ?4,
                     series_played = series_played + 1, updated_at = datetime('now')
                 WHERE id = ?5",
                params![
                    next_tier.as_str(),
                    next_rating.rating,
                    next_rating.rd,
                    next_rating.vol,
                    bot_id,
                ],
            )
            .map_err(|e| format!("Update bot after ranked abandon: {}", e))?;
        } else {
            tx.execute(
                "UPDATE arena_series SET status = 'abandoned', completed_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1",
                params![series_id],
            )
            .map_err(|e| format!("Abandon practice series: {}", e))?;
        }

        let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
        let row = tx
            .query_row(&sql, params![series_id], Self::map_series_summary_row)
            .map_err(|e| format!("Reload abandoned series: {}", e))?;
        tx.commit().map_err(|e| format!("Commit abandon_series: {}", e))?;
        Ok(Some(row))
    }

    pub fn is_pair_replay_unlocked(
        &self,
        series_id: i64,
        game_index: usize,
    ) -> Result<Option<(bool, ArenaGameRow)>, String> {
        let games = self.get_series_games(series_id)?;
        let Some(target) = games.into_iter().find(|g| g.game_index == game_index) else {
            return Ok(None);
        };
        Ok(Some((target.replay_unlocked, target)))
    }

    pub fn list_chunk_metas(
        &self,
        series_id: i64,
        game_index: usize,
    ) -> Result<Vec<ArenaChunkMeta>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT start_year, end_year, battle_years_json
                 FROM arena_turn_chunks
                 WHERE series_id = ?1 AND game_index = ?2
                 ORDER BY chunk_index ASC",
            )
            .map_err(|e| format!("Prepare chunk metas: {}", e))?;
        let rows = stmt
            .query_map(params![series_id, game_index as i64], |r| {
                let by_json: String = r.get(2)?;
                let battle_years: Vec<u32> = serde_json::from_str(&by_json).unwrap_or_default();
                Ok(ArenaChunkMeta {
                    start_year: r.get::<_, i64>(0)?.max(0) as u32,
                    end_year: r.get::<_, i64>(1)?.max(0) as u32,
                    battle_years,
                })
            })
            .map_err(|e| format!("Query chunk metas: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read chunk meta: {}", e))?;
        Ok(rows)
    }

    pub fn list_battle_chunk_indices(
        &self,
        series_id: i64,
        game_index: usize,
    ) -> Result<Vec<usize>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT chunk_index FROM arena_turn_chunks
                 WHERE series_id = ?1 AND game_index = ?2 AND has_battles = 1
                 ORDER BY chunk_index ASC",
            )
            .map_err(|e| format!("Prepare battle chunk indices: {}", e))?;
        let rows = stmt
            .query_map(params![series_id, game_index as i64], |r| {
                Ok(r.get::<_, i64>(0)?.max(0) as usize)
            })
            .map_err(|e| format!("Query battle chunk indices: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read battle chunk index: {}", e))?;
        Ok(rows)
    }

    pub fn load_turn_chunk_blob_by_index(
        &self,
        series_id: i64,
        game_index: usize,
        chunk_index: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT data_zst FROM arena_turn_chunks
             WHERE series_id = ?1 AND game_index = ?2 AND chunk_index = ?3
             LIMIT 1",
            params![series_id, game_index as i64, chunk_index as i64],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Load chunk by index: {}", e))
    }

    pub fn load_game_battle_summaries(
        &self,
        series_id: i64,
        game_index: usize,
    ) -> Result<Option<Vec<ArenaTurnBattleSummary>>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let raw: Option<String> = conn
            .query_row(
                "SELECT battles_json FROM arena_game_battle_summaries
                 WHERE series_id = ?1 AND game_index = ?2",
                params![series_id, game_index as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Load battle summaries: {}", e))?;
        match raw {
            Some(s) => {
                let parsed: Vec<ArenaTurnBattleSummary> = serde_json::from_str(&s)
                    .map_err(|e| format!("Parse battle summaries: {}", e))?;
                Ok(Some(parsed))
            }
            None => Ok(None),
        }
    }

    pub fn save_game_battle_summaries(
        &self,
        series_id: i64,
        game_index: usize,
        summaries: &[ArenaTurnBattleSummary],
    ) -> Result<(), String> {
        let json = serde_json::to_string(summaries)
            .map_err(|e| format!("Serialize battle summaries: {}", e))?;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT OR REPLACE INTO arena_game_battle_summaries (series_id, game_index, battles_json)
             VALUES (?1, ?2, ?3)",
            params![series_id, game_index as i64, json],
        )
        .map_err(|e| format!("Save battle summaries: {}", e))?;
        Ok(())
    }

    pub fn has_any_turn_chunks(&self, series_id: i64, game_index: usize) -> Result<bool, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM arena_turn_chunks WHERE series_id = ?1 AND game_index = ?2)",
            params![series_id, game_index as i64],
            |r| r.get(0),
        )
        .map_err(|e| format!("Check turn chunks exist: {}", e))
    }

    pub fn load_turn_chunk_blob(
        &self,
        series_id: i64,
        game_index: usize,
        year: Option<u32>,
    ) -> Result<Option<Vec<u8>>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let blob: Option<Vec<u8>> = if let Some(y) = year {
            conn.query_row(
                "SELECT data_zst FROM arena_turn_chunks
                 WHERE series_id = ?1 AND game_index = ?2 AND start_year <= ?3 AND end_year >= ?3
                 LIMIT 1",
                params![series_id, game_index as i64, y as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Load chunk by year: {}", e))?
        } else {
            conn.query_row(
                "SELECT data_zst FROM arena_turn_chunks
                 WHERE series_id = ?1 AND game_index = ?2
                 ORDER BY chunk_index DESC LIMIT 1",
                params![series_id, game_index as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Load latest chunk: {}", e))?
        };
        Ok(blob)
    }

    pub fn load_score_curve(
        &self,
        series_id: i64,
        game_index: usize,
    ) -> Result<Option<Vec<ArenaScorePoint>>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let raw: Option<String> = conn
            .query_row(
                "SELECT score_curve_json FROM arena_series_games WHERE series_id = ?1 AND game_index = ?2",
                params![series_id, game_index as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Load score curve: {}", e))?;
        match raw {
            Some(s) => {
                let pts: Vec<ArenaScorePoint> =
                    serde_json::from_str(&s).map_err(|e| format!("Parse score curve: {}", e))?;
                Ok(Some(pts))
            }
            None => Ok(None),
        }
    }

    pub fn chunk_index_for_turn_index(turn_index: usize) -> usize {
        turn_index / TURN_CHUNK_SIZE
    }

    pub fn prune_turn_chunks_to_budget(&self, max_bytes: u64) -> Result<usize, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(byte_len), 0) FROM arena_turn_chunks", [], |r| r.get(0))
            .map_err(|e| format!("Sum chunk bytes: {}", e))?;
        if (total.max(0) as u64) <= max_bytes {
            return Ok(0);
        }
        let candidates: Vec<(i64, i64)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT c.series_id, SUM(c.byte_len)
                     FROM arena_turn_chunks c
                     JOIN arena_series s ON s.id = c.series_id
                     WHERE s.status NOT IN ('queued', 'in_progress')
                     GROUP BY c.series_id
                     ORDER BY s.id ASC",
                )
                .map_err(|e| format!("Prepare prune candidates: {}", e))?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| format!("Query prune candidates: {}", e))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Read prune candidate: {}", e))?;
            rows
        };

        let mut remaining = total.max(0) as u64;
        let mut pruned_series = 0usize;
        let tx = conn.transaction().map_err(|e| format!("Begin prune tx: {}", e))?;
        for (sid, s_bytes) in candidates {
            if remaining <= max_bytes {
                break;
            }
            tx.execute(
                "DELETE FROM arena_turn_chunks WHERE series_id = ?1",
                params![sid],
            )
            .map_err(|e| format!("Delete pruned chunks: {}", e))?;
            remaining = remaining.saturating_sub(s_bytes.max(0) as u64);
            pruned_series += 1;
        }
        tx.commit().map_err(|e| format!("Commit prune tx: {}", e))?;
        Ok(pruned_series)
    }

    pub fn total_chunk_bytes(&self) -> Result<u64, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let total: i64 = conn
            .query_row("SELECT COALESCE(SUM(byte_len), 0) FROM arena_turn_chunks", [], |r| r.get(0))
            .map_err(|e| format!("Sum chunk bytes: {}", e))?;
        Ok(total.max(0) as u64)
    }

    // -------------------------------------------------------------------------
    // Stage 2 Internal Worker Job Queue & League 1v1 Scheduler
    // -------------------------------------------------------------------------

    fn fail_job_terminal_tx(
        tx: &Connection,
        job_id: i64,
        kind: &str,
        series_id: Option<i64>,
        bot_id: Option<i64>,
        fail_code: &str,
    ) -> Result<(), String> {
        tx.execute(
            "UPDATE arena_jobs SET status = 'failed', lease_token = NULL, lease_expires_at = NULL, fail_code = ?1, updated_at = datetime('now') WHERE id = ?2",
            params![fail_code, job_id],
        )
        .map_err(|e| format!("Mark job failed: {}", e))?;
        if kind == "validate_bot" {
            if let Some(bid) = bot_id {
                let status: Option<String> = tx
                    .query_row(
                        "SELECT status FROM arena_bots WHERE id = ?1",
                        params![bid],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| format!("Check validate bot status: {}", e))?;
                if status.as_deref() == Some("pending_validation") {
                    tx.execute(
                        "UPDATE arena_bots SET status = 'rejected', reject_code = 'WorkerError', updated_at = datetime('now') WHERE id = ?1",
                        params![bid],
                    )
                    .map_err(|e| format!("Reject bot on WorkerError: {}", e))?;
                }
                tx.execute(
                    "UPDATE arena_bot_artifacts SET wasm_blob_zst = NULL WHERE bot_id = ?1",
                    params![bid],
                )
                .map_err(|e| format!("Purge failed validation blob: {}", e))?;
            }
        } else if let Some(sid) = series_id {
            let participants: Option<(i64, Option<i64>)> = tx
                .query_row(
                    "SELECT bot_id, opp_bot_id FROM arena_series WHERE id = ?1",
                    params![sid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("Lookup failed series participants: {}", e))?;
            tx.execute(
                "UPDATE arena_series SET status = 'failed', completed_at = datetime('now'), updated_at = datetime('now') WHERE id = ?1 AND status IN ('queued', 'in_progress')",
                params![sid],
            )
            .map_err(|e| format!("Mark series failed: {}", e))?;
            tx.execute(
                "UPDATE arena_series_games SET status = 'failed' WHERE series_id = ?1 AND status IN ('pending', 'in_progress')",
                params![sid],
            )
            .map_err(|e| format!("Mark series games failed: {}", e))?;
            if let Some((a_id, b_opt)) = participants {
                Self::purge_retired_blob_if_idle_tx(tx, a_id)?;
                if let Some(b_id) = b_opt {
                    Self::purge_retired_blob_if_idle_tx(tx, b_id)?;
                }
            }
        }
        Ok(())
    }

    fn cancel_retired_validation_if_applicable_tx(
        tx: &Connection,
        job_id: i64,
        kind: &str,
        bot_id: Option<i64>,
    ) -> Result<bool, String> {
        if kind != "validate_bot" {
            return Ok(false);
        }
        let Some(bid) = bot_id else {
            return Ok(false);
        };
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM arena_bots WHERE id = ?1",
                params![bid],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Check retired validate bot status: {}", e))?;
        if status.as_deref() == Some("retired") {
            tx.execute(
                "UPDATE arena_jobs SET status = 'cancelled', lease_token = NULL, claimed_by = NULL, lease_expires_at = NULL, updated_at = datetime('now') WHERE id = ?1",
                params![job_id],
            )
            .map_err(|e| format!("Cancel retired validate job: {}", e))?;
            tx.execute(
                "UPDATE arena_bot_artifacts SET wasm_blob_zst = NULL WHERE bot_id = ?1",
                params![bid],
            )
            .map_err(|e| format!("Purge retired validate blob: {}", e))?;
            return Ok(true);
        }
        Ok(false)
    }

    fn sweep_expired_leases_tx(tx: &Connection) -> Result<(), String> {
        let mut stmt = tx
            .prepare(
                "SELECT id, kind, series_id, bot_id, attempt FROM arena_jobs
                 WHERE status = 'leased' AND lease_expires_at IS NOT NULL AND lease_expires_at < datetime('now')",
            )
            .map_err(|e| format!("Prepare expired lease sweep: {}", e))?;
        let expired: Vec<ExpiredJobRow> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)?.max(0) as u32,
                ))
            })
            .map_err(|e| format!("Query expired leases: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read expired lease row: {}", e))?;
        drop(stmt);

        for (jid, kind, sid, bid, attempt) in expired {
            if Self::cancel_retired_validation_if_applicable_tx(tx, jid, &kind, bid)? {
                continue;
            }
            if attempt >= MAX_JOB_ATTEMPTS {
                Self::fail_job_terminal_tx(tx, jid, &kind, sid, bid, "LeaseExpired")?;
            } else {
                tx.execute(
                    "UPDATE arena_jobs SET status = 'pending', lease_token = NULL, claimed_by = NULL, lease_expires_at = NULL, updated_at = datetime('now') WHERE id = ?1",
                    params![jid],
                )
                .map_err(|e| format!("Reset expired job to pending: {}", e))?;
            }
        }
        Ok(())
    }

    fn load_seat_spec_tx(tx: &Connection, bot_id: i64) -> Result<WorkerSeatSpec, String> {
        let (kind, name, prt): (String, String, String) = tx
            .query_row(
                "SELECT kind, name, prt FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| format!("Load seat bot {}: {}", bot_id, e))?;
        if kind == "house_native" {
            let anchor = house_anchor_by_name(&name);
            return Ok(WorkerSeatSpec {
                kind,
                bot_id,
                name,
                prt,
                wasm_sha256: None,
                difficulty: anchor.map(|a| a.difficulty.to_string()),
                cheese: anchor.and_then(|a| a.cheese.map(|c| c.to_string())),
            });
        }
        let sha: Option<String> = tx
            .query_row(
                "SELECT wasm_sha256 FROM arena_bot_artifacts WHERE bot_id = ?1",
                params![bot_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Load seat wasm sha {}: {}", bot_id, e))?;
        Ok(WorkerSeatSpec {
            kind,
            bot_id,
            name,
            prt,
            wasm_sha256: sha,
            difficulty: None,
            cheese: None,
        })
    }

    /// Sweeps expired worker leases and reports whether any `pending` worker jobs remain.
    pub fn sweep_expired_leases_and_has_pending(&self) -> Result<bool, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        Self::sweep_expired_leases_tx(&tx)?;
        let pending: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM arena_jobs WHERE status = 'pending')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Check pending jobs after sweep: {}", e))?;
        tx.commit().map_err(|e| format!("Commit sweep tx: {}", e))?;
        Ok(pending)
    }

    pub fn claim_next_job(
        &self,
        worker_id: &str,
        kind_filter: Option<&str>,
    ) -> Result<Option<ClaimJobResponse>, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        Self::sweep_expired_leases_tx(&tx)?;

        let row: Option<ClaimableJobRow> = if let Some(kf) = kind_filter {
            tx.query_row(
                "SELECT id, kind, series_id, bot_id, payload_json, attempt
                 FROM arena_jobs
                 WHERE status = 'pending' AND kind = ?1
                 ORDER BY priority DESC, id ASC
                 LIMIT 1",
                params![kf],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get::<_, i64>(5)?.max(0) as u32,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Select next pending job (filtered): {}", e))?
        } else {
            tx.query_row(
                "SELECT id, kind, series_id, bot_id, payload_json, attempt
                 FROM arena_jobs
                 WHERE status = 'pending'
                 ORDER BY priority DESC, id ASC
                 LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get::<_, i64>(5)?.max(0) as u32,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Select next pending job: {}", e))?
        };

        let Some((job_id, kind, series_id_opt, _bot_id_opt, payload_json, prev_attempt)) = row else {
            tx.commit().map_err(|e| format!("Commit empty claim: {}", e))?;
            return Ok(None);
        };

        let attempt = prev_attempt + 1;
        let lease_token = generate_lease_token();
        let expires_expr = format!("datetime('now', '+{} seconds')", LEASE_DURATION_SECS);
        let update_sql = format!(
            "UPDATE arena_jobs SET status = 'leased', attempt = ?1, lease_token = ?2, claimed_by = ?3, lease_expires_at = {}, updated_at = datetime('now') WHERE id = ?4",
            expires_expr
        );
        tx.execute(&update_sql, params![attempt as i64, lease_token, worker_id, job_id])
            .map_err(|e| format!("Lease job: {}", e))?;

        let (validate_bot, run_series, human_turn) = if kind == "validate_bot" {
            let payload: ValidateBotJobPayload = serde_json::from_str(&payload_json)
                .map_err(|e| format!("Corrupt validate_bot payload: {}", e))?;
            (Some(payload), None, None)
        } else if kind == "human_turn" {
            let env: HumanTurnEnvelope = serde_json::from_str(&payload_json)
                .map_err(|e| format!("Corrupt human_turn payload: {}", e))?;
            (None, None, Some(env.worker))
        } else {
            let sid = series_id_opt.ok_or_else(|| "run_series job missing series_id".to_string())?;
            tx.execute(
                "UPDATE arena_series SET status = 'in_progress', updated_at = datetime('now') WHERE id = ?1 AND status = 'queued'",
                params![sid],
            )
            .map_err(|e| format!("Transition series to in_progress: {}", e))?;
            let (bot_id, opp_bot_id, mode, max_turns): (i64, Option<i64>, String, u32) = tx
                .query_row(
                    "SELECT bot_id, opp_bot_id, mode, max_turns FROM arena_series WHERE id = ?1",
                    params![sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?.max(1) as u32)),
                )
                .map_err(|e| format!("Load series for claim: {}", e))?;
            let seat_a = Self::load_seat_spec_tx(&tx, bot_id)?;
            let league_seat_b = if let Some(oid) = opp_bot_id {
                Some(Self::load_seat_spec_tx(&tx, oid)?)
            } else {
                None
            };
            let games = Self::load_games_for_series_conn(&tx, sid)?;
            let mut completed_game_indices = Vec::new();
            let mut worker_games = Vec::with_capacity(games.len());
            for g in &games {
                if g.status == "completed" {
                    completed_game_indices.push(g.game_index);
                }
                let seat_b = if let Some(ref sb) = league_seat_b {
                    sb.clone()
                } else {
                    let matched_anchor = HOUSE_ANCHORS.iter().find(|a| {
                        a.prt == g.opp_prt
                            && Some(a.difficulty) == g.opp_difficulty.as_deref()
                            && a.cheese == g.opp_cheese.as_deref()
                    });
                    let anchor_id: i64 = if let Some(a) = matched_anchor {
                        tx.query_row(
                            "SELECT id FROM arena_bots WHERE user_id = 0 AND kind = 'house_native' AND name = ?1 LIMIT 1",
                            params![a.name],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(|e| format!("Lookup house anchor id: {}", e))?
                        .unwrap_or(0)
                    } else {
                        0
                    };
                    WorkerSeatSpec {
                        kind: "house_native".to_string(),
                        bot_id: anchor_id,
                        name: g.opp_label.clone(),
                        prt: g.opp_prt.clone(),
                        wasm_sha256: None,
                        difficulty: g.opp_difficulty.clone(),
                        cheese: g.opp_cheese.clone(),
                    }
                };
                let b_eid = if g.bot_empire_id == 1 { 2 } else { 1 };
                worker_games.push(WorkerGameSpec {
                    game_index: g.game_index,
                    pair_index: g.pair_index,
                    seed: g.seed,
                    map_size: g.map_size.clone(),
                    num_planets: g.num_planets,
                    empire_of: WorkerEmpireMap {
                        a: g.bot_empire_id,
                        b: b_eid,
                    },
                    seat_b,
                });
            }
            (
                None,
                Some(RunSeriesJobPayload {
                    series_id: sid,
                    mode,
                    max_turns,
                    seat_a,
                    games: worker_games,
                    completed_game_indices,
                }),
                None,
            )
        };

        tx.commit().map_err(|e| format!("Commit claim_next_job: {}", e))?;
        let mut limits = WorkerLimits::default();
        if kind == "run_series" || kind == "human_turn" {
            limits.compile_timeout_secs = arena_core::DEFAULT_SERIES_COMPILE_TIMEOUT_SECS;
        }
        Ok(Some(ClaimJobResponse {
            job_id,
            kind,
            attempt,
            lease_token,
            lease_secs: LEASE_DURATION_SECS,
            limits,
            validate_bot,
            run_series,
            human_turn,
        }))
    }

    fn lease_matches(stored: Option<&str>, provided: &str) -> bool {
        stored.is_some_and(|s| constant_time_eq(s.as_bytes(), provided.as_bytes()))
    }

    fn verify_active_lease_tx(
        tx: &Connection,
        job_id: i64,
        lease_token: &str,
    ) -> Result<(String, Option<i64>, Option<i64>, u32), WorkerDbError> {
        let row: Option<JobLeaseRow> = tx
            .query_row(
                "SELECT status, lease_token, series_id, bot_id, attempt FROM arena_jobs WHERE id = ?1",
                params![job_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, i64>(4)?.max(0) as u32,
                    ))
                },
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Lookup job lease: {}", e)))?;
        match row {
            None => Err(WorkerDbError::NotFound("Job not found".to_string())),
            Some((status, tok, sid, bid, attempt)) => {
                if status != "leased" || !Self::lease_matches(tok.as_deref(), lease_token) {
                    return Err(WorkerDbError::LeaseLost(
                        "Job lease expired or superseded".to_string(),
                    ));
                }
                Ok((status, sid, bid, attempt))
            }
        }
    }

    pub fn heartbeat_job(&self, job_id: i64, lease_token: &str) -> Result<u64, WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        Self::verify_active_lease_tx(&tx, job_id, lease_token)?;
        let sql = format!(
            "UPDATE arena_jobs SET lease_expires_at = datetime('now', '+{} seconds'), updated_at = datetime('now') WHERE id = ?1",
            LEASE_DURATION_SECS
        );
        tx.execute(&sql, params![job_id])
            .map_err(|e| WorkerDbError::Internal(format!("Extend lease: {}", e)))?;
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit heartbeat: {}", e)))?;
        Ok(LEASE_DURATION_SECS)
    }

    pub fn get_wasm_blob_for_job(
        &self,
        job_id: i64,
        lease_token: &str,
        bot_id: i64,
    ) -> Result<(Vec<u8>, String), WorkerDbError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let (_st, sid_opt, jbot_opt, _att) = Self::verify_active_lease_tx(&conn, job_id, lease_token)?;
        let allowed = if jbot_opt == Some(bot_id) {
            true
        } else if let Some(sid) = sid_opt {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM arena_series WHERE id = ?1 AND (bot_id = ?2 OR opp_bot_id = ?2))",
                params![sid, bot_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Check wasm job auth: {}", e)))?
        } else {
            let job_row: Option<(String, String)> = conn
                .query_row(
                    "SELECT kind, payload_json FROM arena_jobs WHERE id = ?1",
                    params![job_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| WorkerDbError::Internal(format!("Load job for wasm auth: {}", e)))?;
            if let Some((kind, payload_json)) = job_row {
                if kind == "human_turn" {
                    serde_json::from_str::<HumanTurnEnvelope>(&payload_json)
                        .map(|env| env.worker.seats.iter().any(|s| s.bot_id == bot_id))
                        .unwrap_or(false)
                } else {
                    false
                }
            } else {
                false
            }
        };
        if !allowed {
            return Err(WorkerDbError::Forbidden(
                "Bot is not a participant in this job".to_string(),
            ));
        }
        let row: Option<(Option<Vec<u8>>, String)> = conn
            .query_row(
                "SELECT wasm_blob_zst, wasm_sha256 FROM arena_bot_artifacts WHERE bot_id = ?1",
                params![bot_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Load wasm blob: {}", e)))?;
        match row {
            Some((Some(blob), sha)) => Ok((blob, sha)),
            _ => Err(WorkerDbError::NotFound("WASM artifact not found or purged".to_string())),
        }
    }

    fn enqueue_calibration_series_tx(tx: &Connection, bot_id: i64) -> Result<i64, String> {
        let (user_id, bot_name, bot_prt, bot_cat): (i64, String, String, String) = tx
            .query_row(
                "SELECT user_id, name, prt, category FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| format!("Load bot for calibration: {}", e))?;
        let pairs = calibration_pair_specs();
        let total_games = pairs.len() * 2;
        tx.execute(
            "INSERT INTO arena_series (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, runner, status, ranked, games_total, max_turns)
             VALUES (?1, ?2, ?3, ?4, ?5, 'silver', 'calibration', 'worker', 'queued', 1, ?6, ?7)",
            params![
                bot_id,
                user_id,
                bot_name,
                bot_prt,
                bot_cat,
                total_games as i64,
                DEFAULT_MAX_ARENA_TURNS as i64,
            ],
        )
        .map_err(|e| format!("Insert calibration series: {}", e))?;
        let sid = tx.last_insert_rowid();
        for (pair_idx, spec) in pairs.iter().enumerate() {
            let pair_seed: u64 = OsRng.gen();
            for seat in 0..2 {
                let gi = pair_idx * 2 + seat;
                let bot_eid = if seat == 0 { 1i64 } else { 2i64 };
                tx.execute(
                    "INSERT INTO arena_series_games
                     (series_id, game_index, pair_index, seed, bot_empire_id, opp_prt, opp_label, map_size, num_planets, opp_difficulty, opp_cheese, status)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending')",
                    params![
                        sid,
                        gi as i64,
                        pair_idx as i64,
                        pair_seed as i64,
                        bot_eid,
                        arena_core::prt_code(spec.opp_prt),
                        spec.opp_label,
                        spec.map_size_str(),
                        spec.num_planets as i64,
                        format!("{:?}", spec.opp_difficulty),
                        spec.opp_cheese.map(|c| format!("{:?}", c)),
                    ],
                )
                .map_err(|e| format!("Insert calibration game: {}", e))?;
            }
        }
        let payload = serde_json::json!({ "series_id": sid }).to_string();
        tx.execute(
            "INSERT INTO arena_jobs (kind, priority, status, series_id, bot_id, payload_json)
             VALUES ('run_series', ?1, 'pending', ?2, ?3, ?4)",
            params![PRIORITY_CALIBRATION, sid, bot_id, payload],
        )
        .map_err(|e| format!("Insert calibration job: {}", e))?;
        Ok(sid)
    }

    pub fn submit_validation(
        &self,
        job_id: i64,
        lease_token: &str,
        req: &SubmitValidationRequest,
    ) -> Result<ArenaBotRow, WorkerDbError> {
        if req.outcome != "accepted" && req.outcome != "rejected" {
            return Err(WorkerDbError::BadRequest(
                "outcome must be 'accepted' or 'rejected'".to_string(),
            ));
        }
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;

        let job_info: Option<(String, String, Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT kind, status, lease_token, bot_id FROM arena_jobs WHERE id = ?1",
                params![job_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Lookup validation job: {}", e)))?;
        let Some((kind, status, tok, bot_id_opt)) = job_info else {
            return Err(WorkerDbError::NotFound("Job not found".to_string()));
        };
        if kind != "validate_bot" {
            return Err(WorkerDbError::BadRequest("Job is not validate_bot".to_string()));
        }
        let bot_id = bot_id_opt.ok_or_else(|| WorkerDbError::Internal("Missing bot_id on validate_bot job".to_string()))?;

        // Idempotent repeat if this exact lease_token already completed the job.
        if status == "done" && Self::lease_matches(tok.as_deref(), lease_token) {
            let bot = Self::load_bot_conn(&tx, bot_id, true)
                .map_err(WorkerDbError::Internal)?
                .ok_or_else(|| WorkerDbError::NotFound("Bot not found".to_string()))?;
            tx.commit()
                .map_err(|e| WorkerDbError::Internal(format!("Commit tx: {}", e)))?;
            return Ok(bot);
        }
        if status != "leased" || !Self::lease_matches(tok.as_deref(), lease_token) {
            return Err(WorkerDbError::LeaseLost(
                "Job lease expired or superseded".to_string(),
            ));
        }

        let report_json = serde_json::to_string(&req.report)
            .map_err(|e| WorkerDbError::Internal(format!("Serialize report: {}", e)))?;
        let bot_meta: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT status, lineage_id FROM arena_bots WHERE id = ?1",
                params![bot_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Load validated bot: {}", e)))?;
        let Some((cur_status, lineage_opt)) = bot_meta else {
            return Err(WorkerDbError::NotFound("Bot not found".to_string()));
        };

        tx.execute(
            "UPDATE arena_jobs SET status = 'done', lease_expires_at = NULL, updated_at = datetime('now') WHERE id = ?1",
            params![job_id],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Complete validation job: {}", e)))?;

        if req.outcome == "rejected" {
            let rc = req.reject_code.map(|c| format!("{:?}", c));
            if cur_status != "retired" {
                tx.execute(
                    "UPDATE arena_bots SET status = 'rejected', reject_code = ?1, validation_json = ?2, updated_at = datetime('now') WHERE id = ?3",
                    params![rc, report_json, bot_id],
                )
                .map_err(|e| WorkerDbError::Internal(format!("Reject bot: {}", e)))?;
            } else {
                tx.execute(
                    "UPDATE arena_bots SET validation_json = ?1, updated_at = datetime('now') WHERE id = ?2",
                    params![report_json, bot_id],
                )
                .map_err(|e| WorkerDbError::Internal(format!("Store report on retired bot: {}", e)))?;
            }
            tx.execute(
                "UPDATE arena_bot_artifacts SET wasm_blob_zst = NULL WHERE bot_id = ?1",
                params![bot_id],
            )
            .map_err(|e| WorkerDbError::Internal(format!("Purge rejected wasm blob: {}", e)))?;
        } else if cur_status == "retired" {
            // Owner retired while validation was in flight: store report and purge blob.
            tx.execute(
                "UPDATE arena_bots SET validation_json = ?1, updated_at = datetime('now') WHERE id = ?2",
                params![report_json, bot_id],
            )
            .map_err(|e| WorkerDbError::Internal(format!("Store report on retired bot: {}", e)))?;
            tx.execute(
                "UPDATE arena_bot_artifacts SET wasm_blob_zst = NULL WHERE bot_id = ?1",
                params![bot_id],
            )
            .map_err(|e| WorkerDbError::Internal(format!("Purge retired wasm blob: {}", e)))?;
        } else {
            tx.execute(
                "UPDATE arena_bots SET status = 'active', reject_code = NULL, validation_json = ?1, updated_at = datetime('now') WHERE id = ?2",
                params![report_json, bot_id],
            )
            .map_err(|e| WorkerDbError::Internal(format!("Activate validated bot: {}", e)))?;

            if let Some(lid) = lineage_opt {
                let mut stmt = tx
                    .prepare(
                        "SELECT id FROM arena_bots WHERE lineage_id = ?1 AND id != ?2 AND status = 'active'",
                    )
                    .map_err(|e| WorkerDbError::Internal(format!("Prepare prior active query: {}", e)))?;
                let prior_ids: Vec<i64> = stmt
                    .query_map(params![lid, bot_id], |r| r.get(0))
                    .map_err(|e| WorkerDbError::Internal(format!("Query prior active: {}", e)))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| WorkerDbError::Internal(format!("Read prior active id: {}", e)))?;
                drop(stmt);
                for old_id in prior_ids {
                    tx.execute(
                        "UPDATE arena_bots SET status = 'retired', updated_at = datetime('now') WHERE id = ?1",
                        params![old_id],
                    )
                    .map_err(|e| WorkerDbError::Internal(format!("Auto-retire prior active: {}", e)))?;
                    Self::cancel_queued_series_for_bot_tx(&tx, old_id)
                        .map_err(WorkerDbError::Internal)?;
                    Self::purge_retired_blob_if_idle_tx(&tx, old_id)
                        .map_err(WorkerDbError::Internal)?;
                }
            }
            Self::enqueue_calibration_series_tx(&tx, bot_id).map_err(WorkerDbError::Internal)?;
        }

        let bot = Self::load_bot_conn(&tx, bot_id, true)
            .map_err(WorkerDbError::Internal)?
            .ok_or_else(|| WorkerDbError::NotFound("Bot not found".to_string()))?;
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit submit_validation: {}", e)))?;
        Ok(bot)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_worker_chunk(
        &self,
        job_id: i64,
        lease_token: &str,
        game_index: usize,
        chunk_index: usize,
        start_year: u32,
        end_year: u32,
        battle_years: &[u32],
        data_zst: &[u8],
    ) -> Result<(), WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        let (_st, sid_opt, _bid, _att) = Self::verify_active_lease_tx(&tx, job_id, lease_token)?;
        let sid = sid_opt.ok_or_else(|| WorkerDbError::BadRequest("Job has no series".to_string()))?;
        let max_turns: u32 = tx
            .query_row(
                "SELECT max_turns FROM arena_series WHERE id = ?1",
                params![sid],
                |r| r.get::<_, i64>(0).map(|v| v.max(1) as u32),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Load series max_turns: {}", e)))?;
        let game_status: Option<String> = tx
            .query_row(
                "SELECT status FROM arena_series_games WHERE series_id = ?1 AND game_index = ?2",
                params![sid, game_index as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Lookup game status: {}", e)))?;
        match game_status.as_deref() {
            None => return Err(WorkerDbError::NotFound("Game not found".to_string())),
            Some("completed") => {
                return Err(WorkerDbError::Conflict(
                    "Cannot overwrite chunks for a completed game".to_string(),
                ))
            }
            Some(_) => {}
        }

        let max_chunk_index = (max_turns as usize) / TURN_CHUNK_SIZE;
        if chunk_index > max_chunk_index {
            return Err(WorkerDbError::BadRequest(format!(
                "chunk_index={} exceeds maximum {} for max_turns={}",
                chunk_index, max_chunk_index, max_turns
            )));
        }
        let expected_start = 2400u32.saturating_add((chunk_index as u32).saturating_mul(TURN_CHUNK_SIZE as u32));
        let max_end = expected_start
            .saturating_add((TURN_CHUNK_SIZE as u32) - 1)
            .min(2400u32.saturating_add(max_turns));
        if start_year != expected_start || start_year > end_year || end_year > max_end {
            return Err(WorkerDbError::BadRequest(format!(
                "Invalid chunk year bounds [{}, {}] for chunk_index={} (expected start={}, max_end={})",
                start_year, end_year, chunk_index, expected_start, max_end
            )));
        }
        if battle_years.len() > TURN_CHUNK_SIZE {
            return Err(WorkerDbError::BadRequest(
                "battle_years exceeds chunk size".to_string(),
            ));
        }
        let mut seen = BTreeSet::new();
        for &by in battle_years {
            if by < start_year || by > end_year || !seen.insert(by) {
                return Err(WorkerDbError::BadRequest(
                    "battle_years contains out-of-range or duplicate year".to_string(),
                ));
            }
        }
        let battle_years_json =
            serde_json::to_string(battle_years).unwrap_or_else(|_| "[]".to_string());
        let turn_count = (end_year - start_year + 1) as i64;
        tx.execute(
            "INSERT OR REPLACE INTO arena_turn_chunks
             (series_id, game_index, chunk_index, start_year, end_year, turn_count, has_battles, battle_years_json, byte_len, data_zst)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                sid,
                game_index as i64,
                chunk_index as i64,
                start_year as i64,
                end_year as i64,
                turn_count,
                if battle_years.is_empty() { 0 } else { 1 },
                battle_years_json,
                data_zst.len() as i64,
                data_zst,
            ],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Store worker chunk: {}", e)))?;
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit put_worker_chunk: {}", e)))?;
        Ok(())
    }

    pub fn submit_worker_game_result(
        &self,
        job_id: i64,
        lease_token: &str,
        game_index: usize,
        req: &SubmitGameResultRequest,
    ) -> Result<ArenaSeriesSummaryRow, WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        let (_st, sid_opt, _bid, _att) = Self::verify_active_lease_tx(&tx, job_id, lease_token)?;
        let sid = sid_opt.ok_or_else(|| WorkerDbError::BadRequest("Job has no series".to_string()))?;
        let max_turns: u32 = tx
            .query_row(
                "SELECT max_turns FROM arena_series WHERE id = ?1",
                params![sid],
                |r| r.get::<_, i64>(0).map(|v| v.max(1) as u32),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Load series max_turns: {}", e)))?;

        let games = Self::load_games_for_series_conn(&tx, sid).map_err(WorkerDbError::Internal)?;
        let Some(game) = games.iter().find(|g| g.game_index == game_index) else {
            return Err(WorkerDbError::NotFound("Game not found".to_string()));
        };

        // Validate payload bounds per docs/arena_internal.md §2.8.
        if !matches!(req.winner_empire, None | Some(1) | Some(2)) {
            return Err(WorkerDbError::BadRequest("Invalid winner_empire".to_string()));
        }
        if req.final_year < 2400 || req.final_year > 2400u32.saturating_add(max_turns) {
            return Err(WorkerDbError::BadRequest("Invalid final_year".to_string()));
        }
        fn has_two_keys<T>(m: &BTreeMap<String, T>) -> bool {
            m.len() == 2 && m.contains_key("1") && m.contains_key("2")
        }
        if !has_two_keys(&req.scores)
            || !has_two_keys(&req.planets)
            || !has_two_keys(&req.fault_counts)
        {
            return Err(WorkerDbError::BadRequest(
                "scores, planets, and fault_counts must contain keys '1' and '2' only".to_string(),
            ));
        }
        if req.fault_events.len() > (2 * max_turns as usize) {
            return Err(WorkerDbError::BadRequest("Too many fault_events".to_string()));
        }
        for ev in &req.fault_events {
            if (ev.empire_id != 1 && ev.empire_id != 2)
                || ev.year < 2400
                || ev.year > req.final_year
            {
                return Err(WorkerDbError::BadRequest("Invalid fault_event".to_string()));
            }
        }
        if req.score_curve.len() > (max_turns as usize + 1) {
            return Err(WorkerDbError::BadRequest("score_curve too long".to_string()));
        }
        let mut prev_year: Option<u32> = None;
        for pt in &req.score_curve {
            if pt.year < 2400 || pt.year > req.final_year {
                return Err(WorkerDbError::BadRequest(
                    "score_curve year out of range".to_string(),
                ));
            }
            if let Some(py) = prev_year {
                if pt.year <= py {
                    return Err(WorkerDbError::BadRequest(
                        "score_curve years must be strictly increasing".to_string(),
                    ));
                }
            }
            prev_year = Some(pt.year);
        }

        if req.battle_summaries.len() > (max_turns as usize + 1) {
            return Err(WorkerDbError::BadRequest(
                "battle_summaries too long".to_string(),
            ));
        }
        let mut prev_battle_year: Option<u32> = None;
        for ts in &req.battle_summaries {
            if ts.year < 2400 || ts.year > req.final_year {
                return Err(WorkerDbError::BadRequest(
                    "battle_summaries year out of range".to_string(),
                ));
            }
            if let Some(py) = prev_battle_year {
                if ts.year <= py {
                    return Err(WorkerDbError::BadRequest(
                        "battle_summaries years must be strictly increasing".to_string(),
                    ));
                }
            }
            prev_battle_year = Some(ts.year);
            if ts.battles.len() > MAX_ARENA_BATTLE_SUMMARIES_PER_TURN {
                return Err(WorkerDbError::BadRequest(format!(
                    "battle_summaries turn exceeds {} battles",
                    MAX_ARENA_BATTLE_SUMMARIES_PER_TURN
                )));
            }
            for site in &ts.battles {
                if site.replay_index >= 4096 {
                    return Err(WorkerDbError::BadRequest(
                        "battle_summaries replay_index out of range".to_string(),
                    ));
                }
                if !matches!(site.winner_empire, None | Some(1) | Some(2)) {
                    return Err(WorkerDbError::BadRequest(
                        "battle_summaries winner_empire must be null, 1, or 2".to_string(),
                    ));
                }
                if site.location_label.chars().count() > 96
                    || site.location_label.chars().any(|c| c.is_control())
                {
                    return Err(WorkerDbError::BadRequest(
                        "battle_summaries location_label invalid".to_string(),
                    ));
                }
            }
        }

        let bot_eid_key = game.bot_empire_id.to_string();
        let opp_eid_key = (if game.bot_empire_id == 1 { 2 } else { 1 }).to_string();
        let bot_score = req.scores[&bot_eid_key];
        let opp_score = req.scores[&opp_eid_key];
        let bot_planets = req.planets[&bot_eid_key];
        let opp_planets = req.planets[&opp_eid_key];
        let fault_count = req.fault_counts[&bot_eid_key];
        let opp_fault_count = req.fault_counts[&opp_eid_key];

        // Idempotent repeat check if game is already completed.
        if game.status == "completed" {
            let matches = game.winner_empire == req.winner_empire
                && game.final_year == req.final_year
                && game.forfeited == req.forfeited
                && game.bot_score == bot_score
                && game.opp_score == opp_score
                && game.bot_planets == bot_planets
                && game.opp_planets == opp_planets
                && game.fault_count == fault_count
                && game.opp_fault_count == opp_fault_count;
            if !matches {
                return Err(WorkerDbError::Conflict(
                    "Completed game result mismatch".to_string(),
                ));
            }
            let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
            let srow = tx
                .query_row(&sql, params![sid], Self::map_series_summary_row)
                .map_err(|e| WorkerDbError::Internal(format!("Reload series: {}", e)))?;
            tx.commit()
                .map_err(|e| WorkerDbError::Internal(format!("Commit tx: {}", e)))?;
            return Ok(srow);
        }

        // Delete any orphaned chunks left beyond final_year by a crashed earlier attempt.
        tx.execute(
            "DELETE FROM arena_turn_chunks WHERE series_id = ?1 AND game_index = ?2 AND end_year > ?3",
            params![sid, game_index as i64, req.final_year as i64],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Delete orphaned chunks: {}", e)))?;

        let fault_events_json = serde_json::to_string(&req.fault_events)
            .map_err(|e| WorkerDbError::Internal(format!("Serialize fault_events: {}", e)))?;
        let score_curve_json = serde_json::to_string(&req.score_curve)
            .map_err(|e| WorkerDbError::Internal(format!("Serialize score_curve: {}", e)))?;
        let summary = GameResultSummary {
            game_index,
            pair_index: game.pair_index,
            bot_empire_id: game.bot_empire_id,
            opp_prt: game.opp_prt.clone(),
            opp_label: game.opp_label.clone(),
            map_size: game.map_size.clone(),
            winner_empire: req.winner_empire,
            bot_score,
            opp_score,
            final_year: req.final_year,
            bot_planets,
            opp_planets,
            fault_count,
            forfeited: req.forfeited,
        };
        let summary_json = serde_json::to_string(&summary)
            .map_err(|e| WorkerDbError::Internal(format!("Serialize summary: {}", e)))?;

        tx.execute(
            "UPDATE arena_series_games
             SET status = 'completed', winner_empire = ?1, bot_score = ?2, opp_score = ?3,
                 final_year = ?4, bot_planets = ?5, opp_planets = ?6, fault_count = ?7,
                 opp_fault_count = ?8, forfeited = ?9, fault_events_json = ?10,
                 score_curve_json = ?11, summary_json = ?12, completed_at = datetime('now')
             WHERE series_id = ?13 AND game_index = ?14",
            params![
                req.winner_empire.map(|v| v as i64),
                bot_score as i64,
                opp_score as i64,
                req.final_year as i64,
                bot_planets as i64,
                opp_planets as i64,
                fault_count as i64,
                opp_fault_count as i64,
                if req.forfeited { 1 } else { 0 },
                fault_events_json,
                score_curve_json,
                summary_json,
                sid,
                game_index as i64,
            ],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Finalize worker game: {}", e)))?;

        let battles_json = serde_json::to_string(&req.battle_summaries)
            .map_err(|e| WorkerDbError::Internal(format!("Serialize battle_summaries: {}", e)))?;
        tx.execute(
            "INSERT OR REPLACE INTO arena_game_battle_summaries (series_id, game_index, battles_json)
             VALUES (?1, ?2, ?3)",
            params![sid, game_index as i64, battles_json],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Save battle_summaries: {}", e)))?;

        let srow = Self::update_partial_series_tx(&tx, sid).map_err(WorkerDbError::Internal)?;
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit game result: {}", e)))?;
        Ok(srow)
    }

    fn recent_league_opponents_tx(tx: &Connection, bot_id: i64) -> Result<BTreeSet<i64>, String> {
        let mut stmt = tx
            .prepare(
                "SELECT CASE WHEN bot_id = ?1 THEN opp_bot_id ELSE bot_id END AS opp
                 FROM arena_series
                 WHERE mode = 'league_1v1' AND status NOT IN ('cancelled', 'failed')
                   AND (bot_id = ?1 OR opp_bot_id = ?1)
                   AND opp_bot_id IS NOT NULL
                 ORDER BY id DESC
                 LIMIT ?2",
            )
            .map_err(|e| format!("Prepare recent opps: {}", e))?;
        let opps = stmt
            .query_map(params![bot_id, NO_REPEAT_WINDOW], |r| r.get::<_, i64>(0))
            .map_err(|e| format!("Query recent opps: {}", e))?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|e| format!("Read recent opp: {}", e))?;
        Ok(opps)
    }

    fn pending_league_count_tx(tx: &Connection, bot_id: i64) -> Result<i64, String> {
        tx.query_row(
            "SELECT COUNT(*) FROM arena_series
             WHERE mode = 'league_1v1' AND status IN ('queued', 'in_progress')
               AND (bot_id = ?1 OR opp_bot_id = ?1)",
            params![bot_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Count pending league series: {}", e))
    }

    fn total_league_count_tx(tx: &Connection, bot_id: i64) -> Result<i64, String> {
        tx.query_row(
            "SELECT COUNT(*) FROM arena_series
             WHERE mode = 'league_1v1' AND status NOT IN ('cancelled', 'failed')
               AND (bot_id = ?1 OR opp_bot_id = ?1)",
            params![bot_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Count total league series: {}", e))
    }

    fn played_house_anchors_tx(tx: &Connection, bot_id: i64) -> Result<BTreeSet<i64>, String> {
        let mut stmt = tx
            .prepare(
                "SELECT opp_bot_id
                 FROM arena_series
                 WHERE mode = 'league_1v1' AND status NOT IN ('cancelled', 'failed')
                   AND bot_id = ?1
                   AND opp_bot_kind = 'house_native'
                   AND opp_bot_id IS NOT NULL",
            )
            .map_err(|e| format!("Prepare played house anchors: {}", e))?;
        let opps = stmt
            .query_map(params![bot_id], |r| r.get::<_, i64>(0))
            .map_err(|e| format!("Query played house anchors: {}", e))?
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(|e| format!("Read played house anchor: {}", e))?;
        Ok(opps)
    }

    fn has_active_calibration_tx(tx: &Connection, bot_id: i64) -> Result<bool, String> {
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM arena_series WHERE bot_id = ?1 AND mode = 'calibration' AND status IN ('queued', 'in_progress'))",
            params![bot_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Check active calibration: {}", e))
    }

    fn schedule_league_pairings_tx(
        tx: &Connection,
        max_daily_worker_jobs: i64,
    ) -> Result<usize, String> {
        let mut queued_total: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_series WHERE runner = 'worker' AND status = 'queued'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count queued worker series: {}", e))?;
        let mut daily_jobs: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_jobs WHERE created_at >= datetime('now', '-24 hours')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Count daily worker jobs: {}", e))?;

        if queued_total >= GLOBAL_QUEUE_CAP || daily_jobs >= max_daily_worker_jobs {
            return Ok(0);
        }

        // Load all active wasm_v1 bots (ordered by RD desc) + all 7 house anchors.
        #[derive(Clone)]
        struct PoolBot {
            id: i64,
            user_id: i64,
            owner_username: String,
            name: String,
            prt: String,
            category: String,
            kind: String,
            rating: f64,
            rd: f64,
        }
        let mut stmt = tx
            .prepare(
                "SELECT id, user_id, owner_username, name, prt, category, kind, rating_1v1, rd_1v1
                 FROM arena_bots
                 WHERE status = 'active' AND kind IN ('wasm_v1', 'house_native')
                 ORDER BY rd_1v1 DESC, id ASC",
            )
            .map_err(|e| format!("Prepare league pool: {}", e))?;
        let pool: Vec<PoolBot> = stmt
            .query_map([], |r| {
                Ok(PoolBot {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    owner_username: r.get(2)?,
                    name: r.get(3)?,
                    prt: r.get(4)?,
                    category: r.get(5)?,
                    kind: r.get(6)?,
                    rating: r.get(7)?,
                    rd: r.get(8)?,
                })
            })
            .map_err(|e| format!("Query league pool: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read league pool bot: {}", e))?;
        drop(stmt);

        let mut scheduled = 0usize;
        let mut local_pending: BTreeMap<i64, i64> = BTreeMap::new();
        let mut local_total: BTreeMap<i64, i64> = BTreeMap::new();
        let mut local_in_cal: BTreeMap<i64, bool> = BTreeMap::new();
        let mut local_recent: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
        let mut local_house_played: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();

        let candidates: Vec<PoolBot> = pool
            .iter()
            .filter(|b| b.kind == "wasm_v1" && b.rd >= PROVISIONAL_RD_THRESHOLD)
            .cloned()
            .collect();

        for cand in candidates {
            if scheduled >= MAX_LEAGUE_PAIRINGS_PER_EVENT
                || queued_total >= GLOBAL_QUEUE_CAP
                || daily_jobs >= max_daily_worker_jobs
            {
                break;
            }
            let in_cal = match local_in_cal.get(&cand.id).copied() {
                Some(v) => v,
                None => {
                    let v = Self::has_active_calibration_tx(tx, cand.id)?;
                    local_in_cal.insert(cand.id, v);
                    v
                }
            };
            if in_cal {
                continue;
            }
            let total_played = match local_total.get(&cand.id).copied() {
                Some(v) => v,
                None => {
                    let v = Self::total_league_count_tx(tx, cand.id)?;
                    local_total.insert(cand.id, v);
                    v
                }
            };
            if total_played >= MAX_AUTO_LEAGUE_SERIES_PER_BOT {
                continue;
            }
            let pend = match local_pending.get(&cand.id).copied() {
                Some(v) => v,
                None => {
                    let v = Self::pending_league_count_tx(tx, cand.id)?;
                    local_pending.insert(cand.id, v);
                    v
                }
            };
            if pend >= MAX_PENDING_LEAGUE_PER_BOT {
                continue;
            }
            let recent = match local_recent.get(&cand.id) {
                Some(s) => s.clone(),
                None => {
                    let s = Self::recent_league_opponents_tx(tx, cand.id)?;
                    local_recent.insert(cand.id, s.clone());
                    s
                }
            };
            let house_played = match local_house_played.get(&cand.id) {
                Some(s) => s.clone(),
                None => {
                    let s = Self::played_house_anchors_tx(tx, cand.id)?;
                    local_house_played.insert(cand.id, s.clone());
                    s
                }
            };

            // Choose closest rating weighted by RD; same-owner bots ARE allowed.
            // Never rematch the same static house_native anchor in automatic league placement.
            let mut best_opp: Option<(f64, PoolBot)> = None;
            for opp in &pool {
                if opp.id == cand.id || recent.contains(&opp.id) {
                    continue;
                }
                if opp.kind == "house_native" && house_played.contains(&opp.id) {
                    continue;
                }
                if opp.kind == "wasm_v1" {
                    let o_cal = match local_in_cal.get(&opp.id).copied() {
                        Some(v) => v,
                        None => {
                            let v = Self::has_active_calibration_tx(tx, opp.id)?;
                            local_in_cal.insert(opp.id, v);
                            v
                        }
                    };
                    if o_cal {
                        continue;
                    }
                    let o_pend = match local_pending.get(&opp.id).copied() {
                        Some(v) => v,
                        None => {
                            let v = Self::pending_league_count_tx(tx, opp.id)?;
                            local_pending.insert(opp.id, v);
                            v
                        }
                    };
                    if o_pend >= MAX_PENDING_LEAGUE_PER_BOT {
                        continue;
                    }
                    let o_recent = match local_recent.get(&opp.id) {
                        Some(s) => s.clone(),
                        None => {
                            let s = Self::recent_league_opponents_tx(tx, opp.id)?;
                            local_recent.insert(opp.id, s.clone());
                            s
                        }
                    };
                    if o_recent.contains(&cand.id) {
                        continue;
                    }
                }
                let score = (cand.rating - opp.rating).abs() - 0.5 * opp.rd;
                if best_opp.as_ref().is_none_or(|(best_s, _)| score < *best_s) {
                    best_opp = Some((score, opp.clone()));
                }
            }

            let Some((_s, opp)) = best_opp else {
                continue;
            };

            // 2 mirrored pairs (4 games): Pair 0 Small (96), Pair 1 Medium (160).
            tx.execute(
                "INSERT INTO arena_series
                 (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, runner, status, ranked, games_total,
                  opp_bot_id, opp_bot_name, opp_bot_owner_username, opp_bot_prt, opp_bot_kind, max_turns)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'silver', 'league_1v1', 'worker', 'queued', 1, 4,
                         ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    cand.id,
                    cand.user_id,
                    cand.name,
                    cand.prt,
                    cand.category,
                    opp.id,
                    opp.name,
                    opp.owner_username,
                    opp.prt,
                    opp.kind,
                    DEFAULT_MAX_ARENA_TURNS as i64,
                ],
            )
            .map_err(|e| format!("Insert league series: {}", e))?;
            let sid = tx.last_insert_rowid();
            let (opp_diff, opp_cheese) = if opp.kind == "house_native" {
                let anchor = house_anchor_by_name(&opp.name);
                (
                    anchor.map(|a| a.difficulty.to_string()),
                    anchor.and_then(|a| a.cheese.map(|c| c.to_string())),
                )
            } else {
                (None, None)
            };
            let maps = [("small", 96i64), ("medium", 160i64)];
            for (pair_idx, (map_size, num_planets)) in maps.iter().enumerate() {
                let pair_seed: u64 = OsRng.gen();
                for seat in 0..2 {
                    let gi = pair_idx * 2 + seat;
                    let bot_eid = if seat == 0 { 1i64 } else { 2i64 };
                    tx.execute(
                        "INSERT INTO arena_series_games
                         (series_id, game_index, pair_index, seed, bot_empire_id, opp_prt, opp_label, map_size, num_planets, opp_difficulty, opp_cheese, status)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending')",
                        params![
                            sid,
                            gi as i64,
                            pair_idx as i64,
                            pair_seed as i64,
                            bot_eid,
                            opp.prt,
                            opp.name,
                            map_size,
                            num_planets,
                            opp_diff,
                            opp_cheese,
                        ],
                    )
                    .map_err(|e| format!("Insert league game: {}", e))?;
                }
            }
            let payload = serde_json::json!({ "series_id": sid }).to_string();
            tx.execute(
                "INSERT INTO arena_jobs (kind, priority, status, series_id, bot_id, payload_json)
                 VALUES ('run_series', ?1, 'pending', ?2, ?3, ?4)",
                params![PRIORITY_LEAGUE_1V1, sid, cand.id, payload],
            )
            .map_err(|e| format!("Insert league job: {}", e))?;

            *local_pending.entry(cand.id).or_insert(0) += 1;
            *local_total.entry(cand.id).or_insert(0) += 1;
            local_recent.entry(cand.id).or_default().insert(opp.id);
            if opp.kind == "house_native" {
                local_house_played.entry(cand.id).or_default().insert(opp.id);
            } else if opp.kind == "wasm_v1" {
                // Only mutate already-cached entries for opp; uncached entries will read the
                // just-inserted row directly from `tx` without clobbering prior DB history.
                if let Some(v) = local_pending.get_mut(&opp.id) {
                    *v += 1;
                }
                if let Some(v) = local_total.get_mut(&opp.id) {
                    *v += 1;
                }
                if let Some(s) = local_recent.get_mut(&opp.id) {
                    s.insert(cand.id);
                }
            }
            queued_total += 1;
            daily_jobs += 1;
            scheduled += 1;
        }
        Ok(scheduled)
    }

    pub fn complete_worker_job(
        &self,
        job_id: i64,
        lease_token: &str,
        max_daily_worker_jobs: i64,
    ) -> Result<ArenaSeriesSummaryRow, WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        let job_info: Option<(String, String, Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT kind, status, lease_token, series_id FROM arena_jobs WHERE id = ?1",
                params![job_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Lookup job: {}", e)))?;
        let Some((kind, status, tok, sid_opt)) = job_info else {
            return Err(WorkerDbError::NotFound("Job not found".to_string()));
        };
        if kind != "run_series" {
            return Err(WorkerDbError::BadRequest("Job is not run_series".to_string()));
        }
        let sid = sid_opt.ok_or_else(|| WorkerDbError::Internal("Job missing series_id".to_string()))?;

        // Idempotent retry when already completed by the same lease_token.
        if status == "done" && Self::lease_matches(tok.as_deref(), lease_token) {
            let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
            let srow = tx
                .query_row(&sql, params![sid], Self::map_series_summary_row)
                .map_err(|e| WorkerDbError::Internal(format!("Reload series: {}", e)))?;
            tx.commit()
                .map_err(|e| WorkerDbError::Internal(format!("Commit tx: {}", e)))?;
            return Ok(srow);
        }
        if status != "leased" || !Self::lease_matches(tok.as_deref(), lease_token) {
            return Err(WorkerDbError::LeaseLost(
                "Job lease expired or superseded".to_string(),
            ));
        }

        let games = Self::load_games_for_series_conn(&tx, sid).map_err(WorkerDbError::Internal)?;
        if games.is_empty() || games.iter().any(|g| g.status != "completed") {
            return Err(WorkerDbError::Conflict(
                "Not all games in series are completed".to_string(),
            ));
        }

        let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
        let srow = tx
            .query_row(&sql, params![sid], Self::map_series_summary_row)
            .map_err(|e| WorkerDbError::Internal(format!("Load series: {}", e)))?;

        let (a_kind, cur_tier_str, best_tier_str, a_rating_v, a_rd_v, a_vol_v, best_score, best_margin): (
            String, String, String, f64, f64, f64, f64, f64,
        ) = tx
            .query_row(
                "SELECT kind, current_tier, best_tier, rating_1v1, rd_1v1, vol_1v1, best_series_score, best_margin FROM arena_bots WHERE id = ?1",
                params![srow.bot_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .map_err(|e| WorkerDbError::Internal(format!("Load bot A: {}", e)))?;

        let mut next_a = Glicko2Rating {
            rating: a_rating_v,
            rd: a_rd_v,
            vol: a_vol_v,
        };
        let a_before = a_rating_v;
        let mut opp_before: Option<f64> = None;
        let mut opp_after: Option<f64> = None;
        let mut promo_s: Option<String> = None;
        let mut demo_s: Option<String> = None;
        let mut next_tier_str = cur_tier_str.clone();
        let mut next_best_tier_str = best_tier_str.clone();
        let mut next_best_score = best_score;
        let mut next_best_margin = best_margin;
        let mut a_series_inc = 0i64;

        if srow.mode == "league_1v1" {
            let opp_id = srow
                .opponent
                .as_ref()
                .map(|o| o.bot_id)
                .ok_or_else(|| WorkerDbError::Internal("League series missing opp_bot_id".to_string()))?;
            let (b_kind, b_rating_v, b_rd_v, b_vol_v): (String, f64, f64, f64) = tx
                .query_row(
                    "SELECT kind, rating_1v1, rd_1v1, vol_1v1 FROM arena_bots WHERE id = ?1",
                    params![opp_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|e| WorkerDbError::Internal(format!("Load bot B: {}", e)))?;
            let pre_a = next_a;
            let pre_b = Glicko2Rating {
                rating: b_rating_v,
                rd: b_rd_v,
                vol: b_vol_v,
            };
            opp_before = Some(b_rating_v);
            let pair_scores = compute_league_pair_scores(&games);
            let a_results: Vec<(Glicko2Rating, f64)> =
                pair_scores.iter().map(|&s| (pre_b, s)).collect();
            let b_results: Vec<(Glicko2Rating, f64)> =
                pair_scores.iter().map(|&s| (pre_a, 1.0 - s)).collect();
            if a_kind != "house_native" {
                next_a.update(&a_results);
                a_series_inc = 1;
            }
            if b_kind != "house_native" {
                let mut next_b = pre_b;
                next_b.update(&b_results);
                opp_after = Some(next_b.rating);
                tx.execute(
                    "UPDATE arena_bots SET rating_1v1 = ?1, rd_1v1 = ?2, vol_1v1 = ?3, series_played = series_played + 1, updated_at = datetime('now') WHERE id = ?4",
                    params![next_b.rating, next_b.rd, next_b.vol, opp_id],
                )
                .map_err(|e| WorkerDbError::Internal(format!("Update bot B rating: {}", e)))?;
            } else {
                opp_after = Some(b_rating_v);
            }
        } else if srow.mode == "calibration" {
            let (_agg, glicko_pairs) = compute_pair_glicko_results(&games, false);
            next_a.update(&glicko_pairs);
            a_series_inc = 1;
        } else if srow.ranked {
            let cur_tier = GauntletTier::parse(&cur_tier_str)
                .ok_or_else(|| WorkerDbError::Internal("Corrupt current_tier".to_string()))?;
            let best_tier = GauntletTier::parse(&best_tier_str)
                .ok_or_else(|| WorkerDbError::Internal("Corrupt best_tier".to_string()))?;
            let series_tier = GauntletTier::parse(&srow.tier)
                .ok_or_else(|| WorkerDbError::Internal("Corrupt series tier".to_string()))?;
            let (agg, glicko_pairs) = compute_pair_glicko_results(&games, false);
            next_a.update(&glicko_pairs);
            let (nt, pt, dt) = if series_tier == cur_tier {
                evaluate_tier_change(cur_tier, agg.score_a)
            } else {
                (cur_tier, None, None)
            };
            let nbt = if nt.rank() > best_tier.rank() {
                nt
            } else {
                best_tier
            };
            next_tier_str = nt.as_str().to_string();
            next_best_tier_str = nbt.as_str().to_string();
            promo_s = pt.map(|t| t.as_str().to_string());
            demo_s = dt.map(|t| t.as_str().to_string());
            if agg.score_a > next_best_score {
                next_best_score = agg.score_a;
            }
            if agg.mean_margin > next_best_margin {
                next_best_margin = agg.mean_margin;
            }
            a_series_inc = 1;
        }

        let (rb_opt, ra_opt) = if srow.ranked || srow.mode == "calibration" || srow.mode == "league_1v1" {
            (Some(a_before), Some(next_a.rating))
        } else {
            (None, None)
        };

        tx.execute(
            "UPDATE arena_bots
             SET current_tier = ?1, best_tier = ?2, rating_1v1 = ?3, rd_1v1 = ?4, vol_1v1 = ?5,
                 series_played = series_played + ?6, best_series_score = ?7, best_margin = ?8,
                 updated_at = datetime('now')
             WHERE id = ?9",
            params![
                next_tier_str,
                next_best_tier_str,
                next_a.rating,
                next_a.rd,
                next_a.vol,
                a_series_inc,
                next_best_score,
                next_best_margin,
                srow.bot_id,
            ],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Update bot A: {}", e)))?;

        tx.execute(
            "UPDATE arena_series
             SET status = 'completed', promoted_to = ?1, demoted_to = ?2,
                 rating_before = ?3, rating_after = ?4,
                 opp_rating_before = ?5, opp_rating_after = ?6,
                 completed_at = datetime('now'), updated_at = datetime('now')
             WHERE id = ?7",
            params![promo_s, demo_s, rb_opt, ra_opt, opp_before, opp_after, sid],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Complete worker series: {}", e)))?;

        tx.execute(
            "UPDATE arena_jobs SET status = 'done', lease_expires_at = NULL, updated_at = datetime('now') WHERE id = ?1",
            params![job_id],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Complete worker job: {}", e)))?;

        if srow.mode == "calibration" || srow.mode == "league_1v1" {
            let _ = Self::schedule_league_pairings_tx(&tx, max_daily_worker_jobs)
                .map_err(WorkerDbError::Internal)?;
        }

        Self::purge_retired_blob_if_idle_tx(&tx, srow.bot_id).map_err(WorkerDbError::Internal)?;
        if let Some(ref opp) = srow.opponent {
            Self::purge_retired_blob_if_idle_tx(&tx, opp.bot_id)
                .map_err(WorkerDbError::Internal)?;
        }

        let updated = tx
            .query_row(&sql, params![sid], Self::map_series_summary_row)
            .map_err(|e| WorkerDbError::Internal(format!("Reload completed series: {}", e)))?;
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit complete_worker_job: {}", e)))?;
        Ok(updated)
    }

    pub fn fail_worker_job(
        &self,
        job_id: i64,
        lease_token: &str,
        code: WorkerFailCode,
        retryable: bool,
    ) -> Result<String, WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        let (_st, sid_opt, bid_opt, attempt) = Self::verify_active_lease_tx(&tx, job_id, lease_token)?;
        let kind: String = tx
            .query_row(
                "SELECT kind FROM arena_jobs WHERE id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Load job kind: {}", e)))?;
        let code_s = format!("{:?}", code);
        if Self::cancel_retired_validation_if_applicable_tx(&tx, job_id, &kind, bid_opt)
            .map_err(WorkerDbError::Internal)?
        {
            tx.commit()
                .map_err(|e| WorkerDbError::Internal(format!("Commit fail_worker_job: {}", e)))?;
            return Ok("cancelled".to_string());
        }
        let next_status = if retryable && attempt < MAX_JOB_ATTEMPTS {
            tx.execute(
                "UPDATE arena_jobs SET status = 'pending', lease_token = NULL, claimed_by = NULL, lease_expires_at = NULL, fail_code = ?1, updated_at = datetime('now') WHERE id = ?2",
                params![code_s, job_id],
            )
            .map_err(|e| WorkerDbError::Internal(format!("Requeue job: {}", e)))?;
            "pending"
        } else {
            Self::fail_job_terminal_tx(&tx, job_id, &kind, sid_opt, bid_opt, &code_s)
                .map_err(WorkerDbError::Internal)?;
            "failed"
        };
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit fail_worker_job: {}", e)))?;
        Ok(next_status.to_string())
    }

    pub fn has_pending_worker_jobs(&self) -> bool {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM arena_jobs WHERE status = 'pending')",
            [],
            |r| r.get::<_, i64>(0),
        )
        .is_ok_and(|v| v != 0)
    }

    pub fn list_playable_wasm_bots(&self) -> Result<Vec<PlayableWasmBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT b.id, b.name, b.version, COALESCE(b.lineage_id, b.id), b.owner_username,
                        b.prt, b.category, b.current_tier, b.rating_1v1, b.rd_1v1
                 FROM arena_bots b
                 INNER JOIN arena_bot_artifacts a ON a.bot_id = b.id
                 WHERE b.kind = 'wasm_v1' AND b.status = 'active' AND a.wasm_blob_zst IS NOT NULL
                 ORDER BY b.rating_1v1 DESC, b.id ASC",
            )
            .map_err(|e| format!("Prepare playable wasm bots: {}", e))?;
        let rows = stmt
            .query_map([], |r| {
                let rd: f64 = r.get(9)?;
                Ok(PlayableWasmBotRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    version: r.get(2)?,
                    lineage_id: r.get(3)?,
                    owner_username: r.get(4)?,
                    prt: r.get(5)?,
                    category: r.get(6)?,
                    current_tier: r.get(7)?,
                    rating_1v1: r.get(8)?,
                    rd_1v1: rd,
                    provisional: rd >= PROVISIONAL_RD_THRESHOLD,
                })
            })
            .map_err(|e| format!("Query playable wasm bots: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read playable wasm bot row: {}", e))?;
        Ok(rows)
    }

    pub fn get_playable_wasm_bot(&self, bot_id: i64) -> Result<Option<PlayableWasmBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT b.id, b.name, b.version, COALESCE(b.lineage_id, b.id), b.owner_username,
                    b.prt, b.category, b.current_tier, b.rating_1v1, b.rd_1v1
             FROM arena_bots b
             INNER JOIN arena_bot_artifacts a ON a.bot_id = b.id
             WHERE b.id = ?1 AND b.kind = 'wasm_v1' AND b.status = 'active' AND a.wasm_blob_zst IS NOT NULL",
            params![bot_id],
            |r| {
                let rd: f64 = r.get(9)?;
                Ok(PlayableWasmBotRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    version: r.get(2)?,
                    lineage_id: r.get(3)?,
                    owner_username: r.get(4)?,
                    prt: r.get(5)?,
                    category: r.get(6)?,
                    current_tier: r.get(7)?,
                    rating_1v1: r.get(8)?,
                    rd_1v1: rd,
                    provisional: rd >= PROVISIONAL_RD_THRESHOLD,
                })
            },
        )
        .optional()
        .map_err(|e| format!("Get playable wasm bot {}: {}", bot_id, e))
    }

    pub fn resolve_playable_wasm_bot(
        &self,
        bot_id: i64,
        lineage_id: Option<i64>,
        expected_prt: &str,
    ) -> Result<ResolvedWasmBot, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let exact: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT b.id, b.name, a.wasm_sha256
                 FROM arena_bots b
                 INNER JOIN arena_bot_artifacts a ON a.bot_id = b.id
                 WHERE b.id = ?1 AND b.kind = 'wasm_v1' AND b.status = 'active' AND a.wasm_blob_zst IS NOT NULL",
                params![bot_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Resolve exact wasm bot {}: {}", bot_id, e))?;
        if let Some((id, name, sha)) = exact {
            return Ok(ResolvedWasmBot::Exact {
                bot_id: id,
                name,
                wasm_sha256: sha,
            });
        }
        let lin_id = match lineage_id {
            Some(l) => Some(l),
            None => conn
                .query_row(
                    "SELECT COALESCE(lineage_id, id) FROM arena_bots WHERE id = ?1",
                    params![bot_id],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(|e| format!("Lookup bot lineage {}: {}", bot_id, e))?,
        };
        if let Some(lid) = lin_id {
            let upgraded: Option<(i64, String, i64, String)> = conn
                .query_row(
                    "SELECT b.id, b.name, b.version, a.wasm_sha256
                     FROM arena_bots b
                     INNER JOIN arena_bot_artifacts a ON a.bot_id = b.id
                     WHERE COALESCE(b.lineage_id, b.id) = ?1
                       AND b.kind = 'wasm_v1' AND b.status = 'active'
                       AND b.prt = ?2 AND a.wasm_blob_zst IS NOT NULL
                     ORDER BY b.version DESC, b.id DESC
                     LIMIT 1",
                    params![lid, expected_prt],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| format!("Resolve lineage wasm bot {}: {}", lid, e))?;
            if let Some((id, name, version, sha)) = upgraded {
                return Ok(ResolvedWasmBot::UpgradedLineage {
                    bot_id: id,
                    name,
                    version,
                    wasm_sha256: sha,
                });
            }
        }
        Ok(ResolvedWasmBot::Unavailable)
    }

    pub fn enqueue_human_turn_job(
        &self,
        user_id: i64,
        envelope: &HumanTurnEnvelope,
        max_daily_human_turns: i64,
    ) -> Result<i64, WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        Self::sweep_expired_leases_tx(&tx).map_err(WorkerDbError::Internal)?;

        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM arena_jobs
                 WHERE kind = 'human_turn' AND status IN ('pending', 'leased')
                   AND json_extract(payload_json, '$.worker.game_id') = ?1
                   AND json_extract(payload_json, '$.worker.turn_id') = ?2
                 ORDER BY id DESC LIMIT 1",
                params![envelope.worker.game_id, envelope.worker.turn_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| WorkerDbError::Internal(format!("Check duplicate human_turn: {}", e)))?;
        if let Some(jid) = existing {
            tx.commit()
                .map_err(|e| WorkerDbError::Internal(format!("Commit dup human_turn: {}", e)))?;
            return Ok(jid);
        }

        let user_active: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_jobs
                 WHERE kind = 'human_turn' AND status IN ('pending', 'leased')
                   AND json_extract(payload_json, '$.viewer_user_id') = ?1",
                params![user_id],
                |r| r.get(0),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Count user human_turns: {}", e)))?;
        if user_active >= MAX_ACTIVE_HUMAN_TURNS_PER_USER {
            return Err(WorkerDbError::Conflict(
                "Too many active WASM bot turns in flight for your account; wait for one to finish."
                    .to_string(),
            ));
        }

        let daily_cnt: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM arena_jobs
                 WHERE kind = 'human_turn' AND created_at >= datetime('now', '-24 hours')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Count daily human_turns: {}", e)))?;
        if daily_cnt >= max_daily_human_turns {
            return Err(WorkerDbError::Conflict(
                "Daily WASM bot turn quota reached; try again later.".to_string(),
            ));
        }

        let payload_json = serde_json::to_string(envelope)
            .map_err(|e| WorkerDbError::Internal(format!("Serialize human_turn envelope: {}", e)))?;
        tx.execute(
            "INSERT INTO arena_jobs (kind, priority, status, series_id, bot_id, payload_json)
             VALUES ('human_turn', ?1, 'pending', NULL, NULL, ?2)",
            params![PRIORITY_HUMAN_TURN, payload_json],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Insert human_turn job: {}", e)))?;
        let job_id = tx.last_insert_rowid();
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit enqueue human_turn: {}", e)))?;
        Ok(job_id)
    }

    pub fn get_human_turn_job_status(
        &self,
        game_id: i64,
        turn_id: i64,
    ) -> Result<Option<(String, Option<String>)>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT status, fail_code FROM arena_jobs
                 WHERE kind = 'human_turn'
                   AND json_extract(payload_json, '$.worker.game_id') = ?1
                   AND json_extract(payload_json, '$.worker.turn_id') = ?2
                 ORDER BY id DESC LIMIT 1",
                params![game_id, turn_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Query human_turn status: {}", e))?;
        Ok(row.map(|(st, fc)| {
            let mapped = match st.as_str() {
                "leased" => "running",
                "done" => "completed",
                other => other,
            };
            (mapped.to_string(), fc)
        }))
    }

    pub fn load_leased_human_turn_envelope(
        &self,
        job_id: i64,
        lease_token: &str,
    ) -> Result<HumanTurnEnvelope, WorkerDbError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let _ = Self::verify_active_lease_tx(&conn, job_id, lease_token)?;
        let (kind, payload_json): (String, String) = conn
            .query_row(
                "SELECT kind, payload_json FROM arena_jobs WHERE id = ?1",
                params![job_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| WorkerDbError::Internal(format!("Load human_turn job: {}", e)))?;
        if kind != "human_turn" {
            return Err(WorkerDbError::BadRequest("Job is not human_turn".to_string()));
        }
        serde_json::from_str(&payload_json)
            .map_err(|e| WorkerDbError::Internal(format!("Parse human_turn envelope: {}", e)))
    }

    pub fn complete_human_turn_job(
        &self,
        job_id: i64,
        lease_token: &str,
    ) -> Result<(), WorkerDbError> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn
            .transaction()
            .map_err(|e| WorkerDbError::Internal(format!("Begin tx: {}", e)))?;
        let _ = Self::verify_active_lease_tx(&tx, job_id, lease_token)?;
        tx.execute(
            "UPDATE arena_jobs SET status = 'done', lease_expires_at = NULL, updated_at = datetime('now') WHERE id = ?1",
            params![job_id],
        )
        .map_err(|e| WorkerDbError::Internal(format!("Complete human_turn job: {}", e)))?;
        tx.commit()
            .map_err(|e| WorkerDbError::Internal(format!("Commit complete_human_turn_job: {}", e)))?;
        Ok(())
    }

    pub fn lookup_human_turn_target(&self, job_id: i64) -> Option<(i64, i64)> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT json_extract(payload_json, '$.worker.game_id'),
                    json_extract(payload_json, '$.worker.turn_id')
             FROM arena_jobs
             WHERE id = ?1 AND kind = 'human_turn'",
            params![job_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
    }
}
