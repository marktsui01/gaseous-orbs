//! Plays bots natively, many games at once, and compares them with plain Expert on the same maps.
//! See `bots/README.md`.

use arena_core::{
    compute_house_ai_orders, evaluate_arena_game_over, mirrored_pair_score, normalized_margin,
    prt_code, spawn_arena_universe, tier_pair_specs, validate_bot_state, validate_orders_strings,
    ArenaScorePoint, GameResultSummary, GauntletPairSpec, GauntletTier, SeatSpawnSpec,
};
use bot_kit::{PlanFn, Turn};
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

const TUNING_SEEDS: u64 = 1_000_000;
const FINAL_SEEDS: u64 = 9_000_000;
const MAX_TURNS: u32 = 500;
const CHECKPOINTS: [u32; 4] = [30, 60, 100, 150];

#[derive(Clone, Copy)]
struct Bot {
    name: &'static str,
    prt: Prt,
    plan: PlanFn,
    set: &'static [(&'static str, f64)],
}

const BOTS: [Bot; 6] = [
    Bot {
        name: "warcaster",
        prt: Prt::Wm,
        plan: warcaster::plan,
        set: &[],
    },
    Bot {
        name: "verdant",
        prt: Prt::Ca,
        plan: verdant::plan,
        set: &[],
    },
    Bot {
        name: "magpie",
        prt: Prt::Ss,
        plan: magpie::plan,
        set: &[],
    },
    Bot {
        name: "gatecrasher",
        prt: Prt::It,
        plan: gatecrasher::plan,
        set: &[],
    },
    Bot {
        name: "locust",
        prt: Prt::He,
        plan: locust::plan,
        set: &[],
    },
    Bot {
        name: "tripwire",
        prt: Prt::Sd,
        plan: tripwire::plan,
        set: &[],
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
fn bot_orders(bot: Bot, turn: &Turn, state: &mut Option<String>, bank: &mut usize) -> Result<EmpireOrders, String> {
    bot_kit::SETTINGS.with(|s| *s.borrow_mut() = bot.set.to_vec());
    bot_kit::sim_ai::ai_t4::PROBE.set(bot_kit::knob("PROBE", 0.0) > 0.0);
    let (orders, next) = catch_unwind(AssertUnwindSafe(|| (bot.plan)(turn, state.as_deref())))
        .map_err(|_| "panic".to_string())?;
    validate_orders_strings(&orders).map_err(|e| format!("{e:?}"))?;
    validate_bot_state(&next)?;
    *state = next;
    let cap = bot_kit::knob("CAP", 0.0) as usize;
    // AVG actions are earned each year; unused ones are saved for busy years, up to BURST.
    let avg = bot_kit::knob("AVG", 0.0) as usize;
    if avg > 0 {
        *bank = (*bank + avg).min(bot_kit::knob("BURST", 150.0) as usize);
        let (kept, used) = cap_orders(turn, orders, *bank);
        *bank -= used;
        return Ok(kept);
    }
    // One busy year in every CYCLE, with CAP actions in the years between.
    let cycle = bot_kit::knob("CYCLE", 0.0) as u32;
    let busy = cycle > 0 && turn.turn_index.is_multiple_of(cycle);
    let cap = if busy { bot_kit::knob("BUSY", 100.0) as usize } else { cap };
    Ok(if cap > 0 { cap_orders(turn, orders, cap).0 } else { orders })
}

/// Keeps at most `cap` changes, as a player short of time would. Designs and research come first, then
/// turns are shared between warships, other ships, build queues, detonations and packets. The bot is
/// not told what was dropped; it usually asks again next year.
fn cap_orders(t: &Turn, o: EmpireOrders, cap: usize) -> (EmpireOrders, usize) {
    use bot_kit::sim_core::state::{FleetOp, PlanetId, FleetId, MinefieldId};
    let v = &t.view;
    let mut out = EmpireOrders { next_research: o.next_research.clone(), planet_routes: o.planet_routes.clone(), ..EmpireOrders::default() };
    let mut left = cap;
    if o.research_field.is_some_and(|r| r != v.empire.research_field) && left > 0 { out.research_field = o.research_field; left -= 1; }
    if o.research_pct.is_some_and(|r| r != v.empire.research_pct) && left > 0 { out.research_pct = o.research_pct; left -= 1; }
    for d in &o.delete_designs { if left > 0 { out.delete_designs.push(*d); left -= 1; } }
    for d in &o.new_designs { if left > 0 { out.new_designs.push(d.clone()); left -= 1; } }
    let mix = |id: u32| id.wrapping_mul(2_654_435_761) ^ t.turn_index.wrapping_mul(40_503).rotate_left(id % 31);
    enum Unit { Fleet(FleetId, Vec<usize>), Queue(PlanetId), Boom(MinefieldId), Packet(PlanetId) }
    let mut ops: BTreeMap<FleetId, Vec<usize>> = BTreeMap::new();
    for (i, op) in o.fleet_ops.iter().enumerate() {
        let id = match op {
            FleetOp::Merge { source_fleet_id, .. } | FleetOp::Split { source_fleet_id, .. } | FleetOp::TransferFuel { source_fleet_id, .. } => *source_fleet_id,
            FleetOp::TransferCargo { fleet_id, .. } | FleetOp::TransferSalvage { fleet_id, .. } => *fleet_id,
        };
        ops.entry(id).or_default().push(i);
    }
    let armed: std::collections::BTreeSet<u32> = v.empire.designs.iter().filter(|d| {
        let st = bot_kit::sim_core::rules::compute_design_stats_for_race(d, &v.empire.tech, &v.empire.race);
        st.is_armed() || st.bomb_power + st.bomb_smart_pop > 0
    }).map(|d| d.id).collect();
    // (sort key, cost, unit), one list per kind of work
    let mut lists: [Vec<((bool, i64, u32), usize, Unit)>; 5] = Default::default();
    for f in &v.owned_fleets {
        let mine = ops.remove(&f.id).unwrap_or_default();
        let cost = mine.len()
            + usize::from(o.fleet_waypoints.get(&f.id).is_some_and(|w| *w != f.waypoints))
            + usize::from(o.fleet_battle_plans.get(&f.id).is_some_and(|b| *b != f.battle_plan))
            + usize::from(o.fleet_repeat_orders.get(&f.id).is_some_and(|r| *r != f.repeat_orders));
        if cost == 0 { continue }
        let war = f.ships.keys().any(|d| armed.contains(d));
        let key = (!f.waypoints.is_empty(), -i64::from(f.total_ships()), mix(f.id));
        lists[usize::from(!war)].push((key, cost, Unit::Fleet(f.id, mine)));
    }
    for p in &v.owned_planets {
        if o.planet_queues.get(&p.id).is_some_and(|q| *q != p.queue) {
            lists[2].push(((!p.queue.is_empty(), -i64::from(p.factories / 25), mix(p.id)), 1, Unit::Queue(p.id)));
        }
        if o.planet_packet_orders.get(&p.id).is_some_and(|(d, w)| p.packet_dest != *d || (d.is_some() && p.packet_warp != *w)) {
            lists[4].push(((false, 0, mix(p.id)), 1, Unit::Packet(p.id)));
        }
    }
    for m in &o.detonate_minefields { lists[3].push(((false, 0, mix(*m)), 1, Unit::Boom(*m))); }
    for l in &mut lists { l.sort_by(|a, b| b.0.cmp(&a.0)); }
    let mut keep = Vec::new();
    while left > 0 && lists.iter().any(|l| !l.is_empty()) {
        for l in &mut lists {
            let Some((_, cost, unit)) = l.pop() else { continue };
            if cost > left { continue }
            left -= cost;
            match unit {
                Unit::Fleet(id, mine) => {
                    keep.extend(mine);
                    if let Some(w) = o.fleet_waypoints.get(&id) { out.fleet_waypoints.insert(id, w.clone()); }
                    if let Some(b) = o.fleet_battle_plans.get(&id) { out.fleet_battle_plans.insert(id, b.clone()); }
                    if let Some(r) = o.fleet_repeat_orders.get(&id) { out.fleet_repeat_orders.insert(id, *r); }
                }
                Unit::Queue(id) => { out.planet_queues.insert(id, o.planet_queues[&id].clone()); }
                Unit::Boom(id) => { out.detonate_minefields.insert(id); }
                Unit::Packet(id) => { out.planet_packet_orders.insert(id, o.planet_packet_orders[&id]); }
            }
        }
    }
    keep.sort_unstable();
    out.fleet_ops = keep.into_iter().map(|i| o.fleet_ops[i].clone()).collect();
    (out, cap - left)
}

/// Bot's starbases over all games: years, base-years, bases lost, planets lost with them, invasions and bombings blocked, battles, planet-years.
static FORTS: Mutex<[f64; 10]> = Mutex::new([0.0; 10]);
static STATS: Mutex<BTreeMap<&'static str, Vec<[u32; 9]>>> = Mutex::new(BTreeMap::new());
/// year, submitted, changed, then changed by kind: routes, fleet ops, build queues, battle plans, detonations, other
fn tally(name: &'static str, t: &Turn, o: &EmpireOrders) {
    let v = &t.view;
    let submitted = o.fleet_waypoints.len() + o.fleet_ops.len() + o.planet_queues.len() + o.fleet_battle_plans.len()
        + o.detonate_minefields.len() + o.fleet_repeat_orders.len() + o.fleet_renames.len() + o.planet_routes.len()
        + o.planet_packet_orders.len() + o.new_designs.len() + o.delete_designs.len()
        + usize::from(o.research_field.is_some()) + usize::from(o.research_pct.is_some()) + usize::from(o.next_research.is_some());
    let fl: BTreeMap<_, _> = v.owned_fleets.iter().map(|f| (f.id, f)).collect();
    let pl: BTreeMap<_, _> = v.owned_planets.iter().map(|p| (p.id, p)).collect();
    let routes = o.fleet_waypoints.iter().filter(|(i, w)| fl.get(i).is_some_and(|f| f.waypoints != **w)).count();
    let queues = o.planet_queues.iter().filter(|(i, q)| pl.get(i).is_some_and(|p| p.queue != **q)).count();
    let plans = o.fleet_battle_plans.iter().filter(|(i, b)| fl.get(i).is_some_and(|f| f.battle_plan != **b)).count();
    let other = o.fleet_repeat_orders.iter().filter(|(i, r)| fl.get(i).is_some_and(|f| f.repeat_orders != **r)).count()
        + o.planet_packet_orders.iter().filter(|(i, (d, w))| pl.get(i).is_some_and(|p| p.packet_dest != *d || (d.is_some() && p.packet_warp != *w))).count()
        + o.new_designs.len() + o.delete_designs.len()
        + usize::from(o.research_field.is_some_and(|r| r != v.empire.research_field))
        + usize::from(o.research_pct.is_some_and(|r| r != v.empire.research_pct));
    let k = [routes, o.fleet_ops.len(), queues, plans, o.detonate_minefields.len(), other];
    let changed: usize = k.iter().sum();
    let mut row = [0u32; 9];
    row[0] = t.turn_index; row[1] = submitted as u32; row[2] = changed as u32;
    for (i, x) in k.iter().enumerate() { row[3 + i] = *x as u32; }
    STATS.lock().unwrap().entry(name).or_default().push(row);
}
fn print_tally() {
    for (n, rows) in STATS.lock().unwrap().iter() {
        let q = |c: usize, lo: u32, hi: u32| { let mut x: Vec<u32> = rows.iter().filter(|r| r[0] >= lo && r[0] < hi).map(|r| r[c]).collect(); x.sort(); let l = x.len().max(1);
            let at = |f: f64| x.get(((l - 1) as f64 * f) as usize).copied().unwrap_or(0);
            format!("mean {:.1} median {} p95 {} max {}", x.iter().sum::<u32>() as f64 / l as f64, at(0.5), at(0.95), at(1.0)) };
        println!("ACT {n} turns {} CHANGED {} | SUBMITTED {}", rows.len(), q(2, 0, 9999), q(1, 0, 9999));
        for (lo, hi) in [(0, 50), (50, 100), (100, 150), (150, 9999)] { println!("  {n} y{lo}+ changed {}", q(2, lo, hi)); }
        let kinds: Vec<String> = ["routes", "ops", "queues", "plans", "deton", "other"].iter().enumerate().map(|(i, k)| format!("{k} {:.1}", rows.iter().map(|r| r[3 + i]).sum::<u32>() as f64 / rows.len() as f64)).collect();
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
    let mut banks = [0usize; 2];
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
            match bot_orders(b, &turn, &mut states[i], &mut banks[i]) {
                Ok(o) => {
                    in_a_row[i] = 0;
                    if i == 0 { tally(b.name, &turn, &o); }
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
            bot_kit::sim_ai::ai_t4::PROBE.set(std::env::var("HOUSE_PROBE").is_ok());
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
        let before: Vec<bool> = u.planets.iter().map(|p| p.owner == Some(me) && p.starbase.is_some()).collect();
        resolve_turn(&mut u, &all);
        {
            use bot_kit::sim_core::state::TurnEvent as E;
            let mut c = FORTS.lock().unwrap();
            c[0] += 1.0;
            for (p, was) in u.planets.iter().zip(&before) {
                c[1] += f64::from(u8::from(*was));
                c[2] += f64::from(u8::from(*was && p.starbase.is_none()));
                c[3] += f64::from(u8::from(*was && p.owner != Some(me)));
                c[9] += f64::from(u8::from(p.owner == Some(me)));
            }
            for ev in u.turn_logs.get(&them).into_iter().flatten() {
                let t = format!("{ev:?}");
                if let E::InvasionBlocked { by_starbase: true, .. } = ev { c[4] += 1.0; }
                if t.starts_with("BombardFailed") && t.contains("StarbaseBlocks") { c[5] += 1.0; }
            }
            for r in &u.replays {
                let base = r.initial_stacks.iter().filter(|s| s.empire_id == me && bot_kit::sim_core::rules::hull_spec(s.design.hull).is_starbase).count();
                if base > 0 { c[6] += 1.0; }
            }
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

const USAGE: &str = "Usage:
  lab score <bot> [--suite platinum|gold|all] [--reps N]   bot and plain Expert on the same maps
  lab duel <bot> <bot> [--reps N]                          small and medium map per rep
  lab league [--reps N]                                    every bot against every other
Options: --final (seeds kept for the final check), --threads N, --no-expert";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |k: &str| args.windows(2).find(|w| w[0] == k).map(|w| w[1].as_str());
    let num = |k: &str, d: usize| flag(k).map_or(d, |v| v.parse().expect("number"));
    let has = |k: &str| args.iter().any(|a| a == k);
    let settings = |k: &str| -> &'static [(&'static str, f64)] {
        let v: Vec<(&'static str, f64)> = flag(k).unwrap_or("").split(',').filter(|x| !x.is_empty())
            .map(|x| { let (n, v) = x.split_once('=').expect("NAME=1"); (&*n.to_string().leak(), v.parse().expect("number")) }).collect();
        v.leak()
    };
    let bot = |i: usize| -> Bot {
        let name = args.get(i).map_or("", String::as_str);
        let expert = Bot { name: "house", prt: Prt::Joat, plan: bot_kit::plan_expert, set: &[] };
        let mut b = *BOTS.iter().find(|b| b.name == name).unwrap_or(&expert);
        assert!(b.name != "house" || name == "house", "unknown bot '{name}'\n{USAGE}");
        b.set = settings("--set");
        if let Some(p) = flag("--prt") {
            b.prt = [Prt::Ca, Prt::Wm, Prt::Ss, Prt::He, Prt::It, Prt::Sd, Prt::Joat, Prt::Pp, Prt::Is, Prt::Ar].into_iter().find(|x| format!("{x:?}").eq_ignore_ascii_case(p)).expect("race");
        }
        b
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
                    plan: bot_kit::plan_expert,
                    set: settings("--expert-set"),
                });
            }
            let names: Vec<&str> = who.iter().map(|b| b.name).collect();
            report(&names, &pairings, &play_all(&who, &pairings, threads));
        }
        Some("duel") => {
            let (a, mut b) = (bot(1), bot(2));
            b.set = settings("--set2");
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
    let c = *FORTS.lock().unwrap();
    println!("BASES per game-century: planets {:.1}, with a starbase {:.1}, battles there {:.1}, starbases lost {:.1} (planet too {:.1}), invasions blocked {:.1}, bombings blocked {:.1}",
        c[9] / c[0], c[1] / c[0], c[6] / c[0] * 100.0, c[2] / c[0] * 100.0, c[3] / c[0] * 100.0, c[4] / c[0] * 100.0, c[5] / c[0] * 100.0);
    print_tally();
    eprintln!("({:.0}s)", start.elapsed().as_secs_f64());
}
