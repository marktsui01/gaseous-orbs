use crate::play::PlaySession;
use crate::worker::ExternalAiWorker;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use sim_ai::ai::{plan_turn_with_profile, profile_for, AiArchetype, AiTuningOverrides};
use sim_core::state::{
    BuildQueueItem, EmpireId, EmpireOrders, Fleet, Planet, QueueItemKind, ShipDesign,
    UniverseState, Waypoint,
};
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, BTreeSet};

fn parse_str_flag<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn parse_u64_flag(args: &[String], key: &str) -> Option<u64> {
    parse_str_flag(args, key).and_then(|s| s.parse::<u64>().ok())
}

fn parse_u32_flag(args: &[String], key: &str) -> Option<u32> {
    parse_str_flag(args, key).and_then(|s| s.parse::<u32>().ok())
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

fn load_universe(path: &str) -> UniverseState {
    let raw = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("Failed to read fork file '{}': {}", path, e);
        std::process::exit(2);
    });
    if let Ok(u) = serde_json::from_str::<UniverseState>(&raw) {
        return u;
    }
    serde_json::from_str::<PlaySession>(&raw)
        .map(|s| s.universe)
        .unwrap_or_else(|e| {
            eprintln!(
                "File '{}' is neither UniverseState nor PlaySession JSON: {}",
                path, e
            );
            std::process::exit(2);
        })
}

fn fmt_queue(q: &[BuildQueueItem], designs: &[ShipDesign]) -> String {
    if q.is_empty() {
        return "[]".to_string();
    }
    let parts: Vec<String> = q
        .iter()
        .take(3)
        .map(|it| match it.kind {
            QueueItemKind::Ship(id) | QueueItemKind::Starbase(id) => {
                let dname = designs
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.as_str())
                    .unwrap_or("?");
                format!("{:?}({})x{}", it.kind, dname, it.count)
            }
            k => format!("{:?}x{}", k, it.count),
        })
        .collect();
    format!("[{}]", parts.join(", "))
}

fn fmt_wps(wps: &[Waypoint]) -> String {
    if wps.is_empty() {
        return "[]".to_string();
    }
    let w0 = &wps[0];
    format!(
        "len={} w0=({:.0},{:.0},pid={:?},w{}, {:?})",
        wps.len(),
        w0.x,
        w0.y,
        w0.planet_id,
        w0.warp,
        w0.task
    )
}

/// Runs deterministic `EmpireOrders` diffing between a champion and candidate AI on a saved fork.
pub fn run_trace_diff(args: &[String]) {
    let Some(fork_path) = parse_str_flag(args, "--fork") else {
        eprintln!(
            "Usage: sim_cli trace-diff --fork <path.fork.json> [--empire ID] [--seed S] [--champ ARCH] [--champ-bin BIN] [--cand ARCH] [--cand-bin BIN] [--ai-params JSON]"
        );
        std::process::exit(2);
    };
    let emp_filter = parse_u32_flag(args, "--empire");
    let base_seed = parse_u64_flag(args, "--seed").unwrap_or(42);
    let champ = AiArchetype::parse(parse_str_flag(args, "--champ").unwrap_or("expert"))
        .unwrap_or_else(|e| panic!("{}", e));
    let cand = AiArchetype::parse(parse_str_flag(args, "--cand").unwrap_or("expert"))
        .unwrap_or_else(|e| panic!("{}", e));
    let champ_bin = parse_str_flag(args, "--champ-bin");
    let cand_bin = parse_str_flag(args, "--cand-bin");
    let ai_params_raw = parse_str_flag(args, "--ai-params");
    let cand_overrides = ai_params_raw.map(load_ai_overrides);

    let u = load_universe(fork_path);
    let mut champ_worker = champ_bin.map(|p| ExternalAiWorker::spawn(p, champ.label(), None));
    let mut cand_worker = cand_bin.map(|p| ExternalAiWorker::spawn(p, cand.label(), ai_params_raw));

    let alive_emps: BTreeSet<EmpireId> = u.planets.iter().filter_map(|p| p.owner).collect();
    let planet_map: BTreeMap<u32, &Planet> = u.planets.iter().map(|p| (p.id, p)).collect();

    println!(
        "=== TRACE-DIFF | {} (yr {}) | champ={}{} vs cand={}{} ===",
        fork_path,
        u.year,
        champ.label(),
        champ_bin.map(|b| format!("({})", b)).unwrap_or_default(),
        cand.label(),
        cand_bin.map(|b| format!("({})", b)).unwrap_or_default(),
    );

    for &eid in u.empires.keys() {
        if let Some(target) = emp_filter {
            if eid != target {
                continue;
            }
        } else if !alive_emps.contains(&eid) {
            continue;
        }
        let Some(view) = build_player_view(&u, eid) else {
            continue;
        };
        let prt = view.empire.race.prt;
        let emp_seed = base_seed ^ ((eid as u64) << 12);

        let champ_orders: EmpireOrders = if let Some(ref mut w) = champ_worker {
            w.plan_turn(Some(emp_seed), &view)
        } else {
            let prof = profile_for(champ, prt);
            let mut rng = ChaCha8Rng::seed_from_u64(emp_seed);
            plan_turn_with_profile(&view, &prof, &mut rng)
        };
        let cand_orders: EmpireOrders = if let Some(ref mut w) = cand_worker {
            w.plan_turn(Some(emp_seed), &view)
        } else {
            let mut prof = profile_for(cand, prt);
            if let Some(ov) = cand_overrides {
                prof.apply_overrides(ov);
            }
            let mut rng = ChaCha8Rng::seed_from_u64(emp_seed);
            plan_turn_with_profile(&view, &prof, &mut rng)
        };

        if champ_orders == cand_orders {
            println!("  Empire {} ({:?}): IDENTICAL", eid, prt);
            continue;
        }

        println!("  Empire {} ({:?}): DIFF", eid, prt);
        if champ_orders.research_field != cand_orders.research_field
            || champ_orders.research_pct != cand_orders.research_pct
        {
            println!(
                "    research: ({:?}, {:?}%) -> ({:?}, {:?}%)",
                champ_orders.research_field,
                champ_orders.research_pct,
                cand_orders.research_field,
                cand_orders.research_pct
            );
        }
        if champ_orders.new_designs != cand_orders.new_designs {
            let old_names: Vec<String> = champ_orders
                .new_designs
                .iter()
                .map(|d| format!("{:?}:{}", d.hull, d.name))
                .collect();
            let new_names: Vec<String> = cand_orders
                .new_designs
                .iter()
                .map(|d| format!("{:?}:{}", d.hull, d.name))
                .collect();
            println!("    new_designs: {:?} -> {:?}", old_names, new_names);
        }
        if champ_orders.delete_designs != cand_orders.delete_designs {
            println!(
                "    delete_designs: {:?} -> {:?}",
                champ_orders.delete_designs, cand_orders.delete_designs
            );
        }

        let mut all_q_pids: BTreeSet<u32> = champ_orders.planet_queues.keys().copied().collect();
        all_q_pids.extend(cand_orders.planet_queues.keys().copied());
        let mut q_diffs = Vec::new();
        for pid in all_q_pids {
            let old_q = champ_orders.planet_queues.get(&pid);
            let new_q = cand_orders.planet_queues.get(&pid);
            if old_q != new_q {
                let pname = planet_map.get(&pid).map(|p| p.name.as_str()).unwrap_or("?");
                let old_s = old_q
                    .map(|q| fmt_queue(q, &view.empire.designs))
                    .unwrap_or_else(|| "unchanged".into());
                let new_s = new_q
                    .map(|q| fmt_queue(q, &view.empire.designs))
                    .unwrap_or_else(|| "unchanged".into());
                q_diffs.push(format!("p{}({}): {} -> {}", pid, pname, old_s, new_s));
            }
        }
        if !q_diffs.is_empty() {
            println!("    planet_queues ({} diffs):", q_diffs.len());
            for line in q_diffs.iter().take(15) {
                println!("      {}", line);
            }
        }

        if champ_orders.planet_packet_orders != cand_orders.planet_packet_orders {
            let mut pids: BTreeSet<u32> =
                champ_orders.planet_packet_orders.keys().copied().collect();
            pids.extend(cand_orders.planet_packet_orders.keys().copied());
            let changed: Vec<String> = pids
                .into_iter()
                .filter(|pid| {
                    champ_orders.planet_packet_orders.get(pid)
                        != cand_orders.planet_packet_orders.get(pid)
                })
                .take(10)
                .map(|pid| {
                    format!(
                        "p{}: {:?} -> {:?}",
                        pid,
                        champ_orders.planet_packet_orders.get(&pid),
                        cand_orders.planet_packet_orders.get(&pid)
                    )
                })
                .collect();
            println!("    packet_orders: {:?}", changed);
        }

        if champ_orders.planet_routes != cand_orders.planet_routes {
            println!(
                "    planet_routes: {} vs {} entries",
                champ_orders.planet_routes.len(),
                cand_orders.planet_routes.len()
            );
        }

        let mut all_fids: BTreeSet<u32> = champ_orders.fleet_waypoints.keys().copied().collect();
        all_fids.extend(cand_orders.fleet_waypoints.keys().copied());
        let fleet_map: BTreeMap<u32, &Fleet> =
            view.owned_fleets.iter().map(|f| (f.id, f)).collect();
        let mut wp_diffs = Vec::new();
        for fid in all_fids {
            let old_w = champ_orders.fleet_waypoints.get(&fid);
            let new_w = cand_orders.fleet_waypoints.get(&fid);
            if old_w != new_w {
                let fdesc = fleet_map
                    .get(&fid)
                    .map(|f| format!("{}@({:.0},{:.0})", f.name, f.x, f.y))
                    .unwrap_or_else(|| format!("f{}", fid));
                let old_s = old_w
                    .map(|w| fmt_wps(w))
                    .unwrap_or_else(|| "unchanged".into());
                let new_s = new_w
                    .map(|w| fmt_wps(w))
                    .unwrap_or_else(|| "unchanged".into());
                wp_diffs.push(format!("f{}[{}]: {} -> {}", fid, fdesc, old_s, new_s));
            }
        }
        if !wp_diffs.is_empty() {
            println!("    fleet_waypoints ({} diffs):", wp_diffs.len());
            for line in wp_diffs.iter().take(15) {
                println!("      {}", line);
            }
        }

        if champ_orders.fleet_ops != cand_orders.fleet_ops {
            println!(
                "    fleet_ops: {} vs {}",
                champ_orders.fleet_ops.len(),
                cand_orders.fleet_ops.len()
            );
        }
        if champ_orders.detonate_minefields != cand_orders.detonate_minefields {
            println!(
                "    detonate_minefields: {:?} -> {:?}",
                champ_orders.detonate_minefields, cand_orders.detonate_minefields
            );
        }
    }
}
