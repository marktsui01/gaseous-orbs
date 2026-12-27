//! Wasmtime sandbox engine, subprocess compiler isolation, and per-turn execution.

use crate::wasi_host::{
    register_wasi_preview1, ProcExitSentinel, StdoutOverflowSentinel, WasiHostState,
    ALLOWED_WASI_IMPORTS,
};
use arena_core::{
    validate_bot_state, validate_orders_strings, BotFaultCode, BotTurnRequest, BotTurnResponse,
    RejectCode, WorkerLimits, MAX_WASM_ARTIFACT_BYTES, WASM_MAGIC_V1,
};
use sim_core::state::EmpireOrders;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use wasmtime::{Config, Engine, ExternType, Linker, Module, Store, Trap};

const EPOCH_TICK_MS: u64 = 50;
const WASM_PAGE_BYTES: u64 = 65_536;
const MAX_WASM_TABLES: usize = 1;
const MAX_WASM_TABLE_ELEMS: u64 = 10_000;
const MAX_COMPILE_LIMITS_JSON_BYTES: u64 = 16 * 1024;
const RLIMIT_AS_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

pub fn build_engine_config(limits: &WorkerLimits) -> Config {
    let mut cfg = Config::new();
    cfg.cranelift_opt_level(wasmtime::OptLevel::Speed);
    cfg.consume_fuel(true);
    cfg.epoch_interruption(true);
    cfg.cranelift_nan_canonicalization(true);
    cfg.max_wasm_stack(limits.stack_bytes);
    cfg.wasm_simd(true);
    cfg.wasm_bulk_memory(true);
    cfg.wasm_multi_value(true);
    cfg.wasm_relaxed_simd(false);
    cfg.wasm_memory64(false);
    cfg.wasm_multi_memory(false);
    // `parallel-compilation` Cargo feature is disabled, so compilation is strictly single-threaded.
    // Bound virtual address reservations so RLIMIT_AS and 512 MiB Fly VMs work reliably.
    cfg.memory_reservation(limits.memory_bytes as u64);
    cfg.memory_guard_size(64 * 1024);
    cfg.memory_reservation_for_growth(0);
    cfg
}

/// Stable short hash identifying the compiled `.cwasm` engine/arch/config contract.
/// Deliberately excludes `compile_timeout_secs` and `compile_memory_bytes` so a module
/// compiled during `validate_bot` (60s) hits the exact same cache key in `run_series` (90s).
pub fn engine_fingerprint(limits: &WorkerLimits) -> String {
    let canonical = format!(
        "v1|arch={}|os={}|worker={}|opt=speed|fuel=1|epoch=1|nan=1|stack={}|mem={}|cwasm_max={}|guard=65536|growth=0|simd=1|bulk=1|mv=1|rsimd=0|mem64=0|mmem=0",
        std::env::consts::ARCH,
        std::env::consts::OS,
        env!("CARGO_PKG_VERSION"),
        limits.stack_bytes,
        limits.memory_bytes,
        limits.cwasm_max_bytes
    );
    arena_core::crypto::sha256_hex(canonical.as_bytes())[..16].to_string()
}

pub struct SandboxEngine {
    pub engine: Engine,
    pub linker: Linker<WasiHostState>,
    stop_ticker: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    ticker: Option<thread::JoinHandle<()>>,
}

impl SandboxEngine {
    pub fn new_shared(limits: &WorkerLimits) -> Result<Self, String> {
        Self::new(limits, Arc::new(AtomicBool::new(false)))
    }

    pub fn new(limits: &WorkerLimits, cancelled: Arc<AtomicBool>) -> Result<Self, String> {
        let cfg = build_engine_config(limits);
        let engine = Engine::new(&cfg).map_err(|e| format!("Init wasmtime engine: {}", e))?;
        let mut linker = Linker::new(&engine);
        register_wasi_preview1(&mut linker).map_err(|e| format!("Register WASI host: {}", e))?;

        let stop_ticker = Arc::new(AtomicBool::new(false));
        let eng_clone = engine.clone();
        let stop_clone = stop_ticker.clone();
        let cancel_clone = cancelled.clone();
        let ticker = thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(EPOCH_TICK_MS));
                if cancel_clone.load(Ordering::Relaxed) {
                    for _ in 0..1_000 {
                        eng_clone.increment_epoch();
                    }
                    break;
                }
                eng_clone.increment_epoch();
            }
        });

        Ok(Self {
            engine,
            linker,
            stop_ticker,
            cancelled,
            ticker: Some(ticker),
        })
    }

    /// Loads a `.cwasm` file compiled by our own `--compile-only` subprocess using the exact same `Engine` config.
    pub fn load_compiled_module(&self, cwasm_path: &Path) -> Result<Module, String> {
        let bytes = std::fs::read(cwasm_path)
            .map_err(|e| format!("Read cwasm {}: {}", cwasm_path.display(), e))?;
        // Safety: bytes come exclusively from our own `--compile-only` subprocess in a private temp dir
        // compiled with identical `build_engine_config`, never from external/user uploads.
        unsafe { Module::deserialize(&self.engine, &bytes) }
            .map_err(|e| format!("Deserialize cwasm: {}", e))
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl Drop for SandboxEngine {
    fn drop(&mut self) {
        self.stop_ticker.store(true, Ordering::Relaxed);
        if let Some(h) = self.ticker.take() {
            let _ = h.join();
        }
    }
}

/// Validates module imports, exports, memory, and table bounds before serialization.
#[allow(dead_code)]
pub fn validate_module_contract(module: &Module) -> Result<(), RejectCode> {
    validate_module_contract_with_memory_bytes(module, WorkerLimits::default().memory_bytes)
}

/// Validates module imports, exports, memory (against `memory_bytes`), and table bounds.
pub fn validate_module_contract_with_memory_bytes(
    module: &Module,
    memory_bytes: usize,
) -> Result<(), RejectCode> {
    let max_pages = (memory_bytes as u64) / WASM_PAGE_BYTES;
    for imp in module.imports() {
        if imp.module() != "wasi_snapshot_preview1" || !ALLOWED_WASI_IMPORTS.contains(&imp.name()) {
            return Err(RejectCode::UnsupportedImport);
        }
        if !matches!(imp.ty(), ExternType::Func(_)) {
            return Err(RejectCode::UnsupportedImport);
        }
    }

    let mut has_start = false;
    let mut mem_count = 0usize;
    let mut table_count = 0usize;
    for exp in module.exports() {
        if exp.name() == "_start" {
            if let ExternType::Func(fty) = exp.ty() {
                if fty.params().len() == 0 && fty.results().len() == 0 {
                    has_start = true;
                }
            }
        }
        match exp.ty() {
            ExternType::Memory(mty) => {
                mem_count += 1;
                if mem_count > 1 || mty.minimum() > max_pages {
                    return Err(RejectCode::WasmInvalid);
                }
            }
            ExternType::Table(tty) => {
                table_count += 1;
                if table_count > MAX_WASM_TABLES || tty.minimum() > MAX_WASM_TABLE_ELEMS {
                    return Err(RejectCode::WasmInvalid);
                }
            }
            _ => {}
        }
    }
    if !has_start {
        return Err(RejectCode::NoStartExport);
    }
    Ok(())
}

fn classify_compile_error(msg: &str) -> RejectCode {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("unsupported")
        || lower.contains("memory64")
        || lower.contains("threads")
        || lower.contains("relaxed simd")
        || lower.contains("multi-memory")
        || lower.contains("exceptions")
        || lower.contains("proposal")
        || lower.contains("feature")
    {
        RejectCode::UnsupportedFeature
    } else {
        RejectCode::WasmInvalid
    }
}

fn read_leb_u32(bytes: &[u8], pos: &mut usize) -> Option<u32> {
    let mut result = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let byte = *bytes.get(*pos)?;
        *pos += 1;
        result |= u32::from(byte & 0x7f) << shift;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

#[allow(dead_code)]
pub fn validate_raw_wasm_limits(bytes: &[u8]) -> Result<(), RejectCode> {
    validate_raw_wasm_limits_with_memory_bytes(bytes, WorkerLimits::default().memory_bytes)
}

pub fn validate_raw_wasm_limits_with_memory_bytes(
    bytes: &[u8],
    memory_bytes: usize,
) -> Result<(), RejectCode> {
    if bytes.len() < WASM_MAGIC_V1.len() || bytes[..WASM_MAGIC_V1.len()] != WASM_MAGIC_V1 {
        return Err(RejectCode::WasmInvalid);
    }
    let max_pages = (memory_bytes as u64) / WASM_PAGE_BYTES;
    let mut pos = WASM_MAGIC_V1.len();
    let mut table_count = 0u64;
    let mut mem_count = 0u64;
    while pos < bytes.len() {
        let sec_id = bytes[pos];
        pos += 1;
        let sec_len = read_leb_u32(bytes, &mut pos).ok_or(RejectCode::WasmInvalid)? as usize;
        let end = pos.checked_add(sec_len).ok_or(RejectCode::WasmInvalid)?;
        if end > bytes.len() {
            return Err(RejectCode::WasmInvalid);
        }
        let mut p = pos;
        match sec_id {
            4 => {
                // Table section: count of tables, each with elemtype byte + limits.
                let count = read_leb_u32(bytes, &mut p).ok_or(RejectCode::WasmInvalid)?;
                table_count = table_count.saturating_add(u64::from(count));
                if table_count > MAX_WASM_TABLES as u64 {
                    return Err(RejectCode::WasmInvalid);
                }
                for _ in 0..count {
                    if p >= end {
                        return Err(RejectCode::WasmInvalid);
                    }
                    p += 1; // reftype byte
                    let flags = *bytes.get(p).ok_or(RejectCode::WasmInvalid)?;
                    p += 1;
                    let min = read_leb_u32(bytes, &mut p).ok_or(RejectCode::WasmInvalid)?;
                    if u64::from(min) > MAX_WASM_TABLE_ELEMS {
                        return Err(RejectCode::WasmInvalid);
                    }
                    if (flags & 0x01) != 0 {
                        let _max = read_leb_u32(bytes, &mut p).ok_or(RejectCode::WasmInvalid)?;
                    }
                }
            }
            5 => {
                // Memory section: count of memories, each with limits.
                let count = read_leb_u32(bytes, &mut p).ok_or(RejectCode::WasmInvalid)?;
                mem_count = mem_count.saturating_add(u64::from(count));
                if mem_count > 1 {
                    return Err(RejectCode::UnsupportedFeature);
                }
                for _ in 0..count {
                    let flags = *bytes.get(p).ok_or(RejectCode::WasmInvalid)?;
                    p += 1;
                    if (flags & 0x02) != 0 || (flags & 0x04) != 0 {
                        // shared (threads) or memory64
                        return Err(RejectCode::UnsupportedFeature);
                    }
                    let min = read_leb_u32(bytes, &mut p).ok_or(RejectCode::WasmInvalid)?;
                    if u64::from(min) > max_pages {
                        return Err(RejectCode::WasmInvalid);
                    }
                    if (flags & 0x01) != 0 {
                        let _max = read_leb_u32(bytes, &mut p).ok_or(RejectCode::WasmInvalid)?;
                    }
                }
            }
            _ => {}
        }
        pos = end;
    }
    Ok(())
}

/// Entrypoint for `--compile-only <in.wasm> <out.cwasm>`.
/// Accepts optional JSON `WorkerLimits` on stdin (bounded to 16 KiB).
/// Runs inside a resource-limited child process; prints `OK:<compiled_bytes>` or `ERR:<RejectCode>`.
pub fn run_compile_only_cli(wasm_path: &Path, cwasm_path: &Path) -> i32 {
    let mut stdin_buf = Vec::new();
    let _ = std::io::stdin()
        .take(MAX_COMPILE_LIMITS_JSON_BYTES)
        .read_to_end(&mut stdin_buf);
    let limits = if stdin_buf.iter().all(|b| b.is_ascii_whitespace()) {
        WorkerLimits::default()
    } else {
        match serde_json::from_slice::<WorkerLimits>(&stdin_buf) {
            Ok(l) => l,
            Err(_) => {
                println!("ERR:WorkerError");
                return 3;
            }
        }
    };

    let rlim = libc::rlimit {
        rlim_cur: limits.compile_memory_bytes.saturating_add(RLIMIT_AS_HEADROOM_BYTES),
        rlim_max: limits.compile_memory_bytes.saturating_add(RLIMIT_AS_HEADROOM_BYTES),
    };
    unsafe {
        let _ = libc::setrlimit(libc::RLIMIT_AS, &rlim);
    }

    let bytes = match std::fs::read(wasm_path) {
        Ok(b) => b,
        Err(_) => {
            println!("ERR:WasmInvalid");
            return 2;
        }
    };
    if bytes.len() > MAX_WASM_ARTIFACT_BYTES
        || bytes.len() < WASM_MAGIC_V1.len()
        || bytes[..WASM_MAGIC_V1.len()] != WASM_MAGIC_V1
    {
        println!("ERR:WasmInvalid");
        return 2;
    }
    if let Err(code) = validate_raw_wasm_limits_with_memory_bytes(&bytes, limits.memory_bytes) {
        println!("ERR:{:?}", code);
        return 2;
    }

    let cfg = build_engine_config(&limits);
    let engine = match Engine::new(&cfg) {
        Ok(e) => e,
        Err(_) => {
            println!("ERR:WorkerError");
            return 3;
        }
    };
    let module = match Module::new(&engine, &bytes) {
        Ok(m) => m,
        Err(e) => {
            let code = classify_compile_error(&e.to_string());
            println!("ERR:{:?}", code);
            return 2;
        }
    };
    if let Err(code) = validate_module_contract_with_memory_bytes(&module, limits.memory_bytes) {
        println!("ERR:{:?}", code);
        return 2;
    }
    let serialized = match module.serialize() {
        Ok(b) => b,
        Err(_) => {
            println!("ERR:WasmInvalid");
            return 2;
        }
    };
    if serialized.len() > limits.cwasm_max_bytes {
        println!("ERR:CompiledTooLarge");
        return 2;
    }
    if std::fs::write(cwasm_path, &serialized).is_err() {
        println!("ERR:WorkerError");
        return 3;
    }
    println!("OK:{}", serialized.len());
    0
}

fn read_proc_rss_bytes(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", pid)).ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb.saturating_mul(1024));
        }
    }
    None
}

fn parse_reject_code(raw: &str) -> RejectCode {
    match raw {
        "WasmInvalid" => RejectCode::WasmInvalid,
        "UnsupportedImport" => RejectCode::UnsupportedImport,
        "UnsupportedFeature" => RejectCode::UnsupportedFeature,
        "NoStartExport" => RejectCode::NoStartExport,
        "CompileTimeout" => RejectCode::CompileTimeout,
        "CompileOutOfMemory" => RejectCode::CompileOutOfMemory,
        "CompiledTooLarge" => RejectCode::CompiledTooLarge,
        "SmokeTestFault" => RejectCode::SmokeTestFault,
        _ => RejectCode::WorkerError,
    }
}

/// Spawns `exe --compile-only` under strict wall-clock, cancellation, and RSS monitoring,
/// passing `limits` as JSON on stdin so child compilation matches parent `Engine` configuration.
pub fn compile_in_subprocess_with_exe(
    exe: &Path,
    wasm_path: &Path,
    cwasm_path: &Path,
    limits: &WorkerLimits,
    cancelled: &AtomicBool,
) -> Result<u64, RejectCode> {
    let limits_json = serde_json::to_vec(limits).map_err(|_| RejectCode::WorkerError)?;
    let mut child = Command::new(exe)
        .arg("--compile-only")
        .arg(wasm_path)
        .arg(cwasm_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| RejectCode::WorkerError)?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&limits_json);
    }

    let pid = child.id();
    let started = Instant::now();
    let mut peak_rss_bytes = 0u64;
    let deadline = started + Duration::from_secs(limits.compile_timeout_secs);
    loop {
        if cancelled.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(RejectCode::WorkerError);
        }
        if let Some(_status) = child.try_wait().map_err(|_| RejectCode::WorkerError)? {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!(
                "compile_in_subprocess timeout: limit_secs={} elapsed_ms={} peak_rss_bytes={}",
                limits.compile_timeout_secs,
                started.elapsed().as_millis(),
                peak_rss_bytes
            );
            return Err(RejectCode::CompileTimeout);
        }
        if let Some(rss) = read_proc_rss_bytes(pid) {
            peak_rss_bytes = peak_rss_bytes.max(rss);
            if rss > limits.compile_memory_bytes {
                let _ = child.kill();
                let _ = child.wait();
                eprintln!(
                    "compile_in_subprocess oom: limit_bytes={} elapsed_ms={} peak_rss_bytes={}",
                    limits.compile_memory_bytes,
                    started.elapsed().as_millis(),
                    peak_rss_bytes
                );
                return Err(RejectCode::CompileOutOfMemory);
            }
        }
        thread::sleep(Duration::from_millis(25));
    }

    let output = child.wait_with_output().map_err(|_| RejectCode::WorkerError)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().next().unwrap_or("");
    if output.status.success() {
        if let Some(size_s) = line.strip_prefix("OK:") {
            let size = size_s.trim().parse::<u64>().map_err(|_| RejectCode::WorkerError)?;
            eprintln!(
                "compile_in_subprocess ok: cwasm_bytes={} elapsed_ms={} peak_rss_bytes={}",
                size,
                started.elapsed().as_millis(),
                peak_rss_bytes
            );
            return Ok(size);
        }
        return Err(RejectCode::WorkerError);
    }
    if let Some(rest) = line.strip_prefix("ERR:") {
        let code_s = rest.split(':').next().unwrap_or("WasmInvalid");
        return Err(parse_reject_code(code_s));
    }
    // Exit via signal (SIGKILL/SIGSEGV/SIGABRT) during compilation implies OOM or compiler crash.
    Err(RejectCode::CompileOutOfMemory)
}

/// Spawns `self --compile-only` under strict wall-clock, cancellation, and RSS monitoring.
pub fn compile_in_subprocess(
    wasm_path: &Path,
    cwasm_path: &Path,
    limits: &WorkerLimits,
    cancelled: &AtomicBool,
) -> Result<u64, RejectCode> {
    let exe = std::env::current_exe().map_err(|_| RejectCode::WorkerError)?;
    compile_in_subprocess_with_exe(&exe, wasm_path, cwasm_path, limits, cancelled)
}

#[derive(Debug)]
pub struct TurnExecOk {
    pub orders: EmpireOrders,
    pub bot_state: Option<String>,
    pub fuel_used: u64,
    pub peak_memory_bytes: u64,
    pub stdout_bytes: u64,
}

#[derive(Debug)]
pub enum TurnExecError {
    Fault {
        code: BotFaultCode,
        fuel_used: u64,
        peak_memory_bytes: u64,
        stdout_bytes: u64,
    },
    Cancelled,
}

fn map_wasmtime_error(err: &wasmtime::Error, host: &WasiHostState, cancelled: bool) -> BotFaultCode {
    if host.stdout_overflow || err.downcast_ref::<StdoutOverflowSentinel>().is_some() {
        return BotFaultCode::StdoutTooLarge;
    }
    if let Some(exit) = err.downcast_ref::<ProcExitSentinel>() {
        if exit.0 != 0 {
            return BotFaultCode::ExitNonZero;
        }
    }
    if let Some(trap) = err.downcast_ref::<Trap>() {
        match trap {
            Trap::OutOfFuel => return BotFaultCode::TrapOutOfFuel,
            Trap::Interrupt => {
                let _ = cancelled;
                return BotFaultCode::Timeout;
            }
            Trap::StackOverflow => return BotFaultCode::TrapStackOverflow,
            _ => {}
        }
    }
    if host.limits.memory_limit_hit {
        return BotFaultCode::TrapOutOfMemory;
    }
    if err.downcast_ref::<Trap>().is_some() {
        return BotFaultCode::TrapWasmFault;
    }
    let msg = err.to_string().to_ascii_lowercase();
    if msg.contains("memory") && (msg.contains("limit") || msg.contains("grow")) {
        return BotFaultCode::TrapOutOfMemory;
    }
    BotFaultCode::TrapWasmFault
}

pub fn execute_turn(
    sandbox: &SandboxEngine,
    module: &Module,
    req: &BotTurnRequest,
    hmac_secret: &[u8],
    empire_id: u32,
    limits: &WorkerLimits,
    stderr_passthrough: bool,
) -> Result<TurnExecOk, TurnExecError> {
    let cancel_flag = sandbox.cancelled.clone();
    execute_turn_with_cancel(
        sandbox,
        module,
        req,
        hmac_secret,
        empire_id,
        limits,
        stderr_passthrough,
        &cancel_flag,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn execute_turn_with_cancel(
    sandbox: &SandboxEngine,
    module: &Module,
    req: &BotTurnRequest,
    hmac_secret: &[u8],
    empire_id: u32,
    limits: &WorkerLimits,
    stderr_passthrough: bool,
    job_cancelled: &AtomicBool,
) -> Result<TurnExecOk, TurnExecError> {
    if sandbox.is_cancelled() || job_cancelled.load(Ordering::Relaxed) {
        return Err(TurnExecError::Cancelled);
    }
    let mut stdin_bytes = serde_json::to_vec(req).map_err(|_| TurnExecError::Fault {
        code: BotFaultCode::InvalidJson,
        fuel_used: 0,
        peak_memory_bytes: 0,
        stdout_bytes: 0,
    })?;
    stdin_bytes.push(b'\n');

    let host_state = WasiHostState::new(
        stdin_bytes,
        limits.stdout_bytes,
        limits.memory_bytes,
        stderr_passthrough,
        hmac_secret,
        &req.match_id,
        empire_id,
        req.year,
    );
    let mut store = Store::new(&sandbox.engine, host_state);
    store.limiter(|s| &mut s.limits);

    // Fuel and epoch MUST be configured before instantiation to bound WASM `start` sections.
    let _ = store.set_fuel(limits.fuel_per_turn);
    let epoch_ticks = (limits.wall_ms_per_turn as u64).div_ceil(EPOCH_TICK_MS).max(1);
    store.set_epoch_deadline(epoch_ticks);
    store.epoch_deadline_trap();

    let instance = match sandbox.linker.instantiate(&mut store, module) {
        Ok(inst) => inst,
        Err(err) => {
            if sandbox.is_cancelled() || job_cancelled.load(Ordering::Relaxed) {
                return Err(TurnExecError::Cancelled);
            }
            let fuel_used = limits
                .fuel_per_turn
                .saturating_sub(store.get_fuel().unwrap_or(0));
            let peak_mem = store.data().limits.peak_memory_bytes as u64;
            let stdout_len = store.data().stdout.len() as u64;
            // proc_exit(0) inside a WASM start section is a clean exit per docs/arena_api.md §4.2.
            if let Some(exit) = err.downcast_ref::<ProcExitSentinel>() {
                if exit.0 == 0 {
                    return parse_turn_stdout(store.data(), fuel_used, peak_mem, stdout_len);
                }
            }
            let code = map_wasmtime_error(&err, store.data(), false);
            return Err(TurnExecError::Fault {
                code,
                fuel_used,
                peak_memory_bytes: peak_mem,
                stdout_bytes: stdout_len,
            });
        }
    };

    let start = match instance.get_typed_func::<(), ()>(&mut store, "_start") {
        Ok(f) => f,
        Err(_) => {
            return Err(TurnExecError::Fault {
                code: BotFaultCode::TrapWasmFault,
                fuel_used: 0,
                peak_memory_bytes: store.data().limits.peak_memory_bytes as u64,
                stdout_bytes: 0,
            });
        }
    };

    let call_res = start.call(&mut store, ());
    let fuel_used = limits
        .fuel_per_turn
        .saturating_sub(store.get_fuel().unwrap_or(0));
    let peak_memory_bytes = store
        .data()
        .limits
        .peak_memory_bytes
        .max(
            instance
                .get_memory(&mut store, "memory")
                .map(|m| m.data_size(&store))
                .unwrap_or(0),
        ) as u64;
    let stdout_bytes = store.data().stdout.len() as u64;

    if let Err(err) = call_res {
        if sandbox.is_cancelled() || job_cancelled.load(Ordering::Relaxed) {
            return Err(TurnExecError::Cancelled);
        }
        // proc_exit(0) is a clean normal exit in WASI preview1.
        if let Some(exit) = err.downcast_ref::<ProcExitSentinel>() {
            if exit.0 != 0 {
                return Err(TurnExecError::Fault {
                    code: BotFaultCode::ExitNonZero,
                    fuel_used,
                    peak_memory_bytes,
                    stdout_bytes,
                });
            }
        } else {
            let code = map_wasmtime_error(&err, store.data(), false);
            return Err(TurnExecError::Fault {
                code,
                fuel_used,
                peak_memory_bytes,
                stdout_bytes,
            });
        }
    }

    if let Some(code) = store.data().exit_code {
        if code != 0 {
            return Err(TurnExecError::Fault {
                code: BotFaultCode::ExitNonZero,
                fuel_used,
                peak_memory_bytes,
                stdout_bytes,
            });
        }
    }

    parse_turn_stdout(store.data(), fuel_used, peak_memory_bytes, stdout_bytes)
}

fn parse_turn_stdout(
    host: &WasiHostState,
    fuel_used: u64,
    peak_memory_bytes: u64,
    stdout_bytes: u64,
) -> Result<TurnExecOk, TurnExecError> {
    let trimmed = String::from_utf8(host.stdout.clone()).map_err(|_| TurnExecError::Fault {
        code: BotFaultCode::InvalidJson,
        fuel_used,
        peak_memory_bytes,
        stdout_bytes,
    })?;
    let trimmed = trimmed.trim();
    if trimmed.is_empty() {
        return Err(TurnExecError::Fault {
            code: BotFaultCode::InvalidJson,
            fuel_used,
            peak_memory_bytes,
            stdout_bytes,
        });
    }
    let resp: BotTurnResponse = serde_json::from_str(trimmed).map_err(|_| TurnExecError::Fault {
        code: BotFaultCode::InvalidJson,
        fuel_used,
        peak_memory_bytes,
        stdout_bytes,
    })?;
    if validate_bot_state(&resp.bot_state).is_err() {
        return Err(TurnExecError::Fault {
            code: BotFaultCode::BotStateTooLarge,
            fuel_used,
            peak_memory_bytes,
            stdout_bytes,
        });
    }
    if validate_orders_strings(&resp.orders).is_err() {
        return Err(TurnExecError::Fault {
            code: BotFaultCode::InvalidOrders,
            fuel_used,
            peak_memory_bytes,
            stdout_bytes,
        });
    }

    Ok(TurnExecOk {
        orders: resp.orders,
        bot_state: resp.bot_state,
        fuel_used,
        peak_memory_bytes,
        stdout_bytes,
    })
}
