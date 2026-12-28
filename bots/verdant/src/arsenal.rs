//! Warships this race can afford in bulk. Expert's missile battleships need over 1000 kT of ironium
//! each, which mined-out worlds cannot supply. Beams and organic armour need none, so these cost
//! about a sixth of that and win easily when both sides spend the same ironium.

use bot_kit::sim_ai::ai_common::DesignIndex;
use bot_kit::sim_ai::ai_t2::{best_engine_for_map, component_unlocked, hull_unlocked};
use bot_kit::sim_core::rules::{
    component_spec, hull_spec, validate_design_strict_for_race, ComponentKind,
};
use bot_kit::sim_core::state::{
    ComponentId, DesignId, Empire, EmpireOrders, HullId, PlayerView, QueueItemKind,
    ShipDesign, SlotAssignment, SlotType,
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
    if wanted.is_some() {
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
    for queue in orders.planet_queues.values_mut() {
        for item in queue {
            if matches!(item.kind, QueueItemKind::Ship(id) if rivals.contains(&id)) {
                item.kind = QueueItemKind::Ship(ours);
            }
        }
    }
}
