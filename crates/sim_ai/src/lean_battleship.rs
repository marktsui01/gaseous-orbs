//! A battleship for yards that are short of ironium. The usual missile battleship needs over 1000 kT,
//! which mined-out worlds cannot supply. Beams and organic armour need none, so this one costs about
//! a sixth of that and wins easily when both sides spend the same ironium.

use crate::ai_common::DesignIndex;
use crate::ai_t2::{best_engine_for_map, component_unlocked, hull_unlocked};
use sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, validate_design_strict_for_race,
    ComponentKind,
};
use sim_core::state::{
    ComponentId, DesignId, Empire, EmpireOrders, HullId, PlayerView, Prt, QueueItemKind,
    ShipDesign, SlotAssignment, SlotType,
};
use std::collections::BTreeSet;

const NAME: &str = "Lean Battleship";
const MAX_SHIP_DESIGNS: usize = 24;

const BEAMS: [ComponentId; 3] = [
    ComponentId::StreamingPulverizer,
    ComponentId::MyopicDisruptor,
    ComponentId::MiniBlaster,
];
const SHIELDS: [ComponentId; 7] = [
    ComponentId::CompletePhaseShield,
    ComponentId::ElephantHideFortress,
    ComponentId::GorillaDelagator,
    ComponentId::BearNeutrinoBarrier,
    ComponentId::WolverineShield,
    ComponentId::CowHideShield,
    ComponentId::MoleSkinShield,
];
const JAMMERS: [ComponentId; 4] = [
    ComponentId::Jammer50,
    ComponentId::Jammer30,
    ComponentId::Jammer20,
    ComponentId::Jammer10,
];
const CAPACITORS: [ComponentId; 2] = [ComponentId::FluxCapacitor, ComponentId::EnergyCapacitor];
const THRUSTERS: [ComponentId; 2] = [ComponentId::Overthruster, ComponentId::ManeuveringJet];

fn first_unlocked(emp: &Empire, slot: SlotType, options: &[ComponentId]) -> Option<ComponentId> {
    options
        .iter()
        .copied()
        .find(|&c| component_unlocked(emp, c, slot))
}

/// The best ironium-light battleship our tech allows.
fn blueprint(emp: &Empire, map_width: f32, enemy_uses_beams: bool) -> Option<ShipDesign> {
    let hull = HullId::Battleship;
    if !hull_unlocked(emp, hull) {
        return None;
    }
    let beam = first_unlocked(emp, SlotType::Weapon, &BEAMS)?;
    let jammer = first_unlocked(emp, SlotType::Electrical, &JAMMERS);
    let capacitor = first_unlocked(emp, SlotType::Electrical, &CAPACITORS);
    let electronics = if enemy_uses_beams {
        capacitor.or(jammer)
    } else {
        jammer.or(capacitor)
    };
    let slots = hull_spec(hull)
        .slots
        .iter()
        .enumerate()
        .filter_map(|(slot_index, slot)| {
            let component = match slot.slot_type {
                SlotType::Engine => Some(best_engine_for_map(emp, true, map_width)),
                SlotType::Weapon => Some(beam),
                SlotType::Shield => first_unlocked(emp, SlotType::Shield, &SHIELDS),
                SlotType::Armor => Some(ComponentId::OrganicArmor),
                SlotType::Scanner => first_unlocked(emp, SlotType::Mechanical, &THRUSTERS),
                _ => electronics,
            }?;
            Some(SlotAssignment {
                slot_index,
                component,
                count: slot.max_count,
            })
        })
        .collect();
    let design = ShipDesign {
        id: 0,
        name: format!("{NAME} {}", emp.tech.weapons),
        hull,
        slots,
    };
    validate_design_strict_for_race(&design, &emp.tech, &emp.race).ok()?;
    Some(design)
}

fn is_lean(d: &ShipDesign) -> bool {
    d.name.starts_with(NAME)
}

/// The newest of our battleships already on the books.
fn battleship(emp: &Empire) -> Option<DesignId> {
    emp.designs
        .iter()
        .filter(|d| is_lean(d))
        .map(|d| d.id)
        .max()
}

/// The enemy warships seen carry beams rather than missiles.
fn enemy_uses_beams(view: &PlayerView) -> bool {
    let (mut beams, mut missiles) = (0u32, 0u32);
    for d in view
        .empire
        .seen_designs
        .values()
        .filter(|d| !hull_spec(d.hull).is_starbase)
    {
        for s in &d.slots {
            match component_spec(s.component).kind {
                ComponentKind::Beam { .. } => beams += u32::from(s.count),
                ComponentKind::Torpedo { .. } => missiles += u32::from(s.count),
                _ => {}
            }
        }
    }
    beams > missiles * 2
}

/// Keeps the design current and swaps it in where a yard cannot pay the ironium for the usual one.
pub fn modernise(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    // This race has its own contest between designs, and did no better with this one.
    if emp.race.prt == Prt::Ar {
        return;
    }
    let didx = DesignIndex::new(emp);
    let current = battleship(emp).and_then(|id| emp.designs.iter().find(|d| d.id == id));
    let wanted = blueprint(emp, view.width, enemy_uses_beams(view));
    let is_rival = |d: &ShipDesign| d.hull == HullId::Battleship && !is_lean(d);
    if let Some(design) = wanted {
        let core = |d: &ShipDesign| -> BTreeSet<ComponentId> {
            d.slots.iter().map(|s| s.component).collect()
        };
        let changed = current.map_or(3, |c| core(&design).difference(&core(c)).count());
        let beam_changed = current.is_none_or(|c| {
            !BEAMS
                .iter()
                .any(|b| core(c).contains(b) && core(&design).contains(b))
        });
        let room = didx.ship_design_count() + orders.new_designs.len() < MAX_SHIP_DESIGNS;
        if room && (beam_changed || changed >= 2) {
            orders.new_designs.push(design);
        }
    }
    let Some(ours) = battleship(emp) else { return };
    orders.delete_designs.retain(|&id| id != ours);
    for planet in &view.owned_planets {
        let Some(queue) = orders.planet_queues.get_mut(&planet.id) else {
            continue;
        };
        for item in queue {
            let QueueItemKind::Ship(id) = item.kind else {
                continue;
            };
            let Some(rival) = emp.designs.iter().find(|d| d.id == id && is_rival(d)) else {
                continue;
            };
            let cost = compute_design_stats_for_race(rival, &emp.tech, &emp.race).cost;
            if planet.surface.ironium < cost.minerals.ironium * item.count.max(1) {
                item.kind = QueueItemKind::Ship(ours);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_t2::{build_warship_design_t2, SeenThreatProfile};
    use sim_core::galaxy::generate_galaxy;
    use sim_core::state::TechLevels;

    fn empire(level: u8) -> Empire {
        let universe = generate_galaxy(1, 20, 2);
        let mut emp = universe.empires.values().next().unwrap().clone();
        emp.tech = TechLevels {
            energy: level,
            weapons: level,
            propulsion: level,
            construction: level,
            electronics: level,
            biotechnology: level,
        };
        emp
    }

    #[test]
    fn battleship_needs_a_fraction_of_the_ironium_of_experts() {
        let emp = empire(14);
        let iron = |d: &ShipDesign| {
            compute_design_stats_for_race(d, &emp.tech, &emp.race)
                .cost
                .minerals
                .ironium
        };
        let ours = blueprint(&emp, 1_200.0, false).unwrap();
        let threats = SeenThreatProfile::default();
        let experts =
            build_warship_design_t2(&emp, HullId::Battleship, &threats, "x".into()).unwrap();
        assert!(iron(&ours) * 4 < iron(&experts));
    }

    #[test]
    fn no_battleship_before_the_hull_is_known() {
        assert!(blueprint(&empire(12), 1_200.0, false).is_none());
    }
}
