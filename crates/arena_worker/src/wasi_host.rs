//! Minimal, locked-down `wasi_snapshot_preview1` host implementation.
//! Zero filesystem, network, environment, wall clock, or sleep access.

use arena_core::crypto::hmac_sha256;
use rand_chacha::rand_core::{RngCore, SeedableRng};
use rand_chacha::ChaCha8Rng;
use std::io::Write;
use wasmtime::{Caller, Error, Linker, Memory, ResourceLimiter, Result as WasmResult};

pub const ERRNO_SUCCESS: i32 = 0;
pub const ERRNO_BADF: i32 = 8;
pub const ERRNO_FAULT: i32 = 21;
pub const ERRNO_INVAL: i32 = 28;
pub const ERRNO_NOSYS: i32 = 52;
pub const ERRNO_SPIPE: i32 = 70;
pub const ERRNO_NOTCAPABLE: i32 = 76;

const FILETYPE_CHARACTER_DEVICE: u8 = 2;
const RIGHT_FD_READ: u64 = 1 << 1;
const RIGHT_FD_WRITE: u64 = 1 << 6;
const MAX_IOVS: u32 = 1024;
const MAX_TABLES: usize = 1;
const MAX_TABLE_ELEMENTS: usize = 10_000;
const MAX_INSTANCES: usize = 1;
const MAX_MEMORIES: usize = 1;
const CLOCK_RESOLUTION_NS: u64 = 1_000_000;
pub const MAX_STDERR_BYTES_PER_TURN: usize = 64 * 1024;
const MIN_HOST_CALL_FUEL: u64 = 16;

/// Strict whitelist of allowed `wasi_snapshot_preview1` imports.
pub const ALLOWED_WASI_IMPORTS: &[&str] = &[
    "args_get",
    "args_sizes_get",
    "environ_get",
    "environ_sizes_get",
    "clock_res_get",
    "clock_time_get",
    "fd_advise",
    "fd_allocate",
    "fd_close",
    "fd_datasync",
    "fd_fdstat_get",
    "fd_fdstat_set_flags",
    "fd_fdstat_set_rights",
    "fd_filestat_get",
    "fd_filestat_set_size",
    "fd_filestat_set_times",
    "fd_pread",
    "fd_prestat_get",
    "fd_prestat_dir_name",
    "fd_pwrite",
    "fd_read",
    "fd_readdir",
    "fd_renumber",
    "fd_seek",
    "fd_sync",
    "fd_tell",
    "fd_write",
    "path_create_directory",
    "path_filestat_get",
    "path_filestat_set_times",
    "path_link",
    "path_open",
    "path_readlink",
    "path_remove_directory",
    "path_rename",
    "path_symlink",
    "path_unlink_file",
    "poll_oneoff",
    "proc_exit",
    "proc_raise",
    "sched_yield",
    "random_get",
    "sock_accept",
    "sock_recv",
    "sock_send",
    "sock_shutdown",
];

#[derive(Debug)]
pub struct ProcExitSentinel(pub u32);

impl std::fmt::Display for ProcExitSentinel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "wasi proc_exit({})", self.0)
    }
}

impl std::error::Error for ProcExitSentinel {}

#[derive(Debug)]
pub struct StdoutOverflowSentinel;

impl std::fmt::Display for StdoutOverflowSentinel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stdout limit exceeded")
    }
}

impl std::error::Error for StdoutOverflowSentinel {}

pub struct SandboxLimits {
    pub memory_bytes: usize,
    pub peak_memory_bytes: usize,
    pub memory_limit_hit: bool,
}

impl SandboxLimits {
    pub fn new(memory_bytes: usize) -> Self {
        Self {
            memory_bytes,
            peak_memory_bytes: 0,
            memory_limit_hit: false,
        }
    }
}

impl ResourceLimiter for SandboxLimits {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> WasmResult<bool> {
        self.peak_memory_bytes = self.peak_memory_bytes.max(current);
        if desired > self.memory_bytes {
            self.memory_limit_hit = true;
            return Ok(false);
        }
        self.peak_memory_bytes = self.peak_memory_bytes.max(desired);
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> WasmResult<bool> {
        Ok(desired <= MAX_TABLE_ELEMENTS)
    }

    fn instances(&self) -> usize {
        MAX_INSTANCES
    }

    fn tables(&self) -> usize {
        MAX_TABLES
    }

    fn memories(&self) -> usize {
        MAX_MEMORIES
    }
}

pub struct WasiHostState {
    stdin: Vec<u8>,
    stdin_pos: usize,
    pub stdout: Vec<u8>,
    stdout_limit: usize,
    pub stdout_overflow: bool,
    pub exit_code: Option<u32>,
    stderr_passthrough: bool,
    stderr_bytes_written: usize,
    rng: ChaCha8Rng,
    pub limits: SandboxLimits,
}

impl WasiHostState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        stdin: Vec<u8>,
        stdout_limit: usize,
        memory_limit: usize,
        stderr_passthrough: bool,
        hmac_secret: &[u8],
        match_id: &str,
        empire_id: u32,
        year: u32,
    ) -> Self {
        let context = format!("{}:{}:{}", match_id, empire_id, year);
        let seed = hmac_sha256(hmac_secret, context.as_bytes());
        Self {
            stdin,
            stdin_pos: 0,
            stdout: Vec::new(),
            stdout_limit,
            stdout_overflow: false,
            exit_code: None,
            stderr_passthrough,
            stderr_bytes_written: 0,
            rng: ChaCha8Rng::from_seed(seed),
            limits: SandboxLimits::new(memory_limit),
        }
    }
}

fn consume_host_fuel(caller: &mut Caller<'_, WasiHostState>, cost: u64) -> WasmResult<()> {
    if let Ok(rem) = caller.get_fuel() {
        if rem < cost {
            let _ = caller.set_fuel(0);
            return Err(Error::new(wasmtime::Trap::OutOfFuel));
        }
        let _ = caller.set_fuel(rem - cost);
    }
    Ok(())
}

fn get_memory(caller: &mut Caller<'_, WasiHostState>) -> Option<Memory> {
    caller.get_export("memory").and_then(|e| e.into_memory())
}

fn write_u32(mem: &Memory, caller: &mut Caller<'_, WasiHostState>, ptr: u32, val: u32) -> bool {
    let start = ptr as usize;
    let Some(end) = start.checked_add(4) else {
        return false;
    };
    let data = mem.data_mut(caller);
    if end > data.len() {
        return false;
    }
    data[start..end].copy_from_slice(&val.to_le_bytes());
    true
}

fn write_u64(mem: &Memory, caller: &mut Caller<'_, WasiHostState>, ptr: u32, val: u64) -> bool {
    let start = ptr as usize;
    let Some(end) = start.checked_add(8) else {
        return false;
    };
    let data = mem.data_mut(caller);
    if end > data.len() {
        return false;
    }
    data[start..end].copy_from_slice(&val.to_le_bytes());
    true
}

fn read_iovs(
    mem: &Memory,
    caller: &Caller<'_, WasiHostState>,
    iovs_ptr: u32,
    iovs_len: u32,
) -> Result<Vec<(usize, usize)>, i32> {
    if iovs_len > MAX_IOVS {
        return Err(ERRNO_INVAL);
    }
    let data = mem.data(caller);
    let mut out = Vec::with_capacity(iovs_len as usize);
    for i in 0..iovs_len as usize {
        let Some(off) = (iovs_ptr as usize).checked_add(i.saturating_mul(8)) else {
            return Err(ERRNO_FAULT);
        };
        let Some(end) = off.checked_add(8) else {
            return Err(ERRNO_FAULT);
        };
        if end > data.len() {
            return Err(ERRNO_FAULT);
        }
        let buf_ptr = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]) as usize;
        let buf_len =
            u32::from_le_bytes([data[off + 4], data[off + 5], data[off + 6], data[off + 7]]) as usize;
        let Some(buf_end) = buf_ptr.checked_add(buf_len) else {
            return Err(ERRNO_FAULT);
        };
        if buf_end > data.len() {
            return Err(ERRNO_FAULT);
        }
        out.push((buf_ptr, buf_len));
    }
    Ok(out)
}

pub fn register_wasi_preview1(linker: &mut Linker<WasiHostState>) -> WasmResult<()> {
    let m = "wasi_snapshot_preview1";

    // argv = ["bot"]
    linker.func_wrap(
        m,
        "args_sizes_get",
        |mut caller: Caller<'_, WasiHostState>, argc: u32, argv_buf_size: u32| -> i32 {
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            if !write_u32(&mem, &mut caller, argc, 1)
                || !write_u32(&mem, &mut caller, argv_buf_size, 4)
            {
                return ERRNO_FAULT;
            }
            ERRNO_SUCCESS
        },
    )?;

    linker.func_wrap(
        m,
        "args_get",
        |mut caller: Caller<'_, WasiHostState>, argv: u32, argv_buf: u32| -> i32 {
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            if !write_u32(&mem, &mut caller, argv, argv_buf) {
                return ERRNO_FAULT;
            }
            let start = argv_buf as usize;
            let Some(end) = start.checked_add(4) else {
                return ERRNO_FAULT;
            };
            let data = mem.data_mut(&mut caller);
            if end > data.len() {
                return ERRNO_FAULT;
            }
            data[start..end].copy_from_slice(b"bot\0");
            ERRNO_SUCCESS
        },
    )?;

    // Empty environment
    linker.func_wrap(
        m,
        "environ_sizes_get",
        |mut caller: Caller<'_, WasiHostState>, environc: u32, environ_buf_size: u32| -> i32 {
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            if !write_u32(&mem, &mut caller, environc, 0)
                || !write_u32(&mem, &mut caller, environ_buf_size, 0)
            {
                return ERRNO_FAULT;
            }
            ERRNO_SUCCESS
        },
    )?;
    linker.func_wrap(m, "environ_get", |_: u32, _: u32| -> i32 { ERRNO_SUCCESS })?;

    // Clocks: constant resolution (1 ms), zero wall/monotonic time, poll_oneoff disabled.
    linker.func_wrap(
        m,
        "clock_res_get",
        |mut caller: Caller<'_, WasiHostState>, _id: u32, res_ptr: u32| -> i32 {
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            if !write_u64(&mem, &mut caller, res_ptr, CLOCK_RESOLUTION_NS) {
                return ERRNO_FAULT;
            }
            ERRNO_SUCCESS
        },
    )?;
    linker.func_wrap(
        m,
        "clock_time_get",
        |mut caller: Caller<'_, WasiHostState>, _id: u32, _precision: u64, time_ptr: u32| -> i32 {
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            if !write_u64(&mem, &mut caller, time_ptr, 0) {
                return ERRNO_FAULT;
            }
            ERRNO_SUCCESS
        },
    )?;
    linker.func_wrap(
        m,
        "poll_oneoff",
        |_: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOSYS },
    )?;
    linker.func_wrap(m, "sched_yield", || -> i32 { ERRNO_SUCCESS })?;

    // Single per-turn HMAC-seeded ChaCha8Rng stream with proportional fuel accounting.
    linker.func_wrap(
        m,
        "random_get",
        |mut caller: Caller<'_, WasiHostState>, buf_ptr: u32, buf_len: u32| -> WasmResult<i32> {
            let Some(mem) = get_memory(&mut caller) else {
                consume_host_fuel(&mut caller, MIN_HOST_CALL_FUEL)?;
                return Ok(ERRNO_FAULT);
            };
            let start = buf_ptr as usize;
            let Some(end) = start.checked_add(buf_len as usize) else {
                consume_host_fuel(&mut caller, MIN_HOST_CALL_FUEL)?;
                return Ok(ERRNO_FAULT);
            };
            if end > mem.data(&caller).len() {
                consume_host_fuel(&mut caller, MIN_HOST_CALL_FUEL)?;
                return Ok(ERRNO_FAULT);
            }
            let cost = (buf_len as u64).saturating_mul(2).max(MIN_HOST_CALL_FUEL);
            consume_host_fuel(&mut caller, cost)?;
            let (data, host) = mem.data_and_store_mut(&mut caller);
            host.rng.fill_bytes(&mut data[start..end]);
            Ok(ERRNO_SUCCESS)
        },
    )?;

    // Process lifecycle.
    linker.func_wrap(
        m,
        "proc_exit",
        |mut caller: Caller<'_, WasiHostState>, code: u32| -> WasmResult<()> {
            caller.data_mut().exit_code = Some(code);
            Err(Error::new(ProcExitSentinel(code)))
        },
    )?;
    linker.func_wrap(m, "proc_raise", |_: u32| -> i32 { ERRNO_NOSYS })?;

    // stdin / stdout / stderr + denied fd ops.
    linker.func_wrap(
        m,
        "fd_read",
        |mut caller: Caller<'_, WasiHostState>,
         fd: u32,
         iovs_ptr: u32,
         iovs_len: u32,
         nread_ptr: u32|
         -> i32 {
            if fd != 0 {
                return ERRNO_BADF;
            }
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            let iovs = match read_iovs(&mem, &caller, iovs_ptr, iovs_len) {
                Ok(v) => v,
                Err(code) => return code,
            };
            let mut total = 0usize;
            {
                let (data, host) = mem.data_and_store_mut(&mut caller);
                for (ptr, len) in iovs {
                    let avail = host.stdin.len().saturating_sub(host.stdin_pos);
                    if avail == 0 {
                        break;
                    }
                    let take = avail.min(len);
                    data[ptr..ptr + take]
                        .copy_from_slice(&host.stdin[host.stdin_pos..host.stdin_pos + take]);
                    host.stdin_pos += take;
                    total += take;
                }
            }
            if !write_u32(&mem, &mut caller, nread_ptr, total as u32) {
                return ERRNO_FAULT;
            }
            ERRNO_SUCCESS
        },
    )?;

    linker.func_wrap(
        m,
        "fd_write",
        |mut caller: Caller<'_, WasiHostState>,
         fd: u32,
         iovs_ptr: u32,
         iovs_len: u32,
         nwritten_ptr: u32|
         -> WasmResult<i32> {
            if fd != 1 && fd != 2 {
                return Ok(ERRNO_BADF);
            }
            let Some(mem) = get_memory(&mut caller) else {
                return Ok(ERRNO_FAULT);
            };
            let iovs = match read_iovs(&mem, &caller, iovs_ptr, iovs_len) {
                Ok(v) => v,
                Err(code) => return Ok(code),
            };
            let mut total = 0usize;
            if fd == 1 {
                let (data, host) = mem.data_and_store_mut(&mut caller);
                for (ptr, len) in iovs {
                    if host.stdout.len().saturating_add(len) > host.stdout_limit {
                        host.stdout_overflow = true;
                        return Err(Error::new(StdoutOverflowSentinel));
                    }
                    host.stdout.extend_from_slice(&data[ptr..ptr + len]);
                    total += len;
                }
            } else {
                let total_len: usize = iovs.iter().fold(0usize, |acc, &(_, len)| acc.saturating_add(len));
                let cost = (total_len as u64)
                    .saturating_add(iovs.len() as u64)
                    .max(MIN_HOST_CALL_FUEL);
                consume_host_fuel(&mut caller, cost)?;
                let (data, host) = mem.data_and_store_mut(&mut caller);
                for (ptr, len) in iovs {
                    if host.stderr_passthrough {
                        let rem = MAX_STDERR_BYTES_PER_TURN.saturating_sub(host.stderr_bytes_written);
                        let take = len.min(rem);
                        if take > 0 {
                            let _ = std::io::stderr().write_all(&data[ptr..ptr + take]);
                            host.stderr_bytes_written = host.stderr_bytes_written.saturating_add(take);
                        }
                    }
                    total += len;
                }
            }
            if !write_u32(&mem, &mut caller, nwritten_ptr, total as u32) {
                return Ok(ERRNO_FAULT);
            }
            Ok(ERRNO_SUCCESS)
        },
    )?;

    linker.func_wrap(
        m,
        "fd_fdstat_get",
        |mut caller: Caller<'_, WasiHostState>, fd: u32, buf_ptr: u32| -> i32 {
            let rights = match fd {
                0 => RIGHT_FD_READ,
                1 | 2 => RIGHT_FD_WRITE,
                _ => return ERRNO_BADF,
            };
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            let start = buf_ptr as usize;
            let Some(end) = start.checked_add(24) else {
                return ERRNO_FAULT;
            };
            let data = mem.data_mut(&mut caller);
            if end > data.len() {
                return ERRNO_FAULT;
            }
            data[start..end].fill(0);
            data[start] = FILETYPE_CHARACTER_DEVICE;
            data[start + 8..start + 16].copy_from_slice(&rights.to_le_bytes());
            ERRNO_SUCCESS
        },
    )?;

    linker.func_wrap(
        m,
        "fd_filestat_get",
        |mut caller: Caller<'_, WasiHostState>, fd: u32, buf_ptr: u32| -> i32 {
            if fd > 2 {
                return ERRNO_BADF;
            }
            let Some(mem) = get_memory(&mut caller) else {
                return ERRNO_FAULT;
            };
            let start = buf_ptr as usize;
            let Some(end) = start.checked_add(64) else {
                return ERRNO_FAULT;
            };
            let data = mem.data_mut(&mut caller);
            if end > data.len() {
                return ERRNO_FAULT;
            }
            data[start..end].fill(0);
            data[start + 16] = FILETYPE_CHARACTER_DEVICE;
            ERRNO_SUCCESS
        },
    )?;

    linker.func_wrap(m, "fd_close", |fd: u32| -> i32 {
        if fd <= 2 {
            ERRNO_SUCCESS
        } else {
            ERRNO_BADF
        }
    })?;
    linker.func_wrap(m, "fd_sync", |fd: u32| -> i32 {
        if fd == 1 || fd == 2 {
            ERRNO_SUCCESS
        } else {
            ERRNO_BADF
        }
    })?;
    linker.func_wrap(m, "fd_datasync", |_: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_advise", |_: u32, _: u64, _: u64, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_allocate", |_: u32, _: u64, _: u64| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_fdstat_set_flags", |_: u32, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_fdstat_set_rights", |_: u32, _: u64, _: u64| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_filestat_set_size", |_: u32, _: u64| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_filestat_set_times", |_: u32, _: u64, _: u64, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_pread", |fd: u32, _: u32, _: u32, _: u64, _: u32| -> i32 {
        if fd <= 2 { ERRNO_SPIPE } else { ERRNO_BADF }
    })?;
    linker.func_wrap(m, "fd_prestat_get", |_: u32, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_prestat_dir_name", |_: u32, _: u32, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_pwrite", |fd: u32, _: u32, _: u32, _: u64, _: u32| -> i32 {
        if fd <= 2 { ERRNO_SPIPE } else { ERRNO_BADF }
    })?;
    linker.func_wrap(m, "fd_readdir", |_: u32, _: u32, _: u32, _: u64, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_renumber", |_: u32, _: u32| -> i32 { ERRNO_BADF })?;
    linker.func_wrap(m, "fd_seek", |fd: u32, _: i64, _: u32, _: u32| -> i32 {
        if fd <= 2 { ERRNO_SPIPE } else { ERRNO_BADF }
    })?;
    linker.func_wrap(m, "fd_tell", |fd: u32, _: u32| -> i32 {
        if fd <= 2 { ERRNO_SPIPE } else { ERRNO_BADF }
    })?;

    // Filesystem path operations: unconditionally denied (no preopens).
    linker.func_wrap(m, "path_create_directory", |_: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_filestat_get", |_: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_filestat_set_times", |_: u32, _: u32, _: u32, _: u32, _: u64, _: u64, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_link", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_open", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u64, _: u64, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_readlink", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_remove_directory", |_: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_rename", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_symlink", |_: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;
    linker.func_wrap(m, "path_unlink_file", |_: u32, _: u32, _: u32| -> i32 { ERRNO_NOTCAPABLE })?;

    // Networking sockets: unconditionally denied.
    linker.func_wrap(m, "sock_accept", |_: u32, _: u32, _: u32| -> i32 { ERRNO_NOSYS })?;
    linker.func_wrap(m, "sock_recv", |_: u32, _: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOSYS })?;
    linker.func_wrap(m, "sock_send", |_: u32, _: u32, _: u32, _: u32, _: u32| -> i32 { ERRNO_NOSYS })?;
    linker.func_wrap(m, "sock_shutdown", |_: u32, _: u32| -> i32 { ERRNO_NOSYS })?;

    Ok(())
}
