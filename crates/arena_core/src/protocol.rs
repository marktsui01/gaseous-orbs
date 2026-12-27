use crate::chunks::{ArenaScorePoint, ArenaTurnBattleSummary};
use serde::{Deserialize, Serialize};
use sim_core::state::{
    EmpireId, EmpireOrders, FleetOp, PlayerView, MAX_FLEET_WAYPOINTS,
    MAX_ORDER_DELETE_DESIGNS, MAX_ORDER_DETONATE_MINEFIELDS, MAX_ORDER_FLEET_ENTRIES,
    MAX_ORDER_FLEET_OPS, MAX_ORDER_NEW_DESIGNS, MAX_ORDER_PLANET_ENTRIES, MAX_PLANET_QUEUE_ITEMS,
};
use std::collections::BTreeMap;

pub const ARENA_PROTOCOL_VERSION: u32 = 1;
pub const MAX_BOT_STATE_BYTES: usize = 64 * 1024;
pub const MAX_ORDER_NAME_CHARS: usize = 48;
pub const DEFAULT_TIME_BUDGET_MS: u32 = 200;
pub const DEFAULT_MAX_ARENA_TURNS: u32 = 500;
pub const TURN_CHUNK_SIZE: usize = 10;
pub const WASM_MAGIC_V1: [u8; 8] = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotCategory {
    #[default]
    Algorithmic,
    Llm,
    Hybrid,
}

impl BotCategory {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "algorithmic" | "algo" => Some(Self::Algorithmic),
            "llm" | "agent" => Some(Self::Llm),
            "hybrid" => Some(Self::Hybrid),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Algorithmic => "algorithmic",
            Self::Llm => "llm",
            Self::Hybrid => "hybrid",
        }
    }
}

/// Turn input sent to both Stage 1 (HTTP/stdio) and Stage 2 (WASM) bots.
/// Security invariant: NEVER contains `universe.seed` or any derived galaxy seed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotTurnRequest {
    pub protocol_version: u32,
    pub match_id: String,
    pub game_index: usize,
    pub total_games: usize,
    pub turn_index: u32,
    pub year: u32,
    pub time_budget_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel_budget: Option<u64>,
    #[serde(default)]
    pub bot_state: Option<String>,
    pub view: PlayerView,
}

/// Turn output returned by both Stage 1 and Stage 2 bots.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BotTurnResponse {
    pub orders: EmpireOrders,
    #[serde(default)]
    pub bot_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameResultSummary {
    pub game_index: usize,
    pub pair_index: usize,
    pub bot_empire_id: EmpireId,
    pub opp_prt: String,
    pub opp_label: String,
    pub map_size: String,
    pub winner_empire: Option<EmpireId>,
    pub bot_score: u64,
    pub opp_score: u64,
    pub final_year: u32,
    pub bot_planets: u32,
    pub opp_planets: u32,
    pub fault_count: u32,
    #[serde(default)]
    pub forfeited: bool,
}

/// Structured fault codes reported by the WASM sandbox or remote `/step` (`docs/arena_api.md` §4.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BotFaultCode {
    TrapOutOfFuel,
    Timeout,
    TrapOutOfMemory,
    TrapStackOverflow,
    TrapWasmFault,
    ExitNonZero,
    StdoutTooLarge,
    InvalidJson,
    InvalidOrders,
    BotStateTooLarge,
    SelfReported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultEvent {
    pub empire_id: EmpireId,
    pub year: u32,
    pub code: BotFaultCode,
}

/// Rejection codes returned when validating a Stage 2 WASM bot (`docs/arena_api.md` §9.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RejectCode {
    WasmInvalid,
    UnsupportedImport,
    UnsupportedFeature,
    NoStartExport,
    CompileTimeout,
    CompileOutOfMemory,
    CompiledTooLarge,
    SmokeTestFault,
    WorkerError,
}

/// Owner-only structured validation metrics — strictly numbers and enums, zero bot text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub status: String,
    pub reject_code: Option<RejectCode>,
    pub fault_code: Option<BotFaultCode>,
    pub turns_run: u32,
    pub max_fuel_used: u64,
    pub fuel_limit: u64,
    pub peak_memory_bytes: u64,
    pub memory_limit_bytes: u64,
    pub max_stdout_bytes: u64,
    pub stdout_limit_bytes: u64,
    pub compiled_size_bytes: u64,
    pub validated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WorkerFailCode {
    WasmFetchFailed,
    WasmHashMismatch,
    CompileTimeout,
    CompileOutOfMemory,
    WorkerInternalError,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerLimits {
    pub fuel_per_turn: u64,
    pub wall_ms_per_turn: u32,
    pub memory_bytes: usize,
    pub stack_bytes: usize,
    pub stdout_bytes: usize,
    pub bot_state_bytes: usize,
    pub cwasm_max_bytes: usize,
    pub compile_timeout_secs: u64,
    pub compile_memory_bytes: u64,
    pub max_consecutive_faults: u32,
}

pub const DEFAULT_COMPILE_TIMEOUT_SECS: u64 = 60;
pub const DEFAULT_SERIES_COMPILE_TIMEOUT_SECS: u64 = 90;

impl Default for WorkerLimits {
    fn default() -> Self {
        Self {
            fuel_per_turn: 1_000_000_000,
            wall_ms_per_turn: 3_000,
            memory_bytes: 32 * 1024 * 1024,
            stack_bytes: 512 * 1024,
            stdout_bytes: 512 * 1024,
            bot_state_bytes: MAX_BOT_STATE_BYTES,
            cwasm_max_bytes: 32 * 1024 * 1024,
            compile_timeout_secs: DEFAULT_COMPILE_TIMEOUT_SECS,
            compile_memory_bytes: 256 * 1024 * 1024,
            max_consecutive_faults: 5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidateBotJobPayload {
    pub bot_id: i64,
    pub prt: String,
    pub wasm_sha256: String,
    pub wasm_size_bytes: u64,
    pub smoke_turns: u32,
    pub smoke_seed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerSeatSpec {
    pub kind: String,
    pub bot_id: i64,
    pub name: String,
    pub prt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wasm_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cheese: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WorkerEmpireMap {
    #[serde(rename = "A")]
    pub a: EmpireId,
    #[serde(rename = "B")]
    pub b: EmpireId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerGameSpec {
    pub game_index: usize,
    pub pair_index: usize,
    pub seed: u64,
    pub map_size: String,
    pub num_planets: usize,
    pub empire_of: WorkerEmpireMap,
    pub seat_b: WorkerSeatSpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSeriesJobPayload {
    pub series_id: i64,
    pub mode: String,
    pub max_turns: u32,
    pub seat_a: WorkerSeatSpec,
    pub games: Vec<WorkerGameSpec>,
    pub completed_game_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanTurnSeatRequest {
    pub empire_id: EmpireId,
    pub bot_id: i64,
    pub bot_name: String,
    pub wasm_sha256: String,
    pub turn_request: BotTurnRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanTurnJobPayload {
    pub game_id: i64,
    pub turn_id: i64,
    pub year: u32,
    pub seats: Vec<HumanTurnSeatRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanTurnSeatResult {
    pub empire_id: EmpireId,
    pub bot_id: i64,
    pub orders: EmpireOrders,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fault_code: Option<BotFaultCode>,
    pub fuel_used: u64,
    pub peak_memory_bytes: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitHumanTurnRequest {
    pub results: Vec<HumanTurnSeatResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimJobResponse {
    pub job_id: i64,
    pub kind: String,
    pub attempt: u32,
    pub lease_token: String,
    pub lease_secs: u64,
    pub limits: WorkerLimits,
    pub validate_bot: Option<ValidateBotJobPayload>,
    pub run_series: Option<RunSeriesJobPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_turn: Option<HumanTurnJobPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeartbeatResponse {
    pub lease_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitValidationRequest {
    pub outcome: String,
    pub reject_code: Option<RejectCode>,
    pub report: ValidationReport,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitGameResultRequest {
    pub winner_empire: Option<EmpireId>,
    pub final_year: u32,
    pub forfeited: bool,
    pub scores: BTreeMap<String, u64>,
    pub planets: BTreeMap<String, u32>,
    pub fault_counts: BTreeMap<String, u32>,
    pub fault_events: Vec<FaultEvent>,
    pub score_curve: Vec<ArenaScorePoint>,
    #[serde(default)]
    pub battle_summaries: Vec<ArenaTurnBattleSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailJobRequest {
    pub code: WorkerFailCode,
    pub retryable: bool,
}

pub fn validate_bot_state(state: &Option<String>) -> Result<(), String> {
    if let Some(s) = state {
        if s.len() > MAX_BOT_STATE_BYTES {
            return Err(format!(
                "bot_state exceeds maximum size ({} > {} bytes)",
                s.len(),
                MAX_BOT_STATE_BYTES
            ));
        }
    }
    Ok(())
}

pub fn validate_single_line_str(
    raw: &str,
    label: &str,
    allow_empty: bool,
    max_chars: usize,
) -> Result<String, String> {
    if raw.chars().any(|c| c.is_control()) {
        return Err(format!(
            "{} must not contain newlines or control characters",
            label
        ));
    }
    let trimmed = raw.trim();
    if !allow_empty && trimmed.is_empty() {
        return Err(format!("{} must not be empty", label));
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!(
            "{} must be at most {} characters",
            label, max_chars
        ));
    }
    Ok(trimmed.to_string())
}

pub fn validate_orders_strings(orders: &EmpireOrders) -> Result<(), String> {
    if orders.planet_queues.len() > MAX_ORDER_PLANET_ENTRIES {
        return Err(format!(
            "planet_queues exceeds maximum entries ({} > {})",
            orders.planet_queues.len(),
            MAX_ORDER_PLANET_ENTRIES
        ));
    }
    for (&pid, q) in &orders.planet_queues {
        if q.len() > MAX_PLANET_QUEUE_ITEMS {
            return Err(format!(
                "planet_queues[{}] exceeds maximum items ({} > {})",
                pid,
                q.len(),
                MAX_PLANET_QUEUE_ITEMS
            ));
        }
    }
    if orders.fleet_waypoints.len() > MAX_ORDER_FLEET_ENTRIES {
        return Err(format!(
            "fleet_waypoints exceeds maximum entries ({} > {})",
            orders.fleet_waypoints.len(),
            MAX_ORDER_FLEET_ENTRIES
        ));
    }
    for (&fid, wps) in &orders.fleet_waypoints {
        if wps.len() > MAX_FLEET_WAYPOINTS {
            return Err(format!(
                "fleet_waypoints[{}] exceeds maximum waypoints ({} > {})",
                fid,
                wps.len(),
                MAX_FLEET_WAYPOINTS
            ));
        }
    }
    if orders.fleet_ops.len() > MAX_ORDER_FLEET_OPS {
        return Err(format!(
            "fleet_ops exceeds maximum items ({} > {})",
            orders.fleet_ops.len(),
            MAX_ORDER_FLEET_OPS
        ));
    }
    if orders.new_designs.len() > MAX_ORDER_NEW_DESIGNS {
        return Err(format!(
            "new_designs exceeds maximum items ({} > {})",
            orders.new_designs.len(),
            MAX_ORDER_NEW_DESIGNS
        ));
    }
    if orders.delete_designs.len() > MAX_ORDER_DELETE_DESIGNS {
        return Err(format!(
            "delete_designs exceeds maximum items ({} > {})",
            orders.delete_designs.len(),
            MAX_ORDER_DELETE_DESIGNS
        ));
    }
    if orders.fleet_renames.len() > MAX_ORDER_FLEET_ENTRIES {
        return Err(format!(
            "fleet_renames exceeds maximum entries ({} > {})",
            orders.fleet_renames.len(),
            MAX_ORDER_FLEET_ENTRIES
        ));
    }
    if orders.fleet_battle_plans.len() > MAX_ORDER_FLEET_ENTRIES {
        return Err(format!(
            "fleet_battle_plans exceeds maximum entries ({} > {})",
            orders.fleet_battle_plans.len(),
            MAX_ORDER_FLEET_ENTRIES
        ));
    }
    if orders.fleet_repeat_orders.len() > MAX_ORDER_FLEET_ENTRIES {
        return Err(format!(
            "fleet_repeat_orders exceeds maximum entries ({} > {})",
            orders.fleet_repeat_orders.len(),
            MAX_ORDER_FLEET_ENTRIES
        ));
    }
    if orders.planet_routes.len() > MAX_ORDER_PLANET_ENTRIES {
        return Err(format!(
            "planet_routes exceeds maximum entries ({} > {})",
            orders.planet_routes.len(),
            MAX_ORDER_PLANET_ENTRIES
        ));
    }
    if orders.planet_packet_orders.len() > MAX_ORDER_PLANET_ENTRIES {
        return Err(format!(
            "planet_packet_orders exceeds maximum entries ({} > {})",
            orders.planet_packet_orders.len(),
            MAX_ORDER_PLANET_ENTRIES
        ));
    }
    if orders.detonate_minefields.len() > MAX_ORDER_DETONATE_MINEFIELDS {
        return Err(format!(
            "detonate_minefields exceeds maximum items ({} > {})",
            orders.detonate_minefields.len(),
            MAX_ORDER_DETONATE_MINEFIELDS
        ));
    }

    for name in orders.fleet_renames.values() {
        validate_single_line_str(name, "Fleet name", false, MAX_ORDER_NAME_CHARS)?;
    }
    for op in &orders.fleet_ops {
        if let FleetOp::Split {
            new_name: Some(name),
            ..
        } = op
        {
            if name.chars().any(|c| c.is_control()) {
                return Err("Fleet name must not contain newlines or control characters".to_string());
            }
            let trimmed = name.trim();
            if !trimmed.is_empty() && trimmed.chars().count() > MAX_ORDER_NAME_CHARS {
                return Err(format!(
                    "Fleet name must be at most {} characters",
                    MAX_ORDER_NAME_CHARS
                ));
            }
        }
    }
    for d in &orders.new_designs {
        validate_single_line_str(&d.name, "Design name", false, MAX_ORDER_NAME_CHARS)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::state::{
        BattlePlan, BuildQueueItem, Cost, HullId, QueueItemKind, ShipDesign, Waypoint,
        WaypointTask,
    };

    #[test]
    fn validate_orders_strings_enforces_collection_caps() {
        let queue_item = BuildQueueItem {
            kind: QueueItemKind::Factory,
            count: 1,
            partial_paid: Cost::zero(),
        };
        let wp = Waypoint {
            x: 1.0,
            y: 2.0,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        };
        let design = ShipDesign {
            id: 0,
            name: "Scout".to_string(),
            hull: HullId::Scout,
            slots: vec![],
        };

        let mut ok = EmpireOrders::default();
        ok.planet_queues
            .insert(1, vec![queue_item.clone(); MAX_PLANET_QUEUE_ITEMS]);
        ok.fleet_waypoints
            .insert(1, vec![wp.clone(); MAX_FLEET_WAYPOINTS]);
        ok.fleet_ops = vec![
            FleetOp::Merge {
                source_fleet_id: 1,
                target_fleet_id: 2,
            };
            MAX_ORDER_FLEET_OPS
        ];
        ok.new_designs = vec![design.clone(); MAX_ORDER_NEW_DESIGNS];
        ok.delete_designs = vec![1; MAX_ORDER_DELETE_DESIGNS];
        ok.detonate_minefields = (1..=MAX_ORDER_DETONATE_MINEFIELDS as u32).collect();
        validate_orders_strings(&ok).expect("exact caps should pass");

        let mut bad_q = EmpireOrders::default();
        bad_q
            .planet_queues
            .insert(1, vec![queue_item; MAX_PLANET_QUEUE_ITEMS + 1]);
        assert!(validate_orders_strings(&bad_q).is_err());

        let mut bad_wp = EmpireOrders::default();
        bad_wp
            .fleet_waypoints
            .insert(1, vec![wp; MAX_FLEET_WAYPOINTS + 1]);
        assert!(validate_orders_strings(&bad_wp).is_err());

        let bad_ops = EmpireOrders {
            fleet_ops: vec![
                FleetOp::Merge {
                    source_fleet_id: 1,
                    target_fleet_id: 2,
                };
                MAX_ORDER_FLEET_OPS + 1
            ],
            ..Default::default()
        };
        assert!(validate_orders_strings(&bad_ops).is_err());

        let bad_nd = EmpireOrders {
            new_designs: vec![design; MAX_ORDER_NEW_DESIGNS + 1],
            ..Default::default()
        };
        assert!(validate_orders_strings(&bad_nd).is_err());

        let bad_dd = EmpireOrders {
            delete_designs: vec![1; MAX_ORDER_DELETE_DESIGNS + 1],
            ..Default::default()
        };
        assert!(validate_orders_strings(&bad_dd).is_err());

        let bad_dm = EmpireOrders {
            detonate_minefields: (1..=(MAX_ORDER_DETONATE_MINEFIELDS + 1) as u32).collect(),
            ..Default::default()
        };
        assert!(validate_orders_strings(&bad_dm).is_err());

        let mut bad_bp = EmpireOrders::default();
        for fid in 1..=(MAX_ORDER_FLEET_ENTRIES + 1) as u32 {
            bad_bp
                .fleet_battle_plans
                .insert(fid, BattlePlan::default());
        }
        assert!(validate_orders_strings(&bad_bp).is_err());

        let mut bad_pr = EmpireOrders::default();
        for pid in 1..=(MAX_ORDER_PLANET_ENTRIES + 1) as u32 {
            bad_pr.planet_routes.insert(pid, None);
        }
        assert!(validate_orders_strings(&bad_pr).is_err());
    }
}
