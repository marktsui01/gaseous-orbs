//! Lookups shared by the planning modules.

use bot_kit::sim_ai::ai_common::{fleet_is_moving, CachedDesign, DesignIndex};
use bot_kit::sim_core::state::{
    EmpireOrders, Fleet, FleetId, FleetOp, PlanetReportView, PlayerView,
};

pub fn dist(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    (ax - bx).hypot(ay - by)
}

/// True when every ship in the fleet satisfies `wanted`.
pub fn all_ships(f: &Fleet, didx: &DesignIndex, wanted: impl Fn(&CachedDesign) -> bool) -> bool {
    f.total_ships() > 0
        && f.ships
            .iter()
            .filter(|(_, &n)| n > 0)
            .all(|(&d, _)| didx.get(d).is_some_and(&wanted))
}

pub fn count_ships(
    view: &PlayerView,
    didx: &DesignIndex,
    wanted: impl Fn(&CachedDesign) -> bool,
) -> u32 {
    view.owned_fleets
        .iter()
        .flat_map(|f| &f.ships)
        .filter(|(&d, _)| didx.get(d).is_some_and(&wanted))
        .map(|(_, &n)| n)
        .sum()
}

pub fn is_idle(f: &Fleet) -> bool {
    !fleet_is_moving(f)
}

pub fn unowned(pr: &PlanetReportView) -> bool {
    pr.intel.as_ref().is_some_and(|i| i.owner.is_none())
}

/// Drops every order already given to this fleet, so ours replace them.
pub fn take_over(orders: &mut EmpireOrders, id: FleetId) {
    orders.fleet_waypoints.remove(&id);
    orders.fleet_repeat_orders.remove(&id);
    orders.fleet_ops.retain(|op| !match op {
        FleetOp::Merge {
            source_fleet_id: a,
            target_fleet_id: b,
        }
        | FleetOp::TransferFuel {
            source_fleet_id: a,
            target_fleet_id: b,
            ..
        } => *a == id || *b == id,
        FleetOp::Split {
            source_fleet_id: a, ..
        }
        | FleetOp::TransferCargo { fleet_id: a, .. }
        | FleetOp::TransferSalvage { fleet_id: a, .. } => *a == id,
    });
}
