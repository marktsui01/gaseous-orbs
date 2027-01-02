//! Free-for-all games: every bot plus some house Experts on one map, each on its own.

use crate::{bot_orders, Bot, Brain, BOTS, MAX_TURNS};
use bot_kit::Turn;
use sim_core::galaxy::{generate_galaxy_with_custom_races, UniverseSize};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::{compute_empire_turn_stats, race_preset};
use sim_core::state::{EmpireId, EmpireOrders, Prt, TurnEvent};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// How one player did in one game.
#[derive(Clone, Default)]
struct Outcome {
    name: &'static str,
    place: usize,
    /// Share of all score at the end.
    share: f64,
    /// Year it lost its last planet.
    died: Option<u32>,
    planets: u32,
    /// Planets taken from each rival.
    took: BTreeMap<&'static str, u32>,
    robberies: u32,
    stolen_kt: u64,
    faults: u32,
    /// Share of all score every 100 years.
    course: Vec<f64>,
}

struct Player {
    bot: Bot,
    state: Option<String>,
}

fn play(table: &[Bot], size: UniverseSize, seed: u64) -> (u32, Vec<Outcome>) {
    // Neighbours matter a lot, so the seating changes from game to game.
    let mut seats: Vec<Bot> = table.to_vec();
    let mut r = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for i in (1..seats.len()).rev() {
        r = (r ^ (r >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        seats.swap(i, ((r >> 33) % (i as u64 + 1)) as usize);
    }
    let mut players: BTreeMap<EmpireId, Player> = (1..)
        .zip(seats)
        .map(|(id, bot)| (id, Player { bot, state: None }))
        .collect();
    let races = players.iter().map(|(id, p)| (*id, race_preset(p.bot.prt)));
    let names = players.iter().map(|(id, p)| (*id, p.bot.name.to_string()));
    let (w, h) = size.dimensions();
    let mut u = generate_galaxy_with_custom_races(
        seed,
        size.default_planets(),
        players.len(),
        w,
        h,
        &races.collect(),
        &names.collect(),
        PlanetNameTheme::Astronomical,
    );
    let mut out: BTreeMap<EmpireId, Outcome> = players
        .iter()
        .map(|(id, p)| {
            let o = Outcome {
                name: p.bot.name,
                ..Default::default()
            };
            (*id, o)
        })
        .collect();
    let mut score = BTreeMap::new();
    while u.year < 2400 + MAX_TURNS && out.values().filter(|o| o.died.is_none()).count() > 1 {
        let mut all = BTreeMap::new();
        for (id, p) in &mut players {
            let o = out.get_mut(id).unwrap();
            if o.died.is_some() {
                continue;
            }
            let turn = Turn {
                turn_index: u.year - 2400,
                view: build_player_view(&u, *id).expect("view"),
            };
            let orders = bot_orders(p.bot, &turn, &mut p.state).unwrap_or_else(|e| {
                eprintln!("FAULT {} year {}: {e}", p.bot.name, u.year);
                o.faults += 1;
                EmpireOrders::default()
            });
            all.insert(*id, orders);
        }
        let owners: BTreeMap<_, _> = u.planets.iter().map(|p| (p.id, p.owner)).collect();
        resolve_turn(&mut u, &all);
        for p in &u.planets {
            if let (Some(old), Some(new)) = (owners[&p.id], p.owner) {
                if old != new {
                    let loser = players[&old].bot.name;
                    *out.get_mut(&new).unwrap().took.entry(loser).or_default() += 1;
                }
            }
        }
        for (id, o) in &mut out {
            for e in u.turn_logs.get(id).into_iter().flatten() {
                if let TurnEvent::StoleCargo { stolen, .. } = e {
                    o.robberies += 1;
                    o.stolen_kt += u64::from(stolen.total());
                }
            }
            o.planets = u.planets.iter().filter(|p| p.owner == Some(*id)).count() as u32;
            if o.planets == 0 && o.died.is_none() {
                o.died = Some(u.year);
            }
        }
        let stats = compute_empire_turn_stats(&u);
        score = stats.iter().map(|s| (s.empire_id, s.score)).collect();
        if (u.year - 2400).is_multiple_of(100) {
            let total = score.values().sum::<u32>().max(1);
            for (id, o) in &mut out {
                let mine = score.get(id).copied().unwrap_or(0);
                o.course.push(f64::from(mine) / f64::from(total));
            }
        }
    }
    let total: u32 = score.values().sum::<u32>().max(1);
    let mut order: Vec<EmpireId> = out.keys().copied().collect();
    // Survivors by score, then the dead, the last to fall first.
    let merit = |id: &EmpireId| {
        let o = &out[id];
        let fell = o.died.unwrap_or(u32::MAX);
        (fell, score.get(id).copied().unwrap_or(0))
    };
    order.sort_by_key(|id| std::cmp::Reverse(merit(id)));
    for (place, id) in (1..).zip(order) {
        let o = out.get_mut(&id).unwrap();
        o.place = place;
        o.share = match o.died {
            Some(_) => 0.0,
            None => f64::from(score.get(&id).copied().unwrap_or(0)) / f64::from(total),
        };
    }
    let mut out: Vec<_> = out.into_values().collect();
    out.sort_by_key(|o| o.place);
    (u.year, out)
}

pub fn run(experts: &[Prt], size: UniverseSize, games: u64, base: u64, threads: usize) {
    let mut table = BOTS.to_vec();
    table.extend(experts.iter().map(|prt| Bot {
        name: Box::leak(format!("expert:{prt:?}").to_lowercase().into_boxed_str()),
        prt: *prt,
        brain: Brain::Native(bot_kit::plan_expert),
    }));
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let g = next.fetch_add(1, Ordering::Relaxed) as u64;
                if g >= games {
                    break;
                }
                let (year, out) = play(&table, size, base + 70_000 + g);
                let line: Vec<String> = out
                    .iter()
                    .map(|o| match o.died {
                        Some(y) => format!("{} (fell {y})", o.name),
                        None => format!("{} {:.0}%", o.name, o.share * 100.0),
                    })
                    .collect();
                println!("game {g}, year {year}: {}", line.join(", "));
                results.lock().unwrap().push(out);
            });
        }
    });
    report(&table, &results.into_inner().unwrap());
}

fn report(table: &[Bot], games: &[Vec<Outcome>]) {
    let n = games.len() as f64;
    println!(
        "\n{:<14}{:>6}{:>7}{:>7}{:>8}{:>9}{:>9}{:>9}{:>11}{:>8}  share of score every 100 years",
        "", "wins", "place", "share", "alive", "planets", "took", "robbed", "stolen kT", "faults"
    );
    let mut rows: Vec<(f64, String)> = Vec::new();
    for b in table {
        let mine: Vec<&Outcome> = games
            .iter()
            .flatten()
            .filter(|o| o.name == b.name)
            .collect();
        let avg = |f: &dyn Fn(&Outcome) -> f64| mine.iter().map(|o| f(o)).sum::<f64>() / n;
        let place = avg(&|o| o.place as f64);
        let course: Vec<String> = (0..(MAX_TURNS / 100) as usize)
            .map(|i| avg(&|o| o.course.get(i).copied().unwrap_or(o.share)) * 100.0)
            .map(|x| format!("{x:.0}%"))
            .collect();
        rows.push((
            place,
            format!(
                "{:<14}{:>6}{place:>7.1}{:>6.0}%{:>7.0}%{:>9.0}{:>9.0}{:>9.0}{:>11.0}{:>8}  {}",
                b.name,
                mine.iter().filter(|o| o.place == 1).count(),
                avg(&|o| o.share) * 100.0,
                avg(&|o| f64::from(u8::from(o.died.is_none()))) * 100.0,
                avg(&|o| o.planets.into()),
                avg(&|o| o.took.values().sum::<u32>().into()),
                avg(&|o| o.robberies.into()),
                avg(&|o| o.stolen_kt as f64),
                mine.iter().map(|o| o.faults).sum::<u32>(),
                course.join(" ")
            ),
        ));
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.iter().for_each(|(_, row)| println!("{row}"));
    println!("\nplanets a game that the row took from the column");
    let head: String = table.iter().map(|b| format!("{:>13}", b.name)).collect();
    println!("{:<14}{head}", "");
    for b in table {
        let cell = |v: &Bot| {
            let took = games.iter().flatten().filter(|o| o.name == b.name);
            let n_taken: u32 = took.filter_map(|o| o.took.get(v.name)).sum();
            format!("{:>13.1}", f64::from(n_taken) / n)
        };
        println!(
            "{:<14}{}",
            b.name,
            table.iter().map(cell).collect::<String>()
        );
    }
}
