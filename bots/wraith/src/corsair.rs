//! Robs freighters in flight. Corsairs are cloaked, unarmed Rogues with a Pick Pocket scanner. They prowl
//! the enemy's trade lanes, ride along unseen with a freighter until it loads, empty its hold and vanish.

use crate::freight::{afloat, at, dist, enemy_mines, fit, keep_building, stop, yards};
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_t1::{planet_can_refuel, safe_fuel_warp_t1};
use bot_kit::sim_core::rules::compute_design_stats_for_race;
use bot_kit::sim_core::state::{
    ComponentId, Empire, EmpireOrders, Fleet, FleetId, HullId, Minefield, Planet, PlanetReportView,
    PlayerView, RaceConfig, ScannedFleet, ShipDesign, Waypoint, WaypointTask,
};
use bot_kit::sim_core::turn::{fleet_cargo_capacity, fleet_fuel_capacity};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const NAME: &str = "Corsair ";
const TRIP_LY: f32 = 900.0;
/// Fewest and most corsairs. In between there is one for each enemy freighter under way.
const CREW: (u32, u32) = (12, 36);
/// Freighters with less room than this, in kT, are not worth the trip.
const SMALL_FRY: u32 = 200;
/// How long to ride along with a freighter that stays empty, and to leave it alone afterwards.
const RIDE_YEARS: u32 = 20;
const DRY_YEARS: u32 = 6;
/// Our race has Cheap Engines. Above this warp they fail to start one year in ten.
const RELIABLE_WARP: u8 = 6;
/// Sightings of freighters to remember. They show where the lanes are.
const LANE_MEMORY: usize = 40;
const LANE_WIDTH: f32 = 80.0;

#[derive(Default, Serialize, Deserialize)]
pub struct Memory {
    /// The freighter each corsair went for last year, and its own cargo then.
    hunt: BTreeMap<FleetId, (FleetId, u32)>,
    /// Years each corsair has ridden along with its freighter.
    ride: BTreeMap<FleetId, u32>,
    /// Freighters to leave alone until the given year.
    dry: BTreeMap<FleetId, u32>,
    lanes: VecDeque<(u16, u16)>,
    /// Freighters seen under way in a usual year.
    #[serde(default)]
    traffic: f32,
}

pub fn is_corsair(d: &ShipDesign) -> bool {
    d.name.starts_with(NAME)
}

fn design(emp: &Empire, year: u32) -> Option<ShipDesign> {
    use ComponentId as C;
    let name = format!("{NAME}{year}");
    for scanner in [C::RobberBaronScanner, C::PickPocketScanner] {
        for pod in [C::MultiCargoPod, C::SuperCargoPod, C::CargoPod] {
            for cloak in [C::UltraStealthCloak, C::SuperStealthCloak, C::StealthCloak] {
                let parts = [
                    (3, scanner, 1),
                    (4, pod, 2),
                    (5, pod, 2),
                    (7, cloak, 1),
                    (8, cloak, 1),
                ];
                let found = fit(emp, &name, HullId::Rogue, &parts, TRIP_LY);
                if found.is_some() {
                    return found;
                }
            }
        }
    }
    None
}

/// More corsairs than freighters only take shipyard time from the raiders and convoys.
fn crew_for(traffic: f32) -> u32 {
    (traffic as u32).clamp(CREW.0, CREW.1)
}

/// Clearly more room or a clearly better cloak.
fn is_better(new: &ShipDesign, old: &ShipDesign, emp: &Empire) -> bool {
    let stats = |d| compute_design_stats_for_race(d, &emp.tech, &emp.race);
    let (new, old) = (stats(new), stats(old));
    new.cargo_capacity * 4 >= old.cargo_capacity * 5 || new.cloak_pts >= old.cloak_pts + 300
}

/// Where the fleet will be if it flies on as it did last year.
fn ahead(sf: &ScannedFleet, years: f32) -> (f32, f32) {
    (sf.x + sf.heading_dx * years, sf.y + sf.heading_dy * years)
}

fn years_to_catch(here: (f32, f32), sf: &ScannedFleet) -> Option<u32> {
    (1..=8).find(|&t| dist(here, ahead(sf, t as f32)) <= 81.0 * t as f32)
}

/// The slowest warp that keeps up with a freighter.
fn riding_warp(freighter: u8) -> u8 {
    if freighter > RELIABLE_WARP {
        (freighter + 1).min(9)
    } else {
        RELIABLE_WARP
    }
}

struct Prey<'a> {
    fleet: &'a ScannedFleet,
    room: u32,
}

/// Enemy freighters without an escort.
fn prey(view: &PlayerView) -> Vec<Prey<'_>> {
    // The owner's race would change little here.
    let race = RaceConfig::default();
    let stats = |d| compute_design_stats_for_race(d, &view.empire.tech, &race);
    let hostile = view.scanned_fleets.iter();
    let hostile = hostile.filter(|s| is_enemy(view, s.owner));
    let (armed, unarmed): (Vec<_>, Vec<_>) =
        hostile.partition(|s| s.ships_by_design.iter().any(|(d, _)| stats(d).is_armed()));
    let escorted = |sf: &ScannedFleet| {
        let (now, next) = ((sf.x, sf.y), ahead(sf, 1.0));
        let near = |g: &&ScannedFleet| dist((g.x, g.y), now).min(dist((g.x, g.y), next)) < 1.0;
        armed.iter().any(near)
    };
    let prey = unarmed.into_iter().map(|fleet| {
        let ships = fleet.ships_by_design.iter();
        let room = ships.map(|(d, n)| stats(d).cargo_capacity * n).sum();
        Prey { fleet, room }
    });
    prey.filter(|p| p.room >= SMALL_FRY && !escorted(p.fleet))
        .collect()
}

/// Whether the fleet will be under an enemy starbase's guns next year.
fn meets_a_base(view: &PlayerView, sf: &ScannedFleet) -> bool {
    let step = sf.heading_dx.hypot(sf.heading_dy);
    let base = |p: &&PlanetReportView| {
        let hostile = |o| is_enemy(view, o);
        let intel = p.intel.as_ref();
        intel.is_some_and(|i| i.has_starbase && i.owner.is_some_and(hostile))
    };
    view.planet_reports.iter().filter(base).any(|p| {
        let to = dist((p.x, p.y), (sf.x, sf.y));
        let on_course = || dist(ahead(sf, to / step.max(1.0)), (p.x, p.y)) < 5.0;
        to < 1.0 || (to <= step * 1.3 && on_course())
    })
}

/// Looks at how last year's hunts went. Returns the corsairs that ride along with a freighter now.
fn follow_up(
    view: &PlayerView,
    memory: &mut Memory,
    crew: &[&Fleet],
) -> BTreeMap<FleetId, FleetId> {
    let mut riding = BTreeMap::new();
    memory.dry.retain(|_, until| view.year < *until);
    memory.ride.retain(|id, _| crew.iter().any(|f| f.id == *id));
    for (id, (target, had)) in std::mem::take(&mut memory.hunt) {
        let Some(f) = crew.iter().find(|f| f.id == id) else {
            continue;
        };
        let sf = view.scanned_fleets.iter().find(|s| s.id == target);
        let aboard = sf.is_some_and(|s| dist((s.x, s.y), (f.x, f.y)) < 1.0);
        if !aboard && f.cargo_minerals.total() <= had {
            memory.ride.remove(&id);
            continue;
        }
        let years = memory.ride.entry(id).or_default();
        *years += 1;
        if aboard && *years <= RIDE_YEARS {
            riding.insert(id, target);
        } else {
            memory.ride.remove(&id);
            memory.dry.insert(target, view.year + DRY_YEARS);
        }
    }
    riding
}

fn nearest<'a>(planets: &[&'a Planet], here: (f32, f32)) -> Option<&'a Planet> {
    let closer = |a: &&&Planet, b: &&&Planet| dist(at(a), here).total_cmp(&dist(at(b), here));
    planets.iter().min_by(closer).copied()
}

/// The spot with the most traffic for the flight there, when it is much busier than here.
fn busiest_lane(lanes: &VecDeque<(u16, u16)>, f: &Fleet) -> Option<(f32, f32)> {
    let spots = || lanes.iter().map(|&(x, y)| (f32::from(x), f32::from(y)));
    let traffic = |p| spots().filter(|l| dist(*l, p) < LANE_WIDTH).count() as f32;
    let here = (f.x, f.y);
    let worth = |p| traffic(p) / (dist(p, here) + 150.0);
    let spot = spots().max_by(|a, b| worth(*a).total_cmp(&worth(*b)))?;
    // A corsair on its way somewhere quiet keeps going unless this is clearly better.
    let bound = f.waypoints.first().filter(|w| w.target_fleet_id.is_none());
    let going = bound.map_or(0.0, |w| traffic((w.x, w.y)));
    (traffic(spot) > 2.0 * traffic(here) && traffic(spot) > 1.5 * going).then_some(spot)
}

struct Captain<'a> {
    view: &'a PlayerView,
    marks: Vec<Prey<'a>>,
    mines: Vec<&'a Minefield>,
    docks: Vec<&'a Planet>,
    ports: Vec<&'a Planet>,
    /// Freighters another corsair is after.
    taken: BTreeSet<FleetId>,
}

impl Captain<'_> {
    fn hunt(&mut self, f: &Fleet, sf: &ScannedFleet, warp: u8, memory: &mut Memory) -> Waypoint {
        self.taken.insert(sf.id);
        memory.hunt.insert(f.id, (sf.id, f.cargo_minerals.total()));
        Waypoint {
            x: sf.x,
            y: sf.y,
            planet_id: None,
            target_fleet_id: Some(sf.id),
            warp,
            task: WaypointTask::StealCargo,
        }
    }

    /// The freighter with the most to take for each year of the chase.
    fn best_mark(&self, f: &Fleet, room: u32, memory: &Memory) -> Option<(u32, &ScannedFleet)> {
        let current = f.waypoints.first().and_then(|w| w.target_fleet_id);
        let free = |id| !self.taken.contains(&id) && !memory.dry.contains_key(&id);
        let marks = self.marks.iter().filter(|m| free(m.fleet.id));
        let rated = marks.filter_map(|m| {
            let years = years_to_catch((f.x, f.y), m.fleet)?;
            let keep = if Some(m.fleet.id) == current {
                1.5
            } else {
                1.0
            };
            let worth = m.room.min(room) as f32 * keep / (years as f32 + 1.0);
            Some((worth, years, m.fleet))
        });
        let best = rated.max_by(|a, b| a.0.total_cmp(&b.0))?;
        Some((best.1, best.2))
    }

    /// New orders for one corsair, or `None` to carry on.
    fn direct(
        &mut self,
        f: &Fleet,
        rides: Option<FleetId>,
        memory: &mut Memory,
    ) -> Option<Waypoint> {
        let view = self.view;
        let emp = &view.empire;
        let here = (f.x, f.y);
        let (hold, cargo) = (fleet_cargo_capacity(f, emp), f.cargo_minerals.total());
        let low = f.fuel * 4 < fleet_fuel_capacity(f, emp);
        let hungry = cargo * 10 < hold * 7 && !low;
        if let Some(target) = rides {
            let mark = self.marks.iter().map(|m| m.fleet).find(|s| s.id == target);
            let safe =
                mark.filter(|s| hungry && !self.taken.contains(&s.id) && !meets_a_base(view, s));
            if let Some(sf) = safe {
                let sf = sf.clone();
                return Some(self.hunt(f, &sf, riding_warp(sf.warp), memory));
            }
            memory.ride.remove(&f.id);
            memory.dry.insert(target, view.year + DRY_YEARS / 2);
        }
        if hungry {
            let mark = self.best_mark(f, hold - cargo, memory);
            if let Some((_, sf)) = mark.filter(|m| cargo * 4 < hold || m.0 <= 3) {
                let sf = sf.clone();
                let warp = safe_fuel_warp_t1(f, emp, &self.mines, ahead(&sf, 1.0), 9);
                return Some(self.hunt(f, &sf, warp, memory));
            }
        }
        let home = if cargo * 4 >= hold {
            nearest(&self.docks, here)
        } else if low {
            nearest(&self.ports, here)
        } else {
            let (x, y) = busiest_lane(&memory.lanes, f)?;
            return Some(Waypoint {
                x,
                y,
                planet_id: None,
                target_fleet_id: None,
                warp: safe_fuel_warp_t1(f, emp, &self.mines, (x, y), 9),
                task: WaypointTask::None,
            });
        };
        let port = home.filter(|p| cargo > 0 || dist(at(p), here) >= 0.5)?;
        let task = if cargo > 0 {
            WaypointTask::UnloadAll
        } else {
            WaypointTask::None
        };
        let warp = safe_fuel_warp_t1(f, emp, &self.mines, at(port), 9);
        Some(stop(port, warp, task))
    }
}

pub fn plan(view: &PlayerView, memory: &mut Memory, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let marks = prey(view);
    for m in marks.iter().filter(|m| m.fleet.warp > 0) {
        let spot = (m.fleet.x as u16, m.fleet.y as u16);
        memory.lanes.push_back(spot);
    }
    let under_way = marks.iter().filter(|m| m.fleet.warp > 0).count();
    memory.traffic += (under_way as f32 - memory.traffic) * 0.1;
    let old = memory.lanes.len().saturating_sub(LANE_MEMORY);
    memory.lanes.drain(..old);

    let ours: Vec<&ShipDesign> = emp.designs.iter().filter(|d| is_corsair(d)).collect();
    let sails = |f: &Fleet, d: &ShipDesign| f.ships.contains_key(&d.id);
    let fleets = view.owned_fleets.iter();
    let mut crew: Vec<&Fleet> = fleets
        .filter(|f| ours.iter().any(|d| sails(f, d)))
        .collect();
    let best = ours.iter().max_by_key(|d| d.id).copied();
    let new = design(emp, view.year);
    orders
        .new_designs
        .extend(new.filter(|new| best.is_none_or(|old| is_better(new, old, emp))));
    for d in &ours {
        if best.is_some_and(|b| b.id != d.id) && !crew.iter().any(|f| sails(f, d)) {
            orders.delete_designs.push(d.id);
        }
    }
    let Some(best) = best else { return };

    let riding = follow_up(view, memory, &crew);
    let worlds = view.owned_planets.iter();
    let mut captain = Captain {
        view,
        marks,
        mines: enemy_mines(view),
        docks: yards(view),
        ports: worlds.filter(|p| planet_can_refuel(p, emp)).collect(),
        taken: BTreeSet::new(),
    };
    // Corsairs already on a hunt choose first, so two never swap freighters.
    let hunts = |f: &Fleet| {
        f.waypoints
            .first()
            .is_some_and(|w| w.target_fleet_id.is_some())
    };
    crew.sort_by_key(|f| (!hunts(f), f.id));
    for f in &crew {
        if let Some(leg) = captain.direct(f, riding.get(&f.id).copied(), memory) {
            orders.fleet_waypoints.insert(f.id, vec![leg]);
        }
    }
    let wanted = afloat(view, is_corsair) < crew_for(memory.traffic) && memory.lanes.len() >= 5;
    keep_building(view, orders, best, is_corsair, wanted);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn freighter(warp: u8, dx: f32) -> ScannedFleet {
        ScannedFleet {
            id: 9,
            owner: 2,
            name: String::new(),
            x: 100.0,
            y: 100.0,
            total_ships: 1,
            ships_by_design: vec![],
            estimated_mass: 0,
            warp,
            heading_dx: dx,
            heading_dy: 0.0,
        }
    }

    #[test]
    fn leads_a_freighter_by_its_yearly_move() {
        let sf = freighter(6, 36.0);
        assert_eq!(ahead(&sf, 2.0), (172.0, 100.0));
        // Head on, it comes to us. From behind, the gap closes by 45 ly a year.
        assert_eq!(years_to_catch((210.0, 100.0), &sf), Some(1));
        assert_eq!(years_to_catch((0.0, 100.0), &sf), Some(3));
    }

    #[test]
    fn the_crew_grows_with_the_traffic() {
        assert_eq!([0.0, 13.9, 25.2, 90.0].map(crew_for), [12, 13, 25, 36]);
    }

    #[test]
    fn rides_no_faster_than_it_must() {
        assert_eq!([0, 5, 6].map(riding_warp), [6, 6, 6]);
        assert_eq!([7, 9].map(riding_warp), [8, 9]);
    }
}
