//! Second-guesses Expert's fleet orders with battle forecasts.

use crate::forecast::{Forecaster, Side};
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_t1::{fleet_ideal_warp, safe_fuel_warp_t1};
use bot_kit::sim_ai::ar_vcr::best_known_enemy_starbase_for_planet;
use bot_kit::sim_core::state::{
    BattlePlan, DesignId, EmpireOrders, Fleet, FleetId, FleetOp, Planet, PlanetReportView,
    PlayerView, ShipDesign, TargetPriority, Waypoint, WaypointTask,
};
use std::collections::BTreeMap;

/// Enemy ships this close to a world, in light years, are expected to help defend it.
const DEFENDER_RANGE: f32 = 40.0;
/// A win is still refused when it costs more than this share of the fleet.
const MAX_LOSS_IF_WON: f64 = 0.5;

/// Fleets that will move as one, counting this turn's merges.
struct Group<'a> {
    leader: &'a Fleet,
    side: Side,
    route: Vec<Waypoint>,
    armed: bool,
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn groups<'a>(view: &'a PlayerView, orders: &EmpireOrders, fc: &Forecaster) -> Vec<Group<'a>> {
    let designs: BTreeMap<DesignId, &ShipDesign> =
        view.empire.designs.iter().map(|d| (d.id, d)).collect();
    let mut into: BTreeMap<FleetId, FleetId> = BTreeMap::new();
    for op in &orders.fleet_ops {
        if let FleetOp::Merge {
            source_fleet_id,
            target_fleet_id,
        } = op
        {
            into.insert(*source_fleet_id, *target_fleet_id);
        }
    }
    let leader_of = |mut id: FleetId| {
        for _ in 0..8 {
            match into.get(&id) {
                Some(&next) => id = next,
                None => break,
            }
        }
        id
    };
    let mut sides: BTreeMap<FleetId, Side> = BTreeMap::new();
    for f in &view.owned_fleets {
        let side = sides.entry(leader_of(f.id)).or_default();
        for (id, &n) in &f.ships {
            if let Some(d) = designs.get(id) {
                side.add(d, n, f.armor_damage.get(id).copied().unwrap_or(0));
            }
        }
    }
    view.owned_fleets
        .iter()
        .filter_map(|f| {
            let side = sides.remove(&f.id)?;
            Some(Group {
                leader: f,
                armed: side
                    .ships
                    .values()
                    .any(|s| fc.my_stats(&s.design).is_armed()),
                side,
                route: orders
                    .fleet_waypoints
                    .get(&f.id)
                    .unwrap_or(&f.waypoints)
                    .clone(),
            })
        })
        .collect()
}

/// Enemy ships within `radius` of a point, plus the starbase there.
fn defenders(view: &PlayerView, at: (f32, f32), radius: f32) -> Side {
    let mut side = Side::default();
    for f in &view.scanned_fleets {
        if is_enemy(view, f.owner) && dist((f.x, f.y), at) <= radius {
            for (d, n) in &f.ships_by_design {
                side.add(d, *n, 0);
            }
        }
    }
    side.starbase = enemy_world(view, at)
        .filter(|p| p.intel.as_ref().is_some_and(|i| i.has_starbase))
        .and_then(|p| {
            let pop = p.intel.as_ref().and_then(|i| i.estimated_pop);
            best_known_enemy_starbase_for_planet(view, p.x, p.y, pop.unwrap_or(100_000))
        });
    side
}

fn enemy_world(view: &PlayerView, at: (f32, f32)) -> Option<&PlanetReportView> {
    view.planet_reports.iter().find(|p| {
        dist((p.x, p.y), at) < 0.5
            && p.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| is_enemy(view, o))
    })
}

fn nearest_base(view: &PlayerView, at: (f32, f32)) -> Option<&Planet> {
    view.owned_planets
        .iter()
        .filter(|p| p.starbase.is_some())
        .min_by(|a, b| dist((a.x, a.y), at).total_cmp(&dist((b.x, b.y), at)))
}

/// Calls off attacks and chases that the forecast says are bad trades, and sets the better battle
/// tactic for the rest.
pub fn review(view: &PlayerView, orders: &mut EmpireOrders, fc: &Forecaster) {
    for g in groups(view, orders, fc) {
        if !g.armed {
            continue;
        }
        let Some(goal) = g.route.last() else { continue };
        let at = match goal.target_fleet_id {
            Some(id) => match view.scanned_fleets.iter().find(|f| f.id == id) {
                Some(f) => (f.x, f.y),
                None => continue,
            },
            None if enemy_world(view, (goal.x, goal.y)).is_some() => (goal.x, goal.y),
            None => continue,
        };
        let radius = if goal.target_fleet_id.is_some() {
            1.0
        } else {
            DEFENDER_RANGE
        };
        let theirs = defenders(view, at, radius);
        if theirs.is_empty() {
            continue;
        }
        let Some((tactic, o)) = fc.best_fight(&g.side, &theirs) else {
            continue;
        };
        let plan = orders
            .fleet_battle_plans
            .entry(g.leader.id)
            .or_insert(BattlePlan {
                primary: TargetPriority::ArmedShips,
                secondary: TargetPriority::Any,
                tactic,
                disengage_round: 6,
                allow_mine_sweep: true,
            });
        plan.tactic = tactic;
        let good = (o.won && o.my_loss_share() < MAX_LOSS_IF_WON) || o.their_loss >= o.my_loss;
        if !good {
            hold(view, orders, g.leader);
        }
    }
}

/// Waits at the nearest starbase.
fn hold(view: &PlayerView, orders: &mut EmpireOrders, f: &Fleet) {
    if let Some(base) = nearest_base(view, (f.x, f.y)) {
        go(view, orders, f, base);
    }
}

fn go(view: &PlayerView, orders: &mut EmpireOrders, f: &Fleet, base: &Planet) {
    let to = (base.x, base.y);
    let route = if dist(to, (f.x, f.y)) < 0.5 {
        Vec::new()
    } else {
        vec![Waypoint {
            x: base.x,
            y: base.y,
            planet_id: Some(base.id),
            target_fleet_id: None,
            warp: safe_fuel_warp_t1(f, &view.empire, &[], to, fleet_ideal_warp(f, &view.empire)),
            task: WaypointTask::None,
        }]
    };
    orders.fleet_waypoints.insert(f.id, route);
}
