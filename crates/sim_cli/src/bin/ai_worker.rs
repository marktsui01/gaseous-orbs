use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::Deserialize;
use sim_ai::ai::{plan_turn_with_profile, profile_for, AiArchetype, AiTuningOverrides};
use sim_core::state::{EmpireId, PlayerView};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Write};

#[derive(Deserialize)]
struct WorkerRequest {
    init_seed: Option<u64>,
    view: PlayerView,
}

fn parse_str_flag<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn load_ai_overrides(raw: &str) -> AiTuningOverrides {
    let trimmed = raw.trim();
    let json_text = if trimmed.starts_with('{') {
        trimmed.to_string()
    } else {
        let path = trimmed.strip_prefix('@').unwrap_or(trimmed);
        std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("Failed to read --ai-params file '{}': {}", path, e))
    };
    serde_json::from_str::<AiTuningOverrides>(&json_text)
        .unwrap_or_else(|e| panic!("Invalid --ai-params JSON: {}", e))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arch = AiArchetype::parse(parse_str_flag(&args, "--archetype").unwrap_or("expert"))
        .unwrap_or_else(|e| panic!("{}", e));
    let overrides = parse_str_flag(&args, "--ai-params").map(load_ai_overrides);

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut rngs: BTreeMap<EmpireId, ChaCha8Rng> = BTreeMap::new();
    let mut line = String::new();

    loop {
        line.clear();
        let bytes = reader.read_line(&mut line).expect("read worker stdin");
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: WorkerRequest =
            serde_json::from_str(trimmed).expect("deserialize WorkerRequest JSON");
        if let Some(seed) = req.init_seed {
            rngs.insert(req.view.empire.id, ChaCha8Rng::seed_from_u64(seed));
        }
        let rng = rngs
            .entry(req.view.empire.id)
            .or_insert_with(|| ChaCha8Rng::seed_from_u64(0));
        let mut prof = profile_for(arch, req.view.empire.race.prt);
        if let Some(ov) = overrides {
            prof.apply_overrides(ov);
        }
        let orders = plan_turn_with_profile(&req.view, &prof, rng);
        serde_json::to_writer(&mut writer, &orders).expect("serialize EmpireOrders JSON");
        writer.write_all(b"\n").expect("write newline");
        writer.flush().expect("flush worker stdout");
    }
}
