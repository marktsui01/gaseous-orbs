//! Hides the war fleet: adds cloaks to every warship Expert designs.

use bot_kit::sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, validate_design_strict_for_race,
    ComponentKind,
};
use bot_kit::sim_core::state::{ComponentId, Empire, EmpireOrders, ShipDesign, SlotAssignment};

/// Transport Cloaks are missing on purpose: they do nothing on armed ships.
const CLOAKS: [ComponentId; 3] = [
    ComponentId::StealthCloak,
    ComponentId::SuperStealthCloak,
    ComponentId::UltraStealthCloak,
];

/// How much a ship loses when a slot gives up its part. `None` means never touch it.
fn harm(kind: Option<ComponentKind>) -> Option<u32> {
    use ComponentKind as K;
    match kind {
        None => Some(0),
        Some(K::Scanner { .. } | K::ScannerWithStealAndCloak { .. }) => Some(1),
        Some(
            K::Jammer { .. }
            | K::Capacitor { .. }
            | K::CapacitorWithInit { .. }
            | K::FuelTank { .. },
        ) => Some(2),
        _ => None,
    }
}

/// Cloak points of a finished design.
fn points(d: &ShipDesign, emp: &Empire) -> u32 {
    compute_design_stats_for_race(d, &emp.tech, &emp.race).cloak_pts
}

/// The design with one slot given to cloaks, at the least harm. `None` when no slot can take any.
fn with_cloaks_in_one_slot(d: &ShipDesign, emp: &Empire, want: u32) -> Option<ShipDesign> {
    let mut best: Option<((u32, u32), ShipDesign)> = None;
    let have = points(d, emp);
    for (slot_index, def) in hull_spec(d.hull).slots.iter().enumerate() {
        let part = d.slots.iter().find(|s| s.slot_index == slot_index);
        let Some(harm) = harm(part.map(|s| component_spec(s.component).kind)) else {
            continue;
        };
        for component in CLOAKS {
            let ComponentKind::Cloak { cloak_pts, .. } = component_spec(component).kind else {
                continue;
            };
            let mut slots = d.slots.clone();
            slots.retain(|s| s.slot_index != slot_index);
            let count = want.saturating_sub(have).div_ceil(cloak_pts);
            slots.push(SlotAssignment {
                slot_index,
                component,
                count: count.min(u32::from(def.max_count)) as u8,
            });
            slots.sort_by_key(|s| s.slot_index);
            let new = ShipDesign { slots, ..d.clone() };
            let got = points(&new, emp);
            if got <= have || validate_design_strict_for_race(&new, &emp.tech, &emp.race).is_err() {
                continue;
            }
            // Least harm first, then the most cloak.
            let rank = (harm, u32::MAX - got);
            if best.as_ref().is_none_or(|(r, _)| rank < *r) {
                best = Some((rank, new));
            }
        }
    }
    best.map(|(_, d)| d)
}

fn cloak(d: &ShipDesign, emp: &Empire, want: u32) -> ShipDesign {
    let mut d = d.clone();
    while points(&d, emp) < want {
        match with_cloaks_in_one_slot(&d, emp, want) {
            Some(better) => d = better,
            None => break,
        }
    }
    d
}

/// Cloaks every new warship design up to `want` points.
pub fn cover(emp: &Empire, want: u32, orders: &mut EmpireOrders) {
    let warship = |d: &ShipDesign| {
        !hull_spec(d.hull).is_starbase
            && compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
    };
    orders.new_designs = std::mem::take(&mut orders.new_designs)
        .into_iter()
        .filter_map(|d| {
            if !warship(&d) {
                return Some(d);
            }
            let d = cloak(&d, emp, want);
            // Expert never sees its own version built, so it proposes the same one again every year.
            let known = |e: &ShipDesign| e.hull == d.hull && e.slots == d.slots;
            (!emp.designs.iter().any(known)).then_some(d)
        })
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use bot_kit::sim_core::state::{HullId, PlayerView, Prt, TechLevels};

    fn stealthy_empire() -> Empire {
        let raw = include_str!("../../../docs/examples/bot_turn_request.json");
        let mut req: serde_json::Value = serde_json::from_str(raw).unwrap();
        let view: PlayerView = serde_json::from_str(&req["view"].take().to_string()).unwrap();
        let mut emp = view.empire;
        emp.race.prt = Prt::Ss;
        emp.tech = TechLevels::new(12, 12, 12, 12, 12, 12);
        emp
    }

    fn part(slot_index: usize, component: ComponentId, count: u8) -> SlotAssignment {
        SlotAssignment {
            slot_index,
            component,
            count,
        }
    }

    #[test]
    fn warships_are_cloaked_once_and_keep_their_guns() {
        let emp = stealthy_empire();
        let ship = ShipDesign {
            id: 0,
            name: "Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![
                part(0, ComponentId::LongHump6, 2),
                part(3, ComponentId::Laser, 2),
            ],
        };
        let mut orders = EmpireOrders {
            new_designs: vec![ship],
            ..Default::default()
        };
        cover(&emp, 600, &mut orders);
        let cloaked = orders.new_designs[0].clone();
        assert!(points(&cloaked, &emp) >= 600);
        assert!(cloaked.slots.contains(&part(3, ComponentId::Laser, 2)));

        // Expert proposes the plain version again next year. It must not pile up.
        let mut emp = emp;
        emp.designs.push(cloaked.clone());
        orders.new_designs = vec![ShipDesign {
            slots: vec![cloaked.slots[0].clone(), part(3, ComponentId::Laser, 2)],
            ..cloaked
        }];
        cover(&emp, 600, &mut orders);
        assert!(orders.new_designs.is_empty());
    }
}
