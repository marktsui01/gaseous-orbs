//! When to detonate.

use crate::layers::{is_layer_hull, lay_rate};
use crate::siege::{Site, STAND_OFF};
use bot_kit::sim_core::rules::compute_design_stats_for_race;
use bot_kit::sim_core::state::{
    EmpireOrders, Fleet, MineType, Minefield, MinefieldId, PlayerView, ScannedFleet, ShipDesign,
    WaypointTask,
};
use bot_kit::{is_enemy, Turn};
use std::collections::BTreeMap;

/// Rough value of the ships a siege field catches out of sight.
const YARD_WORTH: f32 = 1_000.0;
const COLONY_WORTH: f32 = 100.0;

pub fn covers(m: &Minefield, x: f32, y: f32) -> bool {
    (m.x - x).powi(2) + (m.y - y).powi(2) <= m.mines as f32
}

/// Where a fleet of ours will be when fields go off this year.
fn next_position(f: &Fleet, orders: &EmpireOrders) -> (f32, f32) {
    let wps = orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints);
    let Some(w) = wps.first() else {
        return (f.x, f.y);
    };
    let step = f32::from(w.warp).powi(2);
    let d = (w.x - f.x).hypot(w.y - f.y);
    if d <= step || d < 0.5 {
        return (w.x, w.y);
    }
    (f.x + (w.x - f.x) * step / d, f.y + (w.y - f.y) * step / d)
}

fn enemy_next_position(f: &ScannedFleet) -> (f32, f32) {
    let step = f32::from(f.warp).powi(2);
    (f.x + f.heading_dx * step, f.y + f.heading_dy * step)
}

/// Share of the ships' value that one detonation destroys.
fn damage_value(view: &PlayerView, d: &ShipDesign, count: u32) -> f32 {
    let st = compute_design_stats_for_race(d, &view.empire.tech, &view.empire.race);
    if st.mine_detonate_immune || count == 0 {
        return 0.0;
    }
    let damage = (count * st.engine_count.max(1) * 110).max(500);
    let to_armor = damage - (damage / 2).min(count * st.shields);
    let share = (to_armor as f32 / (count * st.armor).max(1) as f32).min(1.0);
    share * (count * (st.cost.resources + st.cost.minerals.ironium)) as f32
}

/// Mines laid here this year, before anything goes off.
fn laid_this_year(m: &Minefield, view: &PlayerView, orders: &EmpireOrders) -> u64 {
    view.owned_fleets
        .iter()
        .filter(|f| (f.x - m.x).hypot(f.y - m.y) < 1.0)
        .map(|f| {
            let wps = orders.fleet_waypoints.get(&f.id).unwrap_or(&f.waypoints);
            match wps.first().map(|w| w.task) {
                Some(WaypointTask::LayMines { pct }) => {
                    u64::from(lay_rate(f, &view.empire) * u32::from(pct) / 100)
                }
                _ => 0,
            }
        })
        .sum()
}

/// Marks fields to set off, and returns them with what each is expected to destroy.
pub fn plan_detonations(
    turn: &Turn,
    sites: &[Site],
    orders: &mut EmpireOrders,
) -> BTreeMap<MinefieldId, f32> {
    let mut worth = BTreeMap::new();
    let view = &turn.view;
    let me = view.empire.id;
    orders.detonate_minefields.clear();
    for m in &view.visible_minefields {
        if m.owner != me || m.mine_type != MineType::Standard {
            continue;
        }
        let ours: f32 = view
            .owned_fleets
            .iter()
            .filter(|f| {
                let (x, y) = next_position(f, orders);
                covers(m, x, y)
            })
            .flat_map(|f| &f.ships)
            .filter_map(|(id, n)| Some((view.empire.designs.iter().find(|d| d.id == *id)?, *n)))
            .filter(|(d, _)| !is_layer_hull(d.hull))
            .map(|(d, n)| damage_value(view, d, n))
            .sum();
        let theirs: f32 = view
            .scanned_fleets
            .iter()
            .filter(|f| is_enemy(view, f.owner))
            .filter(|f| {
                let (x, y) = enemy_next_position(f);
                covers(m, x, y)
            })
            .flat_map(|f| &f.ships_by_design)
            .map(|(d, n)| damage_value(view, d, *n))
            .sum();
        // A siege field also catches ships still on the slipway, which no scanner shows.
        let post = sites.iter().find(|s| (s.x - m.x).hypot(s.y - m.y) < 1.0);
        let ripe = (m.mines + laid_this_year(m, view, orders)) as f32 > STAND_OFF.powi(2);
        let siege = post.is_some() && ripe;
        if (siege && ours == 0.0) || (theirs > 0.0 && theirs > ours) {
            orders.detonate_minefields.insert(m.id);
            let unseen = match post {
                Some(s) if siege && s.is_yard => YARD_WORTH,
                Some(_) if siege => COLONY_WORTH,
                _ => 0.0,
            };
            worth.insert(m.id, theirs - ours + unseen);
        }
    }
    worth
}
