use crate::arena::{assign_prt_to_empire, colony_gross_res, empire_score};
use crate::telemetry::{capture_blunder_snapshot, BlunderSnapshot};
use crate::worker::ExternalAiWorker;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::Serialize;
use sim_ai::ai::{plan_turn_with_profile, profile_for, AiArchetype, AiTuningOverrides};
use sim_core::galaxy::{generate_galaxy_full, planet_count_for, UniverseDensity, UniverseSize};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::race_preset;
use sim_core::state::{BattleEvent, EmpireId, Prt};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

static SUMMARY_LOCK: Mutex<()> = Mutex::new(());

fn append_summary_line(path: &std::path::Path, line: &str) {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let _guard = SUMMARY_LOCK.lock().unwrap();
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

fn parse_prt_list(raw: &str, flag_name: &str) -> Vec<Prt> {
    raw.split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|tok| {
            Prt::ALL
                .into_iter()
                .find(|p| format!("{:?}", p).eq_ignore_ascii_case(tok.trim()))
                .unwrap_or_else(|| panic!("Unknown {} PRT '{}'", flag_name, tok.trim()))
        })
        .collect()
}

struct WorkerPoolCfg<'a> {
    workers: usize,
    champ_bin: Option<&'a str>,
    champ_label: &'a str,
    cand_bin: Option<&'a str>,
    cand_label: &'a str,
    cand_params_raw: Option<&'a str>,
}

/// Runs `jobs` sequentially or across `workers` threads, keeping persistent external AI workers alive per thread.
fn execute_jobs_with_workers<J: Sync, F>(
    jobs: &[J],
    cfg: &WorkerPoolCfg<'_>,
    run_one: F,
) -> Vec<DuelSummary>
where
    F: Fn(&J, &mut Option<ExternalAiWorker>, &mut Option<ExternalAiWorker>) -> DuelSummary + Sync,
{
    if cfg.workers <= 1 || jobs.len() <= 1 {
        let mut cw = cfg
            .champ_bin
            .map(|p| ExternalAiWorker::spawn(p, cfg.champ_label, None));
        let mut kw = cfg
            .cand_bin
            .map(|p| ExternalAiWorker::spawn(p, cfg.cand_label, cfg.cand_params_raw));
        return jobs
            .iter()
            .map(|job| run_one(job, &mut cw, &mut kw))
            .collect();
    }

    let next_idx = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, DuelSummary)>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..cfg.workers.min(jobs.len()) {
            s.spawn(|| {
                let mut cw = cfg
                    .champ_bin
                    .map(|p| ExternalAiWorker::spawn(p, cfg.champ_label, None));
                let mut kw = cfg
                    .cand_bin
                    .map(|p| ExternalAiWorker::spawn(p, cfg.cand_label, cfg.cand_params_raw));
                loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= jobs.len() {
                        break;
                    }
                    let d = run_one(&jobs[idx], &mut cw, &mut kw);
                    out.lock().unwrap().push((idx, d));
                }
            });
        }
    });
    let mut collected = out.into_inner().unwrap();
    collected.sort_by_key(|(idx, _)| *idx);
    collected.into_iter().map(|(_, d)| d).collect()
}

fn parse_str_flag<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn parse_usize_flag(args: &[String], key: &str) -> Option<usize> {
    parse_str_flag(args, key).and_then(|s| s.parse::<usize>().ok())
}

fn parse_u64_flag(args: &[String], key: &str) -> Option<u64> {
    parse_str_flag(args, key).and_then(|s| s.parse::<u64>().ok())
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

struct DuelSummary {
    cand_won: bool,
    ended_by_elim: bool,
    ended_by_res_dom: bool,
    end_turn: usize,
    cand_yr30_res: u64,
    cand_end_col: usize,
    cand_tech: u32,
    cand_kills: u64,
    cand_losses: u64,
    cand_sb_losses: u64,
    cand_open_losses: u64,
    cand_peak_ship_slots: usize,
    champ_yr30_res: u64,
    champ_end_col: usize,
    champ_tech: u32,
    champ_peak_ship_slots: usize,
    cand_yr2480: Option<BlunderSnapshot>,
}

#[derive(Serialize)]
struct MatrixSummaryRecord<'a> {
    tag: &'a str,
    seed: u64,
    mirror: u8,
    cand_prt: String,
    champ_prt: String,
    cand_won: bool,
    ended_by_elim: bool,
    end_turn: usize,
    cand_yr30_res: u64,
    champ_yr30_res: u64,
    cand_end_col: usize,
    champ_end_col: usize,
    cand_tech: u32,
    champ_tech: u32,
    cand_kills: u64,
    cand_losses: u64,
    cand_sb_losses: u64,
    cand_open_losses: u64,
    champ_sb_losses: u64,
    champ_open_losses: u64,
    cand_peak_ship_slots: usize,
    champ_peak_ship_slots: usize,
    cand_yr2480: Option<&'a BlunderSnapshot>,
    cand_yr2550: Option<&'a BlunderSnapshot>,
    cand_final: &'a BlunderSnapshot,
    champ_yr2480: Option<&'a BlunderSnapshot>,
    champ_yr2550: Option<&'a BlunderSnapshot>,
    champ_final: &'a BlunderSnapshot,
}

struct ForkCaptureOpts<'a> {
    fork_years: &'a BTreeSet<u32>,
    fork_dir: Option<&'a str>,
    save_all: bool,
    summary_jsonl: Option<&'a str>,
    tag: &'a str,
}

#[derive(Clone, Copy)]
struct MatrixMatchCfg {
    size: UniverseSize,
    density: UniverseDensity,
    num_empires: usize,
    turns: usize,
    champ: AiArchetype,
    cand: AiArchetype,
    cand_prt: Prt,
    champ_prt: Prt,
    cand_overrides: Option<AiTuningOverrides>,
    early_res_victory: bool,
}

fn run_matrix_match(
    seed: u64,
    mirror: u8,
    cfg: &MatrixMatchCfg,
    fork_opts: &ForkCaptureOpts<'_>,
    champ_worker: &mut Option<ExternalAiWorker>,
    cand_worker: &mut Option<ExternalAiWorker>,
) -> DuelSummary {
    let MatrixMatchCfg {
        size,
        density,
        num_empires,
        turns,
        champ,
        cand,
        cand_prt,
        champ_prt,
        cand_overrides,
        early_res_victory,
    } = *cfg;
    let (w, h) = size.dimensions();
    let num_planets = planet_count_for(size, density);
    let mut u = generate_galaxy_full(
        seed,
        num_planets,
        num_empires,
        w,
        h,
        Some(race_preset(Prt::Joat)),
        PlanetNameTheme::SciFiSurvey,
    );

    let mut side_for_emp: BTreeMap<EmpireId, (AiArchetype, usize)> = BTreeMap::new();
    let mut rng_map: BTreeMap<EmpireId, ChaCha8Rng> = BTreeMap::new();
    for eid in 1..=(num_empires as EmpireId) {
        let is_cand = (eid % 2 == 1) ^ (mirror == 1);
        let (arch, side, prt) = if is_cand {
            (cand, 1usize, cand_prt)
        } else {
            (champ, 0usize, champ_prt)
        };
        assign_prt_to_empire(&mut u, eid, prt);
        side_for_emp.insert(eid, (arch, side));
        rng_map.insert(eid, ChaCha8Rng::seed_from_u64(seed ^ ((eid as u64) << 12)));
    }

    let mut pending_forks: Vec<(u32, String)> = Vec::new();
    let mut cand_yr30_res = 0u64;
    let mut champ_yr30_res = 0u64;
    let mut cand_kills = 0u64;
    let mut cand_losses = 0u64;
    let mut cand_sb_losses = 0u64;
    let mut cand_open_losses = 0u64;
    let mut champ_sb_losses = 0u64;
    let mut champ_open_losses = 0u64;
    let mut cand_peak_ship_slots = 0usize;
    let mut champ_peak_ship_slots = 0usize;
    let mut cand_yr2480: Option<BlunderSnapshot> = None;
    let mut cand_yr2550: Option<BlunderSnapshot> = None;
    let mut champ_yr2480: Option<BlunderSnapshot> = None;
    let mut champ_yr2550: Option<BlunderSnapshot> = None;
    let mut winner: Option<EmpireId> = None;
    let mut ended_by_elim = false;
    let mut ended_by_res_dom = false;
    let mut res_dom_streak: (Option<EmpireId>, usize) = (None, 0);
    let mut end_turn = turns;

    for t in 1..=turns {
        let mut all_orders = BTreeMap::new();
        for (&eid, &(arch, side)) in &side_for_emp {
            if let Some(view) = build_player_view(&u, eid) {
                let init_seed = (t == 1).then_some(seed ^ ((eid as u64) << 12));
                let orders = if side == 1 {
                    if let Some(w) = cand_worker.as_mut() {
                        w.plan_turn(init_seed, &view)
                    } else {
                        let mut prof = profile_for(arch, view.empire.race.prt);
                        if let Some(ov) = cand_overrides {
                            prof.apply_overrides(ov);
                        }
                        let rng = rng_map.get_mut(&eid).expect("rng");
                        plan_turn_with_profile(&view, &prof, rng)
                    }
                } else if let Some(w) = champ_worker.as_mut() {
                    w.plan_turn(init_seed, &view)
                } else {
                    let prof = profile_for(arch, view.empire.race.prt);
                    let rng = rng_map.get_mut(&eid).expect("rng");
                    plan_turn_with_profile(&view, &prof, rng)
                };
                all_orders.insert(eid, orders);
            }
        }

        let pre_ships: BTreeMap<EmpireId, u32> = side_for_emp
            .keys()
            .map(|&eid| {
                (
                    eid,
                    u.fleets
                        .values()
                        .filter(|f| f.owner == eid)
                        .map(|f| f.total_ships())
                        .sum(),
                )
            })
            .collect();

        let replays = resolve_turn(&mut u, &all_orders);

        if !replays.is_empty() {
            let mut turn_sb_lost: BTreeMap<EmpireId, u64> = BTreeMap::new();
            let mut turn_open_lost: BTreeMap<EmpireId, u64> = BTreeMap::new();
            for r in &replays {
                let has_sb = r
                    .initial_stacks
                    .iter()
                    .any(|s| sim_core::rules::hull_spec(s.design.hull).is_starbase);
                let stack_emp: BTreeMap<u32, EmpireId> = r
                    .initial_stacks
                    .iter()
                    .map(|s| (s.stack_id, s.empire_id))
                    .collect();
                for ev in &r.events {
                    let (target, kills) = match ev {
                        BattleEvent::FireBeam { target, kills, .. } => (*target, *kills),
                        BattleEvent::FireTorpedo { target, kills, .. } => (*target, *kills),
                        _ => continue,
                    };
                    if kills > 0 {
                        if let Some(&emp_id) = stack_emp.get(&target) {
                            if has_sb {
                                *turn_sb_lost.entry(emp_id).or_default() += kills as u64;
                            } else {
                                *turn_open_lost.entry(emp_id).or_default() += kills as u64;
                            }
                        }
                    }
                }
            }
            for (&eid, &(_, side)) in &side_for_emp {
                let post: u32 = u
                    .fleets
                    .values()
                    .filter(|f| f.owner == eid)
                    .map(|f| f.total_ships())
                    .sum();
                let lost = pre_ships
                    .get(&eid)
                    .copied()
                    .unwrap_or(0)
                    .saturating_sub(post) as u64;
                let sb_l = turn_sb_lost.get(&eid).copied().unwrap_or(0);
                let open_l = turn_open_lost.get(&eid).copied().unwrap_or(0);
                if side == 1 {
                    cand_losses += lost;
                    cand_sb_losses += sb_l;
                    cand_open_losses += open_l;
                } else {
                    cand_kills += lost;
                    champ_sb_losses += sb_l;
                    champ_open_losses += open_l;
                }
            }
        }

        if t == 30 {
            cand_yr30_res = side_for_emp
                .iter()
                .filter(|(_, (_, side))| *side == 1)
                .map(|(&eid, _)| colony_gross_res(&u, eid) as u64)
                .sum();
            champ_yr30_res = side_for_emp
                .iter()
                .filter(|(_, (_, side))| *side == 0)
                .map(|(&eid, _)| colony_gross_res(&u, eid) as u64)
                .sum();
        }

        for (&eid, &(_, side)) in &side_for_emp {
            if let Some(emp) = u.empires.get(&eid) {
                let sc = emp
                    .designs
                    .iter()
                    .filter(|d| !sim_core::rules::hull_spec(d.hull).is_starbase)
                    .count();
                if side == 1 {
                    cand_peak_ship_slots = cand_peak_ship_slots.max(sc);
                } else {
                    champ_peak_ship_slots = champ_peak_ship_slots.max(sc);
                }
            }
        }

        if u.year == 2480 || u.year == 2550 {
            let c_eid = side_for_emp
                .iter()
                .find(|(_, (_, side))| *side == 1)
                .map(|(&eid, _)| eid);
            let h_eid = side_for_emp
                .iter()
                .find(|(_, (_, side))| *side == 0)
                .map(|(&eid, _)| eid);
            if u.year == 2480 {
                cand_yr2480 = c_eid.map(|eid| capture_blunder_snapshot(&u, eid));
                champ_yr2480 = h_eid.map(|eid| capture_blunder_snapshot(&u, eid));
            } else {
                cand_yr2550 = c_eid.map(|eid| capture_blunder_snapshot(&u, eid));
                champ_yr2550 = h_eid.map(|eid| capture_blunder_snapshot(&u, eid));
            }
        }

        if fork_opts.fork_dir.is_some() && fork_opts.fork_years.contains(&u.year) {
            if let Ok(json) = serde_json::to_string(&u) {
                pending_forks.push((u.year, json));
            }
        }

        let alive: Vec<EmpireId> = u
            .planets
            .iter()
            .filter_map(|p| p.owner)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if alive.len() <= 1 {
            winner = alive.first().copied();
            ended_by_elim = true;
            end_turn = t;
            break;
        }
        if early_res_victory && num_empires == 2 {
            let mut r1 = 0u64;
            let mut r2 = 0u64;
            for p in &u.planets {
                if let Some(eid) = p.owner {
                    if let Some(emp) = u.empires.get(&eid) {
                        let gross = sim_core::rules::planet_gross_resources(p, emp) as u64;
                        if eid == 1 {
                            r1 = r1.saturating_add(gross);
                        } else if eid == 2 {
                            r2 = r2.saturating_add(gross);
                        }
                    }
                }
            }
            let turn_leader = if r1 > 0 && r1 >= r2.saturating_mul(arena_core::EARLY_VICTORY_RES_RATIO) {
                Some(1)
            } else if r2 > 0 && r2 >= r1.saturating_mul(arena_core::EARLY_VICTORY_RES_RATIO) {
                Some(2)
            } else {
                None
            };
            match (turn_leader, res_dom_streak.0) {
                (Some(l), Some(prev)) if l == prev => res_dom_streak.1 += 1,
                (Some(l), _) => res_dom_streak = (Some(l), 1),
                (None, _) => res_dom_streak = (None, 0),
            }
            if res_dom_streak.1 >= arena_core::EARLY_VICTORY_CONSECUTIVE_TURNS {
                winner = res_dom_streak.0;
                ended_by_res_dom = true;
                end_turn = t;
                break;
            }
        }
    }

    if winner.is_none() {
        winner = side_for_emp
            .keys()
            .copied()
            .max_by_key(|&eid| empire_score(&u, eid));
    }
    let cand_won = winner.is_some_and(|w| side_for_emp.get(&w).is_some_and(|(_, s)| *s == 1));

    let cand_emps: Vec<EmpireId> = side_for_emp
        .iter()
        .filter(|(_, (_, side))| *side == 1)
        .map(|(&eid, _)| eid)
        .collect();
    let champ_emps: Vec<EmpireId> = side_for_emp
        .iter()
        .filter(|(_, (_, side))| *side == 0)
        .map(|(&eid, _)| eid)
        .collect();
    let cand_end_col = u
        .planets
        .iter()
        .filter(|p| p.owner.is_some_and(|o| cand_emps.contains(&o)))
        .count();
    let champ_end_col = u
        .planets
        .iter()
        .filter(|p| p.owner.is_some_and(|o| champ_emps.contains(&o)))
        .count();
    let cand_tech = cand_emps
        .iter()
        .filter_map(|eid| u.empires.get(eid).map(|e| e.tech.total()))
        .sum::<u32>()
        / cand_emps.len().max(1) as u32;
    let champ_tech = champ_emps
        .iter()
        .filter_map(|eid| u.empires.get(eid).map(|e| e.tech.total()))
        .sum::<u32>()
        / champ_emps.len().max(1) as u32;

    let cand_final = cand_emps
        .first()
        .map(|&eid| capture_blunder_snapshot(&u, eid))
        .unwrap_or_default();
    let champ_final = champ_emps
        .first()
        .map(|&eid| capture_blunder_snapshot(&u, eid))
        .unwrap_or_default();

    if let Some(dir) = fork_opts.fork_dir {
        if fork_opts.save_all || !cand_won {
            let _ = std::fs::create_dir_all(dir);
            for (yr, json) in pending_forks {
                let p = std::path::Path::new(dir).join(format!(
                    "{}_s{}_m{}_yr{}.fork.json",
                    fork_opts.tag, seed, mirror, yr
                ));
                let _ = std::fs::write(p, json);
            }
            if fork_opts.save_all {
                if let Ok(json) = serde_json::to_string(&u) {
                    let p = std::path::Path::new(dir).join(format!(
                        "{}_s{}_m{}_yr{}_final.fork.json",
                        fork_opts.tag, seed, mirror, u.year
                    ));
                    let _ = std::fs::write(p, json);
                }
            }
        }
    }

    let write_fork_summary = fork_opts.fork_dir.is_some() && fork_opts.save_all;
    if write_fork_summary || fork_opts.summary_jsonl.is_some() {
        let rec = MatrixSummaryRecord {
            tag: fork_opts.tag,
            seed,
            mirror,
            cand_prt: format!("{:?}", cand_prt),
            champ_prt: format!("{:?}", champ_prt),
            cand_won,
            ended_by_elim,
            end_turn,
            cand_yr30_res,
            champ_yr30_res,
            cand_end_col,
            champ_end_col,
            cand_tech,
            champ_tech,
            cand_kills,
            cand_losses,
            cand_sb_losses,
            cand_open_losses,
            champ_sb_losses,
            champ_open_losses,
            cand_peak_ship_slots,
            champ_peak_ship_slots,
            cand_yr2480: cand_yr2480.as_ref(),
            cand_yr2550: cand_yr2550.as_ref(),
            cand_final: &cand_final,
            champ_yr2480: champ_yr2480.as_ref(),
            champ_yr2550: champ_yr2550.as_ref(),
            champ_final: &champ_final,
        };
        if let Ok(mut line) = serde_json::to_string(&rec) {
            line.push('\n');
            if write_fork_summary {
                if let Some(dir) = fork_opts.fork_dir {
                    append_summary_line(&std::path::Path::new(dir).join("summary.jsonl"), &line);
                }
            }
            if let Some(path) = fork_opts.summary_jsonl {
                append_summary_line(std::path::Path::new(path), &line);
            }
        }
    }

    DuelSummary {
        cand_won,
        ended_by_elim,
        ended_by_res_dom,
        end_turn,
        cand_yr30_res,
        cand_end_col,
        cand_tech,
        cand_kills,
        cand_losses,
        cand_sb_losses,
        cand_open_losses,
        cand_peak_ship_slots,
        champ_yr30_res,
        champ_end_col,
        champ_tech,
        champ_peak_ship_slots,
        cand_yr2480,
    }
}

pub fn run_matrix(args: &[String]) {
    let mode = parse_str_flag(args, "--mode").unwrap_or("prt-duels");
    let champ = AiArchetype::parse(parse_str_flag(args, "--champ").unwrap_or("legacy"))
        .unwrap_or_else(|e| panic!("{}", e));
    let cand = AiArchetype::parse(parse_str_flag(args, "--cand").unwrap_or("hard"))
        .unwrap_or_else(|e| panic!("{}", e));
    let champ_bin = parse_str_flag(args, "--champ-bin");
    let cand_bin = parse_str_flag(args, "--cand-bin");
    let summary_jsonl = parse_str_flag(args, "--summary-jsonl");
    let seeds = parse_usize_flag(args, "--seeds").unwrap_or(2).max(1);
    let seed_offset = parse_u64_flag(args, "--seed-offset").unwrap_or(0);
    let turns = parse_usize_flag(args, "--turns").unwrap_or(90);
    let fork_dir = parse_str_flag(args, "--fork-dir");
    let save_all_forks = args.iter().any(|a| a == "--save-all-forks");
    let json_summary = args.iter().any(|a| a == "--json-summary");
    let cand_prt_only = args.iter().any(|a| a == "--cand-prt-only");
    let early_res_victory = args.iter().any(|a| a == "--early-res-victory");
    let cand_params_raw =
        parse_str_flag(args, "--ai-params").or_else(|| parse_str_flag(args, "--cand-params"));
    let cand_overrides = if cand_bin.is_some() {
        None
    } else {
        cand_params_raw.map(load_ai_overrides)
    };
    let focus_prts: Option<Vec<Prt>> =
        parse_str_flag(args, "--prt").map(|raw| parse_prt_list(raw, "--prt"));
    let workers = parse_usize_flag(args, "--workers").unwrap_or(1).clamp(1, 8);
    let fork_years: BTreeSet<u32> = parse_str_flag(args, "--fork-years")
        .unwrap_or("2425,2450")
        .split(',')
        .filter_map(|s| s.trim().parse::<u32>().ok())
        .collect();

    let wall = Instant::now();
    match mode {
        "prt-duels" => {
            let size = parse_str_flag(args, "--size")
                .and_then(UniverseSize::from_str_opt)
                .unwrap_or(UniverseSize::Small);
            let density = parse_str_flag(args, "--density")
                .and_then(UniverseDensity::from_str_opt)
                .unwrap_or(UniverseDensity::Normal);
            println!(
                "=== MATRIX [prt-duels] | {:?}/{:?} | seeds={} turns={} | Champ={} (Joat) vs Cand={} ===",
                size,
                density,
                seeds,
                turns,
                champ.label(),
                cand.label()
            );
            let mut champ_w = champ_bin.map(|p| ExternalAiWorker::spawn(p, champ.label(), None));
            let mut cand_w =
                cand_bin.map(|p| ExternalAiWorker::spawn(p, cand.label(), cand_params_raw));
            let mut tot_w = 0usize;
            let mut tot_g = 0usize;
            for prt in Prt::ALL {
                let mut wins = 0usize;
                let mut games = 0usize;
                let mut yr30_sum = 0u64;
                let mut col_sum = 0usize;
                let mut tech_sum = 0u32;
                let mut kills = 0u64;
                let mut losses = 0u64;
                let tag = format!("prt_{:?}", prt);
                let opts = ForkCaptureOpts {
                    fork_years: &fork_years,
                    fork_dir,
                    save_all: save_all_forks,
                    summary_jsonl,
                    tag: &tag,
                };
                let cfg = MatrixMatchCfg {
                    size,
                    density,
                    num_empires: 2,
                    turns,
                    champ,
                    cand,
                    cand_prt: prt,
                    champ_prt: Prt::Joat,
                    cand_overrides,
                    early_res_victory,
                };
                for s in 0..seeds {
                    let seed = 41_000 + seed_offset + s as u64 * 131 + (prt as u64);
                    for mirror in 0..=1u8 {
                        let d =
                            run_matrix_match(seed, mirror, &cfg, &opts, &mut champ_w, &mut cand_w);
                        games += 1;
                        if d.cand_won {
                            wins += 1;
                        }
                        yr30_sum += d.cand_yr30_res;
                        col_sum += d.cand_end_col;
                        tech_sum += d.cand_tech;
                        kills += d.cand_kills;
                        losses += d.cand_losses;
                    }
                }
                tot_w += wins;
                tot_g += games;
                println!(
                    "  PRT {:<4} | Win {:>5.1}% ({}/{}) | Yr30Res {:>4} | EndCol {:>4.1} | Tech {:>4.1} | K/D {}/{}",
                    format!("{:?}", prt),
                    100.0 * wins as f64 / games.max(1) as f64,
                    wins,
                    games,
                    yr30_sum / games.max(1) as u64,
                    col_sum as f64 / games.max(1) as f64,
                    tech_sum as f64 / games.max(1) as f64,
                    kills,
                    losses
                );
            }
            println!(
                "  TOTAL    | Win {:>5.1}% ({}/{}) | wall {:.2}s",
                100.0 * tot_w as f64 / tot_g.max(1) as f64,
                tot_w,
                tot_g,
                wall.elapsed().as_secs_f64()
            );
        }
        "prt-round-robin" => {
            let size = parse_str_flag(args, "--size")
                .and_then(UniverseSize::from_str_opt)
                .unwrap_or(UniverseSize::Small);
            let density = parse_str_flag(args, "--density")
                .and_then(UniverseDensity::from_str_opt)
                .unwrap_or(UniverseDensity::Normal);
            let same_ai = champ == cand
                && champ_bin == cand_bin
                && cand_overrides.is_none()
                && cand_params_raw.is_none();
            let prts = Prt::ALL;
            let n = prts.len();
            println!(
                "=== MATRIX [prt-round-robin] | {:?}/{:?} | seeds={} turns={} | Champ={} vs Cand={} ({}) ===",
                size,
                density,
                seeds,
                turns,
                champ.label(),
                cand.label(),
                if same_ai {
                    "45 unique pairs x 2 mirrors"
                } else {
                    "100 ordered pairs x 2 mirrors"
                }
            );
            #[derive(Default)]
            struct PrtAgg {
                wins: usize,
                elim_wins: usize,
                games: usize,
                yr30_sum: u64,
                col_sum: usize,
                tech_sum: u32,
                kills: u64,
                losses: u64,
            }
            let mut aggs: Vec<PrtAgg> = (0..n).map(|_| PrtAgg::default()).collect();
            let mut h2h_wins = vec![vec![0usize; n]; n];
            let mut h2h_games = vec![vec![0usize; n]; n];
            let mut total_matches = 0usize;
            let mut total_elims = 0usize;
            let mut sum_end_turns = 0usize;
            let mut peak_slots_all = 0usize;

            let vs_prts: Option<Vec<Prt>> =
                parse_str_flag(args, "--vs").map(|raw| parse_prt_list(raw, "--vs"));

            struct Job {
                ci: usize,
                chi: usize,
                seed: u64,
                mirror: u8,
                cfg: MatrixMatchCfg,
                tag: String,
            }
            let mut jobs: Vec<Job> = Vec::new();
            for i in 0..n {
                let j_start = if same_ai { i + 1 } else { 0 };
                for j in j_start..n {
                    if let Some(ref flist) = focus_prts {
                        if cand_prt_only && !same_ai {
                            if !flist.contains(&prts[i]) {
                                continue;
                            }
                        } else if !flist.contains(&prts[i]) && !flist.contains(&prts[j]) {
                            continue;
                        }
                    }
                    // When --prt is single and same_ai, put focus PRT as cand so --fork-dir captures its losses.
                    let single_focus = focus_prts
                        .as_ref()
                        .and_then(|v| (v.len() == 1).then_some(v[0]));
                    let (ci, chi) = if same_ai && single_focus.is_some_and(|fp| prts[j] == fp) {
                        (j, i)
                    } else {
                        (i, j)
                    };
                    if let Some(ref vs_list) = vs_prts {
                        if !vs_list.contains(&prts[chi]) {
                            continue;
                        }
                    }
                    let cand_prt = prts[ci];
                    let champ_prt = prts[chi];
                    let tag = format!("rr_{:?}_vs_{:?}", cand_prt, champ_prt);
                    let cfg = MatrixMatchCfg {
                        size,
                        density,
                        num_empires: 2,
                        turns,
                        champ,
                        cand,
                        cand_prt,
                        champ_prt,
                        cand_overrides,
                        early_res_victory,
                    };
                    for s in 0..seeds {
                        let seed = 43_000
                            + seed_offset
                            + s as u64 * 197
                            + (i as u64 * 17)
                            + (j as u64 * 3);
                        for mirror in 0..=1u8 {
                            jobs.push(Job {
                                ci,
                                chi,
                                seed,
                                mirror,
                                cfg,
                                tag: tag.clone(),
                            });
                        }
                    }
                }
            }

            let pool_cfg = WorkerPoolCfg {
                workers,
                champ_bin,
                champ_label: champ.label(),
                cand_bin,
                cand_label: cand.label(),
                cand_params_raw,
            };
            let raw_results = execute_jobs_with_workers(&jobs, &pool_cfg, |job, cw, kw| {
                let opts = ForkCaptureOpts {
                    fork_years: &fork_years,
                    fork_dir,
                    save_all: save_all_forks,
                    summary_jsonl,
                    tag: &job.tag,
                };
                run_matrix_match(job.seed, job.mirror, &job.cfg, &opts, cw, kw)
            });
            let results: Vec<(usize, usize, DuelSummary)> = jobs
                .iter()
                .zip(raw_results)
                .map(|(job, d)| (job.ci, job.chi, d))
                .collect();

            for (ci, chi, d) in results {
                total_matches += 1;
                if d.ended_by_elim {
                    total_elims += 1;
                }
                sum_end_turns += d.end_turn;
                peak_slots_all = peak_slots_all
                    .max(d.cand_peak_ship_slots)
                    .max(d.champ_peak_ship_slots);
                aggs[ci].games += 1;
                h2h_games[ci][chi] += 1;
                if d.cand_won {
                    aggs[ci].wins += 1;
                    if d.ended_by_elim {
                        aggs[ci].elim_wins += 1;
                    }
                    h2h_wins[ci][chi] += 1;
                }
                aggs[ci].yr30_sum += d.cand_yr30_res;
                aggs[ci].col_sum += d.cand_end_col;
                aggs[ci].tech_sum += d.cand_tech;
                aggs[ci].kills += d.cand_kills;
                aggs[ci].losses += d.cand_losses;

                if same_ai {
                    aggs[chi].games += 1;
                    h2h_games[chi][ci] += 1;
                    if !d.cand_won {
                        aggs[chi].wins += 1;
                        if d.ended_by_elim {
                            aggs[chi].elim_wins += 1;
                        }
                        h2h_wins[chi][ci] += 1;
                    }
                    aggs[chi].yr30_sum += d.champ_yr30_res;
                    aggs[chi].col_sum += d.champ_end_col;
                    aggs[chi].tech_sum += d.champ_tech;
                    aggs[chi].kills += d.cand_losses;
                    aggs[chi].losses += d.cand_kills;
                }
            }

            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by(|&a, &b| {
                let wa = aggs[a].wins as f64 / aggs[a].games.max(1) as f64;
                let wb = aggs[b].wins as f64 / aggs[b].games.max(1) as f64;
                wb.total_cmp(&wa)
                    .then_with(|| aggs[b].col_sum.cmp(&aggs[a].col_sum))
            });
            for &i in &order {
                let a = &aggs[i];
                if cand_prt_only && a.games == 0 {
                    continue;
                }
                println!(
                    "  PRT {:<4} | Win {:>5.1}% ({:>2}/{:<2}) | Yr30Res {:>4} | EndCol {:>4.1} | Tech {:>4.1} | K/D {}/{}",
                    format!("{:?}", prts[i]),
                    100.0 * a.wins as f64 / a.games.max(1) as f64,
                    a.wins,
                    a.games,
                    a.yr30_sum / a.games.max(1) as u64,
                    a.col_sum as f64 / a.games.max(1) as f64,
                    a.tech_sum as f64 / a.games.max(1) as f64,
                    a.kills,
                    a.losses
                );
            }
            println!("\n  Head-to-Head Wins (Row vs Col, out of {}):", 2 * seeds);
            print!("       ");
            for p in prts {
                print!(" {:>4}", format!("{:?}", p));
            }
            println!();
            for i in 0..n {
                print!("  {:<4} ", format!("{:?}", prts[i]));
                for j in 0..n {
                    if i == j && same_ai {
                        print!("   - ");
                    } else {
                        print!(" {:>2}/{:<1}", h2h_wins[i][j], h2h_games[i][j]);
                    }
                }
                println!();
            }
            println!(
                "  TOTAL    | {} matches | Elims {}/{} ({:.1}%) | AvgEndTurn {:.1} | PeakShipSlots {} | wall {:.2}s",
                total_matches,
                total_elims,
                total_matches,
                100.0 * total_elims as f64 / total_matches.max(1) as f64,
                sum_end_turns as f64 / total_matches.max(1) as f64,
                peak_slots_all,
                wall.elapsed().as_secs_f64()
            );
            if json_summary {
                if let Some(fp) = focus_prts
                    .as_ref()
                    .and_then(|v| (v.len() == 1).then_some(v[0]))
                {
                    if let Some(fi) = prts.iter().position(|&p| p == fp) {
                        let a = &aggs[fi];
                        let h2h: Vec<String> = (0..n)
                            .filter(|&j| (j != fi || !same_ai) && h2h_games[fi][j] > 0)
                            .map(|j| {
                                format!(
                                    "\"{:?}\":[{},{}]",
                                    prts[j], h2h_wins[fi][j], h2h_games[fi][j]
                                )
                            })
                            .collect();
                        println!(
                            "JSON_SUMMARY: {{\"prt\":\"{:?}\",\"wins\":{},\"elim_wins\":{},\"games\":{},\"win_rate\":{:.4},\"yr30_res\":{},\"end_col\":{:.2},\"tech\":{:.2},\"kills\":{},\"losses\":{},\"kd\":{:.3},\"avg_end_turn\":{:.1},\"wall_s\":{:.2},\"h2h\":{{{}}}}}",
                            fp,
                            a.wins,
                            a.elim_wins,
                            a.games,
                            a.wins as f64 / a.games.max(1) as f64,
                            a.yr30_sum / a.games.max(1) as u64,
                            a.col_sum as f64 / a.games.max(1) as f64,
                            a.tech_sum as f64 / a.games.max(1) as f64,
                            a.kills,
                            a.losses,
                            a.kills as f64 / a.losses.max(1) as f64,
                            sum_end_turns as f64 / total_matches.max(1) as f64,
                            wall.elapsed().as_secs_f64(),
                            h2h.join(",")
                        );
                    }
                }
            }
        }
        "mirror-duels" => {
            let size = parse_str_flag(args, "--size")
                .and_then(UniverseSize::from_str_opt)
                .unwrap_or(UniverseSize::Small);
            let density = parse_str_flag(args, "--density")
                .and_then(UniverseDensity::from_str_opt)
                .unwrap_or(UniverseDensity::Normal);
            let target_prts = focus_prts.clone().unwrap_or_else(|| Prt::ALL.to_vec());
            println!(
                "=== MATRIX [mirror-duels] | {:?}/{:?} | seeds={} turns={} | Champ={}{} vs Cand={}{} ({} PRTs x {} seeds x 2) ===",
                size,
                density,
                seeds,
                turns,
                champ.label(),
                champ_bin.map(|b| format!("({})", b)).unwrap_or_default(),
                cand.label(),
                cand_bin.map(|b| format!("({})", b)).unwrap_or_default(),
                target_prts.len(),
                seeds
            );

            struct MirrorJob {
                pi: usize,
                seed: u64,
                mirror: u8,
                cfg: MatrixMatchCfg,
                tag: String,
            }
            let mut jobs: Vec<MirrorJob> = Vec::new();
            for (pi, &prt) in target_prts.iter().enumerate() {
                let cfg = MatrixMatchCfg {
                    size,
                    density,
                    num_empires: 2,
                    turns,
                    champ,
                    cand,
                    cand_prt: prt,
                    champ_prt: prt,
                    cand_overrides,
                    early_res_victory,
                };
                let tag = format!("md_{:?}", prt);
                for s in 0..seeds {
                    let seed = 45_000 + seed_offset + s as u64 * 211 + (prt as u64) * 19;
                    for mirror in 0..=1u8 {
                        jobs.push(MirrorJob {
                            pi,
                            seed,
                            mirror,
                            cfg,
                            tag: tag.clone(),
                        });
                    }
                }
            }

            let pool_cfg = WorkerPoolCfg {
                workers,
                champ_bin,
                champ_label: champ.label(),
                cand_bin,
                cand_label: cand.label(),
                cand_params_raw,
            };
            let raw_results = execute_jobs_with_workers(&jobs, &pool_cfg, |job, cw, kw| {
                let opts = ForkCaptureOpts {
                    fork_years: &fork_years,
                    fork_dir,
                    save_all: save_all_forks,
                    summary_jsonl,
                    tag: &job.tag,
                };
                run_matrix_match(job.seed, job.mirror, &job.cfg, &opts, cw, kw)
            });

            #[derive(Default, Serialize)]
            struct MirrorAgg {
                wins: usize,
                elim_wins: usize,
                games: usize,
                yr30_sum: u64,
                col_sum: usize,
                tech_sum: u32,
                kills: u64,
                losses: u64,
                sb_losses: u64,
                open_losses: u64,
                yr2480_samples: usize,
                yr2480_war_sum: u64,
                yr2480_wpn_x10_sum: u64,
                yr2480_surv_x10_sum: u64,
                yr2480_starved_y_sum: u64,
                yr2480_med_fe_sum: u64,
                yr2480_crawl_sum: u64,
                yr2480_idle_cs_sum: u64,
                yr2480_ultra_sum: u64,
            }

            let mut aggs: Vec<MirrorAgg> = (0..target_prts.len())
                .map(|_| MirrorAgg::default())
                .collect();
            let mut tot_wins = 0usize;
            let mut tot_elims = 0usize;
            let mut tot_res_dom = 0usize;
            let mut tot_games = 0usize;
            let mut sum_end_turns = 0usize;
            let mut peak_slots_all = 0usize;

            for (job, d) in jobs.iter().zip(raw_results) {
                let a = &mut aggs[job.pi];
                tot_games += 1;
                sum_end_turns += d.end_turn;
                peak_slots_all = peak_slots_all
                    .max(d.cand_peak_ship_slots)
                    .max(d.champ_peak_ship_slots);
                if d.ended_by_elim {
                    tot_elims += 1;
                }
                if d.ended_by_res_dom {
                    tot_res_dom += 1;
                }
                a.games += 1;
                if d.cand_won {
                    a.wins += 1;
                    tot_wins += 1;
                    if d.ended_by_elim {
                        a.elim_wins += 1;
                    }
                }
                a.yr30_sum += d.cand_yr30_res;
                a.col_sum += d.cand_end_col;
                a.tech_sum += d.cand_tech;
                a.kills += d.cand_kills;
                a.losses += d.cand_losses;
                a.sb_losses += d.cand_sb_losses;
                a.open_losses += d.cand_open_losses;
                if let Some(ref b) = d.cand_yr2480 {
                    a.yr2480_samples += 1;
                    a.yr2480_war_sum += b.warships as u64;
                    a.yr2480_wpn_x10_sum += b.avg_warship_wpn_req_x10 as u64;
                    a.yr2480_surv_x10_sum += b.surveyed_pct_x10 as u64;
                    a.yr2480_starved_y_sum += b.starved_yards as u64;
                    a.yr2480_med_fe_sum += b.yard_med_fe as u64;
                    a.yr2480_crawl_sum += b.crawl_fleets as u64;
                    a.yr2480_idle_cs_sum += b.idle_loaded_colships as u64;
                    a.yr2480_ultra_sum += b.sb_ultra as u64;
                }
            }

            let mut min_prt = target_prts[0];
            let mut min_wr = f64::MAX;
            for (pi, &prt) in target_prts.iter().enumerate() {
                let a = &aggs[pi];
                let wr = a.wins as f64 / a.games.max(1) as f64;
                if wr < min_wr {
                    min_wr = wr;
                    min_prt = prt;
                }
                let bn = a.yr2480_samples.max(1) as f64;
                println!(
                    "  PRT {:<4} | Cand Win {:>5.1}% ({:>2}/{:<2}) | Yr30Res {:>4} | EndCol {:>4.1} | Tech {:>4.1} | K/D {}/{} | 2480: War {:>4.1} Wpn {:>4.1} Surv {:>4.1}% StarvY {:>3.1} MedFe {:>4.0} Crawl {:>3.1} IdleCS {:>3.1}",
                    format!("{:?}", prt),
                    100.0 * wr,
                    a.wins,
                    a.games,
                    a.yr30_sum / a.games.max(1) as u64,
                    a.col_sum as f64 / a.games.max(1) as f64,
                    a.tech_sum as f64 / a.games.max(1) as f64,
                    a.kills,
                    a.losses,
                    a.yr2480_war_sum as f64 / bn,
                    (a.yr2480_wpn_x10_sum as f64 / bn) / 10.0,
                    (a.yr2480_surv_x10_sum as f64 / bn) / 10.0,
                    a.yr2480_starved_y_sum as f64 / bn,
                    a.yr2480_med_fe_sum as f64 / bn,
                    a.yr2480_crawl_sum as f64 / bn,
                    a.yr2480_idle_cs_sum as f64 / bn,
                );
            }
            let overall_wr = tot_wins as f64 / tot_games.max(1) as f64;
            println!(
                "  TOTAL    | Cand Win {:>5.1}% ({}/{}) | MinPRT {:?} {:>5.1}% | Elims {}/{} ({:.1}%) | ResDom {}/{} ({:.1}%) | AvgEndTurn {:.1} | PeakShipSlots {} | wall {:.2}s",
                100.0 * overall_wr,
                tot_wins,
                tot_games,
                min_prt,
                100.0 * min_wr,
                tot_elims,
                tot_games,
                100.0 * tot_elims as f64 / tot_games.max(1) as f64,
                tot_res_dom,
                tot_games,
                100.0 * tot_res_dom as f64 / tot_games.max(1) as f64,
                sum_end_turns as f64 / tot_games.max(1) as f64,
                peak_slots_all,
                wall.elapsed().as_secs_f64()
            );

            if json_summary {
                #[derive(Serialize)]
                struct PrtJsonRow {
                    wins: usize,
                    elim_wins: usize,
                    games: usize,
                    win_rate: f64,
                    yr30_res: u64,
                    end_col: f64,
                    tech: f64,
                    kills: u64,
                    losses: u64,
                    sb_losses: u64,
                    open_losses: u64,
                    kd: f64,
                    yr2480_warships: f64,
                    yr2480_wpn_req: f64,
                    yr2480_surveyed_pct: f64,
                    yr2480_starved_yards: f64,
                    yr2480_yard_med_fe: f64,
                    yr2480_crawl_fleets: f64,
                    yr2480_idle_loaded_colships: f64,
                    yr2480_ultra: f64,
                }
                #[derive(Serialize)]
                struct MirrorJsonSummary {
                    mode: &'static str,
                    size: String,
                    wins: usize,
                    elim_wins: usize,
                    games: usize,
                    win_rate: f64,
                    min_prt: String,
                    min_prt_win_rate: f64,
                    avg_end_turn: f64,
                    peak_ship_slots: usize,
                    wall_s: f64,
                    per_prt: BTreeMap<String, PrtJsonRow>,
                }
                let mut per_prt = BTreeMap::new();
                for (pi, &prt) in target_prts.iter().enumerate() {
                    let a = &aggs[pi];
                    let g = a.games.max(1) as f64;
                    let bn = a.yr2480_samples.max(1) as f64;
                    per_prt.insert(
                        format!("{:?}", prt),
                        PrtJsonRow {
                            wins: a.wins,
                            elim_wins: a.elim_wins,
                            games: a.games,
                            win_rate: a.wins as f64 / g,
                            yr30_res: a.yr30_sum / a.games.max(1) as u64,
                            end_col: a.col_sum as f64 / g,
                            tech: a.tech_sum as f64 / g,
                            kills: a.kills,
                            losses: a.losses,
                            sb_losses: a.sb_losses,
                            open_losses: a.open_losses,
                            kd: a.kills as f64 / a.losses.max(1) as f64,
                            yr2480_warships: a.yr2480_war_sum as f64 / bn,
                            yr2480_wpn_req: (a.yr2480_wpn_x10_sum as f64 / bn) / 10.0,
                            yr2480_surveyed_pct: (a.yr2480_surv_x10_sum as f64 / bn) / 10.0,
                            yr2480_starved_yards: a.yr2480_starved_y_sum as f64 / bn,
                            yr2480_yard_med_fe: a.yr2480_med_fe_sum as f64 / bn,
                            yr2480_crawl_fleets: a.yr2480_crawl_sum as f64 / bn,
                            yr2480_idle_loaded_colships: a.yr2480_idle_cs_sum as f64 / bn,
                            yr2480_ultra: a.yr2480_ultra_sum as f64 / bn,
                        },
                    );
                }
                let summary = MirrorJsonSummary {
                    mode: "mirror-duels",
                    size: format!("{:?}", size),
                    wins: tot_wins,
                    elim_wins: tot_elims,
                    games: tot_games,
                    win_rate: overall_wr,
                    min_prt: format!("{:?}", min_prt),
                    min_prt_win_rate: min_wr,
                    avg_end_turn: sum_end_turns as f64 / tot_games.max(1) as f64,
                    peak_ship_slots: peak_slots_all,
                    wall_s: wall.elapsed().as_secs_f64(),
                    per_prt,
                };
                if let Ok(js) = serde_json::to_string(&summary) {
                    println!("JSON_SUMMARY: {}", js);
                }
            }
        }
        "size-density" => {
            println!(
                "=== MATRIX [size-density] | seeds={} base_turns={} | Champ={} vs Cand={} ===",
                seeds,
                turns,
                champ.label(),
                cand.label()
            );
            let sizes = [
                (UniverseSize::Tiny, 2usize, turns.min(90)),
                (UniverseSize::Small, 4usize, turns.max(90)),
                (UniverseSize::Medium, 4usize, turns.max(110)),
                (UniverseSize::Large, 6usize, turns.max(120)),
                (UniverseSize::Huge, 6usize, turns.max(120)),
            ];
            let densities = [
                UniverseDensity::Sparse,
                UniverseDensity::Normal,
                UniverseDensity::Dense,
            ];
            let empty_forks = BTreeSet::new();
            let opts = ForkCaptureOpts {
                fork_years: &empty_forks,
                fork_dir: None,
                save_all: false,
                summary_jsonl,
                tag: "sd",
            };
            let mut champ_w = champ_bin.map(|p| ExternalAiWorker::spawn(p, champ.label(), None));
            let mut cand_w =
                cand_bin.map(|p| ExternalAiWorker::spawn(p, cand.label(), cand_params_raw));
            for (sz, emp_cnt, t_lim) in sizes {
                for den in densities {
                    let cell_start = Instant::now();
                    let mut wins = 0usize;
                    let mut games = 0usize;
                    let mut kills = 0u64;
                    let mut losses = 0u64;
                    let cfg = MatrixMatchCfg {
                        size: sz,
                        density: den,
                        num_empires: emp_cnt,
                        turns: t_lim,
                        champ,
                        cand,
                        cand_prt: Prt::Joat,
                        champ_prt: Prt::Joat,
                        cand_overrides,
                        early_res_victory,
                    };
                    for s in 0..seeds {
                        let seed = 51_000 + seed_offset + s as u64 * 173;
                        for mirror in 0..=1u8 {
                            let d = run_matrix_match(
                                seed,
                                mirror,
                                &cfg,
                                &opts,
                                &mut champ_w,
                                &mut cand_w,
                            );
                            games += 1;
                            if d.cand_won {
                                wins += 1;
                            }
                            kills += d.cand_kills;
                            losses += d.cand_losses;
                        }
                    }
                    println!(
                        "  {:<6} / {:<6} ({:>3}p {:>2}e {:>3}t) | Cand Win {:>5.1}% ({}/{}) | K/D {}/{} | {:.2}s",
                        format!("{:?}", sz),
                        format!("{:?}", den),
                        planet_count_for(sz, den),
                        emp_cnt,
                        t_lim,
                        100.0 * wins as f64 / games.max(1) as f64,
                        wins,
                        games,
                        kills,
                        losses,
                        cell_start.elapsed().as_secs_f64()
                    );
                }
            }
            println!("  Matrix completed in {:.2}s", wall.elapsed().as_secs_f64());
        }
        other => {
            eprintln!(
                "Unknown matrix mode '{}'. Expected: prt-duels|prt-round-robin|mirror-duels|size-density",
                other
            );
            std::process::exit(2);
        }
    }
}
