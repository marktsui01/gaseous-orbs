use serde::{Deserialize, Serialize};
use sim_core::rules::{component_spec, compute_design_stats_for_race, hull_spec, ComponentKind};
use sim_core::state::{
    ComponentId, ComputedShipStats, DesignId, EmpireId, HullId, Planet, QueueItemKind, ShipDesign,
    UniverseState,
};
use sim_core::turn::fleet_has_ramscoop;
use std::collections::BTreeMap;

/// Structured per-empire economic, research, fleet, and blunder checkpoint snapshot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BlunderSnapshot {
    pub year: u32,
    pub colonies: usize,
    pub pop_k: u32,
    pub tech_sum: u32,
    pub weapons_tech: u8,
    pub elec_tech: u8,
    pub surveyed_pct_x10: u16,
    pub warships: u32,
    pub bombers: u32,
    pub miners: u32,
    pub freighters: u32,
    pub col_ships: u32,
    pub idle_loaded_colships: u32,
    pub crawl_fleets: u32,
    pub sb_fort: u16,
    pub sb_orb: u16,
    pub sb_ultra: u16,
    pub sb_ds: u16,
    pub starved_yards: u16,
    pub yard_med_fe: u32,
    pub pkts_own: u16,
    pub pkts_enemy_sb: u16,
    pub pkts_enemy_open: u16,
    pub minefields: u16,
    pub tach_deployed: bool,
    pub avg_warship_wpn_req_x10: u16,
}

/// Captures lightweight blunder and strength metrics for `eid` from `u`.
pub fn capture_blunder_snapshot(u: &UniverseState, eid: EmpireId) -> BlunderSnapshot {
    let mut snap = BlunderSnapshot {
        year: u.year,
        ..Default::default()
    };
    let Some(emp) = u.empires.get(&eid) else {
        return snap;
    };

    snap.tech_sum = emp.tech.total();
    snap.weapons_tech = emp.tech.weapons;
    snap.elec_tech = emp.tech.electronics;
    let surveyed_cnt = emp
        .planet_intel
        .values()
        .filter(|i| i.env.is_some())
        .count();
    snap.surveyed_pct_x10 = ((surveyed_cnt * 1000) / u.planets.len().max(1)).min(1000) as u16;

    struct DesignMeta<'a> {
        design: &'a ShipDesign,
        stats: ComputedShipStats,
        max_wpn_req: u8,
        has_tach: bool,
    }

    let designs: BTreeMap<DesignId, DesignMeta<'_>> = emp
        .designs
        .iter()
        .map(|d| {
            let stats = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            let mut max_wpn_req = 0u8;
            let mut has_tach = stats.tachyon_detectors > 0;
            for slot in &d.slots {
                if slot.count == 0 {
                    continue;
                }
                if slot.component == ComponentId::TachyonDetector {
                    has_tach = true;
                }
                let spec = component_spec(slot.component);
                if matches!(
                    spec.kind,
                    ComponentKind::Beam { .. } | ComponentKind::Torpedo { .. }
                ) {
                    max_wpn_req = max_wpn_req.max(spec.req_tech.weapons);
                }
            }
            (
                d.id,
                DesignMeta {
                    design: d,
                    stats,
                    max_wpn_req,
                    has_tach,
                },
            )
        })
        .collect();

    let mut pop_sum = 0u64;
    let mut yard_fes: Vec<u32> = Vec::new();
    let mut planet_by_id: BTreeMap<u32, &Planet> = BTreeMap::new();

    for p in &u.planets {
        planet_by_id.insert(p.id, p);
        if p.owner != Some(eid) {
            continue;
        }
        snap.colonies += 1;
        pop_sum += p.population as u64;
        if let Some(sb_id) = p.starbase {
            if let Some(meta) = designs.get(&sb_id) {
                if meta.has_tach {
                    snap.tach_deployed = true;
                }
                match meta.design.hull {
                    HullId::OrbitalFort => snap.sb_fort = snap.sb_fort.saturating_add(1),
                    HullId::OrbitalStarbase => snap.sb_orb = snap.sb_orb.saturating_add(1),
                    HullId::UltraStation => snap.sb_ultra = snap.sb_ultra.saturating_add(1),
                    HullId::DeathStar => snap.sb_ds = snap.sb_ds.saturating_add(1),
                    _ => {}
                }
            }
        }
        if matches!(
            p.queue.first().map(|item| item.kind),
            Some(QueueItemKind::Ship(_))
        ) {
            yard_fes.push(p.surface.ironium);
            if p.surface.ironium < 50 {
                snap.starved_yards = snap.starved_yards.saturating_add(1);
            }
        }
    }

    snap.pop_k = (pop_sum / 1000) as u32;
    if !yard_fes.is_empty() {
        yard_fes.sort_unstable();
        snap.yard_med_fe = yard_fes[yard_fes.len() / 2];
    }

    let mut warship_wpn_req_sum = 0u64;
    for f in u.fleets.values() {
        if f.owner != eid {
            continue;
        }
        if f.fuel == 0
            && !fleet_has_ramscoop(f, emp)
            && f.waypoints.first().is_some_and(|w| w.warp <= 2)
        {
            snap.crawl_fleets = snap.crawl_fleets.saturating_add(1);
        }
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            let Some(meta) = designs.get(&did) else {
                continue;
            };
            if meta.has_tach {
                snap.tach_deployed = true;
            }
            let st = &meta.stats;
            let is_col = st.can_colonize
                || matches!(
                    meta.design.hull,
                    HullId::ColonyShip | HullId::MiniColonyShip
                );
            let is_bomber = st.bomb_power > 0 || st.bomb_smart_pop > 0 || st.bomb_retro > 0;
            let is_miner = st.mining_rate > 0;
            let is_freighter =
                st.cargo_capacity > 0 && !is_col && !st.is_armed() && !is_bomber && !is_miner;
            let is_warship =
                !st.is_starbase && !is_bomber && st.is_armed() && st.mine_layers.is_empty();

            if is_col {
                snap.col_ships = snap.col_ships.saturating_add(cnt);
                if f.waypoints.is_empty() && f.cargo_colonists > 0 {
                    snap.idle_loaded_colships = snap.idle_loaded_colships.saturating_add(cnt);
                }
            }
            if is_bomber {
                snap.bombers = snap.bombers.saturating_add(cnt);
            }
            if is_miner {
                snap.miners = snap.miners.saturating_add(cnt);
            }
            if is_freighter {
                snap.freighters = snap.freighters.saturating_add(cnt);
            }
            if is_warship {
                snap.warships = snap.warships.saturating_add(cnt);
                warship_wpn_req_sum += (meta.max_wpn_req as u64) * (cnt as u64);
            }
        }
    }

    if snap.warships > 0 {
        snap.avg_warship_wpn_req_x10 =
            ((warship_wpn_req_sum * 10 + (snap.warships as u64 / 2)) / snap.warships as u64) as u16;
    }

    for pk in u.packets.values() {
        if pk.owner != eid {
            continue;
        }
        if let Some(dest) = planet_by_id.get(&pk.dest_planet_id) {
            if dest.owner == Some(eid) {
                snap.pkts_own = snap.pkts_own.saturating_add(1);
            } else if dest.owner.is_some() && dest.starbase.is_some() {
                snap.pkts_enemy_sb = snap.pkts_enemy_sb.saturating_add(1);
            } else {
                snap.pkts_enemy_open = snap.pkts_enemy_open.saturating_add(1);
            }
        }
    }

    snap.minefields = u
        .minefields
        .values()
        .filter(|mf| mf.owner == eid && mf.mines > 0)
        .count() as u16;

    let _ = hull_spec(HullId::Scout);
    snap
}
