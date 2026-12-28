//! Early research order. Expert starts with weapons; growth needs better freighters, engines and
//! terraforming first.

use bot_kit::knob;
use bot_kit::sim_core::state::{EmpireOrders, PlayerView, TechField};

const GROWTH_PATH: [(TechField, u8); 10] = [
    (TechField::Construction, 3),
    (TechField::Propulsion, 3),
    (TechField::Propulsion, 5),
    (TechField::Biotechnology, 9),
    (TechField::Construction, 8),
    (TechField::Biotechnology, 13),
    (TechField::Weapons, 12),
    (TechField::Construction, 13),
    (TechField::Electronics, 10),
    (TechField::Energy, 10),
];

pub fn steer(view: &PlayerView, orders: &mut EmpireOrders) {
    let t = &view.empire.tech;
    let level = |f: TechField| match f {
        TechField::Energy => t.energy,
        TechField::Weapons => t.weapons,
        TechField::Propulsion => t.propulsion,
        TechField::Construction => t.construction,
        TechField::Electronics => t.electronics,
        TechField::Biotechnology => t.biotechnology,
    };
    let steps = knob("RSTEPS", 0.0) as usize;
    if let Some((field, _)) = GROWTH_PATH.iter().take(steps).find(|(f, l)| level(*f) < *l) {
        orders.research_field = Some(*field);
    }
}
