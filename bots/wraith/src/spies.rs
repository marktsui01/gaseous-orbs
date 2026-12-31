//! The spy ring: small cloaked ships that sit in the dark between enemy worlds and watch them with
//! penetrating scanners. Convoys rob the stockpiles they report.

use crate::freight::{afloat, at, dist, enemy_mines, fit, keep_building, shipyard};
use crate::heist;
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_t1::safe_fuel_warp_t1;
use bot_kit::sim_core::rules::{
    cloak_pct_from_points, component_spec, compute_design_stats_for_race, ComponentKind,
};
use bot_kit::sim_core::state::{
    ComponentId, Empire, EmpireOrders, Fleet, HullId, PlanetReportView, PlayerView, ShipDesign,
    SlotAssignment, Waypoint, WaypointTask,
};

const NAME: &str = "Spy ";
/// One way: a spy does not come home.
const TRIP_LY: f32 = 500.0;
const RING: u32 = 8;
/// Spies wait until this many convoy ships are out. Built any earlier, they delay the convoys, and the bot
/// steals less and loses more.
const CONVOY_SHIPS_FIRST: u32 = 12;
/// Some enemies are never worth a convoy. The ring forms by this year all the same.
const LATEST_START: u32 = 2550;
/// The best planetary scanner sees this far. A cloak shrinks it.
const ENEMY_EYES_LY: f32 = 320.0;
/// What a post must be worth to build a spy for it, in kT of minerals watched.
const WORTH_A_SPY: f32 = 1_000.0;

type Spot = (f32, f32);

pub fn is_spy(d: &ShipDesign) -> bool {
    d.name.starts_with(NAME)
}

fn design(emp: &Empire, year: u32) -> Option<ShipDesign> {
    use ComponentId as C;
    let name = format!("{NAME}{year}");
    let scanners = [
        C::ElephantScanner,
        C::RobberBaronScanner,
        C::DolphinScanner,
        C::ChameleonScanner,
    ];
    let cloaks = [C::UltraStealthCloak, C::SuperStealthCloak, C::StealthCloak];
    let builds = scanners
        .iter()
        .flat_map(|&s| cloaks.map(|c| [(1, s, 1), (2, c, 3)]));
    let mut spies = builds.filter_map(|parts| fit(emp, &name, HullId::Frigate, &parts, TRIP_LY));
    // Early on, every spy would be noticed before it saw anything.
    spies.find(|d| {
        let s = senses(d, emp);
        s.sight > s.hide + 5.0
    })
}

#[derive(Clone, Copy)]
struct Senses {
    /// How far the spy sees what is on a planet.
    sight: f32,
    /// How close to an enemy world it is noticed.
    hide: f32,
}

fn senses(d: &ShipDesign, emp: &Empire) -> Senses {
    let reach = |s: &SlotAssignment| match component_spec(s.component).kind {
        ComponentKind::Scanner { pen_range, .. }
        | ComponentKind::ScannerWithStealAndCloak { pen_range, .. } => pen_range,
        _ => 0.0,
    };
    let points = compute_design_stats_for_race(d, &emp.tech, &emp.race).cloak_pts;
    let seen = 1.0 - cloak_pct_from_points(points as f32) / 100.0;
    Senses {
        sight: d.slots.iter().map(reach).fold(0.0, f32::max),
        hide: ENEMY_EYES_LY * seen + 2.0,
    }
}

struct World {
    at: Spot,
    /// What watching it is worth, in kT.
    value: f32,
}

fn worlds(view: &PlayerView) -> Vec<World> {
    let value = |p: &PlanetReportView| match &p.intel {
        None => 300.0,
        Some(i) if i.owner.is_some_and(|o| is_enemy(view, o)) => {
            500.0 + i.surface.map_or(0, |s| s.total()).min(4_000) as f32
        }
        Some(_) => 0.0,
    };
    let worlds = view.planet_reports.iter().map(|p| World {
        at: (p.x, p.y),
        value: value(p),
    });
    worlds.filter(|w| w.value > 0.0).collect()
}

fn watched(worlds: &[World], from: Spot, sight: f32) -> f32 {
    let seen = worlds.iter().filter(|w| dist(w.at, from) < sight);
    seen.map(|w| w.value).sum()
}

/// The dark spot that watches the most, less a little for the flight there.
fn best_post(worlds: &[World], hostile: &[Spot], here: Spot, s: Senses) -> Option<(Spot, f32)> {
    let rings = [s.hide + 1.0, (s.hide + s.sight) / 2.0, s.sight - 2.0];
    let spots = worlds.iter().flat_map(|w| {
        (0..8).flat_map(move |i| {
            let angle = i as f32 * std::f32::consts::FRAC_PI_4;
            rings.map(|r| (w.at.0 + r * angle.cos(), w.at.1 + r * angle.sin()))
        })
    });
    spots
        .filter(|p| p.0 > 1.0 && p.1 > 1.0 && hostile.iter().all(|h| dist(*h, *p) > s.hide))
        .map(|p| {
            (
                p,
                watched(worlds, p, s.sight) / (1.0 + dist(p, here) / 600.0),
            )
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

pub fn plan(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let ours: Vec<&ShipDesign> = emp.designs.iter().filter(|d| is_spy(d)).collect();
    let design_of = |f: &Fleet| ours.iter().copied().find(|d| f.ships.contains_key(&d.id));
    let fleets = view.owned_fleets.iter();
    let ring: Vec<(&Fleet, &ShipDesign)> =
        fleets.filter_map(|f| Some((f, design_of(f)?))).collect();
    let best = ours.iter().max_by_key(|d| d.id).copied();
    let sees_further =
        |new: &ShipDesign| best.is_none_or(|b| senses(new, emp).sight > senses(b, emp).sight);
    orders
        .new_designs
        .extend(design(emp, view.year).filter(sees_further));
    for d in &ours {
        if best.is_some_and(|b| b.id != d.id) && !ring.iter().any(|(_, used)| used.id == d.id) {
            orders.delete_designs.push(d.id);
        }
    }
    let Some(best) = best else { return };

    let mines = enemy_mines(view);
    let owner = |p: &&PlanetReportView| p.intel.as_ref().and_then(|i| i.owner);
    let reports = view.planet_reports.iter();
    let hostile: Vec<Spot> = reports
        .filter(|p| owner(p).is_some_and(|o| is_enemy(view, o)))
        .map(|p| (p.x, p.y))
        .collect();
    let mut unwatched = worlds(view);
    for (f, d) in &ring {
        let here = (f.x, f.y);
        let s = senses(d, emp);
        let mut post = f.waypoints.last().map_or(here, |w| (w.x, w.y));
        // A spy keeps its post until it is in danger or the place is hardly worth watching.
        let exposed = hostile.iter().any(|h| dist(*h, post) <= s.hide);
        let settled = dist(post, here) < 1.0;
        let enough = watched(&unwatched, post, s.sight) * 3.0 + 1_000.0;
        let better = best_post(&unwatched, &hostile, here, s)
            .filter(|(_, value)| exposed || (settled && *value > enough));
        if let Some((spot, _)) = better {
            post = spot;
            let leg = Waypoint {
                x: spot.0,
                y: spot.1,
                planet_id: None,
                target_fleet_id: None,
                warp: safe_fuel_warp_t1(f, emp, &mines, spot, 9),
                task: WaypointTask::None,
            };
            orders.fleet_waypoints.insert(f.id, vec![leg]);
        }
        unwatched.retain(|w| dist(w.at, post) >= s.sight);
    }

    let Some(yard) = shipyard(view) else { return };
    let in_time = afloat(view, heist::is_heist) >= CONVOY_SHIPS_FIRST || view.year >= LATEST_START;
    let wanted = afloat(view, is_spy) < RING
        && in_time
        && best_post(&unwatched, &hostile, at(yard), senses(best, emp))
            .is_some_and(|(_, value)| value > WORTH_A_SPY);
    keep_building(view, orders, best, is_spy, wanted);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::stealthy_empire;

    #[test]
    fn builds_no_spy_that_would_be_noticed_first() {
        assert!(design(&stealthy_empire(8), 2450).is_none());
        let emp = stealthy_empire(15);
        let s = senses(&design(&emp, 2500).unwrap(), &emp);
        assert!(s.sight > 2.0 * s.hide, "sight {}, hide {}", s.sight, s.hide);
    }

    #[test]
    fn a_post_is_in_the_dark_and_watches_both_neighbours() {
        let at = [(500.0, 500.0), (600.0, 500.0)];
        let worlds = at.map(|at| World { at, value: 500.0 });
        let s = Senses {
            sight: 100.0,
            hide: 10.0,
        };
        let (post, _) = best_post(&worlds, &at, (500.0, 400.0), s).unwrap();
        assert!(at.iter().all(|w| (10.0..100.0).contains(&dist(*w, post))));
    }
}
