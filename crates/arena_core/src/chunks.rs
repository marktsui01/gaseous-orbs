use serde::{Deserialize, Serialize};
use sim_core::state::{BattleReplay, EmpireTurnStats, UniverseState};

pub const CHUNK_ZSTD_LEVEL: i32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaTurnRecord {
    pub year: u32,
    pub universe: UniverseState,
    pub replays: Vec<BattleReplay>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaScorePoint {
    pub year: u32,
    pub stats: Vec<EmpireTurnStats>,
}

pub fn compress_bytes_zstd(raw: &[u8]) -> Result<Vec<u8>, String> {
    zstd::bulk::compress(raw, CHUNK_ZSTD_LEVEL).map_err(|e| format!("zstd compress failed: {}", e))
}

pub fn decompress_bytes_zstd(compressed: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder =
        zstd::stream::read::Decoder::new(compressed).map_err(|e| format!("zstd init: {}", e))?;
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut decoder, &mut out)
        .map_err(|e| format!("zstd decompress failed: {}", e))?;
    Ok(out)
}

pub fn compress_turn_chunk(records: &[ArenaTurnRecord]) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(records).map_err(|e| format!("serialize chunk failed: {}", e))?;
    compress_bytes_zstd(&raw)
}

pub fn decompress_turn_chunk(data_zst: &[u8]) -> Result<Vec<ArenaTurnRecord>, String> {
    let raw = decompress_bytes_zstd(data_zst)?;
    serde_json::from_slice(&raw).map_err(|e| format!("deserialize chunk failed: {}", e))
}

pub fn compress_universe(u: &UniverseState) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(u).map_err(|e| format!("serialize universe failed: {}", e))?;
    compress_bytes_zstd(&raw)
}

pub fn decompress_universe(data_zst: &[u8]) -> Result<UniverseState, String> {
    let raw = decompress_bytes_zstd(data_zst)?;
    serde_json::from_slice(&raw).map_err(|e| format!("deserialize universe failed: {}", e))
}
