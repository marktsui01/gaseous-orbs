//! Plays bots natively, many games at once, and compares them with plain Expert on the same maps.
//! See `bots/README.md`.

use arena_core::{
    compute_house_ai_orders, evaluate_arena_game_over, mirrored_pair_score, normalized_margin,
    parse_stock_prt, prt_code, spawn_arena_universe, tier_pair_specs, validate_bot_state,
    validate_orders_strings, ArenaScorePoint, GameResultSummary, GauntletPairSpec, GauntletTier,
    SeatSpawnSpec,
};
use bot_kit::{house_orders, PlanFn, Turn};
use sim_core::galaxy::UniverseSize;
use sim_core::rules::compute_empire_turn_stats;
use sim_core::state::{AiDifficulty, EmpireId, EmpireOrders, EmpireTurnStats, Prt};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::BTreeMap;
use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

mod legacy;
use legacy::Frozen;

const TUNING_SEEDS: u64 = 1_000_000;
const FINAL_SEEDS: u64 = 9_000_000;
const MAX_TURNS: u32 = 500;
const CHECKPOINTS: [u32; 4] = [30, 60, 100, 150];

#[derive(Clone, Copy)]
struct Bot {
    name: &'static str,
    prt: Prt,
    brain: Brain,
}

#[derive(Clone, Copy)]
enum Brain {
    Native(PlanFn),
    Try([usize; 7]),
    /// Loaded once and kept for the whole run.
    Frozen(&'static Frozen),
}

const BOTS: [Bot; 6] = [
    Bot {
        name: "warcaster",
        prt: Prt::Wm,
        brain: Brain::Native(warcaster::plan),
    },
    Bot {
        name: "verdant",
        prt: Prt::Ca,
        brain: Brain::Native(verdant::plan),
    },
    Bot {
        name: "magpie",
        prt: Prt::Ss,
        brain: Brain::Native(magpie::plan),
    },
    Bot {
        name: "gatecrasher",
        prt: Prt::It,
        brain: Brain::Native(gatecrasher::plan),
    },
    Bot {
        name: "locust",
        prt: Prt::He,
        brain: Brain::Native(locust::plan),
    },
    Bot {
        name: "tripwire",
        prt: Prt::Sd,
        brain: Brain::Native(tripwire::plan),
    },
];

#[derive(Clone, Copy)]
enum Opponent {
    House(GauntletPairSpec),
    Bot(Bot),
}

/// One map, played twice with the seats swapped.
#[derive(Clone, Copy)]
struct Pairing {
    opp: Opponent,
    size: UniverseSize,
    stars: usize,
    seed: u64,
}

impl Pairing {
    fn label(&self) -> String {
        match self.opp {
            Opponent::House(s) => s.opp_label.to_string(),
            Opponent::Bot(b) => format!("{} ({:?})", b.name, self.size),
        }
    }
}

#[derive(Clone, Default)]
struct Game {
    summary: Option<GameResultSummary>,
    faults: u32,
    end: &'static str,
    checkpoints: Vec<Option<EmpireTurnStats>>,
}

/// Asks a bot for its turn. A panic or a rule break counts as a fault with no orders, as it would in
/// the arena.
fn bot_orders(bot: Bot, turn: &Turn, state: &mut Option<String>) -> Result<EmpireOrders, String> {
    let (orders, next) = match bot.brain {
        Brain::Native(plan) => catch_unwind(AssertUnwindSafe(|| plan(turn, state.as_deref())))
            .map_err(|_| "panic".to_string())?,
        Brain::Try([q, e, b, ferry, counter, forts, gates]) => {
            let mut p = bot_kit::house_profile(turn, AiDifficulty::Expert);
            p.attention = (q > 0).then_some(bot_kit::sim_ai::rhythm::Attention { busy: b, quiet: q, expansion: e });
            if ferry > 0 { p.breeder_ferry_threshold_pct = ferry as u8; }
            use bot_kit::sim_ai::ai_profile::DesignSkill as D;
            p.design_skill = [D::Basic, D::General, D::General, D::Counter, D::Counter][counter];
            p.lean_battleships = counter == 2 || counter == 3;
            p.frontier_forts = forts > 0; p.gate_routes = gates > 0;
            (bot_kit::orders_with_profile(turn, &p), None)
        }
        Brain::Frozen(f) => f.plan(turn, state.as_deref())?,
    };
    validate_orders_strings(&orders).map_err(|e| format!("{e:?}"))?;
    validate_bot_state(&next)?;
    *state = next;
    Ok(orders)
}

static STATS: Mutex<BTreeMap<&'static str, Vec<[u32; 9]>>> = Mutex::new(BTreeMap::new());
/// year, submitted, changed, then changed by kind: routes, fleet ops, build queues, battle plans, detonations, other
fn tally(name: &'static str, t: &Turn, o: &EmpireOrders) {
    let v = &t.view;
    let submitted = o.fleet_waypoints.len()
        + o.fleet_ops.len()
        + o.planet_queues.len()
        + o.fleet_battle_plans.len()
        + o.detonate_minefields.len()
        + o.fleet_repeat_orders.len()
        + o.fleet_renames.len()
        + o.planet_routes.len()
        + o.planet_packet_orders.len()
        + o.new_designs.len()
        + o.delete_designs.len()
        + usize::from(o.research_field.is_some())
        + usize::from(o.research_pct.is_some())
        + usize::from(o.next_research.is_some());
    let fl: BTreeMap<_, _> = v.owned_fleets.iter().map(|f| (f.id, f)).collect();
    let pl: BTreeMap<_, _> = v.owned_planets.iter().map(|p| (p.id, p)).collect();
    let routes = o
        .fleet_waypoints
        .iter()
        .filter(|(i, w)| fl.get(i).is_some_and(|f| f.waypoints != **w))
        .count();
    let queues = o
        .planet_queues
        .iter()
        .filter(|(i, q)| pl.get(i).is_some_and(|p| p.queue != **q))
        .count();
    let plans = o
        .fleet_battle_plans
        .iter()
        .filter(|(i, b)| fl.get(i).is_some_and(|f| f.battle_plan != **b))
        .count();
    let other = o
        .fleet_repeat_orders
        .iter()
        .filter(|(i, r)| fl.get(i).is_some_and(|f| f.repeat_orders != **r))
        .count()
        + o.planet_packet_orders
            .iter()
            .filter(|(i, (d, w))| {
                pl.get(i)
                    .is_some_and(|p| p.packet_dest != *d || (d.is_some() && p.packet_warp != *w))
            })
            .count()
        + o.new_designs.len()
        + o.delete_designs.len()
        + usize::from(
            o.research_field
                .is_some_and(|r| r != v.empire.research_field),
        )
        + usize::from(o.research_pct.is_some_and(|r| r != v.empire.research_pct));
    let k = [
        routes,
        o.fleet_ops.len(),
        queues,
        plans,
        o.detonate_minefields.len(),
        other,
    ];
    let changed: usize = k.iter().sum();
    let mut row = [0u32; 9];
    row[0] = t.turn_index;
    row[1] = submitted as u32;
    row[2] = changed as u32;
    for (i, x) in k.iter().enumerate() {
        row[3 + i] = *x as u32;
    }
    STATS.lock().unwrap().entry(name).or_default().push(row);
}
fn print_tally() {
    for (n, rows) in STATS.lock().unwrap().iter() {
        let q = |c: usize, lo: u32, hi: u32| {
            let mut x: Vec<u32> = rows
                .iter()
                .filter(|r| r[0] >= lo && r[0] < hi)
                .map(|r| r[c])
                .collect();
            x.sort();
            let l = x.len().max(1);
            let at = |f: f64| x.get(((l - 1) as f64 * f) as usize).copied().unwrap_or(0);
            format!(
                "mean {:.1} median {} p95 {} max {}",
                x.iter().sum::<u32>() as f64 / l as f64,
                at(0.5),
                at(0.95),
                at(1.0)
            )
        };
        println!(
            "ACT {n} turns {} CHANGED {} | SUBMITTED {}",
            rows.len(),
            q(2, 0, 9999),
            q(1, 0, 9999)
        );
        for (lo, hi) in [(0, 50), (50, 100), (100, 150), (150, 9999)] {
            println!("  {n} y{lo}+ changed {}", q(2, lo, hi));
        }
        let kinds: Vec<String> = ["routes", "ops", "queues", "plans", "deton", "other"]
            .iter()
            .enumerate()
            .map(|(i, k)| {
                format!(
                    "{k} {:.1}",
                    rows.iter().map(|r| r[3 + i]).sum::<u32>() as f64 / rows.len() as f64
                )
            })
            .collect();
        println!("  {n} mean by kind: {}", kinds.join(", "));
    }
}

fn play(bot: Bot, p: &Pairing, seat: usize) -> Game {
    let me: EmpireId = if seat == 0 { 1 } else { 2 };
    let them: EmpireId = 3 - me;
    let (opp_prt, opp_diff, opp_cheese) = match p.opp {
        Opponent::House(s) => (s.opp_prt, s.opp_difficulty, s.opp_cheese),
        Opponent::Bot(b) => (b.prt, AiDifficulty::Standard, None),
    };
    let size = format!("{:?}", p.size).to_lowercase();
    let mut u = spawn_arena_universe(
        p.seed,
        p.stars,
        &size,
        SeatSpawnSpec {
            empire_id: me,
            name: bot.name,
            prt: bot.prt,
            difficulty: AiDifficulty::Standard,
            cheese: None,
        },
        SeatSpawnSpec {
            empire_id: them,
            name: "Opponent",
            prt: opp_prt,
            difficulty: opp_diff,
            cheese: opp_cheese,
        },
    );
    let mut states: [Option<String>; 2] = [None, None];
    let mut faults = [0u32; 2];
    let mut in_a_row = [0u32; 2];
    let mut curve = vec![ArenaScorePoint {
        year: u.year,
        stats: compute_empire_turn_stats(&u),
    }];
    let (winner, s1, s2, end) = loop {
        let mut all = BTreeMap::new();
        let mut players = vec![(0usize, me, bot)];
        if let Opponent::Bot(b) = p.opp {
            players.push((1, them, b));
        }
        for (i, eid, b) in players {
            let turn = Turn {
                turn_index: u.year.saturating_sub(2400),
                view: build_player_view(&u, eid).expect("view"),
            };
            match bot_orders(b, &turn, &mut states[i]) {
                Ok(o) => {
                    in_a_row[i] = 0;
                    if i == 0 {
                        tally(b.name, &turn, &o);
                    }
                    all.insert(eid, o);
                }
                Err(e) => {
                    faults[i] += 1;
                    in_a_row[i] += 1;
                    eprintln!("FAULT {} year {}: {e}", b.name, u.year);
                    all.insert(eid, EmpireOrders::default());
                }
            }
        }
        if let Opponent::House(s) = p.opp {
            let cheese = s.opp_cheese.map(|c| format!("{c:?}"));
            let orders = compute_house_ai_orders(
                &u,
                p.seed,
                them,
                prt_code(s.opp_prt),
                Some(&format!("{:?}", s.opp_difficulty)),
                cheese.as_deref(),
            )
            .expect("house orders");
            all.insert(them, orders);
        }
        if std::env::var("BASES").is_ok() && [2480, 2510, 2540].contains(&u.year) {
            let e = &u.empires[&me];
            for d in &e.designs {
                let ps: Vec<_> = u.planets.iter().filter(|p| p.owner == Some(me) && p.starbase == Some(d.id)).collect();
                if ps.is_empty() { continue }
                let st = sim_core::rules::compute_design_stats_for_race(d, &e.tech, &e.race);
                let n = ps.len() as u32;
                let m = ps.iter().fold([0u32; 3], |a, p| [a[0] + p.surface.ironium, a[1] + p.surface.boranium, a[2] + p.surface.germanium]);
                println!("B {} n{} {:?} arm{} sh{} wpn{:?} cost {:?} slots {:?} | avg surface {:?} res {}", u.year - 2400, n, d.hull, st.armor, st.shields, st.weapons.iter().map(|w| (w.count, w.damage_per_shot, w.range)).collect::<Vec<_>>(), st.cost, d.slots.iter().map(|s| (s.component, s.count)).collect::<Vec<_>>(), m.map(|x| x / n), ps.iter().map(|p| sim_core::rules::planet_gross_resources(p, e)).sum::<u32>() / n);
            }
            let mut w: Vec<_> = u.fleets.values().filter(|f| f.owner == them).flat_map(|f| f.ships.iter().map(|(d, c)| (*d, *c))).collect();
            w.sort();
            let o = &u.empires[&them];
            for d in &o.designs {
                let c: u32 = w.iter().filter(|x| x.0 == d.id).map(|x| x.1).sum();
                let st = sim_core::rules::compute_design_stats_for_race(d, &o.tech, &o.race);
                if c > 4 && st.is_armed() { println!("E {} x{} {:?} arm{} sh{} wpn{:?} biggest {}", u.year - 2400, c, d.hull, st.armor, st.shields, st.weapons.iter().map(|w| (w.count, w.damage_per_shot, w.range)).collect::<Vec<_>>(), u.fleets.values().filter(|f| f.owner == them).map(|f| f.ships.get(&d.id).copied().unwrap_or(0)).max().unwrap()); }
            }
        }
        if std::env::var("FLOW").is_ok() && u.year % 5 == 2 {
            let e = &u.empires[&me];
            let mut t = [0u64; 12];
            for p in u.planets.iter().filter(|p| p.owner == Some(me)) {
                let q = all[&me].planet_queues.get(&p.id).unwrap_or(&p.queue);
                let r = sim_core::rules::planet_gross_resources(p, e) as u64;
                let big = p.starbase.and_then(|s| e.designs.iter().find(|d| d.id == s)).is_some_and(|d| sim_core::rules::hull_spec(d.hull).dock_capacity.is_none());
                let kind = match q.first().map(|i| i.kind) { None => 0, Some(sim_core::state::QueueItemKind::Ship(id)) => if e.designs.iter().find(|d| d.id == id).is_some_and(|d| sim_core::rules::compute_design_stats_for_race(d, &e.tech, &e.race).is_armed()) { 1 } else { 2 }, Some(sim_core::state::QueueItemKind::Starbase(_)) => 3, Some(sim_core::state::QueueItemKind::MineralAlchemy) => 4, Some(k) if format!("{k:?}").contains("Packet") => 5, _ => 6 };
                t[0] += r; t[1 + kind] += r;
                if big { t[8] += r; if kind == 0 { t[9] += r } t[10] += p.surface.ironium as u64 } else { t[11] += p.surface.ironium as u64 }
            }
            println!("F {} {} {}", u.year - 2400, e.research_pct, t.map(|x| x.to_string()).join(" "));
        }
        let before: Vec<_> = if std::env::var("LOSS").is_ok() { u.planets.iter().filter(|p| p.owner == Some(me)).map(|p| (p.id, p.population, p.starbase)).collect() } else { vec![] };
        resolve_turn(&mut u, &all);
        for (id, pop, sb) in before {
            let p = u.planets.iter().find(|p| p.id == id).unwrap();
            if p.owner != Some(me) {
                let e = &u.empires[&me];
                let hab = sim_core::rules::planet_habitability(p.env, &e.race);
                let hull = sb.and_then(|s| e.designs.iter().find(|d| d.id == s)).map(|d| format!("{:?}{}", d.hull, if d.slots.is_empty() { "-bare" } else { "" })).unwrap_or("none".into());
                let foe = u.fleets.values().any(|f| f.owner == them && (f.x - p.x).hypot(f.y - p.y) < 1.0);
                println!("L {} {} {} {} {} {}", u.year - 2400, pop, hab, hull, if foe { "foe" } else { "nofoe" }, if p.owner.is_some() { "taken" } else { "gone" });
            }
        }
        if std::env::var("PROBE").is_ok() && (u.year % 10 == 0) {
            use sim_core::rules::*;
            let e = &u.empires[&me];
            let ps: Vec<_> = u.planets.iter().filter(|p| p.owner == Some(me)).collect();
            let pop: u64 = ps.iter().map(|p| p.population as u64).sum();
            let cap: u64 = ps.iter().map(|p| planet_max_pop(p, e) as u64).sum();
            let hab: i64 = ps.iter().map(|p| planet_habitability(p.env, &e.race) as i64).sum();
            let over = |x: u64| ps.iter().filter(|p| (p.population as u64) * 100 >= x * planet_max_pop(p, e).max(1) as u64).count();
            let small = ps.iter().filter(|p| p.population < 60_000).count();
            let hull = |h: sim_core::state::HullId| ps.iter().filter(|p| p.starbase.is_some_and(|s| e.designs.iter().any(|d| d.id == s && d.hull == h))).count();
            use sim_core::state::HullId as H;
            let m = ps.iter().fold([0u64; 3], |a, p| [a[0] + p.surface.ironium as u64, a[1] + p.surface.boranium as u64, a[2] + p.surface.germanium as u64]);
            let miners: u32 = u.fleets.values().filter(|f| f.owner == me).flat_map(|f| f.ships.iter()).filter_map(|(id, c)| e.designs.iter().find(|d| d.id == *id).map(|d| compute_design_stats_for_race(d, &e.tech, &e.race).mining_rate * c)).sum();
            let free = u.planets.iter().filter(|p| p.owner.is_none()).count();
            let freegood = u.planets.iter().filter(|p| p.owner.is_none() && planet_habitability(p.env, &e.race) > 0).count();
            let cols = u.fleets.values().filter(|f| f.owner == me).map(|f| f.cargo_colonists as u64).sum::<u64>();
            let ql = ps.iter().filter(|p| p.queue.is_empty()).count();
            let res: u32 = ps.iter().map(|p| planet_gross_resources(p, e)).sum();
            println!("P {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}", u.year - 2400, ps.len(), pop / 1000, cap / 1000, hab / ps.len().max(1) as i64, over(25), over(50), small, res, e.tech.energy, e.tech.weapons, e.tech.construction, hull(H::OrbitalFort), hull(H::SpaceDock), hull(H::OrbitalStarbase), hull(H::UltraStation), hull(H::DeathStar), m[0], m[1], m[2], miners, free, freegood, cols / 1000, ql);
        }
        curve.push(ArenaScorePoint {
            year: u.year,
            stats: compute_empire_turn_stats(&u),
        });
        if let Some(i) = (0..2).find(|&i| in_a_row[i] >= 5) {
            break (Some(if i == 0 { them } else { me }), 0, 0, "forfeit");
        }
        if let Some((w, a, b)) = evaluate_arena_game_over(&u, MAX_TURNS, &curve) {
            let owners = |e| u.planets.iter().any(|pl| pl.owner == Some(e));
            let end = if !owners(1) || !owners(2) {
                "elim"
            } else if arena_core::resource_dominance_winner(&curve).is_some() {
                "10x"
            } else {
                "cap"
            };
            break (w, a, b, end);
        }
    };
    let stats_at = |t: u32| {
        curve
            .get(t as usize)
            .and_then(|c| c.stats.iter().find(|s| s.empire_id == me).cloned())
    };
    let (mine, theirs) = if me == 1 { (s1, s2) } else { (s2, s1) };
    Game {
        summary: Some(GameResultSummary {
            game_index: seat,
            pair_index: 0,
            bot_empire_id: me,
            opp_prt: prt_code(opp_prt).to_string(),
            opp_label: p.label(),
            map_size: size,
            winner_empire: winner,
            bot_score: mine,
            opp_score: theirs,
            final_year: u.year,
            bot_planets: 0,
            opp_planets: 0,
            fault_count: faults[0],
            forfeited: end == "forfeit",
        }),
        faults: faults[0],
        end,
        checkpoints: CHECKPOINTS.iter().map(|&t| stats_at(t)).collect(),
    }
}

/// Plays every pairing for every contender. Result is indexed `[contender][pairing][seat]`.
fn play_all(contenders: &[Bot], pairings: &[Pairing], threads: usize) -> Vec<Vec<[Game; 2]>> {
    let jobs: Vec<(usize, usize, usize)> = (0..pairings.len())
        .flat_map(|p| (0..contenders.len()).flat_map(move |c| [(c, p, 0), (c, p, 1)]))
        .collect();
    let next = AtomicUsize::new(0);
    let blank = vec![vec![<[Game; 2]>::default(); pairings.len()]; contenders.len()];
    let results = Mutex::new(blank);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(&(c, p, seat)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let g = play(contenders[c], &pairings[p], seat);
                    results.lock().unwrap()[c][p][seat] = g;
                }
            });
        }
    });
    results.into_inner().unwrap()
}

fn pair_score(g: &[Game; 2]) -> f64 {
    mirrored_pair_score(
        g[0].summary.as_ref().unwrap(),
        g[1].summary.as_ref().unwrap(),
    )
}

fn pair_margin(g: &[Game; 2]) -> f64 {
    g.iter()
        .map(|g| {
            let s = g.summary.as_ref().unwrap();
            normalized_margin(s.bot_score, s.opp_score)
        })
        .sum::<f64>()
        / 2.0
}

fn mean_se(xs: &[f64]) -> (f64, f64) {
    let n = xs.len() as f64;
    let m = xs.iter().sum::<f64>() / n;
    let var = xs.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    (m, (var / n).sqrt())
}

fn report(names: &[&str], pairings: &[Pairing], res: &[Vec<[Game; 2]>]) {
    let mut by_opp: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, p) in pairings.iter().enumerate() {
        by_opp.entry(p.label()).or_default().push(i);
    }
    println!(
        "{:<26}{}",
        "pair score, %",
        names.iter().map(|n| format!("{n:>14}")).collect::<String>()
    );
    for (opp, idx) in &by_opp {
        print!("{opp:<26}");
        for r in res {
            let xs: Vec<f64> = idx.iter().map(|&i| pair_score(&r[i]) * 100.0).collect();
            print!("{:>14.0}", mean_se(&xs).0);
        }
        println!();
    }
    for (n, r) in names.iter().zip(res) {
        let (m, se) = mean_se(&r.iter().map(|g| pair_score(g) * 100.0).collect::<Vec<_>>());
        let (mm, _) = mean_se(&r.iter().map(pair_margin).collect::<Vec<_>>());
        let games: Vec<&Game> = r.iter().flatten().collect();
        let ends = |e: &str| games.iter().filter(|g| g.end == e).count();
        println!(
            "TOTAL {n}: {m:.1}% +- {se:.1} over {} pairs | margin {mm:+.3} | ends: {} elim, {} 10x, {} cap, {} forfeit | faults {}",
            r.len(), ends("elim"), ends("10x"), ends("cap"), ends("forfeit"),
            games.iter().map(|g| g.faults).sum::<u32>()
        );
    }
    if let [a, b] = res {
        let d = |f: fn(&[Game; 2]) -> f64| {
            mean_se(
                &a.iter()
                    .zip(b)
                    .map(|(x, y)| f(x) - f(y))
                    .collect::<Vec<_>>(),
            )
        };
        let (s, se) = d(pair_score);
        let (m, me) = d(pair_margin);
        println!(
            "GAIN {} over {}, same maps: {:+.1} +- {:.1} points | margin {m:+.3} +- {me:.3}",
            names[0],
            names[1],
            s * 100.0,
            se * 100.0
        );
    }
    println!("\nplay style, averages of games still running at that year");
    println!(
        "{:<14}{:>6}{:>9}{:>9}{:>9}{:>10}{:>7}{:>8}{:>8}{:>9}",
        "", "year", "planets", "bases", "pop k", "resource", "tech", "unarmed", "escort", "capital"
    );
    for (n, r) in names.iter().zip(res) {
        for (k, year) in CHECKPOINTS.iter().enumerate() {
            let st: Vec<&EmpireTurnStats> = r
                .iter()
                .flatten()
                .filter_map(|g| g.checkpoints[k].as_ref())
                .collect();
            if st.is_empty() {
                continue;
            }
            let avg = |f: fn(&EmpireTurnStats) -> f64| {
                st.iter().map(|s| f(s)).sum::<f64>() / st.len() as f64
            };
            println!(
                "{n:<14}{year:>6}{:>9.1}{:>9.1}{:>9.0}{:>10.0}{:>7.1}{:>8.1}{:>8.1}{:>9.1}",
                avg(|s| s.planets.into()),
                avg(|s| s.starbases.into()),
                avg(|s| s.population as f64 / 1000.0),
                avg(|s| s.annual_resources.into()),
                avg(|s| s.tech_levels.into()),
                avg(|s| s.unarmed_ships.into()),
                avg(|s| s.escort_ships.into()),
                avg(|s| s.capital_ships.into())
            );
        }
    }
}

fn house_pairings(suite: &str, reps: u64, base: u64) -> Vec<Pairing> {
    let mut specs = Vec::new();
    if matches!(suite, "platinum" | "all") {
        specs.extend(tier_pair_specs(GauntletTier::Platinum));
    }
    if matches!(suite, "gold" | "all") {
        specs.extend(tier_pair_specs(GauntletTier::Gold));
    }
    assert!(
        !specs.is_empty(),
        "unknown suite '{suite}': use platinum, gold or all"
    );
    (0..reps)
        .flat_map(|r| {
            specs
                .iter()
                .enumerate()
                .map(move |(i, s)| Pairing {
                    opp: Opponent::House(*s),
                    size: s.map_size,
                    stars: s.num_planets,
                    seed: base + r * 100 + i as u64,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn bot_pairings(opponents: &[Bot], reps: u64, base: u64) -> Vec<Pairing> {
    let maps = [(UniverseSize::Small, 96), (UniverseSize::Medium, 160)];
    (0..reps)
        .flat_map(|r| {
            opponents
                .iter()
                .enumerate()
                .flat_map(move |(i, b)| {
                    maps.iter()
                        .enumerate()
                        .map(move |(m, &(size, stars))| Pairing {
                            opp: Opponent::Bot(*b),
                            size,
                            stars,
                            seed: base + 50_000 + r * 100 + (i * 2 + m) as u64,
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// One of our bots by name, or a house AI as `<id>:<race>`.
fn find_bot(name: &str) -> Result<Bot, String> {
    let Some((id, race)) = name.split_once(':') else {
        return BOTS
            .iter()
            .find(|b| b.name == name)
            .copied()
            .ok_or_else(|| format!("unknown bot '{name}'"));
    };
    let prt = parse_stock_prt(race).ok_or_else(|| format!("unknown race '{race}'"))?;
    let brain = match id {
        "easy" => Brain::Native(|t, _| (house_orders(t, AiDifficulty::Easy), None)),
        "standard" => Brain::Native(|t, _| (house_orders(t, AiDifficulty::Standard), None)),
        "hard" => Brain::Native(|t, _| (house_orders(t, AiDifficulty::Hard), None)),
        "expert" => Brain::Native(bot_kit::plan_expert),
        t if t.starts_with("try-") => {
            let v: Vec<usize> = t[4..].split('-').map(|x| x.parse().unwrap()).collect();
            Brain::Try([v[0], v[1], v[2], v[3], v[4], v[5], v[6]])
        }
        _ => Brain::Frozen(Box::leak(Box::new(Frozen::load(id)?))),
    };
    Ok(Bot {
        name: Box::leak(name.to_string().into_boxed_str()),
        prt,
        brain,
    })
}

const USAGE: &str = "Usage:
  lab score <bot> [--suite platinum|gold|all] [--reps N]   bot and plain Expert on the same maps
  lab duel <bot> <bot> [--reps N]                          small and medium map per rep
  lab league [--reps N]                                    every bot against every other
A <bot> can also be a house AI of any race: easy:wm, standard:wm, hard:wm or expert:wm for today's, or
a frozen one from legacy/manifest.json, such as expert-2026-12:wm.
Options: --final (seeds kept for the final check), --threads N, --no-expert";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |k: &str| args.windows(2).find(|w| w[0] == k).map(|w| w[1].as_str());
    let num = |k: &str, d: usize| flag(k).map_or(d, |v| v.parse().expect("number"));
    let has = |k: &str| args.iter().any(|a| a == k);
    let bot = |i: usize| -> Bot {
        let name = args.get(i).map_or("", String::as_str);
        find_bot(name).unwrap_or_else(|e| {
            eprintln!("{e}\n\n{USAGE}");
            std::process::exit(1);
        })
    };
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let threads = num("--threads", cores);
    let base = if has("--final") {
        FINAL_SEEDS
    } else {
        TUNING_SEEDS
    };

    // One lab run at a time on this machine, so parallel agents queue instead of slowing each other.
    let lock = File::create(std::env::temp_dir().join("bots-lab.lock")).expect("lock file");
    lock.lock().expect("lock");
    let start = std::time::Instant::now();
    match args.first().map(String::as_str) {
        Some("score") => {
            let b = bot(1);
            let pairings = house_pairings(
                flag("--suite").unwrap_or("platinum"),
                num("--reps", 4) as u64,
                base,
            );
            let mut who = vec![b];
            if !has("--no-expert") {
                who.push(Bot {
                    name: "expert",
                    prt: b.prt,
                    brain: Brain::Native(bot_kit::plan_expert),
                });
            }
            let names: Vec<&str> = who.iter().map(|b| b.name).collect();
            report(&names, &pairings, &play_all(&who, &pairings, threads));
        }
        Some("duel") => {
            let (a, b) = (bot(1), bot(2));
            let pairings = bot_pairings(&[b], num("--reps", 10) as u64, base);
            report(&[a.name], &pairings, &play_all(&[a], &pairings, threads));
        }
        Some("league") => {
            let reps = num("--reps", 4) as u64;
            println!(
                "row's pair score against column, %\n{:<14}{}",
                "",
                BOTS.iter()
                    .map(|b| format!("{:>13}", b.name))
                    .collect::<String>()
            );
            let mut table = vec![vec![f64::NAN; BOTS.len()]; BOTS.len()];
            for i in 0..BOTS.len() - 1 {
                let pairings = bot_pairings(&BOTS[i + 1..], reps, base + 1_000 * i as u64);
                let res = play_all(&[BOTS[i]], &pairings, threads);
                for j in i + 1..BOTS.len() {
                    let xs: Vec<f64> = pairings
                        .iter()
                        .zip(&res[0])
                        .filter(
                            |(p, _)| matches!(p.opp, Opponent::Bot(b) if b.name == BOTS[j].name),
                        )
                        .map(|(_, g)| pair_score(g) * 100.0)
                        .collect();
                    table[i][j] = mean_se(&xs).0;
                    table[j][i] = 100.0 - table[i][j];
                }
            }
            for (b, row) in BOTS.iter().zip(&table) {
                let cells: String = row
                    .iter()
                    .map(|v| {
                        if v.is_nan() {
                            format!("{:>13}", "-")
                        } else {
                            format!("{v:>13.0}")
                        }
                    })
                    .collect();
                let avg = row.iter().filter(|v| !v.is_nan()).sum::<f64>() / (BOTS.len() - 1) as f64;
                println!("{:<14}{cells}   avg {avg:.0}", b.name);
            }
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(1);
        }
    }
    print_tally();
    eprintln!("({:.0}s)", start.elapsed().as_secs_f64());
}
