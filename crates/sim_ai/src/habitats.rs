//! Prototype: bare bigger hulls over orbital colonies.
use crate::ai_t2::hull_unlocked;
use sim_core::rules::*;
use sim_core::state::*;
pub fn knob(n: &str, d: f64) -> f64 {
    std::env::var(n).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}
const NAME: &str = "Habitat";
pub fn grow(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let mode = knob("HAB", 0.0) as u32;
    if emp.race.prt != Prt::Ar || mode == 0 { return; }
    let ours = |d: &ShipDesign| d.name.starts_with(NAME);
    let keep: Vec<_> = emp.designs.iter().filter(|d| ours(d)).map(|d| d.id).collect();
    orders.delete_designs.retain(|d| !keep.contains(d));
    let mut hulls = vec![];
    if mode & 1 > 0 { hulls.push(HullId::SpaceDock) }
    if mode & 2 > 0 { hulls.push(HullId::OrbitalStarbase) }
    if mode & 4 > 0 { hulls.push(HullId::UltraStation) }
    hulls.retain(|h| hull_unlocked(emp, *h));
    let mut n = emp.designs.iter().filter(|d| hull_spec(d.hull).is_starbase).count();
    for h in &hulls {
        if !emp.designs.iter().any(|d| ours(d) && d.hull == *h) && n < MAX_STARBASE_DESIGN_SLOTS {
            orders.new_designs.push(ShipDesign { id: 0, name: format!("{NAME} {h:?}"), hull: *h, slots: vec![] });
            n += 1;
        }
    }
    let pct = knob("HPCT", 20.0) as u64;
    let years = knob("HYEARS", 5.0) as u32;
    for p in &view.owned_planets {
        let Some(cur) = p.starbase.and_then(|s| emp.designs.iter().find(|d| d.id == s)) else { continue };
        let cap = planet_max_pop(p, emp).max(1);
        if (p.population as u64) * 100 < pct * cap as u64 || planet_habitability(p.env, &emp.race) <= 0 { continue }
        let q = orders.planet_queues.get(&p.id).unwrap_or(&p.queue);
        if q.iter().any(|i| matches!(i.kind, QueueItemKind::Starbase(_))) { continue }
        let cap_of = |h: HullId| match h { HullId::OrbitalFort => 1, HullId::SpaceDock => 2, HullId::OrbitalStarbase => 4, HullId::UltraStation => 8, _ => 12 };
        let best = hulls.iter().rev().filter(|h| cap_of(**h) > cap_of(cur.hull)).filter_map(|h| emp.designs.iter().find(|d| ours(d) && d.hull == *h)).find(|d| {
            let c = starbase_upgrade_cost_for_race(Some(cur), d, &emp.tech, &emp.race);
            let s = &p.surface;
            s.ironium >= c.minerals.ironium && s.boranium >= c.minerals.boranium && s.germanium >= c.minerals.germanium && c.resources <= planet_gross_resources(p, emp) * years
        });
        if let Some(d) = best {
            let mut q = q.clone();
            q.insert(0, BuildQueueItem::new(QueueItemKind::Starbase(d.id), 1));
            orders.planet_queues.insert(p.id, q);
        }
    }
}

pub fn bio(emp: &Empire) -> bool {
    emp.race.prt == Prt::Ar && (emp.tech.biotechnology as f64) < knob("BIO", 0.0) && emp.tech.energy as f64 >= knob("BIOEN", 8.0)
}
/// Strongest armour, preferring kinds that need no ironium.
pub fn armour(emp: &Empire) -> Option<ComponentId> {
    let val = |c: ComponentId| { let s = component_spec(c); let ComponentKind::Armor { armor } = s.kind else { return 0 }; if s.cost.minerals.ironium == 0 { armor * 2 } else { armor } };
    ComponentId::ALL.iter().copied().filter(|&c| val(c) > 0 && crate::ai_t2::component_unlocked(emp, c, SlotType::Armor)).max_by_key(|&c| val(c))
}
