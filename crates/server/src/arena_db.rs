use arena_core::{
    evaluate_tier_change, mirrored_pair_score, summarize_series_games, ArenaScorePoint,
    ArenaTurnRecord, BotCategory, GameResultSummary, GauntletTier, Glicko2Rating,
    SeriesScoreSummary, TURN_CHUNK_SIZE,
};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;

const MAX_REMOTE_BOTS_PER_USER: i64 = 20;
const LEADERBOARD_LIMIT: i64 = 200;

pub struct ArenaDb {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaBotRow {
    pub id: i64,
    pub user_id: i64,
    pub owner_username: String,
    pub name: String,
    pub version: i64,
    pub kind: String,
    pub category: String,
    pub prt: String,
    pub current_tier: String,
    pub best_tier: String,
    pub status: String,
    pub reject_code: Option<String>,
    pub rating_1v1: f64,
    pub rd_1v1: f64,
    pub series_played: i64,
    pub best_series_score: f64,
    pub best_margin: f64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub active_series: Option<ArenaSeriesSummaryRow>,
    #[serde(default)]
    pub latest_series: Option<ArenaSeriesSummaryRow>,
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
    pub opp_difficulty: String,
    pub opp_cheese: Option<String>,
    pub status: String,
    pub winner_empire: Option<u32>,
    pub bot_score: u64,
    pub opp_score: u64,
    pub final_year: u32,
    pub bot_planets: u32,
    pub opp_planets: u32,
    pub fault_count: u32,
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
    pub opp_difficulty: String,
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

fn anchor_rating_for_game(opp_difficulty: &str, opp_cheese: Option<&str>) -> Glicko2Rating {
    let rating = match opp_cheese {
        Some("FrigateRush") | Some("PacketSpam") => 1650.0,
        Some("EcoTurtle") | Some("MineWall") => 1600.0,
        _ => match opp_difficulty {
            "Expert" => 1800.0,
            "Hard" => 1500.0,
            _ => 1200.0,
        },
    };
    Glicko2Rating {
        rating,
        rd: 30.0,
        vol: 0.06,
    }
}

fn compute_pair_glicko_results(
    games: &[ArenaGameRow],
    treat_incomplete_as_forfeit: bool,
) -> (SeriesScoreSummary, Vec<(Glicko2Rating, f64)>) {
    let mut entries: Vec<(GameResultSummary, bool)> = Vec::with_capacity(games.len());
    let mut pair_anchor: BTreeMap<usize, Glicko2Rating> = BTreeMap::new();
    for g in games {
        pair_anchor
            .entry(g.pair_index)
            .or_insert_with(|| anchor_rating_for_game(&g.opp_difficulty, g.opp_cheese.as_deref()));
        if g.status == "completed" {
            entries.push((
                GameResultSummary {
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
                },
                false,
            ));
        } else if treat_incomplete_as_forfeit {
            let opp_eid = if g.bot_empire_id == 1 { 2 } else { 1 };
            entries.push((
                GameResultSummary {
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
                },
                true,
            ));
        }
    }
    let summaries: Vec<GameResultSummary> = entries.iter().map(|(s, _)| s.clone()).collect();
    let mut agg = summarize_series_games(&summaries);

    let outcome_score = |g: &GameResultSummary| -> f64 {
        match g.winner_empire {
            Some(w) if w == g.bot_empire_id => 1.0,
            Some(_) => 0.0,
            None => 0.5,
        }
    };

    let mut by_pair: BTreeMap<usize, Vec<&(GameResultSummary, bool)>> = BTreeMap::new();
    for entry in &entries {
        by_pair.entry(entry.0.pair_index).or_default().push(entry);
    }
    let mut glicko_results = Vec::with_capacity(by_pair.len());
    let mut weighted_points = 0.0;
    let mut total_weight = 0.0;
    for (pair_idx, pair) in by_pair {
        let anchor = pair_anchor
            .get(&pair_idx)
            .copied()
            .unwrap_or_else(|| anchor_rating_for_game("Standard", None));
        let has_forfeit = pair.iter().any(|(_, forfeited)| *forfeited);
        let (score, weight) = if pair.len() >= 2 {
            // Never award the >= 0.25 combined-margin split bonus when either game was forfeited.
            let s = if has_forfeit {
                0.5 * (outcome_score(&pair[0].0) + outcome_score(&pair[1].0))
            } else {
                mirrored_pair_score(&pair[0].0, &pair[1].0)
            };
            (s, 1.0)
        } else {
            (outcome_score(&pair[0].0), 0.5)
        };
        weighted_points += score * weight;
        total_weight += weight;
        glicko_results.push((anchor, score));
    }
    if total_weight > 0.0 {
        agg.score_a = weighted_points / total_weight;
    }
    (agg, glicko_results)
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
                kind TEXT NOT NULL,
                category TEXT NOT NULL,
                prt TEXT NOT NULL,
                current_tier TEXT NOT NULL DEFAULT 'silver',
                best_tier TEXT NOT NULL DEFAULT 'silver',
                status TEXT NOT NULL DEFAULT 'active',
                reject_code TEXT,
                rating_1v1 REAL NOT NULL DEFAULT 1500.0,
                rd_1v1 REAL NOT NULL DEFAULT 350.0,
                vol_1v1 REAL NOT NULL DEFAULT 0.06,
                series_played INTEGER NOT NULL DEFAULT 0,
                best_series_score REAL NOT NULL DEFAULT 0.0,
                best_margin REAL NOT NULL DEFAULT 0.0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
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
                max_turns INTEGER NOT NULL DEFAULT 220,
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
                opp_difficulty TEXT NOT NULL,
                opp_cheese TEXT,
                status TEXT NOT NULL,
                winner_empire INTEGER,
                bot_score INTEGER NOT NULL DEFAULT 0,
                opp_score INTEGER NOT NULL DEFAULT 0,
                final_year INTEGER NOT NULL DEFAULT 2400,
                bot_planets INTEGER NOT NULL DEFAULT 0,
                opp_planets INTEGER NOT NULL DEFAULT 0,
                fault_count INTEGER NOT NULL DEFAULT 0,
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

            CREATE INDEX IF NOT EXISTS idx_arena_series_bot ON arena_series(bot_id, id DESC);
            CREATE INDEX IF NOT EXISTS idx_arena_series_user_status ON arena_series(user_id, status);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_arena_series_one_active_per_user
                ON arena_series(user_id) WHERE status = 'in_progress';
            CREATE INDEX IF NOT EXISTS idx_arena_chunks_series ON arena_turn_chunks(series_id);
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
        let anchors: [(&str, &str, &str, f64); 7] = [
            ("House Standard (Joat)", "Joat", "bronze", 1200.0),
            ("House Hard (Joat)", "Joat", "silver", 1500.0),
            ("House Expert (Wm)", "Wm", "gold", 1800.0),
            ("House Cheese: Frigate Rush", "Wm", "gold", 1650.0),
            ("House Cheese: Eco Turtle", "Ca", "gold", 1600.0),
            ("House Cheese: Packet Spam", "Pp", "gold", 1650.0),
            ("House Cheese: Mine Wall", "Sd", "gold", 1600.0),
        ];
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        for (name, prt, tier, rating) in anchors {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM arena_bots WHERE user_id = 0 AND kind = 'house_native' AND name = ?1",
                    params![name],
                    |r| r.get(0),
                )
                .map_err(|e| format!("Check house anchor: {}", e))?;
            if exists == 0 {
                conn.execute(
                    "INSERT INTO arena_bots (user_id, owner_username, name, version, kind, category, prt, current_tier, best_tier, status, rating_1v1, rd_1v1)
                     VALUES (0, 'Gaseous Orbs', ?1, 1, 'house_native', 'algorithmic', ?2, ?3, ?3, 'active', ?4, 30.0)",
                    params![name, prt, tier, rating],
                )
                .map_err(|e| format!("Seed house anchor {}: {}", name, e))?;
            }
        }
        Ok(())
    }

    fn map_bot_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ArenaBotRow> {
        Ok(ArenaBotRow {
            id: r.get(0)?,
            user_id: r.get(1)?,
            owner_username: r.get(2)?,
            name: r.get(3)?,
            version: r.get(4)?,
            kind: r.get(5)?,
            category: r.get(6)?,
            prt: r.get(7)?,
            current_tier: r.get(8)?,
            best_tier: r.get(9)?,
            status: r.get(10)?,
            reject_code: r.get(11)?,
            rating_1v1: r.get(12)?,
            rd_1v1: r.get(13)?,
            series_played: r.get(14)?,
            best_series_score: r.get(15)?,
            best_margin: r.get(16)?,
            created_at: r.get(17)?,
            updated_at: r.get(18)?,
            active_series: None,
            latest_series: None,
        })
    }

    fn map_series_summary_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ArenaSeriesSummaryRow> {
        let ranked_i: i64 = r.get(9)?;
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
            ranked: ranked_i != 0,
            status: r.get(10)?,
            games_total: r.get::<_, i64>(11)?.max(0) as usize,
            games_completed: r.get::<_, i64>(12)?.max(0) as usize,
            bot_wins: r.get::<_, i64>(13)?.max(0) as u32,
            bot_losses: r.get::<_, i64>(14)?.max(0) as u32,
            draws: r.get::<_, i64>(15)?.max(0) as u32,
            score_a: r.get(16)?,
            mean_margin: r.get(17)?,
            promoted_to: r.get(18)?,
            demoted_to: r.get(19)?,
            max_turns: r.get::<_, i64>(20)?.max(1) as u32,
            started_at: r.get(21)?,
            completed_at: r.get(22)?,
            updated_at: r.get(23)?,
        })
    }

    const BOT_SELECT: &'static str =
        "SELECT id, user_id, owner_username, name, version, kind, category, prt, current_tier, best_tier, status, reject_code, rating_1v1, rd_1v1, series_played, best_series_score, best_margin, created_at, updated_at FROM arena_bots";

    const SERIES_SELECT: &'static str =
        "SELECT s.id, s.bot_id, s.user_id, s.bot_name, b.owner_username, s.bot_prt, s.bot_category, s.tier, s.mode, s.ranked, s.status, s.games_total, s.games_completed, s.bot_wins, s.bot_losses, s.draws, s.score_a, s.mean_margin, s.promoted_to, s.demoted_to, s.max_turns, s.started_at, s.completed_at, s.updated_at
         FROM arena_series s
         JOIN arena_bots b ON b.id = s.bot_id";

    pub fn upsert_remote_bot(
        &self,
        bot_id: Option<i64>,
        user_id: i64,
        owner_username: &str,
        name: &str,
        category: BotCategory,
        prt_code: &str,
    ) -> Result<ArenaBotRow, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(id) = bot_id {
            let owner: Option<(i64, String, String)> = conn
                .query_row(
                    "SELECT user_id, kind, prt FROM arena_bots WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| format!("Lookup bot: {}", e))?;
            match owner {
                Some((uid, kind, existing_prt)) if uid == user_id && kind == "remote_api" => {
                    if existing_prt != prt_code {
                        let has_active: bool = conn
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM arena_series WHERE bot_id = ?1 AND status = 'in_progress')",
                                params![id],
                                |r| r.get(0),
                            )
                            .map_err(|e| format!("Check active series for PRT lock: {}", e))?;
                        if has_active {
                            return Err("ACTIVE_SERIES_PRT_LOCKED".to_string());
                        }
                    }
                    conn.execute(
                        "UPDATE arena_bots
                         SET owner_username = ?1, name = ?2, category = ?3, prt = ?4, version = version + 1, updated_at = datetime('now')
                         WHERE id = ?5",
                        params![owner_username, name, category.as_str(), prt_code, id],
                    )
                    .map_err(|e| format!("Update bot: {}", e))?;
                    let sql = format!("{} WHERE id = ?1", Self::BOT_SELECT);
                    return conn
                        .query_row(&sql, params![id], Self::map_bot_row)
                        .map_err(|e| format!("Reload updated bot: {}", e));
                }
                Some(_) => return Err("FORBIDDEN".to_string()),
                None => return Err("NOT_FOUND".to_string()),
            }
        }
        let existing_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM arena_bots WHERE user_id = ?1 AND kind = 'remote_api'",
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
            params![user_id, owner_username, name, category.as_str(), prt_code],
        )
        .map_err(|e| format!("Create bot: {}", e))?;
        let new_id = conn.last_insert_rowid();
        let sql = format!("{} WHERE id = ?1", Self::BOT_SELECT);
        conn.query_row(&sql, params![new_id], Self::map_bot_row)
            .map_err(|e| format!("Load new bot: {}", e))
    }

    pub fn get_bot(&self, bot_id: i64) -> Result<Option<ArenaBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!("{} WHERE id = ?1", Self::BOT_SELECT);
        conn.query_row(&sql, params![bot_id], Self::map_bot_row)
            .optional()
            .map_err(|e| format!("Get bot: {}", e))
    }

    fn attach_series_to_bots(
        conn: &Connection,
        bots: &mut [ArenaBotRow],
    ) -> Result<(), String> {
        let sql_active = format!(
            "{} WHERE s.bot_id = ?1 AND s.status = 'in_progress' ORDER BY s.id DESC LIMIT 1",
            Self::SERIES_SELECT
        );
        let sql_latest = format!(
            "{} WHERE s.bot_id = ?1 ORDER BY s.id DESC LIMIT 1",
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

    pub fn list_user_bots(&self, user_id: i64) -> Result<Vec<ArenaBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!(
            "{} WHERE user_id = ?1 AND kind != 'house_native' ORDER BY updated_at DESC, id DESC",
            Self::BOT_SELECT
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Prepare bots: {}", e))?;
        let mut rows: Vec<ArenaBotRow> = stmt
            .query_map(params![user_id], Self::map_bot_row)
            .map_err(|e| format!("Query bots: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read bot row: {}", e))?;
        Self::attach_series_to_bots(&conn, &mut rows)?;
        Ok(rows)
    }

    pub fn list_user_recent_series(
        &self,
        user_id: i64,
        limit: i64,
    ) -> Result<Vec<ArenaSeriesSummaryRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!(
            "{} WHERE s.user_id = ?1 ORDER BY s.id DESC LIMIT ?2",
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
        tier_filter: Option<&str>,
        prt_filter: Option<&str>,
        category_filter: Option<&str>,
    ) -> Result<Vec<ArenaBotRow>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let sql = format!("{} WHERE status = 'active'", Self::BOT_SELECT);
        let mut stmt = conn.prepare(&sql).map_err(|e| format!("Prepare lb: {}", e))?;
        let mut rows: Vec<ArenaBotRow> = stmt
            .query_map([], Self::map_bot_row)
            .map_err(|e| format!("Query lb: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read lb row: {}", e))?;
        rows.retain(|b| {
            if let Some(t) = tier_filter {
                if !b.current_tier.eq_ignore_ascii_case(t) {
                    return false;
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
            true
        });
        Self::attach_series_to_bots(&conn, &mut rows)?;
        rows.sort_by(|a, b| {
            let ta = GauntletTier::parse(&a.current_tier).map(|t| t.rank()).unwrap_or(0);
            let tb = GauntletTier::parse(&b.current_tier).map(|t| t.rank()).unwrap_or(0);
            // User bots before house anchors within the same tier when tied on score.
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
        rows.truncate(LEADERBOARD_LIMIT as usize);
        Ok(rows)
    }

    pub fn active_series_for_user(&self, user_id: i64) -> Result<Option<i64>, String> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.query_row(
            "SELECT id FROM arena_series WHERE user_id = ?1 AND status = 'in_progress' ORDER BY id DESC LIMIT 1",
            params![user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Query active series: {}", e))
    }

    pub fn create_series(&self, spec: &NewSeriesSpec<'_>) -> Result<i64, String> {
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction().map_err(|e| format!("Begin tx: {}", e))?;
        let mode = format!("gauntlet_{}", spec.tier.as_str());
        let insert_res = tx.execute(
            "INSERT INTO arena_series (bot_id, user_id, bot_name, bot_prt, bot_category, tier, mode, status, ranked, games_total, max_turns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'in_progress', ?8, ?9, ?10)",
            params![
                spec.bot_id,
                spec.user_id,
                spec.bot_name,
                spec.bot_prt,
                spec.bot_category,
                spec.tier.as_str(),
                mode,
                if spec.ranked { 1 } else { 0 },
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

    fn load_games_for_series_conn(conn: &Connection, series_id: i64) -> Result<Vec<ArenaGameRow>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT g.series_id, g.game_index, g.pair_index, g.seed, g.bot_empire_id, g.opp_prt, g.opp_label, g.map_size, g.num_planets, g.opp_difficulty, g.opp_cheese, g.status, g.winner_empire, g.bot_score, g.opp_score, g.final_year, g.bot_planets, g.opp_planets, g.fault_count, g.score_curve_json, g.completed_at,
                        EXISTS(SELECT 1 FROM arena_turn_chunks c WHERE c.series_id = g.series_id AND c.game_index = g.game_index)
                 FROM arena_series_games g
                 WHERE g.series_id = ?1
                 ORDER BY g.game_index ASC",
            )
            .map_err(|e| format!("Prepare series games: {}", e))?;
        let mut rows: Vec<(ArenaGameRow, String)> = stmt
            .query_map(params![series_id], |r| {
                let score_curve_json: String = r.get(19)?;
                let has_chunks: i64 = r.get(21)?;
                Ok((
                    ArenaGameRow {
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
                        replay_unlocked: false,
                        has_turn_chunks: has_chunks != 0,
                        has_score_curve: score_curve_json.len() > 4,
                        completed_at: r.get(20)?,
                    },
                    score_curve_json,
                ))
            })
            .map_err(|e| format!("Query series games: {}", e))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Read series game: {}", e))?;

        // Anti-lookahead: unlock replay for pair P iff EVERY game in pair P is completed.
        let mut pair_done: std::collections::BTreeMap<usize, bool> = std::collections::BTreeMap::new();
        for (g, _) in &rows {
            let done = g.status == "completed";
            pair_done
                .entry(g.pair_index)
                .and_modify(|v| *v = *v && done)
                .or_insert(done);
        }
        let mut out = Vec::with_capacity(rows.len());
        for (mut g, _) in rows.drain(..) {
            g.replay_unlocked = pair_done.get(&g.pair_index).copied().unwrap_or(false);
            out.push(g);
        }
        Ok(out)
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
                 score_curve_json = ?8, summary_json = ?9, completed_at = datetime('now')
             WHERE series_id = ?10 AND game_index = ?11",
            params![
                result.winner_empire.map(|v| v as i64),
                result.bot_score as i64,
                result.opp_score as i64,
                result.final_year as i64,
                result.bot_planets as i64,
                result.opp_planets as i64,
                result.fault_count as i64,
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

        let games = Self::load_games_for_series_conn(&tx, series_id)?;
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
        let row = tx
            .query_row(&sql, params![series_id], Self::map_series_summary_row)
            .map_err(|e| format!("Reload series summary: {}", e))?;
        tx.commit().map_err(|e| format!("Commit finalize_game: {}", e))?;
        Ok(row)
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

        let mut next_rating = Glicko2Rating {
            rating: rating_1v1,
            rd: rd_1v1,
            vol: vol_1v1,
        };
        let (next_tier, promoted_to, demoted_to, next_best_score, next_best_margin) = if srow.ranked
        {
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
            (nt, pt, dt, bs, bm)
        } else {
            (cur_tier, None, None, best_score, best_margin)
        };
        let next_best_tier = if next_tier.rank() > best_tier.rank() {
            next_tier
        } else {
            best_tier
        };

        let promo_s = promoted_to.map(|t| t.as_str().to_string());
        let demo_s = demoted_to.map(|t| t.as_str().to_string());

        tx.execute(
            "UPDATE arena_series
             SET status = 'completed', promoted_to = ?1, demoted_to = ?2,
                 completed_at = datetime('now'), updated_at = datetime('now')
             WHERE id = ?3",
            params![promo_s, demo_s, series_id],
        )
        .map_err(|e| format!("Complete series: {}", e))?;

        tx.execute(
            "UPDATE arena_bots
             SET current_tier = ?1, best_tier = ?2, rating_1v1 = ?3, rd_1v1 = ?4, vol_1v1 = ?5,
                 series_played = series_played + 1, best_series_score = ?6, best_margin = ?7,
                 updated_at = datetime('now')
             WHERE id = ?8",
            params![
                next_tier.as_str(),
                next_best_tier.as_str(),
                next_rating.rating,
                next_rating.rd,
                next_rating.vol,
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
        let owner: Option<(i64, String, i64, i64, String)> = tx
            .query_row(
                "SELECT user_id, status, ranked, bot_id, tier FROM arena_series WHERE id = ?1",
                params![series_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| format!("Lookup series: {}", e))?;
        let (ranked_i, bot_id, series_tier_str) = match owner {
            Some((uid, _, _, _, _)) if uid != user_id => return Err("FORBIDDEN".to_string()),
            None => return Ok(None),
            Some((_, status, _, _, _)) if status != "in_progress" => {
                let sql = format!("{} WHERE s.id = ?1", Self::SERIES_SELECT);
                let row = tx
                    .query_row(&sql, params![series_id], Self::map_series_summary_row)
                    .map_err(|e| format!("Reload series: {}", e))?;
                return Ok(Some(row));
            }
            Some((_, _, ranked_i, bot_id, tier)) => (ranked_i, bot_id, tier),
        };

        // Mark uncompleted games abandoned (never 'completed') so anti-lookahead lock stays closed.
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

            let mut next_rating = Glicko2Rating {
                rating: rating_1v1,
                rd: rd_1v1,
                vol: vol_1v1,
            };
            next_rating.update(&glicko_pairs);

            // Ranked abandon can only hold or demote — never promote or set best records.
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
                     completed_at = datetime('now'), updated_at = datetime('now')
                 WHERE id = ?4",
                params![forfeit_agg.score_a, forfeit_agg.mean_margin, demo_s, series_id],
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
                     WHERE s.status != 'in_progress'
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
}
