use crate::auth::{UserId, UserInfo};
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};
use sim_core::rules::{
    compute_empire_turn_stats, design_combat_tonnage_kt, race_preset, same_team_map,
};
use sim_core::state::{
    BattleEvent, BattleReplay, EmpireId, EmpireOrders, EmpireTurnStats, Prt, RaceConfig, TeamId,
    UniverseState,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LobbyConfig {
    pub seed: Option<u64>,
    pub universe_size: String,
    pub universe_density: String,
    pub name_theme: String,
    pub num_planets: usize,
    pub width: f32,
    pub height: f32,
    pub public_scores: bool,
    pub public_spectate: bool,
    #[serde(default)]
    pub enable_wormholes: bool,
    #[serde(default)]
    pub enable_mystery_trader: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeatInfo {
    pub empire_id: EmpireId,
    pub user_id: Option<UserId>,
    pub username: Option<String>,
    pub is_human: bool,
    pub team_id: u8,
    pub ai_difficulty: String,
    pub race: Option<RaceConfig>,
    pub ready: bool,
    pub submitted: bool,
}

#[derive(Debug, Clone)]
pub struct NewLobbySeat {
    pub empire_id: EmpireId,
    pub user_id: Option<UserId>,
    pub is_human: bool,
    pub team_id: u8,
    pub ai_difficulty: String,
    pub race: Option<RaceConfig>,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LobbyState {
    pub game_id: i64,
    pub name: String,
    pub mode: String,
    pub status: String,
    pub invite_code: Option<String>,
    pub owner_user_id: UserId,
    pub is_host: bool,
    pub viewer_empire_id: EmpireId,
    pub config: LobbyConfig,
    pub seats: Vec<SeatInfo>,
}

pub fn next_free_team_id(used_teams: &std::collections::BTreeSet<u8>, preferred: u8) -> u8 {
    let pref = preferred.clamp(1, 16);
    if !used_teams.contains(&pref) {
        return pref;
    }
    (1u8..=16).find(|t| !used_teams.contains(t)).unwrap_or(pref)
}

#[derive(Debug, Clone)]
pub enum JoinLobbyOutcome {
    Joined(Box<LobbyState>),
    AlreadyActiveGame(i64),
}

#[derive(Debug, Clone)]
pub enum LobbySeatAction {
    UpdateSelf {
        race: Option<Option<RaceConfig>>,
        ready: Option<bool>,
    },
    AddSeat {
        is_human: bool,
        ai_difficulty: String,
        team_id: Option<u8>,
        race: Option<RaceConfig>,
    },
    RemoveSeat {
        empire_id: EmpireId,
    },
    ConfigureSeat {
        empire_id: EmpireId,
        is_human: Option<bool>,
        ai_difficulty: Option<String>,
        team_id: Option<u8>,
        race: Option<Option<RaceConfig>>,
        kick: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnStatusSeat {
    pub empire_id: EmpireId,
    pub username: Option<String>,
    pub is_human: bool,
    pub team_id: u8,
    pub submitted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnStatusResponse {
    pub game_id: i64,
    pub mode: String,
    pub status: String,
    pub current_turn_id: Option<i64>,
    pub year: u32,
    pub is_host: bool,
    pub viewer_empire_id: EmpireId,
    pub seats: Vec<TurnStatusSeat>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameSummary {
    pub id: i64,
    pub name: String,
    pub seed: u64,
    pub year: u32,
    pub num_empires: usize,
    pub mode: String,
    pub status: String,
    pub is_host: bool,
    pub invite_code: Option<String>,
    pub human_count: usize,
    pub filled_human_count: usize,
    pub submitted_count: usize,
    pub viewer_submitted: bool,
    pub public_spectate: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicGameSummary {
    pub id: i64,
    pub name: String,
    pub mode: String,
    pub status: String,
    pub seed: u64,
    pub year: u32,
    pub num_empires: usize,
    pub host_username: String,
    pub human_players: Vec<String>,
    pub human_count: usize,
    pub turn_count: usize,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicGameStatus {
    pub game_id: i64,
    pub name: String,
    pub status: String,
    pub year: u32,
    pub latest_turn_id: i64,
    pub turn_count: usize,
    pub public_spectate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimelineState {
    pub current_turn_id: i64,
    pub parent_turn_id: Option<i64>,
    pub child_turn_ids: Vec<i64>,
    pub branch_name: String,
    pub is_leaf: bool,
    pub total_nodes: usize,
    pub branch_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnBattleSiteMeta {
    pub replay_index: usize,
    pub location_label: String,
    pub winner_empire: Option<EmpireId>,
    pub initial_friendly_ships: u32,
    pub initial_enemy_ships: u32,
    pub friendly_ships_lost: u32,
    pub enemy_ships_lost: u32,
    pub friendly_kt_lost: u32,
    pub enemy_kt_lost: u32,
    #[serde(default)]
    pub friendly_starbase_lost: bool,
    #[serde(default)]
    pub enemy_starbase_lost: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnBattleSummary {
    pub battle_count: u32,
    pub friendly_ships_lost: u32,
    pub enemy_ships_lost: u32,
    pub friendly_kt_lost: u32,
    pub enemy_kt_lost: u32,
    #[serde(default)]
    pub battles: Vec<TurnBattleSiteMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnNodeMeta {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub year: u32,
    pub branch_name: String,
    pub has_battles: bool,
    #[serde(default)]
    pub battle_count: u32,
    #[serde(default)]
    pub friendly_ships_lost: u32,
    #[serde(default)]
    pub enemy_ships_lost: u32,
    #[serde(default)]
    pub friendly_kt_lost: u32,
    #[serde(default)]
    pub enemy_kt_lost: u32,
    #[serde(default)]
    pub battles: Vec<TurnBattleSiteMeta>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct StoredGame {
    pub id: i64,
    pub owner_user_id: UserId,
    pub name: String,
    pub mode: String,
    pub status: String,
    pub invite_code: Option<String>,
    pub seed: u64,
    pub human_empire_id: EmpireId,
    pub is_host: bool,
    pub universe: UniverseState,
    pub staged_orders: EmpireOrders,
    pub timeline: TimelineState,
    pub seats: Vec<SeatInfo>,
    pub viewer_submitted: bool,
    pub public_spectate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameGameOutcome {
    Renamed { id: i64, name: String },
    Forbidden,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetSpectateOutcome {
    Updated { id: i64, public_spectate: bool },
    Forbidden,
    NotFound,
    Conflict(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateUserError {
    UsernameTaken,
    Db(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOrdersOutcome {
    Saved,
    NotFound,
    InLobby,
    TurnMismatch { expected: i64, actual: Option<i64> },
}

pub struct Db {
    conn: Mutex<Connection>,
}

/// Why a database operation failed, so the API can pick a status without reading the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbError {
    NotFound(String),
    Forbidden(String),
    /// The request is valid but the game is in the wrong state for it.
    Conflict(String),
    BadRequest(String),
    Internal(String),
}

/// SQLite and serialization failures reach callers as plain messages via `?`.
impl From<String> for DbError {
    fn from(msg: String) -> Self {
        Self::Internal(msg)
    }
}

fn parse_staged_orders_json(raw: &str) -> Result<EmpireOrders, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(EmpireOrders::default());
    }
    serde_json::from_str(trimmed).map_err(|e| format!("Deserialize staged orders: {}", e))
}

pub fn summarize_replays_for_empire(
    replays: &[BattleReplay],
    viewer_empire_id: EmpireId,
    teams: &BTreeMap<EmpireId, TeamId>,
) -> TurnBattleSummary {
    let mut summary = TurnBattleSummary::default();
    for (vis_idx, replay) in replays
        .iter()
        .filter(|r| {
            r.participants
                .iter()
                .any(|&p| same_team_map(teams, viewer_empire_id, p))
        })
        .enumerate()
    {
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

        let mut init_f_ships = 0u32;
        let mut init_e_ships = 0u32;
        let mut f_ships_lost = 0u32;
        let mut e_ships_lost = 0u32;
        let mut f_kt_lost = 0u32;
        let mut e_kt_lost = 0u32;
        let mut f_sb_lost = false;
        let mut e_sb_lost = false;

        for &(emp_id, init_cnt, rem_cnt, unit_kt, is_sb) in stacks.values() {
            let lost = init_cnt.saturating_sub(rem_cnt);
            let kt_lost = lost.saturating_mul(unit_kt);
            if same_team_map(teams, viewer_empire_id, emp_id) {
                init_f_ships += init_cnt;
                f_ships_lost += lost;
                f_kt_lost += kt_lost;
                if is_sb && lost > 0 {
                    f_sb_lost = true;
                }
            } else {
                init_e_ships += init_cnt;
                e_ships_lost += lost;
                e_kt_lost += kt_lost;
                if is_sb && lost > 0 {
                    e_sb_lost = true;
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

        summary.battle_count += 1;
        summary.friendly_ships_lost += f_ships_lost;
        summary.enemy_ships_lost += e_ships_lost;
        summary.friendly_kt_lost += f_kt_lost;
        summary.enemy_kt_lost += e_kt_lost;
        summary.battles.push(TurnBattleSiteMeta {
            replay_index: vis_idx,
            location_label,
            winner_empire: replay.winner_empire,
            initial_friendly_ships: init_f_ships,
            initial_enemy_ships: init_e_ships,
            friendly_ships_lost: f_ships_lost,
            enemy_ships_lost: e_ships_lost,
            friendly_kt_lost: f_kt_lost,
            enemy_kt_lost: e_kt_lost,
            friendly_starbase_lost: f_sb_lost,
            enemy_starbase_lost: e_sb_lost,
        });
    }
    summary
}

pub fn summarize_all_replays(replays: &[BattleReplay]) -> TurnBattleSummary {
    let mut summary = TurnBattleSummary::default();
    for (idx, replay) in replays.iter().enumerate() {
        // stack_id -> (initial_count, remaining_count, unit_kt, is_starbase)
        let mut stacks: BTreeMap<u32, (u32, u32, u32, bool)> = BTreeMap::new();
        for st in &replay.initial_stacks {
            let (unit_kt, is_sb) = design_combat_tonnage_kt(&st.design);
            stacks.insert(st.stack_id, (st.count, st.count, unit_kt, is_sb));
        }
        for ev in &replay.events {
            match ev {
                BattleEvent::FireBeam { target, kills, .. }
                | BattleEvent::FireTorpedo { target, kills, .. } => {
                    if let Some(entry) = stacks.get_mut(target) {
                        entry.1 = entry.1.saturating_sub(*kills);
                    }
                }
                _ => {}
            }
        }

        let mut total_init_ships = 0u32;
        let mut total_ships_lost = 0u32;
        let mut total_kt_lost = 0u32;
        let mut any_sb_lost = false;
        for &(init_cnt, rem_cnt, unit_kt, is_sb) in stacks.values() {
            let lost = init_cnt.saturating_sub(rem_cnt);
            let kt_lost = lost.saturating_mul(unit_kt);
            total_init_ships += init_cnt;
            total_ships_lost += lost;
            total_kt_lost += kt_lost;
            if is_sb && lost > 0 {
                any_sb_lost = true;
            }
        }

        let location_label = replay.planet_name.clone().unwrap_or_else(|| {
            format!(
                "Deep Space ({:.0}, {:.0})",
                replay.location_x.round(),
                replay.location_y.round()
            )
        });

        summary.battle_count += 1;
        summary.enemy_ships_lost += total_ships_lost;
        summary.enemy_kt_lost += total_kt_lost;
        summary.battles.push(TurnBattleSiteMeta {
            replay_index: idx,
            location_label,
            winner_empire: replay.winner_empire,
            initial_friendly_ships: total_init_ships,
            initial_enemy_ships: 0,
            friendly_ships_lost: 0,
            enemy_ships_lost: total_ships_lost,
            friendly_kt_lost: 0,
            enemy_kt_lost: total_kt_lost,
            friendly_starbase_lost: false,
            enemy_starbase_lost: any_sb_lost,
        });
    }
    summary
}

fn resolve_active_branch_tip_tx(
    conn: &Connection,
    game_id: i64,
    current_turn_id: Option<i64>,
) -> Result<(i64, u32), String> {
    let start_opt: Option<(i64, u32, String)> = match current_turn_id {
        Some(tid) => conn
            .query_row(
                "SELECT id, year, branch_name FROM turn_history WHERE id = ?1 AND game_id = ?2",
                params![tid, game_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u32, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Resolve tip start lookup error: {}", e))?,
        None => None,
    };
    let (mut tip_id, mut tip_year, branch_name) = match start_opt {
        Some(x) => x,
        None => conn
            .query_row(
                "SELECT id, year, branch_name FROM turn_history WHERE game_id = ?1 ORDER BY id DESC LIMIT 1",
                params![game_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u32, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Resolve tip fallback lookup error: {}", e))?
            .ok_or_else(|| format!("No turn snapshots found for game {}", game_id))?,
    };
    let mut visited = HashSet::new();
    visited.insert(tip_id);
    loop {
        let next_opt: Option<(i64, u32)> = conn
            .query_row(
                "SELECT id, year FROM turn_history
                 WHERE game_id = ?1 AND parent_id = ?2 AND branch_name = ?3
                 ORDER BY id DESC LIMIT 1",
                params![game_id, tip_id, branch_name],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u32)),
            )
            .optional()
            .map_err(|e| format!("Resolve tip step error: {}", e))?;
        match next_opt {
            Some((nid, nyr)) if visited.insert(nid) => {
                tip_id = nid;
                tip_year = nyr;
            }
            _ => break,
        }
    }
    Ok((tip_id, tip_year))
}

fn compute_timeline_state(
    conn: &Connection,
    game_id: i64,
    current_turn_id: Option<i64>,
) -> Result<TimelineState, String> {
    let head_id = match current_turn_id {
        Some(tid) => tid,
        None => conn
            .query_row(
                "SELECT id FROM turn_history WHERE game_id = ?1 ORDER BY id DESC LIMIT 1",
                params![game_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Fallback head query error: {}", e))?
            .unwrap_or(0),
    };

    let (parent_turn_id, branch_name): (Option<i64>, String) = if head_id > 0 {
        conn.query_row(
            "SELECT parent_id, branch_name FROM turn_history WHERE id = ?1 AND game_id = ?2",
            params![head_id, game_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("Timeline node lookup error: {}", e))?
        .unwrap_or((None, "Main".to_string()))
    } else {
        (None, "Main".to_string())
    };

    let child_turn_ids: Vec<i64> = if head_id > 0 {
        let mut stmt = conn
            .prepare(
                "SELECT id FROM turn_history WHERE game_id = ?1 AND parent_id = ?2 ORDER BY id ASC",
            )
            .map_err(|e| format!("Timeline children prepare error: {}", e))?;
        let rows = stmt
            .query_map(params![game_id, head_id], |row| row.get(0))
            .map_err(|e| format!("Timeline children query error: {}", e))?;
        let mut ids = Vec::new();
        for r in rows {
            ids.push(r.map_err(|e| format!("Timeline child row error: {}", e))?);
        }
        ids
    } else {
        Vec::new()
    };

    let (total_nodes_i, branch_count_i): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COUNT(DISTINCT branch_name) FROM turn_history WHERE game_id = ?1",
            params![game_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("Timeline counts error: {}", e))?;

    Ok(TimelineState {
        current_turn_id: head_id,
        parent_turn_id,
        is_leaf: child_turn_ids.is_empty(),
        child_turn_ids,
        branch_name,
        total_nodes: total_nodes_i.max(0) as usize,
        branch_count: branch_count_i.max(0) as usize,
    })
}

fn next_fork_branch_name(conn: &Connection, game_id: i64) -> Result<String, String> {
    let mut stmt = conn
        .prepare("SELECT DISTINCT branch_name FROM turn_history WHERE game_id = ?1")
        .map_err(|e| format!("Fork name query error: {}", e))?;
    let rows = stmt
        .query_map(params![game_id], |row| row.get::<_, String>(0))
        .map_err(|e| format!("Fork name map error: {}", e))?;
    let mut existing = HashSet::new();
    for r in rows {
        existing.insert(r.map_err(|e| format!("Fork name row error: {}", e))?);
    }
    let mut k = 1usize;
    loop {
        let cand = format!("Fork {}", k);
        if !existing.contains(&cand) {
            return Ok(cand);
        }
        k += 1;
    }
}

fn load_seats_for_game(
    conn: &Connection,
    game_id: i64,
    current_turn_id: Option<i64>,
) -> Result<Vec<SeatInfo>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT gp.empire_id, gp.user_id, u.username, gp.is_human, gp.team_id,
                    gp.ai_difficulty, gp.race_json, gp.ready, gp.submitted_turn_id
             FROM game_players gp
             LEFT JOIN users u ON u.id = gp.user_id
             WHERE gp.game_id = ?1
             ORDER BY gp.empire_id ASC",
        )
        .map_err(|e| format!("Prepare seats query error: {}", e))?;
    let rows = stmt
        .query_map(params![game_id], |row| {
            let eid: i64 = row.get(0)?;
            let uid: Option<UserId> = row.get(1)?;
            let uname: Option<String> = row.get(2)?;
            let is_human_i: i64 = row.get(3)?;
            let team_i: i64 = row.get(4)?;
            let ai_diff: String = row.get(5)?;
            let race_raw: Option<String> = row.get(6)?;
            let ready_i: i64 = row.get(7)?;
            let sub_tid: Option<i64> = row.get(8)?;
            Ok((
                eid, uid, uname, is_human_i, team_i, ai_diff, race_raw, ready_i, sub_tid,
            ))
        })
        .map_err(|e| format!("Map seats query error: {}", e))?;

    let mut seats = Vec::new();
    for r in rows {
        let (eid, uid, uname, is_human_i, team_i, ai_diff, race_raw, ready_i, sub_tid) =
            r.map_err(|e| format!("Seat row error: {}", e))?;
        let race: Option<RaceConfig> = match race_raw {
            Some(ref s) if !s.trim().is_empty() => Some(
                serde_json::from_str(s)
                    .map_err(|e| format!("Deserialize seat race JSON: {}", e))?,
            ),
            _ => None,
        };
        let submitted = current_turn_id.is_some() && sub_tid == current_turn_id;
        seats.push(SeatInfo {
            empire_id: eid as EmpireId,
            user_id: uid,
            username: uname,
            is_human: is_human_i != 0,
            team_id: team_i.clamp(1, 255) as u8,
            ai_difficulty: ai_diff,
            race,
            ready: ready_i != 0,
            submitted,
        });
    }
    Ok(seats)
}

fn build_turn_status_tx(
    conn: &Connection,
    game_id: i64,
    viewer_user_id: UserId,
) -> Result<Option<TurnStatusResponse>, String> {
    let row: Option<(UserId, String, String, Option<i64>, i64)> = conn
        .query_row(
            "SELECT owner_user_id, mode, status, current_turn_id, year
             FROM games
             WHERE id = ?1",
            params![game_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|e| format!("Turn status game lookup error: {}", e))?;
    let Some((owner_user_id, mode, status, current_turn_id, year_i)) = row else {
        return Ok(None);
    };

    let viewer_eid_opt: Option<i64> = conn
        .query_row(
            "SELECT empire_id FROM game_players WHERE game_id = ?1 AND user_id = ?2",
            params![game_id, viewer_user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Turn status seat lookup error: {}", e))?;
    let Some(viewer_eid) = viewer_eid_opt else {
        return Ok(None);
    };

    let seats = load_seats_for_game(conn, game_id, current_turn_id)?
        .into_iter()
        .map(|s| TurnStatusSeat {
            empire_id: s.empire_id,
            username: s.username,
            is_human: s.is_human,
            team_id: s.team_id,
            submitted: s.submitted,
        })
        .collect();

    Ok(Some(TurnStatusResponse {
        game_id,
        mode,
        status,
        current_turn_id,
        year: year_i.max(0) as u32,
        is_host: owner_user_id == viewer_user_id,
        viewer_empire_id: viewer_eid as EmpireId,
        seats,
    }))
}

struct LobbyGameRow {
    owner_user_id: UserId,
    name: String,
    mode: String,
    status: String,
    invite_code: Option<String>,
    cfg_raw: Option<String>,
    current_turn_id: Option<i64>,
}

struct LoadedGameRow {
    id: i64,
    owner_user_id: UserId,
    name: String,
    mode: String,
    status: String,
    invite_code: Option<String>,
    seed_i64: i64,
    universe_json: String,
    current_turn_id: Option<i64>,
    viewer_eid_i64: i64,
    public_spectate_i64: i64,
}

struct HistoryRawRow {
    id: i64,
    parent_id: Option<i64>,
    year: u32,
    branch_name: String,
    sum_opt: Option<String>,
    raw_replays_opt: Option<String>,
    created_at: String,
    stats_raw: String,
}

struct CheckoutGameRow {
    owner_user_id: UserId,
    name: String,
    mode: String,
    status: String,
    invite_code: Option<String>,
    seed_i64: i64,
    viewer_i64: i64,
    public_spectate_i64: i64,
}

fn load_lobby_tx(
    conn: &Connection,
    game_id: i64,
    viewer_user_id: UserId,
) -> Result<Option<LobbyState>, String> {
    let row: Option<LobbyGameRow> = conn
        .query_row(
            "SELECT owner_user_id, name, mode, status, invite_code, lobby_config_json, current_turn_id
             FROM games WHERE id = ?1",
            params![game_id],
            |r| {
                Ok(LobbyGameRow {
                    owner_user_id: r.get(0)?,
                    name: r.get(1)?,
                    mode: r.get(2)?,
                    status: r.get(3)?,
                    invite_code: r.get(4)?,
                    cfg_raw: r.get(5)?,
                    current_turn_id: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("Load lobby query error: {}", e))?;
    let Some(LobbyGameRow {
        owner_user_id,
        name,
        mode,
        status,
        invite_code,
        cfg_raw,
        current_turn_id,
    }) = row
    else {
        return Ok(None);
    };
    let viewer_eid_opt: Option<i64> = conn
        .query_row(
            "SELECT empire_id FROM game_players WHERE game_id = ?1 AND user_id = ?2",
            params![game_id, viewer_user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Load lobby seat lookup error: {}", e))?;
    let Some(viewer_eid) = viewer_eid_opt else {
        return Ok(None);
    };
    let config: LobbyConfig = match cfg_raw {
        Some(ref s) if !s.trim().is_empty() => {
            serde_json::from_str(s).map_err(|e| format!("Deserialize lobby_config_json: {}", e))?
        }
        _ => LobbyConfig {
            seed: None,
            universe_size: "small".to_string(),
            universe_density: "normal".to_string(),
            name_theme: "astronomical".to_string(),
            num_planets: 96,
            width: 800.0,
            height: 800.0,
            public_scores: true,
            public_spectate: true,
            enable_wormholes: false,
            enable_mystery_trader: false,
        },
    };
    let seats = load_seats_for_game(conn, game_id, current_turn_id)?;
    Ok(Some(LobbyState {
        game_id,
        name,
        mode,
        status,
        invite_code,
        owner_user_id,
        is_host: owner_user_id == viewer_user_id,
        viewer_empire_id: viewer_eid as EmpireId,
        config,
        seats,
    }))
}

fn load_game_teams(conn: &Connection, game_id: i64) -> Result<BTreeMap<EmpireId, TeamId>, String> {
    let mut stmt = conn
        .prepare("SELECT empire_id, team_id FROM game_players WHERE game_id = ?1")
        .map_err(|e| format!("Load teams prepare error: {}", e))?;
    let rows = stmt
        .query_map(params![game_id], |row| {
            let eid: i64 = row.get(0)?;
            let tid: i64 = row.get(1)?;
            Ok((eid as EmpireId, tid as TeamId))
        })
        .map_err(|e| format!("Load teams query error: {}", e))?;
    let mut out = BTreeMap::new();
    for r in rows {
        let (eid, tid) = r.map_err(|e| format!("Load teams row error: {}", e))?;
        out.insert(eid, tid);
    }
    Ok(out)
}

fn ensure_battle_summary_for_turn(
    conn: &Connection,
    game_id: i64,
    turn_id: i64,
    viewer_empire_id: EmpireId,
    teams: &BTreeMap<EmpireId, TeamId>,
    replays: &[BattleReplay],
) -> Result<TurnBattleSummary, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT summary_json FROM turn_battle_summaries WHERE turn_id = ?1 AND empire_id = ?2",
            params![turn_id, viewer_empire_id as i64],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Lookup battle summary error: {}", e))?;
    if let Some(raw) = existing {
        return serde_json::from_str(&raw)
            .map_err(|e| format!("Deserialize battle summary {}: {}", turn_id, e));
    }
    let summary = summarize_replays_for_empire(replays, viewer_empire_id, teams);
    let summary_json = serde_json::to_string(&summary)
        .map_err(|e| format!("Serialize battle summary {}: {}", turn_id, e))?;
    conn.execute(
        "INSERT OR REPLACE INTO turn_battle_summaries (turn_id, game_id, empire_id, summary_json)
         VALUES (?1, ?2, ?3, ?4)",
        params![turn_id, game_id, viewer_empire_id as i64, summary_json],
    )
    .map_err(|e| format!("Cache battle summary {} error: {}", turn_id, e))?;
    Ok(summary)
}

fn ensure_galaxy_battle_summary_for_turn(
    conn: &Connection,
    game_id: i64,
    turn_id: i64,
    replays: &[BattleReplay],
) -> Result<TurnBattleSummary, String> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT summary_json FROM turn_battle_summaries WHERE turn_id = ?1 AND empire_id = 0",
            params![turn_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Lookup galaxy battle summary error: {}", e))?;
    if let Some(raw) = existing {
        return serde_json::from_str(&raw)
            .map_err(|e| format!("Deserialize galaxy battle summary {}: {}", turn_id, e));
    }
    let summary = summarize_all_replays(replays);
    let summary_json = serde_json::to_string(&summary)
        .map_err(|e| format!("Serialize galaxy battle summary {}: {}", turn_id, e))?;
    conn.execute(
        "INSERT OR REPLACE INTO turn_battle_summaries (turn_id, game_id, empire_id, summary_json)
         VALUES (?1, ?2, 0, ?3)",
        params![turn_id, game_id, summary_json],
    )
    .map_err(|e| format!("Cache galaxy battle summary {} error: {}", turn_id, e))?;
    Ok(summary)
}

/// Expected SQLite `PRAGMA user_version` for this server release.
/// Bump this constant whenever persisted SQL tables/columns or serialized JSON
/// state require an external migration (see `MIGRATIONS.md`).
pub const SCHEMA_VERSION: i32 = 2;

impl Db {
    pub fn open(path: &str) -> Result<Self, String> {
        Self::open_with_expected_version(path, SCHEMA_VERSION)
    }

    fn open_with_expected_version(path: &str, expected_version: i32) -> Result<Self, String> {
        let conn = if path == ":memory:" {
            Connection::open_in_memory().map_err(|e| format!("Failed to open memory db: {}", e))?
        } else {
            let c = Connection::open(path)
                .map_err(|e| format!("Failed to open sqlite {}: {}", path, e))?;
            c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
                .map_err(|e| format!("Failed to enable WAL mode: {}", e))?;
            c
        };
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            ",
        )
        .map_err(|e| format!("Failed to configure sqlite pragmas: {}", e))?;

        let user_version: i32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| format!("Failed to read PRAGMA user_version: {}", e))?;
        let has_existing_tables: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("Failed to inspect sqlite_master: {}", e))?;

        let mut stamp_version = false;
        if has_existing_tables {
            if user_version != expected_version {
                return Err(format!(
                    "Database schema version mismatch: database has PRAGMA user_version = {}, but server requires SCHEMA_VERSION = {}. Follow MIGRATIONS.md to back up and migrate the database before starting the server.",
                    user_version, expected_version
                ));
            }
        } else if user_version != 0 && user_version != expected_version {
            return Err(format!(
                "Database schema version mismatch: empty database has PRAGMA user_version = {}, but server requires SCHEMA_VERSION = {}. Follow MIGRATIONS.md.",
                user_version, expected_version
            ));
        } else if user_version == 0 {
            stamp_version = true;
        }

        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username TEXT NOT NULL,
                username_norm TEXT NOT NULL UNIQUE,
                token_hash TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS games (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                owner_user_id INTEGER NOT NULL REFERENCES users(id),
                name TEXT NOT NULL,
                mode TEXT NOT NULL,
                status TEXT NOT NULL,
                invite_code TEXT UNIQUE,
                seed INTEGER NOT NULL,
                year INTEGER NOT NULL,
                num_empires INTEGER NOT NULL,
                lobby_config_json TEXT,
                universe_json TEXT NOT NULL,
                current_turn_id INTEGER,
                public_spectate INTEGER NOT NULL DEFAULT 1,
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS game_players (
                game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                empire_id INTEGER NOT NULL,
                user_id INTEGER REFERENCES users(id),
                is_human INTEGER NOT NULL,
                team_id INTEGER NOT NULL,
                ai_difficulty TEXT NOT NULL DEFAULT 'Standard',
                race_json TEXT,
                ready INTEGER NOT NULL DEFAULT 0,
                submitted_turn_id INTEGER,
                joined_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY (game_id, empire_id)
            );
            CREATE TABLE IF NOT EXISTS turn_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                year INTEGER NOT NULL,
                universe_json TEXT NOT NULL,
                replays_json TEXT NOT NULL,
                parent_id INTEGER,
                branch_name TEXT NOT NULL DEFAULT 'Main',
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE TABLE IF NOT EXISTS empire_staged_orders (
                game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                turn_id INTEGER NOT NULL REFERENCES turn_history(id) ON DELETE CASCADE,
                empire_id INTEGER NOT NULL,
                orders_json TEXT NOT NULL,
                PRIMARY KEY (game_id, turn_id, empire_id)
            );
            CREATE TABLE IF NOT EXISTS turn_battle_summaries (
                turn_id INTEGER NOT NULL REFERENCES turn_history(id) ON DELETE CASCADE,
                game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                empire_id INTEGER NOT NULL,
                summary_json TEXT NOT NULL,
                PRIMARY KEY (turn_id, empire_id)
            );
            CREATE TABLE IF NOT EXISTS turn_score_cache (
                turn_id INTEGER PRIMARY KEY REFERENCES turn_history(id) ON DELETE CASCADE,
                game_id INTEGER NOT NULL REFERENCES games(id) ON DELETE CASCADE,
                stats_json TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| format!("Failed to initialize sqlite schema: {}", e))?;

        conn.execute_batch(
            "
            CREATE INDEX IF NOT EXISTS idx_games_owner ON games(owner_user_id, updated_at DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_games_public_spectate
                ON games(public_spectate, status, updated_at DESC);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_game_players_unique_user
                ON game_players(game_id, user_id) WHERE user_id IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_game_players_user ON game_players(user_id, game_id);
            CREATE INDEX IF NOT EXISTS idx_turn_history_game ON turn_history(game_id, id);
            CREATE INDEX IF NOT EXISTS idx_turn_history_parent ON turn_history(game_id, parent_id);
            CREATE INDEX IF NOT EXISTS idx_turn_battle_summaries_game
                ON turn_battle_summaries(game_id, turn_id, empire_id);
            CREATE INDEX IF NOT EXISTS idx_turn_score_cache_game ON turn_score_cache(game_id, turn_id);
            ",
        )
        .map_err(|e| format!("Failed to create sqlite indexes: {}", e))?;

        if stamp_version {
            conn.execute_batch(&format!("PRAGMA user_version = {};", expected_version))
                .map_err(|e| format!("Failed to stamp PRAGMA user_version: {}", e))?;
        }

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn schema_version(&self) -> Result<i32, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        conn.query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| format!("Read PRAGMA user_version error: {}", e))
    }

    pub fn create_user(
        &self,
        username: &str,
        username_norm: &str,
        token_hash: &str,
    ) -> Result<UserInfo, CreateUserError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| CreateUserError::Db("DB lock poisoned".to_string()))?;
        match conn.execute(
            "INSERT INTO users (username, username_norm, token_hash) VALUES (?1, ?2, ?3)",
            params![username, username_norm, token_hash],
        ) {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(err, msg))
                if err.code == ErrorCode::ConstraintViolation =>
            {
                let taken = msg.as_deref().is_some_and(|m| m.contains("username_norm"))
                    || conn
                        .query_row(
                            "SELECT 1 FROM users WHERE username_norm = ?1",
                            params![username_norm],
                            |_| Ok(()),
                        )
                        .optional()
                        .unwrap_or(None)
                        .is_some();
                if taken {
                    return Err(CreateUserError::UsernameTaken);
                }
                return Err(CreateUserError::Db(format!(
                    "Insert user constraint error: {:?}",
                    msg
                )));
            }
            Err(e) => {
                return Err(CreateUserError::Db(format!("Insert user error: {}", e)));
            }
        }
        let user_id = conn.last_insert_rowid();
        conn.query_row(
            "SELECT id, username, created_at FROM users WHERE id = ?1",
            params![user_id],
            |row| {
                Ok(UserInfo {
                    id: row.get(0)?,
                    username: row.get(1)?,
                    created_at: row.get(2)?,
                })
            },
        )
        .map_err(|e| CreateUserError::Db(format!("Load created user error: {}", e)))
    }

    pub fn find_user_by_token_hash(&self, token_hash: &str) -> Result<Option<UserInfo>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        conn.query_row(
            "SELECT id, username, created_at FROM users WHERE token_hash = ?1",
            params![token_hash],
            |row| {
                Ok(UserInfo {
                    id: row.get(0)?,
                    username: row.get(1)?,
                    created_at: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("Lookup user by token error: {}", e).into())
    }

    pub fn list_games(&self, viewer_user_id: UserId) -> Result<Vec<GameSummary>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT g.id, g.owner_user_id, g.name, g.mode, g.status, g.invite_code,
                        g.seed, g.year, g.num_empires, g.current_turn_id, g.updated_at,
                        (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1),
                        (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1 AND gp.user_id IS NOT NULL),
                        (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1 AND g.current_turn_id IS NOT NULL AND gp.submitted_turn_id = g.current_turn_id),
                        EXISTS (
                            SELECT 1 FROM game_players gp
                            WHERE gp.game_id = g.id AND gp.user_id = ?1
                              AND g.current_turn_id IS NOT NULL AND gp.submitted_turn_id = g.current_turn_id
                        ),
                        g.public_spectate
                 FROM games g
                 WHERE g.owner_user_id = ?1
                    OR EXISTS (SELECT 1 FROM game_players gp WHERE gp.game_id = g.id AND gp.user_id = ?1)
                 ORDER BY g.updated_at DESC, g.id DESC",
            )
            .map_err(|e| format!("DB prepare error: {}", e))?;
        let rows = stmt
            .query_map(params![viewer_user_id], |row| {
                let owner_uid: UserId = row.get(1)?;
                let seed_i64: i64 = row.get(6)?;
                let year_i64: i64 = row.get(7)?;
                let num_emp_i64: i64 = row.get(8)?;
                let human_cnt: i64 = row.get(11)?;
                let filled_cnt: i64 = row.get(12)?;
                let sub_cnt: i64 = row.get(13)?;
                let viewer_sub_i: i64 = row.get(14)?;
                let pub_spec_i: i64 = row.get(15)?;
                Ok(GameSummary {
                    id: row.get(0)?,
                    name: row.get(2)?,
                    mode: row.get(3)?,
                    status: row.get(4)?,
                    invite_code: row.get(5)?,
                    seed: seed_i64 as u64,
                    year: year_i64.max(0) as u32,
                    num_empires: num_emp_i64.max(0) as usize,
                    is_host: owner_uid == viewer_user_id,
                    human_count: human_cnt.max(0) as usize,
                    filled_human_count: filled_cnt.max(0) as usize,
                    submitted_count: sub_cnt.max(0) as usize,
                    viewer_submitted: viewer_sub_i != 0,
                    public_spectate: pub_spec_i != 0,
                    updated_at: row.get(10)?,
                })
            })
            .map_err(|e| format!("DB query error: {}", e))?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row.map_err(|e| format!("DB row error: {}", e))?);
        }
        Ok(list)
    }

    /// Games this user hosts, lobbies and finished games included.
    pub fn count_owned_games(&self, owner_user_id: UserId) -> Result<u32, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        conn.query_row(
            "SELECT COUNT(*) FROM games WHERE owner_user_id = ?1",
            params![owner_user_id],
            |r| r.get(0),
        )
        .map_err(|e| format!("Count games error: {}", e).into())
    }

    pub fn create_game(
        &self,
        owner_user_id: UserId,
        name: &str,
        universe: &UniverseState,
        human_empire_id: EmpireId,
        staged_orders: &EmpireOrders,
        public_spectate: bool,
    ) -> Result<(i64, TimelineState), DbError> {
        let universe_json =
            serde_json::to_string(universe).map_err(|e| format!("Serialize universe: {}", e))?;
        let staged_json =
            serde_json::to_string(staged_orders).map_err(|e| format!("Serialize orders: {}", e))?;
        let replays_json = serde_json::to_string(&universe.replays)
            .map_err(|e| format!("Serialize replays: {}", e))?;
        let battle_summary_json = serde_json::to_string(&summarize_replays_for_empire(
            &universe.replays,
            human_empire_id,
            &universe.teams,
        ))
        .map_err(|e| format!("Serialize battle summary: {}", e))?;
        let score_stats_json = serde_json::to_string(&compute_empire_turn_stats(universe))
            .map_err(|e| format!("Serialize turn score stats: {}", e))?;

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("DB tx error: {}", e))?;

        tx.execute(
            "INSERT INTO games (owner_user_id, name, mode, status, invite_code, seed, year, num_empires, lobby_config_json, universe_json, public_spectate)
             VALUES (?1, ?2, 'solo', 'active', NULL, ?3, ?4, ?5, NULL, ?6, ?7)",
            params![
                owner_user_id,
                name,
                universe.seed as i64,
                universe.year as i64,
                universe.empires.len() as i64,
                universe_json,
                i64::from(public_spectate),
            ],
        )
        .map_err(|e| format!("Insert game error: {}", e))?;
        let game_id = tx.last_insert_rowid();

        for (&eid, emp) in &universe.empires {
            let is_human = eid == human_empire_id;
            let uid = is_human.then_some(owner_user_id);
            let diff = format!("{:?}", emp.ai_difficulty);
            tx.execute(
                "INSERT INTO game_players (game_id, empire_id, user_id, is_human, team_id, ai_difficulty, race_json, ready, submitted_turn_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, 1, NULL)",
                params![
                    game_id,
                    eid as i64,
                    uid,
                    i64::from(is_human),
                    eid as i64,
                    diff,
                ],
            )
            .map_err(|e| format!("Insert solo seat {} error: {}", eid, e))?;
        }

        tx.execute(
            "INSERT INTO turn_history (game_id, year, universe_json, replays_json, parent_id, branch_name)
             VALUES (?1, ?2, ?3, ?4, NULL, 'Main')",
            params![game_id, universe.year as i64, universe_json, replays_json],
        )
        .map_err(|e| format!("Insert turn history error: {}", e))?;
        let root_id = tx.last_insert_rowid();

        tx.execute(
            "INSERT OR REPLACE INTO empire_staged_orders (game_id, turn_id, empire_id, orders_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![game_id, root_id, human_empire_id as i64, staged_json],
        )
        .map_err(|e| format!("Insert root staged orders error: {}", e))?;

        tx.execute(
            "INSERT OR REPLACE INTO turn_battle_summaries (turn_id, game_id, empire_id, summary_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![root_id, game_id, human_empire_id as i64, battle_summary_json],
        )
        .map_err(|e| format!("Insert root battle summary error: {}", e))?;

        tx.execute(
            "INSERT OR REPLACE INTO turn_score_cache (turn_id, game_id, stats_json)
             VALUES (?1, ?2, ?3)",
            params![root_id, game_id, score_stats_json],
        )
        .map_err(|e| format!("Insert root score cache error: {}", e))?;

        tx.execute(
            "UPDATE games SET current_turn_id = ?1 WHERE id = ?2",
            params![root_id, game_id],
        )
        .map_err(|e| format!("Update game HEAD error: {}", e))?;

        let timeline = compute_timeline_state(&tx, game_id, Some(root_id))?;
        tx.commit().map_err(|e| format!("Commit error: {}", e))?;
        Ok((game_id, timeline))
    }

    pub fn create_lobby(
        &self,
        owner_user_id: UserId,
        name: &str,
        invite_code: &str,
        config: &LobbyConfig,
        seats: &[NewLobbySeat],
    ) -> Result<LobbyState, DbError> {
        if !(2..=16).contains(&seats.len()) {
            return Err(DbError::BadRequest(
                "Multiplayer lobby requires 2 to 16 seats".to_string(),
            ));
        }
        let cfg_json =
            serde_json::to_string(config).map_err(|e| format!("Serialize lobby config: {}", e))?;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Create lobby tx error: {}", e))?;

        tx.execute(
            "INSERT INTO games (owner_user_id, name, mode, status, invite_code, seed, year, num_empires, lobby_config_json, universe_json, current_turn_id, public_spectate)
             VALUES (?1, ?2, 'multi', 'lobby', ?3, ?4, 2400, ?5, ?6, '', NULL, ?7)",
            params![
                owner_user_id,
                name,
                invite_code,
                config.seed.unwrap_or(0) as i64,
                seats.len() as i64,
                cfg_json,
                i64::from(config.public_spectate),
            ],
        )
        .map_err(|e| format!("Insert lobby game error: {}", e))?;
        let game_id = tx.last_insert_rowid();

        for seat in seats {
            let race_json = match &seat.race {
                Some(r) => Some(
                    serde_json::to_string(r)
                        .map_err(|e| format!("Serialize seat race error: {}", e))?,
                ),
                None => None,
            };
            tx.execute(
                "INSERT INTO game_players (game_id, empire_id, user_id, is_human, team_id, ai_difficulty, race_json, ready, submitted_turn_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
                params![
                    game_id,
                    seat.empire_id as i64,
                    seat.user_id,
                    i64::from(seat.is_human),
                    seat.team_id as i64,
                    seat.ai_difficulty,
                    race_json,
                    i64::from(seat.ready),
                ],
            )
            .map_err(|e| format!("Insert lobby seat {} error: {}", seat.empire_id, e))?;
        }

        let lobby = load_lobby_tx(&tx, game_id, owner_user_id)?
            .ok_or_else(|| "Created lobby could not be loaded".to_string())?;
        tx.commit()
            .map_err(|e| format!("Commit lobby error: {}", e))?;
        Ok(lobby)
    }

    pub fn join_lobby_by_code(
        &self,
        invite_code: &str,
        user_id: UserId,
    ) -> Result<JoinLobbyOutcome, DbError> {
        let code_norm = invite_code.trim().to_ascii_uppercase();
        if code_norm.is_empty() {
            return Err(DbError::BadRequest("Invite code is required".to_string()));
        }
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Join lobby tx error: {}", e))?;

        let found: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT id, mode, status FROM games WHERE UPPER(invite_code) = ?1",
                params![code_norm],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Lookup invite code error: {}", e))?;
        let Some((game_id, mode, status)) = found else {
            return Err(DbError::NotFound(
                "No multiplayer lobby matches that invite code".to_string(),
            ));
        };
        if mode != "multi" {
            return Err(DbError::BadRequest(
                "Game is not a multiplayer lobby".to_string(),
            ));
        }

        let already_seated: Option<i64> = tx
            .query_row(
                "SELECT empire_id FROM game_players WHERE game_id = ?1 AND user_id = ?2",
                params![game_id, user_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Check existing seat error: {}", e))?;
        if already_seated.is_some() {
            if status == "lobby" {
                let lobby = load_lobby_tx(&tx, game_id, user_id)?
                    .ok_or_else(|| DbError::NotFound("Lobby not found".to_string()))?;
                tx.commit().map_err(|e| format!("Commit error: {}", e))?;
                return Ok(JoinLobbyOutcome::Joined(Box::new(lobby)));
            }
            tx.commit().map_err(|e| format!("Commit error: {}", e))?;
            return Ok(JoinLobbyOutcome::AlreadyActiveGame(game_id));
        }

        if status != "lobby" {
            return Err(DbError::BadRequest(
                "That multiplayer game has already started".to_string(),
            ));
        }

        let open_seat: Option<i64> = tx
            .query_row(
                "SELECT empire_id FROM game_players
                 WHERE game_id = ?1 AND is_human = 1 AND user_id IS NULL
                 ORDER BY empire_id ASC LIMIT 1",
                params![game_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Find open seat error: {}", e))?;
        let Some(open_eid) = open_seat else {
            return Err(DbError::BadRequest(
                "Multiplayer lobby has no open human seats".to_string(),
            ));
        };

        tx.execute(
            "UPDATE game_players
             SET user_id = ?1, ready = 0, joined_at = datetime('now')
             WHERE game_id = ?2 AND empire_id = ?3",
            params![user_id, game_id, open_eid],
        )
        .map_err(|e| format!("Claim lobby seat error: {}", e))?;
        tx.execute(
            "UPDATE games SET updated_at = datetime('now') WHERE id = ?1",
            params![game_id],
        )
        .map_err(|e| format!("Touch lobby game error: {}", e))?;

        let lobby = load_lobby_tx(&tx, game_id, user_id)?
            .ok_or_else(|| "Joined lobby could not be loaded".to_string())?;
        tx.commit()
            .map_err(|e| format!("Commit join error: {}", e))?;
        Ok(JoinLobbyOutcome::Joined(Box::new(lobby)))
    }

    pub fn load_lobby(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
    ) -> Result<Option<LobbyState>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        Ok(load_lobby_tx(&conn, game_id, viewer_user_id)?)
    }

    pub fn update_lobby_seat(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        action: LobbySeatAction,
    ) -> Result<Option<LobbyState>, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Update lobby tx error: {}", e))?;

        let game_row: Option<(UserId, String, String)> = tx
            .query_row(
                "SELECT owner_user_id, mode, status FROM games WHERE id = ?1",
                params![game_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Lobby game lookup error: {}", e))?;
        let Some((owner_user_id, mode, status)) = game_row else {
            return Ok(None);
        };
        let viewer_eid_opt: Option<i64> = tx
            .query_row(
                "SELECT empire_id FROM game_players WHERE game_id = ?1 AND user_id = ?2",
                params![game_id, viewer_user_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Lobby viewer seat lookup error: {}", e))?;
        let Some(viewer_eid_i64) = viewer_eid_opt else {
            return Ok(None);
        };
        if mode != "multi" || status != "lobby" {
            return Err(DbError::BadRequest(
                "Lobby can only be edited before the game starts".to_string(),
            ));
        }
        let is_host = owner_user_id == viewer_user_id;

        match action {
            LobbySeatAction::UpdateSelf { race, ready } => {
                if let Some(race_opt) = race {
                    let race_json = match race_opt {
                        Some(r) => Some(
                            serde_json::to_string(&r)
                                .map_err(|e| format!("Serialize race error: {}", e))?,
                        ),
                        None => None,
                    };
                    tx.execute(
                        "UPDATE game_players SET race_json = ?1 WHERE game_id = ?2 AND empire_id = ?3",
                        params![race_json, game_id, viewer_eid_i64],
                    )
                    .map_err(|e| format!("Update self race error: {}", e))?;
                }
                if let Some(rdy) = ready {
                    tx.execute(
                        "UPDATE game_players SET ready = ?1 WHERE game_id = ?2 AND empire_id = ?3",
                        params![i64::from(rdy), game_id, viewer_eid_i64],
                    )
                    .map_err(|e| format!("Update self ready error: {}", e))?;
                }
            }
            LobbySeatAction::AddSeat {
                is_human,
                ai_difficulty,
                team_id,
                race,
            } => {
                if !is_host {
                    return Err(DbError::Forbidden(
                        "Forbidden: only host can add seats".to_string(),
                    ));
                }
                let seats = load_seats_for_game(&tx, game_id, None)?;
                if seats.len() >= 16 {
                    return Err(DbError::BadRequest(
                        "Maximum of 16 seats reached".to_string(),
                    ));
                }
                let new_eid = (seats.len() + 1) as EmpireId;
                let assigned_team = if let Some(tid) = team_id {
                    tid.clamp(1, 16)
                } else {
                    let used: std::collections::BTreeSet<u8> =
                        seats.iter().map(|s| s.team_id).collect();
                    next_free_team_id(&used, new_eid as u8)
                };
                let effective_race = if !is_human {
                    match ai_difficulty.as_str() {
                        "PacketSpam" => Some(race_preset(Prt::Pp)),
                        "MineWall" => Some(race_preset(Prt::Sd)),
                        _ => race,
                    }
                } else {
                    race
                };
                let race_json = match &effective_race {
                    Some(r) => Some(
                        serde_json::to_string(r)
                            .map_err(|e| format!("Serialize added seat race error: {}", e))?,
                    ),
                    None => None,
                };
                tx.execute(
                    "INSERT INTO game_players (game_id, empire_id, user_id, is_human, team_id, ai_difficulty, race_json, ready, submitted_turn_id)
                     VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, 0, NULL)",
                    params![
                        game_id,
                        new_eid as i64,
                        i64::from(is_human),
                        assigned_team as i64,
                        ai_difficulty,
                        race_json,
                    ],
                )
                .map_err(|e| format!("Insert added seat error: {}", e))?;
                tx.execute(
                    "UPDATE games SET num_empires = ?1 WHERE id = ?2",
                    params![(seats.len() + 1) as i64, game_id],
                )
                .map_err(|e| format!("Update num_empires error: {}", e))?;
            }
            LobbySeatAction::RemoveSeat { empire_id } => {
                if !is_host {
                    return Err(DbError::Forbidden(
                        "Forbidden: only host can remove seats".to_string(),
                    ));
                }
                if empire_id == 1 {
                    return Err(DbError::BadRequest(
                        "Cannot remove the host seat".to_string(),
                    ));
                }
                let seats = load_seats_for_game(&tx, game_id, None)?;
                if seats.len() <= 2 {
                    return Err(DbError::BadRequest(
                        "Custom game requires at least 2 seats".to_string(),
                    ));
                }
                let Some(target) = seats.iter().find(|s| s.empire_id == empire_id) else {
                    return Err(DbError::NotFound(format!("Seat #{} not found", empire_id)));
                };
                if target.user_id.is_some() {
                    return Err(DbError::BadRequest(
                        "Kick the seated player before removing this seat".to_string(),
                    ));
                }
                let remaining_humans = seats
                    .iter()
                    .filter(|s| s.empire_id != empire_id && s.is_human)
                    .count();
                if remaining_humans < 1 {
                    return Err(DbError::BadRequest(
                        "Custom game requires at least 1 human seat".to_string(),
                    ));
                }
                tx.execute(
                    "DELETE FROM game_players WHERE game_id = ?1 AND empire_id = ?2",
                    params![game_id, empire_id as i64],
                )
                .map_err(|e| format!("Delete seat error: {}", e))?;
                // Renumber higher empire_ids down by 1 so empire IDs remain contiguous 1..=N.
                let mut higher: Vec<EmpireId> = seats
                    .iter()
                    .map(|s| s.empire_id)
                    .filter(|&eid| eid > empire_id)
                    .collect();
                higher.sort_unstable();
                for eid in higher {
                    tx.execute(
                        "UPDATE game_players SET empire_id = ?1 WHERE game_id = ?2 AND empire_id = ?3",
                        params![(eid - 1) as i64, game_id, eid as i64],
                    )
                    .map_err(|e| format!("Renumber seat {} error: {}", eid, e))?;
                }
                tx.execute(
                    "UPDATE games SET num_empires = ?1 WHERE id = ?2",
                    params![(seats.len() - 1) as i64, game_id],
                )
                .map_err(|e| format!("Update num_empires after remove error: {}", e))?;
            }
            LobbySeatAction::ConfigureSeat {
                empire_id,
                is_human,
                ai_difficulty,
                team_id,
                race,
                kick,
            } => {
                if !is_host {
                    return Err(DbError::Forbidden(
                        "Forbidden: only host can configure other seats".to_string(),
                    ));
                }
                let seats = load_seats_for_game(&tx, game_id, None)?;
                let Some(target) = seats.iter().find(|s| s.empire_id == empire_id).cloned() else {
                    return Err(DbError::NotFound(format!("Seat #{} not found", empire_id)));
                };
                if kick {
                    if empire_id == 1 {
                        return Err(DbError::BadRequest("Cannot kick the host".to_string()));
                    }
                    tx.execute(
                        "UPDATE game_players SET user_id = NULL, race_json = NULL, ready = 0
                         WHERE game_id = ?1 AND empire_id = ?2",
                        params![game_id, empire_id as i64],
                    )
                    .map_err(|e| format!("Kick seat error: {}", e))?;
                }
                let next_is_human = is_human.unwrap_or(target.is_human);
                if empire_id == 1 && !next_is_human {
                    return Err(DbError::BadRequest(
                        "Host seat must remain human".to_string(),
                    ));
                }
                if !next_is_human && !kick && target.user_id.is_some() {
                    return Err(DbError::BadRequest(
                        "Kick the seated player before converting seat to AI".to_string(),
                    ));
                }
                if target.is_human && !next_is_human {
                    let rem_humans = seats
                        .iter()
                        .filter(|s| s.empire_id != empire_id && s.is_human)
                        .count();
                    if rem_humans < 1 {
                        return Err(DbError::BadRequest(
                            "Custom game requires at least 1 human seat".to_string(),
                        ));
                    }
                }
                let next_diff = ai_difficulty.unwrap_or(target.ai_difficulty);
                let next_team = team_id.map(|t| t.clamp(1, 16)).unwrap_or(target.team_id);
                let mut next_race = if let Some(explicit_opt) = race {
                    explicit_opt
                } else if kick || target.is_human != next_is_human {
                    None
                } else {
                    target.race.clone()
                };
                if !next_is_human {
                    if next_diff == "PacketSpam" {
                        next_race = Some(race_preset(Prt::Pp));
                    } else if next_diff == "MineWall" {
                        next_race = Some(race_preset(Prt::Sd));
                    }
                }
                let next_race_json = match &next_race {
                    Some(r) => Some(
                        serde_json::to_string(r)
                            .map_err(|e| format!("Serialize configured seat race error: {}", e))?,
                    ),
                    None => None,
                };
                tx.execute(
                    "UPDATE game_players
                     SET is_human = ?1, ai_difficulty = ?2, team_id = ?3,
                         race_json = ?4,
                         ready = CASE WHEN ?1 = 0 THEN 0 ELSE ready END
                     WHERE game_id = ?5 AND empire_id = ?6",
                    params![
                        i64::from(next_is_human),
                        next_diff,
                        next_team as i64,
                        next_race_json,
                        game_id,
                        empire_id as i64,
                    ],
                )
                .map_err(|e| format!("Configure seat error: {}", e))?;
            }
        }

        tx.execute(
            "UPDATE games SET updated_at = datetime('now') WHERE id = ?1",
            params![game_id],
        )
        .map_err(|e| format!("Touch lobby error: {}", e))?;

        let updated = load_lobby_tx(&tx, game_id, viewer_user_id)?;
        tx.commit()
            .map_err(|e| format!("Commit lobby error: {}", e))?;
        Ok(updated)
    }

    pub fn update_lobby_config(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        name: &str,
        config: &LobbyConfig,
        reset_guest_ready: bool,
    ) -> Result<Option<LobbyState>, DbError> {
        let cfg_json =
            serde_json::to_string(config).map_err(|e| format!("Serialize lobby config: {}", e))?;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Update lobby config tx error: {}", e))?;

        let game_row: Option<(UserId, String, String)> = tx
            .query_row(
                "SELECT owner_user_id, mode, status FROM games WHERE id = ?1",
                params![game_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Lobby game lookup error: {}", e))?;
        let Some((owner_user_id, mode, status)) = game_row else {
            return Ok(None);
        };
        if owner_user_id != viewer_user_id {
            return Err(DbError::Forbidden(
                "Forbidden: only host can edit sector settings".to_string(),
            ));
        }
        if mode != "multi" || status != "lobby" {
            return Err(DbError::BadRequest(
                "Lobby can only be edited before the game starts".to_string(),
            ));
        }

        tx.execute(
            "UPDATE games SET name = ?1, seed = ?2, lobby_config_json = ?3, public_spectate = ?4, updated_at = datetime('now') WHERE id = ?5",
            params![
                name,
                config.seed.unwrap_or(0) as i64,
                cfg_json,
                i64::from(config.public_spectate),
                game_id
            ],
        )
        .map_err(|e| format!("Update lobby config error: {}", e))?;

        if reset_guest_ready {
            tx.execute(
                "UPDATE game_players SET ready = 0 WHERE game_id = ?1 AND empire_id != 1",
                params![game_id],
            )
            .map_err(|e| format!("Reset guest ready error: {}", e))?;
        }

        let updated = load_lobby_tx(&tx, game_id, viewer_user_id)?;
        tx.commit()
            .map_err(|e| format!("Commit lobby config error: {}", e))?;
        Ok(updated)
    }

    pub fn leave_lobby(&self, game_id: i64, user_id: UserId) -> Result<bool, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Leave lobby tx error: {}", e))?;

        let game_row: Option<(UserId, String, String)> = tx
            .query_row(
                "SELECT owner_user_id, mode, status FROM games WHERE id = ?1",
                params![game_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Lobby game lookup error: {}", e))?;
        let Some((owner_user_id, mode, status)) = game_row else {
            return Ok(false);
        };
        if mode != "multi" || status != "lobby" {
            return Err(DbError::BadRequest(
                "Cannot leave a game that has already started".to_string(),
            ));
        }
        if owner_user_id == user_id {
            return Err(DbError::BadRequest(
                "Cannot leave a lobby you host; delete it instead".to_string(),
            ));
        }

        let changed = tx
            .execute(
                "UPDATE game_players SET user_id = NULL, race_json = NULL, ready = 0
                 WHERE game_id = ?1 AND user_id = ?2",
                params![game_id, user_id],
            )
            .map_err(|e| format!("Leave lobby seat update error: {}", e))?;
        if changed == 0 {
            return Ok(false);
        }

        tx.execute(
            "UPDATE games SET updated_at = datetime('now') WHERE id = ?1",
            params![game_id],
        )
        .map_err(|e| format!("Touch lobby after leave error: {}", e))?;

        tx.commit()
            .map_err(|e| format!("Commit leave lobby error: {}", e))?;
        Ok(true)
    }

    pub fn regenerate_lobby_invite_code(
        &self,
        game_id: i64,
        owner_user_id: UserId,
        new_code: &str,
    ) -> Result<Option<LobbyState>, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Regenerate lobby code tx error: {}", e))?;

        let game_row: Option<(UserId, String, String)> = tx
            .query_row(
                "SELECT owner_user_id, mode, status FROM games WHERE id = ?1",
                params![game_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Lobby game lookup error: {}", e))?;
        let Some((game_owner, mode, status)) = game_row else {
            return Ok(None);
        };
        if game_owner != owner_user_id {
            return Err(DbError::Forbidden(
                "Forbidden: only host can regenerate invite code".to_string(),
            ));
        }
        if mode != "multi" || status != "lobby" {
            return Err(DbError::BadRequest(
                "Lobby can only be edited before the game starts".to_string(),
            ));
        }

        tx.execute(
            "UPDATE games SET invite_code = ?1, updated_at = datetime('now') WHERE id = ?2",
            params![new_code, game_id],
        )
        .map_err(|e| format!("Update lobby invite code error: {}", e))?;

        let updated = load_lobby_tx(&tx, game_id, owner_user_id)?;
        tx.commit()
            .map_err(|e| format!("Commit regenerate lobby code error: {}", e))?;
        Ok(updated)
    }

    pub fn finalize_lobby_start(
        &self,
        game_id: i64,
        owner_user_id: UserId,
        universe: &UniverseState,
    ) -> Result<TimelineState, DbError> {
        let universe_json =
            serde_json::to_string(universe).map_err(|e| format!("Serialize universe: {}", e))?;
        let replays_json = serde_json::to_string(&universe.replays)
            .map_err(|e| format!("Serialize replays: {}", e))?;
        let score_stats_json = serde_json::to_string(&compute_empire_turn_stats(universe))
            .map_err(|e| format!("Serialize turn score stats: {}", e))?;
        let empty_orders_json = serde_json::to_string(&EmpireOrders::default())
            .map_err(|e| format!("Serialize default orders: {}", e))?;

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Start lobby tx error: {}", e))?;

        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM games WHERE id = ?1 AND owner_user_id = ?2 AND mode = 'multi'",
                params![game_id, owner_user_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Start lobby lookup error: {}", e))?;
        let Some(st) = status else {
            return Err(DbError::NotFound(format!(
                "Lobby {} not found or forbidden",
                game_id
            )));
        };
        if st != "lobby" {
            return Err(DbError::BadRequest("Lobby has already started".to_string()));
        }

        tx.execute(
            "INSERT INTO turn_history (game_id, year, universe_json, replays_json, parent_id, branch_name)
             VALUES (?1, ?2, ?3, ?4, NULL, 'Main')",
            params![game_id, universe.year as i64, universe_json, replays_json],
        )
        .map_err(|e| format!("Insert lobby root history error: {}", e))?;
        let root_id = tx.last_insert_rowid();

        tx.execute(
            "INSERT OR REPLACE INTO turn_score_cache (turn_id, game_id, stats_json)
             VALUES (?1, ?2, ?3)",
            params![root_id, game_id, score_stats_json],
        )
        .map_err(|e| format!("Insert lobby root score cache error: {}", e))?;

        let seats_now = load_seats_for_game(&tx, game_id, None)?;
        let human_seats_now: Vec<&SeatInfo> = seats_now.iter().filter(|s| s.is_human).collect();
        if human_seats_now.is_empty() {
            return Err(DbError::BadRequest(
                "Custom game requires at least 1 human seat".to_string(),
            ));
        }
        if human_seats_now.iter().any(|s| s.user_id.is_none()) {
            return Err(DbError::BadRequest(
                "All human seats must be filled before starting".to_string(),
            ));
        }
        if human_seats_now.iter().any(|s| s.empire_id != 1 && !s.ready) {
            return Err(DbError::BadRequest(
                "All joined players must be Ready before starting".to_string(),
            ));
        }
        let human_eids: Vec<EmpireId> = human_seats_now.into_iter().map(|s| s.empire_id).collect();
        let final_mode = if human_eids.len() >= 2 {
            "multi"
        } else {
            "solo"
        };
        let clear_invite = i64::from(human_eids.len() < 2);
        for eid in human_eids {
            let sum_json = serde_json::to_string(&summarize_replays_for_empire(
                &universe.replays,
                eid,
                &universe.teams,
            ))
            .map_err(|e| format!("Serialize battle summary: {}", e))?;
            tx.execute(
                "INSERT OR REPLACE INTO turn_battle_summaries (turn_id, game_id, empire_id, summary_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![root_id, game_id, eid as i64, sum_json],
            )
            .map_err(|e| format!("Insert lobby battle summary error: {}", e))?;
            tx.execute(
                "INSERT OR REPLACE INTO empire_staged_orders (game_id, turn_id, empire_id, orders_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![game_id, root_id, eid as i64, empty_orders_json],
            )
            .map_err(|e| format!("Insert lobby staged orders error: {}", e))?;
        }

        tx.execute(
            "UPDATE game_players SET ready = 1, submitted_turn_id = NULL WHERE game_id = ?1",
            params![game_id],
        )
        .map_err(|e| format!("Reset lobby seat submissions error: {}", e))?;

        tx.execute(
            "UPDATE games
             SET mode = ?1,
                 invite_code = CASE WHEN ?2 = 1 THEN NULL ELSE invite_code END,
                 status = 'active', seed = ?3, year = ?4, num_empires = ?5,
                 universe_json = ?6, current_turn_id = ?7, updated_at = datetime('now')
             WHERE id = ?8",
            params![
                final_mode,
                clear_invite,
                universe.seed as i64,
                universe.year as i64,
                universe.empires.len() as i64,
                universe_json,
                root_id,
                game_id,
            ],
        )
        .map_err(|e| format!("Activate game error: {}", e))?;

        let timeline = compute_timeline_state(&tx, game_id, Some(root_id))?;
        tx.commit()
            .map_err(|e| format!("Commit start error: {}", e))?;
        Ok(timeline)
    }

    pub fn load_game(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
    ) -> Result<Option<StoredGame>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let row: Option<LoadedGameRow> = conn
            .query_row(
                "SELECT g.id, g.owner_user_id, g.name, g.mode, g.status, g.invite_code,
                        g.seed, g.universe_json, g.current_turn_id, gp.empire_id, g.public_spectate
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |r| {
                    Ok(LoadedGameRow {
                        id: r.get(0)?,
                        owner_user_id: r.get(1)?,
                        name: r.get(2)?,
                        mode: r.get(3)?,
                        status: r.get(4)?,
                        invite_code: r.get(5)?,
                        seed_i64: r.get(6)?,
                        universe_json: r.get(7)?,
                        current_turn_id: r.get(8)?,
                        viewer_eid_i64: r.get(9)?,
                        public_spectate_i64: r.get(10)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Load game error: {}", e))?;

        let Some(LoadedGameRow {
            id,
            owner_user_id,
            name,
            mode,
            status,
            invite_code,
            seed_i64,
            universe_json,
            current_turn_id,
            viewer_eid_i64,
            public_spectate_i64,
        }) = row
        else {
            return Ok(None);
        };
        if status == "lobby" {
            return Err(DbError::Conflict("Game is still in lobby".to_string()));
        }

        let viewer_eid = viewer_eid_i64 as EmpireId;
        let timeline = compute_timeline_state(&conn, id, current_turn_id)?;
        let seats = load_seats_for_game(&conn, id, current_turn_id)?;
        let viewer_submitted = seats
            .iter()
            .find(|s| s.empire_id == viewer_eid)
            .is_some_and(|s| s.submitted);

        let staged_raw: Option<String> = conn
            .query_row(
                "SELECT orders_json FROM empire_staged_orders
                 WHERE game_id = ?1 AND turn_id = ?2 AND empire_id = ?3",
                params![id, timeline.current_turn_id, viewer_eid as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Load staged orders error: {}", e))?;
        let staged_orders = match staged_raw {
            Some(ref s) => parse_staged_orders_json(s)?,
            None => EmpireOrders::default(),
        };

        // Parsing a large game takes far longer than the queries; do not hold up other requests.
        drop(conn);
        let universe: UniverseState = serde_json::from_str(&universe_json)
            .map_err(|e| format!("Deserialize universe: {}", e))?;

        Ok(Some(StoredGame {
            id,
            owner_user_id,
            name,
            mode,
            status,
            invite_code,
            seed: seed_i64 as u64,
            human_empire_id: viewer_eid,
            is_host: owner_user_id == viewer_user_id,
            universe,
            staged_orders,
            timeline,
            seats,
            viewer_submitted,
            public_spectate: public_spectate_i64 != 0,
        }))
    }

    pub fn save_staged_orders(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        expected_turn_id: Option<i64>,
        orders: &EmpireOrders,
    ) -> Result<SaveOrdersOutcome, DbError> {
        let staged_json =
            serde_json::to_string(orders).map_err(|e| format!("Serialize orders: {}", e))?;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Orders tx error: {}", e))?;

        let meta: Option<(String, Option<i64>, i64)> = tx
            .query_row(
                "SELECT g.status, g.current_turn_id, gp.empire_id
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Query game HEAD error: {}", e))?;
        let Some((status, cur_tid, viewer_eid_i64)) = meta else {
            return Ok(SaveOrdersOutcome::NotFound);
        };
        if status == "lobby" {
            return Ok(SaveOrdersOutcome::InLobby);
        }
        if let Some(exp) = expected_turn_id {
            if cur_tid != Some(exp) {
                return Ok(SaveOrdersOutcome::TurnMismatch {
                    expected: exp,
                    actual: cur_tid,
                });
            }
        }
        let Some(tid) = cur_tid else {
            return Ok(SaveOrdersOutcome::InLobby);
        };

        tx.execute(
            "INSERT OR REPLACE INTO empire_staged_orders (game_id, turn_id, empire_id, orders_json)
             VALUES (?1, ?2, ?3, ?4)",
            params![game_id, tid, viewer_eid_i64, staged_json],
        )
        .map_err(|e| format!("Save staged orders error: {}", e))?;

        // Editing staged orders in MP clears submission so player cannot submit stale orders silently.
        tx.execute(
            "UPDATE game_players SET submitted_turn_id = NULL WHERE game_id = ?1 AND empire_id = ?2",
            params![game_id, viewer_eid_i64],
        )
        .map_err(|e| format!("Clear seat submission error: {}", e))?;

        tx.execute(
            "UPDATE games SET updated_at = datetime('now') WHERE id = ?1",
            params![game_id],
        )
        .map_err(|e| format!("Touch game timestamp error: {}", e))?;

        tx.commit().map_err(|e| format!("Commit error: {}", e))?;
        Ok(SaveOrdersOutcome::Saved)
    }

    pub fn load_all_staged_orders_for_turn(
        &self,
        game_id: i64,
        turn_id: i64,
    ) -> Result<BTreeMap<EmpireId, EmpireOrders>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT empire_id, orders_json
                 FROM empire_staged_orders
                 WHERE game_id = ?1 AND turn_id = ?2",
            )
            .map_err(|e| format!("Prepare all staged orders query error: {}", e))?;
        let rows = stmt
            .query_map(params![game_id, turn_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| format!("Map all staged orders error: {}", e))?;
        let mut out = BTreeMap::new();
        for r in rows {
            let (eid_i, raw) = r.map_err(|e| format!("Staged order row error: {}", e))?;
            out.insert(eid_i as EmpireId, parse_staged_orders_json(&raw)?);
        }
        Ok(out)
    }

    pub fn get_turn_status(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
    ) -> Result<Option<TurnStatusResponse>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        Ok(build_turn_status_tx(&conn, game_id, viewer_user_id)?)
    }

    pub fn set_seat_submitted(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        submitted: bool,
    ) -> Result<Option<(bool, TurnStatusResponse)>, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Submit tx error: {}", e))?;

        let row: Option<(String, Option<i64>, i64)> = tx
            .query_row(
                "SELECT g.status, g.current_turn_id, gp.empire_id
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Submit lookup error: {}", e))?;
        let Some((status, cur_tid_opt, viewer_eid_i64)) = row else {
            return Ok(None);
        };
        if status == "lobby" {
            return Err(DbError::Conflict("Game is still in lobby".to_string()));
        }
        let Some(cur_tid) = cur_tid_opt else {
            return Err(DbError::Conflict("Game has no active turn".to_string()));
        };

        let next_sub: Option<i64> = if submitted { Some(cur_tid) } else { None };
        tx.execute(
            "UPDATE game_players
             SET submitted_turn_id = ?1
             WHERE game_id = ?2 AND empire_id = ?3",
            params![next_sub, game_id, viewer_eid_i64],
        )
        .map_err(|e| format!("Update submitted_turn_id error: {}", e))?;

        let status_resp = build_turn_status_tx(&tx, game_id, viewer_user_id)?
            .ok_or_else(|| "Turn status missing after update".to_string())?;
        let human_seats: Vec<&TurnStatusSeat> =
            status_resp.seats.iter().filter(|s| s.is_human).collect();
        let all_submitted = !human_seats.is_empty() && human_seats.iter().all(|s| s.submitted);
        tx.commit()
            .map_err(|e| format!("Submit commit error: {}", e))?;
        Ok(Some((all_submitted, status_resp)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_universe(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        universe: &UniverseState,
        viewer_staged_orders: &EmpireOrders,
        replays_for_history: Option<&[BattleReplay]>,
        branch_name_override: Option<&str>,
        next_status: Option<&str>,
    ) -> Result<TimelineState, DbError> {
        let universe_json =
            serde_json::to_string(universe).map_err(|e| format!("Serialize universe: {}", e))?;
        let staged_json = serde_json::to_string(viewer_staged_orders)
            .map_err(|e| format!("Serialize orders: {}", e))?;

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("DB tx error: {}", e))?;

        let game_row: Option<(Option<i64>, String, i64)> = tx
            .query_row(
                "SELECT g.current_turn_id, g.status, gp.empire_id
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("Load HEAD error: {}", e))?;
        let Some((cur_tid, cur_status, viewer_eid_i64)) = game_row else {
            return Err(DbError::NotFound(format!(
                "Game {} not found for user {}",
                game_id, viewer_user_id
            )));
        };
        if cur_status == "lobby" {
            return Err(DbError::Conflict("Game is still in lobby".to_string()));
        }

        let score_stats_json = serde_json::to_string(&compute_empire_turn_stats(universe))
            .map_err(|e| format!("Serialize turn score stats: {}", e))?;
        let effective_status = next_status.unwrap_or(&cur_status);

        let new_head_id = if let Some(replays) = replays_for_history {
            let replays_json =
                serde_json::to_string(replays).map_err(|e| format!("Serialize replays: {}", e))?;
            let (parent_id, parent_branch): (Option<i64>, String) = if let Some(pid) = cur_tid {
                let p_branch = tx
                    .query_row(
                        "SELECT branch_name FROM turn_history WHERE id = ?1 AND game_id = ?2",
                        params![pid, game_id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .map_err(|e| format!("Parent branch query error: {}", e))?
                    .unwrap_or_else(|| "Main".to_string());
                (Some(pid), p_branch)
            } else {
                (None, "Main".to_string())
            };

            let sibling_cnt: i64 = if let Some(pid) = parent_id {
                tx.query_row(
                    "SELECT COUNT(*) FROM turn_history WHERE game_id = ?1 AND parent_id = ?2",
                    params![game_id, pid],
                    |row| row.get(0),
                )
                .map_err(|e| format!("Sibling count error: {}", e))?
            } else {
                0
            };

            if let Some(raw) = branch_name_override {
                if raw.chars().any(|c| c.is_control()) {
                    return Err(DbError::BadRequest(
                        "Branch name must not contain newlines or control characters".to_string(),
                    ));
                }
                let trimmed = raw.trim();
                if !trimmed.is_empty() && trimmed.chars().count() > 48 {
                    return Err(DbError::BadRequest(
                        "Branch name must be 1..48 characters".to_string(),
                    ));
                }
            }

            let branch_name = if let Some(custom) = branch_name_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                custom.to_string()
            } else if sibling_cnt == 0 {
                parent_branch
            } else {
                next_fork_branch_name(&tx, game_id)?
            };

            tx.execute(
                "INSERT INTO turn_history (game_id, year, universe_json, replays_json, parent_id, branch_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    game_id,
                    universe.year as i64,
                    universe_json,
                    replays_json,
                    parent_id,
                    branch_name,
                ],
            )
            .map_err(|e| format!("Insert turn history error: {}", e))?;
            let inserted_id = tx.last_insert_rowid();

            tx.execute(
                "INSERT OR REPLACE INTO turn_score_cache (turn_id, game_id, stats_json)
                 VALUES (?1, ?2, ?3)",
                params![inserted_id, game_id, score_stats_json],
            )
            .map_err(|e| format!("Insert turn score cache error: {}", e))?;

            let seats = load_seats_for_game(&tx, game_id, None)?;
            let empty_orders_json = serde_json::to_string(&EmpireOrders::default())
                .map_err(|e| format!("Serialize default orders: {}", e))?;
            for seat in seats.into_iter().filter(|s| s.is_human) {
                let bsum = summarize_replays_for_empire(replays, seat.empire_id, &universe.teams);
                let bsum_json = serde_json::to_string(&bsum)
                    .map_err(|e| format!("Serialize battle summary: {}", e))?;
                tx.execute(
                    "INSERT OR REPLACE INTO turn_battle_summaries (turn_id, game_id, empire_id, summary_json)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![inserted_id, game_id, seat.empire_id as i64, bsum_json],
                )
                .map_err(|e| format!("Insert battle summary error: {}", e))?;
                tx.execute(
                    "INSERT OR REPLACE INTO empire_staged_orders (game_id, turn_id, empire_id, orders_json)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![game_id, inserted_id, seat.empire_id as i64, empty_orders_json],
                )
                .map_err(|e| format!("Init next turn orders error: {}", e))?;
            }

            tx.execute(
                "UPDATE game_players SET submitted_turn_id = NULL WHERE game_id = ?1",
                params![game_id],
            )
            .map_err(|e| format!("Reset turn submissions error: {}", e))?;

            tx.execute(
                "UPDATE games
                 SET year = ?1, num_empires = ?2, universe_json = ?3, current_turn_id = ?4, status = ?5, updated_at = datetime('now')
                 WHERE id = ?6",
                params![
                    universe.year as i64,
                    universe.empires.len() as i64,
                    universe_json,
                    inserted_id,
                    effective_status,
                    game_id,
                ],
            )
            .map_err(|e| format!("Update universe + HEAD error: {}", e))?;
            Some(inserted_id)
        } else {
            tx.execute(
                "UPDATE games
                 SET year = ?1, num_empires = ?2, universe_json = ?3, updated_at = datetime('now')
                 WHERE id = ?4",
                params![
                    universe.year as i64,
                    universe.empires.len() as i64,
                    universe_json,
                    game_id,
                ],
            )
            .map_err(|e| format!("Update universe error: {}", e))?;

            if let Some(tid) = cur_tid {
                tx.execute(
                    "INSERT OR REPLACE INTO empire_staged_orders (game_id, turn_id, empire_id, orders_json)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![game_id, tid, viewer_eid_i64, staged_json],
                )
                .map_err(|e| format!("Sync viewer staged orders error: {}", e))?;
                tx.execute(
                    "UPDATE game_players SET submitted_turn_id = NULL WHERE game_id = ?1 AND empire_id = ?2",
                    params![game_id, viewer_eid_i64],
                )
                .map_err(|e| format!("Clear viewer submission error: {}", e))?;

                let child_cnt: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM turn_history WHERE game_id = ?1 AND parent_id = ?2",
                        params![game_id, tid],
                        |row| row.get(0),
                    )
                    .map_err(|e| format!("Leaf check error: {}", e))?;
                if child_cnt == 0 {
                    tx.execute(
                        "UPDATE turn_history SET universe_json = ?1 WHERE id = ?2",
                        params![universe_json, tid],
                    )
                    .map_err(|e| format!("Sync leaf snapshot error: {}", e))?;
                    tx.execute(
                        "INSERT OR REPLACE INTO turn_score_cache (turn_id, game_id, stats_json)
                         VALUES (?1, ?2, ?3)",
                        params![tid, game_id, score_stats_json],
                    )
                    .map_err(|e| format!("Sync leaf score cache error: {}", e))?;
                }
            }
            cur_tid
        };

        let timeline = compute_timeline_state(&tx, game_id, new_head_id)?;
        tx.commit().map_err(|e| format!("Commit error: {}", e))?;
        Ok(timeline)
    }

    pub fn list_turn_history(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
    ) -> Result<Option<(i64, Vec<TurnNodeMeta>)>, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let game_row: Option<(Option<i64>, String, i64)> = conn
            .query_row(
                "SELECT g.current_turn_id, g.status, gp.empire_id
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("History game lookup error: {}", e))?;
        let Some((head_id_opt, status, viewer_eid_i64)) = game_row else {
            return Ok(None);
        };
        if status == "lobby" {
            return Err(DbError::Conflict("Game is still in lobby".to_string()));
        }
        let viewer_empire_id = viewer_eid_i64 as EmpireId;

        let raw_rows: Vec<HistoryRawRow> = {
            let mut stmt = conn
                .prepare(
                    "SELECT th.id, th.parent_id, th.year, th.branch_name, tbs.summary_json,
                            CASE WHEN tbs.summary_json IS NULL THEN th.replays_json ELSE NULL END,
                            th.created_at
                     FROM turn_history th
                     LEFT JOIN turn_battle_summaries tbs
                       ON tbs.turn_id = th.id AND tbs.empire_id = ?2
                     WHERE th.game_id = ?1
                     ORDER BY th.id ASC",
                )
                .map_err(|e| format!("History prepare error: {}", e))?;
            let rows = stmt
                .query_map(params![game_id, viewer_empire_id as i64], |row| {
                    let yr_i: i64 = row.get(2)?;
                    Ok(HistoryRawRow {
                        id: row.get(0)?,
                        parent_id: row.get(1)?,
                        year: yr_i as u32,
                        branch_name: row.get(3)?,
                        sum_opt: row.get(4)?,
                        raw_replays_opt: row.get(5)?,
                        created_at: row.get(6)?,
                        stats_raw: String::new(),
                    })
                })
                .map_err(|e| format!("History query error: {}", e))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| format!("History row error: {}", e))?);
            }
            out
        };

        let mut nodes = Vec::with_capacity(raw_rows.len());
        let needs_tx = raw_rows.iter().any(|r| r.sum_opt.is_none());
        let teams = if needs_tx {
            load_game_teams(&conn, game_id)?
        } else {
            BTreeMap::new()
        };
        let tx_opt = if needs_tx {
            Some(
                conn.transaction()
                    .map_err(|e| format!("Battle summary cache tx error: {}", e))?,
            )
        } else {
            None
        };

        for row in raw_rows {
            let summary: TurnBattleSummary = if let Some(s) = row.sum_opt {
                serde_json::from_str(&s).unwrap_or_default()
            } else {
                let parsed: Vec<BattleReplay> = row
                    .raw_replays_opt
                    .as_deref()
                    .and_then(|rj| serde_json::from_str(rj).ok())
                    .unwrap_or_default();
                if let Some(ref tx) = tx_opt {
                    ensure_battle_summary_for_turn(
                        tx,
                        game_id,
                        row.id,
                        viewer_empire_id,
                        &teams,
                        &parsed,
                    )?
                } else {
                    summarize_replays_for_empire(&parsed, viewer_empire_id, &teams)
                }
            };
            nodes.push(TurnNodeMeta {
                id: row.id,
                parent_id: row.parent_id,
                year: row.year,
                branch_name: row.branch_name,
                has_battles: summary.battle_count > 0,
                battle_count: summary.battle_count,
                friendly_ships_lost: summary.friendly_ships_lost,
                enemy_ships_lost: summary.enemy_ships_lost,
                friendly_kt_lost: summary.friendly_kt_lost,
                enemy_kt_lost: summary.enemy_kt_lost,
                battles: summary.battles,
                created_at: row.created_at,
            });
        }
        if let Some(tx) = tx_opt {
            tx.commit()
                .map_err(|e| format!("Commit battle summary cache error: {}", e))?;
        }

        let head_id = head_id_opt.unwrap_or_else(|| nodes.last().map(|n| n.id).unwrap_or(0));
        Ok(Some((head_id, nodes)))
    }

    pub fn load_turn_replays(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        turn_id: i64,
    ) -> Result<Option<(u32, Vec<BattleReplay>)>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let seat_opt: Option<(String, i64)> = conn
            .query_row(
                "SELECT g.status, gp.empire_id
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Turn replays game lookup error: {}", e))?;
        let Some((status, viewer_i64)) = seat_opt else {
            return Ok(None);
        };
        if status == "lobby" {
            return Err(DbError::Conflict("Game is still in lobby".to_string()));
        }
        let viewer_empire_id = viewer_i64 as EmpireId;

        let turn_row: Option<(i64, String)> = conn
            .query_row(
                "SELECT year, replays_json FROM turn_history WHERE id = ?1 AND game_id = ?2",
                params![turn_id, game_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Turn replays lookup error: {}", e))?;
        let Some((year_i, replays_json)) = turn_row else {
            return Err(DbError::NotFound(format!(
                "Turn snapshot {} not found for game {}",
                turn_id, game_id
            )));
        };
        let trimmed = replays_json.trim();
        let all_replays: Vec<BattleReplay> = if trimmed.is_empty() || trimmed == "[]" {
            Vec::new()
        } else {
            serde_json::from_str(trimmed)
                .map_err(|e| format!("Deserialize turn replays {}: {}", turn_id, e))?
        };
        let teams = load_game_teams(&conn, game_id)?;
        let visible: Vec<BattleReplay> = all_replays
            .into_iter()
            .filter(|r| {
                r.participants
                    .iter()
                    .any(|&p| same_team_map(&teams, viewer_empire_id, p))
            })
            .collect();
        Ok(Some((year_i as u32, visible)))
    }

    #[allow(clippy::type_complexity)]
    pub fn load_game_score_series(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        branch_override: Option<&str>,
    ) -> Result<
        Option<(
            StoredGame,
            String,
            Vec<(TurnNodeMeta, Vec<EmpireTurnStats>)>,
        )>,
        DbError,
    > {
        let Some(stored) = self.load_game(game_id, viewer_user_id)? else {
            return Ok(None);
        };
        let viewer_empire_id = stored.human_empire_id;

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;

        // Lazily backfill any uncached score stats for this game only.
        let missing: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT th.id, th.universe_json
                     FROM turn_history th
                     LEFT JOIN turn_score_cache sc ON sc.turn_id = th.id
                     WHERE th.game_id = ?1 AND sc.turn_id IS NULL
                     ORDER BY th.id ASC",
                )
                .map_err(|e| format!("Score cache missing query error: {}", e))?;
            let rows = stmt
                .query_map(params![game_id], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| format!("Score cache missing map error: {}", e))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| format!("Score cache missing row error: {}", e))?);
            }
            out
        };
        if !missing.is_empty() {
            let tx = conn
                .transaction()
                .map_err(|e| format!("Score cache backfill tx error: {}", e))?;
            for (tid, u_json) in missing {
                let u: UniverseState = serde_json::from_str(&u_json)
                    .map_err(|e| format!("Deserialize universe for score cache {}: {}", tid, e))?;
                let s_json = serde_json::to_string(&compute_empire_turn_stats(&u))
                    .map_err(|e| format!("Serialize score cache {}: {}", tid, e))?;
                tx.execute(
                    "INSERT OR REPLACE INTO turn_score_cache (turn_id, game_id, stats_json)
                     VALUES (?1, ?2, ?3)",
                    params![tid, game_id, s_json],
                )
                .map_err(|e| format!("Insert score cache {} error: {}", tid, e))?;
            }
            tx.commit()
                .map_err(|e| format!("Commit score cache backfill error: {}", e))?;
        }

        let raw_rows: Vec<HistoryRawRow> = {
            let mut stmt = conn
                .prepare(
                    "SELECT th.id, th.parent_id, th.year, th.branch_name, tbs.summary_json,
                            CASE WHEN tbs.summary_json IS NULL THEN th.replays_json ELSE NULL END,
                            th.created_at, sc.stats_json
                     FROM turn_history th
                     JOIN turn_score_cache sc ON sc.turn_id = th.id
                     LEFT JOIN turn_battle_summaries tbs
                       ON tbs.turn_id = th.id AND tbs.empire_id = ?2
                     WHERE th.game_id = ?1
                     ORDER BY th.id ASC",
                )
                .map_err(|e| format!("Score series query prepare error: {}", e))?;
            let rows = stmt
                .query_map(params![game_id, viewer_empire_id as i64], |row| {
                    let yr_i: i64 = row.get(2)?;
                    Ok(HistoryRawRow {
                        id: row.get(0)?,
                        parent_id: row.get(1)?,
                        year: yr_i as u32,
                        branch_name: row.get(3)?,
                        sum_opt: row.get(4)?,
                        raw_replays_opt: row.get(5)?,
                        created_at: row.get(6)?,
                        stats_raw: row.get(7)?,
                    })
                })
                .map_err(|e| format!("Score series query error: {}", e))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| format!("Score series row error: {}", e))?);
            }
            out
        };

        let needs_tx = raw_rows.iter().any(|r| r.sum_opt.is_none());
        let tx_opt = if needs_tx {
            Some(
                conn.transaction()
                    .map_err(|e| format!("Score summary cache tx error: {}", e))?,
            )
        } else {
            None
        };

        let mut all_rows: Vec<(TurnNodeMeta, Vec<EmpireTurnStats>)> =
            Vec::with_capacity(raw_rows.len());
        for row in raw_rows {
            let summary: TurnBattleSummary = if let Some(s) = row.sum_opt {
                serde_json::from_str(&s).unwrap_or_default()
            } else {
                let parsed: Vec<BattleReplay> = row
                    .raw_replays_opt
                    .as_deref()
                    .and_then(|rj| serde_json::from_str(rj).ok())
                    .unwrap_or_default();
                if let Some(ref tx) = tx_opt {
                    ensure_battle_summary_for_turn(
                        tx,
                        game_id,
                        row.id,
                        viewer_empire_id,
                        &stored.universe.teams,
                        &parsed,
                    )?
                } else {
                    summarize_replays_for_empire(&parsed, viewer_empire_id, &stored.universe.teams)
                }
            };
            let stats: Vec<EmpireTurnStats> =
                serde_json::from_str(&row.stats_raw).unwrap_or_default();
            let meta = TurnNodeMeta {
                id: row.id,
                parent_id: row.parent_id,
                year: row.year,
                branch_name: row.branch_name,
                has_battles: summary.battle_count > 0,
                battle_count: summary.battle_count,
                friendly_ships_lost: summary.friendly_ships_lost,
                enemy_ships_lost: summary.enemy_ships_lost,
                friendly_kt_lost: summary.friendly_kt_lost,
                enemy_kt_lost: summary.enemy_kt_lost,
                battles: summary.battles,
                created_at: row.created_at,
            };
            all_rows.push((meta, stats));
        }
        if let Some(tx) = tx_opt {
            tx.commit()
                .map_err(|e| format!("Commit score summary cache error: {}", e))?;
        }

        if all_rows.is_empty() {
            let cur_stats = compute_empire_turn_stats(&stored.universe);
            let fallback_meta = TurnNodeMeta {
                id: stored.timeline.current_turn_id,
                parent_id: None,
                year: stored.universe.year,
                branch_name: stored.timeline.branch_name.clone(),
                has_battles: false,
                battle_count: 0,
                friendly_ships_lost: 0,
                enemy_ships_lost: 0,
                friendly_kt_lost: 0,
                enemy_kt_lost: 0,
                battles: Vec::new(),
                created_at: String::new(),
            };
            let branch = stored.timeline.branch_name.clone();
            return Ok(Some((stored, branch, vec![(fallback_meta, cur_stats)])));
        }

        let mut by_id: HashMap<i64, usize> = HashMap::with_capacity(all_rows.len());
        let mut tip_by_branch: HashMap<String, usize> = HashMap::new();
        for (idx, (meta, _)) in all_rows.iter().enumerate() {
            by_id.insert(meta.id, idx);
            tip_by_branch.insert(meta.branch_name.clone(), idx);
        }

        let requested = branch_override.map(str::trim).filter(|s| !s.is_empty());
        let active_branch = if let Some(req_b) = requested {
            if tip_by_branch.contains_key(req_b) {
                req_b.to_string()
            } else {
                stored.timeline.branch_name.clone()
            }
        } else {
            stored.timeline.branch_name.clone()
        };

        let tip_idx = tip_by_branch
            .get(&active_branch)
            .copied()
            .or_else(|| by_id.get(&stored.timeline.current_turn_id).copied())
            .unwrap_or(all_rows.len() - 1);

        let mut path_indices = Vec::new();
        let mut seen = HashSet::new();
        let mut cur_opt = Some(tip_idx);
        while let Some(i) = cur_opt {
            let tid = all_rows[i].0.id;
            if !seen.insert(tid) {
                break;
            }
            path_indices.push(i);
            cur_opt = all_rows[i]
                .0
                .parent_id
                .and_then(|pid| by_id.get(&pid).copied());
        }
        path_indices.reverse();
        let series: Vec<(TurnNodeMeta, Vec<EmpireTurnStats>)> = path_indices
            .into_iter()
            .map(|i| all_rows[i].clone())
            .collect();

        Ok(Some((stored, active_branch, series)))
    }

    pub fn checkout_turn(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        turn_id: i64,
    ) -> Result<Option<StoredGame>, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Checkout tx error: {}", e))?;

        let game_meta: Option<CheckoutGameRow> = tx
            .query_row(
                "SELECT g.owner_user_id, g.name, g.mode, g.status, g.invite_code, g.seed, gp.empire_id, g.public_spectate
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |row| {
                    Ok(CheckoutGameRow {
                        owner_user_id: row.get(0)?,
                        name: row.get(1)?,
                        mode: row.get(2)?,
                        status: row.get(3)?,
                        invite_code: row.get(4)?,
                        seed_i64: row.get(5)?,
                        viewer_i64: row.get(6)?,
                        public_spectate_i64: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("Checkout game lookup error: {}", e))?;
        let Some(CheckoutGameRow {
            owner_user_id,
            name,
            mode,
            status,
            invite_code,
            seed_i64,
            viewer_i64,
            public_spectate_i64,
        }) = game_meta
        else {
            return Ok(None);
        };
        if mode == "multi" {
            return Err(DbError::Forbidden(
                "Timeline checkout is disabled in multiplayer games".to_string(),
            ));
        }
        if status == "lobby" {
            return Err(DbError::Conflict("Game is still in lobby".to_string()));
        }
        let viewer_eid = viewer_i64 as EmpireId;

        let turn_u_json: Option<String> = tx
            .query_row(
                "SELECT universe_json FROM turn_history WHERE id = ?1 AND game_id = ?2",
                params![turn_id, game_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Checkout turn lookup error: {}", e))?;
        let Some(universe_json) = turn_u_json else {
            return Err(DbError::NotFound(format!(
                "Turn snapshot {} not found for game {}",
                turn_id, game_id
            )));
        };

        let child_cnt: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM turn_history WHERE game_id = ?1 AND parent_id = ?2",
                params![game_id, turn_id],
                |row| row.get(0),
            )
            .map_err(|e| format!("Checkout children query error: {}", e))?;

        let universe: UniverseState = serde_json::from_str(&universe_json)
            .map_err(|e| format!("Deserialize snapshot universe: {}", e))?;
        let staged_orders = if child_cnt == 0 {
            let leaf_raw: Option<String> = tx
                .query_row(
                    "SELECT orders_json FROM empire_staged_orders
                     WHERE game_id = ?1 AND turn_id = ?2 AND empire_id = ?3",
                    params![game_id, turn_id, viewer_eid as i64],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| format!("Checkout leaf orders query error: {}", e))?;
            match leaf_raw {
                Some(ref s) => parse_staged_orders_json(s)?,
                None => EmpireOrders::default(),
            }
        } else {
            let def = EmpireOrders::default();
            let def_json = serde_json::to_string(&def)
                .map_err(|e| format!("Serialize default orders: {}", e))?;
            tx.execute(
                "INSERT OR REPLACE INTO empire_staged_orders (game_id, turn_id, empire_id, orders_json)
                 VALUES (?1, ?2, ?3, ?4)",
                params![game_id, turn_id, viewer_eid as i64, def_json],
            )
            .map_err(|e| format!("Reset non-leaf orders error: {}", e))?;
            def
        };

        tx.execute(
            "UPDATE games
             SET year = ?1, num_empires = ?2, universe_json = ?3, current_turn_id = ?4, updated_at = datetime('now')
             WHERE id = ?5",
            params![
                universe.year as i64,
                universe.empires.len() as i64,
                universe_json,
                turn_id,
                game_id,
            ],
        )
        .map_err(|e| format!("Checkout update game error: {}", e))?;

        let timeline = compute_timeline_state(&tx, game_id, Some(turn_id))?;
        let seats = load_seats_for_game(&tx, game_id, Some(turn_id))?;
        tx.commit()
            .map_err(|e| format!("Checkout commit error: {}", e))?;

        Ok(Some(StoredGame {
            id: game_id,
            owner_user_id,
            name,
            mode,
            status,
            invite_code,
            seed: seed_i64 as u64,
            human_empire_id: viewer_eid,
            is_host: owner_user_id == viewer_user_id,
            universe,
            staged_orders,
            timeline,
            seats,
            viewer_submitted: false,
            public_spectate: public_spectate_i64 != 0,
        }))
    }

    pub fn rename_branch(
        &self,
        game_id: i64,
        viewer_user_id: UserId,
        old_name: &str,
        new_name: &str,
    ) -> Result<Option<usize>, DbError> {
        if old_name.chars().any(|c| c.is_control()) || new_name.chars().any(|c| c.is_control()) {
            return Err(DbError::BadRequest(
                "Branch name must not contain newlines or control characters".to_string(),
            ));
        }
        let old_trimmed = old_name.trim();
        let new_trimmed = new_name.trim();
        if old_trimmed.is_empty()
            || new_trimmed.is_empty()
            || old_trimmed.chars().count() > 48
            || new_trimmed.chars().count() > 48
        {
            return Err(DbError::BadRequest(
                "Branch name must be 1..48 characters".to_string(),
            ));
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let meta: Option<(UserId, String)> = conn
            .query_row(
                "SELECT g.owner_user_id, g.mode
                 FROM games g
                 JOIN game_players gp ON gp.game_id = g.id AND gp.user_id = ?2
                 WHERE g.id = ?1",
                params![game_id, viewer_user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Rename branch game lookup error: {}", e))?;
        let Some((owner_user_id, mode)) = meta else {
            return Ok(None);
        };
        if owner_user_id != viewer_user_id {
            return Err(DbError::Forbidden(
                "Forbidden: only the host can rename branches".to_string(),
            ));
        }
        if mode == "multi" {
            return Err(DbError::Forbidden(
                "Timeline branching is disabled in multiplayer games".to_string(),
            ));
        }
        if old_trimmed == new_trimmed {
            let cnt: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM turn_history WHERE game_id = ?1 AND branch_name = ?2",
                    params![game_id, old_trimmed],
                    |row| row.get(0),
                )
                .map_err(|e| format!("Branch check error: {}", e))?;
            return Ok(Some(cnt.max(0) as usize));
        }
        let clash: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM turn_history WHERE game_id = ?1 AND branch_name = ?2",
                params![game_id, new_trimmed],
                |row| row.get(0),
            )
            .map_err(|e| format!("Branch clash check error: {}", e))?;
        if clash > 0 {
            return Err(DbError::BadRequest(format!(
                "Branch '{}' already exists",
                new_trimmed
            )));
        }
        let changed = conn
            .execute(
                "UPDATE turn_history SET branch_name = ?1 WHERE game_id = ?2 AND branch_name = ?3",
                params![new_trimmed, game_id, old_trimmed],
            )
            .map_err(|e| format!("Rename branch error: {}", e))?;
        if changed == 0 {
            return Err(DbError::NotFound(format!(
                "Branch '{}' not found",
                old_trimmed
            )));
        }
        Ok(Some(changed))
    }

    pub fn delete_game(&self, game_id: i64, owner_user_id: UserId) -> Result<bool, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let changed = conn
            .execute(
                "DELETE FROM games WHERE id = ?1 AND owner_user_id = ?2",
                params![game_id, owner_user_id],
            )
            .map_err(|e| format!("Delete game error: {}", e))?;
        Ok(changed > 0)
    }

    pub fn rename_game(
        &self,
        game_id: i64,
        user_id: UserId,
        new_name: &str,
    ) -> Result<RenameGameOutcome, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let row: Option<(UserId, i64)> = conn
            .query_row(
                "SELECT g.owner_user_id,
                        EXISTS(SELECT 1 FROM game_players gp WHERE gp.game_id = g.id AND gp.user_id = ?2)
                 FROM games g
                 WHERE g.id = ?1",
                params![game_id, user_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Rename game lookup error: {}", e))?;
        let Some((owner_uid, is_seated_i)) = row else {
            return Ok(RenameGameOutcome::NotFound);
        };
        if owner_uid != user_id {
            return Ok(if is_seated_i != 0 {
                RenameGameOutcome::Forbidden
            } else {
                RenameGameOutcome::NotFound
            });
        }
        conn.execute(
            "UPDATE games SET name = ?1 WHERE id = ?2",
            params![new_name, game_id],
        )
        .map_err(|e| format!("Rename game update error: {}", e))?;
        Ok(RenameGameOutcome::Renamed {
            id: game_id,
            name: new_name.to_string(),
        })
    }

    pub fn set_game_public_spectate(
        &self,
        game_id: i64,
        user_id: UserId,
        public_spectate: bool,
    ) -> Result<SetSpectateOutcome, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Set spectate tx error: {}", e))?;
        let row: Option<(UserId, i64, String, i64, Option<String>, i64)> = tx
            .query_row(
                "SELECT g.owner_user_id,
                        EXISTS(SELECT 1 FROM game_players gp WHERE gp.game_id = g.id AND gp.user_id = ?2),
                        g.status,
                        g.public_spectate,
                        g.lobby_config_json,
                        (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1)
                 FROM games g
                 WHERE g.id = ?1",
                params![game_id, user_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Set spectate lookup error: {}", e))?;
        let Some((owner_uid, is_seated_i, status, cur_spec_i, cfg_raw, human_cnt)) = row else {
            return Ok(SetSpectateOutcome::NotFound);
        };
        if owner_uid != user_id {
            return Ok(if is_seated_i != 0 {
                SetSpectateOutcome::Forbidden
            } else {
                SetSpectateOutcome::NotFound
            });
        }
        let cur_public_spectate = cur_spec_i != 0;
        if public_spectate && status == "active" && human_cnt >= 2 && !cur_public_spectate {
            return Ok(SetSpectateOutcome::Conflict(
                "Cannot enable public spectating mid-match in a multiplayer game until the game finishes."
                    .to_string(),
            ));
        }

        if status == "lobby" {
            let mut next_cfg: Option<LobbyConfig> = match cfg_raw {
                Some(ref s) if !s.trim().is_empty() => Some(
                    serde_json::from_str(s)
                        .map_err(|e| format!("Deserialize lobby_config_json: {}", e))?,
                ),
                _ => None,
            };
            if let Some(ref mut cfg) = next_cfg {
                cfg.public_spectate = public_spectate;
                let cfg_json = serde_json::to_string(cfg)
                    .map_err(|e| format!("Serialize lobby_config_json: {}", e))?;
                tx.execute(
                    "UPDATE games SET public_spectate = ?1, lobby_config_json = ?2 WHERE id = ?3",
                    params![i64::from(public_spectate), cfg_json, game_id],
                )
                .map_err(|e| format!("Update lobby spectate error: {}", e))?;
            } else {
                tx.execute(
                    "UPDATE games SET public_spectate = ?1 WHERE id = ?2",
                    params![i64::from(public_spectate), game_id],
                )
                .map_err(|e| format!("Update lobby spectate flag error: {}", e))?;
            }
            if cur_public_spectate != public_spectate {
                tx.execute(
                    "UPDATE game_players SET ready = 0 WHERE game_id = ?1 AND empire_id != 1",
                    params![game_id],
                )
                .map_err(|e| format!("Reset lobby ready on spectate toggle error: {}", e))?;
            }
        } else {
            tx.execute(
                "UPDATE games SET public_spectate = ?1 WHERE id = ?2",
                params![i64::from(public_spectate), game_id],
            )
            .map_err(|e| format!("Update game spectate error: {}", e))?;
        }

        tx.commit()
            .map_err(|e| format!("Commit set spectate error: {}", e))?;
        Ok(SetSpectateOutcome::Updated {
            id: game_id,
            public_spectate,
        })
    }

    pub fn list_public_games(
        &self,
        status_filter: Option<&str>,
        game_type_filter: Option<&str>,
    ) -> Result<Vec<PublicGameSummary>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let status_norm = match status_filter.map(str::trim) {
            Some("active") | Some("ongoing") => Some("active"),
            Some("finished") => Some("finished"),
            _ => None,
        };
        let type_norm = match game_type_filter.map(str::trim) {
            Some("multi") => Some("multi"),
            Some("solo") => Some("solo"),
            _ => None,
        };

        let mut sql = String::from(
            "SELECT g.id, g.name, g.mode, g.status, g.seed, g.year, g.num_empires,
                    u.username, g.updated_at,
                    (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1) AS human_cnt,
                    (SELECT COUNT(*) FROM turn_history th WHERE th.game_id = g.id) AS turn_cnt
             FROM games g
             JOIN users u ON u.id = g.owner_user_id
             WHERE g.public_spectate = 1 AND g.status IN ('active', 'finished')",
        );
        if let Some(st) = status_norm {
            sql.push_str(&format!(" AND g.status = '{}'", st));
        }
        match type_norm {
            Some("multi") => {
                sql.push_str(
                    " AND (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1) >= 2",
                );
            }
            Some("solo") => {
                sql.push_str(
                    " AND (SELECT COUNT(*) FROM game_players gp WHERE gp.game_id = g.id AND gp.is_human = 1) <= 1",
                );
            }
            _ => {}
        }
        sql.push_str(" ORDER BY g.updated_at DESC, g.id DESC LIMIT 200");

        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("List public games prepare error: {}", e))?;
        let rows = stmt
            .query_map([], |row| {
                let seed_i64: i64 = row.get(4)?;
                let year_i64: i64 = row.get(5)?;
                let num_emp_i64: i64 = row.get(6)?;
                let human_cnt_i64: i64 = row.get(9)?;
                let turn_cnt_i64: i64 = row.get(10)?;
                Ok(PublicGameSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    mode: row.get(2)?,
                    status: row.get(3)?,
                    seed: seed_i64 as u64,
                    year: year_i64.max(0) as u32,
                    num_empires: num_emp_i64.max(0) as usize,
                    host_username: row.get(7)?,
                    human_players: Vec::new(),
                    human_count: human_cnt_i64.max(0) as usize,
                    turn_count: turn_cnt_i64.max(0) as usize,
                    updated_at: row.get(8)?,
                })
            })
            .map_err(|e| format!("List public games query error: {}", e))?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r.map_err(|e| format!("List public games row error: {}", e))?);
        }

        if !list.is_empty() {
            let mut players_stmt = conn
                .prepare(
                    "SELECT gp.game_id, u.username
                     FROM game_players gp
                     JOIN games g ON g.id = gp.game_id
                     JOIN users u ON u.id = gp.user_id
                     WHERE g.public_spectate = 1 AND g.status IN ('active', 'finished')
                       AND gp.is_human = 1
                     ORDER BY gp.game_id ASC, gp.empire_id ASC",
                )
                .map_err(|e| format!("Public game players prepare error: {}", e))?;
            let player_rows = players_stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| format!("Public game players query error: {}", e))?;
            let mut by_game: HashMap<i64, Vec<String>> = HashMap::new();
            for pr in player_rows {
                let (gid, uname) =
                    pr.map_err(|e| format!("Public game players row error: {}", e))?;
                by_game.entry(gid).or_default().push(uname);
            }
            for item in &mut list {
                if let Some(names) = by_game.remove(&item.id) {
                    item.human_players = names;
                }
            }
        }

        Ok(list)
    }

    pub fn load_public_game_status(
        &self,
        game_id: i64,
    ) -> Result<Option<PublicGameStatus>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let row: Option<(String, String, Option<i64>, i64, i64)> = conn
            .query_row(
                "SELECT name, status, current_turn_id, year,
                        (SELECT COUNT(*) FROM turn_history th WHERE th.game_id = g.id)
                 FROM games g
                 WHERE g.id = ?1 AND g.public_spectate = 1 AND g.status IN ('active', 'finished')",
                params![game_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(|e| format!("Public game status lookup error: {}", e))?;
        let Some((name, status, cur_tid, fallback_year_i, turn_cnt_i)) = row else {
            return Ok(None);
        };
        let (latest_turn_id, year) = if turn_cnt_i > 0 {
            resolve_active_branch_tip_tx(&conn, game_id, cur_tid)?
        } else {
            (0, fallback_year_i.max(0) as u32)
        };
        Ok(Some(PublicGameStatus {
            game_id,
            name,
            status,
            year,
            latest_turn_id,
            turn_count: turn_cnt_i.max(0) as usize,
            public_spectate: true,
        }))
    }

    pub fn load_public_game_snapshot(
        &self,
        game_id: i64,
        turn_id: Option<i64>,
    ) -> Result<Option<StoredGame>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let meta: Option<(UserId, String, String, String, i64, Option<i64>)> = conn
            .query_row(
                "SELECT owner_user_id, name, mode, status, seed, current_turn_id
                 FROM games
                 WHERE id = ?1 AND public_spectate = 1 AND status IN ('active', 'finished')",
                params![game_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("Public snapshot game lookup error: {}", e))?;
        let Some((owner_user_id, name, mode, status, seed_i64, current_turn_id)) = meta else {
            return Ok(None);
        };

        let target_tid = match turn_id {
            Some(tid) => tid,
            None => resolve_active_branch_tip_tx(&conn, game_id, current_turn_id)?.0,
        };

        let turn_u_json: Option<String> = conn
            .query_row(
                "SELECT universe_json FROM turn_history WHERE id = ?1 AND game_id = ?2",
                params![target_tid, game_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("Public snapshot turn lookup error: {}", e))?;
        let Some(universe_json) = turn_u_json else {
            return Ok(None);
        };

        let timeline = compute_timeline_state(&conn, game_id, Some(target_tid))?;
        let seats = load_seats_for_game(&conn, game_id, None)?;
        drop(conn);
        let universe: UniverseState = serde_json::from_str(&universe_json)
            .map_err(|e| format!("Deserialize public snapshot universe: {}", e))?;
        let default_emp_id = universe.empires.keys().next().copied().unwrap_or(1);

        Ok(Some(StoredGame {
            id: game_id,
            owner_user_id,
            name,
            mode,
            status,
            invite_code: None,
            seed: seed_i64 as u64,
            human_empire_id: default_emp_id,
            is_host: false,
            universe,
            staged_orders: EmpireOrders::default(),
            timeline,
            seats,
            viewer_submitted: false,
            public_spectate: true,
        }))
    }

    pub fn list_public_turn_history(
        &self,
        game_id: i64,
        pov_empire_id: Option<EmpireId>,
    ) -> Result<Option<(i64, Vec<TurnNodeMeta>)>, DbError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let game_row: Option<Option<i64>> = conn
            .query_row(
                "SELECT current_turn_id
                 FROM games
                 WHERE id = ?1 AND public_spectate = 1 AND status IN ('active', 'finished')",
                params![game_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Public history game lookup error: {}", e))?;
        let Some(cur_tid_opt) = game_row else {
            return Ok(None);
        };

        let tip_id = resolve_active_branch_tip_tx(&conn, game_id, cur_tid_opt)
            .map(|(id, _)| id)
            .unwrap_or(0);
        let cache_emp_i64 = pov_empire_id.map(|e| e as i64).unwrap_or(0);

        let raw_rows: Vec<HistoryRawRow> = {
            let mut stmt = conn
                .prepare(
                    "SELECT th.id, th.parent_id, th.year, th.branch_name, tbs.summary_json,
                            CASE WHEN tbs.summary_json IS NULL THEN th.replays_json ELSE NULL END,
                            th.created_at
                     FROM turn_history th
                     LEFT JOIN turn_battle_summaries tbs
                       ON tbs.turn_id = th.id AND tbs.empire_id = ?2
                     WHERE th.game_id = ?1
                     ORDER BY th.id ASC",
                )
                .map_err(|e| format!("Public history prepare error: {}", e))?;
            let rows = stmt
                .query_map(params![game_id, cache_emp_i64], |row| {
                    let yr_i: i64 = row.get(2)?;
                    Ok(HistoryRawRow {
                        id: row.get(0)?,
                        parent_id: row.get(1)?,
                        year: yr_i as u32,
                        branch_name: row.get(3)?,
                        sum_opt: row.get(4)?,
                        raw_replays_opt: row.get(5)?,
                        created_at: row.get(6)?,
                        stats_raw: String::new(),
                    })
                })
                .map_err(|e| format!("Public history query error: {}", e))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| format!("Public history row error: {}", e))?);
            }
            out
        };

        let mut nodes = Vec::with_capacity(raw_rows.len());
        let needs_tx = raw_rows.iter().any(|r| r.sum_opt.is_none());
        let teams = if needs_tx && pov_empire_id.is_some() {
            load_game_teams(&conn, game_id)?
        } else {
            BTreeMap::new()
        };
        let tx_opt = if needs_tx {
            Some(
                conn.transaction()
                    .map_err(|e| format!("Public battle summary cache tx error: {}", e))?,
            )
        } else {
            None
        };

        for row in raw_rows {
            let summary: TurnBattleSummary = if let Some(s) = row.sum_opt {
                serde_json::from_str(&s).unwrap_or_default()
            } else {
                let parsed: Vec<BattleReplay> = row
                    .raw_replays_opt
                    .as_deref()
                    .and_then(|rj| serde_json::from_str(rj).ok())
                    .unwrap_or_default();
                if let Some(ref tx) = tx_opt {
                    if let Some(eid) = pov_empire_id {
                        ensure_battle_summary_for_turn(tx, game_id, row.id, eid, &teams, &parsed)?
                    } else {
                        ensure_galaxy_battle_summary_for_turn(tx, game_id, row.id, &parsed)?
                    }
                } else if let Some(eid) = pov_empire_id {
                    summarize_replays_for_empire(&parsed, eid, &teams)
                } else {
                    summarize_all_replays(&parsed)
                }
            };
            nodes.push(TurnNodeMeta {
                id: row.id,
                parent_id: row.parent_id,
                year: row.year,
                branch_name: row.branch_name,
                has_battles: summary.battle_count > 0,
                battle_count: summary.battle_count,
                friendly_ships_lost: summary.friendly_ships_lost,
                enemy_ships_lost: summary.enemy_ships_lost,
                friendly_kt_lost: summary.friendly_kt_lost,
                enemy_kt_lost: summary.enemy_kt_lost,
                battles: summary.battles,
                created_at: row.created_at,
            });
        }
        if let Some(tx) = tx_opt {
            tx.commit()
                .map_err(|e| format!("Commit public battle summary cache error: {}", e))?;
        }

        let head_id = if tip_id > 0 {
            tip_id
        } else {
            nodes.last().map(|n| n.id).unwrap_or(0)
        };
        Ok(Some((head_id, nodes)))
    }

    pub fn load_public_turn_replays(
        &self,
        game_id: i64,
        turn_id: i64,
        pov_empire_id: Option<EmpireId>,
    ) -> Result<Option<(u32, Vec<BattleReplay>)>, DbError> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;
        let exists_opt: Option<i64> = conn
            .query_row(
                "SELECT id FROM games WHERE id = ?1 AND public_spectate = 1 AND status IN ('active', 'finished')",
                params![game_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Public turn replays game lookup error: {}", e))?;
        if exists_opt.is_none() {
            return Ok(None);
        }

        let turn_row: Option<(i64, String)> = conn
            .query_row(
                "SELECT year, replays_json FROM turn_history WHERE id = ?1 AND game_id = ?2",
                params![turn_id, game_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("Public turn replays lookup error: {}", e))?;
        let Some((year_i, replays_json)) = turn_row else {
            return Ok(None);
        };
        let trimmed = replays_json.trim();
        let all_replays: Vec<BattleReplay> = if trimmed.is_empty() || trimmed == "[]" {
            Vec::new()
        } else {
            serde_json::from_str(trimmed)
                .map_err(|e| format!("Deserialize public turn replays {}: {}", turn_id, e))?
        };
        let visible = if let Some(eid) = pov_empire_id {
            let teams = load_game_teams(&conn, game_id)?;
            all_replays
                .into_iter()
                .filter(|r| {
                    r.participants
                        .iter()
                        .any(|&p| same_team_map(&teams, eid, p))
                })
                .collect()
        } else {
            all_replays
        };
        Ok(Some((year_i as u32, visible)))
    }

    #[allow(clippy::type_complexity)]
    pub fn load_public_score_series(
        &self,
        game_id: i64,
        branch_override: Option<&str>,
        turn_id_override: Option<i64>,
    ) -> Result<
        Option<(
            StoredGame,
            String,
            Vec<(TurnNodeMeta, Vec<EmpireTurnStats>)>,
        )>,
        DbError,
    > {
        let Some(stored) = self.load_public_game_snapshot(game_id, turn_id_override)? else {
            return Ok(None);
        };

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "DB lock poisoned".to_string())?;

        // Lazily backfill any uncached score stats for this game only.
        let missing: Vec<(i64, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT th.id, th.universe_json
                     FROM turn_history th
                     LEFT JOIN turn_score_cache sc ON sc.turn_id = th.id
                     WHERE th.game_id = ?1 AND sc.turn_id IS NULL
                     ORDER BY th.id ASC",
                )
                .map_err(|e| format!("Public score cache missing query error: {}", e))?;
            let rows = stmt
                .query_map(params![game_id], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| format!("Public score cache missing map error: {}", e))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| format!("Public score cache missing row error: {}", e))?);
            }
            out
        };
        if !missing.is_empty() {
            let tx = conn
                .transaction()
                .map_err(|e| format!("Public score cache backfill tx error: {}", e))?;
            for (tid, u_json) in missing {
                let u: UniverseState = serde_json::from_str(&u_json)
                    .map_err(|e| format!("Deserialize universe for score cache {}: {}", tid, e))?;
                let s_json = serde_json::to_string(&compute_empire_turn_stats(&u))
                    .map_err(|e| format!("Serialize score cache {}: {}", tid, e))?;
                tx.execute(
                    "INSERT OR REPLACE INTO turn_score_cache (turn_id, game_id, stats_json)
                     VALUES (?1, ?2, ?3)",
                    params![tid, game_id, s_json],
                )
                .map_err(|e| format!("Insert score cache {} error: {}", tid, e))?;
            }
            tx.commit()
                .map_err(|e| format!("Commit public score cache backfill error: {}", e))?;
        }

        let raw_rows: Vec<HistoryRawRow> = {
            let mut stmt = conn
                .prepare(
                    "SELECT th.id, th.parent_id, th.year, th.branch_name, tbs.summary_json,
                            CASE WHEN tbs.summary_json IS NULL THEN th.replays_json ELSE NULL END,
                            th.created_at, sc.stats_json
                     FROM turn_history th
                     JOIN turn_score_cache sc ON sc.turn_id = th.id
                     LEFT JOIN turn_battle_summaries tbs
                       ON tbs.turn_id = th.id AND tbs.empire_id = 0
                     WHERE th.game_id = ?1
                     ORDER BY th.id ASC",
                )
                .map_err(|e| format!("Public score series query prepare error: {}", e))?;
            let rows = stmt
                .query_map(params![game_id], |row| {
                    let yr_i: i64 = row.get(2)?;
                    Ok(HistoryRawRow {
                        id: row.get(0)?,
                        parent_id: row.get(1)?,
                        year: yr_i as u32,
                        branch_name: row.get(3)?,
                        sum_opt: row.get(4)?,
                        raw_replays_opt: row.get(5)?,
                        created_at: row.get(6)?,
                        stats_raw: row.get(7)?,
                    })
                })
                .map_err(|e| format!("Public score series query error: {}", e))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| format!("Public score series row error: {}", e))?);
            }
            out
        };

        let needs_tx = raw_rows.iter().any(|r| r.sum_opt.is_none());
        let tx_opt = if needs_tx {
            Some(
                conn.transaction()
                    .map_err(|e| format!("Public score summary cache tx error: {}", e))?,
            )
        } else {
            None
        };

        let mut all_rows: Vec<(TurnNodeMeta, Vec<EmpireTurnStats>)> =
            Vec::with_capacity(raw_rows.len());
        for row in raw_rows {
            let summary: TurnBattleSummary = if let Some(s) = row.sum_opt {
                serde_json::from_str(&s).unwrap_or_default()
            } else {
                let parsed: Vec<BattleReplay> = row
                    .raw_replays_opt
                    .as_deref()
                    .and_then(|rj| serde_json::from_str(rj).ok())
                    .unwrap_or_default();
                if let Some(ref tx) = tx_opt {
                    ensure_galaxy_battle_summary_for_turn(tx, game_id, row.id, &parsed)?
                } else {
                    summarize_all_replays(&parsed)
                }
            };
            let stats: Vec<EmpireTurnStats> =
                serde_json::from_str(&row.stats_raw).unwrap_or_default();
            let meta = TurnNodeMeta {
                id: row.id,
                parent_id: row.parent_id,
                year: row.year,
                branch_name: row.branch_name,
                has_battles: summary.battle_count > 0,
                battle_count: summary.battle_count,
                friendly_ships_lost: summary.friendly_ships_lost,
                enemy_ships_lost: summary.enemy_ships_lost,
                friendly_kt_lost: summary.friendly_kt_lost,
                enemy_kt_lost: summary.enemy_kt_lost,
                battles: summary.battles,
                created_at: row.created_at,
            };
            all_rows.push((meta, stats));
        }
        if let Some(tx) = tx_opt {
            tx.commit()
                .map_err(|e| format!("Commit public score summary cache error: {}", e))?;
        }

        if all_rows.is_empty() {
            let cur_stats = compute_empire_turn_stats(&stored.universe);
            let fallback_meta = TurnNodeMeta {
                id: stored.timeline.current_turn_id,
                parent_id: None,
                year: stored.universe.year,
                branch_name: stored.timeline.branch_name.clone(),
                has_battles: false,
                battle_count: 0,
                friendly_ships_lost: 0,
                enemy_ships_lost: 0,
                friendly_kt_lost: 0,
                enemy_kt_lost: 0,
                battles: Vec::new(),
                created_at: String::new(),
            };
            let branch = stored.timeline.branch_name.clone();
            return Ok(Some((stored, branch, vec![(fallback_meta, cur_stats)])));
        }

        let mut by_id: HashMap<i64, usize> = HashMap::with_capacity(all_rows.len());
        let mut tip_by_branch: HashMap<String, usize> = HashMap::new();
        for (idx, (meta, _)) in all_rows.iter().enumerate() {
            by_id.insert(meta.id, idx);
            tip_by_branch.insert(meta.branch_name.clone(), idx);
        }

        let requested = branch_override.map(str::trim).filter(|s| !s.is_empty());
        let active_branch = if let Some(req_b) = requested {
            if tip_by_branch.contains_key(req_b) {
                req_b.to_string()
            } else {
                stored.timeline.branch_name.clone()
            }
        } else {
            stored.timeline.branch_name.clone()
        };

        let tip_idx = tip_by_branch
            .get(&active_branch)
            .copied()
            .or_else(|| by_id.get(&stored.timeline.current_turn_id).copied())
            .unwrap_or(all_rows.len() - 1);

        let mut path_indices = Vec::new();
        let mut seen = HashSet::new();
        let mut cur_opt = Some(tip_idx);
        while let Some(i) = cur_opt {
            let tid = all_rows[i].0.id;
            if !seen.insert(tid) {
                break;
            }
            path_indices.push(i);
            cur_opt = all_rows[i]
                .0
                .parent_id
                .and_then(|pid| by_id.get(&pid).copied());
        }
        path_indices.reverse();
        let series: Vec<(TurnNodeMeta, Vec<EmpireTurnStats>)> = path_indices
            .into_iter()
            .map(|i| all_rows[i].clone())
            .collect();

        Ok(Some((stored, active_branch, series)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::galaxy::generate_galaxy;

    #[test]
    fn db_schema_version_is_stamped_and_mismatched_versions_are_rejected() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = format!("/tmp/stars_schema_ver_{}.db", ts);

        // 1. Brand-new DB stamps PRAGMA user_version = SCHEMA_VERSION (2).
        {
            let db = Db::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
            assert_eq!(SCHEMA_VERSION, 2);
            db.create_user("tunky", "tunky", "hash_tunky").unwrap();
        }

        // 2. Server rejects an older v1 DB and an unstamped v0 DB with existing tables.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        }
        let err_v2_from_v1 = match Db::open(&path) {
            Ok(_) => panic!("expected v2 server to reject unmigrated v1 db"),
            Err(e) => e,
        };
        assert!(err_v2_from_v1.contains("user_version = 1"));
        assert!(err_v2_from_v1.contains("SCHEMA_VERSION = 2"));
        assert!(err_v2_from_v1.contains("MIGRATIONS.md"));

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA user_version = 0;").unwrap();
        }
        let err_v2_from_v0 = match Db::open(&path) {
            Ok(_) => panic!("expected v2 server to reject unstamped existing db"),
            Err(e) => e,
        };
        assert!(err_v2_from_v0.contains("user_version = 0"));
        assert!(err_v2_from_v0.contains("SCHEMA_VERSION = 2"));

        // 3. Future server expecting SCHEMA_VERSION = 3 rejects a v2 DB, and v2 rejects a newer v3 DB.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA user_version = 2;").unwrap();
        }
        let err_v3_from_v2 = match Db::open_with_expected_version(&path, 3) {
            Ok(_) => panic!("expected v3 server to reject unmigrated v2 db"),
            Err(e) => e,
        };
        assert!(err_v3_from_v2.contains("user_version = 2"));
        assert!(err_v3_from_v2.contains("SCHEMA_VERSION = 3"));

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA user_version = 3;").unwrap();
        }
        let err_v2_from_v3 = match Db::open(&path) {
            Ok(_) => panic!("expected v2 server to reject newer v3 db"),
            Err(e) => e,
        };
        assert!(err_v2_from_v3.contains("user_version = 3"));
        assert!(err_v2_from_v3.contains("SCHEMA_VERSION = 2"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn lobby_errors_carry_a_kind_the_api_can_map() {
        let db = Db::open(":memory:").unwrap();
        let host = db.create_user("host", "host", "hash_host").unwrap();
        let cfg: LobbyConfig = serde_json::from_value(serde_json::json!({
            "seed": 1, "universe_size": "tiny", "universe_density": "normal",
            "name_theme": "astronomical", "num_planets": 12, "width": 200.0, "height": 200.0,
            "public_scores": true, "public_spectate": false,
            "enable_wormholes": false, "enable_mystery_trader": false,
        }))
        .unwrap();
        let seat = |eid: EmpireId| NewLobbySeat {
            empire_id: eid,
            user_id: (eid == 1).then_some(host.id),
            is_human: true,
            team_id: eid as u8,
            ai_difficulty: "Standard".to_string(),
            race: None,
            ready: false,
        };

        let too_few = db.create_lobby(host.id, "L", "CODE01", &cfg, &[seat(1)]);
        assert!(matches!(too_few, Err(DbError::BadRequest(_))));

        let lobby = db
            .create_lobby(host.id, "L", "CODE02", &cfg, &[seat(1), seat(2)])
            .unwrap();
        let gid = lobby.game_id;
        assert!(matches!(
            db.finalize_lobby_start(gid, host.id, &generate_galaxy(1, 12, 2)),
            Err(DbError::BadRequest(m)) if m.contains("must be filled")
        ));
        assert!(matches!(
            db.load_game(gid, host.id),
            Err(DbError::Conflict(_))
        ));
        assert!(matches!(
            db.join_lobby_by_code("NOPE", host.id),
            Err(DbError::NotFound(_))
        ));
    }

    #[test]
    fn battle_summaries_and_replays_filter_fog_of_war_per_empire() {
        use sim_core::state::{
            ComponentId, HullId, Minerals, ShipDesign, SlotAssignment, StackSnapshot,
        };

        let scout = ShipDesign {
            id: 1,
            name: "Scout".to_string(),
            hull: HullId::Scout,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        };
        let station = ShipDesign {
            id: 2,
            name: "Orbital Fort".to_string(),
            hull: HullId::OrbitalFort,
            slots: vec![],
        };
        let (scout_kt, scout_sb) = design_combat_tonnage_kt(&scout);
        let (fort_kt, fort_sb) = design_combat_tonnage_kt(&station);
        assert!(scout_kt > 0 && !scout_sb);
        assert!(fort_kt > 0 && fort_sb);

        // Replay 0: Empire #2 vs AI #3 (unseen by Empire #1, visible to Empire #2!)
        let emp2_vs_3 = BattleReplay {
            year: 2401,
            location_x: 10.0,
            location_y: 20.0,
            planet_name: Some("Hidden Rim".to_string()),
            participants: vec![2, 3],
            initial_stacks: vec![StackSnapshot {
                stack_id: 1,
                empire_id: 2,
                design: scout.clone(),
                count: 5,
                start_x: 1,
                start_y: 1,
                max_shields: 0,
                max_armor: 100,
                battle_speed: 1.0,
                shields_per_ship: 0,
                has_shield_regen: false,
            }],
            events: vec![BattleEvent::FireBeam {
                attacker: 2,
                target: 1,
                weapon_name: "Laser".to_string(),
                shield_dmg: 0,
                armor_dmg: 100,
                kills: 4,
            }],
            winner_empire: Some(3),
            salvage: Minerals::zero(),
        };

        // Replay 1: Empire #1 vs Empire #2 at Sol
        let emp1_vs_2 = BattleReplay {
            year: 2401,
            location_x: 50.0,
            location_y: 60.0,
            planet_name: Some("Sol".to_string()),
            participants: vec![1, 2],
            initial_stacks: vec![
                StackSnapshot {
                    stack_id: 1,
                    empire_id: 1,
                    design: scout.clone(),
                    count: 4,
                    start_x: 1,
                    start_y: 5,
                    max_shields: 0,
                    max_armor: 80,
                    battle_speed: 1.25,
                    shields_per_ship: 0,
                    has_shield_regen: false,
                },
                StackSnapshot {
                    stack_id: 2,
                    empire_id: 2,
                    design: scout.clone(),
                    count: 3,
                    start_x: 8,
                    start_y: 5,
                    max_shields: 0,
                    max_armor: 60,
                    battle_speed: 1.25,
                    shields_per_ship: 0,
                    has_shield_regen: false,
                },
                StackSnapshot {
                    stack_id: 3,
                    empire_id: 2,
                    design: station,
                    count: 1,
                    start_x: 9,
                    start_y: 5,
                    max_shields: 0,
                    max_armor: 100,
                    battle_speed: 0.0,
                    shields_per_ship: 0,
                    has_shield_regen: false,
                },
            ],
            events: vec![
                BattleEvent::FireBeam {
                    attacker: 2,
                    target: 1,
                    weapon_name: "Laser".to_string(),
                    shield_dmg: 0,
                    armor_dmg: 40,
                    kills: 2,
                },
                BattleEvent::FireTorpedo {
                    attacker: 1,
                    target: 2,
                    weapon_name: "Alpha Torp".to_string(),
                    shots: 4,
                    hits: 3,
                    shield_dmg: 0,
                    armor_dmg: 60,
                    kills: 3,
                },
                BattleEvent::FireBeam {
                    attacker: 1,
                    target: 3,
                    weapon_name: "Laser".to_string(),
                    shield_dmg: 0,
                    armor_dmg: 100,
                    kills: 1,
                },
            ],
            winner_empire: Some(1),
            salvage: Minerals::new(10, 5, 5),
        };

        let db = Db::open(":memory:").unwrap();
        let u1 = db.create_user("tunky", "tunky", "hash_tunky").unwrap();
        let u2 = db.create_user("bob", "bob", "hash_bob").unwrap();
        let cfg = LobbyConfig {
            seed: Some(42),
            universe_size: "tiny".to_string(),
            universe_density: "normal".to_string(),
            name_theme: "astronomical".to_string(),
            num_planets: 12,
            width: 400.0,
            height: 400.0,
            public_scores: true,
            public_spectate: true,
            enable_wormholes: false,
            enable_mystery_trader: false,
        };
        let lobby = db
            .create_lobby(
                u1.id,
                "Fog Battle MP",
                "CODE1234",
                &cfg,
                &[
                    NewLobbySeat {
                        empire_id: 1,
                        user_id: Some(u1.id),
                        is_human: true,
                        team_id: 1,
                        ai_difficulty: "Standard".to_string(),
                        race: None,
                        ready: true,
                    },
                    NewLobbySeat {
                        empire_id: 2,
                        user_id: None,
                        is_human: true,
                        team_id: 2,
                        ai_difficulty: "Standard".to_string(),
                        race: None,
                        ready: false,
                    },
                    NewLobbySeat {
                        empire_id: 3,
                        user_id: None,
                        is_human: false,
                        team_id: 3,
                        ai_difficulty: "Standard".to_string(),
                        race: None,
                        ready: false,
                    },
                ],
            )
            .unwrap();
        db.join_lobby_by_code("CODE1234", u2.id).unwrap();
        db.update_lobby_seat(
            lobby.game_id,
            u2.id,
            LobbySeatAction::UpdateSelf {
                race: None,
                ready: Some(true),
            },
        )
        .unwrap();

        let mut u = generate_galaxy(42, 12, 3);
        db.finalize_lobby_start(lobby.game_id, u1.id, &u).unwrap();

        // Turn 2401: Empire #2 vs AI #3 -> u1 sees 0 battles, u2 sees 1 battle!
        u.year = 2401;
        db.save_universe(
            lobby.game_id,
            u1.id,
            &u,
            &EmpireOrders::default(),
            Some(std::slice::from_ref(&emp2_vs_3)),
            None,
            None,
        )
        .unwrap();

        // Turn 2402: Both battles -> u1 sees ONLY Sol at replay_index 0; u2 sees 2 battles!
        u.year = 2402;
        db.save_universe(
            lobby.game_id,
            u1.id,
            &u,
            &EmpireOrders::default(),
            Some(&[emp2_vs_3, emp1_vs_2]),
            None,
            None,
        )
        .unwrap();

        let (head1, nodes1) = db.list_turn_history(lobby.game_id, u1.id).unwrap().unwrap();
        let (_head2, nodes2) = db.list_turn_history(lobby.game_id, u2.id).unwrap().unwrap();
        assert_eq!(nodes1.len(), 3);
        assert!(!nodes1[1].has_battles);
        assert!(nodes2[1].has_battles);
        assert_eq!(nodes2[1].battle_count, 1);

        assert_eq!(nodes1[2].battle_count, 1);
        assert_eq!(nodes1[2].friendly_ships_lost, 2);
        assert_eq!(nodes1[2].enemy_ships_lost, 4);
        assert_eq!(nodes1[2].friendly_kt_lost, 2 * scout_kt);
        assert_eq!(nodes1[2].enemy_kt_lost, 3 * scout_kt + fort_kt);
        assert_eq!(nodes1[2].battles[0].replay_index, 0);
        assert_eq!(nodes1[2].battles[0].location_label, "Sol");
        assert!(nodes1[2].battles[0].enemy_starbase_lost);
        assert!(!nodes1[2].battles[0].friendly_starbase_lost);

        // User 2 lost 3 scouts + 1 fort at Sol in replay 1 (friendly for u2)
        assert_eq!(nodes2[2].battle_count, 2);
        assert_eq!(nodes2[2].battles[1].location_label, "Sol");
        assert!(nodes2[2].battles[1].friendly_starbase_lost);

        let (yr, vis_replays_1) = db
            .load_turn_replays(lobby.game_id, u1.id, nodes1[2].id)
            .unwrap()
            .unwrap();
        assert_eq!(yr, 2402);
        assert_eq!(vis_replays_1.len(), 1);
        assert_eq!(vis_replays_1[0].planet_name.as_deref(), Some("Sol"));
        assert_eq!(
            db.load_game(lobby.game_id, u1.id)
                .unwrap()
                .unwrap()
                .timeline
                .current_turn_id,
            head1
        );
    }

    #[test]
    fn private_multiplayer_anti_peek_unlocks_when_finished() {
        let db = Db::open(":memory:").unwrap();
        let u1 = db.create_user("host_u", "host_u", "hash_h").unwrap();
        let u2 = db.create_user("guest_u", "guest_u", "hash_g").unwrap();
        let cfg = LobbyConfig {
            seed: Some(99),
            universe_size: "tiny".to_string(),
            universe_density: "normal".to_string(),
            name_theme: "astronomical".to_string(),
            num_planets: 12,
            width: 400.0,
            height: 400.0,
            public_scores: true,
            public_spectate: false,
            enable_wormholes: false,
            enable_mystery_trader: false,
        };
        let lobby = db
            .create_lobby(
                u1.id,
                "Private MP Match",
                "PRIV1234",
                &cfg,
                &[
                    NewLobbySeat {
                        empire_id: 1,
                        user_id: Some(u1.id),
                        is_human: true,
                        team_id: 1,
                        ai_difficulty: "Standard".to_string(),
                        race: None,
                        ready: true,
                    },
                    NewLobbySeat {
                        empire_id: 2,
                        user_id: Some(u2.id),
                        is_human: true,
                        team_id: 2,
                        ai_difficulty: "Standard".to_string(),
                        race: None,
                        ready: true,
                    },
                ],
            )
            .unwrap();
        let u = generate_galaxy(99, 12, 2);
        db.finalize_lobby_start(lobby.game_id, u1.id, &u).unwrap();

        // While active, flipping private 2-human MP game ON returns Conflict
        assert!(matches!(
            db.set_game_public_spectate(lobby.game_id, u1.id, true)
                .unwrap(),
            SetSpectateOutcome::Conflict(_)
        ));
        assert!(db.list_public_games(None, None).unwrap().is_empty());

        // Once status becomes finished, host can publish it
        db.save_universe(
            lobby.game_id,
            u1.id,
            &u,
            &EmpireOrders::default(),
            Some(&[]),
            None,
            Some("finished"),
        )
        .unwrap();
        assert_eq!(
            db.set_game_public_spectate(lobby.game_id, u1.id, true)
                .unwrap(),
            SetSpectateOutcome::Updated {
                id: lobby.game_id,
                public_spectate: true,
            }
        );
        let pub_list = db
            .list_public_games(Some("finished"), Some("multi"))
            .unwrap();
        assert_eq!(pub_list.len(), 1);
        assert_eq!(pub_list[0].id, lobby.game_id);
    }
}
