//! What every freighter needs, whether it carries our own minerals or someone else's.

use crate::heist::is_heist;
use bot_kit::sim_ai::ai_t1::{planet_can_refuel, planet_has_unlimited_dock, safe_fuel_warp_t1};
use bot_kit::sim_ai::ai_t2::{component_unlocked_any, hull_unlocked};
use bot_kit::sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, validate_design_strict_for_race,
    ComponentKind,
};
use bot_kit::sim_core::state::{
    BuildQueueItem, ComponentId, Empire, EmpireOrders, Fleet, HullId, Minefield, Minerals, Planet,
    PlayerView, QueueItemKind, ShipDesign, SlotAssignment, SlotType, Waypoint, WaypointTask,
};
use bot_kit::sim_core::turn::{fleet_cargo_capacity, fleet_fuel_capacity, fleet_leg_fuel};

/// How many of the busiest worlds to feed.
const YARDS: usize = 5;

/// Fastest warp at which the design's tank lasts a round trip.
fn cruise(d: &ShipDesign, emp: &Empire, trip_ly: f32) -> u32 {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    let mass = st.mass as f32 + st.cargo_capacity as f32 * 0.5;
    (1..=9u8)
        .rev()
        .find(|w| {
            let burn = f32::from(st.fuel_eff[usize::from(*w) - 1]);
            mass * burn * trip_ly / 20_000.0 <= st.fuel_capacity as f32
        })
        .unwrap_or(1)
        .into()
}

/// Cargo moved per year for each resource spent. Judges a design. Ships without a hold count as 1 kT, so
/// the fastest engine for the price wins.
pub fn worth(d: &ShipDesign, emp: &Empire, trip_ly: f32) -> f32 {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    // The fixed part stands for the shipyard's minerals and time.
    let price = st.cost.resources as f32 + 60.0;
    (cruise(d, emp, trip_ly).pow(2) * st.cargo_capacity.max(1)) as f32 / price
}

/// The hull with the engines that make it the best freighter, plus the given parts as
/// `(slot, component, count)`.
pub fn fit(
    emp: &Empire,
    name: &str,
    hull: HullId,
    parts: &[(usize, ComponentId, u8)],
    trip_ly: f32,
) -> Option<ShipDesign> {
    if !hull_unlocked(emp, hull) {
        return None;
    }
    let part = |slot_index, component, count| SlotAssignment {
        slot_index,
        component,
        count,
    };
    let with_engine = |engine| {
        let mut slots: Vec<_> = parts.iter().map(|&(i, c, n)| part(i, c, n)).collect();
        for (i, def) in hull_spec(hull).slots.iter().enumerate() {
            if def.slot_type == SlotType::Engine {
                slots.push(part(i, engine, def.max_count));
            }
        }
        slots.sort_by_key(|s| s.slot_index);
        ShipDesign {
            id: 0,
            name: name.to_string(),
            hull,
            slots,
        }
    };
    let radiates = |e| {
        matches!(
            component_spec(e).kind,
            ComponentKind::Engine {
                is_radiating: true,
                ..
            }
        )
    };
    ComponentId::ALL
        .into_iter()
        .filter(|&e| component_unlocked_any(emp, e, &[SlotType::Engine]) && !radiates(e))
        .map(with_engine)
        .filter(|d| validate_design_strict_for_race(d, &emp.tech, &emp.race).is_ok())
        .max_by(|a, b| worth(a, emp, trip_ly).total_cmp(&worth(b, emp, trip_ly)))
}

pub fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

pub fn at(p: &Planet) -> (f32, f32) {
    (p.x, p.y)
}

/// `[ironium, boranium, germanium]`
pub type Load = [u32; 3];

pub fn load_of(m: &Minerals) -> Load {
    [m.ironium, m.boranium, m.germanium]
}

/// How much a yard wants one more kT of a mineral it will soon have `stock` of.
pub fn hunger(stock: u32) -> f32 {
    match stock {
        0..=399 => 1.0,
        400..=999 => 0.5,
        1_000..=2_499 => 0.2,
        _ => 0.0,
    }
}

pub fn stop(p: &Planet, warp: u8, task: WaypointTask) -> Waypoint {
    Waypoint {
        x: p.x,
        y: p.y,
        planet_id: Some(p.id),
        target_fleet_id: None,
        warp,
        task,
    }
}

/// Our busiest shipyards, best first. These are the worlds that need minerals.
pub fn yards(view: &PlayerView) -> Vec<&Planet> {
    let mut yards: Vec<&Planet> = view.owned_planets.iter().collect();
    yards.retain(|p| planet_can_refuel(p, &view.empire) && p.factories > 0);
    yards.sort_by_key(|p| (std::cmp::Reverse(p.factories), p.id));
    yards.truncate(YARDS);
    yards
}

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

pub fn enemy_mines(view: &PlayerView) -> Vec<&Minefield> {
    let fields = view.visible_minefields.iter();
    fields
        .filter(|m| bot_kit::is_enemy(view, m.owner))
        .collect()
}

/// Warps for a loop out to `from` empty and on to `to` full, without refuelling on the way. An empty
/// hold is light, so the way out is usually much faster.
pub fn round_trip_warps(
    f: &Fleet,
    emp: &Empire,
    mines: &[&Minefield],
    from: (f32, f32),
    to: (f32, f32),
) -> (u8, u8) {
    let mut empty = f.clone();
    empty.cargo_minerals = Minerals::zero();
    empty.fuel = fleet_fuel_capacity(f, emp);
    let mut full = empty.clone();
    full.cargo_minerals.ironium = fleet_cargo_capacity(f, emp);
    (full.x, full.y) = from;
    let leg = dist(from, to);
    let out = dist((f.x, f.y), from).max(leg);
    let safe_out = safe_fuel_warp_t1(&empty, emp, mines, from, 9);
    let safe_back = safe_fuel_warp_t1(&full, emp, mines, to, 9);
    let years = |&(a, b): &(u8, u8)| out / f32::from(a).powi(2) + leg / f32::from(b).powi(2);
    (1..=safe_out)
        .flat_map(|a| (1..=safe_back).map(move |b| (a, b)))
        .filter(|&(a, b)| {
            let burn = fleet_leg_fuel(&empty, emp, a, out) + fleet_leg_fuel(&full, emp, b, leg);
            burn <= empty.fuel
        })
        .min_by(|a, b| years(a).total_cmp(&years(b)))
        .unwrap_or((1, 1))
}
