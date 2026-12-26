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
