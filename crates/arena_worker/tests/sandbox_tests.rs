use arena_core::{
    BotFaultCode, BotTurnRequest, RejectCode, WorkerLimits, ARENA_PROTOCOL_VERSION,
    MAX_BOT_STATE_BYTES, MAX_ORDER_NAME_CHARS,
};
use arena_worker::sandbox::{execute_turn, validate_module_contract, SandboxEngine, TurnExecError};
use sim_core::galaxy::generate_galaxy;
use sim_core::visibility::build_player_view;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use wasmtime::Module;

fn sample_request() -> BotTurnRequest {
    let u = generate_galaxy(42, 16, 2);
    let view = build_player_view(&u, 1).expect("view");
    BotTurnRequest {
        protocol_version: ARENA_PROTOCOL_VERSION,
        match_id: "test_0_0".to_string(),
        game_index: 0,
        total_games: 2,
        turn_index: 0,
        year: 2400,
        time_budget_ms: 3000,
        fuel_budget: Some(1_000_000_000),
        bot_state: None,
        view,
    }
}

fn compile_wat(sandbox: &SandboxEngine, src: &str) -> Module {
    let wasm = wat::parse_str(src).expect("parse wat");
    let module = Module::new(&sandbox.engine, &wasm).expect("compile wat");
    validate_module_contract(&module).expect("valid contract");
    module
}

fn run_wat_turn(src: &str, limits: &WorkerLimits) -> Result<arena_worker::sandbox::TurnExecOk, TurnExecError> {
    let sandbox = SandboxEngine::new(limits, Arc::new(AtomicBool::new(false))).unwrap();
    let module = compile_wat(&sandbox, src);
    execute_turn(&sandbox, &module, &sample_request(), b"test-hmac-secret", 1, limits, false)
}

fn wat_write_const(json: &str) -> String {
    let bytes_len = json.len();
    let escaped: String = json
        .bytes()
        .map(|b| format!("\\{:02x}", b))
        .collect();
    format!(
        r#"(module
          (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
          (memory (export "memory") 4)
          (data (i32.const 1024) "{escaped}")
          (func (export "_start")
            (i32.store (i32.const 0) (i32.const 1024))
            (i32.store (i32.const 4) (i32.const {bytes_len}))
            (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 16)))
          )
        )"#
    )
}

#[test]
fn valid_bot_returns_orders_and_state() {
    let limits = WorkerLimits::default();
    let ok = run_wat_turn(&wat_write_const(r#"{"orders":{},"bot_state":"hello"}"#), &limits)
        .expect("should succeed");
    assert_eq!(ok.bot_state.as_deref(), Some("hello"));
    assert!(ok.fuel_used > 0);
}

#[test]
fn infinite_loop_in_start_hits_out_of_fuel() {
    let limits = WorkerLimits {
        fuel_per_turn: 100_000,
        ..Default::default()
    };
    let src = r#"(module
      (memory (export "memory") 1)
      (func (export "_start")
        (loop $l (br $l))
      )
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapOutOfFuel),
        other => panic!("expected TrapOutOfFuel, got {:?}", other),
    }
}

#[test]
fn infinite_loop_in_wasm_start_section_hits_out_of_fuel() {
    let limits = WorkerLimits {
        fuel_per_turn: 100_000,
        ..Default::default()
    };
    let src = r#"(module
      (memory (export "memory") 1)
      (func $init (loop $l (br $l)))
      (start $init)
      (func (export "_start"))
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapOutOfFuel),
        other => panic!("expected TrapOutOfFuel in start section, got {:?}", other),
    }
}

#[test]
fn memory_growth_past_32mib_faults() {
    let limits = WorkerLimits::default();
    let src = r#"(module
      (memory (export "memory") 1)
      (func (export "_start")
        (if (i32.ne (memory.grow (i32.const 1024)) (i32.const -1))
          (then unreachable)
        )
        ;; Force explicit trap on failed allocation just like Rust alloc abort.
        (unreachable)
      )
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapOutOfMemory),
        other => panic!("expected TrapOutOfMemory, got {:?}", other),
    }
}

#[test]
fn deep_recursion_hits_stack_overflow() {
    let limits = WorkerLimits::default();
    let src = r#"(module
      (memory (export "memory") 1)
      (func $rec (call $rec))
      (func (export "_start") (call $rec))
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapStackOverflow),
        other => panic!("expected TrapStackOverflow, got {:?}", other),
    }
}

#[test]
fn stdout_flood_stops_at_limit() {
    let limits = WorkerLimits::default();
    let src = r#"(module
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 20)
      (func (export "_start")
        (i32.store (i32.const 0) (i32.const 64))
        (i32.store (i32.const 4) (i32.const 1048576))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 16)))
      )
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, stdout_bytes, .. }) => {
            assert_eq!(code, BotFaultCode::StdoutTooLarge);
            assert!(stdout_bytes <= limits.stdout_bytes as u64);
        }
        other => panic!("expected StdoutTooLarge, got {:?}", other),
    }
}

#[test]
fn invalid_json_invalid_orders_and_oversized_bot_state() {
    let limits = WorkerLimits::default();
    match run_wat_turn(&wat_write_const("not json"), &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::InvalidJson),
        other => panic!("expected InvalidJson, got {:?}", other),
    }

    let long_name = "A".repeat(MAX_ORDER_NAME_CHARS + 1);
    let bad_orders = format!(r#"{{"orders":{{"fleet_renames":{{"1":"{}"}}}}}}"#, long_name);
    match run_wat_turn(&wat_write_const(&bad_orders), &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::InvalidOrders),
        other => panic!("expected InvalidOrders, got {:?}", other),
    }

    let big_state = "s".repeat(MAX_BOT_STATE_BYTES + 1);
    let bad_state = format!(r#"{{"orders":{{}},"bot_state":"{}"}}"#, big_state);
    match run_wat_turn(&wat_write_const(&bad_state), &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::BotStateTooLarge),
        other => panic!("expected BotStateTooLarge, got {:?}", other),
    }
}

#[test]
fn proc_exit_and_unreachable_codes() {
    let limits = WorkerLimits::default();
    let exit_ok = r#"(module
      (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 100) "{\"orders\":{}}")
      (func (export "_start")
        (i32.store (i32.const 0) (i32.const 100))
        (i32.store (i32.const 4) (i32.const 13))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 16)))
        (call $proc_exit (i32.const 0))
      )
    )"#;
    assert!(run_wat_turn(exit_ok, &limits).is_ok());

    let exit_fail = r#"(module
      (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
      (memory (export "memory") 1)
      (func (export "_start") (call $proc_exit (i32.const 1)))
    )"#;
    match run_wat_turn(exit_fail, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::ExitNonZero),
        other => panic!("expected ExitNonZero, got {:?}", other),
    }

    let trap_unreach = r#"(module
      (memory (export "memory") 1)
      (func (export "_start") (unreachable))
    )"#;
    match run_wat_turn(trap_unreach, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapWasmFault),
        other => panic!("expected TrapWasmFault, got {:?}", other),
    }
}

#[test]
fn contract_rejects_forbidden_import_and_missing_start() {
    let limits = WorkerLimits::default();
    let sandbox = SandboxEngine::new(&limits, Arc::new(AtomicBool::new(false))).unwrap();

    let bad_imp = wat::parse_str(
        r#"(module
          (import "env" "secret" (func $s))
          (func (export "_start") (call $s))
        )"#,
    )
    .unwrap();
    let m1 = Module::new(&sandbox.engine, &bad_imp).unwrap();
    assert_eq!(validate_module_contract(&m1), Err(RejectCode::UnsupportedImport));

    let no_start = wat::parse_str(r#"(module (func (export "run")))"#).unwrap();
    let m2 = Module::new(&sandbox.engine, &no_start).unwrap();
    assert_eq!(validate_module_contract(&m2), Err(RejectCode::NoStartExport));
}

#[test]
fn wasi_capabilities_denied_and_random_is_hmac_deterministic() {
    let limits = WorkerLimits::default();
    let src = r#"(module
      (import "wasi_snapshot_preview1" "poll_oneoff" (func $poll (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "clock_time_get" (func $ctime (param i32 i64 i32) (result i32)))
      (import "wasi_snapshot_preview1" "clock_res_get" (func $cres (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_prestat_get" (func $prestat (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "path_open" (func $popen (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "environ_sizes_get" (func $envsz (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "random_get" (func $rand (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 1024) "{\"orders\":{},\"bot_state\":\"00000000\"}")
      (func $hex (param $n i32) (result i32)
        (if (result i32) (i32.lt_u (local.get $n) (i32.const 10))
          (then (i32.add (i32.const 48) (local.get $n)))
          (else (i32.add (i32.const 87) (local.get $n)))
        )
      )
      (func (export "_start")
        ;; poll_oneoff must return ENOSYS (52)
        (if (i32.ne (call $poll (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 16)) (i32.const 52))
          (then unreachable))
        ;; clock_time_get must return 0
        (drop (call $ctime (i32.const 0) (i64.const 0) (i32.const 32)))
        (if (i64.ne (i64.load (i32.const 32)) (i64.const 0)) (then unreachable))
        ;; clock_res_get must return 1_000_000
        (drop (call $cres (i32.const 0) (i32.const 40)))
        (if (i64.ne (i64.load (i32.const 40)) (i64.const 1000000)) (then unreachable))
        ;; fd_prestat_get must return EBADF (8)
        (if (i32.ne (call $prestat (i32.const 3) (i32.const 48)) (i32.const 8)) (then unreachable))
        ;; path_open must return ENOTCAPABLE (76)
        (if (i32.ne (call $popen (i32.const 3) (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 0) (i64.const 0) (i64.const 0) (i32.const 0) (i32.const 56)) (i32.const 76)) (then unreachable))
        ;; environ_sizes_get must return 0 env vars
        (drop (call $envsz (i32.const 64) (i32.const 68)))
        (if (i32.ne (i32.load (i32.const 64)) (i32.const 0)) (then unreachable))
        ;; Two sequential random_get calls yield deterministic, distinct 2-byte outputs
        (drop (call $rand (i32.const 80) (i32.const 2)))
        (drop (call $rand (i32.const 82) (i32.const 2)))
        (i32.store8 (i32.const 1050) (call $hex (i32.shr_u (i32.load8_u (i32.const 80)) (i32.const 4))))
        (i32.store8 (i32.const 1051) (call $hex (i32.and (i32.load8_u (i32.const 80)) (i32.const 15))))
        (i32.store8 (i32.const 1052) (call $hex (i32.shr_u (i32.load8_u (i32.const 81)) (i32.const 4))))
        (i32.store8 (i32.const 1053) (call $hex (i32.and (i32.load8_u (i32.const 81)) (i32.const 15))))
        (i32.store8 (i32.const 1054) (call $hex (i32.shr_u (i32.load8_u (i32.const 82)) (i32.const 4))))
        (i32.store8 (i32.const 1055) (call $hex (i32.and (i32.load8_u (i32.const 82)) (i32.const 15))))
        (i32.store8 (i32.const 1056) (call $hex (i32.shr_u (i32.load8_u (i32.const 83)) (i32.const 4))))
        (i32.store8 (i32.const 1057) (call $hex (i32.and (i32.load8_u (i32.const 83)) (i32.const 15))))
        (i32.store (i32.const 0) (i32.const 1024))
        (i32.store (i32.const 4) (i32.const 36))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 16)))
      )
    )"#;
    let r1 = run_wat_turn(src, &limits).expect("run 1").bot_state.unwrap();
    let r2 = run_wat_turn(src, &limits).expect("run 2").bot_state.unwrap();
    assert_eq!(r1, r2, "random_get must be deterministic for same secret/match/empire/year");
    assert_ne!(&r1[0..4], &r1[4..8], "sequential random_get calls must advance stream");
}

#[test]
fn raw_wasm_limits_reject_unexported_oversized_memory_and_tables() {
    let big_mem = wat::parse_str(r#"(module (memory 600) (func (export "_start")))"#).unwrap();
    assert_eq!(
        arena_worker::sandbox::validate_raw_wasm_limits(&big_mem),
        Err(RejectCode::WasmInvalid)
    );
    let big_table =
        wat::parse_str(r#"(module (table 12000 funcref) (func (export "_start")))"#).unwrap();
    assert_eq!(
        arena_worker::sandbox::validate_raw_wasm_limits(&big_table),
        Err(RejectCode::WasmInvalid)
    );
    let two_tables = wat::parse_str(
        r#"(module (table 1 funcref) (table 1 funcref) (func (export "_start")))"#,
    )
    .unwrap();
    assert_eq!(
        arena_worker::sandbox::validate_raw_wasm_limits(&two_tables),
        Err(RejectCode::WasmInvalid)
    );
    let ok_mod =
        wat::parse_str(r#"(module (memory 4) (table 10 funcref) (func (export "_start")))"#)
            .unwrap();
    assert_eq!(arena_worker::sandbox::validate_raw_wasm_limits(&ok_mod), Ok(()));
}

#[test]
fn proc_exit_zero_in_wasm_start_section_succeeds() {
    let limits = WorkerLimits::default();
    let src = r#"(module
      (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 100) "{\"orders\":{},\"bot_state\":\"from-start\"}")
      (func $init
        (i32.store (i32.const 0) (i32.const 100))
        (i32.store (i32.const 4) (i32.const 38))
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 16)))
        (call $proc_exit (i32.const 0))
      )
      (start $init)
      (func (export "_start"))
    )"#;
    let ok = run_wat_turn(src, &limits).expect("proc_exit(0) in start should succeed");
    assert_eq!(ok.bot_state.as_deref(), Some("from-start"));
}

#[test]
fn random_get_large_buffer_charges_fuel_and_traps_out_of_fuel() {
    let limits = WorkerLimits {
        fuel_per_turn: 200_000,
        ..Default::default()
    };
    let src = r#"(module
      (import "wasi_snapshot_preview1" "random_get" (func $rand (param i32 i32) (result i32)))
      (memory (export "memory") 2)
      (func (export "_start")
        (loop $l
          (drop (call $rand (i32.const 0) (i32.const 65536)))
          (br $l)
        )
      )
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapOutOfFuel),
        other => panic!("expected TrapOutOfFuel from random_get fuel charge, got {:?}", other),
    }
}

#[test]
fn caught_memory_grow_failure_followed_by_out_of_fuel_reports_out_of_fuel() {
    let limits = WorkerLimits {
        fuel_per_turn: 100_000,
        ..Default::default()
    };
    let src = r#"(module
      (memory (export "memory") 1)
      (func (export "_start")
        (drop (memory.grow (i32.const 1024)))
        (loop $l (br $l))
      )
    )"#;
    match run_wat_turn(src, &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::TrapOutOfFuel),
        other => panic!("expected TrapOutOfFuel after ignored memory.grow failure, got {:?}", other),
    }
}

#[test]
fn oversized_orders_waypoints_faults_with_invalid_orders() {
    let limits = WorkerLimits::default();
    let wps: Vec<String> = (0..65)
        .map(|i| format!(r#"{{"x":{}.0,"y":0.0,"warp":5,"task":"None"}}"#, i))
        .collect();
    let json = format!(r#"{{"orders":{{"fleet_waypoints":{{"1":[{}]}}}}}}"#, wps.join(","));
    match run_wat_turn(&wat_write_const(&json), &limits) {
        Err(TurnExecError::Fault { code, .. }) => assert_eq!(code, BotFaultCode::InvalidOrders),
        other => panic!("expected InvalidOrders for 65 waypoints, got {:?}", other),
    }
}

#[test]
fn compile_in_subprocess_valid_and_custom_limits() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_arena_worker"));
    let dir = std::env::temp_dir().join(format!("arena_sub_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wasm_path = dir.join("bot.wasm");
    let cwasm_path = dir.join("bot.cwasm");

    let valid_wasm = wat::parse_str(wat_write_const(r#"{"orders":{}}"#)).unwrap();
    std::fs::write(&wasm_path, &valid_wasm).unwrap();

    // Custom memory_bytes limit below initial memory pages rejects before compilation.
    let small_mem_limits = WorkerLimits {
        memory_bytes: 2 * 65_536, // valid_wasm declares 4 pages
        ..Default::default()
    };
    let cancelled = AtomicBool::new(false);
    assert_eq!(
        arena_worker::sandbox::compile_in_subprocess_with_exe(
            exe,
            &wasm_path,
            &cwasm_path,
            &small_mem_limits,
            &cancelled,
        ),
        Err(RejectCode::WasmInvalid)
    );

    // Custom cwasm_max_bytes limit rejects oversized compiled artifact.
    let tiny_cwasm_limits = WorkerLimits {
        cwasm_max_bytes: 16,
        ..Default::default()
    };
    assert_eq!(
        arena_worker::sandbox::compile_in_subprocess_with_exe(
            exe,
            &wasm_path,
            &cwasm_path,
            &tiny_cwasm_limits,
            &cancelled,
        ),
        Err(RejectCode::CompiledTooLarge)
    );

    // Custom memory_bytes (16 MiB) compiles and loads cleanly in matching parent SandboxEngine.
    let custom_limits = WorkerLimits {
        memory_bytes: 16 * 1024 * 1024,
        ..Default::default()
    };
    let sz = arena_worker::sandbox::compile_in_subprocess_with_exe(
        exe,
        &wasm_path,
        &cwasm_path,
        &custom_limits,
        &cancelled,
    )
    .expect("custom limits compile should succeed");
    assert!(sz > 0);
    let sandbox = SandboxEngine::new(&custom_limits, Arc::new(AtomicBool::new(false))).unwrap();
    let module = sandbox.load_compiled_module(&cwasm_path).expect("load matching cwasm");
    let ok = execute_turn(&sandbox, &module, &sample_request(), b"sec", 1, &custom_limits, false)
        .expect("execute custom-limit module");
    assert!(ok.fuel_used > 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_wasm_file_accepts_valid_and_rejects_bad_import_and_smoke_fault() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_arena_worker"));
    let dir = std::env::temp_dir().join(format!("arena_val_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let limits = WorkerLimits::default();

    let ok_path = dir.join("ok.wasm");
    std::fs::write(&ok_path, wat::parse_str(wat_write_const(r#"{"orders":{}}"#)).unwrap()).unwrap();
    let ok_res = arena_worker::runner::validate_wasm_file_with_exe(
        exe,
        &ok_path,
        "Joat",
        2,
        42,
        b"sec",
        &limits,
        Arc::new(AtomicBool::new(false)),
        false,
    )
    .expect("validate ok");
    assert_eq!(ok_res.outcome, "accepted");
    assert_eq!(ok_res.report.turns_run, 2);

    let bad_imp_path = dir.join("bad_imp.wasm");
    std::fs::write(
        &bad_imp_path,
        wat::parse_str(
            r#"(module
              (import "env" "evil" (func $evil))
              (memory (export "memory") 1)
              (func (export "_start") (call $evil))
            )"#,
        )
        .unwrap(),
    )
    .unwrap();
    let bad_imp_res = arena_worker::runner::validate_wasm_file_with_exe(
        exe,
        &bad_imp_path,
        "Joat",
        2,
        42,
        b"sec",
        &limits,
        Arc::new(AtomicBool::new(false)),
        false,
    )
    .expect("validate bad import");
    assert_eq!(bad_imp_res.outcome, "rejected");
    assert_eq!(bad_imp_res.reject_code, Some(RejectCode::UnsupportedImport));

    let fault_path = dir.join("fault.wasm");
    std::fs::write(
        &fault_path,
        wat::parse_str(r#"(module (memory (export "memory") 1) (func (export "_start") unreachable))"#)
            .unwrap(),
    )
    .unwrap();
    let fault_res = arena_worker::runner::validate_wasm_file_with_exe(
        exe,
        &fault_path,
        "Joat",
        2,
        42,
        b"sec",
        &limits,
        Arc::new(AtomicBool::new(false)),
        false,
    )
    .expect("validate smoke fault");
    assert_eq!(fault_res.outcome, "rejected");
    assert_eq!(fault_res.reject_code, Some(RejectCode::SmokeTestFault));
    assert_eq!(fault_res.report.fault_code, Some(BotFaultCode::TrapWasmFault));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cwasm_cache_hit_lru_eviction_and_validation_guards() {
    use arena_worker::cache::CwasmCache;
    use arena_worker::sandbox::engine_fingerprint;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let dir = std::env::temp_dir().join(format!("arena_cwasm_cache_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let src_dir = std::env::temp_dir().join(format!("arena_cwasm_src_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src_dir);
    std::fs::create_dir_all(&src_dir).unwrap();

    let limits = WorkerLimits::default();
    let fp = engine_fingerprint(&limits);

    // Timeout and compile memory changes do NOT alter the engine fingerprint.
    let diff_timeout = WorkerLimits {
        compile_timeout_secs: 90,
        compile_memory_bytes: 512 * 1024 * 1024,
        ..limits.clone()
    };
    assert_eq!(fp, engine_fingerprint(&diff_timeout));

    // Execution/memory reservation changes DO alter the engine fingerprint.
    let diff_mem = WorkerLimits {
        memory_bytes: 16 * 1024 * 1024,
        ..limits.clone()
    };
    assert_ne!(fp, engine_fingerprint(&diff_mem));

    let sha1 = "a".repeat(64);
    let sha2 = "b".repeat(64);
    let sha3 = "c".repeat(64);

    let f1 = src_dir.join("1.cwasm");
    let f2 = src_dir.join("2.cwasm");
    let f3 = src_dir.join("3.cwasm");
    std::fs::write(&f1, vec![1u8; 60]).unwrap();
    std::fs::write(&f2, vec![2u8; 60]).unwrap();
    std::fs::write(&f3, vec![3u8; 60]).unwrap();

    // Cap fits two 60-byte entries, evicts the least-recently-used on the third insert.
    let cache = CwasmCache::new(dir.clone(), 130);
    // Reject malformed keys without creating entries.
    assert!(cache.put_from_file("../bad", &fp, &f1).is_err());
    assert!(cache.get("../bad", &fp, 1024).is_none());

    cache.put_from_file(&sha1, &fp, &f1).expect("put sha1");
    let mode = std::fs::symlink_metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "cache dir must be private 0o700");

    std::thread::sleep(Duration::from_millis(30));
    cache.put_from_file(&sha2, &fp, &f2).expect("put sha2");

    // Touch sha1 via get() so sha2 becomes the oldest entry.
    std::thread::sleep(Duration::from_millis(30));
    assert!(cache.get(&sha1, &fp, 1024).is_some());
    assert!(cache.get(&sha1, &engine_fingerprint(&diff_mem), 1024).is_none());

    std::thread::sleep(Duration::from_millis(30));
    cache.put_from_file(&sha3, &fp, &f3).expect("put sha3 triggers LRU eviction");

    assert!(cache.get(&sha1, &fp, 1024).is_some(), "sha1 was touched and should stay");
    assert!(cache.get(&sha3, &fp, 1024).is_some(), "sha3 was just inserted and should stay");
    assert!(cache.get(&sha2, &fp, 1024).is_none(), "sha2 should have been evicted");

    // Respects max_file_bytes guard.
    assert!(cache.get(&sha1, &fp, 10).is_none());

    // Disabled cache (max_bytes = 0) never hits.
    let disabled = CwasmCache::new(dir.clone(), 0);
    assert!(!disabled.is_enabled());
    assert!(disabled.get(&sha1, &fp, 1024).is_none());

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&src_dir);
}

#[test]
fn cwasm_cache_corrupt_entry_invalidates_and_recompiles() {
    use arena_worker::cache::CwasmCache;
    use arena_worker::sandbox::engine_fingerprint;

    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_arena_worker"));
    let dir = std::env::temp_dir().join(format!("arena_cwasm_corrupt_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cache_dir = dir.join("cache");
    let cache = CwasmCache::new(cache_dir.clone(), 16 * 1024 * 1024);

    let limits = WorkerLimits::default();
    let fp = engine_fingerprint(&limits);
    let wasm = wat::parse_str(wat_write_const(r#"{"orders":{}}"#)).unwrap();
    let sha = arena_core::crypto::sha256_hex(&wasm);
    let wasm_path = dir.join("bot.wasm");
    let cwasm_path = dir.join("bot.cwasm");
    let bad_path = dir.join("bad.cwasm");
    std::fs::write(&wasm_path, &wasm).unwrap();
    std::fs::write(&bad_path, b"not a valid cwasm module").unwrap();

    // Seed corrupt entry and confirm load fails, then invalidate cleanly.
    let cached_bad = cache.put_from_file(&sha, &fp, &bad_path).expect("put corrupt");
    let sandbox = SandboxEngine::new(&limits, Arc::new(AtomicBool::new(false))).unwrap();
    assert!(sandbox.load_compiled_module(&cached_bad).is_err());
    cache.invalidate(&sha, &fp);
    assert!(cache.get(&sha, &fp, limits.cwasm_max_bytes).is_none());

    // Compile fresh, repopulate cache, and load from cached copy.
    arena_worker::sandbox::compile_in_subprocess_with_exe(
        exe,
        &wasm_path,
        &cwasm_path,
        &limits,
        &AtomicBool::new(false),
    )
    .expect("compile fresh");
    cache.put_from_file(&sha, &fp, &cwasm_path).expect("put valid");
    let hit = cache.get(&sha, &fp, limits.cwasm_max_bytes).expect("cache hit");
    let module = sandbox.load_compiled_module(&hit).expect("load repopulated cwasm");
    let ok = execute_turn(&sandbox, &module, &sample_request(), b"sec", 1, &limits, false)
        .expect("execute cached module");
    assert!(ok.fuel_used > 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn effective_compile_limits_applies_series_floor_and_env_override() {
    use arena_worker::runner::effective_compile_limits;

    let def = WorkerLimits::default();
    assert_eq!(def.compile_timeout_secs, 60);
    assert_eq!(arena_core::DEFAULT_SERIES_COMPILE_TIMEOUT_SECS, 90);

    assert_eq!(effective_compile_limits(&def, false, None).compile_timeout_secs, 60);
    assert_eq!(effective_compile_limits(&def, true, None).compile_timeout_secs, 90);
    assert_eq!(effective_compile_limits(&def, true, Some(0)).compile_timeout_secs, 1);
    assert_eq!(effective_compile_limits(&def, false, Some(45)).compile_timeout_secs, 45);
    assert_eq!(effective_compile_limits(&def, true, Some(999)).compile_timeout_secs, 600);

    let higher = WorkerLimits {
        compile_timeout_secs: 120,
        ..def
    };
    assert_eq!(effective_compile_limits(&higher, true, None).compile_timeout_secs, 120);
}

#[test]
fn worker_runtime_mem_cache_and_execute_human_turn_seats() {
    use arena_core::{HumanTurnJobPayload, HumanTurnSeatRequest};
    use arena_worker::cache::CwasmCache;
    use arena_worker::runner::{execute_human_turn_seats, WorkerRuntime};
    use arena_worker::sandbox::{compile_in_subprocess_with_exe, engine_fingerprint};
    use std::collections::HashMap;

    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_arena_worker"));
    let dir = std::env::temp_dir().join(format!("arena_rt_human_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let limits = WorkerLimits::default();
    let fp = engine_fingerprint(&limits);
    let cache = CwasmCache::new(dir.join("cache"), 16 * 1024 * 1024);
    let mut rt = WorkerRuntime::new(&limits, cache).expect("init WorkerRuntime");

    // Compile valid synthetic bot + faulting synthetic bot locally.
    let ok_wasm = wat::parse_str(wat_write_const(r#"{"orders":{},"bot_state":"turn1"}"#)).unwrap();
    let ok_sha = arena_core::crypto::sha256_hex(&ok_wasm);
    let ok_wasm_p = dir.join("ok.wasm");
    let ok_cwasm_p = dir.join("ok.cwasm");
    std::fs::write(&ok_wasm_p, &ok_wasm).unwrap();
    compile_in_subprocess_with_exe(exe, &ok_wasm_p, &ok_cwasm_p, &limits, &AtomicBool::new(false))
        .expect("compile ok bot");
    let ok_mod = rt.sandbox.load_compiled_module(&ok_cwasm_p).expect("load ok");
    rt.mem_insert(&ok_sha, &fp, ok_mod.clone());
    assert_eq!(rt.mem_len(), 1);
    assert!(rt.mem_get(&ok_sha, &fp).is_some());

    let bad_wasm = wat::parse_str(r#"(module (memory (export "memory") 1) (func (export "_start") unreachable))"#).unwrap();
    let bad_wasm_p = dir.join("bad.wasm");
    let bad_cwasm_p = dir.join("bad.cwasm");
    std::fs::write(&bad_wasm_p, &bad_wasm).unwrap();
    compile_in_subprocess_with_exe(exe, &bad_wasm_p, &bad_cwasm_p, &limits, &AtomicBool::new(false))
        .expect("compile bad bot");
    let bad_mod = rt.sandbox.load_compiled_module(&bad_cwasm_p).expect("load bad");

    let mut mods = HashMap::new();
    mods.insert(10i64, ok_mod);
    mods.insert(11i64, bad_mod);

    let payload = HumanTurnJobPayload {
        game_id: 99,
        turn_id: 2400,
        year: 2400,
        seats: vec![
            HumanTurnSeatRequest {
                empire_id: 2,
                bot_id: 10,
                bot_name: "SynthOk".to_string(),
                wasm_sha256: ok_sha,
                turn_request: sample_request(),
            },
            HumanTurnSeatRequest {
                empire_id: 3,
                bot_id: 11,
                bot_name: "SynthFault".to_string(),
                wasm_sha256: arena_core::crypto::sha256_hex(&bad_wasm),
                turn_request: sample_request(),
            },
        ],
    };

    let res = execute_human_turn_seats(&rt.sandbox, &payload, &limits, b"sec", &mods, &AtomicBool::new(false))
        .expect("execute_human_turn_seats succeeds even when one bot faults");
    assert_eq!(res.results.len(), 2);
    assert!(res.results[0].fault_code.is_none());
    assert_eq!(res.results[0].bot_state.as_deref(), Some("turn1"));
    assert_eq!(res.results[1].fault_code, Some(BotFaultCode::TrapWasmFault));
    assert!(res.results[1].bot_state.is_none());

    // Bounded in-memory LRU eviction keeps <= 16 modules.
    for i in 0..20usize {
        let m = rt.sandbox.load_compiled_module(&ok_cwasm_p).unwrap();
        rt.mem_insert(&format!("{:064x}", i + 1), &fp, m);
    }
    assert_eq!(rt.mem_len(), 16);

    let _ = std::fs::remove_dir_all(&dir);
}
