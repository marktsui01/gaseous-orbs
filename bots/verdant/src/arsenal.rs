//! Warships this race can afford in bulk. Expert's missile battleships need over 1000 kT of ironium
//! each, which mined-out worlds cannot supply. Beams and organic armour need none, so these cost
//! about a sixth of that and win easily when both sides spend the same ironium.

use bot_kit::sim_ai::ai_common::DesignIndex;
use bot_kit::sim_ai::ai_t2::{best_engine_for_map, component_unlocked, hull_unlocked};
use bot_kit::sim_core::rules::{
    component_spec, hull_spec, validate_design_strict_for_race, ComponentKind,
};
use bot_kit::sim_core::state::{
    ComponentId, DesignId, Empire, EmpireOrders, HullId, PlayerView, QueueItemKind, ShipDesign,
    SlotAssignment, SlotType,
};
use std::collections::BTreeSet;

const NAME: &str = "Thornwood";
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

fn is_ours(d: &ShipDesign) -> bool {
    d.name.starts_with(NAME)
}

/// The newest of our battleships already on the books.
pub fn battleship(emp: &Empire) -> Option<DesignId> {
    emp.designs
        .iter()
        .filter(|d| is_ours(d))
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

/// Keeps our battleship design current and swaps it in wherever Expert ordered its own.
pub fn modernise(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let didx = DesignIndex::new(emp);
    let current = battleship(emp).and_then(|id| emp.designs.iter().find(|d| d.id == id));
    let wanted = blueprint(emp, view.width, enemy_uses_beams(view));
    let is_rival = |d: &ShipDesign| d.hull == HullId::Battleship && !is_ours(d);
    let only_when_short = bot_kit::knob("BB", 1.0) == 2.0;
    if wanted.is_some() && !only_when_short {
        orders.new_designs.retain(|d| !is_rival(d));
    }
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
    let rivals: BTreeSet<DesignId> = emp
        .designs
        .iter()
        .filter(|d| is_rival(d))
        .map(|d| d.id)
        .collect();
    for (pid, queue) in &mut orders.planet_queues {
        let iron = view.owned_planets.iter().find(|p| p.id == *pid).map_or(0, |p| p.surface.ironium);
        for item in queue {
            let QueueItemKind::Ship(id) = item.kind else { continue };
            if !rivals.contains(&id) { continue }
            let need = emp.designs.iter().find(|d| d.id == id).map_or(0, |d| bot_kit::sim_core::rules::compute_design_stats_for_race(d, &emp.tech, &emp.race).cost.minerals.ironium);
            if only_when_short && iron >= need * item.count.max(1) { continue }
            item.kind = QueueItemKind::Ship(ours);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bot_kit::sim_ai::ai_t2::{build_warship_design_t2, SeenThreatProfile};
    use bot_kit::sim_core::galaxy::generate_galaxy;
    use bot_kit::sim_core::rules::compute_design_stats_for_race;
    use bot_kit::sim_core::state::TechLevels;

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
