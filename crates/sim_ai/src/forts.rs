//! Frontier forts: the cheapest starbase there is, with a stargate if we have one, over every colony near
//! the enemy. No troops can land under a starbase, so each fort has to be shot down first.

use crate::ai_common::is_hostile_empire;
use crate::ai_t2::component_unlocked;
use sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, planet_gross_resources,
    starbase_upgrade_cost_for_race, ComponentKind, MAX_STARBASE_DESIGN_SLOTS,
};
use sim_core::state::{
    BuildQueueItem, ComponentId, Empire, EmpireOrders, HullId, Planet, PlayerView, QueueItemKind,
    ShipDesign, SlotAssignment, SlotType,
};

/// A fort goes to the front of the queue once it costs at most this many years of output.
const PAYABLE_YEARS: u32 = 4;

const FORT_NAME: &str = "Frontier Fort";

/// A colony this close to the enemy, in light years, needs one.
const FRONTIER: f32 = 150.0;

fn is_fort(design: &ShipDesign) -> bool {
    design.name.starts_with(FORT_NAME)
}

/// The rest of the AI treats any planet with a starbase as a shipyard: it ships minerals there and plans upgrades.
/// Forts are not, so it plans from a view without them.
pub fn hide_forts(view: &PlayerView) -> PlayerView {
    let mut view = view.clone();
    let forts: Vec<_> = view
        .empire
        .designs
        .iter()
        .filter(|d| is_fort(d))
        .map(|d| d.id)
        .collect();
    for planet in &mut view.owned_planets {
        if planet.starbase.is_some_and(|id| forts.contains(&id)) {
            planet.starbase = None;
        }
    }
    view.empire.designs.retain(|d| !is_fort(d));
    view
}

/// Mass limits matter most (warships and freighters are heavy), then range.
fn gate_quality(gate: ComponentId) -> (u32, u32) {
    match component_spec(gate).kind {
        ComponentKind::Stargate {
            max_mass,
            max_range,
        } => (max_mass, max_range),
        _ => (0, 0),
    }
}

fn best_gate(emp: &Empire) -> Option<ComponentId> {
    ComponentId::ALL
        .iter()
        .copied()
        .filter(|&id| gate_quality(id).1 > 0 && component_unlocked(emp, id, SlotType::Orbital))
        .max_by_key(|&id| gate_quality(id))
}

fn fort_design(gate: Option<ComponentId>) -> ShipDesign {
    let orbital = hull_spec(HullId::OrbitalFort)
        .slots
        .iter()
        .position(|s| s.slot_type == SlotType::Orbital);
    ShipDesign {
        id: 0,
        name: match gate {
            Some(gate) => format!("{FORT_NAME} {}", component_spec(gate).name),
            None => FORT_NAME.to_string(),
        },
        hull: HullId::OrbitalFort,
        slots: orbital
            .zip(gate)
            .map(|(slot_index, component)| SlotAssignment {
                slot_index,
                component,
                count: 1,
            })
            .into_iter()
            .collect(),
    }
}

/// Designs the best fort the empire can build, and orders it wherever the planet can pay for it soon.
pub fn build_forts(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let front: Vec<_> = view
        .owned_planets
        .iter()
        .filter(|p| near_enemy(view, p))
        .collect();
    if front.is_empty() {
        return;
    }
    let wanted = fort_design(best_gate(emp));
    let known = emp
        .designs
        .iter()
        .find(|d| is_fort(d) && d.slots == wanted.slots);
    let Some(fort) = known else {
        let bases = |d: &&ShipDesign| hull_spec(d.hull).is_starbase;
        if emp.designs.iter().filter(bases).count() >= MAX_STARBASE_DESIGN_SLOTS {
            let unused = emp.designs.iter().find(|d| {
                is_fort(d) && !view.owned_planets.iter().any(|p| p.starbase == Some(d.id))
            });
            orders.delete_designs.extend(unused.map(|d| d.id));
        }
        orders.new_designs.insert(0, wanted);
        return;
    };
    for planet in front {
        if wants_fort(planet, fort, emp) {
            let queue = orders
                .planet_queues
                .entry(planet.id)
                .or_insert_with(|| planet.queue.clone());
            let base_ordered = queue
                .iter()
                .any(|i| matches!(i.kind, QueueItemKind::Starbase(_)));
            if !base_ordered {
                queue.insert(0, BuildQueueItem::new(QueueItemKind::Starbase(fort.id), 1));
            }
        }
    }
}

/// Close to a known enemy world, or to an enemy fleet in sight.
fn near_enemy(view: &PlayerView, p: &Planet) -> bool {
    let near = |x: f32, y: f32| (x - p.x).hypot(y - p.y) <= FRONTIER;
    let enemy = |owner| is_hostile_empire(view, owner);
    view.scanned_fleets
        .iter()
        .any(|f| near(f.x, f.y) && enemy(f.owner))
        || view
            .planet_reports
            .iter()
            .any(|r| near(r.x, r.y) && r.intel.as_ref().and_then(|i| i.owner).is_some_and(enemy))
}

fn wants_fort(planet: &Planet, fort: &ShipDesign, emp: &Empire) -> bool {
    let current = planet
        .starbase
        .and_then(|id| emp.designs.iter().find(|d| d.id == id));
    if let Some(current) = current {
        let gate = |d: &ShipDesign| {
            let s = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            (s.stargate_mass, s.stargate_range)
        };
        if !is_fort(current) || gate(current) >= gate(fort) {
            return false;
        }
    }
    let cost = starbase_upgrade_cost_for_race(current, fort, &emp.tech, &emp.race);
    let has = &planet.surface;
    has.ironium >= cost.minerals.ironium
        && has.boranium >= cost.minerals.boranium
        && has.germanium >= cost.minerals.germanium
        && cost.resources <= planet_gross_resources(planet, emp).saturating_mul(PAYABLE_YEARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_gates_without_a_mass_limit() {
        let light = gate_quality(ComponentId::Stargate100ToAny);
        assert!(gate_quality(ComponentId::StargateAnyTo300) > light);
        assert!(
            gate_quality(ComponentId::StargateAnyTo800)
                > gate_quality(ComponentId::StargateAnyTo300)
        );
    }

    #[test]
    fn a_fort_is_cheap_with_or_without_a_gate() {
        assert!(fort_design(None).slots.is_empty());
        let gated = fort_design(Some(ComponentId::Stargate100To250));
        assert!(is_fort(&gated));
        assert_eq!(gated.slots.len(), 1);
    }
}
