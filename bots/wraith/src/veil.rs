//! Hides our attacks. A cloaked fleet on its way to an enemy world stops first at a spot out of the
//! enemy's sight, one year's flight from the target. Nobody sees it until it arrives.

use crate::freight::dist;
use bot_kit::is_enemy;
use bot_kit::sim_core::rules::{compute_design_stats_for_race, planet_scanner_ranges_for_race};
use bot_kit::sim_core::state::{
    EmpireOrders, Fleet, PlanetReportView, PlayerView, RaceConfig, Waypoint, WaypointTask,
};
use bot_kit::sim_core::visibility::fleet_cloak_pct;
use std::f32::consts::TAU;

/// Extra light years a fleet will fly to stay hidden.
const DETOUR: f32 = 100.0;
/// Every `Ss` ship has this much cloak or more, in percent. Below it there is nothing to hide.
const MIN_CLOAK: f32 = 74.0;
/// Directions to look for a waiting spot in.
const DIRECTIONS: u8 = 24;

type Point = (f32, f32);

fn hostile(p: &PlanetReportView, view: &PlayerView) -> bool {
    let owner = p.intel.as_ref().and_then(|i| i.owner);
    owner.is_some_and(|o| is_enemy(view, o))
}

fn is_armed(f: &Fleet, view: &PlayerView) -> bool {
    let emp = &view.empire;
    let ours = emp.designs.iter().filter(|d| f.ships.contains_key(&d.id));
    ours.into_iter()
        .any(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed())
}

/// How far from an enemy world a fleet with this cloak is seen. We cannot know the enemy's tech, so
/// this uses ours.
fn sight(view: &PlayerView, cloak_pct: f32) -> f32 {
    let (normal, pen) = planet_scanner_ranges_for_race(&view.empire.tech, &RaceConfig::default());
    normal.max(pen) * (1.0 - cloak_pct / 100.0) + 4.0
}

/// Distance from `p` to the line between `a` and `b`.
fn off_course(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).max(0.01);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0);
    dist(p, (a.0 + t * dx, a.1 + t * dy))
}

/// The nearest spot no enemy world can see, at most `jump` from the target, preferably with a dark way in.
fn waiting_spot(view: &PlayerView, from: Point, to: Point, jump: f32, sight: f32) -> Option<Point> {
    let worlds = view.planet_reports.iter().filter(|p| hostile(p, view));
    let worlds: Vec<Point> = worlds.map(|p| (p.x, p.y)).collect();
    let far = jump * 0.97;
    let near = (sight + 1.0).min(far);
    let on_map = |s: &Point| {
        (1.0..view.width - 1.0).contains(&s.0) && (1.0..view.height - 1.0).contains(&s.1)
    };
    let cost = |s: Point| {
        let seen_en_route = worlds.iter().filter(|w| off_course(**w, from, s) < sight);
        dist(from, s) + 60.0 * seen_en_route.count() as f32
    };
    (0..DIRECTIONS)
        .flat_map(|i| [(i, far), (i, near)])
        .map(|(i, r)| {
            let a = f32::from(i) * TAU / f32::from(DIRECTIONS);
            (to.0 + r * a.cos(), to.1 + r * a.sin())
        })
        .filter(on_map)
        .filter(|s| worlds.iter().all(|w| dist(*w, *s) >= sight))
        .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
}

/// The same attack by way of a waiting spot. `None` leaves the order alone.
fn hidden_route(view: &PlayerView, f: &Fleet, route: &[Waypoint]) -> Option<Vec<Waypoint>> {
    let detoured = match f.waypoints.as_slice() {
        [a, b] if a.planet_id.is_none() && a.target_fleet_id.is_none() => Some((a, b)),
        _ => None,
    };
    let goal = match route {
        [goal] => goal,
        [_, goal] if detoured.is_some() && route == f.waypoints => goal,
        _ => return None,
    };
    let target = goal.planet_id.filter(|_| goal.target_fleet_id.is_none())?;
    let known = view.planet_reports.iter().find(|p| p.id == target);
    let cloak = fleet_cloak_pct(f, &view.empire);
    if !known.is_some_and(|p| hostile(p, view)) || cloak < MIN_CLOAK || !is_armed(f, view) {
        return None;
    }
    let (here, to) = ((f.x, f.y), (goal.x, goal.y));
    let (jump, sight) = (f32::from(goal.warp).powi(2), sight(view, cloak));
    let direct = dist(here, to);
    if direct <= jump || sight >= jump {
        return None;
    }
    // Stay on course for a spot chosen earlier. Changing it would cost an action every year.
    if let Some((a, b)) = detoured.filter(|(_, b)| b.planet_id == Some(target)) {
        let spot = (a.x, a.y);
        if dist(spot, to) <= jump && dist(spot, here) > 0.5 && b.task == goal.task {
            return Some(f.waypoints.clone());
        }
    }
    let spot = waiting_spot(view, here, to, jump, sight)?;
    if dist(here, spot) + dist(spot, to) > direct + DETOUR {
        return None;
    }
    let wait = Waypoint {
        x: spot.0,
        y: spot.1,
        planet_id: None,
        target_fleet_id: None,
        warp: goal.warp,
        task: WaypointTask::None,
    };
    Some(vec![wait, goal.clone()])
}

/// Reroutes every attack by an armed fleet in `view`.
pub fn draw(view: &PlayerView, orders: &mut EmpireOrders) {
    for f in &view.owned_fleets {
        let route = orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints);
        if let Some(hidden) = hidden_route(view, f, route) {
            orders.fleet_waypoints.insert(f.id, hidden);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::view_with_enemies;

    #[test]
    fn waits_in_the_dark_within_one_jump() {
        let view = view_with_enemies(&[(500.0, 500.0), (560.0, 500.0)]);
        let spot = waiting_spot(&view, (100.0, 500.0), (500.0, 500.0), 81.0, 40.0).unwrap();
        assert!(dist(spot, (500.0, 500.0)) <= 81.0);
        for world in [(500.0, 500.0), (560.0, 500.0)] {
            assert!(dist(spot, world) >= 40.0);
        }
        // It waits on our side of the target, not behind it.
        assert!(spot.0 < 500.0);
    }

    #[test]
    fn gives_up_when_everywhere_is_watched() {
        let ring: Vec<Point> = (0..12)
            .map(|i| f32::from(i as u8) * TAU / 12.0)
            .map(|a| (500.0 + 60.0 * a.cos(), 500.0 + 60.0 * a.sin()))
            .chain([(500.0, 500.0)])
            .collect();
        let view = view_with_enemies(&ring);
        assert!(waiting_spot(&view, (100.0, 500.0), (500.0, 500.0), 81.0, 62.0).is_none());
    }
}
