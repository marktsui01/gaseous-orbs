//! Picks nests to steal and moves the thieves.

use crate::thief;
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_t1::{planet_can_refuel, planet_has_unlimited_dock, safe_fuel_warp_t1};
use bot_kit::sim_core::rules::planet_max_pop;
use bot_kit::sim_core::state::{
    BuildQueueItem, EmpireOrders, Fleet, FleetId, FleetOp, Minefield, Planet, PlanetId,
    PlanetReportView, PlayerView, QueueItemKind, Waypoint, WaypointTask,
};
use bot_kit::sim_core::turn::{fleet_cargo_capacity, fleet_free_warp, fleet_leg_fuel};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Colonists left behind to settle a stolen world when the thief flies on.
const SETTLERS: u32 = 2_500;
/// With fewer colonists than this left over, all of them settle.
const LAST_DROP: u32 = 4_000;
/// A thief that needs longer than this for one leg is as good as out of fuel.
const MAX_LEG_YEARS: f32 = 25.0;
/// Thieves to keep flying.
const THIEVES: usize = 14;
/// Usual load. Full holds would burn the fuel before the colonists run out.
const LOAD: u32 = 30_000;
/// Share of a base's full population that stays home, so its factories keep running.
const KEEP: f32 = 0.5;
/// How long a world counts as guarded.
const GUARD_YEARS: u32 = 8;

/// How bold the raiders are.
#[derive(Clone, Copy)]
pub struct Style {
    /// Raiders carry beams and fight their way past a base over a world with fewer colonists than
    /// this. At 0 they are unarmed and avoid every base.
    pub storm_below: u32,
}

impl Style {
    /// Slip past the fleet and take only what is unguarded.
    pub const SNEAKY: Self = Self { storm_below: 0 };
}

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

/// Troops that beat `defenders`. The attacker's 1.1x strength is kept as a margin.
fn troops_needed(defenders: u32, defenses: u32) -> u32 {
    let cover = 1.0 - 0.97f32.powi(defenses.min(100) as i32);
    (defenders as f32 * (1.0 + 1.5 * cover)) as u32 + 1_000
}

fn nests<'a>(view: &'a PlayerView, memory: &Memory, style: Style) -> Vec<Nest<'a>> {
    view.planet_reports
        .iter()
        .filter_map(|report| {
            let i = report.intel.as_ref()?;
            let owner = i.owner?;
            let too_strong = i.has_starbase && i.estimated_pop.unwrap_or(0) >= style.storm_below;
            if !is_enemy(view, owner) || too_strong || i.is_orbital_colony {
                return None;
            }
            if memory
                .guarded
                .get(&report.id)
                .is_some_and(|y| view.year < y + GUARD_YEARS)
            {
                return None;
            }
            let pop = grown(
                i.estimated_pop.unwrap_or(40_000),
                view.year.saturating_sub(i.last_seen_year) + 1,
            );
            let hab = report
                .hab_after_terraform
                .or(report.hab_now)
                .unwrap_or(0)
                .max(0);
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
    for sf in view
        .scanned_fleets
        .iter()
        .filter(|s| is_enemy(view, s.owner))
    {
        let armed = sf.ships_by_design.iter().any(|(d, _)| {
            bot_kit::sim_core::rules::compute_design_stats_for_race(
                d,
                &view.empire.tech,
                &view.empire.race,
            )
            .is_armed()
        });
        if !armed {
            continue;
        }
        if let Some(p) = view
            .planet_reports
            .iter()
            .find(|p| dist(p.x, p.y, sf.x, sf.y) < 1.0)
        {
            memory.guarded.insert(p.id, view.year);
        }
    }
    memory.guarded.retain(|_, y| view.year < *y + GUARD_YEARS);
}

fn spare_colonists(p: &Planet, view: &PlayerView) -> u32 {
    let keep = planet_max_pop(p, &view.empire) as f32 * KEEP;
    p.population.saturating_sub(keep as u32)
}

/// Best warp for a leg that leaves half the fuel for the rest of the raid.
fn leg_warp(f: &Fleet, view: &PlayerView, mines: &[&Minefield], x: f32, y: f32) -> u8 {
    let emp = &view.empire;
    let leg = dist(x, y, f.x, f.y);
    let slow = fleet_free_warp(f, emp).max(1);
    let mut warp = safe_fuel_warp_t1(f, emp, mines, (x, y), 9);
    while warp > slow && fleet_leg_fuel(f, emp, warp, leg) > f.fuel / 2 {
        warp -= 1;
    }
    warp
}

struct Raid<'a> {
    view: &'a PlayerView,
    mines: Vec<&'a Minefield>,
    nests: Vec<Nest<'a>>,
    /// Worlds some thief is already flying to.
    claimed: BTreeSet<PlanetId>,
    /// Colonists each refuelling base can give away.
    spare: BTreeMap<PlanetId, u32>,
}

impl<'a> Raid<'a> {
    fn years(&self, f: &Fleet, x: f32, y: f32) -> f32 {
        let warp = leg_warp(f, self.view, &self.mines, x, y);
        dist(x, y, f.x, f.y) / f32::from(warp).powi(2)
    }

    fn go(&self, f: &Fleet, to: &PlanetReportView, task: WaypointTask) -> Vec<Waypoint> {
        vec![Waypoint {
            x: to.x,
            y: to.y,
            planet_id: Some(to.id),
            target_fleet_id: None,
            warp: leg_warp(f, self.view, &self.mines, to.x, to.y),
            task,
        }]
    }

    /// The nest worth most per year of flight and per colonist spent.
    fn best_nest(&self, f: &Fleet, troops: u32) -> Option<&Nest<'a>> {
        let score = |n: &Nest| {
            let years = self.years(f, n.report.x, n.report.y);
            let cost = 1.0 + n.need as f32 / 200_000.0;
            (years <= MAX_LEG_YEARS).then_some(n.value / (years + 4.0) / cost)
        };
        self.nests
            .iter()
            .filter(|n| n.need <= troops && !self.claimed.contains(&n.report.id))
            .filter_map(|n| score(n).map(|s| (s, n)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, n)| n)
    }

    /// A world on the enemy's side that has not been looked at lately.
    fn unexplored(&self, f: &Fleet) -> Option<&'a PlanetReportView> {
        let (ex, ey) = enemy_home(self.view);
        let (w, h) = (self.view.width, self.view.height);
        self.view
            .planet_reports
            .iter()
            .filter(|p| {
                let to_enemy = dist(p.x, p.y, ex, ey);
                to_enemy > 60.0
                    && to_enemy < dist(p.x, p.y, w - ex, h - ey)
                    && !self.claimed.contains(&p.id)
                    && p.intel
                        .as_ref()
                        .is_none_or(|i| self.view.year > i.last_seen_year + 12)
            })
            .min_by_key(|p| (dist(p.x, p.y, f.x, f.y) + 0.5 * dist(p.x, p.y, ex, ey)) as u32)
    }

    /// Loads colonists for the best nest in reach, or for a search of the enemy's side.
    fn load(&mut self, f: &mut Fleet, orders: &mut EmpireOrders) {
        let view = self.view;
        let Some(base) = view
            .owned_planets
            .iter()
            .find(|p| dist(p.x, p.y, f.x, f.y) < 0.5)
        else {
            return;
        };
        let room = (fleet_cargo_capacity(f, &view.empire) * 100).saturating_sub(f.cargo_colonists);
        let spare = self.spare.get(&base.id).copied().unwrap_or(0);
        let most = room.min(spare);
        let aim = self.best_nest(f, most).map_or(0, |n| n.need + SETTLERS);
        let take = most.min(aim.max(LOAD));
        if take < 10_000 {
            return;
        }
        self.spare.insert(base.id, spare - take);
        orders.fleet_ops.insert(
            0,
            FleetOp::TransferCargo {
                fleet_id: f.id,
                planet_id: base.id,
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: take as i32,
            },
        );
        f.cargo_colonists += take;
    }

    /// Orders for one thief. `None` leaves it waiting where it is.
    fn plan_thief(&mut self, f: &Fleet) -> Option<Vec<Waypoint>> {
        if let Some(n) = self.best_nest(f, f.cargo_colonists) {
            let (to, need) = (n.report, n.need + SETTLERS);
            self.claimed.insert(to.id);
            let task = if f.cargo_colonists < need + LAST_DROP {
                WaypointTask::UnloadAll
            } else {
                WaypointTask::CargoTransfer {
                    ironium: 0,
                    boranium: 0,
                    germanium: 0,
                    colonists: -(need as i32),
                }
            };
            return Some(self.go(f, to, task));
        }
        if f.cargo_colonists >= 10_000 {
            let unseen = self
                .unexplored(f)
                .filter(|p| self.years(f, p.x, p.y) <= MAX_LEG_YEARS);
            if let Some(p) = unseen {
                self.claimed.insert(p.id);
                return Some(self.go(f, p, WaypointTask::None));
            }
        }
        let base = self
            .view
            .planet_reports
            .iter()
            .filter(|p| self.spare.contains_key(&p.id))
            .map(|p| (self.years(f, p.x, p.y), p))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match base {
            Some((years, p)) if years <= 2.0 * MAX_LEG_YEARS => {
                (dist(p.x, p.y, f.x, f.y) >= 0.5).then(|| self.go(f, p, WaypointTask::None))
            }
            // Out of fuel for good. Settle whoever is left on the nearest world of ours.
            _ => {
                let own: BTreeSet<_> = self.view.owned_planets.iter().map(|p| p.id).collect();
                let near = self
                    .view
                    .planet_reports
                    .iter()
                    .filter(|p| own.contains(&p.id))
                    .min_by_key(|p| dist(p.x, p.y, f.x, f.y) as u32)?;
                Some(self.go(f, near, WaypointTask::Scrap))
            }
        }
    }
}

/// The homeworlds are placed opposite each other, so the enemy is at our mirror image.
fn enemy_home(view: &PlayerView) -> (f32, f32) {
    let home = view.owned_planets.iter().find(|p| p.is_homeworld);
    home.or(view.owned_planets.first())
        .map_or((view.width / 2.0, view.height / 2.0), |p| {
            (view.width - p.x, view.height - p.y)
        })
}

/// `Ar` colonies float above their worlds, where troops cannot land, so there is nothing to steal.
fn enemy_lives_in_orbit(view: &PlayerView) -> bool {
    let mut seen = view.planet_reports.iter().filter_map(|p| p.intel.as_ref());
    seen.any(|i| i.is_orbital_colony && i.owner.is_some_and(|o| is_enemy(view, o)))
}

fn build(view: &PlayerView, working: usize, style: Style, orders: &mut EmpireOrders) {
    let designs = thief::plan_designs(&view.empire, view.year, style.storm_below > 0);
    orders.new_designs.extend(designs.new);
    orders.delete_designs.extend(designs.retire);
    let Some(id) = designs.build else { return };
    let mut want = THIEVES.saturating_sub(working);
    for p in &view.owned_planets {
        if want == 0 {
            break;
        }
        if !planet_has_unlimited_dock(p, &view.empire) || spare_colonists(p, view) < 20_000 {
            continue;
        }
        want -= 1;
        let queue = orders
            .planet_queues
            .entry(p.id)
            .or_insert_with(|| p.queue.clone());
        queue.retain(|q| q.kind != QueueItemKind::Ship(id));
        queue.insert(0, BuildQueueItem::new(QueueItemKind::Ship(id), 1));
    }
}

pub fn plan(view: &PlayerView, memory: &mut Memory, style: Style, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let mut thieves: Vec<&Fleet> = view
        .owned_fleets
        .iter()
        .filter(|f| thief::is_thief_fleet(f, emp))
        .collect();
    remember(view, memory, &thieves);
    let bases = view
        .owned_planets
        .iter()
        .filter(|p| planet_can_refuel(p, emp));
    let mut raid = Raid {
        view,
        mines: view
            .visible_minefields
            .iter()
            .filter(|m| is_enemy(view, m.owner))
            .collect(),
        nests: nests(view, memory, style),
        claimed: BTreeSet::new(),
        spare: bases.map(|p| (p.id, spare_colonists(p, view))).collect(),
    };
    // Fullest first, so the thief that can take the most picks first.
    thieves.sort_by_key(|f| (std::cmp::Reverse(f.cargo_colonists), f.id));
    let mut working = 0;
    for f in thieves {
        let mut f = f.clone();
        if f.cargo_colonists < 10_000 && !enemy_lives_in_orbit(view) {
            raid.load(&mut f, orders);
        }
        let waypoints = raid.plan_thief(&f);
        let heading = waypoints.as_ref().and_then(|w| w.first());
        if heading.is_none_or(|w| w.task != WaypointTask::Scrap) {
            working += f.total_ships() as usize;
        }
        if let Some(p) = heading.and_then(|w| w.planet_id) {
            memory.heading.insert(f.id, p);
        }
        orders.fleet_waypoints.extend(waypoints.map(|w| (f.id, w)));
    }
    if enemy_lives_in_orbit(view) {
        return;
    }
    build(view, working, style, orders);
    if let Some(field) = thief::next_tech(&emp.tech) {
        orders.research_field = Some(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn troops_beat_the_defenders_the_engine_would_field() {
        for (pop, defenses) in [(2_000, 0), (50_000, 0), (50_000, 20), (300_000, 100)] {
            // The strongest cover the rules allow below the last energy tier.
            let cover = 1.0 - (1.0f32 - 0.0299).powi(defenses as i32);
            let attack = troops_needed(pop, defenses) as f32 * 1.1;
            assert!(attack > pop as f32 * (1.0 + 1.5 * cover));
        }
    }

    #[test]
    fn old_sightings_are_assumed_to_have_grown() {
        assert_eq!(grown(5_000, 0), 5_000);
        assert!(grown(5_000, 10) > 20_000);
        assert_eq!(grown(5_000, 1_000), 300_000);
        assert_eq!(grown(400_000, 50), 400_000);
    }
}
