//! Picks nests to steal and moves the thieves.

use crate::thief;
use bot_kit::sim_ai::ai_t1::{fleet_ideal_warp, planet_has_unlimited_dock, safe_fuel_warp_t1};
use bot_kit::sim_core::rules::planet_max_pop;
use bot_kit::sim_core::state::{
    BuildQueueItem, EmpireOrders, Fleet, FleetId, FleetOp, Minefield, Planet, PlanetId,
    PlanetReportView, PlayerView, QueueItemKind, Waypoint, WaypointTask,
};
use bot_kit::sim_core::turn::{fleet_cargo_capacity, fleet_free_warp, fleet_leg_fuel};
use bot_kit::{is_enemy, knob};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Colonists left behind to settle a stolen world when the thief flies on.
const SETTLERS: u32 = 2_500;

#[derive(Default, Serialize, Deserialize)]
pub struct Memory {
    /// World each thief was sent to last turn.
    heading: BTreeMap<FleetId, PlanetId>,
    /// Year a world was last found guarded, or swallowed a thief.
    guarded: BTreeMap<PlanetId, u32>,
}

struct Nest<'a> {
    report: &'a PlanetReportView,
    /// Troops needed to take it on arrival next year.
    need: u32,
    value: f32,
}

fn dist(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    (ax - bx).hypot(ay - by)
}

/// Colonists a world may hold `age` years after it was seen with `pop`.
fn grown(pop: u32, age: u32) -> u32 {
    let g = pop as f32 * 1.16f32.powi(age.min(40) as i32);
    g.min(pop.max(300_000) as f32) as u32
}

/// Troops that beat `defenders`, with a margin for what the scan missed.
fn troops_needed(defenders: u32, defenses: u32) -> u32 {
    let cover = 1.0 - 0.97f32.powi(defenses.min(100) as i32);
    (defenders as f32 * (1.0 + 1.5 * cover) / 1.1 * 1.1) as u32 + 1_000
}

fn nests<'a>(view: &'a PlayerView, memory: &Memory) -> Vec<Nest<'a>> {
    view.planet_reports
        .iter()
        .filter_map(|report| {
            let i = report.intel.as_ref()?;
            let owner = i.owner?;
            if !is_enemy(view, owner) || i.has_starbase || i.is_orbital_colony {
                return None;
            }
            if memory.guarded.get(&report.id).is_some_and(|y| view.year < y + 8) {
                return None;
            }
            let pop = grown(i.estimated_pop.unwrap_or(40_000), view.year.saturating_sub(i.last_seen_year) + 1);
            let hab = report.hab_after_terraform.or(report.hab_now).unwrap_or(0).max(0);
            Some(Nest {
                report,
                need: troops_needed(pop, i.defenses.unwrap_or(0)),
                value: 40.0 + pop as f32 / 2_000.0 + hab as f32 * 0.4,
            })
        })
        .collect()
}

fn remember(view: &PlayerView, memory: &mut Memory, thieves: &[&Fleet]) {
    for (id, target) in std::mem::take(&mut memory.heading) {
        if !thieves.iter().any(|f| f.id == id) {
            memory.guarded.insert(target, view.year);
        }
    }
    for sf in view.scanned_fleets.iter().filter(|s| is_enemy(view, s.owner)) {
        let armed = sf.ships_by_design.iter().any(|(d, _)| {
            bot_kit::sim_core::rules::compute_design_stats_for_race(d, &view.empire.tech, &view.empire.race).is_armed()
        });
        if !armed {
            continue;
        }
        if let Some(p) = view.planet_reports.iter().find(|p| dist(p.x, p.y, sf.x, sf.y) < 1.0) {
            memory.guarded.insert(p.id, view.year);
        }
    }
    memory.guarded.retain(|_, y| view.year < *y + 8);
}

fn spare_colonists(p: &Planet, view: &PlayerView) -> u32 {
    let keep = planet_max_pop(p, &view.empire) as f32 * knob("KEEP", 0.5) as f32;
    p.population.saturating_sub(keep as u32)
}

/// One leg at the best warp that leaves half the fuel for the rest of the raid.
fn go(f: &Fleet, view: &PlayerView, mines: &[&Minefield], to: &PlanetReportView, task: WaypointTask) -> Waypoint {
    let emp = &view.empire;
    let leg = dist(to.x, to.y, f.x, f.y);
    let slow = fleet_free_warp(f, emp).max(1);
    let mut warp = safe_fuel_warp_t1(f, emp, mines, (to.x, to.y), 9);
    while warp > slow && fleet_leg_fuel(f, emp, warp, leg) > f.fuel / 2 {
        warp -= 1;
    }
    Waypoint { x: to.x, y: to.y, planet_id: Some(to.id), target_fleet_id: None, warp, task }
}

pub fn plan(view: &PlayerView, memory: &mut Memory, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let thieves: Vec<&Fleet> = view.owned_fleets.iter().filter(|f| thief::is_thief_fleet(f, emp)).collect();
    remember(view, memory, &thieves);
    let mines: Vec<&Minefield> = view.visible_minefields.iter().filter(|m| is_enemy(view, m.owner)).collect();
    let nests = nests(view, memory);
    let mut claimed: BTreeSet<PlanetId> = BTreeSet::new();
    let mut spare: BTreeMap<PlanetId, u32> = view
        .owned_planets
        .iter()
        .filter(|p| p.starbase.is_some())
        .map(|p| (p.id, spare_colonists(p, view)))
        .collect();

    let mut searched: BTreeSet<PlanetId> = BTreeSet::new();
    // Fullest first, so the thief that can take the most picks first.
    let mut order = thieves.clone();
    order.sort_by_key(|f| (std::cmp::Reverse(f.cargo_colonists), f.id));
    for f in order {
        let mut f = f.clone();
        let here = view.owned_planets.iter().find(|p| dist(p.x, p.y, f.x, f.y) < 0.5);
        if f.cargo_colonists < 4_000 {
            let room = (fleet_cargo_capacity(&f, emp) * 100).saturating_sub(f.cargo_colonists);
            let depot = here.and_then(|p| spare.get_mut(&p.id).map(|s| (p.id, s)));
            if let Some((planet_id, s)) = depot {
                let take = room.min(*s).min(knob("LOAD", 30_000.0) as u32);
                if take >= 10_000 {
                    *s -= take;
                    orders.fleet_ops.insert(
                        0,
                        FleetOp::TransferCargo {
                            fleet_id: f.id,
                            planet_id,
                            ironium: 0,
                            boranium: 0,
                            germanium: 0,
                            colonists: take as i32,
                        },
                    );
                    f.cargo_colonists += take;
                }
            }
        }
        if let Some(n) = best_nest(&f, f.cargo_colonists, view, &nests, &claimed) {
            claimed.insert(n.report.id);
            memory.heading.insert(f.id, n.report.id);
            let left = f.cargo_colonists.saturating_sub(n.need + SETTLERS);
            let task = if left < 4_000 {
                WaypointTask::UnloadAll
            } else {
                WaypointTask::CargoTransfer {
                    ironium: 0,
                    boranium: 0,
                    germanium: 0,
                    colonists: -((n.need + SETTLERS) as i32),
                }
            };
            let wp = go(&f, view, &mines, n.report, task);
            orders.fleet_waypoints.insert(f.id, vec![wp]);
            continue;
        }
        // Loaded but nothing known to take: search the enemy's side of the map.
        if f.cargo_colonists >= 4_000 {
            if let Some(p) = unexplored(&f, view, &searched) {
                searched.insert(p.id);
                let wp = go(&f, view, &mines, p, WaypointTask::None);
                orders.fleet_waypoints.insert(f.id, vec![wp]);
                continue;
            }
        }
        let home = view
            .planet_reports
            .iter()
            .filter(|p| spare.contains_key(&p.id))
            .min_by_key(|p| {
                let empty = spare.get(&p.id).is_none_or(|s| *s < 10_000);
                (empty, dist(p.x, p.y, f.x, f.y) as u32)
            });
        if let Some(p) = home {
            if dist(p.x, p.y, f.x, f.y) >= 0.5 {
                let wp = go(&f, view, &mines, p, WaypointTask::None);
                orders.fleet_waypoints.insert(f.id, vec![wp]);
            }
        }
    }
    if std::env::var("DBG").is_ok() && view.year % 5 == 0 && view.year < 2490 {
        eprintln!("DBG {} nests {:?} thieves {:?} spare {:?} guarded {}", view.year,
            nests.iter().map(|n| (n.need / 1000, n.report.x as i32, n.report.y as i32)).collect::<Vec<_>>(),
            thieves.iter().map(|f| (f.id, f.cargo_colonists / 1000, f.x as i32, f.y as i32, f.fuel, f.waypoints.first().map(|w| w.warp))).collect::<Vec<_>>(),
            spare.values().map(|s| s / 1000).collect::<Vec<_>>(), memory.guarded.len());
    }
    build(view, &thieves, orders);
    if let Some(field) = thief::next_tech(&emp.tech) {
        orders.research_field = Some(field);
    }
}

fn best_nest<'a, 'b>(
    f: &Fleet,
    troops: u32,
    view: &PlayerView,
    nests: &'b [Nest<'a>],
    claimed: &BTreeSet<PlanetId>,
) -> Option<&'b Nest<'a>> {
    let ly_per_year = f32::from(fleet_ideal_warp(f, &view.empire)).powi(2);
    let score = |n: &Nest| n.value / (dist(n.report.x, n.report.y, f.x, f.y) / ly_per_year + 4.0);
    nests
        .iter()
        .filter(|n| n.need <= troops && !claimed.contains(&n.report.id))
        .max_by(|a, b| score(a).total_cmp(&score(b)))
}

/// The homeworlds are placed opposite each other, so the enemy is at our mirror image.
fn enemy_home(view: &PlayerView) -> (f32, f32) {
    let home = view.owned_planets.iter().find(|p| p.is_homeworld);
    home.or(view.owned_planets.first())
        .map_or((view.width / 2.0, view.height / 2.0), |p| (view.width - p.x, view.height - p.y))
}

/// A world on the enemy's side that has not been looked at lately.
fn unexplored<'a>(f: &Fleet, view: &'a PlayerView, searched: &BTreeSet<PlanetId>) -> Option<&'a PlanetReportView> {
    let (ex, ey) = enemy_home(view);
    view.planet_reports
        .iter()
        .filter(|p| {
            let to_enemy = dist(p.x, p.y, ex, ey);
            to_enemy > 60.0
                && to_enemy < dist(p.x, p.y, view.width - ex, view.height - ey)
                && !searched.contains(&p.id)
                && p.intel.as_ref().is_none_or(|i| view.year > i.last_seen_year + 12)
        })
        .min_by_key(|p| (dist(p.x, p.y, f.x, f.y) + 0.5 * dist(p.x, p.y, ex, ey)) as u32)
}

fn build(view: &PlayerView, thieves: &[&Fleet], orders: &mut EmpireOrders) {
    let designs = thief::plan_designs(&view.empire, view.year);
    orders.new_designs.extend(designs.new);
    orders.delete_designs.extend(designs.retire);
    let Some(id) = designs.build else { return };
    let afloat: usize = thieves.iter().map(|f| f.total_ships() as usize).sum();
    let mut want = (knob("THIEVES", 8.0) as usize).saturating_sub(afloat);
    for p in &view.owned_planets {
        if want == 0 {
            break;
        }
        if !planet_has_unlimited_dock(p, &view.empire) || spare_colonists(p, view) < 20_000 {
            continue;
        }
        want -= 1;
        let queue = orders.planet_queues.entry(p.id).or_insert_with(|| p.queue.clone());
        queue.retain(|q| q.kind != QueueItemKind::Ship(id));
        queue.insert(0, BuildQueueItem::new(QueueItemKind::Ship(id), 1));
    }
}
