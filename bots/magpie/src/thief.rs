//! The troop raider: a cloaked Rogue that carries colonists and lands them on unguarded enemy
//! colonies.

use bot_kit::sim_ai::ai_t2::{component_unlocked_any, hull_unlocked};
use bot_kit::sim_core::rules::{
    component_spec, compute_design_stats_for_race, hull_spec, validate_design_strict_for_race,
    ComponentKind,
};
use bot_kit::sim_core::state::{
    ComponentId, DesignId, Empire, Fleet, HullId, ShipDesign, SlotAssignment, SlotType, TechField,
    TechLevels,
};

const NAME: &str = "Magpie ";
/// Light years a raid covers before the thief is out of colonists.
const RAID_LY: f32 = 1_000.0;

pub fn is_thief(d: &ShipDesign) -> bool {
    d.name.starts_with(NAME)
}

pub fn is_thief_fleet(f: &Fleet, emp: &Empire) -> bool {
    f.ships
        .keys()
        .any(|id| emp.designs.iter().any(|d| d.id == *id && is_thief(d)))
}

/// Colonists moved per year of flight, over a raid that starts with full holds. Judges a design.
fn throughput(d: &ShipDesign, emp: &Empire) -> u32 {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    let mass = st.mass as f32 + st.cargo_capacity as f32 * 0.7;
    let warp = (1..=9u8)
        .rev()
        .find(|w| {
            let burn = f32::from(st.fuel_eff[usize::from(*w) - 1]);
            mass * burn * RAID_LY * 0.85 / 20_000.0 <= st.fuel_capacity as f32
        })
        .unwrap_or(1);
    u32::from(warp).pow(2) * st.cargo_capacity
}

fn best_part(
    emp: &Empire,
    allowed: &[SlotType],
    rank: fn(&ComponentKind) -> u32,
) -> Option<ComponentId> {
    ComponentId::ALL
        .iter()
        .copied()
        .filter(|&c| component_unlocked_any(emp, c, allowed))
        .map(|c| (rank(&component_spec(c).kind), c))
        .filter(|(r, _)| *r > 0)
        .max_by_key(|(r, _)| *r)
        .map(|(_, c)| c)
}

fn cargo_rank(k: &ComponentKind) -> u32 {
    match k {
        ComponentKind::Cargo { capacity } => *capacity,
        _ => 0,
    }
}

fn beam_rank(k: &ComponentKind) -> u32 {
    match k {
        ComponentKind::Beam {
            damage,
            is_sapper: false,
            ..
        } => *damage,
        _ => 0,
    }
}

fn fuel_rank(k: &ComponentKind) -> u32 {
    match k {
        ComponentKind::FuelTank { capacity } => *capacity,
        _ => 0,
    }
}

/// The best troop raider this empire can build now. An armed one gives up a hold for beams.
pub fn design(emp: &Empire, year: u32, armed: bool) -> Option<ShipDesign> {
    if !hull_unlocked(emp, HullId::Rogue) {
        return None;
    }
    let hull = hull_spec(HullId::Rogue);
    let scanners = [
        ComponentId::DolphinScanner,
        ComponentId::ChameleonScanner,
        ComponentId::FerretScanner,
    ];
    let mut best: Option<((u32, u32), ShipDesign)> = None;
    let choices = ComponentId::ALL
        .into_iter()
        .flat_map(|e| [(e, 0), (e, 1), (e, 2)]);
    for (engine, pods) in choices {
        if !component_unlocked_any(emp, engine, &[SlotType::Engine])
            || matches!(
                component_spec(engine).kind,
                ComponentKind::Engine {
                    is_radiating: true,
                    ..
                }
            )
        {
            continue;
        }
        let mut general = 0;
        let slots = hull
            .slots
            .iter()
            .enumerate()
            .filter_map(|(slot_index, def)| {
                let component = match def.slot_type {
                    SlotType::Engine => Some(engine),
                    SlotType::Scanner => scanners
                        .into_iter()
                        .find(|&c| component_unlocked_any(emp, c, def.allowed_types)),
                    SlotType::General => {
                        general += 1;
                        let rank = if armed && general == 1 {
                            beam_rank
                        } else if general <= pods {
                            cargo_rank
                        } else {
                            fuel_rank
                        };
                        best_part(emp, def.allowed_types, rank)
                    }
                    _ => None,
                }?;
                Some(SlotAssignment {
                    slot_index,
                    component,
                    count: def.max_count,
                })
            })
            .collect();
        let d = ShipDesign {
            id: 0,
            name: format!("{NAME}{year}"),
            hull: HullId::Rogue,
            slots,
        };
        if validate_design_strict_for_race(&d, &emp.tech, &emp.race).is_err() {
            continue;
        }
        let st = compute_design_stats_for_race(&d, &emp.tech, &emp.race);
        let rank = (throughput(&d, emp), u32::MAX - st.cost.resources);
        if best.as_ref().is_none_or(|(r, _)| rank > *r) {
            best = Some((rank, d));
        }
    }
    best.map(|(_, d)| d)
}

pub struct Designs {
    /// Design to build this year.
    pub build: Option<DesignId>,
    pub new: Option<ShipDesign>,
    pub retire: Vec<DesignId>,
}

pub fn plan_designs(emp: &Empire, year: u32, armed: bool) -> Designs {
    let best = emp
        .designs
        .iter()
        .filter(|d| is_thief(d))
        .max_by_key(|d| (throughput(d, emp), d.id));
    let new = design(emp, year, armed)
        .filter(|n| best.is_none_or(|b| throughput(n, emp) > throughput(b, emp) * 5 / 4));
    Designs {
        build: best.map(|d| d.id),
        new,
        retire: emp
            .designs
            .iter()
            .filter(|d| is_thief(d) && Some(d.id) != best.map(|b| b.id))
            .map(|d| d.id)
            .collect(),
    }
}

/// Research that gets the first thieves flying, in order. `None` once it is done.
pub fn next_tech(t: &TechLevels) -> Option<TechField> {
    let goals = [
        (TechField::Construction, 3),
        (TechField::Propulsion, 5),
        (TechField::Construction, 8),
        (TechField::Propulsion, 7),
        (TechField::Energy, 3),
        (TechField::Electronics, 6),
        (TechField::Propulsion, 9),
    ];
    goals
        .into_iter()
        .find(|(f, level)| t.get(*f) < *level)
        .map(|(f, _)| f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn research_stops_once_the_goals_are_met() {
        let mut tech = TechLevels::default();
        let mut steps = 0;
        while let Some(field) = next_tech(&tech) {
            tech.set(field, tech.get(field) + 1);
            steps += 1;
            assert!(steps < 100);
        }
        assert_eq!((tech.construction, tech.propulsion), (8, 9));
    }
}
