use crate::chunks::ArenaScorePoint;
use serde::{Deserialize, Serialize};
use sim_core::state::{EmpireId, EmpireOrders, FleetOp, PlayerView};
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
            compile_timeout_secs: 20,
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
pub struct ClaimJobResponse {
    pub job_id: i64,
    pub kind: String,
    pub attempt: u32,
    pub lease_token: String,
    pub lease_secs: u64,
    pub limits: WorkerLimits,
    pub validate_bot: Option<ValidateBotJobPayload>,
    pub run_series: Option<RunSeriesJobPayload>,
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
