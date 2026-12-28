//! Second-guesses Expert's fleet orders with battle forecasts.

use crate::forecast::{Forecaster, Side};
use bot_kit::sim_ai::ar_vcr::best_known_enemy_starbase_for_planet;
use bot_kit::sim_ai::ai_t1::{fleet_ideal_warp, safe_fuel_warp_t1};
use bot_kit::sim_core::state::{
    BattlePlan, DesignId, EmpireOrders, Fleet, FleetId, FleetOp, Planet, PlanetReportView,
    PlayerView, ShipDesign, TargetPriority, Waypoint, WaypointTask,
};
use bot_kit::{is_enemy, knob};
use std::collections::BTreeMap;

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
                armed: side.ships.values().any(|s| fc.my_stats(&s.design).is_armed()),
                side,
                route: orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints).clone(),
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
            && p.intel.as_ref().and_then(|i| i.owner).is_some_and(|o| is_enemy(view, o))
    })
}

fn nearest_base(view: &PlayerView, at: (f32, f32)) -> Option<&Planet> {
    view.owned_planets
        .iter()
        .filter(|p| p.starbase.is_some())
        .min_by(|a, b| dist((a.x, a.y), at).total_cmp(&dist((b.x, b.y), at)))
}

pub fn review(view: &PlayerView, orders: &mut EmpireOrders, fc: &Forecaster) {
    let margin = knob("MARGIN", 1.0);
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
            knob("RFLEET", 1.0)
        } else {
            knob("RWORLD", 40.0)
        };
        let theirs = defenders(view, at, radius as f32);
        if theirs.is_empty() {
            continue;
        }
        let Some((tactic, o)) = fc.best_fight(&g.side, &theirs) else {
            continue;
        };
        if knob("TACTIC", 1.0) > 0.0 {
            let plan = orders.fleet_battle_plans.entry(g.leader.id).or_insert(BattlePlan {
                primary: TargetPriority::ArmedShips,
                secondary: TargetPriority::Any,
                tactic,
                disengage_round: 6,
                allow_mine_sweep: true,
            });
            plan.tactic = tactic;
        }
        let good = o.won && o.my_loss_share() < knob("MAXLOSS", 0.5) || o.their_loss >= margin * o.my_loss;
        if knob("DIAG", 0.0) > 0.0 {
            eprintln!("F {} go {} fleet {} sb {} my {:.0} {:.0} opp {:.0} {:.0} d {:.0}", view.year, good, goal.target_fleet_id.is_some(), theirs.starbase.is_some(), o.my_value, o.my_loss, o.their_value, o.their_loss, dist(at, (g.leader.x, g.leader.y)));
        }
        if !good && knob("VETO", 1.0) > 0.0 {
            hold(view, orders, g.leader);
        }
    }
}

/// Where a group will be after this turn's movement.
fn next_position(g: &Group) -> (f32, f32) {
    let here = (g.leader.x, g.leader.y);
    let Some(w) = g.route.first() else { return here };
    let left = dist(here, (w.x, w.y));
    let step = f32::from(w.warp).powi(2);
    if left <= step || matches!(w.task, WaypointTask::Stargate { .. }) {
        (w.x, w.y)
    } else {
        let share = step / left;
        (here.0 + (w.x - here.0) * share, here.1 + (w.y - here.1) * share)
    }
}

/// Enemy warships that look set to reach a point next turn.
fn attackers(view: &PlayerView, at: (f32, f32), fc: &Forecaster) -> Side {
    let slack = knob("SLACK", 15.0) as f32;
    let mut side = Side::default();
    for f in view.scanned_fleets.iter().filter(|f| is_enemy(view, f.owner)) {
        let reach = f32::from(f.warp).powi(2);
        let gap = dist((f.x, f.y), at);
        let coming = if f.warp == 0 {
            gap < 1.0
        } else {
            let along = reach.min(gap);
            gap <= reach + slack
                && dist((f.x + f.heading_dx * along, f.y + f.heading_dy * along), at) <= slack
        };
        if !coming {
            continue;
        }
        for (d, n) in &f.ships_by_design {
            if fc.their_stats(d).is_armed() {
                side.add(d, *n, 0);
            }
        }
    }
    side
}

/// Pulls fleets out of the way of attacks they would lose.
pub fn dodge(view: &PlayerView, orders: &mut EmpireOrders, fc: &Forecaster) {
    let all = groups(view, orders, fc);
    let next: Vec<(f32, f32)> = all.iter().map(next_position).collect();
    let mut done = vec![false; all.len()];
    for i in 0..all.len() {
        if done[i] || !all[i].armed {
            continue;
        }
        let at = next[i];
        if enemy_world(view, at).is_some() {
            continue;
        }
        let theirs = attackers(view, at, fc);
        if theirs.is_empty() {
            continue;
        }
        let here: Vec<usize> = (0..all.len()).filter(|&j| dist(next[j], at) < 0.5).collect();
        let mut mine = Side::default();
        for &j in &here {
            mine.add_side(&all[j].side);
            done[j] = true;
        }
        let base = view.owned_planets.iter().find(|p| dist((p.x, p.y), at) < 0.5).and_then(|p| p.starbase);
        mine.starbase = base.and_then(|id| view.empire.designs.iter().find(|d| d.id == id)).cloned();
        let Some((tactic, stay)) = fc.best_fight(&mine, &theirs) else { return };
        let mut alone = 0.0;
        if mine.starbase.is_some() {
            let only_base = Side { starbase: mine.starbase.clone(), ..Side::default() };
            let Some((_, o)) = fc.best_fight(&only_base, &theirs) else { return };
            alone = o.their_loss - o.my_loss;
        }
        let gain = stay.their_loss * knob("DMARGIN", 1.0) - stay.my_loss - alone;
        if knob("DIAG", 0.0) > 0.0 {
            eprintln!("D {} stay {} base {} n {} my {:.0} {:.0} opp {:.0} {:.0}", view.year, gain >= 0.0, mine.starbase.is_some(), here.len(), stay.my_value, stay.my_loss, stay.their_value, stay.their_loss);
        }
        for &j in &here {
            let f = all[j].leader;
            if !all[j].armed { continue }
            if gain >= 0.0 {
                if let Some(p) = orders.fleet_battle_plans.get_mut(&f.id) { p.tactic = tactic }
                continue;
            }
            let refuge = view.owned_planets.iter()
                .filter(|p| p.starbase.is_some() && dist((p.x, p.y), at) > 1.0)
                .filter(|p| attackers(view, (p.x, p.y), fc).is_empty())
                .min_by(|a, b| dist((a.x, a.y), (f.x, f.y)).total_cmp(&dist((b.x, b.y), (f.x, f.y))));
            if let Some(p) = refuge { go(view, orders, f, p) }
        }
    }
}

/// Sends idle warships at a base out together when they would win somewhere at a low price.
pub fn launch(view: &PlayerView, orders: &mut EmpireOrders, fc: &Forecaster) {
    let all = groups(view, orders, fc);
    for base in view.owned_planets.iter().filter(|p| p.starbase.is_some()) {
        let here = (base.x, base.y);
        let idle: Vec<&Group> = all.iter()
            .filter(|g| g.armed && g.route.is_empty() && dist((g.leader.x, g.leader.y), here) < 0.5)
            .collect();
        let Some(lead) = idle.first() else { continue };
        let mut mine = Side::default();
        idle.iter().for_each(|g| mine.add_side(&g.side));
        if mine.ships.values().map(|s| s.count).sum::<u32>() < knob("LMIN", 4.0) as u32 { continue }
        let mut worlds: Vec<(f32, &PlanetReportView)> = view.planet_reports.iter()
            .filter(|p| p.intel.as_ref().and_then(|i| i.owner).is_some_and(|o| is_enemy(view, o)))
            .map(|p| (dist((p.x, p.y), here), p))
            .collect();
        worlds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<(f64, &PlanetReportView)> = None;
        for (away, p) in worlds.into_iter().take(5) {
            let theirs = defenders(view, (p.x, p.y), knob("RWORLD", 40.0) as f32);
            let mut worth = f64::from(p.intel.as_ref().and_then(|i| i.estimated_pop).unwrap_or(0)) / 100.0 + 500.0;
            if !theirs.is_empty() {
                let Some((_, o)) = fc.best_fight(&mine, &theirs) else { return };
                if !o.won || o.my_loss_share() > knob("LMAX", 0.25) { continue }
                worth += o.their_loss - o.my_loss;
            }
            let score = worth / f64::from(away + 50.0);
            if best.is_none_or(|b| score > b.0) { best = Some((score, p)) }
        }
        let Some((_, p)) = best else { continue };
        for g in idle.iter().skip(1) {
            orders.fleet_ops.push(FleetOp::Merge { source_fleet_id: g.leader.id, target_fleet_id: lead.leader.id });
            orders.fleet_waypoints.remove(&g.leader.id);
        }
        let warp = idle.iter().map(|g| safe_fuel_warp_t1(g.leader, &view.empire, &[], (p.x, p.y), fleet_ideal_warp(g.leader, &view.empire))).min().unwrap_or(5);
        orders.fleet_waypoints.insert(lead.leader.id, vec![Waypoint { x: p.x, y: p.y, planet_id: Some(p.id), target_fleet_id: None, warp, task: WaypointTask::None }]);
    }
}

/// Keeps unescorted bombers at home while enemy warships are close to where they are going.
pub fn shelter_bombers(view: &PlayerView, orders: &mut EmpireOrders, fc: &Forecaster) {
    let all = groups(view, orders, fc);
    let next: Vec<(f32, f32)> = all.iter().map(next_position).collect();
    for (g, &at) in all.iter().zip(&next) {
        let bombs = g.side.ships.values().any(|s| { let st = fc.my_stats(&s.design); st.bomb_power + st.bomb_smart_pop > 0 });
        if g.armed || !bombs || g.route.is_empty() { continue }
        if all.iter().zip(&next).any(|(o, &p)| o.armed && dist(p, at) < 0.5) { continue }
        let danger = view.scanned_fleets.iter().any(|f| {
            is_enemy(view, f.owner) && dist((f.x, f.y), at) <= knob("BRANGE", 60.0) as f32
                && f.ships_by_design.iter().any(|(d, _)| fc.their_stats(d).is_armed())
        });
        if danger { hold(view, orders, g.leader) }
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
