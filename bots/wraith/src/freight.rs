//! What Wraith's thieves and spies share. The basics of freight come from the house AI's barges.

use crate::heist::is_heist;
use bot_kit::sim_ai::ai_t1::planet_has_unlimited_dock;
use bot_kit::sim_core::state::{
    BuildQueueItem, EmpireOrders, Planet, PlayerView, QueueItemKind, ShipDesign,
};

pub use bot_kit::sim_ai::barges::{
    at, dist, enemy_mines, fit, hunger, load_of, round_trip_warps, stop, yards, Load,
};

/// The busiest shipyard that can build any hull.
pub fn shipyard(view: &PlayerView) -> Option<&Planet> {
    let mut yards = yards(view).into_iter();
    yards.find(|p| planet_has_unlimited_dock(p, &view.empire))
}

/// Ships we have of the designs that `ours` picks.
pub fn afloat(view: &PlayerView, ours: impl Fn(&ShipDesign) -> bool) -> u32 {
    let designs = view.empire.designs.iter().filter(|d| ours(d));
    let ships = |d: &ShipDesign| -> u32 {
        let fleets = view.owned_fleets.iter();
        fleets.filter_map(|f| f.ships.get(&d.id)).sum()
    };
    designs.map(ships).sum()
}

/// Keeps one ship of the design in the shipyard's queue while it is wanted, behind any convoy.
pub fn keep_building(
    view: &PlayerView,
    orders: &mut EmpireOrders,
    design: &ShipDesign,
    ours: impl Fn(&ShipDesign) -> bool,
    wanted: bool,
) {
    let Some(yard) = shipyard(view) else { return };
    let builds = |q: &BuildQueueItem, test: &dyn Fn(&ShipDesign) -> bool| {
        let mut designs = view.empire.designs.iter();
        matches!(q.kind, QueueItemKind::Ship(id) if designs.any(|d| d.id == id && test(d)))
    };
    let queue = orders.planet_queues.entry(yard.id);
    let queue = queue.or_insert_with(|| yard.queue.clone());
    queue.retain(|q| !builds(q, &ours));
    if wanted {
        let convoys = queue.iter().take_while(|q| builds(q, &is_heist)).count();
        let ship = BuildQueueItem::new(QueueItemKind::Ship(design.id), 1);
        queue.insert(convoys, ship);
    }
}
