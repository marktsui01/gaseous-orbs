//! Validation, local execution, and daemon job runner for `arena_worker`.

use crate::cache::CwasmCache;
use crate::client::{ClientError, WorkerClient};
use crate::sandbox::{
    compile_in_subprocess, compile_in_subprocess_with_exe, engine_fingerprint, execute_turn,
    execute_turn_with_cancel, SandboxEngine, TurnExecError,
};
use arena_core::crypto::sha256_hex;
use arena_core::{
    collect_full_chunks, compress_turn_chunk, compute_house_ai_orders, count_empire_planets,
    evaluate_arena_game_over, parse_stock_prt, prt_code, spawn_arena_universe,
    summarize_arena_replays, summarize_series_games, tier_pair_specs, ArenaScorePoint,
    ArenaTurnBattleSummary, ArenaTurnRecord, BotTurnRequest, ClaimJobResponse, FaultEvent,
    GameResultSummary, GauntletTier, HumanTurnJobPayload, HumanTurnSeatResult, RejectCode,
    RunSeriesJobPayload, SeatSpawnSpec, SubmitGameResultRequest, SubmitHumanTurnRequest,
    SubmitValidationRequest, ValidateBotJobPayload, ValidationReport, WorkerFailCode,
    WorkerLimits, ARENA_PROTOCOL_VERSION, TURN_CHUNK_SIZE,
};
use rand::rngs::OsRng;
use rand::{Rng, RngCore};
use sim_core::rules::compute_empire_turn_stats;
use sim_core::state::{AiDifficulty, EmpireOrders};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HEARTBEAT_INTERVAL_SECS: u64 = 30;
const MIN_COMPILE_TIMEOUT_SECS: u64 = 1;
const MAX_COMPILE_TIMEOUT_SECS: u64 = 600;
const MAX_MEM_MODULES: usize = 16;
const MAX_PREEMPT_HUMAN_TURNS_PER_GAME: usize = 8;

/// Reusable worker runtime holding a shared Wasmtime `Engine` + epoch ticker,
/// bounded in-memory compiled `Module` LRU cache, and the on-disk `.cwasm` cache.
pub struct WorkerRuntime {
    engine_fp: String,
    pub sandbox: SandboxEngine,
    pub disk_cache: CwasmCache,
    mem_modules: HashMap<(String, String), (Instant, wasmtime::Module)>,
}

impl WorkerRuntime {
    pub fn new(limits: &WorkerLimits, disk_cache: CwasmCache) -> Result<Self, String> {
        let sandbox = SandboxEngine::new_shared(limits)?;
        Ok(Self {
            engine_fp: engine_fingerprint(limits),
            sandbox,
            disk_cache,
            mem_modules: HashMap::new(),
        })
    }

    pub fn mem_get(&mut self, sha: &str, fp: &str) -> Option<wasmtime::Module> {
        let key = (sha.to_ascii_lowercase(), fp.to_string());
        if let Some((last_used, module)) = self.mem_modules.get_mut(&key) {
            *last_used = Instant::now();
            return Some(module.clone());
        }
        None
    }

    pub fn mem_insert(&mut self, sha: &str, fp: &str, module: wasmtime::Module) {
        let key = (sha.to_ascii_lowercase(), fp.to_string());
        self.mem_modules.insert(key, (Instant::now(), module));
        while self.mem_modules.len() > MAX_MEM_MODULES {
            if let Some(oldest_key) = self
                .mem_modules
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| k.clone())
            {
                self.mem_modules.remove(&oldest_key);
            } else {
                break;
            }
        }
    }

    #[allow(dead_code)]
    pub fn mem_len(&self) -> usize {
        self.mem_modules.len()
    }
}

/// Resolves effective compile limits for a job, applying `ARENA_COMPILE_TIMEOUT_SECS` (clamped `1..=600`)
/// when set, or enforcing the `DEFAULT_SERIES_COMPILE_TIMEOUT_SECS` floor for already-validated series runs.
pub fn effective_compile_limits(
    base: &WorkerLimits,
    is_series: bool,
    env_override: Option<u64>,
) -> WorkerLimits {
    let mut effective = base.clone();
    if let Some(secs) = env_override {
        effective.compile_timeout_secs = secs.clamp(MIN_COMPILE_TIMEOUT_SECS, MAX_COMPILE_TIMEOUT_SECS);
    } else if is_series {
        effective.compile_timeout_secs = effective
            .compile_timeout_secs
            .max(arena_core::DEFAULT_SERIES_COMPILE_TIMEOUT_SECS);
    }
    effective
}

fn compile_timeout_env_override() -> Option<u64> {
    std::env::var("ARENA_COMPILE_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(prefix: &str) -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        for _ in 0..8 {
            let mut rand_bytes = [0u8; 8];
            rand::rngs::OsRng.fill_bytes(&mut rand_bytes);
            let nonce = u64::from_le_bytes(rand_bytes);
            let dir = std::env::temp_dir().join(format!("{}_{}_{:016x}", prefix, std::process::id(), nonce));
            match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Create temp dir: {}", e)),
            }
        }
        Err("Failed to create unique private temp dir".to_string())
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn utc_sqlite_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::gmtime_r(&secs, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn empty_validation_report(
    status: &str,
    reject_code: Option<RejectCode>,
    limits: &WorkerLimits,
) -> ValidationReport {
    ValidationReport {
        status: status.to_string(),
        reject_code,
        fault_code: None,
        turns_run: 0,
        max_fuel_used: 0,
        fuel_limit: limits.fuel_per_turn,
        peak_memory_bytes: 0,
        memory_limit_bytes: limits.memory_bytes as u64,
        max_stdout_bytes: 0,
        stdout_limit_bytes: limits.stdout_bytes as u64,
        compiled_size_bytes: 0,
        validated_at: utc_sqlite_now(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn validate_wasm_file(
    wasm_path: &Path,
    prt_str: &str,
    smoke_turns: u32,
    smoke_seed: u64,
    hmac_secret: &[u8],
    limits: &WorkerLimits,
    cancelled: Arc<AtomicBool>,
    stderr_passthrough: bool,
) -> Result<SubmitValidationRequest, WorkerFailCode> {
    let exe = std::env::current_exe().map_err(|_| WorkerFailCode::WorkerInternalError)?;
    validate_wasm_file_with_exe(
        &exe,
        wasm_path,
        prt_str,
        smoke_turns,
        smoke_seed,
        hmac_secret,
        limits,
        cancelled,
        stderr_passthrough,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn validate_wasm_file_with_exe(
    exe: &Path,
    wasm_path: &Path,
    prt_str: &str,
    smoke_turns: u32,
    smoke_seed: u64,
    hmac_secret: &[u8],
    limits: &WorkerLimits,
    cancelled: Arc<AtomicBool>,
    stderr_passthrough: bool,
) -> Result<SubmitValidationRequest, WorkerFailCode> {
    validate_wasm_file_inner(
        exe,
        wasm_path,
        prt_str,
        smoke_turns,
        smoke_seed,
        hmac_secret,
        limits,
        cancelled,
        stderr_passthrough,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn validate_wasm_file_inner(
    exe: &Path,
    wasm_path: &Path,
    prt_str: &str,
    smoke_turns: u32,
    smoke_seed: u64,
    hmac_secret: &[u8],
    limits: &WorkerLimits,
    cancelled: Arc<AtomicBool>,
    stderr_passthrough: bool,
    cache_target: Option<(&CwasmCache, &str)>,
) -> Result<SubmitValidationRequest, WorkerFailCode> {
    let Some(bot_prt) = parse_stock_prt(prt_str) else {
        return Ok(SubmitValidationRequest {
            outcome: "rejected".to_string(),
            reject_code: Some(RejectCode::WasmInvalid),
            report: empty_validation_report("rejected", Some(RejectCode::WasmInvalid), limits),
        });
    };

    let tmp = TempDirGuard::create("arena_val").map_err(|_| WorkerFailCode::WorkerInternalError)?;
    let cwasm_path = tmp.path().join("bot.cwasm");
    let compiled_size =
        match compile_in_subprocess_with_exe(exe, wasm_path, &cwasm_path, limits, &cancelled) {
        Ok(sz) => sz,
        Err(RejectCode::WorkerError) => return Err(WorkerFailCode::WorkerInternalError),
        Err(rc) => {
            return Ok(SubmitValidationRequest {
                outcome: "rejected".to_string(),
                reject_code: Some(rc),
                report: empty_validation_report("rejected", Some(rc), limits),
            });
        }
    };

    let sandbox = SandboxEngine::new(limits, cancelled).map_err(|_| WorkerFailCode::WorkerInternalError)?;
    let module = sandbox
        .load_compiled_module(&cwasm_path)
        .map_err(|_| WorkerFailCode::WorkerInternalError)?;

    let mut u = spawn_arena_universe(
        smoke_seed,
        96,
        "small",
        SeatSpawnSpec {
            empire_id: 1,
            name: "Bot",
            prt: bot_prt,
            difficulty: AiDifficulty::Standard,
            cheese: None,
        },
        SeatSpawnSpec {
            empire_id: 2,
            name: "Standard (Joat)",
            prt: sim_core::state::Prt::Joat,
            difficulty: AiDifficulty::Standard,
            cheese: None,
        },
    );

    let mut bot_state: Option<String> = None;
    let mut turns_run = 0u32;
    let mut max_fuel = 0u64;
    let mut peak_mem = 0u64;
    let mut max_stdout = 0u64;

    for t in 0..smoke_turns {
        let Some(view) = build_player_view(&u, 1) else {
            break;
        };
        let req = BotTurnRequest {
            protocol_version: ARENA_PROTOCOL_VERSION,
            match_id: "smoke_0".to_string(),
            game_index: 0,
            total_games: 1,
            turn_index: t,
            year: u.year,
            time_budget_ms: limits.wall_ms_per_turn,
            fuel_budget: Some(limits.fuel_per_turn),
            bot_state: bot_state.clone(),
            view,
        };
        match execute_turn(
            &sandbox,
            &module,
            &req,
            hmac_secret,
            1,
            limits,
            stderr_passthrough,
        ) {
            Ok(ok) => {
                turns_run += 1;
                max_fuel = max_fuel.max(ok.fuel_used);
                peak_mem = peak_mem.max(ok.peak_memory_bytes);
                max_stdout = max_stdout.max(ok.stdout_bytes);
                bot_state = ok.bot_state;

                let mut all_orders = BTreeMap::new();
                all_orders.insert(1, ok.orders);
                if let Ok(opp_orders) = compute_house_ai_orders(
                    &u,
                    smoke_seed,
                    2,
                    "Joat",
                    Some("Standard"),
                    None,
                ) {
                    all_orders.insert(2, opp_orders);
                }
                resolve_turn(&mut u, &all_orders);
                if evaluate_arena_game_over(&u, smoke_turns, &[]).is_some() {
                    break;
                }
            }
            Err(TurnExecError::Cancelled) => {
                return Err(WorkerFailCode::WorkerInternalError);
            }
            Err(TurnExecError::Fault {
                code,
                fuel_used,
                peak_memory_bytes,
                stdout_bytes,
            }) => {
                return Ok(SubmitValidationRequest {
                    outcome: "rejected".to_string(),
                    reject_code: Some(RejectCode::SmokeTestFault),
                    report: ValidationReport {
                        status: "rejected".to_string(),
                        reject_code: Some(RejectCode::SmokeTestFault),
                        fault_code: Some(code),
                        turns_run: turns_run + 1,
                        max_fuel_used: max_fuel.max(fuel_used),
                        fuel_limit: limits.fuel_per_turn,
                        peak_memory_bytes: peak_mem.max(peak_memory_bytes),
                        memory_limit_bytes: limits.memory_bytes as u64,
                        max_stdout_bytes: max_stdout.max(stdout_bytes),
                        stdout_limit_bytes: limits.stdout_bytes as u64,
                        compiled_size_bytes: compiled_size,
                        validated_at: utc_sqlite_now(),
                    },
                });
            }
        }
    }

    if let Some((cache, wasm_sha)) = cache_target {
        if cache.is_enabled() {
            let fp = engine_fingerprint(limits);
            if let Err(err) = cache.put_from_file(wasm_sha, &fp, &cwasm_path) {
                eprintln!("warning: failed to populate cwasm cache after validation: {}", err);
            }
        }
    }

    Ok(SubmitValidationRequest {
        outcome: "accepted".to_string(),
        reject_code: None,
        report: ValidationReport {
            status: "passed".to_string(),
            reject_code: None,
            fault_code: None,
            turns_run,
            max_fuel_used: max_fuel,
            fuel_limit: limits.fuel_per_turn,
            peak_memory_bytes: peak_mem,
            memory_limit_bytes: limits.memory_bytes as u64,
            max_stdout_bytes: max_stdout,
            stdout_limit_bytes: limits.stdout_bytes as u64,
            compiled_size_bytes: compiled_size,
            validated_at: utc_sqlite_now(),
        },
    })
}

#[allow(clippy::too_many_arguments)]
pub fn run_local_match(
    wasm_path: &Path,
    prt_str: &str,
    tier: GauntletTier,
    pairs_override: Option<usize>,
    max_turns: u32,
    seed: Option<u64>,
    hmac_secret: &[u8],
    stderr_passthrough: bool,
) -> Result<(), String> {
    let limits = WorkerLimits::default();
    let bot_prt = parse_stock_prt(prt_str)
        .ok_or_else(|| format!("Invalid PRT '{}'", prt_str))?;
    let tmp = TempDirGuard::create("arena_local")?;
    let cwasm_path = tmp.path().join("bot.cwasm");
    let cancelled = Arc::new(AtomicBool::new(false));
    let compiled_sz = compile_in_subprocess(wasm_path, &cwasm_path, &limits, &cancelled)
        .map_err(|rc| format!("Compile rejected: {:?}", rc))?;
    println!("Compiled .cwasm ({} bytes)", compiled_sz);

    let sandbox = SandboxEngine::new(&limits, cancelled)?;
    let module = sandbox.load_compiled_module(&cwasm_path)?;

    let all_pairs = tier_pair_specs(tier);
    let pair_count = pairs_override.unwrap_or(all_pairs.len()).min(all_pairs.len());
    let total_games = pair_count * 2;
    let mut results = Vec::with_capacity(total_games);

    for (pair_idx, spec) in all_pairs.iter().take(pair_count).enumerate() {
        let pair_seed = seed
            .map(|s| s.wrapping_add(pair_idx as u64))
            .unwrap_or_else(|| OsRng.gen());
        for seat in 0..2 {
            let game_index = pair_idx * 2 + seat;
            let bot_eid = if seat == 0 { 1 } else { 2 };
            let opp_eid = if seat == 0 { 2 } else { 1 };
            let diff_str = format!("{:?}", spec.opp_difficulty);
            let cheese_str = spec.opp_cheese.map(|c| format!("{:?}", c));
            let mut u = spawn_arena_universe(
                pair_seed,
                spec.num_planets,
                spec.map_size_str(),
                SeatSpawnSpec {
                    empire_id: bot_eid,
                    name: "LocalWasmBot",
                    prt: bot_prt,
                    difficulty: AiDifficulty::Standard,
                    cheese: None,
                },
                SeatSpawnSpec {
                    empire_id: opp_eid,
                    name: spec.opp_label,
                    prt: spec.opp_prt,
                    difficulty: spec.opp_difficulty,
                    cheese: spec.opp_cheese,
                },
            );

            let mut bot_state: Option<String> = None;
            let mut faults = 0u32;
            let mut consec = 0u32;
            let mut max_fuel = 0u64;
            let mut score_curve = vec![ArenaScorePoint {
                year: u.year,
                stats: compute_empire_turn_stats(&u),
            }];
            let (winner, s1, s2, forfeited, end_reason) = loop {
                let view = build_player_view(&u, bot_eid).expect("bot view");
                let req = BotTurnRequest {
                    protocol_version: ARENA_PROTOCOL_VERSION,
                    match_id: format!("local_{}_{}", tier.as_str(), game_index),
                    game_index,
                    total_games,
                    turn_index: u.year.saturating_sub(2400),
                    year: u.year,
                    time_budget_ms: limits.wall_ms_per_turn,
                    fuel_budget: Some(limits.fuel_per_turn),
                    bot_state: bot_state.clone(),
                    view,
                };
                let orders = match execute_turn(
                    &sandbox,
                    &module,
                    &req,
                    hmac_secret,
                    bot_eid,
                    &limits,
                    stderr_passthrough,
                ) {
                    Ok(ok) => {
                        consec = 0;
                        max_fuel = max_fuel.max(ok.fuel_used);
                        bot_state = ok.bot_state;
                        ok.orders
                    }
                    Err(TurnExecError::Fault { code, .. }) => {
                        faults += 1;
                        consec += 1;
                        eprintln!("  [G{} Yr {}] Fault ({}): {:?}", game_index + 1, u.year, faults, code);
                        EmpireOrders::default()
                    }
                    Err(TurnExecError::Cancelled) => return Err("Cancelled".to_string()),
                };
                let mut all_orders = BTreeMap::new();
                all_orders.insert(bot_eid, orders);
                if let Ok(opp_orders) = compute_house_ai_orders(
                    &u,
                    pair_seed,
                    opp_eid,
                    prt_code(spec.opp_prt),
                    Some(&diff_str),
                    cheese_str.as_deref(),
                ) {
                    all_orders.insert(opp_eid, opp_orders);
                }
                resolve_turn(&mut u, &all_orders);
                score_curve.push(ArenaScorePoint {
                    year: u.year,
                    stats: compute_empire_turn_stats(&u),
                });
                if consec >= limits.max_consecutive_faults {
                    let st = compute_empire_turn_stats(&u);
                    let sc1 = st.iter().find(|s| s.empire_id == 1).map(|s| s.score as u64).unwrap_or(0);
                    let sc2 = st.iter().find(|s| s.empire_id == 2).map(|s| s.score as u64).unwrap_or(0);
                    break (Some(opp_eid), sc1, sc2, true, "forfeit");
                }
                if let Some((w, sc1, sc2)) = evaluate_arena_game_over(&u, max_turns, &score_curve) {
                    let alive_cnt = u
                        .planets
                        .iter()
                        .filter_map(|p| p.owner)
                        .collect::<std::collections::BTreeSet<_>>()
                        .len();
                    let reason = if alive_cnt <= 1 {
                        "elim"
                    } else if arena_core::resource_dominance_winner(&score_curve).is_some() {
                        "10x-res"
                    } else {
                        "cap"
                    };
                    break (w, sc1, sc2, false, reason);
                }
            };
            let (bs, os) = if bot_eid == 1 { (s1, s2) } else { (s2, s1) };
            let out_s = match winner {
                Some(w) if w == bot_eid => "WIN",
                Some(_) => "LOSS",
                None => "DRAW",
            };
            println!(
                "  G{}/{} (Pair {} E{}) vs {:22} => {:4} | Yr {} [{}] | {} vs {} | faults={} | max_fuel={}",
                game_index + 1, total_games, pair_idx + 1, bot_eid, spec.opp_label, out_s, u.year, end_reason, bs, os, faults, max_fuel
            );
            results.push(GameResultSummary {
                game_index,
                pair_index: pair_idx,
                bot_empire_id: bot_eid,
                opp_prt: prt_code(spec.opp_prt).to_string(),
                opp_label: spec.opp_label.to_string(),
                map_size: spec.map_size_str().to_string(),
                winner_empire: winner,
                bot_score: bs,
                opp_score: os,
                final_year: u.year,
                bot_planets: count_empire_planets(&u, bot_eid),
                opp_planets: count_empire_planets(&u, opp_eid),
                fault_count: faults,
                forfeited,
            });
        }
    }
    let agg = summarize_series_games(&results);
    println!(
        "=== DONE: W={} L={} D={} | Score={:.1}% | Mean Margin={:+.3} ===",
        agg.bot_wins, agg.bot_losses, agg.draws, agg.score_a * 100.0, agg.mean_margin
    );
    Ok(())
}

struct HeartbeatGuard {
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl HeartbeatGuard {
    fn start(
        client: WorkerClient,
        job_id: i64,
        lease_token: String,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();
        let handle = thread::spawn(move || {
            let mut elapsed = 0u64;
            while !stop_clone.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_secs(1));
                elapsed += 1;
                if elapsed < HEARTBEAT_INTERVAL_SECS {
                    continue;
                }
                elapsed = 0;
                if let Err(ClientError::LeaseLost) = client.heartbeat(job_id, &lease_token) {
                    eprintln!("Job #{}: lease lost during heartbeat; cancelling", job_id);
                    cancelled.store(true, Ordering::Relaxed);
                    break;
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for HeartbeatGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn download_and_compile(
    client: &WorkerClient,
    job_id: i64,
    lease_token: &str,
    bot_id: i64,
    expected_sha: &str,
    tmp_dir: &Path,
    limits: &WorkerLimits,
    cancelled: &AtomicBool,
) -> Result<PathBuf, (WorkerFailCode, bool, String)> {
    let (wasm_bytes, _hdr_sha) = client
        .fetch_wasm(job_id, lease_token, bot_id)
        .map_err(|e| match e {
            ClientError::LeaseLost => (WorkerFailCode::WorkerInternalError, false, "LEASE_LOST".to_string()),
            other => (WorkerFailCode::WasmFetchFailed, true, other.to_string()),
        })?;
    let actual_sha = sha256_hex(&wasm_bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err((
            WorkerFailCode::WasmHashMismatch,
            false,
            format!("sha256 mismatch for bot {}", bot_id),
        ));
    }
    let wasm_path = tmp_dir.join(format!("bot_{}.wasm", bot_id));
    let cwasm_path = tmp_dir.join(format!("bot_{}.cwasm", bot_id));
    std::fs::write(&wasm_path, &wasm_bytes)
        .map_err(|e| (WorkerFailCode::WorkerInternalError, true, e.to_string()))?;
    compile_in_subprocess(&wasm_path, &cwasm_path, limits, cancelled).map_err(|rc| match rc {
        RejectCode::CompileTimeout => (WorkerFailCode::CompileTimeout, true, "compile timeout".to_string()),
        RejectCode::CompileOutOfMemory => (WorkerFailCode::CompileOutOfMemory, true, "compile oom".to_string()),
        other => (WorkerFailCode::WorkerInternalError, false, format!("compile rejected: {:?}", other)),
    })?;
    Ok(cwasm_path)
}

fn execute_validate_job(
    client: &WorkerClient,
    job_id: i64,
    lease_token: &str,
    payload: &ValidateBotJobPayload,
    limits: &WorkerLimits,
    hmac_secret: &[u8],
    cancelled: Arc<AtomicBool>,
) {
    let Ok(tmp) = TempDirGuard::create("arena_job_val") else {
        let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
        return;
    };
    let (wasm_bytes, _hdr_sha) = match client.fetch_wasm(job_id, lease_token, payload.bot_id) {
        Ok(v) => v,
        Err(ClientError::LeaseLost) => return,
        Err(e) => {
            eprintln!("Job #{} fetch wasm failed: {}", job_id, e);
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WasmFetchFailed, true);
            return;
        }
    };
    let actual_sha = sha256_hex(&wasm_bytes);
    if !actual_sha.eq_ignore_ascii_case(&payload.wasm_sha256) {
        eprintln!(
            "Job #{} bot #{} wasm sha256 mismatch (expected {}, got {})",
            job_id, payload.bot_id, payload.wasm_sha256, actual_sha
        );
        let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WasmHashMismatch, false);
        return;
    }
    eprintln!(
        "Job #{} fetched bot #{} wasm ({} bytes); running {}-turn smoke validation (prt={})",
        job_id,
        payload.bot_id,
        wasm_bytes.len(),
        payload.smoke_turns,
        payload.prt
    );
    let wasm_path = tmp.path().join("bot.wasm");
    if let Err(e) = std::fs::write(&wasm_path, &wasm_bytes) {
        eprintln!("Job #{} write wasm failed: {}", job_id, e);
        let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
        return;
    }
    let val_limits = effective_compile_limits(limits, false, compile_timeout_env_override());
    let cache = CwasmCache::from_env();
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => {
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
            return;
        }
    };
    let req = match validate_wasm_file_inner(
        &exe,
        &wasm_path,
        &payload.prt,
        payload.smoke_turns,
        payload.smoke_seed,
        hmac_secret,
        &val_limits,
        cancelled.clone(),
        false,
        Some((&cache, &actual_sha)),
    ) {
        Ok(r) => r,
        Err(code) => {
            eprintln!("Job #{} validation infrastructure error: {:?}", job_id, code);
            if !cancelled.load(Ordering::Relaxed) {
                let _ = client.fail_job(job_id, lease_token, code, true);
            }
            return;
        }
    };
    if cancelled.load(Ordering::Relaxed) {
        return;
    }
    eprintln!(
        "Job #{} validated bot #{} (outcome={}, reject={:?}, turns={}, max_fuel={}, peak_mem_bytes={}, cwasm_bytes={})",
        job_id,
        payload.bot_id,
        req.outcome,
        req.reject_code,
        req.report.turns_run,
        req.report.max_fuel_used,
        req.report.peak_memory_bytes,
        req.report.compiled_size_bytes
    );
    if let Err(e) = client.submit_validation(job_id, lease_token, &req) {
        eprintln!("Job #{} submit_validation failed: {}", job_id, e);
    } else {
        eprintln!("Job #{} validation submitted successfully.", job_id);
    }
}

fn upload_chunk_slice(
    client: &WorkerClient,
    job_id: i64,
    lease_token: &str,
    game_index: usize,
    slice: &[ArenaTurnRecord],
) -> Result<(), ClientError> {
    if slice.is_empty() {
        return Ok(());
    }
    let start_year = slice[0].year;
    let end_year = slice.last().map(|r| r.year).unwrap_or(start_year);
    let chunk_index = start_year.saturating_sub(2400) as usize / TURN_CHUNK_SIZE;
    let battle_years: Vec<u32> = slice
        .iter()
        .filter(|r| !r.replays.is_empty())
        .map(|r| r.year)
        .collect();
    let zst = compress_turn_chunk(slice).map_err(ClientError::Transport)?;
    client.put_chunk(
        job_id,
        lease_token,
        game_index,
        chunk_index,
        start_year,
        end_year,
        &battle_years,
        &zst,
    )
}

#[allow(clippy::too_many_arguments)]
fn load_or_compile_bot_module(
    client: &WorkerClient,
    runtime: Option<&mut WorkerRuntime>,
    fallback_sandbox: Option<&SandboxEngine>,
    job_id: i64,
    lease_token: &str,
    bot_id: i64,
    expected_sha: &str,
    tmp_dir: &Path,
    compile_limits: &WorkerLimits,
    cancelled: &AtomicBool,
) -> Result<wasmtime::Module, (WorkerFailCode, bool, String)> {
    let fp = engine_fingerprint(compile_limits);
    let mut rt_opt = runtime;
    let use_shared_sandbox = rt_opt
        .as_ref()
        .is_some_and(|rt| rt.engine_fp == fp);

    if use_shared_sandbox {
        if let Some(rt) = rt_opt.as_deref_mut() {
            if let Some(m) = rt.mem_get(expected_sha, &fp) {
                eprintln!("Job #{} bot {} module cache HIT (in-memory)", job_id, bot_id);
                return Ok(m);
            }
        }
    }

    let disk_cache_ref = rt_opt.as_deref().map(|rt| &rt.disk_cache);
    let owned_disk;
    let disk_cache = match disk_cache_ref {
        Some(c) => c,
        None => {
            owned_disk = CwasmCache::from_env();
            &owned_disk
        }
    };

    if let Some(cached_path) = disk_cache.get(expected_sha, &fp, compile_limits.cwasm_max_bytes) {
        let t0 = Instant::now();
        let loaded = if use_shared_sandbox {
            rt_opt
                .as_deref()
                .expect("rt present")
                .sandbox
                .load_compiled_module(&cached_path)
        } else {
            fallback_sandbox
                .ok_or_else(|| {
                    (
                        WorkerFailCode::WorkerInternalError,
                        false,
                        "missing sandbox".to_string(),
                    )
                })?
                .load_compiled_module(&cached_path)
        };
        match loaded {
            Ok(m) => {
                eprintln!(
                    "Job #{} bot {} cwasm cache HIT (deserialize_ms={})",
                    job_id,
                    bot_id,
                    t0.elapsed().as_millis()
                );
                if use_shared_sandbox {
                    if let Some(rt) = rt_opt.as_deref_mut() {
                        rt.mem_insert(expected_sha, &fp, m.clone());
                    }
                }
                return Ok(m);
            }
            Err(e) => {
                eprintln!(
                    "Job #{} bot {} cached cwasm failed to load ({}); invalidating and recompiling",
                    job_id, bot_id, e
                );
                disk_cache.invalidate(expected_sha, &fp);
            }
        }
    }

    let cwasm_path = download_and_compile(
        client,
        job_id,
        lease_token,
        bot_id,
        expected_sha,
        tmp_dir,
        compile_limits,
        cancelled,
    )?;
    let loaded = if use_shared_sandbox {
        rt_opt
            .as_deref()
            .expect("rt present")
            .sandbox
            .load_compiled_module(&cwasm_path)
    } else {
        fallback_sandbox
            .ok_or_else(|| {
                (
                    WorkerFailCode::WorkerInternalError,
                    false,
                    "missing sandbox".to_string(),
                )
            })?
            .load_compiled_module(&cwasm_path)
    }
    .map_err(|e| (WorkerFailCode::WorkerInternalError, false, e))?;

    if disk_cache.is_enabled() {
        if let Err(err) = disk_cache.put_from_file(expected_sha, &fp, &cwasm_path) {
            eprintln!(
                "Job #{} bot {} warning: failed to populate cwasm cache: {}",
                job_id, bot_id, err
            );
        }
    }
    if use_shared_sandbox {
        if let Some(rt) = rt_opt {
            rt.mem_insert(expected_sha, &fp, loaded.clone());
        }
    }
    Ok(loaded)
}

pub fn execute_human_turn_seats(
    sandbox: &SandboxEngine,
    payload: &HumanTurnJobPayload,
    limits: &WorkerLimits,
    hmac_secret: &[u8],
    modules: &HashMap<i64, wasmtime::Module>,
    cancelled: &AtomicBool,
) -> Result<SubmitHumanTurnRequest, WorkerFailCode> {
    let mut results = Vec::with_capacity(payload.seats.len());
    for seat in &payload.seats {
        if cancelled.load(Ordering::Relaxed) {
            return Err(WorkerFailCode::WorkerInternalError);
        }
        let Some(module) = modules.get(&seat.bot_id) else {
            return Err(WorkerFailCode::WorkerInternalError);
        };
        let t0 = Instant::now();
        match execute_turn_with_cancel(
            sandbox,
            module,
            &seat.turn_request,
            hmac_secret,
            seat.empire_id,
            limits,
            false,
            cancelled,
        ) {
            Ok(ok) => {
                results.push(HumanTurnSeatResult {
                    empire_id: seat.empire_id,
                    bot_id: seat.bot_id,
                    orders: ok.orders,
                    bot_state: ok.bot_state,
                    fault_code: None,
                    fuel_used: ok.fuel_used,
                    peak_memory_bytes: ok.peak_memory_bytes,
                    elapsed_ms: t0.elapsed().as_millis() as u64,
                });
            }
            Err(TurnExecError::Fault {
                code,
                fuel_used,
                peak_memory_bytes,
                ..
            }) => {
                results.push(HumanTurnSeatResult {
                    empire_id: seat.empire_id,
                    bot_id: seat.bot_id,
                    orders: EmpireOrders::default(),
                    bot_state: None,
                    fault_code: Some(code),
                    fuel_used,
                    peak_memory_bytes,
                    elapsed_ms: t0.elapsed().as_millis() as u64,
                });
            }
            Err(TurnExecError::Cancelled) => {
                return Err(WorkerFailCode::WorkerInternalError);
            }
        }
    }
    Ok(SubmitHumanTurnRequest { results })
}

#[allow(clippy::too_many_arguments)]
fn execute_human_turn_job(
    client: &WorkerClient,
    runtime: &mut WorkerRuntime,
    job_id: i64,
    lease_token: &str,
    payload: &HumanTurnJobPayload,
    limits: &WorkerLimits,
    hmac_secret: &[u8],
    cancelled: Arc<AtomicBool>,
) {
    let Ok(tmp) = TempDirGuard::create("arena_job_human") else {
        let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
        return;
    };
    let turn_limits = effective_compile_limits(limits, true, compile_timeout_env_override());
    let fp = engine_fingerprint(&turn_limits);
    let owned_sandbox = if runtime.engine_fp != fp {
        match SandboxEngine::new(limits, cancelled.clone()) {
            Ok(s) => Some(s),
            Err(_) => {
                let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
                return;
            }
        }
    } else {
        None
    };

    let mut modules: HashMap<i64, wasmtime::Module> = HashMap::new();
    for seat in &payload.seats {
        if modules.contains_key(&seat.bot_id) {
            continue;
        }
        match load_or_compile_bot_module(
            client,
            Some(runtime),
            owned_sandbox.as_ref(),
            job_id,
            lease_token,
            seat.bot_id,
            &seat.wasm_sha256,
            tmp.path(),
            &turn_limits,
            &cancelled,
        ) {
            Ok(m) => {
                modules.insert(seat.bot_id, m);
            }
            Err((code, retryable, msg)) => {
                if msg != "LEASE_LOST" {
                    eprintln!("Job #{} human_turn bot {} failed: {}", job_id, seat.bot_id, msg);
                    let _ = client.fail_job(job_id, lease_token, code, retryable);
                }
                return;
            }
        }
    }

    let active_sandbox: &SandboxEngine = match owned_sandbox.as_ref() {
        Some(s) => s,
        None => &runtime.sandbox,
    };
    let req = match execute_human_turn_seats(
        active_sandbox,
        payload,
        &turn_limits,
        hmac_secret,
        &modules,
        &cancelled,
    ) {
        Ok(r) => r,
        Err(code) => {
            if !cancelled.load(Ordering::Relaxed) {
                let _ = client.fail_job(job_id, lease_token, code, true);
            }
            return;
        }
    };
    if let Err(err) = client.submit_human_turn(job_id, lease_token, &req) {
        if !matches!(err, ClientError::LeaseLost) {
            eprintln!("Job #{} submit_human_turn failed: {}", job_id, err);
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
        }
        return;
    }
    eprintln!(
        "Job #{} completed human_turn for game {} yr {} ({} seat(s))",
        job_id,
        payload.game_id,
        payload.year,
        req.results.len()
    );
}

fn drain_pending_human_turns(
    client: &WorkerClient,
    runtime: &mut WorkerRuntime,
    hmac_secret: &[u8],
) {
    for _ in 0..MAX_PREEMPT_HUMAN_TURNS_PER_GAME {
        match client.claim_job_with_opts(Some("human_turn"), 0) {
            Ok(Some(job)) => {
                eprintln!(
                    "Preempting between Arena games for human_turn job #{} (attempt={})",
                    job.job_id, job.attempt
                );
                let cancelled = Arc::new(AtomicBool::new(false));
                let _hb = HeartbeatGuard::start(
                    client.clone(),
                    job.job_id,
                    job.lease_token.clone(),
                    cancelled.clone(),
                );
                if let Some(ref payload) = job.human_turn {
                    execute_human_turn_job(
                        client,
                        runtime,
                        job.job_id,
                        &job.lease_token,
                        payload,
                        &job.limits,
                        hmac_secret,
                        cancelled,
                    );
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_series_job(
    client: &WorkerClient,
    mut runtime: Option<&mut WorkerRuntime>,
    job_id: i64,
    lease_token: &str,
    payload: &RunSeriesJobPayload,
    limits: &WorkerLimits,
    hmac_secret: &[u8],
    cancelled: Arc<AtomicBool>,
) {
    let Ok(tmp) = TempDirGuard::create("arena_job_series") else {
        let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
        return;
    };
    let series_limits = effective_compile_limits(limits, true, compile_timeout_env_override());
    let fp = engine_fingerprint(&series_limits);
    let use_shared = runtime.as_ref().is_some_and(|rt| rt.engine_fp == fp);
    let owned_sandbox = if use_shared {
        None
    } else {
        match SandboxEngine::new(limits, cancelled.clone()) {
            Ok(s) => Some(s),
            Err(_) => {
                let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
                return;
            }
        }
    };

    eprintln!(
        "Job #{} starting series #{} (mode={}, games={}, already_done={}, max_turns={})",
        job_id,
        payload.series_id,
        payload.mode,
        payload.games.len(),
        payload.completed_game_indices.len(),
        payload.max_turns
    );

    // Download & compile each unique wasm_v1 bot once for the series.
    let mut modules: HashMap<i64, wasmtime::Module> = HashMap::new();
    let mut needed_bots: Vec<(i64, String)> = Vec::new();
    if payload.seat_a.kind == "wasm_v1" {
        if let Some(ref sha) = payload.seat_a.wasm_sha256 {
            needed_bots.push((payload.seat_a.bot_id, sha.clone()));
        } else {
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WasmFetchFailed, false);
            return;
        }
    }
    for g in &payload.games {
        if g.seat_b.kind == "wasm_v1" && !needed_bots.iter().any(|(id, _)| *id == g.seat_b.bot_id) {
            if let Some(ref sha) = g.seat_b.wasm_sha256 {
                needed_bots.push((g.seat_b.bot_id, sha.clone()));
            } else {
                let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WasmFetchFailed, false);
                return;
            }
        }
    }
    for (bid, sha) in needed_bots {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        match load_or_compile_bot_module(
            client,
            runtime.as_deref_mut(),
            owned_sandbox.as_ref(),
            job_id,
            lease_token,
            bid,
            &sha,
            tmp.path(),
            &series_limits,
            &cancelled,
        ) {
            Ok(m) => {
                modules.insert(bid, m);
            }
            Err((code, retryable, msg)) => {
                if msg != "LEASE_LOST" {
                    eprintln!("Job #{} bot {} compile/fetch failed: {}", job_id, bid, msg);
                    let _ = client.fail_job(job_id, lease_token, code, retryable);
                }
                return;
            }
        }
    }

    let total_games = payload.games.len();
    for game in &payload.games {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        if payload.completed_game_indices.contains(&game.game_index) {
            continue;
        }
        if let Some(rt) = runtime.as_deref_mut() {
            drain_pending_human_turns(client, rt, hmac_secret);
        }
        let Some(prt_a) = parse_stock_prt(&payload.seat_a.prt) else {
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, false);
            return;
        };
        let Some(prt_b) = parse_stock_prt(&game.seat_b.prt) else {
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, false);
            return;
        };
        let mut u = spawn_arena_universe(
            game.seed,
            game.num_planets,
            &game.map_size,
            SeatSpawnSpec {
                empire_id: game.empire_of.a,
                name: &payload.seat_a.name,
                prt: prt_a,
                difficulty: AiDifficulty::Standard,
                cheese: None,
            },
            SeatSpawnSpec {
                empire_id: game.empire_of.b,
                name: &game.seat_b.name,
                prt: prt_b,
                difficulty: arena_core::parse_difficulty(
                    game.seat_b.difficulty.as_deref().unwrap_or("Standard"),
                ),
                cheese: arena_core::parse_cheese(game.seat_b.cheese.as_deref()),
            },
        );

        let mut pending = vec![ArenaTurnRecord {
            year: u.year,
            universe: u.clone(),
            replays: vec![],
        }];
        let mut score_curve = vec![ArenaScorePoint {
            year: u.year,
            stats: compute_empire_turn_stats(&u),
        }];
        let mut state_a: Option<String> = None;
        let mut state_b: Option<String> = None;
        let mut faults_a = 0u32;
        let mut faults_b = 0u32;
        let mut consec_a = 0u32;
        let mut consec_b = 0u32;
        let mut fault_events: Vec<FaultEvent> = Vec::new();
        let mut battle_summaries: Vec<ArenaTurnBattleSummary> = Vec::new();
        let match_id = format!("arn_{}_{}", payload.series_id, game.game_index);

        let (winner, forfeited) = loop {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let year = u.year;
            let turn_index = year.saturating_sub(2400);
            let mut all_orders = BTreeMap::new();

            // Seat A turn (always wasm_v1 in worker jobs)
            let Some(mod_a) = modules.get(&payload.seat_a.bot_id) else {
                let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, false);
                return;
            };
            if let Some(view_a) = build_player_view(&u, game.empire_of.a) {
                let req_a = BotTurnRequest {
                    protocol_version: ARENA_PROTOCOL_VERSION,
                    match_id: match_id.clone(),
                    game_index: game.game_index,
                    total_games,
                    turn_index,
                    year,
                    time_budget_ms: limits.wall_ms_per_turn,
                    fuel_budget: Some(limits.fuel_per_turn),
                    bot_state: state_a.clone(),
                    view: view_a,
                };
                let active_sandbox: &SandboxEngine = if use_shared {
                    &runtime.as_deref().expect("shared runtime").sandbox
                } else {
                    owned_sandbox.as_ref().expect("owned sandbox")
                };
                match execute_turn_with_cancel(
                    active_sandbox,
                    mod_a,
                    &req_a,
                    hmac_secret,
                    game.empire_of.a,
                    limits,
                    false,
                    &cancelled,
                ) {
                    Ok(ok) => {
                        consec_a = 0;
                        state_a = ok.bot_state;
                        all_orders.insert(game.empire_of.a, ok.orders);
                    }
                    Err(TurnExecError::Fault { code, .. }) => {
                        faults_a += 1;
                        consec_a += 1;
                        fault_events.push(FaultEvent {
                            empire_id: game.empire_of.a,
                            year,
                            code,
                        });
                        all_orders.insert(game.empire_of.a, EmpireOrders::default());
                    }
                    Err(TurnExecError::Cancelled) => return,
                }
            }

            // Seat B turn (either wasm_v1 or house_native)
            if game.seat_b.kind == "wasm_v1" {
                let Some(mod_b) = modules.get(&game.seat_b.bot_id) else {
                    let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, false);
                    return;
                };
                if let Some(view_b) = build_player_view(&u, game.empire_of.b) {
                    let req_b = BotTurnRequest {
                        protocol_version: ARENA_PROTOCOL_VERSION,
                        match_id: match_id.clone(),
                        game_index: game.game_index,
                        total_games,
                        turn_index,
                        year,
                        time_budget_ms: limits.wall_ms_per_turn,
                        fuel_budget: Some(limits.fuel_per_turn),
                        bot_state: state_b.clone(),
                        view: view_b,
                    };
                    let active_sandbox: &SandboxEngine = if use_shared {
                        &runtime.as_deref().expect("shared runtime").sandbox
                    } else {
                        owned_sandbox.as_ref().expect("owned sandbox")
                    };
                    match execute_turn_with_cancel(
                        active_sandbox,
                        mod_b,
                        &req_b,
                        hmac_secret,
                        game.empire_of.b,
                        limits,
                        false,
                        &cancelled,
                    ) {
                        Ok(ok) => {
                            consec_b = 0;
                            state_b = ok.bot_state;
                            all_orders.insert(game.empire_of.b, ok.orders);
                        }
                        Err(TurnExecError::Fault { code, .. }) => {
                            faults_b += 1;
                            consec_b += 1;
                            fault_events.push(FaultEvent {
                                empire_id: game.empire_of.b,
                                year,
                                code,
                            });
                            all_orders.insert(game.empire_of.b, EmpireOrders::default());
                        }
                        Err(TurnExecError::Cancelled) => return,
                    }
                }
            } else if let Ok(opp_orders) = compute_house_ai_orders(
                &u,
                game.seed,
                game.empire_of.b,
                &game.seat_b.prt,
                game.seat_b.difficulty.as_deref(),
                game.seat_b.cheese.as_deref(),
            ) {
                all_orders.insert(game.empire_of.b, opp_orders);
            }

            let replays = resolve_turn(&mut u, &all_orders);
            if !replays.is_empty() {
                battle_summaries.push(ArenaTurnBattleSummary {
                    year: u.year,
                    battles: summarize_arena_replays(&replays),
                });
            }
            let stats = compute_empire_turn_stats(&u);
            pending.push(ArenaTurnRecord {
                year: u.year,
                universe: u.clone(),
                replays,
            });
            score_curve.push(ArenaScorePoint {
                year: u.year,
                stats,
            });

            let (slices, consumed) = collect_full_chunks(&pending, false);
            for slice in &slices {
                if let Err(err) = upload_chunk_slice(client, job_id, lease_token, game.game_index, slice) {
                    if matches!(err, ClientError::LeaseLost) {
                        return;
                    }
                    eprintln!("Job #{} upload chunk failed: {}", job_id, err);
                    let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
                    return;
                }
            }
            if consumed > 0 {
                pending.drain(..consumed);
            }

            let a_forfeit = consec_a >= limits.max_consecutive_faults;
            let b_forfeit = consec_b >= limits.max_consecutive_faults;
            if a_forfeit || b_forfeit {
                let winner = match (a_forfeit, b_forfeit) {
                    (true, true) => None, // Simultaneous double-forfeit draw
                    (true, false) => Some(game.empire_of.b),
                    (false, true) => Some(game.empire_of.a),
                    (false, false) => unreachable!(),
                };
                break (winner, true);
            }
            if let Some((w, _s1, _s2)) =
                evaluate_arena_game_over(&u, payload.max_turns, &score_curve)
            {
                break (w, false);
            }
        };

        // Flush remaining partial chunk.
        let (tail_slices, _) = collect_full_chunks(&pending, true);
        for slice in &tail_slices {
            if let Err(err) = upload_chunk_slice(client, job_id, lease_token, game.game_index, slice) {
                if matches!(err, ClientError::LeaseLost) {
                    return;
                }
                eprintln!("Job #{} upload tail chunk failed: {}", job_id, err);
                let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
                return;
            }
        }

        let end_stats = compute_empire_turn_stats(&u);
        let s1 = end_stats.iter().find(|s| s.empire_id == 1).map(|s| s.score as u64).unwrap_or(0);
        let s2 = end_stats.iter().find(|s| s.empire_id == 2).map(|s| s.score as u64).unwrap_or(0);
        let mut scores = BTreeMap::new();
        scores.insert("1".to_string(), s1);
        scores.insert("2".to_string(), s2);
        let mut planets = BTreeMap::new();
        planets.insert("1".to_string(), count_empire_planets(&u, 1));
        planets.insert("2".to_string(), count_empire_planets(&u, 2));
        let mut fault_counts = BTreeMap::new();
        let (f1, f2) = if game.empire_of.a == 1 {
            (faults_a, faults_b)
        } else {
            (faults_b, faults_a)
        };
        fault_counts.insert("1".to_string(), f1);
        fault_counts.insert("2".to_string(), f2);

        let res_req = SubmitGameResultRequest {
            winner_empire: winner,
            final_year: u.year,
            forfeited,
            scores,
            planets,
            fault_counts,
            fault_events,
            score_curve,
            battle_summaries,
        };
        if let Err(err) = client.submit_game_result(job_id, lease_token, game.game_index, &res_req) {
            if matches!(err, ClientError::LeaseLost) {
                return;
            }
            eprintln!("Job #{} submit_game_result failed: {}", job_id, err);
            let _ = client.fail_job(job_id, lease_token, WorkerFailCode::WorkerInternalError, true);
            return;
        }
        eprintln!(
            "Job #{} finished game {}/{} (series #{}, winner={:?}, year={}, forfeited={})",
            job_id,
            game.game_index + 1,
            payload.games.len(),
            payload.series_id,
            winner,
            u.year,
            forfeited
        );
    }

    if let Err(err) = client.complete_job(job_id, lease_token) {
        eprintln!("Job #{} complete_job failed: {}", job_id, err);
    } else {
        eprintln!(
            "Job #{} completed series #{} successfully.",
            job_id, payload.series_id
        );
    }
}

pub fn run_job_with_runtime(
    client: &WorkerClient,
    runtime: &mut WorkerRuntime,
    job: ClaimJobResponse,
    hmac_secret: &[u8],
) {
    let cancelled = Arc::new(AtomicBool::new(false));
    let _hb = HeartbeatGuard::start(
        client.clone(),
        job.job_id,
        job.lease_token.clone(),
        cancelled.clone(),
    );
    if job.kind == "validate_bot" {
        if let Some(ref payload) = job.validate_bot {
            execute_validate_job(
                client,
                job.job_id,
                &job.lease_token,
                payload,
                &job.limits,
                hmac_secret,
                cancelled,
            );
        }
    } else if job.kind == "human_turn" {
        if let Some(ref payload) = job.human_turn {
            execute_human_turn_job(
                client,
                runtime,
                job.job_id,
                &job.lease_token,
                payload,
                &job.limits,
                hmac_secret,
                cancelled,
            );
        }
    } else if let Some(ref payload) = job.run_series {
        execute_series_job(
            client,
            Some(runtime),
            job.job_id,
            &job.lease_token,
            payload,
            &job.limits,
            hmac_secret,
            cancelled,
        );
    }
}

#[allow(dead_code)]
pub fn run_job(client: &WorkerClient, job: ClaimJobResponse, hmac_secret: &[u8]) {
    let cancelled = Arc::new(AtomicBool::new(false));
    let _hb = HeartbeatGuard::start(
        client.clone(),
        job.job_id,
        job.lease_token.clone(),
        cancelled.clone(),
    );
    if job.kind == "validate_bot" {
        if let Some(ref payload) = job.validate_bot {
            execute_validate_job(
                client,
                job.job_id,
                &job.lease_token,
                payload,
                &job.limits,
                hmac_secret,
                cancelled,
            );
        }
    } else if let Some(ref payload) = job.run_series {
        execute_series_job(
            client,
            None,
            job.job_id,
            &job.lease_token,
            payload,
            &job.limits,
            hmac_secret,
            cancelled,
        );
    }
}
