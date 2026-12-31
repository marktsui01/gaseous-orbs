//! Keeps the busiest shipyards fed: barges loop between worlds with minerals to spare and the yards
//! that are short of them. A loop is one order, however long it runs, so it costs little attention.

use crate::ai_common::is_hostile_empire;
use crate::ai_t1::{planet_can_refuel, planet_has_unlimited_dock, safe_fuel_warp_t1};
use crate::ai_t2::{component_unlocked_any, hull_unlocked};
use sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, validate_design_strict_for_race,
    ComponentKind,
};
use sim_core::state::{
    BuildQueueItem, CargoAction, ComponentId, Empire, EmpireOrders, Fleet, HullId, Minefield,
    Minerals, Planet, PlanetId, PlayerView, QueueItemKind, ShipDesign, SlotAssignment, SlotType,
    TransportOrder, Waypoint, WaypointTask,
};
use sim_core::turn::{fleet_cargo_capacity, fleet_fuel_capacity, fleet_leg_fuel};
use std::collections::BTreeMap;

const NAME: &str = "Barge ";
/// Usual round trip. Judges a design.
const TRIP_LY: f32 = 400.0;
/// Least a source must have to spare to be worth a visit, in kT.
const WORTH_A_TRIP: u32 = 150;
/// Least score of a route that justifies building a barge for it.
const WORTH_A_BARGE: f32 = 15.0;
const BARGES_PER_WORLD: f32 = 0.6;

pub fn is_barge(d: &ShipDesign) -> bool {
    d.name.starts_with(NAME)
}

struct Freight<'a> {
    view: &'a PlayerView,
    mines: Vec<&'a Minefield>,
    /// What each other world can give away.
    spare: BTreeMap<PlanetId, Load>,
    /// What each yard holds, with what is on the way to it.
    stock: BTreeMap<PlanetId, Load>,
}

/// One round: where to load, where to unload, and which minerals to take.
struct Route<'a> {
    from: &'a Planet,
    to: &'a Planet,
    load: Load,
    score: f32,
}

impl<'a> Freight<'a> {
    fn new(view: &'a PlayerView) -> Self {
        let yards = yards(view);
        let stock: BTreeMap<_, _> = yards.iter().map(|p| (p.id, load_of(&p.surface))).collect();
        let others = view.owned_planets.iter();
        Self {
            view,
            mines: enemy_mines(view),
            spare: others
                .filter(|p| !stock.contains_key(&p.id))
                .map(|p| {
                    (
                        p.id,
                        load_of(&p.surface).map(|kt| kt.saturating_sub(keep(p))),
                    )
                })
                .collect(),
            stock,
        }
    }

    fn planet(&self, id: PlanetId) -> Option<&'a Planet> {
        self.view.owned_planets.iter().find(|p| p.id == id)
    }

    /// The best round for an empty barge at `here` with `room` kT of space.
    fn best(&self, here: (f32, f32), room: u32) -> Option<Route<'a>> {
        let mut best: Option<Route> = None;
        for (&src, spare) in &self.spare {
            if spare.iter().sum::<u32>() < WORTH_A_TRIP {
                continue;
            }
            let Some(from) = self.planet(src) else {
                continue;
            };
            for (&dst, stock) in &self.stock {
                let Some(to) = self.planet(dst) else { continue };
                let load = share(spare, stock, room);
                if load.iter().sum::<u32>() < WORTH_A_TRIP {
                    continue;
                }
                let gain: f32 = (0..3).map(|i| load[i] as f32 * hunger(stock[i])).sum();
                let ly = dist(here, at(from)) + 2.0 * dist(at(from), at(to));
                let score = gain / (ly / 49.0 + 2.0);
                if best.as_ref().is_none_or(|b| score > b.score) {
                    best = Some(Route {
                        from,
                        to,
                        load,
                        score,
                    });
                }
            }
        }
        best
    }

    fn claim(&mut self, r: &Route) {
        for i in 0..3 {
            if let Some(s) = self.spare.get_mut(&r.from.id) {
                s[i] = s[i].saturating_sub(r.load[i]);
            }
            if let Some(s) = self.stock.get_mut(&r.to.id) {
                s[i] += r.load[i];
            }
        }
    }

    fn waypoints(&self, f: &Fleet, r: &Route, room: u32) -> Vec<Waypoint> {
        let emp = &self.view.empire;
        let (out, back) = round_trip_warps(f, emp, &self.mines, at(r.from), at(r.to));
        let floor = keep(r.from);
        // Loading goes in a fixed order. Set amounts only when the hold cannot take everything.
        let all_fits = r.load.iter().sum::<u32>() < room;
        let one_kind = r.load.iter().filter(|kt| **kt > 0).count() == 1;
        let take = |i: usize| match r.load[i] {
            0 => CargoAction::NoAction,
            _ if all_fits || one_kind => CargoAction::SetWaypointTo(floor),
            kt => CargoAction::LoadAmount(kt),
        };
        let load = TransportOrder {
            ironium: take(0),
            boranium: take(1),
            germanium: take(2),
            ..Default::default()
        };
        vec![
            stop(r.from, out, WaypointTask::Transport(load)),
            stop(r.to, back, WaypointTask::UnloadAll),
        ]
    }

    /// Lets each barge on a good loop carry on. Returns the ones that need new orders.
    fn check_loops(&mut self, barges: &[&'a Fleet]) -> Vec<&'a Fleet> {
        let mut idle = Vec::new();
        for f in barges {
            match self.current_route(f) {
                Some(r) => self.claim(&r),
                None => idle.push(*f),
            }
        }
        idle
    }

    /// The round a barge is on, or `None` once it is no longer worth flying.
    fn current_route(&self, f: &Fleet) -> Option<Route<'a>> {
        let (from, to) = self.stops(f)?;
        let (spare, stock) = (self.spare.get(&from.id)?, self.stock.get(&to.id)?);
        if f.cargo_minerals.total() > 0 {
            return Some(Route {
                from,
                to,
                load: load_of(&f.cargo_minerals),
                score: 0.0,
            });
        }
        let load = share(spare, stock, fleet_cargo_capacity(f, &self.view.empire));
        let under_way = [from, to].iter().all(|p| dist((f.x, f.y), at(p)) > 1.0);
        (under_way || load.iter().sum::<u32>() >= WORTH_A_TRIP).then_some(Route {
            from,
            to,
            load,
            score: 0.0,
        })
    }

    /// Where a looping barge loads and unloads.
    fn stops(&self, f: &Fleet) -> Option<(&'a Planet, &'a Planet)> {
        let stop = |unloads: bool| {
            f.waypoints
                .iter()
                .find(|w| (w.task == WaypointTask::UnloadAll) == unloads)
                .and_then(|w| self.planet(w.planet_id?))
        };
        (f.waypoints.len() == 2)
            .then(|| Some((stop(false)?, stop(true)?)))
            .flatten()
    }

    fn send(&mut self, f: &Fleet, orders: &mut EmpireOrders) {
        let emp = &self.view.empire;
        let here = (f.x, f.y);
        if f.cargo_minerals.total() > 0 {
            // Its loop is broken, so whatever is aboard goes to the nearest yard.
            let yards = self.stock.keys().filter_map(|id| self.planet(*id));
            let near = yards.min_by(|a, b| dist(at(a), here).total_cmp(&dist(at(b), here)));
            if let Some(p) = near {
                let warp = safe_fuel_warp_t1(f, emp, &self.mines, at(p), 9);
                let route = vec![stop(p, warp, WaypointTask::UnloadAll)];
                orders.fleet_waypoints.insert(f.id, route);
                orders.fleet_repeat_orders.insert(f.id, false);
            }
            return;
        }
        let room = fleet_cargo_capacity(f, emp);
        if let Some(r) = self.best(here, room) {
            let route = self.waypoints(f, &r, room);
            orders.fleet_waypoints.insert(f.id, route);
            orders.fleet_repeat_orders.insert(f.id, true);
            self.claim(&r);
        }
    }

    /// Orders barges only while unclaimed freight is worth fetching.
    fn build(&mut self, d: &ShipDesign, flying: usize, orders: &mut EmpireOrders) {
        let emp = &self.view.empire;
        let room = compute_design_stats_for_race(d, &emp.tech, &emp.race).cargo_capacity;
        let most = (self.view.owned_planets.len() as f32 * BARGES_PER_WORLD) as usize;
        let mut docks: Vec<&Planet> = self.view.owned_planets.iter().collect();
        docks.retain(|p| planet_has_unlimited_dock(p, emp));
        docks.sort_by_key(|p| std::cmp::Reverse(p.factories));
        for p in docks.into_iter().take(most.saturating_sub(flying)) {
            let Some(r) = self.best(at(p), room).filter(|r| r.score >= WORTH_A_BARGE) else {
                return;
            };
            self.claim(&r);
            let queue = orders.planet_queues.entry(p.id);
            let queue = queue.or_insert_with(|| p.queue.clone());
            queue.retain(|q| q.kind != QueueItemKind::Ship(d.id));
            queue.insert(0, BuildQueueItem::new(QueueItemKind::Ship(d.id), 1));
        }
    }
}

/// kT of each mineral a world keeps for its own queue.
fn keep(p: &Planet) -> u32 {
    if p.starbase.is_some() {
        200
    } else {
        40
    }
}

/// Fills the hold with what the yard is hungriest for.
fn share(spare: &Load, stock: &Load, mut room: u32) -> Load {
    let mut order = [0, 1, 2];
    order.sort_by_key(|&i| stock[i]);
    let mut load = [0; 3];
    for i in order {
        // Topping up a well-stocked mineral only takes space from the next trip.
        if hunger(stock[i]) == 0.0 {
            continue;
        }
        load[i] = spare[i].min(room);
        room -= load[i];
    }
    load
}

pub fn plan(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    // `Ar` has no factories, so there is no yard to feed.
    if yards(view).is_empty() {
        return;
    }
    let ours = || emp.designs.iter().filter(|d| is_barge(d));
    let best = ours().max_by(|a, b| {
        let by_worth = worth(a, emp, TRIP_LY).total_cmp(&worth(b, emp, TRIP_LY));
        by_worth.then(a.id.cmp(&b.id))
    });
    let better = |n: &ShipDesign| {
        best.is_none_or(|b| worth(n, emp, TRIP_LY) > worth(b, emp, TRIP_LY) * 1.25)
    };
    orders.new_designs.extend(
        fit(
            emp,
            &format!("{NAME}{}", view.year),
            HullId::LargeFreighter,
            &[],
            TRIP_LY,
        )
        .filter(better),
    );

    let is_ours = |f: &&Fleet| ours().any(|d| f.ships.contains_key(&d.id));
    let barges: Vec<&Fleet> = view.owned_fleets.iter().filter(is_ours).collect();
    let mut freight = Freight::new(view);
    for f in freight.check_loops(&barges) {
        freight.send(f, orders);
    }
    if let Some(d) = best {
        freight.build(d, barges.len(), orders);
    }
}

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

pub fn enemy_mines(view: &PlayerView) -> Vec<&Minefield> {
    let fields = view.visible_minefields.iter();
    fields
        .filter(|m| is_hostile_empire(view, m.owner))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_barge_loads_what_the_yard_lacks_most() {
        // Plenty of everything to take, but the yard is out of germanium.
        assert_eq!(share(&[900; 3], &[500, 3_000, 0], 1_200), [300, 0, 900]);
        assert_eq!(share(&[900; 3], &[3_000; 3], 1_200), [0; 3]);
    }
}
