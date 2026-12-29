//! The mine layers: design, building, flying to their posts and laying the right amount.

use crate::siege::{Memory, Site, STAND_OFF};
use bot_kit::sim_ai::ai_t1::{planet_has_unlimited_dock, safe_fuel_warp_t1};
use bot_kit::sim_ai::ai_t2::component_unlocked;
use bot_kit::sim_core::rules::{
    component_spec, compute_design_stats_for_race, planet_gross_resources, ComponentKind,
};
use bot_kit::sim_core::state::{
    BuildQueueItem, ComponentId, DesignId, Empire, EmpireOrders, Fleet, FleetOp, HullId, MineType,
    PlanetId, PlayerView, QueueItemKind, ShipDesign, SlotAssignment, SlotType, TechField, Waypoint,
    WaypointTask,
};
use bot_kit::Turn;
use std::collections::{BTreeMap, BTreeSet};

const DESIGN_NAME: &str = "Tripwire";
/// Propulsion level to research before anything else: the first engine that crosses a map in good time.
const PROPULSION_FIRST: u8 = 5;
/// Years between two detonations of the same field.
pub const FUSE_YEARS: u32 = 3;
/// Mines a small field of ours loses every year by itself.
pub const YEARLY_LOSS: u64 = 5;
/// A field smaller than this never got going, or was swept.
const SWEPT: u64 = 250;
const FIRST_LAYERS: u32 = 5;
/// One more layer for each this many resources the empire makes a year.
const RESOURCES_PER_LAYER: u32 = 300;

pub fn is_layer_hull(hull: HullId) -> bool {
    matches!(hull, HullId::MiniMineLayer | HullId::SuperMineLayer)
}

/// Our mine layers and everything about them that Expert must not see.
pub struct Layers<'a> {
    designs: BTreeSet<DesignId>,
    fleets: Vec<&'a Fleet>,
    pending: BTreeMap<PlanetId, Vec<BuildQueueItem>>,
}

impl<'a> Layers<'a> {
    pub fn split_from(view: &'a PlayerView) -> Self {
        let designs: BTreeSet<DesignId> = view
            .empire
            .designs
            .iter()
            .filter(|d| is_layer_hull(d.hull))
            .map(|d| d.id)
            .collect();
        let only_layers =
            |f: &&Fleet| !f.ships.is_empty() && f.ships.keys().all(|id| designs.contains(id));
        let fleets = view.owned_fleets.iter().filter(only_layers).collect();
        let pending = view
            .owned_planets
            .iter()
            .map(|p| {
                let ours = p.queue.iter().filter(|i| builds_any(i, &designs));
                (p.id, ours.cloned().collect::<Vec<_>>())
            })
            .filter(|(_, items)| !items.is_empty())
            .collect();
        Self {
            designs,
            fleets,
            pending,
        }
    }

    /// Expert's own mine layers are poor, so it plans as if this race had none.
    pub fn view_without_them(&self, view: &PlayerView) -> PlayerView {
        let mut v = view.clone();
        v.empire.designs.retain(|d| !self.designs.contains(&d.id));
        v.owned_fleets
            .retain(|f| !self.fleets.iter().any(|l| l.id == f.id));
        for p in &mut v.owned_planets {
            p.queue.retain(|i| !builds_any(i, &self.designs));
        }
        v
    }

    pub fn plan_builds(&self, turn: &Turn, sites: &[Site], orders: &mut EmpireOrders) {
        let view = &turn.view;
        let emp = &view.empire;
        orders.new_designs.retain(|d| !is_layer_hull(d.hull));
        for (pid, items) in &self.pending {
            // Expert planned this queue without our items, so put them back in front.
            if let Some(q) = orders.planet_queues.get_mut(pid) {
                q.splice(0..0, items.iter().cloned());
            }
        }
        if emp.tech.propulsion < PROPULSION_FIRST {
            orders.research_field = Some(TechField::Propulsion);
            return;
        }
        let Some(trip) = longest_trip(view, sites) else {
            return;
        };
        let best = best_design(emp, trip);
        let mine: Vec<&ShipDesign> = emp
            .designs
            .iter()
            .filter(|d| d.name == DESIGN_NAME && is_layer_hull(d.hull))
            .collect();
        let current = mine.iter().max_by_key(|d| score(d, emp, trip)).copied();
        if let Some(b) = best {
            let better = current.is_none_or(|c| score(&b, emp, trip) > score(c, emp, trip) * 5 / 4);
            if better && emp.designs.len() < 32 {
                orders.new_designs.push(b);
                if let Some(old) = mine.first().filter(|_| mine.len() > 1) {
                    let in_use = view
                        .owned_fleets
                        .iter()
                        .any(|f| f.ships.contains_key(&old.id))
                        || self
                            .pending
                            .values()
                            .flatten()
                            .any(|i| i.kind == QueueItemKind::Ship(old.id));
                    if !in_use {
                        orders.delete_designs.push(old.id);
                    }
                }
            }
        }
        let Some(design) = current else { return };
        let queued: u32 = self.pending.values().flatten().map(|i| i.count).sum();
        let owned = self
            .fleets
            .iter()
            .filter(|f| mine.iter().any(|d| f.ships.contains_key(&d.id)))
            .map(|f| f.total_ships() as usize)
            .sum::<usize>();
        let output: u32 = view
            .owned_planets
            .iter()
            .map(|p| planet_gross_resources(p, emp))
            .sum();
        let affordable = FIRST_LAYERS + output / RESOURCES_PER_LAYER;
        let target = sites.len().min(affordable as usize);
        if owned + queued as usize >= target {
            return;
        }
        let missing = (target - owned - queued as usize) as u32;
        let yard = view
            .owned_planets
            .iter()
            .filter(|p| planet_has_unlimited_dock(p, emp) && !self.pending.contains_key(&p.id))
            .max_by_key(|p| p.population);
        if let Some(p) = yard {
            let q = orders
                .planet_queues
                .entry(p.id)
                .or_insert_with(|| p.queue.clone());
            q.insert(
                0,
                BuildQueueItem::new(QueueItemKind::Ship(design.id), missing.min(2)),
            );
        }
    }

    pub fn plan_moves(
        &self,
        turn: &Turn,
        sites: &[Site],
        memory: &mut Memory,
        orders: &mut EmpireOrders,
    ) {
        let view = &turn.view;
        let emp = &view.empire;
        memory
            .posts
            .retain(|id, _| self.fleets.iter().any(|f| f.id == *id));
        for f in &self.fleets {
            let rate = lay_rate(f, emp);
            if rate == 0 {
                self.guard_home(f, view, orders);
                continue;
            }
            let held = memory.posts.get(&f.id).copied();
            let taken: BTreeSet<_> = memory
                .posts
                .iter()
                .filter(|(id, _)| **id != f.id)
                .map(|(_, p)| *p)
                .collect();
            let site = sites
                .iter()
                .find(|s| held == Some((s.yard, s.slot)))
                .or_else(|| sites.iter().find(|s| !taken.contains(&(s.yard, s.slot))));
            let Some(s) = site else { continue };
            memory.posts.insert(f.id, (s.yard, s.slot));
            // One ship keeps one field going, so ships built together part ways.
            if f.total_ships() > 1 && taken.len() + 1 < sites.len() {
                if let Some(id) = f.ships.keys().next() {
                    orders.fleet_ops.push(FleetOp::Split {
                        source_fleet_id: f.id,
                        ships: BTreeMap::from([(*id, 1)]),
                        cargo_colonists: 0,
                        cargo_minerals: Default::default(),
                        new_name: None,
                    });
                }
            }
            let there = (s.x - f.x).hypot(s.y - f.y) < 0.5;
            let warp = if there {
                5
            } else {
                safe_fuel_warp_t1(f, emp, &[], (s.x, s.y), 9)
            };
            let task = if there {
                let mines = view
                    .visible_minefields
                    .iter()
                    .filter(|m| m.owner == emp.id && m.mine_type == MineType::Standard)
                    .find(|m| (m.x - f.x).hypot(m.y - f.y) < 1.0)
                    .map_or(0, |m| m.mines);
                let filling = |w: &Waypoint| w.task == WaypointTask::LayMines { pct: 100 };
                let settled = !f.waypoints.first().is_some_and(filling);
                let pct = lay_percent(mines, settled, rate);
                WaypointTask::LayMines { pct }
            } else {
                WaypointTask::None
            };
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: s.x,
                    y: s.y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp,
                    task,
                }],
            );
        }
    }

    /// The starting layer only carries speed traps, too heavy to go anywhere: it slows attackers at
    /// home instead.
    fn guard_home(&self, f: &Fleet, view: &PlayerView, orders: &mut EmpireOrders) {
        let near = view.owned_planets.iter().min_by(|a, b| {
            let d = |p: &bot_kit::sim_core::state::Planet| (p.x - f.x).hypot(p.y - f.y);
            d(a).total_cmp(&d(b))
        });
        if let Some(p) = near {
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: p.x,
                    y: p.y,
                    planet_id: Some(p.id),
                    target_fleet_id: None,
                    warp: 4,
                    task: WaypointTask::LayMines { pct: 100 },
                }],
            );
        }
    }
}

fn builds_any(item: &BuildQueueItem, designs: &BTreeSet<DesignId>) -> bool {
    matches!(item.kind, QueueItemKind::Ship(id) if designs.contains(&id))
}

/// Standard mines laid a year; the only kind that can be detonated.
pub fn lay_rate(f: &Fleet, emp: &Empire) -> u32 {
    f.ships
        .iter()
        .filter_map(|(id, n)| Some((emp.designs.iter().find(|d| d.id == *id)?, n)))
        .map(|(d, n)| standard_rate(d, emp) * n)
        .sum()
}

fn standard_rate(d: &ShipDesign, emp: &Empire) -> u32 {
    compute_design_stats_for_race(d, &emp.tech, &emp.race)
        .mine_layers
        .iter()
        .filter(|(t, _)| *t == MineType::Standard)
        .map(|(_, n)| *n)
        .sum()
}

/// Percentage to lay each year. A new or swept field is filled at full speed. After that the rate
/// never changes, so a parked layer needs no more orders: a field that went off lost a quarter, and
/// grows back just enough to reach the planet when the fuse runs out. It must not reach it sooner,
/// because starbases sweep every field that touches them.
pub fn lay_percent(mines: u64, settled: bool, rate: u32) -> u8 {
    let reach = STAND_OFF * STAND_OFF;
    if mines < SWEPT || (!settled && mines < reach as u64) {
        return 100;
    }
    let a_year = reach / 4.0 / FUSE_YEARS as f32 + YEARLY_LOSS as f32;
    (a_year * 100.0 / rate.max(1) as f32)
        .ceil()
        .clamp(1.0, 100.0) as u8
}

fn best_design(emp: &Empire, trip: f32) -> Option<ShipDesign> {
    let parts = |t: SlotType| {
        ComponentId::ALL
            .iter()
            .copied()
            .filter(move |&c| component_unlocked(emp, c, t))
    };
    let dispenser = parts(SlotType::MineLayer).max_by_key(|&c| match component_spec(c).kind {
        ComponentKind::MineLayer {
            mine_type: MineType::Standard,
            mines_per_year,
        } => mines_per_year,
        _ => 0,
    })?;
    parts(SlotType::Engine)
        .map(|engine| {
            let slot = |slot_index, component, count| SlotAssignment {
                slot_index,
                component,
                count,
            };
            ShipDesign {
                id: 0,
                name: DESIGN_NAME.to_string(),
                hull: HullId::MiniMineLayer,
                slots: vec![
                    slot(0, engine, 1),
                    // Half full: a full load needs twice the fuel and halves the speed.
                    slot(1, dispenser, 2),
                    slot(3, ComponentId::FuelTank, 1),
                ],
            }
        })
        .max_by_key(|d| score(d, emp, trip))
}

/// Higher is better: first a short trip, then many mines for the price.
fn score(d: &ShipDesign, emp: &Empire, trip: f32) -> u32 {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    let mut warp = st.free_warp.max(1);
    for w in 1..=9u8 {
        let eff = st.fuel_eff.get(usize::from(w) - 1).copied().unwrap_or(0);
        let fuel = st.mass as f32 * f32::from(eff) * trip / 20_000.0;
        if fuel <= st.fuel_capacity as f32 {
            warp = warp.max(w);
        }
    }
    let speed = u32::from(warp) * u32::from(warp);
    speed * standard_rate(d, emp).min(300) * 20 / st.cost.resources.max(1)
}

fn longest_trip(view: &PlayerView, sites: &[Site]) -> Option<f32> {
    let home = view.owned_planets.iter().max_by_key(|p| p.population)?;
    sites
        .iter()
        .map(|s| (s.x - home.x).hypot(s.y - home.y))
        .max_by(f32::total_cmp)
}
