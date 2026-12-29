use std::collections::{BTreeMap, BTreeSet, HashSet};

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::rules::{
    ar_intrinsic_scanner_ranges, best_terraformed_env, cloak_pct_after_tachyons,
    cloak_pct_from_points, compute_design_stats_for_race, planet_habitability, planet_max_pop,
    planet_scanner_ranges_for_race, same_team,
};
use crate::spatial::SpatialGrid;
use crate::state::{
    DesignId, Empire, EmpireId, Fleet, FleetId, Lrt, Minefield, MinefieldId, PlanetId, PlanetIntel,
    PlanetReportView, PlayerView, Prt, ScannedFleet, ShipDesign, UniverseState,
    WormholeEndpointView, WormholeSide,
};

#[derive(Debug, Clone, Copy)]
pub struct ScannerSource {
    pub x: f32,
    pub y: f32,
    pub normal_range: f32,
    pub pen_range: f32,
    pub tachyon_count: u32,
    pub can_orbit_scan: bool,
    /// Set when this is a Space Demolition minefield, which sees only fleets inside it.
    pub minefield_id: Option<MinefieldId>,
}

fn coord_key(x: f32, y: f32) -> (i32, i32) {
    ((x * 2.0).round() as i32, (y * 2.0).round() as i32)
}

/// Classic Stars! Packet Physics (PP) packets carry a built-in penetrating scanner
/// with range equal to `warp^2` light-years (active even with No Advanced Scanners).
pub fn pp_packet_scan_range(warp: u8) -> f32 {
    (warp.max(1) as f32).powi(2)
}

pub fn fleet_cloak_pct(fleet: &Fleet, emp: &Empire) -> f32 {
    let cargo_mass = if emp.race.prt == Prt::Ss {
        0
    } else {
        fleet.cargo_minerals.total() + fleet.cargo_colonists.div_ceil(100)
    };
    let mut dry_mass = 0u32;
    let mut weighted_pts = 0.0f64;
    for (&did, &cnt) in &fleet.ships {
        if cnt == 0 {
            continue;
        }
        if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            dry_mass += st.mass * cnt;
            weighted_pts += st.cloak_pts as f64 * st.mass as f64 * cnt as f64;
        }
    }
    let denom = dry_mass as f64 + cargo_mass as f64;
    if denom <= 0.0 {
        return 0.0;
    }
    cloak_pct_from_points((weighted_pts / denom) as f32)
}

pub fn empire_scanners(universe: &UniverseState, empire_id: EmpireId) -> Vec<ScannerSource> {
    if !universe.empires.contains_key(&empire_id) {
        return Vec::new();
    }
    let team_members: Vec<EmpireId> = universe
        .empires
        .keys()
        .copied()
        .filter(|&eid| same_team(universe, empire_id, eid))
        .collect();
    let mut scanners = Vec::new();
    for member_id in team_members {
        scanners.extend(single_empire_scanners(universe, member_id));
    }
    scanners
}

fn single_empire_scanners(universe: &UniverseState, empire_id: EmpireId) -> Vec<ScannerSource> {
    let Some(emp) = universe.empires.get(&empire_id) else {
        return Vec::new();
    };
    let is_nas = emp.race.has_lrt(Lrt::Nas);
    let mut scanners = Vec::new();
    for p in &universe.planets {
        if p.owner == Some(empire_id) {
            let (mut p_norm, mut p_pen) =
                if p.has_scanner && !(emp.race.prt == Prt::Ar && p.is_orbital_colony) {
                    planet_scanner_ranges_for_race(&emp.tech, &emp.race)
                } else {
                    (0.0, 0.0)
                };
            if is_nas {
                p_norm *= 2.0;
                p_pen = 0.0;
            }
            let mut norm4 = if p_norm > 0.0 {
                (p_norm as f64).powi(4)
            } else {
                0.0
            };
            let mut pen4 = if p_pen > 0.0 {
                (p_pen as f64).powi(4)
            } else {
                0.0
            };
            let mut tach = 0u32;
            if let Some(sb_id) = p.starbase {
                if let Some(d) = emp.designs.iter().find(|d| d.id == sb_id) {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    let sb_norm = if is_nas {
                        st.scanner_range * 2.0
                    } else {
                        st.scanner_range
                    };
                    if sb_norm > 0.0 {
                        norm4 += (sb_norm as f64).powi(4);
                    }
                    if st.pen_scanner_range > 0.0 {
                        pen4 += (st.pen_scanner_range as f64).powi(4);
                    }
                    tach += st.tachyon_detectors;
                }
            }
            let (ar_norm, ar_pen) = ar_intrinsic_scanner_ranges(p, emp);
            if ar_norm > 0.0 {
                norm4 += (ar_norm as f64).powi(4);
            }
            if ar_pen > 0.0 {
                pen4 += (ar_pen as f64).powi(4);
            }
            scanners.push(ScannerSource {
                x: p.x,
                y: p.y,
                normal_range: norm4.powf(0.25) as f32,
                pen_range: pen4.powf(0.25) as f32,
                tachyon_count: tach,
                can_orbit_scan: true,
                minefield_id: None,
            });
        }
    }
    for f in universe.fleets.values() {
        if f.owner == empire_id && f.total_ships() > 0 {
            // Classic Stars!: a fleet scans as well as its best scanning design and its best detector
            // design. More ships of a kind add nothing.
            let mut nr = 0.0f32;
            let mut pr = 0.0f32;
            let mut tach = 0u32;
            let mut can_orbit = false;
            for (&did, &cnt) in &f.ships {
                if cnt == 0 {
                    continue;
                }
                if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    if st.has_any_scanner {
                        can_orbit = true;
                    }
                    let f_norm = if is_nas {
                        st.scanner_range * 2.0
                    } else {
                        st.scanner_range
                    };
                    nr = nr.max(f_norm);
                    pr = pr.max(st.pen_scanner_range);
                    tach = tach.max(st.tachyon_detectors);
                }
            }
            if can_orbit || nr > 0.0 || pr > 0.0 || tach > 0 {
                scanners.push(ScannerSource {
                    x: f.x,
                    y: f.y,
                    normal_range: nr,
                    pen_range: pr,
                    tachyon_count: tach,
                    can_orbit_scan: can_orbit,
                    minefield_id: None,
                });
            }
        }
    }
    if emp.race.prt == Prt::Sd {
        for mf in universe.minefields.values() {
            if mf.owner == empire_id && mf.mines > 0 {
                scanners.push(ScannerSource {
                    x: mf.x,
                    y: mf.y,
                    normal_range: mf.radius(),
                    pen_range: 0.0,
                    tachyon_count: 0,
                    can_orbit_scan: false,
                    minefield_id: Some(mf.id),
                });
            }
        }
    }
    if emp.race.prt == Prt::Pp {
        for pkt in universe.packets.values() {
            if pkt.owner == empire_id && pkt.minerals.total() > 0 {
                let r = pp_packet_scan_range(pkt.warp);
                scanners.push(ScannerSource {
                    x: pkt.x,
                    y: pkt.y,
                    normal_range: r,
                    pen_range: r,
                    tachyon_count: 0,
                    can_orbit_scan: false,
                    minefield_id: None,
                });
            }
        }
    }
    scanners
}

struct ScannerIndex {
    grid: SpatialGrid<ScannerSource>,
    minefield_scanners: Vec<ScannerSource>,
    max_reach: f32,
    max_pen: f32,
    planet_coords: HashSet<(i32, i32)>,
    own_fleet_grid: SpatialGrid<()>,
    /// Year whose minefield detection rolls apply: the year the empire next gives orders in.
    contact_year: u32,
}

impl ScannerIndex {
    fn new(
        universe: &UniverseState,
        empire_id: EmpireId,
        scanners: &[ScannerSource],
        contact_year: u32,
    ) -> Self {
        let mut grid = SpatialGrid::with_capacity(120.0, scanners.len());
        let mut minefield_scanners = Vec::new();
        let mut max_reach = 1.5f32;
        let mut max_pen = 1.5f32;
        for &src in scanners {
            if src.minefield_id.is_some() {
                minefield_scanners.push(src);
            } else {
                max_reach = max_reach.max(src.normal_range).max(src.pen_range);
                max_pen = max_pen.max(src.pen_range);
                grid.insert(src.x, src.y, src);
            }
        }
        let planet_coords = universe
            .planets
            .iter()
            .map(|p| coord_key(p.x, p.y))
            .collect();
        let mut own_fleet_grid = SpatialGrid::with_capacity(100.0, universe.fleets.len() / 2 + 8);
        for f in universe.fleets.values() {
            if same_team(universe, empire_id, f.owner) && f.total_ships() > 0 {
                own_fleet_grid.insert(f.x, f.y, ());
            }
        }
        Self {
            grid,
            minefield_scanners,
            max_reach,
            max_pen,
            planet_coords,
            own_fleet_grid,
            contact_year,
        }
    }
}

fn is_fleet_visible_with(
    universe: &UniverseState,
    empire_id: EmpireId,
    idx: &ScannerIndex,
    f: &Fleet,
) -> bool {
    if f.total_ships() == 0 {
        return false;
    }
    if same_team(universe, empire_id, f.owner) {
        return true;
    }
    if universe
        .turn_mine_contacts
        .iter()
        .any(|(&mid, set)| same_team(universe, empire_id, mid) && set.contains(&f.id))
    {
        return true;
    }
    let cloak_pct = universe
        .empires
        .get(&f.owner)
        .map(|e| fleet_cloak_pct(f, e))
        .unwrap_or(0.0);
    let f_key = coord_key(f.x, f.y);
    let in_orbit = idx.planet_coords.contains(&f_key);

    if idx.grid.any_within(f.x, f.y, idx.max_reach, |_, _, src| {
        if src.can_orbit_scan && coord_key(src.x, src.y) == f_key {
            return true;
        }
        let eff_cloak = cloak_pct_after_tachyons(cloak_pct, src.tachyon_count);
        let factor = (1.0 - eff_cloak / 100.0).max(0.0);
        let dist2 = (f.x - src.x).powi(2) + (f.y - src.y).powi(2);
        let eff_pen = src.pen_range * factor;
        if eff_pen > 0.0 && dist2 <= eff_pen * eff_pen {
            return true;
        }
        if !in_orbit {
            let eff_norm = src.normal_range * factor;
            if eff_norm > 0.0 && dist2 <= eff_norm * eff_norm {
                return true;
            }
        }
        false
    }) {
        return true;
    }

    // Classic Stars!: a Space Demolition minefield notices a fleet anywhere inside it with a chance of
    // 100% minus the fleet's cloak, once a year.
    !in_orbit
        && idx.minefield_scanners.iter().any(|src| {
            let Some(mid) = src.minefield_id else {
                return false;
            };
            (f.x - src.x).powi(2) + (f.y - src.y).powi(2) <= src.normal_range * src.normal_range
                && minefield_contact_roll(universe.seed, idx.contact_year, mid, f.id) >= cloak_pct
        })
}

/// A roll in `0.0..100.0`, fixed for a minefield, fleet and year, so every look within the year agrees.
fn minefield_contact_roll(seed: u64, year: u32, mid: MinefieldId, fid: FleetId) -> f32 {
    let mut rng = ChaCha8Rng::seed_from_u64(
        seed ^ 0x5D3E_F1E1_D5CA_4000 ^ ((year as u64) << 48) ^ ((mid as u64) << 24) ^ fid as u64,
    );
    rng.gen_range(0.0..100.0)
}

pub fn visible_fleet_ids_for_empire(
    universe: &UniverseState,
    empire_id: EmpireId,
) -> BTreeSet<FleetId> {
    visible_fleet_ids_in_year(universe, empire_id, universe.year)
}

/// The fleets `empire_id` sees with the minefield detection rolls of `contact_year`.
pub(crate) fn visible_fleet_ids_in_year(
    universe: &UniverseState,
    empire_id: EmpireId,
    contact_year: u32,
) -> BTreeSet<FleetId> {
    let scanners = empire_scanners(universe, empire_id);
    let idx = ScannerIndex::new(universe, empire_id, &scanners, contact_year);
    universe
        .fleets
        .values()
        .filter(|f| is_fleet_visible_with(universe, empire_id, &idx, f))
        .map(|f| f.id)
        .collect()
}

pub fn fleet_visible_to_empire(
    universe: &UniverseState,
    empire_id: EmpireId,
    fleet_id: FleetId,
) -> bool {
    let Some(f) = universe.fleets.get(&fleet_id) else {
        return false;
    };
    let scanners = empire_scanners(universe, empire_id);
    let idx = ScannerIndex::new(universe, empire_id, &scanners, universe.year);
    is_fleet_visible_with(universe, empire_id, &idx, f)
}

pub fn refresh_all_intel(universe: &mut UniverseState) {
    refresh_all_intel_in_year(universe, universe.year);
}

/// `refresh_all_intel` with the minefield detection rolls of `contact_year`.
pub(crate) fn refresh_all_intel_in_year(universe: &mut UniverseState, contact_year: u32) {
    let empire_ids: Vec<EmpireId> = universe.empires.keys().copied().collect();
    for emp_id in empire_ids {
        refresh_intel_in_year(universe, emp_id, contact_year);
    }
}

fn it_own_gates_for(universe: &UniverseState, empire_id: EmpireId) -> Vec<(f32, f32, u32)> {
    let mut gates = Vec::new();
    for (&mid, memp) in &universe.empires {
        if !same_team(universe, empire_id, mid) || memp.race.prt != Prt::It {
            continue;
        }
        for p in &universe.planets {
            if p.owner == Some(mid) {
                if let Some(sb_id) = p.starbase {
                    if let Some(d) = memp.designs.iter().find(|d| d.id == sb_id) {
                        let st = compute_design_stats_for_race(d, &memp.tech, &memp.race);
                        if st.stargate_range > 0 {
                            gates.push((p.x, p.y, st.stargate_range));
                        }
                    }
                }
            }
        }
    }
    gates
}

pub fn starbase_cloak_pct(universe: &UniverseState, p: &crate::state::Planet) -> f32 {
    let (Some(owner), Some(sb_id)) = (p.owner, p.starbase) else {
        return 0.0;
    };
    let Some(emp) = universe.empires.get(&owner) else {
        return 0.0;
    };
    let Some(d) = emp.designs.iter().find(|d| d.id == sb_id) else {
        return 0.0;
    };
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    cloak_pct_from_points(st.cloak_pts as f32)
}

fn is_planet_gate_scanned(
    universe: &UniverseState,
    it_own_gates: &[(f32, f32, u32)],
    p: &crate::state::Planet,
    empire_id: EmpireId,
) -> bool {
    if it_own_gates.is_empty() || p.owner.is_some_and(|o| same_team(universe, empire_id, o)) {
        return false;
    }
    let sb_cloak_pct = starbase_cloak_pct(universe, p);
    let vis_factor = (1.0 - sb_cloak_pct / 100.0).max(0.0);
    p.owner
        .and_then(|ow| universe.empires.get(&ow))
        .and_then(|enemy| {
            let sb_id = p.starbase?;
            let d = enemy.designs.iter().find(|d| d.id == sb_id)?;
            let st = compute_design_stats_for_race(d, &enemy.tech, &enemy.race);
            (st.stargate_range > 0).then_some(st.stargate_range)
        })
        .is_some_and(|enemy_range| {
            it_own_gates.iter().any(|&(gx, gy, own_range)| {
                let max_r = own_range.min(enemy_range) as f32;
                if max_r >= 100_000.0 {
                    true
                } else {
                    let eff_r = max_r * vis_factor;
                    eff_r > 0.0 && (p.x - gx).powi(2) + (p.y - gy).powi(2) <= eff_r * eff_r
                }
            })
        })
}

pub fn refresh_intel_for_empire(universe: &mut UniverseState, empire_id: EmpireId) {
    refresh_intel_in_year(universe, empire_id, universe.year);
}

fn refresh_intel_in_year(universe: &mut UniverseState, empire_id: EmpireId, contact_year: u32) {
    let Some(emp_snapshot) = universe.empires.get(&empire_id).cloned() else {
        return;
    };

    let scanners = empire_scanners(universe, empire_id);
    let idx = ScannerIndex::new(universe, empire_id, &scanners, contact_year);
    let year = universe.year;
    let mut new_intel = emp_snapshot.planet_intel.clone();
    let mut new_seen_designs = emp_snapshot.seen_designs.clone();
    let it_own_gates = it_own_gates_for(universe, empire_id);
    let own_orbit_coords: HashSet<(i32, i32)> = universe
        .fleets
        .values()
        .filter(|f| same_team(universe, empire_id, f.owner) && f.total_ships() > 0)
        .map(|f| coord_key(f.x, f.y))
        .collect();

    for p in &universe.planets {
        let is_team_planet = p.owner.is_some_and(|o| same_team(universe, empire_id, o));
        let p_key = coord_key(p.x, p.y);
        let orbit_scan = !is_team_planet
            && idx.grid.any_within(p.x, p.y, 1.5, |_, _, s| {
                s.can_orbit_scan && coord_key(s.x, s.y) == p_key
            });
        let pen_scan_planet = !is_team_planet
            && !orbit_scan
            && idx.grid.any_within(p.x, p.y, idx.max_pen, |_, _, s| {
                s.pen_range > 0.0
                    && (p.x - s.x).powi(2) + (p.y - s.y).powi(2) <= s.pen_range * s.pen_range
            });
        let it_gate_scan = !is_team_planet
            && !orbit_scan
            && is_planet_gate_scanned(universe, &it_own_gates, p, empire_id);
        if is_team_planet || orbit_scan || pen_scan_planet || it_gate_scan {
            let sb_revealed = if p.starbase.is_none() {
                false
            } else if is_team_planet || orbit_scan || it_gate_scan {
                true
            } else {
                let sb_cloak = starbase_cloak_pct(universe, p);
                if sb_cloak <= 0.0 {
                    pen_scan_planet
                } else {
                    idx.grid.any_within(p.x, p.y, idx.max_pen, |_, _, s| {
                        if s.pen_range <= 0.0 {
                            return false;
                        }
                        let eff_cloak = cloak_pct_after_tachyons(sb_cloak, s.tachyon_count);
                        let factor = (1.0 - eff_cloak / 100.0).max(0.0);
                        let eff_pen = s.pen_range * factor;
                        eff_pen > 0.0
                            && (p.x - s.x).powi(2) + (p.y - s.y).powi(2) <= eff_pen * eff_pen
                    })
                }
            };
            new_intel.insert(
                p.id,
                PlanetIntel {
                    planet_id: p.id,
                    last_seen_year: year,
                    owner: p.owner,
                    env: Some(p.env),
                    original_env: Some(p.original_env),
                    concentrations: Some(p.concentrations),
                    surface: Some(p.surface),
                    estimated_pop: if p.owner.is_some() && (is_team_planet || !p.is_orbital_colony)
                    {
                        Some(p.population)
                    } else {
                        None
                    },
                    has_starbase: sb_revealed,
                    is_orbital_colony: p.is_orbital_colony,
                    defenses: Some(p.defenses),
                },
            );
        } else if p.owner.is_none() && own_orbit_coords.contains(&p_key) {
            let prev = emp_snapshot.planet_intel.get(&p.id);
            new_intel.insert(
                p.id,
                PlanetIntel {
                    planet_id: p.id,
                    last_seen_year: year,
                    owner: None,
                    env: prev.and_then(|i| i.env),
                    original_env: prev.and_then(|i| i.original_env),
                    concentrations: prev.and_then(|i| i.concentrations),
                    surface: Some(p.surface),
                    estimated_pop: None,
                    has_starbase: false,
                    is_orbital_colony: false,
                    defenses: Some(0),
                },
            );
        }
    }

    // WM: automatically inspect ship designs on normal scans of enemy fleets.
    if emp_snapshot.race.prt == Prt::Wm {
        for f in universe.fleets.values() {
            if !same_team(universe, empire_id, f.owner)
                && is_fleet_visible_with(universe, empire_id, &idx, f)
            {
                if let Some(enemy) = universe.empires.get(&f.owner) {
                    for (&did, &cnt) in &f.ships {
                        if cnt > 0 {
                            if let Some(d) = enemy.designs.iter().find(|x| x.id == did) {
                                new_seen_designs.insert(format!("{}:{}", f.owner, did), d.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    // Enemy component blueprints are also revealed through actual battle replays (Stars! intel rules).
    for replay in &universe.replays {
        if replay
            .participants
            .iter()
            .any(|&p| same_team(universe, empire_id, p))
        {
            for st in &replay.initial_stacks {
                if !same_team(universe, empire_id, st.empire_id) {
                    new_seen_designs.insert(
                        format!("{}:{}", st.empire_id, st.design.id),
                        st.design.clone(),
                    );
                }
            }
        }
    }

    if let Some(emp) = universe.empires.get_mut(&empire_id) {
        emp.planet_intel = new_intel;
        emp.seen_designs = new_seen_designs;
    }
}

fn is_minefield_visible(
    universe: &UniverseState,
    empire_id: EmpireId,
    idx: &ScannerIndex,
    mf: &Minefield,
) -> bool {
    if mf.mines == 0 {
        return false;
    }
    if same_team(universe, empire_id, mf.owner) {
        return true;
    }
    let scan_hit = idx.grid.any_within(mf.x, mf.y, idx.max_reach, |_, _, src| {
        if src.minefield_id.is_some() {
            return false;
        }
        let dist2 = (mf.x - src.x).powi(2) + (mf.y - src.y).powi(2);
        if src.pen_range > 0.0 && dist2 <= src.pen_range * src.pen_range {
            return true;
        }
        // Normal scanners see enemy minefields only at 18% of normal range (82% minefield cloak).
        let eff_norm = src.normal_range * 0.18;
        eff_norm > 0.0 && dist2 <= eff_norm * eff_norm
    });
    if scan_hit {
        return true;
    }
    idx.own_fleet_grid
        .any_within(mf.x, mf.y, mf.radius() + 0.5, |fx, fy, &()| {
            (fx - mf.x).powi(2) + (fy - mf.y).powi(2) <= mf.mines as f32
        })
}

pub fn build_player_view(universe: &UniverseState, empire_id: EmpireId) -> Option<PlayerView> {
    let empire = universe.empires.get(&empire_id)?.clone();

    let scanners = empire_scanners(universe, empire_id);
    let idx = ScannerIndex::new(universe, empire_id, &scanners, universe.year);
    let it_own_gates = it_own_gates_for(universe, empire_id);
    let team_planet_ids: HashSet<PlanetId> = universe
        .planets
        .iter()
        .filter(|p| p.owner.is_some_and(|o| same_team(universe, empire_id, o)))
        .map(|p| p.id)
        .collect();
    // Planetary intel is only live-scanned in orbit or inside penetrating scanner range (never normal radar).
    let in_planet_scan_range = |x: f32, y: f32| -> bool {
        let key = coord_key(x, y);
        idx.grid.any_within(x, y, idx.max_pen, |_, _, s| {
            (s.can_orbit_scan && coord_key(s.x, s.y) == key)
                || (s.pen_range > 0.0
                    && (x - s.x).powi(2) + (y - s.y).powi(2) <= s.pen_range * s.pen_range)
        })
    };

    let owned_planets = universe
        .planets
        .iter()
        .filter(|p| p.owner == Some(empire_id))
        .cloned()
        .collect();

    let planet_reports = universe
        .planets
        .iter()
        .map(|p| {
            let intel = empire.planet_intel.get(&p.id).cloned();
            let env_opt = if p.owner == Some(empire_id) {
                Some(p.env)
            } else {
                intel.as_ref().and_then(|i| i.env)
            };
            let orig_opt = if p.owner == Some(empire_id) {
                Some(p.original_env)
            } else {
                intel.as_ref().and_then(|i| i.original_env).or(env_opt)
            };
            let (hab_now, terraformed_env, hab_after_terraform) =
                if let (Some(cur_e), Some(orig_e)) = (env_opt, orig_opt) {
                    let hn = planet_habitability(cur_e, &empire.race);
                    let te = best_terraformed_env(cur_e, orig_e, &empire.tech, &empire.race);
                    let ha = planet_habitability(te, &empire.race);
                    (Some(hn), Some(te), Some(ha))
                } else {
                    (None, None, None)
                };
            PlanetReportView {
                id: p.id,
                name: p.name.clone(),
                x: p.x,
                y: p.y,
                intel,
                in_scanner_range: p.owner.is_some_and(|o| same_team(universe, empire_id, o))
                    || in_planet_scan_range(p.x, p.y)
                    || is_planet_gate_scanned(universe, &it_own_gates, p, empire_id),
                hab_now,
                hab_after_terraform,
                terraformed_env,
                max_pop: if p.owner == Some(empire_id) {
                    Some(planet_max_pop(p, &empire))
                } else {
                    None
                },
            }
        })
        .collect();

    let owned_fleets = universe
        .fleets
        .values()
        .filter(|f| f.owner == empire_id)
        .cloned()
        .collect();

    let mut scanned_fleets = Vec::new();
    for f in universe.fleets.values() {
        if f.owner != empire_id && is_fleet_visible_with(universe, empire_id, &idx, f) {
            let Some(other_emp) = universe.empires.get(&f.owner) else {
                continue;
            };
            let mut ships_by_design: Vec<(ShipDesign, u32)> = Vec::new();
            let mut est_mass = 0u32;
            let is_ally_fleet = same_team(universe, empire_id, f.owner);
            for (&did, &cnt) in &f.ships {
                if cnt == 0 {
                    continue;
                }
                if let Some(d) = other_emp.designs.iter().find(|d| d.id == did) {
                    est_mass += compute_design_stats_for_race(d, &other_emp.tech, &other_emp.race)
                        .mass
                        * cnt;
                    let design_key = format!("{}:{}", f.owner, did);
                    if is_ally_fleet || empire.seen_designs.contains_key(&design_key) {
                        ships_by_design.push((d.clone(), cnt));
                    }
                }
            }
            let motion = universe
                .fleet_motion
                .get(&f.id)
                .copied()
                .unwrap_or_default();
            scanned_fleets.push(ScannedFleet {
                id: f.id,
                owner: f.owner,
                name: f.name.clone(),
                x: f.x,
                y: f.y,
                total_ships: f.total_ships(),
                ships_by_design,
                estimated_mass: est_mass,
                warp: motion.warp,
                heading_dx: motion.dx,
                heading_dy: motion.dy,
            });
        }
    }

    let visible_minefields = universe
        .minefields
        .values()
        .filter(|mf| is_minefield_visible(universe, empire_id, &idx, mf))
        .cloned()
        .collect();

    let pp_sees_all = universe
        .empires
        .iter()
        .any(|(&eid, e)| same_team(universe, empire_id, eid) && e.race.prt == Prt::Pp);
    let visible_packets = universe
        .packets
        .values()
        .filter(|pkt| {
            pkt.minerals.total() > 0
                && (pp_sees_all
                    || same_team(universe, empire_id, pkt.owner)
                    || team_planet_ids.contains(&pkt.dest_planet_id)
                    || idx
                        .grid
                        .any_within(pkt.x, pkt.y, idx.max_reach, |_, _, src| {
                            if src.minefield_id.is_some() {
                                return false;
                            }
                            let d2 = (pkt.x - src.x).powi(2) + (pkt.y - src.y).powi(2);
                            let nr = src.normal_range;
                            let pr = src.pen_range;
                            (nr > 0.0 && d2 <= nr * nr) || (pr > 0.0 && d2 <= pr * pr)
                        }))
        })
        .cloned()
        .collect();

    let colocated_coords: BTreeSet<(i32, i32)> = universe
        .planets
        .iter()
        .filter(|p| p.owner.is_some_and(|o| same_team(universe, empire_id, o)))
        .map(|p| coord_key(p.x, p.y))
        .chain(
            universe
                .fleets
                .values()
                .filter(|f| f.total_ships() > 0 && same_team(universe, empire_id, f.owner))
                .map(|f| coord_key(f.x, f.y)),
        )
        .collect();
    let visible_salvage = universe
        .salvage
        .values()
        .filter(|s| {
            s.minerals.total() > 0
                && (colocated_coords.contains(&coord_key(s.x, s.y))
                    || idx.grid.any_within(s.x, s.y, idx.max_reach, |_, _, src| {
                        if src.minefield_id.is_some() {
                            return false;
                        }
                        let d2 = (s.x - src.x).powi(2) + (s.y - src.y).powi(2);
                        (src.normal_range > 0.0 && d2 <= src.normal_range * src.normal_range)
                            || (src.pen_range > 0.0 && d2 <= src.pen_range * src.pen_range)
                    }))
        })
        .cloned()
        .collect();

    let team_known_wh: BTreeSet<crate::state::WormholeId> = universe
        .empires
        .iter()
        .filter(|(&eid, _)| same_team(universe, empire_id, eid))
        .flat_map(|(_, emp)| emp.known_wormhole_links.iter().copied())
        .collect();
    let point_in_scan = |x: f32, y: f32| -> bool {
        colocated_coords.contains(&coord_key(x, y))
            || idx.grid.any_within(x, y, idx.max_reach, |_, _, src| {
                if src.minefield_id.is_some() {
                    return false;
                }
                let d2 = (x - src.x).powi(2) + (y - src.y).powi(2);
                (src.normal_range > 0.0 && d2 <= src.normal_range * src.normal_range)
                    || (src.pen_range > 0.0 && d2 <= src.pen_range * src.pen_range)
            })
    };
    let mut visible_wormholes = Vec::new();
    for wh in universe.wormholes.values() {
        let linked = team_known_wh.contains(&wh.id);
        if point_in_scan(wh.ax, wh.ay) || linked {
            visible_wormholes.push(WormholeEndpointView {
                wormhole_id: wh.id,
                side: WormholeSide::A,
                x: wh.ax,
                y: wh.ay,
                stability: wh.stability,
                dest_x: if linked { Some(wh.bx) } else { None },
                dest_y: if linked { Some(wh.by) } else { None },
            });
        }
        if point_in_scan(wh.bx, wh.by) || linked {
            visible_wormholes.push(WormholeEndpointView {
                wormhole_id: wh.id,
                side: WormholeSide::B,
                x: wh.bx,
                y: wh.by,
                stability: wh.stability,
                dest_x: if linked { Some(wh.ax) } else { None },
                dest_y: if linked { Some(wh.ay) } else { None },
            });
        }
    }
    let mystery_traders = universe
        .mystery_traders
        .values()
        .map(|tr| crate::state::MysteryTraderView {
            id: tr.id,
            x: tr.x,
            y: tr.y,
            dest_x: tr.dest_x,
            dest_y: tr.dest_y,
            warp: tr.warp,
            min_minerals: tr.min_minerals,
            you_traded: tr.visited_empires.contains(&empire_id),
        })
        .collect();

    let mut replay_index_map: BTreeMap<usize, usize> = BTreeMap::new();
    let mut recent_replays = Vec::new();
    for (global_idx, r) in universe.replays.iter().enumerate() {
        if r.participants
            .iter()
            .any(|&p| same_team(universe, empire_id, p))
        {
            replay_index_map.insert(global_idx, recent_replays.len());
            recent_replays.push(r.clone());
        }
    }

    let mut ally_stargates: BTreeMap<PlanetId, (u32, u32)> = BTreeMap::new();
    for p in &universe.planets {
        if let (Some(owner), Some(sb_id)) = (p.owner, p.starbase) {
            if owner != empire_id && same_team(universe, empire_id, owner) {
                if let Some(ally_emp) = universe.empires.get(&owner) {
                    if let Some(d) = ally_emp.designs.iter().find(|d| d.id == sb_id) {
                        let st = compute_design_stats_for_race(d, &ally_emp.tech, &ally_emp.race);
                        if st.stargate_mass > 0 && st.stargate_range > 0 {
                            ally_stargates.insert(p.id, (st.stargate_mass, st.stargate_range));
                        }
                    }
                }
            }
        }
    }

    let turn_log = universe
        .turn_logs
        .get(&empire_id)
        .map(|evs| {
            evs.iter()
                .map(|ev| {
                    crate::turn_log::render_turn_event(
                        universe,
                        empire_id,
                        universe.year,
                        ev,
                        Some(&replay_index_map),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let log_history = universe
        .log_history
        .get(&empire_id)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let rmap = if entry.year == universe.year {
                        Some(&replay_index_map)
                    } else {
                        None
                    };
                    crate::turn_log::render_turn_event(
                        universe,
                        empire_id,
                        entry.year,
                        &entry.event,
                        rmap,
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    Some(PlayerView {
        year: universe.year,
        width: universe.width,
        height: universe.height,
        empire,
        teams: universe.teams.clone(),
        ally_stargates,
        owned_planets,
        planet_reports,
        owned_fleets,
        scanned_fleets,
        visible_minefields,
        visible_packets,
        visible_salvage,
        enable_wormholes: universe.enable_wormholes,
        visible_wormholes,
        enable_mystery_trader: universe.enable_mystery_trader,
        mystery_traders,
        recent_replays,
        turn_log,
        log_history,
    })
}

pub fn build_omniscient_view(
    universe: &UniverseState,
    focus_empire_id: EmpireId,
) -> Option<PlayerView> {
    let (resolved_focus_id, empire) = universe
        .empires
        .get(&focus_empire_id)
        .map(|e| (focus_empire_id, e.clone()))
        .or_else(|| {
            universe
                .empires
                .iter()
                .next()
                .map(|(&id, e)| (id, e.clone()))
        })?;

    let planet_reports = universe
        .planets
        .iter()
        .map(|p| {
            let owner_emp = p.owner.and_then(|o| universe.empires.get(&o));
            let hab_emp = owner_emp.unwrap_or(&empire);
            let hab_now = planet_habitability(p.env, &hab_emp.race);
            let terraformed_env =
                best_terraformed_env(p.env, p.original_env, &hab_emp.tech, &hab_emp.race);
            let hab_after_terraform = planet_habitability(terraformed_env, &hab_emp.race);
            let max_pop = owner_emp.map(|oe| planet_max_pop(p, oe));
            let intel = PlanetIntel {
                planet_id: p.id,
                last_seen_year: universe.year,
                owner: p.owner,
                env: Some(p.env),
                original_env: Some(p.original_env),
                concentrations: Some(p.concentrations),
                surface: Some(p.surface),
                estimated_pop: Some(p.population),
                has_starbase: p.starbase.is_some(),
                is_orbital_colony: p.is_orbital_colony,
                defenses: Some(p.defenses),
            };
            PlanetReportView {
                id: p.id,
                name: p.name.clone(),
                x: p.x,
                y: p.y,
                intel: Some(intel),
                in_scanner_range: true,
                hab_now: Some(hab_now),
                hab_after_terraform: Some(hab_after_terraform),
                terraformed_env: Some(terraformed_env),
                max_pop,
            }
        })
        .collect();

    let mut scanned_fleets = Vec::new();
    for f in universe.fleets.values() {
        if f.total_ships() == 0 {
            continue;
        }
        let Some(owner_emp) = universe.empires.get(&f.owner) else {
            continue;
        };
        let mut ships_by_design: Vec<(ShipDesign, u32)> = Vec::new();
        let mut est_mass = 0u32;
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(d) = owner_emp.designs.iter().find(|d| d.id == did) {
                est_mass +=
                    compute_design_stats_for_race(d, &owner_emp.tech, &owner_emp.race).mass * cnt;
                ships_by_design.push((d.clone(), cnt));
            }
        }
        let motion = universe
            .fleet_motion
            .get(&f.id)
            .copied()
            .unwrap_or_default();
        scanned_fleets.push(ScannedFleet {
            id: f.id,
            owner: f.owner,
            name: f.name.clone(),
            x: f.x,
            y: f.y,
            total_ships: f.total_ships(),
            ships_by_design,
            estimated_mass: est_mass,
            warp: motion.warp,
            heading_dx: motion.dx,
            heading_dy: motion.dy,
        });
    }

    let visible_minefields = universe.minefields.values().cloned().collect();
    let visible_packets = universe
        .packets
        .values()
        .filter(|pkt| pkt.minerals.total() > 0)
        .cloned()
        .collect();
    let visible_salvage = universe
        .salvage
        .values()
        .filter(|s| s.minerals.total() > 0)
        .cloned()
        .collect();
    let mut visible_wormholes = Vec::new();
    for wh in universe.wormholes.values() {
        visible_wormholes.push(WormholeEndpointView {
            wormhole_id: wh.id,
            side: WormholeSide::A,
            x: wh.ax,
            y: wh.ay,
            stability: wh.stability,
            dest_x: Some(wh.bx),
            dest_y: Some(wh.by),
        });
        visible_wormholes.push(WormholeEndpointView {
            wormhole_id: wh.id,
            side: WormholeSide::B,
            x: wh.bx,
            y: wh.by,
            stability: wh.stability,
            dest_x: Some(wh.ax),
            dest_y: Some(wh.ay),
        });
    }
    let mystery_traders = universe
        .mystery_traders
        .values()
        .map(|tr| crate::state::MysteryTraderView {
            id: tr.id,
            x: tr.x,
            y: tr.y,
            dest_x: tr.dest_x,
            dest_y: tr.dest_y,
            warp: tr.warp,
            min_minerals: tr.min_minerals,
            you_traded: tr.visited_empires.contains(&resolved_focus_id),
        })
        .collect();
    let recent_replays = universe.replays.clone();
    let identity_replay_map: BTreeMap<usize, usize> =
        (0..universe.replays.len()).map(|i| (i, i)).collect();

    let turn_log = universe
        .turn_logs
        .get(&resolved_focus_id)
        .map(|evs| {
            evs.iter()
                .map(|ev| {
                    crate::turn_log::render_turn_event(
                        universe,
                        resolved_focus_id,
                        universe.year,
                        ev,
                        Some(&identity_replay_map),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let log_history = universe
        .log_history
        .get(&resolved_focus_id)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let rmap = if entry.year == universe.year {
                        Some(&identity_replay_map)
                    } else {
                        None
                    };
                    crate::turn_log::render_turn_event(
                        universe,
                        resolved_focus_id,
                        entry.year,
                        &entry.event,
                        rmap,
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    Some(PlayerView {
        year: universe.year,
        width: universe.width,
        height: universe.height,
        empire,
        teams: universe.teams.clone(),
        ally_stargates: BTreeMap::new(),
        owned_planets: Vec::new(),
        planet_reports,
        owned_fleets: Vec::new(),
        scanned_fleets,
        visible_minefields,
        visible_packets,
        visible_salvage,
        enable_wormholes: universe.enable_wormholes,
        visible_wormholes,
        enable_mystery_trader: universe.enable_mystery_trader,
        mystery_traders,
        recent_replays,
        turn_log,
        log_history,
    })
}

pub fn lookup_design(designs: &[ShipDesign], id: DesignId) -> Option<&ShipDesign> {
    designs.iter().find(|d| d.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::galaxy::generate_galaxy;

    #[test]
    fn player_view_never_leaks_unscanned_enemy_planets_or_fleets() {
        let mut g = generate_galaxy(7, 24, 2);
        // Move empire 2 fleets far out of empire 1 scanner range
        for f in g.fleets.values_mut() {
            if f.owner == 2 {
                f.x = 399.0;
                f.y = 399.0;
            }
            if f.owner == 1 {
                f.x = 1.0;
                f.y = 1.0;
            }
        }
        // Put empire 1 homeworld at (1, 1) and empire 2 at (399, 399)
        for p in &mut g.planets {
            if p.owner == Some(1) {
                p.x = 1.0;
                p.y = 1.0;
            } else if p.owner == Some(2) {
                p.x = 399.0;
                p.y = 399.0;
                p.queue.push(crate::state::BuildQueueItem::new(
                    crate::state::QueueItemKind::Mine,
                    5,
                ));
            }
        }
        for emp in g.empires.values_mut() {
            emp.planet_intel.clear();
        }
        refresh_all_intel(&mut g);

        let view1 = build_player_view(&g, 1).expect("view1");
        assert!(view1.scanned_fleets.is_empty());
        assert_eq!(view1.owned_planets.len(), 1);
        let p2_report = view1
            .planet_reports
            .iter()
            .find(|pr| (pr.x - 399.0).abs() < 0.1)
            .expect("p2 report");
        assert!(!p2_report.in_scanner_range);
        assert!(p2_report.intel.is_none());
    }

    #[test]
    fn universe_and_player_view_roundtrip_json_with_seen_designs() {
        let mut g = generate_galaxy(7, 24, 2);
        let emp2_design = g.empires[&2].designs[0].clone();
        g.empires
            .get_mut(&1)
            .unwrap()
            .seen_designs
            .insert(format!("2:{}", emp2_design.id), emp2_design);
        let view1 = build_player_view(&g, 1).unwrap();

        let u_json = serde_json::to_string(&g).expect("serialize UniverseState");
        let u_back: UniverseState =
            serde_json::from_str(&u_json).expect("deserialize UniverseState");
        assert_eq!(u_back.seed, g.seed);
        assert_eq!(u_back.empires[&1].seen_designs.len(), 1);

        let v_json = serde_json::to_string(&view1).expect("serialize PlayerView");
        let v_back: PlayerView = serde_json::from_str(&v_json).expect("deserialize PlayerView");
        assert_eq!(v_back.empire.seen_designs.len(), 1);
    }

    #[test]
    fn distant_scan_hides_unvisited_hab_and_enemy_designs_until_battle() {
        let mut g = generate_galaxy(13, 24, 2);
        g.empires.get_mut(&1).unwrap().tech = crate::state::TechLevels::new(1, 1, 1, 1, 1, 0);
        // Place planet #5 within 40 ly of emp 1 homeworld (inside 65 ly base scanner) and emp 2 scout 40 ly away
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        if let Some(unowned) = g.planets.iter_mut().find(|p| p.owner.is_none()) {
            unowned.x = hx + 40.0;
            unowned.y = hy;
            let env = crate::rules::env_for_approx_hab(77, &crate::state::RaceConfig::default());
            unowned.env = env;
            unowned.original_env = env;
        }
        let e2_scout = g
            .fleets
            .values_mut()
            .find(|f| f.owner == 2 && f.cargo_colonists == 0)
            .unwrap();
        e2_scout.x = hx - 40.0;
        e2_scout.y = hy;

        for emp in g.empires.values_mut() {
            emp.planet_intel.clear();
            emp.seen_designs.clear();
        }
        refresh_all_intel(&mut g);

        let view1 = build_player_view(&g, 1).unwrap();
        let scanned_unowned = view1
            .planet_reports
            .iter()
            .find(|pr| (pr.x - (hx + 40.0)).abs() < 0.1)
            .unwrap();
        // Tech L1 homeworld has 90 ly normal radar and 0 ly penetrating range: planet is NOT live-scanned.
        assert!(!scanned_unowned.in_scanner_range);
        assert!(scanned_unowned.intel.as_ref().and_then(|i| i.env).is_none());
        assert!(scanned_unowned.hab_now.is_none());

        assert_eq!(view1.scanned_fleets.len(), 1);
        assert!(view1.scanned_fleets[0].estimated_mass > 0);
        // Design details stay hidden on space radar until seen in battle
        assert!(view1.scanned_fleets[0].ships_by_design.is_empty());
        assert!(view1.empire.seen_designs.is_empty());
    }

    #[test]
    fn normal_vs_pen_scanners_orbit_hiding_cloak_tachyon_and_minefield_visibility() {
        let mut g = generate_galaxy(21, 24, 2);
        // Set Emp 1 tech high so we can mount Ferret / Cloaks / Tachyon cleanly
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.tech = crate::state::TechLevels::new(10, 10, 10, 10, 16, 10);
            e1.race.prt = Prt::Is;
        }
        if let Some(e2) = g.empires.get_mut(&2) {
            e2.tech = crate::state::TechLevels::new(10, 10, 10, 10, 16, 10);
            e2.race.prt = Prt::Ca;
        }
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        // Pick an unowned planet 120 ly away from Emp 1 homeworld (inside Elec 16 normal range 420, inside pen 210!)
        // Wait: put it 260 ly away: inside 420 normal, OUTSIDE 210 pen!
        let p_far_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        g.planets[p_far_idx].x = hx + 260.0;
        g.planets[p_far_idx].y = hy;

        // Place Emp 2 cloaked scout (3x SuperStealth on Battleship? Use 1x SuperStealth on Scout = 140 pts -> 55% cloak)
        let mut e2_cloak = ShipDesign {
            id: 201,
            name: "Ghost".into(),
            hull: crate::state::HullId::Scout,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::QuickJump5,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: crate::state::ComponentId::SuperStealthCloak,
                    count: 1,
                },
            ],
        };
        e2_cloak = crate::rules::add_design_to_empire(&mut g, 2, e2_cloak).unwrap();
        // Also strip other Emp 2 fleets to isolate test
        g.fleets.retain(|_, f| f.owner == 1);
        g.minefields.insert(
            1,
            crate::state::Minefield {
                id: 1,
                owner: 2,
                x: hx + 200.0,
                y: hy,
                mine_type: crate::state::MineType::Standard,
                mines: 900, // rad 30
            },
        );
        // Spawn Emp 2 Ghost fleet IN ORBIT of p_far (hx + 260, hy): normal range 420 covers it, pen 210 does NOT!
        g.fleets.insert(
            900,
            crate::state::Fleet {
                id: 900,
                name: "Orbiting Ghost".into(),
                owner: 2,
                x: hx + 260.0,
                y: hy,
                ships: [(e2_cloak.id, 1)].into_iter().collect(),
                armor_damage: Default::default(),
                cargo_colonists: 0,
                cargo_minerals: crate::state::Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: Default::default(),
                waypoints: vec![],
            },
        );
        refresh_all_intel(&mut g);
        let v1 = build_player_view(&g, 1).unwrap();
        // Orbiting fleet MUST be hidden from non-penetrating normal scanner!
        assert!(v1.scanned_fleets.iter().all(|sf| sf.id != 900));
        // Enemy minefield at +200 IS within pen_range 210 -> visible!
        assert_eq!(v1.visible_minefields.len(), 1);

        // Move Ghost into open space at hx + 180 (within 500 * (1 - 0.55) = 225 ly effective normal!)
        if let Some(gf) = g.fleets.get_mut(&900) {
            gf.x = hx + 180.0;
        }
        let v1_open = build_player_view(&g, 1).unwrap();
        assert!(v1_open.scanned_fleets.iter().any(|sf| sf.id == 900));

        // Load 20 kT cargo onto Scout (dry mass 8 + 4 + 3 = 15, total denom 35) -> drops cloak pts!
        if let Some(gf) = g.fleets.get_mut(&900) {
            gf.x = hx + 250.0; // outside un-diluted 225 ly, but inside cargo-diluted range!
            gf.cargo_minerals.ironium = 20;
        }
        let v1_heavy = build_player_view(&g, 1).unwrap();
        assert!(v1_heavy.scanned_fleets.iter().any(|sf| sf.id == 900));

        // Reset Ghost to 0 cargo at hx + 232 (outside 225 ly without Tachyon), then add a TachyonDetector scout at (hx + 93, hy)
        // With 1 TachyonDetector (ElephantScanner 300 norm): 55% * 0.95 = 52.25% cloak -> 300 * (1 - 0.5225) = 143.25 ly > 139 ly -> DETECTED!
        if let Some(gf) = g.fleets.get_mut(&900) {
            gf.x = hx + 232.0;
            gf.cargo_minerals.ironium = 0;
        }
        assert!(!build_player_view(&g, 1)
            .unwrap()
            .scanned_fleets
            .iter()
            .any(|sf| sf.id == 900));
        let tach_d = crate::rules::add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Tachyon Pick".into(),
                hull: crate::state::HullId::Scout,
                slots: vec![
                    crate::state::SlotAssignment {
                        slot_index: 0,
                        component: crate::state::ComponentId::QuickJump5,
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 1,
                        component: crate::state::ComponentId::ElephantScanner, // 300 norm
                        count: 1,
                    },
                    crate::state::SlotAssignment {
                        slot_index: 2,
                        component: crate::state::ComponentId::TachyonDetector,
                        count: 1, // 55% * 0.95 = 52.25% -> 300 * 0.4775 = 143.25 ly
                    },
                ],
            },
        )
        .unwrap();
        g.fleets.insert(
            901,
            crate::state::Fleet {
                id: 901,
                name: "Tach Picket".into(),
                owner: 1,
                x: hx + 93.0, // dist to Ghost at +232 is 139: 135.0 (no tach) < 139 <= 143.25 (with tach)!
                y: hy,
                ships: [(tach_d.id, 1)].into_iter().collect(),
                armor_damage: Default::default(),
                cargo_colonists: 0,
                cargo_minerals: crate::state::Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: Default::default(),
                waypoints: vec![],
            },
        );
        assert!(build_player_view(&g, 1)
            .unwrap()
            .scanned_fleets
            .iter()
            .any(|sf| sf.id == 900));
    }

    /// One fleet of `count` scouts carrying `component`, for `owner`, at `(x, y)`.
    fn put_scouts(
        g: &mut UniverseState,
        id: FleetId,
        owner: EmpireId,
        (x, y): (f32, f32),
        count: u32,
        component: Option<crate::state::ComponentId>,
    ) {
        use crate::state::{ComponentId, HullId, SlotAssignment};
        let slot = |slot_index, component| SlotAssignment {
            slot_index,
            component,
            count: 1,
        };
        let mut slots = vec![
            slot(0, ComponentId::QuickJump5),
            slot(1, ComponentId::RhinoScanner),
        ];
        slots.extend(component.map(|c| slot(2, c)));
        let d = crate::rules::add_design_to_empire(
            g,
            owner,
            ShipDesign {
                id: 0,
                name: format!("S{id}"),
                hull: HullId::Scout,
                slots,
            },
        )
        .unwrap();
        g.fleets.insert(
            id,
            Fleet {
                id,
                name: "Scouts".into(),
                owner,
                x,
                y,
                ships: [(d.id, count)].into_iter().collect(),
                armor_damage: Default::default(),
                cargo_colonists: 0,
                cargo_minerals: crate::state::Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: Default::default(),
                waypoints: vec![],
            },
        );
    }

    #[test]
    fn many_scanning_ships_see_no_better_than_one() {
        let mut g = generate_galaxy(21, 24, 2);
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = crate::state::TechLevels::new(10, 10, 10, 10, 16, 10);
        e1.race.prt = Prt::Is;
        let tachyon = Some(crate::state::ComponentId::TachyonDetector);
        put_scouts(&mut g, 900, 1, (1.0, 1.0), 1, tachyon);
        put_scouts(&mut g, 901, 1, (2.0, 2.0), 16, tachyon);
        let at = |x: f32| {
            let s = empire_scanners(&g, 1);
            *s.iter().find(|s| s.x == x && s.y == x).unwrap()
        };
        let (one, many) = (at(1.0), at(2.0));
        assert!(one.normal_range > 0.0);
        assert_eq!(one.normal_range, many.normal_range);
        assert_eq!((one.tachyon_count, many.tachyon_count), (1, 1));
    }

    #[test]
    fn space_demolition_minefield_sees_cloaked_fleets_by_chance() {
        let mut g = generate_galaxy(21, 24, 2);
        g.empires.get_mut(&1).unwrap().race.prt = Prt::Sd;
        g.empires.get_mut(&2).unwrap().race.prt = Prt::Joat;
        // Nothing but the minefield can see, and every fleet sits near its edge.
        g.planets.retain(|p| p.owner != Some(1));
        g.fleets.clear();
        g.minefields.insert(
            1,
            Minefield {
                id: 1,
                owner: 1,
                x: -500.0,
                y: -500.0,
                mine_type: crate::state::MineType::Standard,
                mines: 10_000,
            },
        );
        for id in 1000..1400 {
            put_scouts(&mut g, id, 2, (-405.0, -500.0), 1, None);
            g.empires.get_mut(&2).unwrap().designs.truncate(1);
            let did = g.empires[&2].designs[0].id;
            g.fleets.get_mut(&id).unwrap().ships = [(did, 1)].into_iter().collect();
        }
        assert_eq!(visible_fleet_ids_for_empire(&g, 1).len(), 400);

        g.empires.get_mut(&2).unwrap().race.prt = Prt::Ss; // 75% cloak
        let seen = visible_fleet_ids_for_empire(&g, 1);
        assert!((70..130).contains(&seen.len()), "{} of 400", seen.len());
        assert_eq!(seen, visible_fleet_ids_for_empire(&g, 1));
        g.year += 1;
        assert_ne!(seen, visible_fleet_ids_for_empire(&g, 1));

        for f in g.fleets.values_mut() {
            f.x = -399.0; // Just outside.
        }
        assert!(visible_fleet_ids_for_empire(&g, 1).is_empty());
    }

    #[test]
    fn super_stealth_packets_are_not_cloaked() {
        let mut g = generate_galaxy(21, 24, 2);
        g.empires.get_mut(&1).unwrap().race.prt = Prt::Joat;
        g.empires.get_mut(&2).unwrap().race.prt = Prt::Ss;
        let home = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        let (hx, hy) = (home.x, home.y);
        let range = empire_scanners(&g, 1)
            .iter()
            .find(|s| s.x == hx && s.y == hy)
            .unwrap()
            .normal_range;
        let dest = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
        g.packets.insert(
            1,
            crate::state::MineralPacket {
                id: 1,
                owner: 2,
                x: hx + range * 0.9,
                y: hy,
                dest_planet_id: dest,
                warp: 5,
                safe_warp: 5,
                minerals: crate::state::Minerals::new(100, 0, 0),
            },
        );
        assert_eq!(build_player_view(&g, 1).unwrap().visible_packets.len(), 1);
    }

    #[test]
    fn planet_live_scan_requires_orbit_or_penetrating_scanner() {
        let mut g = generate_galaxy(31, 24, 2);
        if let Some(e1) = g.empires.get_mut(&1) {
            // Tech Elec 16 -> normal 420 ly, penetrating 210 ly (use non-JOAT so starter Scout lacks hull pen scan)
            e1.tech = crate::state::TechLevels::new(10, 10, 10, 10, 16, 10);
            e1.race.prt = Prt::Ca;
        }
        let (hx, hy) = {
            let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (hp.x, hp.y)
        };
        let unowned_indices: Vec<usize> = g
            .planets
            .iter()
            .enumerate()
            .filter_map(|(idx, p)| if p.owner.is_none() { Some(idx) } else { None })
            .collect();
        let pa_idx = unowned_indices[0];
        let pb_idx = unowned_indices[1];
        let pa_id = g.planets[pa_idx].id;
        let pb_id = g.planets[pb_idx].id;

        // Planet A at +260 ly: inside 420 ly normal scanner, OUTSIDE 210 ly penetrating scanner
        g.planets[pa_idx].x = hx + 260.0;
        g.planets[pa_idx].y = hy;
        // Planet B at +150 ly: INSIDE 210 ly penetrating scanner
        g.planets[pb_idx].x = hx + 150.0;
        g.planets[pb_idx].y = hy;

        // Seed stale year-2400 intel on Planet A, then advance year to 2405
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.planet_intel.clear();
            e1.planet_intel.insert(
                pa_id,
                PlanetIntel {
                    planet_id: pa_id,
                    last_seen_year: 2400,
                    owner: None,
                    env: Some(crate::state::Environment::default()),
                    original_env: Some(crate::state::Environment::default()),
                    concentrations: None,
                    surface: None,
                    estimated_pop: None,
                    has_starbase: false,
                    is_orbital_colony: false,
                    defenses: Some(0),
                },
            );
        }
        g.year = 2405;
        refresh_all_intel(&mut g);

        let v = build_player_view(&g, 1).unwrap();
        let rep_a = v.planet_reports.iter().find(|r| r.id == pa_id).unwrap();
        let rep_b = v.planet_reports.iter().find(|r| r.id == pb_id).unwrap();
        assert!(
            !rep_a.in_scanner_range,
            "Normal-only radar must not mark planet A as live scan"
        );
        assert_eq!(rep_a.intel.as_ref().unwrap().last_seen_year, 2400);
        assert!(
            rep_b.in_scanner_range,
            "Penetrating radar must mark planet B as live scan"
        );
        assert_eq!(rep_b.intel.as_ref().unwrap().last_seen_year, 2405);

        // Move an owned scanner Scout into orbit of Planet A -> live scan immediately!
        if let Some(scout) = g
            .fleets
            .values_mut()
            .find(|f| f.owner == 1 && f.cargo_colonists == 0)
        {
            scout.x = hx + 260.0;
            scout.y = hy;
        }
        refresh_all_intel(&mut g);
        let v_orbit = build_player_view(&g, 1).unwrap();
        let rep_a_orbit = v_orbit
            .planet_reports
            .iter()
            .find(|r| r.id == pa_id)
            .unwrap();
        assert!(rep_a_orbit.in_scanner_range);
        assert_eq!(rep_a_orbit.intel.as_ref().unwrap().last_seen_year, 2405);
    }

    #[test]
    fn phase_4b_prt_and_lrt_visibility_rules() {
        let mut g = generate_galaxy(19, 24, 2);
        let (hx, hy, e2_pid) = {
            let h1 = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            let h2 = g.planets.iter().find(|p| p.owner == Some(2)).unwrap();
            (h1.x, h1.y, h2.id)
        };
        // Empire 1 = WM + NAS, Empire 2 = AR orbital colony with enemy fleet visible to E1.
        g.empires.get_mut(&1).unwrap().race.prt = Prt::Wm;
        g.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Nas);
        g.empires.get_mut(&2).unwrap().race.prt = Prt::Ar;
        if let Some(p2) = g.planets.iter_mut().find(|p| p.id == e2_pid) {
            p2.is_orbital_colony = true;
            p2.x = hx + 10.0;
            p2.y = hy;
        }
        // Put Empire 2's scout inside Empire 1's 180 ly (2x 90 ly NAS) normal scan
        if let Some(f2) = g.fleets.values_mut().find(|f| f.owner == 2) {
            f2.x = hx + 140.0;
            f2.y = hy;
        }
        // Put an Empire 1 scout at AR orbital planet so it scans the planet
        if let Some(f1) = g.fleets.values_mut().find(|f| f.owner == 1) {
            f1.x = hx + 10.0;
            f1.y = hy;
        }
        refresh_all_intel(&mut g);
        let v1 = build_player_view(&g, 1).unwrap();
        // WM captured enemy fleet blueprint on normal scan
        assert!(!v1.empire.seen_designs.is_empty());
        // AR enemy orbital colony shows is_orbital_colony = true and estimated_pop = None ("???")
        let ar_rep = v1.planet_reports.iter().find(|r| r.id == e2_pid).unwrap();
        let intel = ar_rep.intel.as_ref().unwrap();
        assert!(intel.is_orbital_colony);
        assert!(intel.estimated_pop.is_none());
    }

    #[test]
    fn classic_isb_ss_starbase_cloaking_and_ar_intrinsic_scanner() {
        let mut g = generate_galaxy(905, 24, 2);
        // E1 has Electronics 14 -> Snooper 400X (400 normal, 200 pen) on homeworld
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.race = crate::rules::race_preset(Prt::Wm);
            e1.tech = crate::state::TechLevels::new(6, 6, 6, 10, 14, 6);
        }
        // E2 has ISB (20% cloak on starbases -> effective pen scan 160 ly vs raw 200 ly)
        if let Some(e2) = g.empires.get_mut(&2) {
            e2.race = crate::rules::race_preset(Prt::Joat);
            e2.race.lrts.insert(Lrt::Isb);
        }
        let (h1x, h1y) = {
            let p1 = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
            (p1.x, p1.y)
        };
        g.fleets.retain(|_, f| f.owner != 1);
        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let p2_id = g.planets[p2_idx].id;
        // Place E2 starbase planet at 180 ly: inside 200 ly planet pen scan, OUTSIDE 160 ly cloaked SB reveal
        g.planets[p2_idx].x = h1x + 180.0;
        g.planets[p2_idx].y = h1y;
        g.empires.get_mut(&1).unwrap().planet_intel.clear();
        refresh_all_intel(&mut g);

        let intel_obscure = &g.empires[&1].planet_intel[&p2_id];
        assert_eq!(intel_obscure.owner, Some(2));
        assert!(
            !intel_obscure.has_starbase,
            "ISB 20% starbase cloak must hide starbase between 160..200 ly while still revealing planet"
        );

        // Move inside 150 ly (< 160 ly effective) -> both planet and starbase revealed
        g.planets[p2_idx].x = h1x + 150.0;
        refresh_all_intel(&mut g);
        assert!(g.empires[&1].planet_intel[&p2_id].has_starbase);

        // AR intrinsic scanner: 90_000 pop -> floor(sqrt(9000)) = 94 ly normal; NAS -> floor(94 * 1.412) = 132 ly
        let mut g_ar = generate_galaxy(906, 20, 2);
        if let Some(e1) = g_ar.empires.get_mut(&1) {
            e1.race = crate::rules::race_preset(Prt::Ar);
            e1.race.lrts.remove(&Lrt::Nas);
        }
        let ar_idx = g_ar
            .planets
            .iter()
            .position(|p| p.owner == Some(1))
            .unwrap();
        g_ar.planets[ar_idx].is_orbital_colony = true;
        g_ar.planets[ar_idx].has_scanner = false;
        g_ar.planets[ar_idx].population = 90_000;
        let scanners_no_nas = empire_scanners(&g_ar, 1);
        let hw_scan = scanners_no_nas
            .iter()
            .find(|s| {
                coord_key(s.x, s.y) == coord_key(g_ar.planets[ar_idx].x, g_ar.planets[ar_idx].y)
            })
            .unwrap();
        assert!((hw_scan.normal_range - 94.0).abs() < 0.5);
        assert_eq!(hw_scan.pen_range, 0.0);

        g_ar.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Nas);
        let scanners_nas = empire_scanners(&g_ar, 1);
        let hw_nas = scanners_nas
            .iter()
            .find(|s| {
                coord_key(s.x, s.y) == coord_key(g_ar.planets[ar_idx].x, g_ar.planets[ar_idx].y)
            })
            .unwrap();
        assert!((hw_nas.normal_range - 132.0).abs() < 0.5);
    }

    #[test]
    fn pp_inflight_packets_scan_enemy_fleets_and_starbases_at_warp_squared() {
        use crate::state::{MineralPacket, Minerals};

        let mut g = generate_galaxy(922, 20, 2);
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.race = crate::rules::race_preset(Prt::Pp);
            // PP packet scanner stays active even with No Advanced Scanners (NAS)
            e1.race.lrts.insert(Lrt::Nas);
            e1.planet_intel.clear();
        }
        // Move all E1 owned planets/fleets far away so only the packet scans (300, 300)
        for p in &mut g.planets {
            if p.owner == Some(1) {
                p.x = 10.0;
                p.y = 10.0;
                p.has_scanner = false;
                p.starbase = None;
            }
        }
        g.fleets.retain(|_, f| f.owner != 1);

        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let p2_id = g.planets[p2_idx].id;
        // Put E2 starbase planet 20 ly from packet (inside W5^2 = 25 ly)
        g.planets[p2_idx].x = 320.0;
        g.planets[p2_idx].y = 300.0;

        let e2_fids: Vec<FleetId> = g
            .fleets
            .values()
            .filter(|f| f.owner == 2)
            .map(|f| f.id)
            .collect();
        assert!(e2_fids.len() >= 2);
        let near_fid = e2_fids[0];
        let far_fid = e2_fids[1];
        // Put near enemy fleet in orbit at 20 ly (requires penetrating scan) and far fleet at 35 ly (> 25 ly)
        if let Some(f) = g.fleets.get_mut(&near_fid) {
            f.x = 320.0;
            f.y = 300.0;
        }
        if let Some(f) = g.fleets.get_mut(&far_fid) {
            f.x = 335.0;
            f.y = 300.0;
        }

        // Launch W5 PP packet at (300, 300) -> 25 ly penetrating scanner
        g.packets.insert(
            701,
            MineralPacket {
                id: 701,
                owner: 1,
                x: 300.0,
                y: 300.0,
                dest_planet_id: p2_id,
                warp: 5,
                safe_warp: 5,
                minerals: Minerals::new(100, 0, 0),
            },
        );

        refresh_all_intel(&mut g);
        let view_pp = build_player_view(&g, 1).unwrap();
        assert!(
            view_pp.scanned_fleets.iter().any(|f| f.id == near_fid),
            "PP packet W5 (25 ly pen-scan) must detect orbiting enemy fleet at 20 ly"
        );
        assert!(
            !view_pp.scanned_fleets.iter().any(|f| f.id == far_fid),
            "PP packet W5 (25 ly) must NOT detect enemy fleet at 35 ly"
        );
        let p2_rep = view_pp
            .planet_reports
            .iter()
            .find(|r| r.id == p2_id)
            .unwrap();
        assert!(p2_rep.in_scanner_range);
        assert!(p2_rep.intel.as_ref().unwrap().has_starbase);

        // Non-PP empire with the same packet gets NO packet scanner
        g.empires.get_mut(&1).unwrap().race = crate::rules::race_preset(Prt::Joat);
        let view_joat = build_player_view(&g, 1).unwrap();
        assert!(
            !view_joat.scanned_fleets.iter().any(|f| f.id == near_fid),
            "Non-PP packets must NOT scan enemy fleets"
        );
    }

    #[test]
    fn scannerless_orbiting_fleet_refreshes_unowned_surface_intel_without_leaking() {
        use crate::rules::add_design_to_empire;
        use crate::state::{
            BattlePlan, ComponentId, Fleet, HullId, Lrt, Minerals, ShipDesign, SlotAssignment,
            TechLevels,
        };

        let mut g = crate::galaxy::generate_galaxy(133, 20, 2);
        {
            let e1 = g.empires.get_mut(&1).unwrap();
            e1.race.lrts.insert(Lrt::Arm);
            e1.tech = TechLevels::new(3, 3, 3, 3, 3, 3);
        }
        let midget_d = add_design_to_empire(
            &mut g,
            1,
            ShipDesign {
                id: 0,
                name: "Scannerless MidgetMiner".into(),
                hull: HullId::MidgetMiner,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::RoboMidgetMiner,
                        count: 2,
                    },
                ],
            },
        )
        .unwrap();

        g.fleets.retain(|_, f| f.owner != 1);

        let u_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
        let u_id = g.planets[u_idx].id;
        g.planets[u_idx].x = 700.0;
        g.planets[u_idx].y = 700.0;
        g.planets[u_idx].surface = Minerals::new(42, 17, 99);
        g.empires.get_mut(&1).unwrap().planet_intel.remove(&u_id);

        // Also place an unsurveyed enemy planet far from any scanner with a scannerless fleet in orbit
        let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let e2_id = g.planets[e2_idx].id;
        g.planets[e2_idx].x = 850.0;
        g.planets[e2_idx].y = 850.0;
        g.planets[e2_idx].surface = Minerals::new(500, 500, 500);
        g.empires.get_mut(&1).unwrap().planet_intel.remove(&e2_id);

        g.fleets.insert(
            7701,
            Fleet {
                id: 7701,
                name: "Midget Orbit".into(),
                owner: 1,
                x: 700.0,
                y: 700.0,
                ships: [(midget_d.id, 1)].into_iter().collect(),
                armor_damage: Default::default(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
        g.fleets.insert(
            7702,
            Fleet {
                id: 7702,
                name: "Enemy Orbit".into(),
                owner: 1,
                x: 850.0,
                y: 850.0,
                ships: [(midget_d.id, 1)].into_iter().collect(),
                armor_damage: Default::default(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );

        refresh_all_intel(&mut g);
        let e1_intel = &g.empires[&1].planet_intel;
        let u_intel = e1_intel
            .get(&u_id)
            .expect("unowned surface intel must update");
        assert_eq!(u_intel.surface, Some(Minerals::new(42, 17, 99)));
        assert_eq!(
            u_intel.env, None,
            "scannerless miner must NOT reveal unsurveyed env"
        );
        assert_eq!(
            u_intel.concentrations, None,
            "scannerless miner must NOT reveal unsurveyed concentrations"
        );
        assert!(
            !e1_intel.contains_key(&e2_id),
            "scannerless fleet must NOT leak enemy planet intel"
        );

        // Preserve previously surveyed env/concentrations while refreshing live surface ore
        let saved_env = g.planets[u_idx].env;
        let saved_conc = g.planets[u_idx].concentrations;
        g.empires
            .get_mut(&1)
            .unwrap()
            .planet_intel
            .get_mut(&u_id)
            .unwrap()
            .env = Some(saved_env);
        g.empires
            .get_mut(&1)
            .unwrap()
            .planet_intel
            .get_mut(&u_id)
            .unwrap()
            .concentrations = Some(saved_conc);
        g.planets[u_idx].surface = Minerals::new(88, 25, 110);
        refresh_all_intel(&mut g);
        let u_intel2 = &g.empires[&1].planet_intel[&u_id];
        assert_eq!(u_intel2.surface, Some(Minerals::new(88, 25, 110)));
        assert_eq!(u_intel2.env, Some(saved_env));
        assert_eq!(u_intel2.concentrations, Some(saved_conc));
    }

    #[test]
    fn t1_shared_scanners_ally_view_and_no_unscanned_enemy_leak() {
        let mut g = generate_galaxy(13, 24, 3);
        g.teams.insert(1, 1);
        g.teams.insert(2, 1);
        g.teams.insert(3, 3);

        // Place Empire 1 at (10,10), Ally Empire 2 at (10,390), Hostile Empire 3 at (390,10)
        // plus an enemy Scout from Empire 3 parked inside Ally Empire 2's pen scanner at (15,385).
        let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let p3_idx = g.planets.iter().position(|p| p.owner == Some(3)).unwrap();
        g.planets[p1_idx].x = 10.0;
        g.planets[p1_idx].y = 10.0;
        g.planets[p2_idx].x = 10.0;
        g.planets[p2_idx].y = 390.0;
        g.planets[p3_idx].x = 390.0;
        g.planets[p3_idx].y = 10.0;
        for (i, p) in g.planets.iter_mut().enumerate() {
            if i != p1_idx && i != p2_idx && i != p3_idx {
                p.x = 390.0;
                p.y = 250.0;
                p.owner = None;
            }
        }
        let p2_id = g.planets[p2_idx].id;
        let p3_id = g.planets[p3_idx].id;

        // Give Ally Empire 2 tech 6 + a Stargate Starbase + Minefield + Packet
        g.empires.get_mut(&2).unwrap().tech = crate::state::TechLevels::new(6, 6, 6, 6, 6, 6);
        let ally_gate_sb = crate::rules::add_design_to_empire(
            &mut g,
            2,
            ShipDesign {
                id: 0,
                name: "Ally Gate SB".into(),
                hull: crate::state::HullId::OrbitalStarbase,
                slots: vec![crate::state::SlotAssignment {
                    slot_index: 10,
                    component: crate::state::ComponentId::Stargate100To250,
                    count: 1,
                }],
            },
        )
        .unwrap();
        g.planets[p2_idx].starbase = Some(ally_gate_sb.id);

        // Keep one fleet per empire at its planet; add a hostile scout near ally and one far unscanned
        g.fleets.retain(|_, f| f.total_ships() > 0);
        let mut f2_id = None;
        for f in g.fleets.values_mut() {
            match f.owner {
                1 => {
                    f.x = 10.0;
                    f.y = 10.0;
                }
                2 => {
                    f.x = 15.0;
                    f.y = 385.0;
                    f2_id = Some(f.id);
                }
                _ => {
                    f.x = 390.0;
                    f.y = 10.0;
                }
            }
        }
        let scout_3 = g.empires[&3].designs[0].id;
        g.fleets.insert(
            9901,
            Fleet {
                id: 9901,
                name: "Enemy Scout Near Ally".into(),
                owner: 3,
                x: 15.0,
                y: 385.0,
                ships: [(scout_3, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: crate::state::Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: Default::default(),
                waypoints: vec![],
            },
        );
        g.fleets.insert(
            9902,
            Fleet {
                id: 9902,
                name: "Unscanned Enemy Deep Space".into(),
                owner: 3,
                x: 395.0,
                y: 15.0,
                ships: [(scout_3, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: crate::state::Minerals::zero(),
                fuel: 50,
                repeat_orders: false,
                battle_plan: Default::default(),
                waypoints: vec![],
            },
        );
        g.minefields.insert(
            8801,
            Minefield {
                id: 8801,
                owner: 2,
                x: 15.0,
                y: 385.0,
                mine_type: crate::state::MineType::Standard,
                mines: 400,
            },
        );
        g.packets.insert(
            8802,
            crate::state::MineralPacket {
                id: 8802,
                owner: 2,
                x: 20.0,
                y: 380.0,
                dest_planet_id: p2_id,
                warp: 5,
                safe_warp: 5,
                minerals: crate::state::Minerals::new(50, 0, 0),
            },
        );

        refresh_all_intel(&mut g);
        let view = build_player_view(&g, 1).unwrap();
        assert_eq!(view.teams, g.teams);
        assert_eq!(view.ally_stargates.get(&p2_id), Some(&(100, 250)));

        let p2_rep = view.planet_reports.iter().find(|r| r.id == p2_id).unwrap();
        assert!(
            p2_rep.in_scanner_range,
            "Teammate planet must be live-scanned"
        );
        assert_eq!(p2_rep.intel.as_ref().and_then(|i| i.owner), Some(2));

        let p3_rep = view.planet_reports.iter().find(|r| r.id == p3_id).unwrap();
        assert!(
            !p3_rep.in_scanner_range,
            "Unscanned hostile homeworld must stay hidden"
        );
        assert!(
            p3_rep.intel.is_none(),
            "No unscanned enemy planet intel leak"
        );

        let f2_scanned = view
            .scanned_fleets
            .iter()
            .find(|sf| Some(sf.id) == f2_id)
            .unwrap();
        assert!(
            !f2_scanned.ships_by_design.is_empty(),
            "Teammate fleet must always expose full ships_by_design"
        );
        assert!(
            view.scanned_fleets.iter().any(|sf| sf.id == 9901),
            "Hostile fleet inside teammate scanner range must be visible to Empire 1"
        );
        assert!(
            !view.scanned_fleets.iter().any(|sf| sf.id == 9902),
            "Unscanned hostile fleet outside team scanners must NOT leak"
        );
        assert!(view.visible_minefields.iter().any(|m| m.id == 8801));
        assert!(view.visible_packets.iter().any(|p| p.id == 8802));
    }

    #[test]
    fn visible_salvage_respects_scanner_range_and_colocation() {
        use crate::state::{Minerals, Salvage};
        let mut g = generate_galaxy(55, 18, 2);
        let home = g
            .planets
            .iter()
            .find(|p| p.owner == Some(1))
            .unwrap()
            .clone();
        // Close salvage (within scanner range of homeworld)
        g.salvage.insert(
            701,
            Salvage {
                id: 701,
                x: home.x + 15.0,
                y: home.y,
                minerals: Minerals::new(40, 10, 10),
            },
        );
        // Far salvage (outside scanner range)
        let far_x = if home.x > g.width * 0.5 {
            2.0
        } else {
            g.width - 2.0
        };
        let far_y = if home.y > g.height * 0.5 {
            2.0
        } else {
            g.height - 2.0
        };
        g.salvage.insert(
            702,
            Salvage {
                id: 702,
                x: far_x,
                y: far_y,
                minerals: Minerals::new(40, 10, 10),
            },
        );
        let v1 = build_player_view(&g, 1).unwrap();
        assert!(v1.visible_salvage.iter().any(|s| s.id == 701));
        assert!(!v1.visible_salvage.iter().any(|s| s.id == 702));
    }

    #[test]
    fn omniscient_view_exposes_all_planets_cloaked_fleets_hazards_and_replays() {
        use crate::state::{
            BattleReplay, Fleet, MineType, Minefield, MineralPacket, Minerals, Salvage,
        };
        let mut g = generate_galaxy(21, 20, 3);
        // Move empires apart so normal fog-of-war hides empires 2 and 3
        for p in &mut g.planets {
            match p.owner {
                Some(1) => {
                    p.x = 5.0;
                    p.y = 5.0;
                }
                Some(2) => {
                    p.x = g.width - 5.0;
                    p.y = g.height - 5.0;
                    p.population = 42_000;
                    p.defenses = 17;
                }
                Some(3) => {
                    p.x = 5.0;
                    p.y = g.height - 5.0;
                    p.population = 33_000;
                }
                _ => {}
            }
        }
        // Give empire 2 a heavily cloaked far-away fleet
        let cloaked_id = 9991;
        let emp2_did = g.empires[&2].designs[0].id;
        g.fleets.insert(
            cloaked_id,
            Fleet {
                id: cloaked_id,
                owner: 2,
                name: "Ghost Wing".to_string(),
                x: g.width - 10.0,
                y: 10.0,
                ships: [(emp2_did, 3)].into_iter().collect(),
                fuel: 50,
                cargo_minerals: Minerals::default(),
                cargo_colonists: 0,
                waypoints: Vec::new(),
                repeat_orders: false,
                battle_plan: Default::default(),
                armor_damage: BTreeMap::new(),
            },
        );
        // Add far-away minefield, packet, salvage, and a battle between empires 2 & 3 (excluding empire 1)
        g.minefields.insert(
            8101,
            Minefield {
                id: 8101,
                owner: 2,
                mine_type: MineType::Standard,
                x: g.width - 20.0,
                y: g.height - 20.0,
                mines: 2500,
            },
        );
        let p3_id = g.planets.iter().find(|p| p.owner == Some(3)).unwrap().id;
        g.packets.insert(
            8102,
            MineralPacket {
                id: 8102,
                owner: 2,
                x: g.width * 0.5,
                y: g.height - 15.0,
                dest_planet_id: p3_id,
                warp: 8,
                safe_warp: 7,
                minerals: Minerals::new(80, 0, 20),
            },
        );
        g.salvage.insert(
            8103,
            Salvage {
                id: 8103,
                x: g.width - 3.0,
                y: 3.0,
                minerals: Minerals::new(30, 40, 50),
            },
        );
        g.replays.push(BattleReplay {
            year: g.year,
            location_x: g.width - 5.0,
            location_y: g.height - 5.0,
            planet_name: Some("Far World".to_string()),
            participants: vec![2, 3],
            initial_stacks: Vec::new(),
            events: Vec::new(),
            winner_empire: Some(2),
            salvage: Minerals::default(),
        });

        let omni = build_omniscient_view(&g, 1).unwrap();
        assert!(omni.owned_planets.is_empty());
        assert!(omni.owned_fleets.is_empty());
        assert_eq!(omni.planet_reports.len(), g.planets.len());
        assert!(omni
            .planet_reports
            .iter()
            .all(|r| r.in_scanner_range && r.intel.is_some()));

        let p2_rep = omni
            .planet_reports
            .iter()
            .find(|r| r.intel.as_ref().and_then(|i| i.owner) == Some(2))
            .unwrap();
        let p2_intel = p2_rep.intel.as_ref().unwrap();
        assert_eq!(p2_intel.estimated_pop, Some(42_000));
        assert_eq!(p2_intel.defenses, Some(17));
        assert_eq!(p2_intel.last_seen_year, g.year);
        assert!(p2_rep.max_pop.is_some());

        let sf = omni
            .scanned_fleets
            .iter()
            .find(|f| f.id == cloaked_id)
            .unwrap();
        assert_eq!(sf.owner, 2);
        assert_eq!(sf.total_ships, 3);
        assert!(!sf.ships_by_design.is_empty());

        assert!(omni.visible_minefields.iter().any(|m| m.id == 8101));
        assert!(omni.visible_packets.iter().any(|p| p.id == 8102));
        assert!(omni.visible_salvage.iter().any(|s| s.id == 8103));
        assert_eq!(omni.recent_replays.len(), 1);
    }
}
