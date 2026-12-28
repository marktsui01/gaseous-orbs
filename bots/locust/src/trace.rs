use bot_kit::sim_core::state::*;
use bot_kit::Turn;
pub fn trace(turn: &Turn, o: &EmpireOrders) {
    let v = &turn.view;
    let e = &v.empire;
    if turn.turn_index > 100 || (turn.turn_index > 24 && turn.turn_index % 5 != 0) { return; }
    let hw = v.owned_planets.iter().find(|p| p.is_homeworld);
    let dn = |id: &u32| e.designs.iter().find(|d| d.id == *id).map(|d| format!("{:?}", d.hull)).unwrap_or_default();
    let mut ships = std::collections::BTreeMap::new();
    let mut col = 0;
    let mut idle = 0;
    for f in &v.owned_fleets { for (d, n) in &f.ships { *ships.entry(dn(d)).or_insert(0) += n; if dn(d).contains("Freighter") && !o.fleet_waypoints.contains_key(&f.id) && f.waypoints.is_empty() { idle += n; } } col += f.cargo_colonists; }
    let free: Vec<_> = v.planet_reports.iter().filter(|r| r.intel.as_ref().is_some_and(|i| i.owner.is_none())).collect();
    let cnt = |lo: i32, hi: i32| free.iter().filter(|r| r.hab_now.is_some_and(|h| h >= lo && h < hi)).count();
    let mut pops: Vec<_> = v.owned_planets.iter().filter(|p| !p.is_homeworld).map(|p| (p.population / 1000, p.factories, p.mines, p.surface.germanium, v.planet_reports.iter().find(|r| r.id == p.id).and_then(|r| r.hab_now).unwrap_or(0))).collect();
    pops.sort(); pops.reverse(); pops.truncate(8);
    let res = |p: &Planet| bot_kit::sim_core::rules::planet_gross_resources(p, e);
    let tot: u32 = v.owned_planets.iter().map(res).sum();
    let pop: u32 = v.owned_planets.iter().map(|p| p.population / 1000).sum();
    let enemy = v.planet_reports.iter().filter(|r| r.intel.as_ref().is_some_and(|i| i.owner.is_some_and(|o| o != e.id))).count();
    eprintln!("Y{} e{} pl{} POP {pop} RES {tot} enemy {enemy} tech {:?} hw {:?} res% {:?}/{} fl {ships:?} idlefr {idle} cargo {col} free<1:{} 1-20:{} 20-35:{} 35+:{} unk:{} col{pops:?}\n    q {:?}", turn.turn_index, e.id, v.owned_planets.len(),
        (e.tech.energy, e.tech.weapons, e.tech.propulsion, e.tech.construction, e.tech.electronics, e.tech.biotechnology),
        hw.map(|p| (p.population, p.factories, p.mines, p.surface.ironium, p.surface.boranium, p.surface.germanium, res(p))),
        o.research_pct, e.research_pct, cnt(-99,1), cnt(1,20), cnt(20,35), cnt(35,101),
        v.planet_reports.iter().filter(|r| r.hab_now.is_none()).count(),
        hw.map(|p| o.planet_queues.get(&p.id).unwrap_or(&p.queue).iter().map(|q| match &q.kind { QueueItemKind::Ship(d) => format!("{}x{}", dn(d), q.count), k => format!("{k:?}x{}", q.count) }).collect::<Vec<_>>()));
}
