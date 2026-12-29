//! Plays frozen house AIs from `bots/legacy` in the arena's own sandbox.

use arena_core::{sha256_hex, BotTurnRequest, WorkerLimits, ARENA_PROTOCOL_VERSION};
use arena_worker::sandbox::{
    execute_turn, validate_module_contract, validate_raw_wasm_limits, SandboxEngine, TurnExecError,
};
use bot_kit::Turn;
use serde::Deserialize;
use sim_core::state::EmpireOrders;
use std::path::Path;
use wasmtime::Module;

pub struct Frozen {
    sandbox: SandboxEngine,
    module: Module,
    limits: WorkerLimits,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    sha256: String,
}

impl Frozen {
    /// Loads a listed AI. The hash check means only files we froze ourselves are ever run.
    pub fn load(id: &str) -> Result<Self, String> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../legacy");
        let list = std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| e.to_string())?;
        let list: Vec<Entry> = serde_json::from_str(&list).map_err(|e| e.to_string())?;
        let entry = list
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| format!("no legacy AI called '{id}'"))?;
        let bytes = std::fs::read(dir.join(format!("{id}.wasm")))
            .map_err(|_| format!("{id}.wasm is not here: run ./legacy.sh get {id}"))?;
        if sha256_hex(&bytes) != entry.sha256 {
            return Err(format!("{id}.wasm does not match its hash in the manifest"));
        }
        // Fuel limits a turn the same way everywhere. Wall time would depend on how busy we are.
        let limits = WorkerLimits {
            wall_ms_per_turn: 60_000,
            ..WorkerLimits::default()
        };
        validate_raw_wasm_limits(&bytes).map_err(|e| format!("{e:?}"))?;
        let sandbox = SandboxEngine::new_shared(&limits)?;
        let module = Module::new(&sandbox.engine, &bytes).map_err(|e| e.to_string())?;
        validate_module_contract(&module).map_err(|e| format!("{e:?}"))?;
        Ok(Self {
            sandbox,
            module,
            limits,
        })
    }

    pub fn plan(
        &self,
        turn: &Turn,
        state: Option<&str>,
    ) -> Result<(EmpireOrders, Option<String>), String> {
        let req = BotTurnRequest {
            protocol_version: ARENA_PROTOCOL_VERSION,
            match_id: "lab".to_string(),
            game_index: 0,
            total_games: 1,
            turn_index: turn.turn_index,
            year: turn.view.year,
            time_budget_ms: self.limits.wall_ms_per_turn,
            fuel_budget: Some(self.limits.fuel_per_turn),
            bot_state: state.map(str::to_string),
            view: turn.view.clone(),
        };
        let seat = turn.view.empire.id;
        match execute_turn(
            &self.sandbox,
            &self.module,
            &req,
            b"lab",
            seat,
            &self.limits,
            false,
        ) {
            Ok(ok) => Ok((ok.orders, ok.bot_state)),
            Err(TurnExecError::Fault { code, .. }) => Err(format!("{code:?}")),
            Err(TurnExecError::Cancelled) => Err("cancelled".to_string()),
        }
    }
}
