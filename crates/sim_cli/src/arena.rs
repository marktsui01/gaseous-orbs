use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::Serialize;
use sim_ai::ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_core::galaxy::{
    apply_leftover_points, generate_galaxy_full, planet_count_for, UniverseDensity, UniverseSize,
};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::{
    compute_design_stats_for_race, evaluate_race_points, hull_spec, race_preset,
};
use sim_core::state::{
    BattlePlan, EmpireId, EmpireOrders, Fleet, HullId, Lrt, Minerals, Prt, UniverseState, Waypoint,
    WaypointTask,
};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArenaSuite {
    MicroDuel,
    Classic4Way,
    AllPrtRoyale,
    SparringGauntlet,
    HugeStress,
    MultiSize,
}

impl ArenaSuite {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "micro-duel" | "micro" => Ok(Self::MicroDuel),
            "classic-4way" | "4way" | "classic" => Ok(Self::Classic4Way),
            "all-prt-royale" | "prt-royale" | "royale" => Ok(Self::AllPrtRoyale),
            "sparring-gauntlet" | "gauntlet" | "sparring" => Ok(Self::SparringGauntlet),
            "huge-stress" | "huge" => Ok(Self::HugeStress),
            "multi-size" | "multisize" | "sizes" => Ok(Self::MultiSize),
            other => Err(format!(
                "Unknown arena suite '{}'. Expected: micro-duel|classic-4way|all-prt-royale|sparring-gauntlet|huge-stress|multi-size",
                other
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::MicroDuel => "micro-duel",
            Self::Classic4Way => "classic-4way",
            Self::AllPrtRoyale => "all-prt-royale",
            Self::SparringGauntlet => "sparring-gauntlet",
            Self::HugeStress => "huge-stress",
            Self::MultiSize => "multi-size",
        }
    }

    fn defaults(self) -> (usize, usize) {
        match self {
            Self::MicroDuel => (20, 80),
            Self::Classic4Way => (16, 90),
            Self::AllPrtRoyale => (10, 90),
            Self::SparringGauntlet => (4, 80),
            Self::HugeStress => (4, 30),
            Self::MultiSize => (4, 90),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ArenaGeoOverride {
    size: Option<UniverseSize>,
    density: Option<UniverseDensity>,
    empires: Option<usize>,
}

#[derive(Debug, Default, Clone)]
struct SideStats {
    games: usize,
    wins: usize,
    win_turns_sum: usize,
    final_colonies_sum: usize,
    final_pop_sum: u64,
    final_res_sum: u64,
    yr30_pop_sum: u64,
    yr30_res_sum: u64,
    yr30_samples: usize,
    tech_sum_total: u64,
    max_hull_req_sum: u64,
    upgraded_sb_total: usize,
    active_fleets_sum: u64,
    colony_turns: u64,
    combat_fleets: u64,
    single_ship_combat_fleets: u64,
    micro_ops_sum: u64,
    turns_played: u64,
    ships_killed: u64,
    ships_lost: u64,
    sig_packets: usize,
    sig_gates: usize,
    sig_minelayers: usize,
    sig_remote_mine: usize,
    sig_steal: usize,
    sig_ca_adj: usize,
}

#[derive(Serialize)]
struct SnapshotJsonl<'a> {
    suite: &'a str,
    seed: u64,
    mirror: u8,
    year: u32,
    empire_id: EmpireId,
    archetype: &'a str,
    prt: Prt,
    colonies: usize,
    population: u32,
    res_per_yr: u32,
    tech_sum: u32,
    active_fleets: usize,
    micro_ops: usize,
}

pub(crate) fn colony_gross_res(u: &UniverseState, emp_id: EmpireId) -> u32 {
    let Some(emp) = u.empires.get(&emp_id) else {
        return 0;
    };
    let cpr = emp.race.colonists_per_res.max(100);
    u.planets
        .iter()
        .filter(|p| p.owner == Some(emp_id))
        .map(|p| {
            if emp.race.prt == Prt::Ar && p.is_orbital_colony {
                ((p.population as f64) * (emp.tech.energy.max(1) as f64).sqrt() / (cpr as f64))
                    .round()
                    .max(1.0) as u32
            } else {
                let op_fac = p.factories.min(
                    ((p.population as u64 * emp.race.factory_operable as u64) / 10_000).max(1)
                        as u32,
                );
                (p.population / cpr).max(1) + (op_fac * emp.race.factory_output) / 10
            }
        })
        .sum()
}

pub(crate) fn empire_score(u: &UniverseState, emp_id: EmpireId) -> i64 {
    let cols = u.planets.iter().filter(|p| p.owner == Some(emp_id)).count() as i64;
    let pop: i64 = u
        .planets
        .iter()
        .filter(|p| p.owner == Some(emp_id))
        .map(|p| p.population as i64)
        .sum();
    let res = colony_gross_res(u, emp_id) as i64;
    let tech = u
        .empires
        .get(&emp_id)
        .map(|e| e.tech.total() as i64)
        .unwrap_or(0);
    let ships: i64 = u
        .fleets
        .values()
        .filter(|f| f.owner == emp_id)
        .map(|f| f.total_ships() as i64)
        .sum();
    cols * 2_000 + pop / 500 + res + tech * 150 + ships * 40
}

fn count_micro_ops(orders: &EmpireOrders) -> usize {
    orders.planet_queues.len()
        + orders.fleet_waypoints.len()
        + orders.fleet_ops.len()
        + orders
            .planet_packet_orders
            .values()
            .filter(|(dest, _)| dest.is_some())
            .count()
        + orders.detonate_minefields.len()
        + orders.planet_routes.len()
        + orders.new_designs.len()
}

fn build_arena_universe(
    suite: ArenaSuite,
    seed: u64,
    num_empires: usize,
    geo: ArenaGeoOverride,
) -> UniverseState {
    let (def_size, def_density, theme) = match suite {
        ArenaSuite::MicroDuel => (
            UniverseSize::Tiny,
            UniverseDensity::Normal,
            PlanetNameTheme::Astronomical,
        ),
        ArenaSuite::Classic4Way => (
            UniverseSize::Small,
            UniverseDensity::Normal,
            PlanetNameTheme::Astronomical,
        ),
        ArenaSuite::AllPrtRoyale => (
            UniverseSize::Medium,
            UniverseDensity::Normal,
            PlanetNameTheme::SciFiSurvey,
        ),
        ArenaSuite::SparringGauntlet => (
            UniverseSize::Tiny,
            UniverseDensity::Normal,
            PlanetNameTheme::Astronomical,
        ),
        ArenaSuite::HugeStress => (
            UniverseSize::Huge,
            UniverseDensity::Packed,
            PlanetNameTheme::SciFiSurvey,
        ),
        ArenaSuite::MultiSize => (
            UniverseSize::Small,
            UniverseDensity::Normal,
            PlanetNameTheme::Astronomical,
        ),
    };
    let size = geo.size.unwrap_or(def_size);
    let density = geo.density.unwrap_or(def_density);
    let (w, h) = size.dimensions();
    let num_planets = planet_count_for(size, density);
    let mut u = generate_galaxy_full(
        seed,
        num_planets,
        num_empires,
        w,
        h,
        Some(race_preset(Prt::Joat)),
        theme,
    );

    if matches!(suite, ArenaSuite::AllPrtRoyale) {
        for (idx, prt) in Prt::ALL.iter().enumerate() {
            assign_prt_to_empire(&mut u, (idx + 1) as EmpireId, *prt);
        }
    } else if !matches!(suite, ArenaSuite::HugeStress) {
        // Normalize all empires to Joat in symmetric duel/sparring suites instead of galaxy.rs's Emp2=Wm default.
        for eid in 1..=(num_empires as EmpireId) {
            assign_prt_to_empire(&mut u, eid, Prt::Joat);
        }
    }
    u
}

pub(crate) fn assign_prt_to_empire(u: &mut UniverseState, eid: EmpireId, prt: Prt) {
    let race = race_preset(prt);
    let tech = sim_core::rules::starting_tech_for_race(&race);
    let designs = sim_core::rules::starter_designs_for_race(eid, u.next_design_id, &race);
    u.next_design_id += designs.len() as u32;
    let sb_id = designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .map(|d| d.id);
    let ideal = race.ideal_env();
    let leftover_pts = evaluate_race_points(&race).leftover_capped;
    let mut hw_pos: Option<(f32, f32, u32)> = None;
    for p in &mut u.planets {
        if p.owner == Some(eid) {
            p.env = ideal;
            p.original_env = ideal;
            p.is_orbital_colony = prt == Prt::Ar;
            if p.is_homeworld {
                p.population = if race.has_lrt(Lrt::Lsp) {
                    17_500
                } else {
                    25_000
                };
                p.mines = if prt == Prt::Ar { 0 } else { 10 };
                p.factories = if prt == Prt::Ar { 0 } else { 10 };
                p.defenses = 0;
                p.has_scanner = prt != Prt::Ar;
                p.surface = Minerals::new(350, 280, 260);
                apply_leftover_points(p, &race, leftover_pts);
                hw_pos = Some((p.x, p.y, p.id));
            } else if prt == Prt::Ar {
                p.mines = 0;
                p.factories = 0;
                p.has_scanner = false;
            }
            if let Some(sbid) = sb_id {
                p.starbase = Some(sbid);
            }
        }
    }
    let emp_name = u
        .empires
        .get(&eid)
        .map(|e| e.name.clone())
        .unwrap_or_else(|| format!("Empire {}", eid));
    if let Some((px, py, pid)) = hw_pos {
        u.fleets.retain(|_, f| f.owner != eid);
        let mut spawn_starter = |label: &str, d_idx: usize, cnt: u32, cols: u32| {
            if let Some(d) = designs.get(d_idx) {
                let fid = u.next_fleet_id;
                u.next_fleet_id += 1;
                let mut ships = BTreeMap::new();
                ships.insert(d.id, cnt);
                let fuel = compute_design_stats_for_race(d, &tech, &race).fuel_capacity * cnt;
                u.fleets.insert(
                    fid,
                    Fleet {
                        id: fid,
                        name: format!("{} {}", emp_name, label),
                        owner: eid,
                        x: px,
                        y: py,
                        ships,
                        armor_damage: BTreeMap::new(),
                        cargo_colonists: cols,
                        cargo_minerals: Minerals::zero(),
                        fuel,
                        repeat_orders: false,
                        battle_plan: BattlePlan::default(),
                        waypoints: vec![Waypoint {
                            x: px,
                            y: py,
                            planet_id: Some(pid),
                            target_fleet_id: None,
                            warp: 5,
                            task: WaypointTask::None,
                        }],
                    },
                );
            }
        };
        spawn_starter("Scout #1", 0, 1, 0);
        spawn_starter("Mayflower #1", 1, 1, 2_500);
        if prt == Prt::Sd && designs.len() > 2 {
            spawn_starter("Minelayer #1", 2, 1, 0);
        }
        if race.has_lrt(Lrt::Arm) && designs.len() > 4 {
            spawn_starter("Miner #1", 4, 2, 0);
        }
    }
    if let Some(emp) = u.empires.get_mut(&eid) {
        emp.race = race;
        emp.tech = tech;
        emp.designs = designs;
    }
}

struct MatchRun {
    winner: Option<EmpireId>,
    turns_played: usize,
    total_turn_ms: Vec<f64>,
    plan_call_ms: Vec<f64>,
    per_side: [SideStats; 2],
    prt_sigs: BTreeMap<Prt, (usize, usize, usize, usize, usize, usize)>,
}

fn run_single_match(
    suite: ArenaSuite,
    seed: u64,
    mirror: u8,
    turns: usize,
    assignments: &[(EmpireId, AiArchetype, usize)], // (emp_id, archetype, side_idx 0 or 1)
    geo: ArenaGeoOverride,
    jsonl: &mut Option<BufWriter<File>>,
) -> MatchRun {
    let mut u = build_arena_universe(suite, seed, assignments.len(), geo);
    let mut rng_map: BTreeMap<EmpireId, ChaCha8Rng> = BTreeMap::new();
    let mut side_for_emp: BTreeMap<EmpireId, (AiArchetype, usize)> = BTreeMap::new();
    for &(eid, arch, side) in assignments {
        if !matches!(suite, ArenaSuite::AllPrtRoyale) {
            match arch {
                AiArchetype::PacketSpamCheese => assign_prt_to_empire(&mut u, eid, Prt::Pp),
                AiArchetype::MineWallCheese => assign_prt_to_empire(&mut u, eid, Prt::Sd),
                _ => {}
            }
        }
        side_for_emp.insert(eid, (arch, side));
        rng_map.insert(eid, ChaCha8Rng::seed_from_u64(seed ^ ((eid as u64) << 12)));
    }

    let mut per_side = [SideStats::default(), SideStats::default()];
    let mut total_turn_ms = Vec::with_capacity(turns);
    let mut plan_call_ms = Vec::with_capacity(turns * assignments.len());
    let mut prt_sigs: BTreeMap<Prt, (usize, usize, usize, usize, usize, usize)> = BTreeMap::new();
    let mut winner: Option<EmpireId> = None;
    let mut turns_played = 0usize;

    for t in 1..=turns {
        turns_played = t;
        let mut all_orders = BTreeMap::new();
        let t_solve_start = Instant::now();

        for (&eid, &(arch, side)) in &side_for_emp {
            if let Some(view) = build_player_view(&u, eid) {
                let prt = view.empire.race.prt;
                let profile = profile_for(arch, prt);
                let rng = rng_map.get_mut(&eid).expect("ai rng");
                let c_start = Instant::now();
                let orders = plan_turn_with_profile(&view, &profile, rng);
                plan_call_ms.push(c_start.elapsed().as_secs_f64() * 1000.0);

                // Count micro ops & PRT signature actions
                let mops = count_micro_ops(&orders);
                per_side[side].micro_ops_sum += mops as u64;
                per_side[side].turns_played += 1;

                let pkts = orders
                    .planet_packet_orders
                    .values()
                    .filter(|(d, _)| d.is_some())
                    .count();
                let gates = orders
                    .fleet_waypoints
                    .values()
                    .flatten()
                    .filter(|w| matches!(w.task, WaypointTask::Stargate { .. }))
                    .count();
                let mines = orders
                    .fleet_waypoints
                    .values()
                    .flatten()
                    .filter(|w| matches!(w.task, WaypointTask::LayMines { .. }))
                    .count()
                    + orders.detonate_minefields.len();
                let rmines = orders
                    .fleet_waypoints
                    .values()
                    .flatten()
                    .filter(|w| matches!(w.task, WaypointTask::RemoteMine))
                    .count();
                let steals = orders
                    .fleet_waypoints
                    .values()
                    .flatten()
                    .filter(|w| matches!(w.task, WaypointTask::StealCargo))
                    .count();
                let ca_adj = view
                    .owned_fleets
                    .iter()
                    .filter(|f| {
                        f.ships.iter().any(|(&did, &c)| {
                            c > 0
                                && view
                                    .empire
                                    .designs
                                    .iter()
                                    .find(|d| d.id == did)
                                    .is_some_and(|d| {
                                        compute_design_stats_for_race(
                                            d,
                                            &view.empire.tech,
                                            &view.empire.race,
                                        )
                                        .terraform_rate
                                            > 0
                                    })
                        })
                    })
                    .count();

                per_side[side].sig_packets += pkts;
                per_side[side].sig_gates += gates;
                per_side[side].sig_minelayers += mines;
                per_side[side].sig_remote_mine += rmines;
                per_side[side].sig_steal += steals;
                per_side[side].sig_ca_adj += ca_adj;

                let e_sig = prt_sigs.entry(prt).or_default();
                e_sig.0 += pkts;
                e_sig.1 += gates;
                e_sig.2 += mines;
                e_sig.3 += rmines;
                e_sig.4 += steals;
                e_sig.5 += ca_adj;

                if let Some(writer) = jsonl.as_mut() {
                    if matches!(t, 10 | 20 | 30 | 50 | 75) {
                        let cols = view.owned_planets.len();
                        let pop: u32 = view.owned_planets.iter().map(|p| p.population).sum();
                        let res = colony_gross_res(&u, eid);
                        let rec = SnapshotJsonl {
                            suite: suite.name(),
                            seed,
                            mirror,
                            year: u.year,
                            empire_id: eid,
                            archetype: arch.label(),
                            prt,
                            colonies: cols,
                            population: pop,
                            res_per_yr: res,
                            tech_sum: view.empire.tech.total(),
                            active_fleets: view.owned_fleets.len(),
                            micro_ops: mops,
                        };
                        let _ = serde_json::to_writer(&mut *writer, &rec);
                        let _ = writeln!(writer);
                    }
                }

                all_orders.insert(eid, orders);
            }
        }
        total_turn_ms.push(t_solve_start.elapsed().as_secs_f64() * 1000.0);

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

        // Combat K/D telemetry from replays
        if !replays.is_empty() {
            for r in &replays {
                let mut lost_by_emp: BTreeMap<EmpireId, u32> = BTreeMap::new();
                for s in &r.initial_stacks {
                    // Check Event-based kills if needed, simpler: compare initial vs replay
                    let _ = s;
                }
                for ev in &r.events {
                    let (target_id, kills) = match ev {
                        sim_core::state::BattleEvent::FireBeam { target, kills, .. } => {
                            (*target, *kills)
                        }
                        sim_core::state::BattleEvent::FireTorpedo { target, kills, .. } => {
                            (*target, *kills)
                        }
                        _ => continue,
                    };
                    if kills > 0 {
                        if let Some(st) = r.initial_stacks.iter().find(|s| s.stack_id == target_id)
                        {
                            *lost_by_emp.entry(st.empire_id).or_insert(0) += kills;
                        }
                    }
                }
                let tot_killed: u32 = lost_by_emp.values().sum();
                for &part_eid in &r.participants {
                    if let Some(&(_, side)) = side_for_emp.get(&part_eid) {
                        let own_lost = lost_by_emp.get(&part_eid).copied().unwrap_or(0);
                        per_side[side].ships_lost += own_lost as u64;
                        per_side[side].ships_killed += tot_killed.saturating_sub(own_lost) as u64;
                    }
                }
            }
        }
        let _ = pre_ships;

        // Per-turn fleet hygiene & Yr 30 economy snapshot
        for (&eid, &(_, side)) in &side_for_emp {
            let emp = &u.empires[&eid];
            let cols = u.planets.iter().filter(|p| p.owner == Some(eid)).count() as u64;
            per_side[side].colony_turns += cols;
            for f in u
                .fleets
                .values()
                .filter(|f| f.owner == eid && f.total_ships() > 0)
            {
                per_side[side].active_fleets_sum += 1;
                let armed = f.ships.iter().any(|(&did, &c)| {
                    c > 0
                        && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                            !hull_spec(d.hull).is_starbase
                                && compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
                        })
                });
                if armed {
                    per_side[side].combat_fleets += 1;
                    if f.total_ships() == 1 {
                        per_side[side].single_ship_combat_fleets += 1;
                    }
                }
            }
            if t == 30 {
                let pop30: u64 = u
                    .planets
                    .iter()
                    .filter(|p| p.owner == Some(eid))
                    .map(|p| p.population as u64)
                    .sum();
                per_side[side].yr30_pop_sum += pop30;
                per_side[side].yr30_res_sum += colony_gross_res(&u, eid) as u64;
                per_side[side].yr30_samples += 1;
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
            break;
        }
    }

    if winner.is_none() {
        winner = side_for_emp
            .keys()
            .copied()
            .max_by_key(|&eid| empire_score(&u, eid));
    }

    for (&eid, &(_, side)) in &side_for_emp {
        let s = &mut per_side[side];
        s.games += 1;
        if winner == Some(eid) {
            s.wins += 1;
            s.win_turns_sum += turns_played;
        }
        let cols = u.planets.iter().filter(|p| p.owner == Some(eid)).count();
        let pop: u64 = u
            .planets
            .iter()
            .filter(|p| p.owner == Some(eid))
            .map(|p| p.population as u64)
            .sum();
        s.final_colonies_sum += cols;
        s.final_pop_sum += pop;
        s.final_res_sum += colony_gross_res(&u, eid) as u64;
        if let Some(emp) = u.empires.get(&eid) {
            s.tech_sum_total += emp.tech.total() as u64;
            let max_h = emp
                .designs
                .iter()
                .filter(|d| !hull_spec(d.hull).is_starbase)
                .map(|d| hull_spec(d.hull).req_construction as u64)
                .max()
                .unwrap_or(0);
            s.max_hull_req_sum += max_h;
            let up_sb = u
                .planets
                .iter()
                .filter(|p| p.owner == Some(eid))
                .filter(|p| {
                    p.starbase.is_some_and(|sbid| {
                        emp.designs
                            .iter()
                            .find(|d| d.id == sbid)
                            .is_some_and(|d| d.hull != HullId::OrbitalStarbase)
                    })
                })
                .count();
            s.upgraded_sb_total += up_sb;
        }
    }

    MatchRun {
        winner,
        turns_played,
        total_turn_ms,
        plan_call_ms,
        per_side,
        prt_sigs,
    }
}

fn percentile_95(vals: &mut [f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((vals.len() as f64) * 0.95).floor() as usize;
    vals[idx.min(vals.len() - 1)]
}

pub fn run_arena(args: &[String]) {
    let parse_str = |key: &str| -> Option<String> {
        args.windows(2).find(|w| w[0] == key).map(|w| w[1].clone())
    };
    let parse_usize =
        |key: &str| -> Option<usize> { parse_str(key).and_then(|v| v.parse::<usize>().ok()) };

    let suite_str = parse_str("--suite").unwrap_or_else(|| "micro-duel".to_string());
    let suite = ArenaSuite::parse(&suite_str).unwrap_or_else(|e| {
        eprintln!("Arena arg error: {}", e);
        std::process::exit(2);
    });
    let (def_seeds, def_turns) = suite.defaults();
    let seeds = parse_usize("--seeds").unwrap_or(def_seeds);
    let turns = parse_usize("--turns").unwrap_or(def_turns);

    let (champ, cand) = if let Some(pos) = args.iter().position(|a| a == "--ab") {
        let c1 = args.get(pos + 1).map(|s| s.as_str()).unwrap_or("legacy");
        let c2 = args.get(pos + 2).map(|s| s.as_str()).unwrap_or("hard");
        (
            AiArchetype::parse(c1).unwrap_or_else(|e| panic!("{}", e)),
            AiArchetype::parse(c2).unwrap_or_else(|e| panic!("{}", e)),
        )
    } else {
        let c1 = parse_str("--champ").unwrap_or_else(|| "legacy".to_string());
        let c2 = parse_str("--cand").unwrap_or_else(|| "standard".to_string());
        (
            AiArchetype::parse(&c1).unwrap_or_else(|e| panic!("{}", e)),
            AiArchetype::parse(&c2).unwrap_or_else(|e| panic!("{}", e)),
        )
    };

    let jsonl_path = parse_str("--jsonl");
    let mut jsonl_writer = jsonl_path.as_ref().map(|p| {
        let f = File::create(p).expect("create jsonl file");
        BufWriter::new(f)
    });

    let size_override = parse_str("--size").map(|raw| {
        UniverseSize::from_str_opt(&raw).unwrap_or_else(|| {
            eprintln!(
                "Unknown --size '{}'. Expected: tiny|small|medium|large|huge",
                raw
            );
            std::process::exit(2);
        })
    });
    let density_override = parse_str("--density").map(|raw| {
        UniverseDensity::from_str_opt(&raw).unwrap_or_else(|| {
            eprintln!(
                "Unknown --density '{}'. Expected: sparse|normal|dense|packed",
                raw
            );
            std::process::exit(2);
        })
    });
    let geo = ArenaGeoOverride {
        size: size_override,
        density: density_override,
        empires: parse_usize("--empires"),
    };

    println!(
        "=== ARENA SUITE [{}] (seeds={}, turns={}, Champ={}, Cand={}) ===",
        suite.name(),
        seeds,
        turns,
        champ.label(),
        cand.label()
    );

    if matches!(suite, ArenaSuite::MultiSize) {
        let tiers: [(&str, UniverseSize, UniverseDensity, usize, usize, usize); 5] = [
            (
                "Tiny/Normal (400ly 24p 2e)",
                UniverseSize::Tiny,
                UniverseDensity::Normal,
                2,
                80,
                seeds,
            ),
            (
                "Small/Normal (800ly 96p 4e)",
                UniverseSize::Small,
                UniverseDensity::Normal,
                4,
                90,
                seeds.min(4),
            ),
            (
                "Medium/Normal (1200ly 220p 4e)",
                UniverseSize::Medium,
                UniverseDensity::Normal,
                4,
                100,
                seeds.min(3),
            ),
            (
                "Large/Normal (1600ly 380p 6e)",
                UniverseSize::Large,
                UniverseDensity::Normal,
                6,
                100,
                seeds.min(2),
            ),
            (
                "Huge/Normal (2000ly 600p 8e)",
                UniverseSize::Huge,
                UniverseDensity::Normal,
                8,
                80,
                seeds.min(1),
            ),
        ];
        for (tier_label, sz, def_den, def_emp, def_t, tier_seeds) in tiers {
            let tier_geo = ArenaGeoOverride {
                size: Some(sz),
                density: Some(geo.density.unwrap_or(def_den)),
                empires: Some(geo.empires.unwrap_or(def_emp).clamp(2, 16)),
            };
            let n_emp = tier_geo.empires.unwrap_or(def_emp);
            let t_lim = parse_usize("--turns").unwrap_or(def_t);
            let mut s_sides = [SideStats::default(), SideStats::default()];
            let mut t_ms = Vec::new();
            let mut p_ms = Vec::new();
            let tier_wall_start = Instant::now();
            for i in 0..tier_seeds.max(1) {
                let seed = 18_000 + i as u64 * 97;
                for mirror in 0..=1u8 {
                    let assigns: Vec<(EmpireId, AiArchetype, usize)> = (1..=n_emp)
                        .map(|eid| {
                            let use_cand = (eid % 2 == 0) ^ (mirror == 1);
                            if use_cand {
                                (eid as EmpireId, cand, 1)
                            } else {
                                (eid as EmpireId, champ, 0)
                            }
                        })
                        .collect();
                    let m = run_single_match(
                        ArenaSuite::MicroDuel,
                        seed,
                        mirror,
                        t_lim,
                        &assigns,
                        tier_geo,
                        &mut jsonl_writer,
                    );
                    merge_side(&mut s_sides[0], &m.per_side[0]);
                    merge_side(&mut s_sides[1], &m.per_side[1]);
                    t_ms.extend(m.total_turn_ms);
                    p_ms.extend(m.plan_call_ms);
                }
            }
            let wall_s = tier_wall_start.elapsed().as_secs_f64();
            let match_cnt = (tier_seeds.max(1) * 2) as f64;
            let turn_mean = t_ms.iter().sum::<f64>() / t_ms.len().max(1) as f64;
            let turn_max = t_ms.iter().copied().fold(0.0f64, f64::max);
            let turn_p95 = percentile_95(&mut t_ms);
            let plan_p95 = percentile_95(&mut p_ms);
            println!(
                "  --- {} ({} matches, wall {:.2}s = {:.2}s/match) ---",
                tier_label,
                match_cnt as usize,
                wall_s,
                wall_s / match_cnt
            );
            println!(
                "    Timing           | plan_p95={:.2}ms | All-AI turn: mean={:.2}ms p95={:.2}ms max={:.2}ms",
                plan_p95, turn_mean, turn_p95, turn_max
            );
            for (lbl, st) in [(champ.label(), &s_sides[0]), (cand.label(), &s_sides[1])] {
                let g = st.games.max(1) as f64;
                let wr = 100.0 * st.wins as f64 / g;
                let res30 = st.yr30_res_sum as f64 / st.yr30_samples.max(1) as f64;
                let pop30 = st.yr30_pop_sum as f64 / st.yr30_samples.max(1) as f64;
                let end_col = st.final_colonies_sum as f64 / g;
                let kd = st.ships_killed as f64 / st.ships_lost.max(1) as f64;
                let fcol = st.active_fleets_sum as f64 / st.colony_turns.max(1) as f64;
                println!(
                    "    {:<15}  | Win {:>5.1}% ({:>2}/{:<2}) | Yr30 Pop {:>7.0} Res {:>4.0} | EndCol {:>5.1} Tech {:>4.1} | Flt/Col {:.2} | K/D {:.2} ({}/{})",
                    lbl, wr, st.wins, st.games, pop30, res30, end_col, st.tech_sum_total as f64 / g, fcol, kd, st.ships_killed, st.ships_lost
                );
            }
        }
        return;
    }

    if matches!(suite, ArenaSuite::SparringGauntlet) {
        let mut total_cand_wins = 0usize;
        let mut total_games = 0usize;
        for opp in AiArchetype::pinned_sparring_pool() {
            let mut s0 = SideStats::default();
            let mut s1 = SideStats::default();
            for i in 0..seeds {
                let seed = 12_000 + i as u64 * 101;
                for mirror in 0..=1u8 {
                    let assigns = if mirror == 0 {
                        vec![(1, opp, 0), (2, cand, 1)]
                    } else {
                        vec![(1, cand, 1), (2, opp, 0)]
                    };
                    let m = run_single_match(
                        suite,
                        seed,
                        mirror,
                        turns,
                        &assigns,
                        geo,
                        &mut jsonl_writer,
                    );
                    merge_side(&mut s0, &m.per_side[0]);
                    merge_side(&mut s1, &m.per_side[1]);
                }
            }
            total_cand_wins += s1.wins;
            total_games += s1.games;
            let wr = 100.0 * (s1.wins as f64) / (s1.games.max(1) as f64);
            let kd = (s1.ships_killed as f64) / (s1.ships_lost.max(1) as f64);
            println!(
                "  vs {:<14} | Cand Wins: {}/{} ({:.1}%) | AvgYr30 Pop: {:.0} | K/D: {:.2}",
                opp.label(),
                s1.wins,
                s1.games,
                wr,
                (s1.yr30_pop_sum as f64) / (s1.yr30_samples.max(1) as f64),
                kd
            );
            let _ = s0;
        }
        let overall = 100.0 * (total_cand_wins as f64) / (total_games.max(1) as f64);
        println!(
            "  GAUNTLET TOTAL     | Cand({}) Overall: {}/{} ({:.1}%)",
            cand.label(),
            total_cand_wins,
            total_games,
            overall
        );
        return;
    }

    let mut total_side = [SideStats::default(), SideStats::default()];
    let mut all_turn_ms = Vec::new();
    let mut all_plan_ms = Vec::new();
    let mut prt_totals: BTreeMap<Prt, (usize, usize, usize, usize, usize, usize)> = BTreeMap::new();
    let mut prt_seeds_active: BTreeMap<Prt, usize> = BTreeMap::new();

    let suite_wall_start = Instant::now();
    for i in 0..seeds {
        let seed = 7_000 + i as u64 * 73;
        let mirror_count = if matches!(suite, ArenaSuite::MicroDuel | ArenaSuite::Classic4Way) {
            2u8
        } else {
            1u8
        };
        for mirror in 0..mirror_count {
            let assigns: Vec<(EmpireId, AiArchetype, usize)> = match suite {
                ArenaSuite::MicroDuel => {
                    let n_emp = geo.empires.unwrap_or(2).clamp(2, 16);
                    (1..=n_emp)
                        .map(|eid| {
                            let use_cand = (eid % 2 == 0) ^ (mirror == 1);
                            if use_cand {
                                (eid as EmpireId, cand, 1)
                            } else {
                                (eid as EmpireId, champ, 0)
                            }
                        })
                        .collect()
                }
                ArenaSuite::Classic4Way => {
                    if mirror == 0 {
                        vec![(1, champ, 0), (2, cand, 1), (3, champ, 0), (4, cand, 1)]
                    } else {
                        vec![(1, cand, 1), (2, champ, 0), (3, cand, 1), (4, champ, 0)]
                    }
                }
                ArenaSuite::AllPrtRoyale => {
                    (1..=10).map(|eid| (eid as EmpireId, cand, 0)).collect()
                }
                ArenaSuite::HugeStress => (1..=geo.empires.unwrap_or(16).clamp(2, 16))
                    .map(|eid| (eid as EmpireId, cand, 0))
                    .collect(),
                ArenaSuite::SparringGauntlet | ArenaSuite::MultiSize => unreachable!(),
            };
            let m = run_single_match(suite, seed, mirror, turns, &assigns, geo, &mut jsonl_writer);
            let _ = (m.winner, m.turns_played);
            merge_side(&mut total_side[0], &m.per_side[0]);
            merge_side(&mut total_side[1], &m.per_side[1]);
            all_turn_ms.extend(m.total_turn_ms);
            all_plan_ms.extend(m.plan_call_ms);
            for (prt, tuple) in m.prt_sigs {
                let entry = prt_totals.entry(prt).or_default();
                entry.0 += tuple.0;
                entry.1 += tuple.1;
                entry.2 += tuple.2;
                entry.3 += tuple.3;
                entry.4 += tuple.4;
                entry.5 += tuple.5;
                let sig_active = match prt {
                    Prt::Pp => tuple.0 > 0,
                    Prt::It => tuple.1 > 0,
                    Prt::Sd => tuple.2 > 0,
                    Prt::Ar => tuple.3 > 0,
                    Prt::Ss => tuple.4 > 0,
                    Prt::Ca => tuple.5 > 0,
                    _ => true,
                };
                if sig_active {
                    *prt_seeds_active.entry(prt).or_insert(0) += 1;
                }
            }
        }
    }

    let turn_mean = if all_turn_ms.is_empty() {
        0.0
    } else {
        all_turn_ms.iter().sum::<f64>() / all_turn_ms.len() as f64
    };
    let turn_max = all_turn_ms.iter().copied().fold(0.0f64, f64::max);
    let turn_p95 = percentile_95(&mut all_turn_ms);
    let plan_p95 = percentile_95(&mut all_plan_ms);
    let wall_s = suite_wall_start.elapsed().as_secs_f64();
    println!(
        "  Timing             | wall={:.2}s | plan_turn p95={:.2} ms | All-AI turn: mean={:.2} ms, p95={:.2} ms, max={:.2} ms",
        wall_s, plan_p95, turn_mean, turn_p95, turn_max
    );

    let report_sides: Vec<(&str, &SideStats)> =
        if matches!(suite, ArenaSuite::MicroDuel | ArenaSuite::Classic4Way) {
            vec![
                (champ.label(), &total_side[0]),
                (cand.label(), &total_side[1]),
            ]
        } else {
            vec![(cand.label(), &total_side[0])]
        };

    for (label, st) in report_sides {
        let g = st.games.max(1) as f64;
        let wr = 100.0 * st.wins as f64 / g;
        let avg_win_t = if st.wins > 0 {
            st.win_turns_sum as f64 / st.wins as f64
        } else {
            0.0
        };
        let y30_pop = st.yr30_pop_sum as f64 / st.yr30_samples.max(1) as f64;
        let y30_res = st.yr30_res_sum as f64 / st.yr30_samples.max(1) as f64;
        let f_per_col = st.active_fleets_sum as f64 / st.colony_turns.max(1) as f64;
        let one_ship_pct =
            100.0 * st.single_ship_combat_fleets as f64 / st.combat_fleets.max(1) as f64;
        let mops_t = st.micro_ops_sum as f64 / st.turns_played.max(1) as f64;
        println!(
            "  Side {:<13} | Win {:.1}% ({}/{}, avg {:.1}t) | Yr30 Pop {:.0} Res {:.0} | EndCol {:.1} Tech {:.1} HullReq {:.1} UpSB {}",
            label,
            wr,
            st.wins,
            st.games,
            avg_win_t,
            y30_pop,
            y30_res,
            st.final_colonies_sum as f64 / g,
            st.tech_sum_total as f64 / g,
            st.max_hull_req_sum as f64 / g,
            st.upgraded_sb_total
        );
        println!(
            "    Hygiene/Combat   | Fleets/Col {:.2} | 1-ship {:.1}% | Micro/t {:.1} | K/D {}/{} | Sigs Pkt:{} Gate:{} Mine:{} RM:{} Steal:{} CA:{}",
            f_per_col,
            one_ship_pct,
            mops_t,
            st.ships_killed,
            st.ships_lost,
            st.sig_packets,
            st.sig_gates,
            st.sig_minelayers,
            st.sig_remote_mine,
            st.sig_steal,
            st.sig_ca_adj
        );
    }

    if matches!(suite, ArenaSuite::AllPrtRoyale) {
        println!("  PRT Signature Usage across {} seeds:", seeds);
        for prt in Prt::ALL {
            let active = prt_seeds_active.get(&prt).copied().unwrap_or(0);
            let tuple = prt_totals.get(&prt).copied().unwrap_or_default();
            println!(
                "    {:<4} | active {}/{} ({:.0}%) | totals pkt={} gate={} mine={} rm={} steal={} ca_adj={}",
                format!("{:?}", prt),
                active,
                seeds,
                100.0 * active as f64 / seeds.max(1) as f64,
                tuple.0,
                tuple.1,
                tuple.2,
                tuple.3,
                tuple.4,
                tuple.5
            );
        }
    }
}

fn merge_side(dst: &mut SideStats, src: &SideStats) {
    dst.games += src.games;
    dst.wins += src.wins;
    dst.win_turns_sum += src.win_turns_sum;
    dst.final_colonies_sum += src.final_colonies_sum;
    dst.final_pop_sum += src.final_pop_sum;
    dst.final_res_sum += src.final_res_sum;
    dst.yr30_pop_sum += src.yr30_pop_sum;
    dst.yr30_res_sum += src.yr30_res_sum;
    dst.yr30_samples += src.yr30_samples;
    dst.tech_sum_total += src.tech_sum_total;
    dst.max_hull_req_sum += src.max_hull_req_sum;
    dst.upgraded_sb_total += src.upgraded_sb_total;
    dst.active_fleets_sum += src.active_fleets_sum;
    dst.colony_turns += src.colony_turns;
    dst.combat_fleets += src.combat_fleets;
    dst.single_ship_combat_fleets += src.single_ship_combat_fleets;
    dst.micro_ops_sum += src.micro_ops_sum;
    dst.turns_played += src.turns_played;
    dst.ships_killed += src.ships_killed;
    dst.ships_lost += src.ships_lost;
    dst.sig_packets += src.sig_packets;
    dst.sig_gates += src.sig_gates;
    dst.sig_minelayers += src.sig_minelayers;
    dst.sig_remote_mine += src.sig_remote_mine;
    dst.sig_steal += src.sig_steal;
    dst.sig_ca_adj += src.sig_ca_adj;
}
