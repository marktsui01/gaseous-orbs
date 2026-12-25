use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;

mod arena;
mod arena_bridge;
mod battle_lab;
mod matrix;
mod play;
mod telemetry;
mod trace_diff;
mod worker;
use sim_ai::ai::plan_turn;
use sim_core::combat::{resolve_battle, BattleParticipant};
use sim_core::galaxy::generate_galaxy;
use sim_core::scenarios::{all_scenario_metas, build_scenario};
use sim_core::state::{
    BattleEvent, BattlePlan, BattleTactic, ComponentId, EmpireOrders, HullId, ShipDesign,
    SlotAssignment, TargetPriority, TechLevels,
};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::BTreeMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("battle") => run_showcase_battle(),
        Some("sweep") => {
            let turns = parse_flag(&args, "--turns").unwrap_or(20) as usize;
            let seed = parse_flag(&args, "--seed").unwrap_or(42);
            let num_planets = parse_flag(&args, "--planets").unwrap_or(28) as usize;
            let num_empires = parse_flag(&args, "--empires").unwrap_or(2) as usize;
            let until_victory = has_flag(&args, "--until-victory");
            let report_every = parse_flag(&args, "--report-every").unwrap_or(0) as usize;
            run_ai_sweep(
                turns,
                seed,
                num_planets,
                num_empires,
                until_victory,
                report_every,
            );
        }
        Some("scenarios") => {
            let sub = args.get(2).map(String::as_str).unwrap_or("list");
            match sub {
                "list" => run_scenarios_list(),
                "write" => {
                    let dir = parse_str_flag(&args, "--dir").unwrap_or("scenarios");
                    run_scenarios_write(dir);
                }
                "sweep" => {
                    let turns = parse_flag(&args, "--turns").unwrap_or(20) as usize;
                    run_scenarios_sweep(turns);
                }
                _ => {
                    println!(
                        "Usage: sim_cli scenarios [list | write --dir scenarios | sweep --turns N]"
                    );
                }
            }
        }
        Some("arena") => arena::run_arena(&args[2..]),
        Some("arena-local") => arena_bridge::run_arena_local(&args[2..]),
        Some("arena-bridge") => arena_bridge::run_arena_bridge(&args[2..]),
        Some("play") => play::run_play(&args[2..]),
        Some("battle-lab") => battle_lab::run_battle_lab(&args[2..]),
        Some("matrix") => matrix::run_matrix(&args[2..]),
        Some("trace-diff") => trace_diff::run_trace_diff(&args[2..]),
        _ => {
            println!("Gaseous Orbs! CLI");
            println!("  battle                         Run a 10x10 Destroyer vs. Cruiser showcase battle");
            println!("  sweep [--turns N] [--seed S] [--planets P] [--empires E] [--until-victory] [--report-every K]");
            println!("  scenarios [list | write [--dir scenarios] | sweep [--turns N]]");
            println!("  arena --suite <micro-duel|classic-4way|all-prt-royale|sparring-gauntlet|huge-stress> [--seeds N] [--turns N] [--ab champ cand] [--jsonl path]");
            println!("  arena-local --cmd \"<bot>\" --prt <prt> [--tier silver] [--max-turns 500] [--pairs N] [--seed S]");
            println!("  arena-bridge --url <host> --token <stars_...> (--bot-id <id> | --series-id <id>) --cmd \"<bot>\" [--tier silver] [--max-turns 500] [--pairs N]");
            println!("  play <new|fork|status|audit-gov|cmd|step> --session <path> ...");
            println!(
                "  battle-lab <inspect|resim> --session <path> [--index K] [--tactic brawl|kite]"
            );
            println!("  matrix --mode <prt-duels|prt-round-robin|mirror-duels|size-density> [--champ legacy] [--cand hard] [--champ-bin BIN] [--cand-bin BIN] [--seeds N] [--turns N]");
            println!("  trace-diff --fork <path.fork.json> [--empire ID] [--seed S] [--champ ARCH] [--champ-bin BIN] [--cand ARCH] [--cand-bin BIN]");
        }
    }
}

fn parse_flag(args: &[String], key: &str) -> Option<u64> {
    args.windows(2)
        .find(|w| w[0] == key)
        .and_then(|w| w[1].parse::<u64>().ok())
}

fn parse_str_flag<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn has_flag(args: &[String], key: &str) -> bool {
    args.iter().any(|a| a == key)
}

fn run_showcase_battle() {
    let tech = TechLevels::new(6, 7, 6, 8, 5, 2);
    let brawler = ShipDesign {
        id: 1,
        name: "Valkyrie Destroyer".into(),
        hull: HullId::Destroyer,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::DaddyLongLegs7,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::PhaserBazooka,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::XRayLaser,
                count: 1,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::CowHideShield,
                count: 1,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::Jammer10,
                count: 1,
            },
        ],
    };
    let kiter = ShipDesign {
        id: 2,
        name: "Longbow Cruiser".into(),
        hull: HullId::Cruiser,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::DaddyLongLegs7,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::WolverineShield,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::BattleComputer,
                count: 1,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::BetaTorpedo,
                count: 2,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::BetaTorpedo,
                count: 2,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::WolverineShield,
                count: 2,
            },
        ],
    };

    let participants = vec![
        BattleParticipant {
            fleet_id: Some(1),
            planet_id: None,
            empire_id: 1,
            tech,
            battle_plan: BattlePlan {
                primary: TargetPriority::ArmedShips,
                secondary: TargetPriority::Any,
                tactic: BattleTactic::MaximizeDamage,
                disengage_round: 4,
                allow_mine_sweep: true,
            },
            ships: vec![(brawler, 5)],
            armor_damage: BTreeMap::new(),
        },
        BattleParticipant {
            fleet_id: Some(2),
            planet_id: None,
            empire_id: 2,
            tech,
            battle_plan: BattlePlan {
                primary: TargetPriority::ArmedShips,
                secondary: TargetPriority::Any,
                tactic: BattleTactic::Kite,
                disengage_round: 4,
                allow_mine_sweep: true,
            },
            ships: vec![(kiter, 2)],
            armor_damage: BTreeMap::new(),
        },
    ];

    let mut rng = ChaCha8Rng::seed_from_u64(42);
    let (replay, _survivors) = resolve_battle(
        2410,
        200.0,
        200.0,
        Some("Sol".into()),
        &participants,
        &mut rng,
    );

    println!("=== Showcase VCR Replay: Year {} ===", replay.year);
    for st in &replay.initial_stacks {
        println!(
            "  Stack #{}: Emp {} | {}x {} at ({},{}) [Shd:{} Arm:{} Spd:{:.2}]",
            st.stack_id,
            st.empire_id,
            st.count,
            st.design.name,
            st.start_x,
            st.start_y,
            st.max_shields,
            st.max_armor,
            st.battle_speed
        );
    }
    for ev in &replay.events {
        match ev {
            BattleEvent::RoundStart { round } => println!("-- Round {} --", round),
            BattleEvent::Move {
                stack_id,
                to_x,
                to_y,
            } => println!("  Move #{stack_id} -> ({to_x}, {to_y})"),
            BattleEvent::FireBeam {
                attacker,
                target,
                weapon_name,
                shield_dmg,
                armor_dmg,
                kills,
            } => println!(
                "  Beam #{attacker} -> #{target} [{weapon_name}]: shd -{shield_dmg}, arm -{armor_dmg}, kills {kills}"
            ),
            BattleEvent::FireTorpedo {
                attacker,
                target,
                weapon_name,
                shots,
                hits,
                shield_dmg,
                armor_dmg,
                kills,
            } => println!(
                "  Torp #{attacker} -> #{target} [{weapon_name}]: {hits}/{shots} hits, shd -{shield_dmg}, arm -{armor_dmg}, kills {kills}"
            ),
            BattleEvent::Disengage { stack_id } => println!("  Stack #{stack_id} disengaged!"),
            BattleEvent::BattleEnd {
                winner_empire,
                salvage,
            } => println!(
                "=== Winner: {:?} | Salvage: I={} B={} G={} ===",
                winner_empire, salvage.ironium, salvage.boranium, salvage.germanium
            ),
        }
    }
}

fn run_ai_sweep(
    turns: usize,
    seed: u64,
    num_planets: usize,
    num_empires: usize,
    until_victory: bool,
    report_every: usize,
) {
    let mut universe = generate_galaxy(seed, num_planets, num_empires);
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0x9E37_79B9);
    let mut battles = 0usize;
    let mut turns_played = 0usize;
    let mut winner: Option<(u32, String)> = None;

    for t in 1..=turns {
        let mut orders = BTreeMap::new();
        for &eid in universe.empires.keys() {
            if let Some(view) = build_player_view(&universe, eid) {
                orders.insert(eid, plan_turn(&view, &mut rng));
            }
        }
        let replays = resolve_turn(&mut universe, &orders);
        battles += replays.len();
        turns_played = t;

        let alive: Vec<(u32, String)> = universe
            .empires
            .values()
            .filter(|emp| universe.planets.iter().any(|p| p.owner == Some(emp.id)))
            .map(|emp| (emp.id, emp.name.clone()))
            .collect();

        if report_every > 0 && t % report_every == 0 {
            let summary: Vec<String> = universe
                .empires
                .values()
                .map(|emp| {
                    let pl = universe
                        .planets
                        .iter()
                        .filter(|p| p.owner == Some(emp.id))
                        .count();
                    let sh: u32 = universe
                        .fleets
                        .values()
                        .filter(|f| f.owner == emp.id)
                        .map(|f| f.total_ships())
                        .sum();
                    format!("E{}:{}p/{}s", emp.id, pl, sh)
                })
                .collect();
            println!(
                "  [Yr {} | t={t}] {} | battles={battles} mines={} pkts={}",
                universe.year,
                summary.join(" "),
                universe.minefields.len(),
                universe.packets.len()
            );
        }

        if until_victory && alive.len() <= 1 {
            winner = alive.into_iter().next();
            break;
        }
    }

    let status_txt = if until_victory {
        match &winner {
            Some((wid, wname)) => format!("WINNER: Emp {wid} ({wname})"),
            None => "TURN LIMIT REACHED".to_string(),
        }
    } else {
        "FIXED HORIZON".to_string()
    };

    println!(
        "=== Headless AI Sweep Complete: Year {} ({turns_played} turns, seed {seed}, {battles} battles, mines={}, pkts={}) [{}] ===",
        universe.year,
        universe.minefields.len(),
        universe.packets.len(),
        status_txt
    );
    for emp in universe.empires.values() {
        let planets = universe
            .planets
            .iter()
            .filter(|p| p.owner == Some(emp.id))
            .collect::<Vec<_>>();
        let pop: u32 = planets.iter().map(|p| p.population).sum();
        let fleets: u32 = universe
            .fleets
            .values()
            .filter(|f| f.owner == emp.id)
            .map(|f| f.total_ships())
            .sum();
        println!(
            "  Emp {} ({}): {} planets | pop {} | {} ships | Tech E{} W{} P{} C{} El{} B{}",
            emp.id,
            emp.name,
            planets.len(),
            pop,
            fleets,
            emp.tech.energy,
            emp.tech.weapons,
            emp.tech.propulsion,
            emp.tech.construction,
            emp.tech.electronics,
            emp.tech.biotechnology
        );
    }
}

fn run_scenarios_list() {
    println!("=== Milestone Playthrough Scenarios ===");
    for m in all_scenario_metas() {
        println!(
            "  {} [{} | Yr {}] - {}\n    {}",
            m.id, m.milestone, m.year, m.name, m.description
        );
    }
}

fn run_scenarios_write(dir: &str) {
    let dir_path = std::path::Path::new(dir);
    std::fs::create_dir_all(dir_path).expect("create scenarios dir");
    let mut readme = String::from(
        "# Gaseous Orbs! Milestone Playthrough Scenarios\n\n\
         Persisted `stars-reimagined-save-v1` saves covering each development milestone. \
         Launch any scenario directly in the Web UI (**Sectors & Saves** -> **Milestone Playthrough Scenarios**) \
         or import the JSON file manually.\n\n\
         | File | Milestone | Year | Summary |\n\
         | --- | --- | --- | --- |\n",
    );

    for m in all_scenario_metas() {
        let built = build_scenario(m.id).expect("scenario builds");
        let payload = serde_json::json!({
            "format": "stars-reimagined-save-v1",
            "name": built.meta.name,
            "human_empire_id": built.human_empire_id,
            "universe": built.universe,
            "staged_orders": built.staged_orders,
        });
        let out_file = dir_path.join(format!("{}.json", m.id));
        std::fs::write(&out_file, serde_json::to_string_pretty(&payload).unwrap())
            .expect("write scenario json");
        readme.push_str(&format!(
            "| `{}.json` | {} | {} | {} |\n",
            m.id, m.milestone, m.year, m.description
        ));
        println!(
            "Wrote {} ({}, Yr {})",
            out_file.display(),
            m.milestone,
            m.year
        );
    }
    let readme_path = dir_path.join("README.md");
    std::fs::write(&readme_path, readme).expect("write scenarios README");
    println!("Wrote {}", readme_path.display());
}

fn run_scenarios_sweep(default_turns: usize) {
    println!("=== Running Milestone Scenario Playthroughs ===");
    for m in all_scenario_metas() {
        let built = build_scenario(m.id).expect("scenario builds");
        let mut u = built.universe;
        let mut rng = ChaCha8Rng::seed_from_u64(u.seed ^ 0x51A7_5001);
        let is_endgame = m.id == "m3_endgame_victory";
        let max_turns = if is_endgame {
            default_turns.max(60)
        } else {
            default_turns
        };
        let mut battles = 0usize;
        let mut turns_played = 0usize;
        let mut outcome = String::new();

        for t in 1..=max_turns {
            let mut orders: BTreeMap<u32, EmpireOrders> = BTreeMap::new();
            for &eid in u.empires.keys() {
                if let Some(v) = build_player_view(&u, eid) {
                    orders.insert(eid, plan_turn(&v, &mut rng));
                }
            }
            battles += resolve_turn(&mut u, &orders).len();
            turns_played = t;

            let alive: Vec<u32> = u
                .empires
                .keys()
                .copied()
                .filter(|&eid| u.planets.iter().any(|p| p.owner == Some(eid)))
                .collect();
            if is_endgame && alive.len() <= 1 {
                outcome = match alive.first() {
                    Some(&wid) => format!("WINNER Emp {}", wid),
                    None => "MUTUAL DESTRUCTION".to_string(),
                };
                break;
            }
        }
        if outcome.is_empty() {
            outcome = format!("Yr {} ({} turns)", u.year, turns_played);
        }
        let e1_p = u.planets.iter().filter(|p| p.owner == Some(1)).count();
        let e2_p = u.planets.iter().filter(|p| p.owner == Some(2)).count();
        let e1_s: u32 = u
            .fleets
            .values()
            .filter(|f| f.owner == 1)
            .map(|f| f.total_ships())
            .sum();
        let e2_s: u32 = u
            .fleets
            .values()
            .filter(|f| f.owner == 2)
            .map(|f| f.total_ships())
            .sum();
        println!(
            "  {} [{}]: {} | E1:{}p/{}s E2:{}p/{}s | battles={} mines={} pkts={}",
            m.id,
            m.milestone,
            outcome,
            e1_p,
            e1_s,
            e2_p,
            e2_s,
            battles,
            u.minefields.len(),
            u.packets.len()
        );
    }
}
