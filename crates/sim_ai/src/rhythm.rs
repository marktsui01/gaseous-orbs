//! Plays at a human pace: one busy year in five, and only the most useful work in between.
//!
//! Expert plans as if orders were free: it re-aims mineral packets and rewrites shipyard queues every
//! year. Here each year has an allowance of actions. Work is ranked, and what does not fit is dropped.
//! Expert plans afresh every year, so anything dropped that still matters comes back by itself.

use sim_core::rules::compute_design_stats_for_race;
use sim_core::state::{
    BuildQueueItem, DesignId, EmpireOrders, Fleet, FleetId, FleetOp, HullId, MinefieldId, Planet,
    PlanetId, PlayerView, QueueItemKind, ShipDesign, Waypoint, WaypointTask,
};
use std::collections::{BTreeMap, BTreeSet};

const BUSY_EVERY: u32 = 5;
/// Expansion decides the game, so quiet years stay a little busier until the borders settle.
const EXPANSION_YEARS: u32 = 120;
const BUSY_DETONATIONS: usize = 30;
const QUIET_DETONATIONS: usize = 4;

/// How many things a player gets done in a year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attention {
    /// Every fifth year.
    pub busy: usize,
    /// The other years, once expansion is over.
    pub quiet: usize,
    /// The other years until then.
    pub expansion: usize,
}

impl Attention {
    fn in_year(self, year: u32) -> usize {
        if is_busy(year) {
            self.busy
        } else if year < EXPANSION_YEARS {
            self.expansion
        } else {
            self.quiet
        }
    }
}

fn is_busy(year: u32) -> bool {
    year.is_multiple_of(BUSY_EVERY)
}

/// One thing a player would do in one go, and the actions it takes.
enum Job {
    Fleet(FleetId, Vec<usize>),
    Queue(PlanetId),
    Packet(PlanetId),
    Detonate(MinefieldId),
}

/// Lower goes first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Pressing,
    Useful,
    Housekeeping,
}

/// Within a rank, earlier kinds go first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Settlers,
    Warships,
    Haulers,
    Queues,
    Detonations,
    Layer,
    Packets,
}

/// Keeps the most useful orders within this year's allowance. `worth` is what each detonation should
/// destroy, for the fields where that is known.
pub fn pace(
    view: &PlayerView,
    attention: Attention,
    mut wanted: EmpireOrders,
    worth: &BTreeMap<MinefieldId, f32>,
) -> EmpireOrders {
    let emp = &view.empire;
    let year = view.year.saturating_sub(2400);
    let mut left = attention.in_year(year);
    let mut out = EmpireOrders::default();
    if let Some(f) = wanted.research_field.filter(|f| *f != emp.research_field) {
        out.research_field = Some(f);
        left -= 1;
    }
    if let Some(p) = wanted.research_pct.filter(|p| *p != emp.research_pct) {
        out.research_pct = Some(p);
        left -= 1;
    }
    out.new_designs = wanted.new_designs.iter().take(left).cloned().collect();
    left -= out.new_designs.len();
    if is_busy(year) {
        out.delete_designs = wanted.delete_designs.iter().take(left).copied().collect();
        left -= out.delete_designs.len();
    }

    let value = |id: &MinefieldId| worth.get(id).copied().unwrap_or(0.0);
    let mut best: Vec<_> = wanted.detonate_minefields.iter().copied().collect();
    best.sort_by(|a, b| value(b).total_cmp(&value(a)).then(a.cmp(b)));
    best.truncate(if is_busy(year) {
        BUSY_DETONATIONS
    } else {
        QUIET_DETONATIONS
    });
    wanted.detonate_minefields = best.into_iter().collect();
    let mut jobs = jobs(view, &wanted);
    jobs.sort_by_key(|(rank, order, ..)| (*rank, *order));
    let mut ops: Vec<usize> = Vec::new();
    let probe = std::env::var("JOBS").is_ok();
    for (rank, order, cost, job) in jobs {
        if probe {
            println!("J {} {} {} {} {} {}", year / 50 * 50, if is_busy(year) { "busy" } else { "quiet" }, rank as u8, order.0 as u8, cost, if cost > left { "drop" } else { "keep" });
        }
        if cost > left {
            continue;
        }
        left -= cost;
        match job {
            Job::Fleet(id, mine) => {
                ops.extend(mine);
                if let Some(w) = wanted.fleet_waypoints.get(&id) {
                    out.fleet_waypoints.insert(id, w.clone());
                }
                if let Some(b) = wanted.fleet_battle_plans.get(&id) {
                    out.fleet_battle_plans.insert(id, *b);
                }
                if let Some(r) = wanted.fleet_repeat_orders.get(&id) {
                    out.fleet_repeat_orders.insert(id, *r);
                }
            }
            Job::Queue(id) => {
                out.planet_queues
                    .insert(id, wanted.planet_queues[&id].clone());
            }
            Job::Packet(id) => {
                out.planet_packet_orders
                    .insert(id, wanted.planet_packet_orders[&id]);
            }
            Job::Detonate(id) => {
                out.detonate_minefields.insert(id);
            }
        }
    }
    // Operations depend on each other, so they keep the order they were planned in.
    ops.sort_unstable();
    out.fleet_ops = ops
        .into_iter()
        .map(|i| wanted.fleet_ops[i].clone())
        .collect();
    out
}

/// Every order that changes something, as (rank, order within it, actions, job).
fn jobs(view: &PlayerView, wanted: &EmpireOrders) -> Vec<(Rank, (Kind, i64), usize, Job)> {
    let mut out = Vec::new();
    let mut ops: BTreeMap<FleetId, Vec<usize>> = BTreeMap::new();
    for (i, op) in wanted.fleet_ops.iter().enumerate() {
        ops.entry(acting_fleet(op)).or_default().push(i);
    }
    let warships = designs_where(view, |d| {
        let s = compute_design_stats_for_race(d, &view.empire.tech, &view.empire.race);
        s.is_armed() || s.bomb_power + s.bomb_smart_pop > 0
    });
    let layers = designs_where(view, |d| {
        matches!(d.hull, HullId::MiniMineLayer | HullId::SuperMineLayer)
    });
    for f in &view.owned_fleets {
        let mine = ops.remove(&f.id).unwrap_or_default();
        let route = wanted
            .fleet_waypoints
            .get(&f.id)
            .filter(|w| **w != f.waypoints);
        let plan = wanted
            .fleet_battle_plans
            .get(&f.id)
            .is_some_and(|b| *b != f.battle_plan);
        let repeat = wanted
            .fleet_repeat_orders
            .get(&f.id)
            .is_some_and(|r| *r != f.repeat_orders);
        let cost =
            mine.len() + usize::from(route.is_some()) + usize::from(plan) + usize::from(repeat);
        if cost == 0 {
            continue;
        }
        let war = f.ships.keys().any(|d| warships.contains(d));
        let lays = |w: &Waypoint| matches!(w.task, WaypointTask::LayMines { .. });
        let rank = if is_idle(f) || !mine.is_empty() || route.is_some_and(|r| r.iter().any(lays)) {
            Rank::Pressing
        } else if route.is_some_and(|r| goes_elsewhere(f, r)) {
            Rank::Useful
        } else {
            Rank::Housekeeping
        };
        // Big fleets first, with warships ahead of haulers.
        let size = i64::from(f.total_ships()) * if war { 10 } else { 1 };
        let settles = f.cargo_colonists > 0 || (f.total_ships() == 1 && !war && !mine.is_empty());
        let kind = if f.ships.keys().any(|d| layers.contains(d)) {
            Kind::Layer
        } else if settles {
            Kind::Settlers
        } else if war {
            Kind::Warships
        } else {
            Kind::Haulers
        };
        let order = (kind, -size);
        out.push((rank, order, cost, Job::Fleet(f.id, mine)));
    }
    for p in &view.owned_planets {
        if let Some(q) = wanted.planet_queues.get(&p.id).filter(|q| **q != p.queue) {
            let rank = if p.queue.is_empty() || (has_ships(q) && !has_ships(&p.queue)) {
                Rank::Pressing
            } else {
                Rank::Housekeeping
            };
            let hungry = crate::habitats::knob("QFIRST", 0.0) > 0.0 && p.is_orbital_colony && p.queue.is_empty()
                && p.starbase.and_then(|s| view.empire.designs.iter().find(|d| d.id == s)).is_some_and(|d| sim_core::rules::hull_spec(d.hull).dock_capacity.is_none());
            let kind = if hungry { Kind::Settlers } else { Kind::Queues };
            let order = if hungry { i64::MIN / 2 - output(p) } else { -output(p) };
            out.push((rank, (kind, order), 1, Job::Queue(p.id)));
        }
        if let Some((dest, warp)) = wanted.planet_packet_orders.get(&p.id) {
            if p.packet_dest != *dest || (dest.is_some() && p.packet_warp != *warp) {
                out.push((Rank::Housekeeping, (Kind::Packets, 0), 1, Job::Packet(p.id)));
            }
        }
    }
    for id in &wanted.detonate_minefields {
        out.push((
            Rank::Pressing,
            (Kind::Detonations, 0),
            1,
            Job::Detonate(*id),
        ));
    }
    out
}

fn acting_fleet(op: &FleetOp) -> FleetId {
    match op {
        FleetOp::Merge {
            source_fleet_id, ..
        }
        | FleetOp::Split {
            source_fleet_id, ..
        }
        | FleetOp::TransferFuel {
            source_fleet_id, ..
        } => *source_fleet_id,
        FleetOp::TransferCargo { fleet_id, .. } | FleetOp::TransferSalvage { fleet_id, .. } => {
            *fleet_id
        }
    }
}

fn designs_where(view: &PlayerView, test: impl Fn(&ShipDesign) -> bool) -> BTreeSet<DesignId> {
    let matching = view.empire.designs.iter().filter(|d| test(d));
    matching.map(|d| d.id).collect()
}

fn is_idle(f: &Fleet) -> bool {
    match f.waypoints.as_slice() {
        [] => true,
        [w] => w.task == WaypointTask::None && (w.x - f.x).hypot(w.y - f.y) < 0.5,
        _ => false,
    }
}

fn goes_elsewhere(f: &Fleet, route: &[Waypoint]) -> bool {
    match (f.waypoints.first(), route.first()) {
        (Some(a), Some(b)) => (a.x - b.x).hypot(a.y - b.y) >= 0.5,
        _ => true,
    }
}

fn has_ships(queue: &[BuildQueueItem]) -> bool {
    queue
        .iter()
        .any(|i| matches!(i.kind, QueueItemKind::Ship(_) | QueueItemKind::Starbase(_)))
}

fn output(p: &Planet) -> i64 {
    i64::from(p.factories) + i64::from(p.population / 10_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPERT: Attention = Attention {
        busy: 90,
        quiet: 15,
        expansion: 40,
    };

    #[test]
    fn one_busy_year_in_five() {
        let a = EXPERT;
        assert_eq!(a.in_year(200), a.busy);
        assert!((201..205).all(|y| a.in_year(y) == a.quiet));
        assert_eq!(a.in_year(61), a.expansion);
    }

    #[test]
    fn a_quiet_year_sets_off_only_the_best_fields() {
        let raw = include_str!("../../../docs/examples/bot_turn_request.json");
        let mut req: serde_json::Value = serde_json::from_str(raw).unwrap();
        let mut view: PlayerView = serde_json::from_str(&req["view"].take().to_string()).unwrap();
        view.year = 2601;
        let worth: BTreeMap<MinefieldId, f32> = (0..50).map(|i| (i, i as f32)).collect();
        let wanted = EmpireOrders {
            detonate_minefields: worth.keys().copied().collect(),
            ..EmpireOrders::default()
        };
        let kept = pace(&view, EXPERT, wanted, &worth).detonate_minefields;
        assert_eq!(kept.into_iter().collect::<Vec<_>>(), [46, 47, 48, 49]);
    }
}
