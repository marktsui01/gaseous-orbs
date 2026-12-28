//! Evens out starting positions after the stars are placed.
//!
//! Both steps are blind to the players: they score worlds with fixed reference habitat ranges and
//! never read an empire's race. A race that bought a narrow habitat range for extra points must keep
//! finding fewer habitable worlds, so do not feed player races into anything here.

use crate::rules::planet_habitability;
use crate::state::{HabRange, Planet, RaceConfig};
use rand::Rng;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;

/// The richest outer seat may have at most this many times the poorest one's nearby worlds.
/// Anything smaller is left alone as ordinary luck.
const MAX_GAP: f32 = 1.25;
/// Worlds this many light-years from home count about a third as much as worlds next door.
const NEARBY_LY: f32 = 300.0;
/// Homes never end up closer together than this share of the original smallest distance.
const MIN_SPACING: f32 = 0.8;
/// A middle seat is attacked from every side, so each one keeps at least this share of what it has
/// beyond the average outer seat.
const MIDDLE_KEEPS: f32 = 0.8;

fn reference_race(half_width: i16, centre: [i16; 3]) -> RaceConfig {
    let range = |c: i16| HabRange::new(c - half_width, c + half_width);
    RaceConfig {
        grav: range(centre[0]),
        temp: range(centre[1]),
        rad: range(centre[2]),
        ..RaceConfig::default()
    }
}

/// Reference ranges centred on every combination of `centres` for gravity, temperature and radiation.
fn reference_grid(half_width: i16, centres: [i16; 3]) -> Vec<RaceConfig> {
    let mut races = Vec::with_capacity(27);
    for g in centres {
        for t in centres {
            for r in centres {
                races.push(reference_race(half_width, [g, t, r]));
            }
        }
    }
    races
}

/// Ranges used to place homes: narrow and medium, central and off-centre.
fn home_references() -> Vec<RaceConfig> {
    let mut races = reference_grid(20, [35, 50, 65]);
    races.extend(reference_grid(35, [35, 50, 65]));
    races
}

fn quality(planet: &Planet, race: &RaceConfig) -> f32 {
    planet_habitability(planet.env, race).max(0) as f32
}

fn distance(a: &Planet, b: &Planet) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// Seats that get evened out: everyone in games of up to four, otherwise all but the middle seats.
fn is_outer(planet: &Planet, seats: usize, width: f32, height: f32) -> bool {
    let off_centre = (planet.x / width - 0.5)
        .abs()
        .max((planet.y / height - 0.5).abs());
    seats <= 4 || off_centre >= 0.3
}

/// Nearest home of `planet` (as an index into `homes`) and the distance to it.
fn nearest_home(planets: &[Planet], homes: &[usize], planet: usize) -> (usize, f32) {
    let mut best = (0, f32::INFINITY);
    for (seat, &home) in homes.iter().enumerate() {
        let d = distance(&planets[planet], &planets[home]);
        if d < best.1 {
            best = (seat, d);
        }
    }
    best
}

struct Score {
    /// How uneven the outer seats are; lower is better.
    unevenness: f32,
    /// Richest outer seat over poorest.
    gap: f32,
    /// How far seats have fallen below their `floors`, in total.
    shortfall: f32,
}

/// What the average outer seat is worth.
fn outer_mean(worth: &[f32], outer: &[usize]) -> f32 {
    outer.iter().map(|&s| worth[s]).sum::<f32>().max(1.0) / outer.len() as f32
}

/// `floors` holds the least each seat may be worth, relative to the average outer seat.
fn score(worth: &[f32], outer: &[usize], floors: &[f32]) -> Score {
    let mean = outer_mean(worth, outer);
    let (mut lo, mut hi, mut unevenness) = (f32::INFINITY, 0.0f32, 0.0);
    for &s in outer {
        lo = lo.min(worth[s]);
        hi = hi.max(worth[s]);
        unevenness += (worth[s] / mean - 1.0).powi(2);
    }
    Score {
        unevenness,
        gap: hi / lo.max(1.0),
        shortfall: worth
            .iter()
            .zip(floors)
            .map(|(w, floor)| (floor - w / mean).max(0.0))
            .sum(),
    }
}

/// Middle seats' floors: they keep `MIDDLE_KEEPS` of any lead over the average outer seat.
fn middle_floors(worth: &[f32], outer: &[usize]) -> Vec<f32> {
    let mean = outer_mean(worth, outer);
    (0..worth.len())
        .map(|s| {
            let ratio = worth[s] / mean;
            if outer.contains(&s) {
                0.0
            } else if ratio > 1.0 {
                1.0 + MIDDLE_KEEPS * (ratio - 1.0)
            } else {
                ratio
            }
        })
        .collect()
}

/// Moves outer homeworlds to other stars until no outer seat has much better worlds close to home
/// than another.
pub(crate) fn even_out_homes(
    planets: &[Planet],
    homes: &mut [usize],
    width: f32,
    height: f32,
    seed: u64,
) {
    let seats = homes.len();
    let outer: Vec<usize> = (0..seats)
        .filter(|&s| is_outer(&planets[homes[s]], seats, width, height))
        .collect();
    if outer.len() < 2 {
        return;
    }
    let references = home_references();
    let world: Vec<f32> = planets
        .iter()
        .map(|p| references.iter().map(|r| quality(p, r)).sum::<f32>() / references.len() as f32)
        .collect();

    // How much a world counts for a home at another star: 1 next door, falling with distance.
    let closeness: Vec<Vec<f32>> = planets
        .iter()
        .map(|a| {
            planets
                .iter()
                .map(|b| (-distance(a, b) / NEARBY_LY).exp())
                .collect()
        })
        .collect();
    // Every world's closest home other than `seat`'s.
    let rivals_of = |homes: &[usize], seat: usize| -> Vec<(usize, f32)> {
        let mut rivals = vec![(0, 0.0); planets.len()];
        for (s, &home) in homes.iter().enumerate().filter(|&(s, _)| s != seat) {
            for (rival, &c) in rivals.iter_mut().zip(&closeness[home]) {
                if c > rival.1 {
                    *rival = (s, c);
                }
            }
        }
        rivals
    };
    // What each seat's own worlds are worth if `seat` had its home at `star`.
    let worth_with = |rivals: &[(usize, f32)], homes: &[usize], seat: usize, star: usize| {
        let mut worth = vec![0.0f32; seats];
        for ((&value, &c), &(rival, rival_c)) in world.iter().zip(&closeness[star]).zip(rivals) {
            if c > rival_c {
                worth[seat] += value * c;
            } else {
                worth[rival] += value * rival_c;
            }
        }
        // Homeworlds themselves do not count, and each belongs to its own seat.
        for (s, &home) in homes.iter().enumerate() {
            let home = if s == seat { star } else { home };
            worth[s] -= world[home] * closeness[home][home];
        }
        worth
    };
    let worth_of = |homes: &[usize]| worth_with(&rivals_of(homes, 0), homes, 0, homes[0]);

    let start = homes.to_vec();
    let mut spacing = f32::INFINITY;
    for a in 0..seats {
        for b in 0..a {
            spacing = spacing.min(distance(&planets[start[a]], &planets[start[b]]));
        }
    }
    let original = worth_of(&start);
    let floors = middle_floors(&original, &outer);
    let original = score(&original, &outer, &floors);
    let allowed = |homes: &[usize], seat: usize, star: usize| {
        is_outer(&planets[star], seats, width, height)
            && distance(&planets[star], &planets[start[seat]]) <= 0.7 * spacing
            && homes.iter().enumerate().all(|(s, &h)| {
                h != star
                    && (s == seat || distance(&planets[star], &planets[h]) >= MIN_SPACING * spacing)
            })
    };
    let cost = |s: &Score| s.unevenness + s.shortfall;

    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0xfa12_57a2_7000_0001);
    let mut best = (original.gap, start.clone());
    // First try the fewest moves from the original homes; if that gets stuck, retry from shuffles.
    for attempt in 0..16 {
        if best.0 <= MAX_GAP {
            break;
        }
        let mut trial = start.clone();
        if attempt > 0 {
            for _ in 0..40 {
                let seat = outer[rng.gen_range(0..outer.len())];
                let star = rng.gen_range(0..planets.len());
                if allowed(&trial, seat, star) {
                    trial[seat] = star;
                }
            }
        }
        let mut current = score(&worth_of(&trial), &outer, &floors);
        for _ in 0..40 {
            if current.gap <= MAX_GAP && current.shortfall <= 0.0 {
                break;
            }
            let mut step = (cost(&current), None);
            for &seat in &outer {
                let rivals = rivals_of(&trial, seat);
                for star in 0..planets.len() {
                    if allowed(&trial, seat, star) {
                        let s = score(&worth_with(&rivals, &trial, seat, star), &outer, &floors);
                        if cost(&s) < step.0 {
                            step = (cost(&s), Some((seat, star, s)));
                        }
                    }
                }
            }
            let Some((seat, star, s)) = step.1 else { break };
            trial[seat] = star;
            current = s;
        }
        if current.shortfall <= 0.0 && current.gap < best.0 {
            best = (current.gap, trial);
        }
    }
    homes.copy_from_slice(&best.1);
}

/// Swaps environments between outer seats' worlds until each seat has a similar mix of world types,
/// so that hot, cold and other off-centre races are not decided by one lucky corner. The map as a
/// whole keeps exactly the same worlds.
pub(crate) fn deal_world_types(
    planets: &mut [Planet],
    homes: &[usize],
    width: f32,
    height: f32,
    seed: u64,
) {
    let seats = homes.len();
    let outer: Vec<usize> = (0..seats)
        .filter(|&s| is_outer(&planets[homes[s]], seats, width, height))
        .collect();
    let mut references = reference_grid(30, [32, 50, 68]);
    references.push(reference_race(35, [50; 3]));

    struct World {
        planet: usize,
        seat: usize,
        weight: f32,
        quality: Vec<f32>,
    }
    let mut worlds: Vec<World> = (0..planets.len())
        .filter(|p| !homes.contains(p))
        .map(|planet| {
            let (seat, d) = nearest_home(planets, homes, planet);
            World {
                planet,
                seat,
                weight: (-d / NEARBY_LY).exp(),
                quality: references
                    .iter()
                    .map(|r| quality(&planets[planet], r))
                    .collect(),
            }
        })
        .filter(|w| outer.contains(&w.seat))
        .collect();
    if outer.len() < 2 || worlds.len() < 2 {
        return;
    }
    let mut worth = vec![vec![0.0f32; seats]; references.len()];
    for w in &worlds {
        for (row, q) in worth.iter_mut().zip(&w.quality) {
            row[w.seat] += q * w.weight;
        }
    }
    // Only differences beyond the allowed gap count, so ordinary luck is left in place.
    let slack = (MAX_GAP - 1.0) / (MAX_GAP + 1.0);
    let excess = |row: &[f32]| -> f32 {
        let mean = outer.iter().map(|&s| row[s]).sum::<f32>().max(1.0) / outer.len() as f32;
        outer
            .iter()
            .map(|&s| ((row[s] / mean - 1.0).abs() - slack).max(0.0).powi(2))
            .sum()
    };
    let mut current: f32 = worth.iter().map(|row| excess(row)).sum();
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0xfa12_57a2_7000_0002);
    for _ in 0..(worlds.len() * 25).max(2_500) {
        if current <= 0.0 {
            break;
        }
        let (a, b) = (
            rng.gen_range(0..worlds.len()),
            rng.gen_range(0..worlds.len()),
        );
        if worlds[a].seat == worlds[b].seat {
            continue;
        }
        let swapped: Vec<Vec<f32>> = worth
            .iter()
            .enumerate()
            .map(|(r, row)| {
                let mut row = row.clone();
                let change = worlds[b].quality[r] - worlds[a].quality[r];
                row[worlds[a].seat] += change * worlds[a].weight;
                row[worlds[b].seat] -= change * worlds[b].weight;
                row
            })
            .collect();
        let next: f32 = swapped.iter().map(|row| excess(row)).sum();
        // Skip swaps that barely help, to move as few worlds as possible.
        if next < current * 0.98 {
            worth = swapped;
            current = next;
            let (pa, pb) = (worlds[a].planet, worlds[b].planet);
            let (ea, eb) = (planets[pa].env, planets[pb].env);
            (planets[pa].env, planets[pa].original_env) = (eb, eb);
            (planets[pb].env, planets[pb].original_env) = (ea, ea);
            let qa = std::mem::take(&mut worlds[a].quality);
            worlds[a].quality = std::mem::replace(&mut worlds[b].quality, qa);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::galaxy::generate_galaxy_with_custom_races;
    use crate::planet_names::PlanetNameTheme;
    use crate::state::{Environment, UniverseState};
    use std::collections::BTreeMap;

    fn map(seed: u64, stars: usize, seats: usize, side: f32, race: &RaceConfig) -> UniverseState {
        let races: BTreeMap<_, _> = (1..=seats as u32).map(|e| (e, race.clone())).collect();
        generate_galaxy_with_custom_races(
            seed,
            stars,
            seats,
            side,
            side,
            &races,
            &BTreeMap::new(),
            PlanetNameTheme::default(),
        )
    }

    /// Star positions with random environments, and far-apart homes, before any balancing.
    fn raw_map(seed: u64, stars: usize, seats: usize, side: f32) -> (Vec<Planet>, Vec<usize>) {
        let mut planets = map(seed, stars, 2, side, &RaceConfig::default()).planets;
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        for p in &mut planets {
            let mut axis = || rng.gen_range(10..=90);
            p.env = Environment::new(axis(), axis(), axis());
            p.original_env = p.env;
        }
        let off_centre = |p: &Planet| (p.x - side / 2.0).hypot(p.y - side / 2.0);
        let first = (0..planets.len())
            .max_by(|&a, &b| off_centre(&planets[a]).total_cmp(&off_centre(&planets[b])))
            .unwrap();
        let mut homes = vec![first];
        while homes.len() < seats {
            let farthest = (0..planets.len())
                .max_by(|&a, &b| {
                    nearest_home(&planets, &homes, a)
                        .1
                        .total_cmp(&nearest_home(&planets, &homes, b).1)
                })
                .unwrap();
            homes.push(farthest);
        }
        (planets, homes)
    }

    fn outer_seats(planets: &[Planet], homes: &[usize], side: f32) -> Vec<usize> {
        (0..homes.len())
            .filter(|&s| is_outer(&planets[homes[s]], homes.len(), side, side))
            .collect()
    }

    /// Straightforward worth of every seat's own worlds, independent of the search code.
    fn worth(planets: &[Planet], homes: &[usize], races: &[RaceConfig]) -> Vec<f32> {
        let mut worth = vec![0.0; homes.len()];
        for p in (0..planets.len()).filter(|p| !homes.contains(p)) {
            let (seat, d) = nearest_home(planets, homes, p);
            let quality: f32 = races.iter().map(|r| quality(&planets[p], r)).sum();
            worth[seat] += quality * (-d / NEARBY_LY).exp();
        }
        worth
    }

    fn gap(planets: &[Planet], homes: &[usize], side: f32, races: &[RaceConfig]) -> f32 {
        let outer = outer_seats(planets, homes, side);
        let worth = worth(planets, homes, races);
        let of = |f: fn(f32, f32) -> f32, from| outer.iter().map(|&s| worth[s]).fold(from, f);
        of(f32::max, 0.0) / of(f32::min, f32::INFINITY).max(1.0)
    }

    fn median(mut values: Vec<f32>) -> f32 {
        values.sort_by(f32::total_cmp);
        values[values.len() / 2]
    }

    #[test]
    fn generated_maps_are_fair_for_central_and_off_centre_races() {
        let central = [reference_race(35, [50; 3])];
        let off_centre = [reference_race(35, [35, 65, 65])];
        for (stars, seats, side) in [(96, 2, 800.0), (216, 4, 1200.0), (384, 8, 1600.0)] {
            let mut gaps = [vec![], vec![], vec![], vec![]];
            let mut moved = 0;
            for seed in 0..15 {
                let (planets, original) = raw_map(seed, stars, seats, side);
                gaps[0].push(gap(&planets, &original, side, &central));
                gaps[1].push(gap(&planets, &original, side, &off_centre));
                let planets = map(seed, stars, seats, side, &RaceConfig::default()).planets;
                let homes: Vec<usize> = (0..planets.len())
                    .filter(|&p| planets[p].owner.is_some())
                    .collect();
                assert_eq!(homes.len(), seats);
                moved += homes.iter().filter(|h| !original.contains(h)).count();
                gaps[2].push(gap(&planets, &homes, side, &central));
                gaps[3].push(gap(&planets, &homes, side, &off_centre));
            }
            assert!(moved > 0, "{seats} seats: some homes should move");
            let [c0, o0, c1, o1] = gaps.map(median);
            println!("{seats} seats: central {c0} -> {c1}, off-centre {o0} -> {o1}");
            assert!(c1 < c0 && c1 <= 1.2, "{seats} seats, central: {c0} -> {c1}");
            assert!(
                o1 < o0 && o1 <= 1.3,
                "{seats} seats, off-centre: {o0} -> {o1}"
            );
        }
    }

    #[test]
    fn moving_homes_typically_brings_the_gap_under_the_cap() {
        // Measured independently of the search, so this also checks its bookkeeping.
        for (stars, seats, side) in [(96, 2, 800.0), (216, 4, 1200.0), (384, 8, 1600.0)] {
            let gaps = (0..15).map(|seed| {
                let (planets, mut homes) = raw_map(seed, stars, seats, side);
                even_out_homes(&planets, &mut homes, side, side, seed);
                gap(&planets, &homes, side, &home_references())
            });
            let typical = median(gaps.collect());
            println!("{seats} seats: {typical}");
            assert!(typical <= 1.26, "{seats} seats: typical gap {typical}");
        }
    }

    #[test]
    fn dealing_only_swaps_environments() {
        let (mut planets, homes) = raw_map(7, 160, 4, 1200.0);
        let before = planets.clone();
        deal_world_types(&mut planets, &homes, 1200.0, 1200.0, 7);

        let sorted = |ps: &[Planet]| {
            let mut all: Vec<_> = ps
                .iter()
                .map(|p| (p.env.grav, p.env.temp, p.env.rad))
                .collect();
            all.sort_unstable();
            all
        };
        assert_eq!(sorted(&before), sorted(&planets), "same mix of worlds");
        assert!(before.iter().zip(&planets).any(|(a, b)| a.env != b.env));
        for (a, b) in before.iter().zip(&planets) {
            assert_eq!((a.x, a.y, a.concentrations), (b.x, b.y, b.concentrations));
            assert_eq!(b.env, b.original_env);
        }
        for &home in &homes {
            assert_eq!(before[home].env, planets[home].env, "homes are left alone");
        }
    }

    #[test]
    fn homes_stay_apart_and_every_middle_seat_keeps_its_extra_worlds() {
        for (stars, seats, side, seeds) in [(216, 6, 1200.0, 10), (600, 16, 2000.0, 5)] {
            let mut middles = 0;
            for seed in 0..seeds {
                let (planets, original) = raw_map(seed, stars, seats, side);
                let mut homes = original.clone();
                even_out_homes(&planets, &mut homes, side, side, seed);
                let spacing = |homes: &[usize]| {
                    (0..homes.len())
                        .flat_map(|a| (0..a).map(move |b| (a, b)))
                        .map(|(a, b)| distance(&planets[homes[a]], &planets[homes[b]]))
                        .fold(f32::INFINITY, f32::min)
                };
                assert!(spacing(&homes) >= 0.799 * spacing(&original));

                let outer = outer_seats(&planets, &original, side);
                let lead = |homes: &[usize]| -> Vec<f32> {
                    let worth = worth(&planets, homes, &home_references());
                    let mean = outer.iter().map(|&s| worth[s]).sum::<f32>() / outer.len() as f32;
                    worth.iter().map(|w| w / mean - 1.0).collect()
                };
                let (before, after) = (lead(&original), lead(&homes));
                for s in (0..seats).filter(|s| !outer.contains(s)) {
                    middles += 1;
                    assert_eq!(original[s], homes[s], "middle seats are not moved");
                    assert!(
                        after[s] >= (0.8 * before[s]).min(before[s]) - 0.01,
                        "{seats} seats, seed {seed}, seat {s}: {} -> {}",
                        before[s],
                        after[s]
                    );
                }
            }
            assert!(
                middles > 0,
                "{seats} seats: some maps must have a middle seat"
            );
        }
    }

    #[test]
    fn maps_do_not_depend_on_the_players_races() {
        let narrow = reference_race(20, [30, 70, 70]);
        let wide = reference_race(42, [50; 3]);
        let mut habitable = [0usize; 2];
        for seed in 0..5 {
            let (a, b) = (
                map(seed, 160, 4, 1200.0, &narrow),
                map(seed, 160, 4, 1200.0, &wide),
            );
            for (p, q) in a.planets.iter().zip(&b.planets) {
                assert_eq!((p.x, p.y, p.owner), (q.x, q.y, q.owner));
                if p.owner.is_none() {
                    assert_eq!(p.env, q.env);
                    habitable[0] += usize::from(quality(p, &narrow) > 0.0);
                    habitable[1] += usize::from(quality(p, &wide) > 0.0);
                }
            }
        }
        // A narrow range must stay a real drawback: its owner was paid points for it.
        assert!(habitable[0] * 3 < habitable[1], "{habitable:?}");
    }

    #[test]
    fn same_seed_gives_the_same_map() {
        let race = RaceConfig::default();
        let (a, b) = (
            map(11, 160, 6, 1200.0, &race),
            map(11, 160, 6, 1200.0, &race),
        );
        for (p, q) in a.planets.iter().zip(&b.planets) {
            assert_eq!((p.owner, p.env), (q.owner, q.env));
        }
    }
}
