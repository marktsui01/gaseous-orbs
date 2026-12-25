use serde::{Deserialize, Serialize};
use sim_core::state::{BattleReplay, EmpireTurnStats, UniverseState};
use std::io::Read;

pub const CHUNK_ZSTD_LEVEL: i32 = 3;
pub const MAX_TURN_CHUNK_UNCOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_UNIVERSE_UNCOMPRESSED_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_WASM_ARTIFACT_BYTES: usize = 4 * 1024 * 1024;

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

/// Decompresses Zstd bytes with a strict upper bound to prevent decompression-bomb OOMs.
pub fn decompress_bytes_zstd_bounded(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let decoder =
        zstd::stream::read::Decoder::new(compressed).map_err(|e| format!("zstd init: {}", e))?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut out = Vec::new();
    decoder
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|e| format!("zstd decompress failed: {}", e))?;
    if out.len() > max_bytes {
        return Err(format!(
            "zstd output exceeds maximum allowed size ({} bytes)",
            max_bytes
        ));
    }
    Ok(out)
}

pub fn compress_turn_chunk(records: &[ArenaTurnRecord]) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(records).map_err(|e| format!("serialize chunk failed: {}", e))?;
    compress_bytes_zstd(&raw)
}

pub fn decompress_turn_chunk(data_zst: &[u8]) -> Result<Vec<ArenaTurnRecord>, String> {
    let raw = decompress_bytes_zstd_bounded(data_zst, MAX_TURN_CHUNK_UNCOMPRESSED_BYTES)?;
    serde_json::from_slice(&raw).map_err(|e| format!("deserialize chunk failed: {}", e))
}

pub fn compress_universe(u: &UniverseState) -> Result<Vec<u8>, String> {
    let raw = serde_json::to_vec(u).map_err(|e| format!("serialize universe failed: {}", e))?;
    compress_bytes_zstd(&raw)
}

pub fn decompress_universe(data_zst: &[u8]) -> Result<UniverseState, String> {
    let raw = decompress_bytes_zstd_bounded(data_zst, MAX_UNIVERSE_UNCOMPRESSED_BYTES)?;
    serde_json::from_slice(&raw).map_err(|e| format!("deserialize universe failed: {}", e))
}
