use serde::{Deserialize, Serialize};
use sim_core::state::{EmpireId, EmpireOrders, PlayerView};

pub const ARENA_PROTOCOL_VERSION: u32 = 1;
pub const MAX_BOT_STATE_BYTES: usize = 64 * 1024;
pub const DEFAULT_TIME_BUDGET_MS: u32 = 200;
pub const DEFAULT_MAX_ARENA_TURNS: u32 = 220;
pub const TURN_CHUNK_SIZE: usize = 10;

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
