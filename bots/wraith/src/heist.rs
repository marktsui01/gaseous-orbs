//! Robs the enemy's stockpiles: a cloaked Rogue with a Robber Baron leads cloaked freighters in a loop
//! between a rich enemy world and one of our shipyards. The convoy carries no guns, so bases ignore it.

use crate::freight::{
    at, dist, enemy_mines, fit, hunger, load_of, round_trip_warps, stop, yards, Load,
};
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_t1::{planet_has_unlimited_dock, safe_fuel_warp_t1};
use bot_kit::sim_core::rules::compute_design_stats_for_race;
use bot_kit::sim_core::state::{
    BuildQueueItem, ComponentId, DesignId, Empire, EmpireOrders, Fleet, FleetId, FleetOp, HullId,
    Planet, PlanetId, PlanetReportView, PlayerView, QueueItemKind, ShipDesign, Waypoint,
    WaypointTask,
};
use bot_kit::sim_core::turn::fleet_cargo_capacity;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const LEAD: &str = "Heist Lead ";
const MULE: &str = "Heist Mule ";
/// Usual round trip. Judges a design.
const TRIP_LY: f32 = 900.0;
/// Convoys to keep flying. Ten did no better.
const CONVOYS: u32 = 6;
/// What the enemy losing one kT is worth to us, next to what our yard gains. Yards run short of Ironium
/// first, so its loss hurts most.
const DENIAL: [f32; 3] = [0.3, 0.1, 0.1];
/// Freighters behind each lead.
const MULES: u32 = 4;
/// Roughly what a full convoy holds, in kT.
const CONVOY_ROOM: u32 = 6_000;
/// Least score of a robbery that justifies building ships.
const WORTH_A_CONVOY: f32 = 100.0;
/// Usual pace with waits and detours. Judges a target.
const LY_PER_YEAR: f32 = 40.0;
/// How long to stay away from a world that swallowed a convoy.
const BURNED_YEARS: u32 = 25;
/// How long a world counts as guarded after a warship was seen there.
const GUARD_YEARS: u32 = 5;

#[derive(Default, Serialize, Deserialize)]
pub struct Memory {
    /// World each convoy is robbing.
    target: BTreeMap<FleetId, PlanetId>,
    /// World where new convoys gather.
    den: Option<PlanetId>,
    /// First year each world is safe to rob again.
    avoid: BTreeMap<PlanetId, u32>,
}

pub fn is_heist(d: &ShipDesign) -> bool {
    d.name.starts_with(LEAD) || d.name.starts_with(MULE)
}

/// Both designs need two Ultra-Stealth Cloaks: at 98% a 500 ly scanner sees them only at 10 ly.
fn designs(emp: &Empire, year: u32) -> Option<[ShipDesign; 2]> {
    use ComponentId::{CargoPod, MultiCargoPod, RobberBaronScanner, UltraStealthCloak};
    let lead = |pod| {
        let parts = [
            (3, RobberBaronScanner, 1),
            (4, pod, 2),
            (5, pod, 2),
            (7, UltraStealthCloak, 1),
            (8, UltraStealthCloak, 1),
        ];
        fit(
            emp,
            &format!("{LEAD}{year}"),
            HullId::Rogue,
            &parts,
            TRIP_LY,
        )
    };
    let mule = [(1, UltraStealthCloak, 2)];
    let name = format!("{MULE}{year}");
    Some([
        lead(MultiCargoPod).or_else(|| lead(CargoPod))?,
        fit(emp, &name, HullId::LargeFreighter, &mule, TRIP_LY)?,
    ])
}

/// What a convoy with `room` kT of space would take. Thieves fill up in this order.
fn loot(surface: Load, mut room: u32) -> Load {
    surface.map(|kt| {
        let kt = kt.min(room);
        room -= kt;
        kt
    })
}

struct Heist<'a> {
    view: &'a PlayerView,
    yards: Vec<&'a Planet>,
    marks: Vec<&'a PlanetReportView>,
    /// First year each world is safe to rob again.
    avoid: &'a BTreeMap<PlanetId, u32>,
    /// Worlds some convoy is already robbing.
    taken: BTreeSet<PlanetId>,
}

struct Job<'a> {
    from: &'a PlanetReportView,
    to: &'a Planet,
    score: f32,
}

impl<'a> Heist<'a> {
    fn new(view: &'a PlayerView, avoid: &'a BTreeMap<PlanetId, u32>) -> Self {
        let open = |p: &&PlanetReportView| {
            let hostile = |o| is_enemy(view, o);
            p.intel.as_ref().and_then(|i| i.owner).is_some_and(hostile)
        };
        Self {
            view,
            yards: yards(view),
            marks: view.planet_reports.iter().filter(open).collect(),
            avoid,
            taken: BTreeSet::new(),
        }
    }

    /// Worth of each year spent robbing `from` for the yard `to`.
    fn score(&self, here: (f32, f32), from: &PlanetReportView, to: &Planet, room: u32) -> f32 {
        let Some(surface) = from.intel.as_ref().and_then(|i| i.surface) else {
            return 0.0;
        };
        let (load, stock) = (loot(load_of(&surface), room), load_of(&to.surface));
        let gain: f32 = (0..3)
            .map(|i| load[i] as f32 * (hunger(stock[i]).max(0.05) + DENIAL[i]))
            .sum();
        let there = (from.x, from.y);
        gain / ((dist(here, there) + dist(there, at(to))) / LY_PER_YEAR + 2.0)
    }

    fn best(&self, here: (f32, f32), room: u32) -> Option<Job<'a>> {
        let marks = self
            .marks
            .iter()
            .filter(|p| !self.taken.contains(&p.id) && !self.avoid.contains_key(&p.id));
        marks
            .flat_map(|&from| self.yards.iter().map(move |&to| (from, to)))
            .map(|(from, to)| Job {
                from,
                to,
                score: self.score(here, from, to, room),
            })
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .filter(|j| j.score > 0.0)
    }

    /// The robbery a looping convoy is on.
    fn current(&self, f: &Fleet) -> Option<(&'a PlanetReportView, &'a Planet)> {
        let [a, b] = f.waypoints.as_slice() else {
            return None;
        };
        let (steal, drop) = if a.task == WaypointTask::StealCargo {
            (a, b)
        } else {
            (b, a)
        };
        let from = self.marks.iter().find(|p| Some(p.id) == steal.planet_id)?;
        let to = self.yards.iter().find(|p| Some(p.id) == drop.planet_id)?;
        Some((from, to))
    }

    /// New orders for a full convoy, or `None` to carry on.
    fn direct(&mut self, f: &Fleet, orders: &mut EmpireOrders) -> Option<PlanetId> {
        let emp = &self.view.empire;
        let here = (f.x, f.y);
        let mines = enemy_mines(self.view);
        let room = fleet_cargo_capacity(f, emp);
        let current = self.current(f);
        let loaded = f.cargo_minerals.total() * 4 > room;
        if let Some((from, to)) = current {
            let resting = dist(here, at(to)) < 1.0;
            let good_enough = || {
                let now = self.score(here, from, to, room);
                now > 0.0 && self.best(here, room).is_none_or(|j| j.score < now * 1.5)
            };
            // Guards come and go, so they only matter close to arrival.
            let years_left = dist(here, (from.x, from.y)) / 49.0;
            let guarded = years_left < 2.0 && self.avoid.contains_key(&from.id);
            if loaded || (!guarded && (!resting || good_enough())) {
                self.taken.insert(from.id);
                return Some(from.id);
            }
        }
        if loaded {
            let near = self
                .yards
                .iter()
                .min_by(|a, b| dist(at(a), here).total_cmp(&dist(at(b), here)))?;
            let warp = safe_fuel_warp_t1(f, emp, &mines, at(near), 9);
            let route = vec![stop(near, warp, WaypointTask::UnloadAll)];
            orders.fleet_waypoints.insert(f.id, route);
            orders.fleet_repeat_orders.insert(f.id, false);
            return None;
        }
        let job = self.best(here, room)?;
        let there = (job.from.x, job.from.y);
        let (out, back) = round_trip_warps(f, emp, &mines, there, at(job.to));
        let steal = Waypoint {
            x: there.0,
            y: there.1,
            planet_id: Some(job.from.id),
            target_fleet_id: None,
            warp: out,
            task: WaypointTask::StealCargo,
        };
        let route = vec![steal, stop(job.to, back, WaypointTask::UnloadAll)];
        orders.fleet_waypoints.insert(f.id, route);
        orders.fleet_repeat_orders.insert(f.id, true);
        self.taken.insert(job.from.id);
        Some(job.from.id)
    }
}

fn remember(view: &PlayerView, memory: &mut Memory) {
    let year = view.year;
    for (id, target) in std::mem::take(&mut memory.target) {
        if !view.owned_fleets.iter().any(|f| f.id == id) {
            memory.avoid.insert(target, year + BURNED_YEARS);
        }
    }
    let emp = &view.empire;
    let armed = |d: &ShipDesign| compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed();
    for sf in &view.scanned_fleets {
        if !is_enemy(view, sf.owner) || !sf.ships_by_design.iter().any(|(d, _)| armed(d)) {
            continue;
        }
        let here = |p: &&PlanetReportView| dist((p.x, p.y), (sf.x, sf.y)) < 1.0;
        if let Some(p) = view.planet_reports.iter().find(here) {
            let until = memory.avoid.entry(p.id).or_default();
            *until = (*until).max(year + GUARD_YEARS);
        }
    }
    memory.avoid.retain(|_, until| year < *until);
}

fn afloat(view: &PlayerView, id: DesignId) -> u32 {
    let fleets = view.owned_fleets.iter();
    fleets.filter_map(|f| f.ships.get(&id)).sum()
}

pub fn plan(view: &PlayerView, memory: &mut Memory, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    remember(view, memory);
    let known = |name: &str| {
        let ours = emp.designs.iter().filter(|d| d.name.starts_with(name));
        ours.max_by_key(|d| d.id).map(|d| d.id)
    };
    let (Some(lead), Some(mule)) = (known(LEAD), known(MULE)) else {
        orders
            .new_designs
            .extend(designs(emp, view.year).into_iter().flatten());
        return;
    };

    let avoid = memory.avoid.clone();
    let mut heist = Heist::new(view, &avoid);
    let mut loose = Vec::new();
    for f in view
        .owned_fleets
        .iter()
        .filter(|f| f.ships.contains_key(&lead) || f.ships.contains_key(&mule))
    {
        let leads = f.ships.get(&lead).copied().unwrap_or(0);
        let mules = f.ships.get(&mule).copied().unwrap_or(0);
        // A convoy that lost some freighters still flies.
        if leads > 0
            && (mules >= MULES || memory.target.contains_key(&f.id) || f.waypoints.len() == 2)
        {
            if let Some(target) = heist.direct(f, orders) {
                memory.target.insert(f.id, target);
            }
        } else {
            loose.push(f);
        }
    }

    // New ships gather at one shipyard until they make a convoy.
    let dock = |p: &&&Planet| planet_has_unlimited_dock(p, emp);
    let old = heist
        .yards
        .iter()
        .filter(dock)
        .find(|p| Some(p.id) == memory.den);
    let den = old.or_else(|| heist.yards.iter().find(dock)).copied();
    memory.den = den.map(|p| p.id);
    let Some(den) = den else { return };
    let here = |f: &Fleet| dist((f.x, f.y), at(den)) < 0.5;
    let boss = loose
        .iter()
        .find(|f| here(f) && f.ships.contains_key(&lead));
    for f in &loose {
        if !here(f) {
            let warp = safe_fuel_warp_t1(f, emp, &enemy_mines(view), at(den), 9);
            orders
                .fleet_waypoints
                .insert(f.id, vec![stop(den, warp, WaypointTask::None)]);
        } else if let Some(b) = boss.filter(|b| b.id != f.id && !f.ships.contains_key(&lead)) {
            orders.fleet_ops.push(FleetOp::Merge {
                source_fleet_id: f.id,
                target_fleet_id: b.id,
            });
        }
    }

    // Build only while there is a world worth robbing.
    let worth_it = |j: Job| j.score >= WORTH_A_CONVOY;
    if !heist.best(at(den), CONVOY_ROOM).is_some_and(worth_it) {
        return;
    }
    let queue = orders.planet_queues.entry(den.id);
    let queue = queue.or_insert_with(|| den.queue.clone());
    for (id, most) in [(mule, CONVOYS * MULES), (lead, CONVOYS)] {
        let want = most.saturating_sub(afloat(view, id)).min(2);
        queue.retain(|q| q.kind != QueueItemKind::Ship(id));
        if want > 0 {
            queue.insert(0, BuildQueueItem::new(QueueItemKind::Ship(id), want));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::stealthy_empire;
    use bot_kit::sim_core::rules::cloak_pct_from_points;

    #[test]
    fn convoys_are_unarmed_and_almost_invisible() {
        let emp = stealthy_empire(15);
        for d in designs(&emp, 2500).unwrap() {
            let st = compute_design_stats_for_race(&d, &emp.tech, &emp.race);
            assert!(!st.is_armed());
            assert!(cloak_pct_from_points(st.cloak_pts as f32) >= 97.9);
        }
    }

    #[test]
    fn thieves_fill_up_with_ironium_first() {
        assert_eq!(loot([300, 900, 900], 1_000), [300, 700, 0]);
    }
}
