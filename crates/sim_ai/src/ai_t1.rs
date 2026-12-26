use crate::ai_common::{at_same_pos, fleet_is_moving, is_hostile_empire, DesignIndex};
use crate::ai_profile::AiProfile;
use sim_core::rules::{
    compute_design_stats_for_race, hull_spec, planet_gross_resources,
    starbase_upgrade_cost_for_race,
};
use sim_core::state::{
    AiDifficulty, BuildQueueItem, CargoAction, DesignId, Empire, EmpireOrders, Fleet, FleetId,
    FleetOp, HullId, Lrt, Minefield, Planet, PlanetId, PlanetReportView, PlayerView, Prt,
    QueueItemKind, ShipDesign, TransportOrder, Waypoint, WaypointTask,
};
use sim_core::turn::{
    fleet_cargo_capacity, fleet_free_warp, fleet_fuel_capacity, fleet_has_radiating,
    fleet_has_ramscoop, fleet_leg_fuel, fleet_used_cargo,
};
use std::collections::{BTreeMap, BTreeSet};

/// Target maximum ship count for automatic warship fleet consolidation so late-game empires
/// field multiple coordinated strike groups across fronts instead of a single 500+ ship blob.
pub const MAX_WARSHIP_MERGE_STACK: u32 = 72;

/// Returns true only for dedicated unarmed cargo-stealing raider blueprints (e.g., SS Shadow Raider),
/// excluding armed warships and bombers that happen to mount a `RobberBaronScanner` for pen scanning.
pub fn is_dedicated_raider_design(d: &ShipDesign, emp: &Empire) -> bool {
    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
    !hull_spec(d.hull).is_starbase
        && st.steal_cargo
        && !st.is_armed()
        && st.bomb_power == 0
        && st.bomb_smart_pop == 0
}

pub fn micro_budget_for_year(profile: &AiProfile, year: u32) -> usize {
    micro_budget_for_state(profile, year, 2)
}

pub fn micro_budget_for_state(profile: &AiProfile, year: u32, owned_planets: usize) -> usize {
    let t = ((year.saturating_sub(2400)) as f32 / 50.0).clamp(0.0, 1.0);
    let early = profile.max_micro_ops_early as f32;
    let late = profile.max_micro_ops_late as f32;
    let base = (early + (late - early) * t).round() as usize;
    if profile.difficulty >= AiDifficulty::Standard {
        base.max(owned_planets.saturating_mul(3))
            .min(profile.max_micro_ops_late + 120)
    } else {
        base.max(owned_planets.saturating_mul(2))
            .min(profile.max_micro_ops_late + 40)
    }
}

/// P2 Early Rush Alarm: detects hostile colonies or armed scanned fleets within `radius_ly` before Yr 2420.
pub fn early_rush_alarm_radius(view: &PlayerView, radius_ly: f32) -> bool {
    if view.year >= 2420 {
        return false;
    }
    let r2 = radius_ly * radius_ly;
    for p in &view.owned_planets {
        if view.scanned_fleets.iter().any(|sf| {
            is_hostile_empire(view, sf.owner)
                && (!sf.ships_by_design.is_empty() || sf.estimated_mass >= 60)
                && ((sf.x - p.x).powi(2) + (sf.y - p.y).powi(2)) <= r2
        }) {
            return true;
        }
        if view.planet_reports.iter().any(|pr| {
            pr.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| is_hostile_empire(view, o))
                && ((pr.x - p.x).powi(2) + (pr.y - p.y).powi(2)) <= r2
        }) {
            return true;
        }
    }
    false
}

/// P2 Early Rush Alarm: detects hostile colonies or armed scanned fleets within 160 ly before Yr 2420.
pub fn early_rush_alarm(view: &PlayerView) -> bool {
    early_rush_alarm_radius(view, 160.0)
}

pub fn plan_research_t1(
    view: &PlayerView,
    profile: &AiProfile,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    orders: &mut EmpireOrders,
) {
    let emp = &view.empire;
    let elapsed = view.year.saturating_sub(2400);
    let is_ar = emp.race.prt == Prt::Ar;
    let allow_rush_alarm = profile.difficulty >= AiDifficulty::Standard;
    let rush_alarm = allow_rush_alarm
        && early_rush_alarm_radius(
            view,
            if profile.difficulty == AiDifficulty::Expert {
                180.0
            } else {
                160.0
            },
        );

    let mut total_fac_op = 0u32;
    let mut total_fac_cap = 0u32;
    let mut total_mine_op = 0u32;
    let mut total_mine_cap = 0u32;
    let mut core_mature = 0u32;
    let mut top_cores: Vec<(u32, u32, u32, u32)> = Vec::new();
    for p in &view.owned_planets {
        if !is_ar {
            let f_cap =
                ((p.population as u64 * emp.race.factory_operable as u64) / 10_000).max(1) as u32;
            let m_cap =
                ((p.population as u64 * emp.race.mine_operable as u64) / 10_000).max(1) as u32;
            let f_op = p.factories.min(f_cap);
            let m_op = p.mines.min(m_cap);
            total_fac_cap += f_cap;
            total_mine_cap += m_cap;
            total_fac_op += f_op;
            total_mine_op += m_op;
            if p.factories >= 75 {
                core_mature += 1;
            }
            top_cores.push((f_cap, f_op, m_cap, m_op));
        }
        let _ = report_by_id.get(&p.id);
    }
    top_cores.sort_by_key(|a| std::cmp::Reverse(a.0));
    let (top_f_cap, top_f_op, top_m_cap, top_m_op) = top_cores
        .iter()
        .take(6)
        .fold((0u32, 0u32, 0u32, 0u32), |acc, &(fc, fo, mc, mo)| {
            (acc.0 + fc, acc.1 + fo, acc.2 + mc, acc.3 + mo)
        });

    let mut eco_saturated = (total_fac_cap > 0
        && total_mine_cap > 0
        && total_fac_op * 100 >= total_fac_cap * 82
        && total_mine_op * 100 >= total_mine_cap * 75)
        || (core_mature >= 4
            && top_f_cap > 0
            && top_m_cap > 0
            && top_f_op * 100 >= top_f_cap * 86
            && top_m_op * 100 >= top_m_cap * 80);

    let mut pct = if is_ar {
        let unlimited_sbs = view
            .owned_planets
            .iter()
            .filter(|p| {
                p.starbase.is_some_and(|sbid| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == sbid)
                        .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_none())
                })
            })
            .count();
        let inv_miners = count_fleet_inventory(view).raw_miners;
        let min_miners = ((view.owned_planets.len() as u32 * 3) / 8).max(2);
        let early_phase = profile.difficulty >= AiDifficulty::Standard
            && ((unlimited_sbs < 5 && unlimited_sbs * 2 < view.owned_planets.len().max(1))
                || inv_miners < min_miners.min(4)
                || view.year < 2445
                || rush_alarm);
        if early_phase {
            // Idle AR spokes automatically spill 100% surplus resources to research even at low tax,
            // so keep early tax low to accelerate active homeworld/hub miners, colonizers, and hubs.
            eco_saturated = false;
            if let Some(ov_pct) = profile.tuning.ar_early_research_pct {
                ov_pct.min(100)
            } else if profile.difficulty >= AiDifficulty::Hard {
                let n_col = view.owned_planets.len();
                if n_col <= 4 {
                    22
                } else if n_col <= 9 {
                    12
                } else {
                    5
                }
            } else {
                25
            }
        } else {
            eco_saturated = true;
            if let Some(ov_pct) = profile.tuning.ar_late_research_pct {
                ov_pct.min(100)
            } else if profile.difficulty >= AiDifficulty::Hard {
                if view.width < 1000.0 {
                    if view.year < 2480 {
                        32
                    } else {
                        42
                    }
                } else {
                    48
                }
            } else {
                45
            }
        }
    } else if !rush_alarm && elapsed < profile.research_boom_years && !eco_saturated {
        // Classic Stars! 0% research tax early eco boom (all unspent surplus spills to research automatically).
        0
    } else if eco_saturated {
        profile.catchup_research_pct
    } else {
        profile.base_research_pct
    };

    // Dynamic war-economy tax: mobilize industry only when actually outgunned near our colonies,
    // preserving full 55-60% tech pace (TransGalacticSuperScoop, Terraforming, Battleships) when safe.
    if profile.difficulty >= AiDifficulty::Hard && !is_ar && eco_saturated {
        let alert_r = if view.width < 1200.0 { 280.0 } else { 450.0 };
        let vis_enemy_pwr: u32 = view
            .scanned_fleets
            .iter()
            .filter(|sf| {
                is_hostile_empire(view, sf.owner)
                    && sf.total_ships > 0
                    && view
                        .owned_planets
                        .iter()
                        .any(|p| (sf.x - p.x).hypot(sf.y - p.y) <= alert_r)
            })
            .map(|sf| crate::ai_t4::estimate_scanned_fleet_power(sf, emp))
            .sum();
        if vis_enemy_pwr > 0 {
            let own_warship_pwr: u32 = view
                .owned_fleets
                .iter()
                .map(|f| crate::ai_t4::estimate_owned_fleet_power(f, emp))
                .sum();
            if own_warship_pwr.saturating_mul(10) < vis_enemy_pwr.saturating_mul(11) {
                pct = pct.min(if view.year >= 2435 { 38 } else { 46 });
            }
        }
    }
    if profile.difficulty >= AiDifficulty::Hard && !is_ar {
        let he_tech_ready = emp.race.prt == Prt::He
            && emp.tech.weapons >= 18
            && emp.tech.energy >= 16
            && emp.tech.construction >= 15;
        let apex_tech_ready =
            emp.tech.weapons >= 22 && emp.tech.energy >= 20 && emp.tech.construction >= 18;
        if he_tech_ready {
            pct = pct.min(20);
        } else if apex_tech_ready {
            pct = pct.min(25);
        }
    }
    if is_ar
        && profile.difficulty >= AiDifficulty::Hard
        && profile.tuning.ar_late_research_pct.is_none()
    {
        if eco_saturated {
            let alert_r = if view.width < 1200.0 { 280.0 } else { 450.0 };
            let vis_enemy_pwr: u32 = view
                .scanned_fleets
                .iter()
                .filter(|sf| {
                    is_hostile_empire(view, sf.owner)
                        && sf.total_ships > 0
                        && view
                            .owned_planets
                            .iter()
                            .any(|p| (sf.x - p.x).hypot(sf.y - p.y) <= alert_r)
                })
                .map(|sf| crate::ai_t4::estimate_scanned_fleet_power(sf, emp))
                .sum();
            if vis_enemy_pwr > 0 {
                let own_warship_pwr: u32 = view
                    .owned_fleets
                    .iter()
                    .map(|f| crate::ai_t4::estimate_owned_fleet_power(f, emp))
                    .sum();
                if own_warship_pwr.saturating_mul(10) < vis_enemy_pwr.saturating_mul(11) {
                    pct = pct.min(if view.width < 1000.0 { 22 } else { 26 });
                }
            }
        }
        if emp.tech.weapons >= 26
            && emp.tech.energy >= 26
            && emp.tech.construction >= 20
            && emp.tech.propulsion >= 16
        {
            pct = pct.min(5);
        } else if emp.tech.weapons >= 24 && emp.tech.energy >= 22 && emp.tech.construction >= 18 {
            pct = pct.min(15);
        } else if emp.tech.weapons >= 20 && emp.tech.energy >= 20 && emp.tech.construction >= 17 {
            pct = pct.min(28);
        }
    }

    let enemy_has_packets = view
        .visible_packets
        .iter()
        .any(|pk| is_hostile_empire(view, pk.owner))
        || view
            .log_history
            .iter()
            .rev()
            .take(24)
            .any(|e| matches!(e.event, sim_core::state::TurnEvent::PacketStruckOwnPlanet { .. }));
    let enemy_has_cloak =
        crate::ai_t2::analyze_seen_threats_from_view(view, profile.enable_counter_design)
            .enemy_has_cloak;
    let mut desired_field = crate::ai_t2::choose_research_field_t2_full(
        emp,
        view.year,
        profile.difficulty,
        enemy_has_packets,
        enemy_has_cloak,
        &profile.tuning,
    );

    if profile.archetype == crate::ai_profile::AiArchetype::FrigateRushCheese {
        let has_nrse = emp.race.has_lrt(Lrt::Nrse);
        let core_tech_done = emp.tech.weapons >= 3
            && emp.tech.electronics >= 1
            && emp.tech.construction >= 6
            && if has_nrse {
                emp.tech.propulsion >= 5
            } else {
                emp.tech.energy >= 2 && emp.tech.propulsion >= 6
            };
        if !core_tech_done {
            desired_field = if emp.tech.electronics < 1 {
                sim_core::state::TechField::Electronics
            } else if emp.tech.propulsion < 3 {
                sim_core::state::TechField::Propulsion
            } else if !has_nrse {
                if emp.tech.energy < 2 {
                    sim_core::state::TechField::Energy
                } else if emp.tech.propulsion < 6 {
                    sim_core::state::TechField::Propulsion
                } else if emp.tech.weapons < 3 {
                    sim_core::state::TechField::Weapons
                } else {
                    sim_core::state::TechField::Construction
                }
            } else if emp.tech.weapons < 3 {
                sim_core::state::TechField::Weapons
            } else if emp.tech.construction < 6 {
                sim_core::state::TechField::Construction
            } else {
                sim_core::state::TechField::Propulsion
            };
            if !is_ar && elapsed >= profile.research_boom_years {
                pct = 42;
            }
        } else if !is_ar && view.year <= 2450 && emp.tech.construction < 9 {
            pct = 18;
            if emp.tech.energy < 3 {
                desired_field = sim_core::state::TechField::Energy;
            } else if emp.tech.weapons < 8 {
                desired_field = sim_core::state::TechField::Weapons;
            }
        }
    }

    orders.research_field = Some(desired_field);
    orders.research_pct = Some(pct);
}

pub fn planet_can_refuel(p: &Planet, emp: &Empire) -> bool {
    p.starbase.is_some_and(|sbid| {
        emp.designs
            .iter()
            .find(|d| d.id == sbid)
            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity != Some(0))
    })
}

pub fn planet_has_unlimited_dock(p: &Planet, emp: &Empire) -> bool {
    p.starbase.is_some_and(|sbid| {
        emp.designs
            .iter()
            .find(|d| d.id == sbid)
            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_none())
    })
}

#[derive(Default)]
pub struct FleetInventory {
    pub colony_ships: u32,
    pub scouts: u32,
    pub raw_scouts: u32,
    pub freighters: u32,
    pub miners: u32,
    pub raw_miners: u32,
    pub bombers: u32,
    pub warships: u32,
}

pub fn count_fleet_inventory(view: &PlayerView) -> FleetInventory {
    let didx = DesignIndex::new(&view.empire);
    count_fleet_inventory_with_index(view, &didx)
}

pub fn count_fleet_inventory_with_index(
    view: &PlayerView,
    didx: &DesignIndex<'_>,
) -> FleetInventory {
    let emp = &view.empire;
    let has_lr_scout_design = didx
        .iter()
        .any(|c| c.design.hull == HullId::Scout && !c.stats.is_armed() && c.is_free_warp_scout());
    let best_miner_rate: u32 = didx.iter().map(|c| c.stats.mining_rate).max().unwrap_or(0);
    let best_bomber_power: u32 = didx.iter().map(|c| c.total_bomb_power).max().unwrap_or(0);
    let mut inv = FleetInventory::default();
    for f in &view.owned_fleets {
        let at_owned_sb = view
            .owned_planets
            .iter()
            .any(|p| planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y));
        let fleet_ram = fleet_has_ramscoop(f, emp);
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(cd) = didx.get(did) {
                let st = &cd.stats;
                if st.can_colonize {
                    inv.colony_ships += cnt;
                } else if st.mining_rate > 0 {
                    inv.raw_miners += cnt;
                    // Obsolete MidgetMiner/MiniMiner fleets do not block building MaxiMiner/UltraMiner once unlocked.
                    if best_miner_rate < 40 || st.mining_rate * 2 >= best_miner_rate {
                        inv.miners += cnt;
                    }
                } else if cd.is_bomber {
                    // Obsolete light bombers (e.g. 2-bomb Bomber vs 8-16 bomb B17/B52/StealthBomber)
                    // do not block building modern heavy siege bombers.
                    if best_bomber_power < 1_000
                        || cd.total_bomb_power.saturating_mul(2) >= best_bomber_power
                    {
                        inv.bombers += cnt;
                    }
                } else if st.is_armed() {
                    inv.warships += cnt;
                } else if st.cargo_capacity >= 50 {
                    inv.freighters += cnt;
                } else if cd.design.hull == HullId::Scout || st.has_any_scanner {
                    inv.raw_scouts += cnt;
                    // Stranded fuel-depleted QJ5 scouts and superseded tech-0 scouts (once LR Scout
                    // design exists) do not block building active ramscoop/Mizer LR Scouts.
                    let is_free_warp_scout = fleet_ram || cd.is_free_warp_scout();
                    if is_free_warp_scout || (!has_lr_scout_design && (f.fuel > 5 || at_owned_sb)) {
                        inv.scouts += cnt;
                    }
                }
            }
        }
    }
    inv
}

pub fn plan_colonies_t1(
    view: &PlayerView,
    profile: &AiProfile,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    warship_design_id: Option<DesignId>,
    bomber_design_id: Option<DesignId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let didx = DesignIndex::new(&view.empire);
    plan_colonies_t1_with_index(
        view,
        profile,
        &didx,
        report_by_id,
        warship_design_id,
        bomber_design_id,
        orders,
        micro_left,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn plan_colonies_t1_with_index(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    warship_design_id: Option<DesignId>,
    bomber_design_id: Option<DesignId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let inv = count_fleet_inventory_with_index(view, didx);

    let fortress_sb_id = crate::ai_t2::pick_best_starbase_id(emp);
    let light_sb_id = crate::ai_t2::pick_starbase_id_for_role(
        emp,
        crate::ai_t2::StarbaseRole::LightHub,
        if emp.race.prt == Prt::Ar {
            None
        } else {
            Some(HullId::OrbitalStarbase)
        },
    )
    .or(fortress_sb_id);
    let armed_dock_id =
        crate::ai_t2::pick_starbase_id_for_role(emp, crate::ai_t2::StarbaseRole::ArmedDock, None);
    let catcher_sb_id = crate::ai_t2::pick_starbase_id_for_role(
        emp,
        crate::ai_t2::StarbaseRole::PacketCatcher,
        Some(HullId::OrbitalFort),
    );
    let starbase_design_id = fortress_sb_id;
    let has_lr_scout_design = emp.designs.iter().any(|d| {
        d.hull == HullId::Scout && {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            !st.is_armed()
                && (st.is_ramscoop
                    || d.slots
                        .iter()
                        .any(|s| s.component == sim_core::state::ComponentId::FuelMizer))
        }
    });
    let scout_design_id = didx.best_scout_id();
    let colony_design_id = didx.best_colonizer_id();
    let freighter_design_id = didx.best_freighter_id();
    let tanker_design_id = didx.best_tanker_id();
    let chaff_design_id = didx.chaff_id();
    let support_dd_id = didx.support_dd_id();
    let tankers_owned: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|f| f.ships.iter())
        .filter(|(&did, _)| tanker_design_id == Some(did))
        .map(|(_, &c)| c)
        .sum();
    let support_owned: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|f| f.ships.iter())
        .filter(|(&did, _)| chaff_design_id == Some(did) || support_dd_id == Some(did))
        .map(|(_, &c)| c)
        .sum();
    let allow_rush_alarm = profile.difficulty >= AiDifficulty::Standard;
    let rush_alarm = allow_rush_alarm
        && early_rush_alarm_radius(
            view,
            if profile.difficulty == AiDifficulty::Expert {
                180.0
            } else {
                160.0
            },
        );
    let threats = crate::ai_t2::analyze_seen_threats_from_view(view, profile.enable_counter_design);
    let minelayer_design_id = didx.best_minelayer_id();
    let adjuster_design_id = didx.best_adjuster_id();
    let raider_design_id = didx.best_raider_id();

    let unvisited_count = view
        .planet_reports
        .iter()
        .filter(|pr| pr.intel.as_ref().and_then(|i| i.env).is_none())
        .count();
    let colonizable_count = view
        .planet_reports
        .iter()
        .filter(|pr| {
            pr.intel.as_ref().is_some_and(|i| i.owner.is_none())
                && is_colonizable_candidate_for_year(emp, pr, profile, view.year)
        })
        .count();

    let large_bonus = if view.width >= 1200.0 { 3 } else { 0 };
    let max_scouts = if view.width >= 1800.0 && profile.difficulty >= AiDifficulty::Standard {
        24
    } else if view.width >= 1200.0 && profile.difficulty >= AiDifficulty::Standard {
        12
    } else if view.width >= 1200.0 {
        8
    } else {
        4
    };
    let nas_min_scouts = if emp.race.has_lrt(Lrt::Nas) && view.year >= 2415 {
        if view.width >= 1200.0 {
            8
        } else {
            6
        }
    } else {
        1
    };
    let scout_cap = ((unvisited_count as f32 * 0.14 * profile.scout_target_ratio).ceil() as u32)
        .clamp(nas_min_scouts, max_scouts.max(nas_min_scouts));
    let colonizer_cap = if colonizable_count == 0 {
        0
    } else {
        ((colonizable_count as f32 * 0.50 * profile.colonizer_target_ratio).ceil() as u32).clamp(
            1,
            (10.0 * profile.colonizer_target_ratio).ceil().max(1.0) as u32
                + if colonizable_count > 20 {
                    large_bonus
                } else {
                    0
                },
        )
    };
    let freighter_cap = if view.owned_planets.len() >= 2 {
        let cols_u32 = view.owned_planets.len() as u32;
        let max_fr = if view.width >= 1800.0 && profile.difficulty >= AiDifficulty::Standard {
            cols_u32.clamp(36, 72)
        } else if view.width >= 1200.0 {
            if profile.difficulty >= AiDifficulty::Standard {
                cols_u32.clamp(30, 60)
            } else {
                22
            }
        } else if emp.race.prt == Prt::Ar {
            if cols_u32 >= 22 {
                22
            } else {
                18
            }
        } else if cols_u32 >= 22 {
            18
        } else {
            14
        };
        ((view.owned_planets.len() as f32 * 0.65 * profile.freighter_target_ratio).ceil() as u32)
            .clamp(1, max_fr)
    } else {
        0
    };

    let mut queued_scouts = 0u32;
    let mut queued_cols = 0u32;
    let mut queued_freights = 0u32;
    let mut queued_miners = 0u32;
    let mut queued_specialists = 0u32;
    let mut queued_sb_upgrades = 0u32;
    let mut queued_new_sbs = 0u32;
    let mut queued_warships = 0u32;
    let mut queued_bombers = 0u32;
    let owned_sb_count = view
        .owned_planets
        .iter()
        .filter(|p| p.starbase.is_some())
        .count();
    let mut queued_support = 0u32;
    let mut queued_tankers = 0u32;
    for op in &view.owned_planets {
        for it in &op.queue {
            match it.kind {
                QueueItemKind::Starbase(_) => {
                    if op.starbase.is_some() {
                        queued_sb_upgrades += it.count;
                    } else {
                        queued_new_sbs += it.count;
                    }
                }
                QueueItemKind::Ship(did) => {
                    if let Some(cd) = didx.get(did) {
                        let st = &cd.stats;
                        if cd.is_support_warship {
                            queued_support += it.count;
                        } else if st.can_colonize {
                            queued_cols += it.count;
                        } else if st.mining_rate > 0 {
                            queued_miners += it.count;
                        } else if !st.mine_layers.is_empty()
                            || st.terraform_rate > 0
                            || cd.is_dedicated_raider
                        {
                            queued_specialists += it.count;
                        } else if cd.is_bomber {
                            queued_bombers += it.count;
                        } else if st.is_armed() {
                            queued_warships += it.count;
                        } else if !st.is_armed() && st.cargo_capacity >= 50 {
                            queued_freights += it.count;
                        } else if !st.is_armed()
                            && st.fuel_capacity >= 700
                            && st.fuel_gen_per_year > 0
                        {
                            queued_tankers += it.count;
                        } else if cd.design.hull == HullId::Scout && !st.is_armed() {
                            queued_scouts += it.count;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let minelayers_owned: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|f| f.ships.iter())
        .filter(|(did, _)| {
            didx.get(**did)
                .is_some_and(|c| !c.stats.mine_layers.is_empty())
        })
        .map(|(_, &c)| c)
        .sum();
    let adjusters_owned: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|f| f.ships.iter())
        .filter(|(did, _)| didx.get(**did).is_some_and(|c| c.stats.terraform_rate > 0))
        .map(|(_, &c)| c)
        .sum();
    let raiders_owned: u32 = view
        .owned_fleets
        .iter()
        .flat_map(|f| f.ships.iter())
        .filter(|(did, _)| didx.get(**did).is_some_and(|c| c.is_dedicated_raider))
        .map(|(_, &c)| c)
        .sum();

    // Sort owned planets by resource power so top yards build fleet ships cleanly first.
    let under_packet_threat = profile.difficulty == AiDifficulty::Expert
        && (view
            .visible_packets
            .iter()
            .any(|pk| is_hostile_empire(view, pk.owner))
            || view
                .log_history
                .iter()
                .rev()
                .take(24)
                .any(|e| matches!(e.event, sim_core::state::TurnEvent::PacketStruckOwnPlanet { .. })));
    let mut incoming_pkt_by_planet: BTreeMap<PlanetId, u8> = BTreeMap::new();
    for pk in &view.visible_packets {
        if is_hostile_empire(view, pk.owner) {
            let entry = incoming_pkt_by_planet.entry(pk.dest_planet_id).or_insert(0);
            *entry = (*entry).max(pk.warp);
        }
    }
    let frontier_radius = if view.width >= 1200.0 {
        340.0f32
    } else {
        260.0f32
    };
    let frontier_r2 = frontier_radius * frontier_radius;
    let mut centroid_x = 0.0f32;
    let mut centroid_y = 0.0f32;
    if !view.owned_planets.is_empty() {
        for op in &view.owned_planets {
            centroid_x += op.x;
            centroid_y += op.y;
        }
        centroid_x /= view.owned_planets.len() as f32;
        centroid_y /= view.owned_planets.len() as f32;
    }
    let mut out_ids: Vec<(u32, PlanetId)> = view
        .owned_planets
        .iter()
        .map(|op| {
            (
                ((op.x - centroid_x).powi(2) + (op.y - centroid_y).powi(2)) as u32,
                op.id,
            )
        })
        .collect();
    out_ids.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let outer_frontier_ids: BTreeSet<PlanetId> =
        out_ids.into_iter().take(2).map(|(_, id)| id).collect();
    let is_frontier_col = |op: &Planet| -> bool {
        if op.is_homeworld || (view.year >= 2418 && outer_frontier_ids.contains(&op.id)) {
            return true;
        }
        view.planet_reports.iter().any(|pr| {
            pr.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| is_hostile_empire(view, o))
                && ((pr.x - op.x).powi(2) + (pr.y - op.y).powi(2)) <= frontier_r2
        }) || view.scanned_fleets.iter().any(|sf| {
            is_hostile_empire(view, sf.owner)
                && (!sf.ships_by_design.is_empty() || sf.estimated_mass >= 60)
                && ((sf.x - op.x).powi(2) + (sf.y - op.y).powi(2)) <= frontier_r2
        })
    };
    let mut sorted_planets: Vec<&Planet> = view.owned_planets.iter().collect();
    if emp.race.prt == Prt::Ar {
        sorted_planets.sort_by(|a, b| {
            b.population
                .cmp(&a.population)
                .then_with(|| b.surface.total().cmp(&a.surface.total()))
                .then_with(|| a.id.cmp(&b.id))
        });
    } else {
        sorted_planets.sort_by(|a, b| {
            b.factories
                .cmp(&a.factories)
                .then_with(|| b.population.cmp(&a.population))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    let starved_yards: u32 = view
        .owned_planets
        .iter()
        .filter(|op| {
            op.starbase.is_some()
                && (emp.race.prt != Prt::Ar || planet_has_unlimited_dock(op, emp))
                && op.surface.ironium < 120
        })
        .count() as u32;

    let ar_secondary_beam_id = if emp.race.prt == Prt::Ar {
        crate::ai::ar_secondary_beam_capital_id(emp, didx, warship_design_id)
    } else {
        None
    };

    for p in sorted_planets {
        if *micro_left == 0 {
            break;
        }
        let is_ar_col = emp.race.prt == Prt::Ar && p.is_orbital_colony;
        let max_dock_mass: Option<u32> = p
            .starbase
            .and_then(|sbid| emp.designs.iter().find(|d| d.id == sbid))
            .and_then(|sb_d| hull_spec(sb_d.hull).dock_capacity);
        let fits_dock = |did: DesignId| -> bool {
            max_dock_mass.is_none_or(|lim| {
                emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                    compute_design_stats_for_race(d, &emp.tech, &emp.race).mass <= lim
                })
            })
        };
        let ar_alt_warship_ready = |cur_did: DesignId| -> bool {
            [warship_design_id, ar_secondary_beam_id]
                .into_iter()
                .flatten()
                .any(|alt_id| {
                    alt_id != cur_did
                        && fits_dock(alt_id)
                        && didx.get(alt_id).is_some_and(|alt_cd| {
                            let mc = &alt_cd.stats.cost.minerals;
                            mc.ironium <= p.surface.ironium
                                && mc.boranium <= p.surface.boranium
                                && mc.germanium <= p.surface.germanium
                        })
                })
        };
        let ar_low_fe_swap_id = |cur_did: DesignId, rem_fe: u32| -> Option<DesignId> {
            [ar_secondary_beam_id, warship_design_id]
                .into_iter()
                .flatten()
                .filter_map(|alt_id| {
                    if alt_id == cur_did || !fits_dock(alt_id) {
                        return None;
                    }
                    let alt_cd = didx.get(alt_id)?;
                    let mc = &alt_cd.stats.cost.minerals;
                    if mc.ironium.saturating_mul(2) <= rem_fe
                        && mc.boranium <= p.surface.boranium
                        && mc.germanium <= p.surface.germanium
                    {
                        Some((mc.ironium, alt_id))
                    } else {
                        None
                    }
                })
                .min_by_key(|&(fe, id)| (fe, id))
                .map(|(_, id)| id)
        };
        let has_manual = p.queue.iter().any(|it| !it.kind.is_auto());
        let has_auto = p.queue.iter().any(|it| it.kind.is_auto());
        let (ar_warship_replan, ar_low_fe_swap, ar_trim_obsolete_batch) =
            if is_ar_col && profile.difficulty >= AiDifficulty::Standard {
                if let Some(it) = p.queue.first() {
                    if let QueueItemKind::Ship(did) = it.kind {
                        if let Some(cd) = didx.get(did).filter(|c| c.is_main_warship) {
                            let fe_cost = cd.stats.cost.minerals.ironium;
                            let rem_fe = fe_cost.saturating_sub(it.partial_paid.minerals.ironium);
                            let is_obsolete =
                                Some(did) != warship_design_id && Some(did) != ar_secondary_beam_id;
                            let alt_ready = ar_alt_warship_ready(did);
                            let fe_deadlocked = rem_fe > p.surface.ironium + 300
                                && it.partial_paid.minerals.ironium.saturating_mul(4) < fe_cost;
                            let replan = alt_ready
                                && ((it.partial_paid.resources == 0
                                    && (fe_cost > p.surface.ironium + 100 || is_obsolete))
                                    || (it.partial_paid.resources > 0 && fe_deadlocked));
                            let low_fe_swap = if !replan && fe_deadlocked {
                                ar_low_fe_swap_id(did, rem_fe)
                            } else {
                                None
                            };
                            let trim = !replan
                                && low_fe_swap.is_none()
                                && it.partial_paid.resources > 0
                                && it.count > 1
                                && is_obsolete
                                && alt_ready;
                            (replan, low_fe_swap, trim)
                        } else {
                            (false, None, false)
                        }
                    } else {
                        (false, None, false)
                    }
                } else {
                    (false, None, false)
                }
            } else {
                (false, None, false)
            };
        let stalled_ar_manual = is_ar_col
            && profile.difficulty >= AiDifficulty::Standard
            && (ar_warship_replan
                || p.queue.first().is_some_and(|it| {
                    if it.partial_paid.resources > 0 {
                        return false;
                    }
                    match it.kind {
                        QueueItemKind::Ship(did) => {
                            !fits_dock(did)
                                || emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                                    let cost =
                                        compute_design_stats_for_race(d, &emp.tech, &emp.race).cost;
                                    (cost.minerals.ironium > p.surface.ironium + 15
                                        && p.surface.ironium < 20)
                                        || (cost.minerals.boranium > p.surface.boranium + 15
                                            && p.surface.boranium < 15)
                                })
                        }
                        QueueItemKind::Starbase(sbid) => {
                            if let (Some(cur_id), Some(bd)) =
                                (p.starbase, emp.designs.iter().find(|d| d.id == sbid))
                            {
                                let cur_d = emp.designs.iter().find(|d| d.id == cur_id);
                                let up = sim_core::rules::starbase_upgrade_cost_for_race(
                                    cur_d, bd, &emp.tech, &emp.race,
                                );
                                up.minerals.boranium > p.surface.boranium
                                    || up.minerals.ironium > p.surface.ironium
                                    || up.minerals.germanium > p.surface.germanium
                            } else {
                                false
                            }
                        }
                        QueueItemKind::MineralAlchemy => p.queue.len() == 1,
                        QueueItemKind::PacketIronium
                        | QueueItemKind::PacketBoranium
                        | QueueItemKind::PacketGermanium
                        | QueueItemKind::PacketMixed => p.packet_dest.is_none(),
                        _ => false,
                    }
                }));
        // Preserve in-progress manual work so we never wipe partial_paid or churn queues every turn,
        // except unpayable 0-progress Ar orders deadlocked on missing SpaceDock capacity or Fe/Bo,
        // or Expert colonies urgently preempting to build a PacketCatcher against incoming packets.
        let incoming_pkt_warp = if profile.difficulty == AiDifficulty::Expert {
            incoming_pkt_by_planet.get(&p.id).copied().unwrap_or(0)
        } else {
            0
        };
        let cur_sb_driver = p
            .starbase
            .and_then(|sbid| emp.designs.iter().find(|d| d.id == sbid))
            .map(|sd| compute_design_stats_for_race(sd, &emp.tech, &emp.race).driver_warp)
            .unwrap_or(0);
        let need_urgent_pkt_preempt = profile.difficulty == AiDifficulty::Expert
            && incoming_pkt_warp > cur_sb_driver
            && !is_ar_col
            && p.queue.first().is_some_and(|it| {
                !(it.partial_paid.resources > 0 && matches!(it.kind, QueueItemKind::Starbase(_)))
            })
            && !p.queue.iter().any(|it| {
                matches!(it.kind, QueueItemKind::Starbase(sbid) if emp.designs.iter().find(|d| d.id == sbid).is_some_and(|sd| compute_design_stats_for_race(sd, &emp.tech, &emp.race).driver_warp > cur_sb_driver))
            });
        let mine_cap =
            ((p.population as u64 * emp.race.mine_operable as u64) / 10_000).max(1) as u32;
        let fac_cap =
            ((p.population as u64 * emp.race.factory_operable as u64) / 10_000).max(1) as u32;
        let fac_ready =
            is_ar_col || p.factories >= fac_cap.min(12) || (p.factories >= 8 && view.year >= 2404);
        let p_res_est = planet_gross_resources(p, emp);

        let alch_cost = sim_core::rules::alchemy_cost_for_race(&emp.race)
            .resources
            .max(1);
        let res_pct = orders.research_pct.unwrap_or(emp.research_pct).min(100) as u32;
        let avail_prod_res = (p_res_est * (100 - res_pct)) / 100;
        let alch_batch = if emp.race.has_lrt(Lrt::Ma) {
            ((avail_prod_res * 60 / 100) / alch_cost).clamp(1, 20)
        } else {
            ((avail_prod_res * 30 / 100) / alch_cost).clamp(1, 4)
        };

        // Unblock high-output non-AR shipyards deadlocked on missing Fe/Bo/Ge, and gently unblock
        // AR shipyards ONLY when a ship/SB is literally at 0 surface minerals (avoiding 100-res Alchemy
        // draining AR's Research spill). Lower HE factory threshold (45) so 500k-cap HE yards unblock.
        let fac_min = if emp.race.prt == Prt::He { 45 } else { 80 };
        let stalled_ship_or_sb_needs_alch = profile.difficulty >= AiDifficulty::Standard
            && p.starbase.is_some()
            && if is_ar_col {
                avail_prod_res >= alch_cost.saturating_mul(3)
            } else {
                p.factories >= fac_min && avail_prod_res >= alch_cost.saturating_mul(2)
            }
            && p.queue.first().is_some_and(|it| {
                let c_mins = match it.kind {
                    QueueItemKind::Ship(did) => didx.get(did).map(|cd| cd.stats.cost.minerals),
                    QueueItemKind::Starbase(did) => didx.get(did).map(|cd| {
                        let old_d = p.starbase.and_then(|oid| didx.get(oid).map(|oc| oc.design));
                        starbase_upgrade_cost_for_race(old_d, cd.design, &emp.tech, &emp.race)
                            .minerals
                    }),
                    _ => None,
                };
                c_mins.is_some_and(|c| {
                    let rem_fe = c.ironium.saturating_sub(it.partial_paid.minerals.ironium);
                    let rem_bo = c.boranium.saturating_sub(it.partial_paid.minerals.boranium);
                    let rem_ge = c
                        .germanium
                        .saturating_sub(it.partial_paid.minerals.germanium);
                    if is_ar_col {
                        if emp.race.has_lrt(Lrt::Ma) && planet_has_unlimited_dock(p, emp) {
                            (rem_fe > p.surface.ironium && p.surface.ironium < 120)
                                || (rem_bo > p.surface.boranium && p.surface.boranium < 35)
                                || (rem_ge > p.surface.germanium && p.surface.germanium < 35)
                        } else {
                            (rem_fe > 0 && p.surface.ironium == 0)
                                || (rem_bo > 0 && p.surface.boranium == 0)
                                || (rem_ge > 0 && p.surface.germanium == 0)
                        }
                    } else {
                        (rem_ge > p.surface.germanium && p.surface.germanium < 20)
                            || (rem_fe > p.surface.ironium && p.surface.ironium < 20)
                            || (rem_bo > p.surface.boranium && p.surface.boranium < 20)
                    }
                })
            });
        if has_manual && ar_trim_obsolete_batch && !need_urgent_pkt_preempt {
            let mut updated = p.queue.clone();
            updated[0].count = 1;
            orders.planet_queues.insert(p.id, updated);
            *micro_left = micro_left.saturating_sub(1);
            continue;
        }
        if let Some(swap_id) = ar_low_fe_swap.filter(|_| has_manual && !need_urgent_pkt_preempt) {
            let mut updated = p.queue.clone();
            updated[0] = BuildQueueItem::new(QueueItemKind::Ship(swap_id), 1);
            if p.surface.ironium == 0 && avail_prod_res >= alch_cost.saturating_mul(3) {
                let mint_cnt = if emp.race.has_lrt(Lrt::Ma) {
                    ((avail_prod_res * 65 / 100) / alch_cost).clamp(2, 24)
                } else {
                    ((avail_prod_res * 20 / 100) / alch_cost).clamp(1, 3)
                };
                updated.insert(
                    0,
                    BuildQueueItem::new(QueueItemKind::MineralAlchemy, mint_cnt),
                );
            }
            orders.planet_queues.insert(p.id, updated);
            *micro_left = micro_left.saturating_sub(1);
            continue;
        }
        if has_manual
            && stalled_ship_or_sb_needs_alch
            && !need_urgent_pkt_preempt
            && !ar_warship_replan
        {
            let mut updated = p.queue.clone();
            let mint_cnt = if is_ar_col {
                if emp.race.has_lrt(Lrt::Ma) {
                    ((avail_prod_res * 65 / 100) / alch_cost).clamp(2, 24)
                } else {
                    ((avail_prod_res * 20 / 100) / alch_cost).clamp(1, 3)
                }
            } else {
                ((avail_prod_res * 60 / 100) / alch_cost).clamp(1, 10)
            };
            updated.insert(
                0,
                BuildQueueItem::new(QueueItemKind::MineralAlchemy, mint_cnt),
            );
            orders.planet_queues.insert(p.id, updated);
            *micro_left = micro_left.saturating_sub(1);
            continue;
        }
        if has_manual && !stalled_ar_manual && !need_urgent_pkt_preempt {
            continue;
        }

        let mut manual: Vec<BuildQueueItem> = Vec::new();
        if !is_ar_col {
            if (emp.race.has_lrt(Lrt::Ma) && p.surface.germanium < 12 && p.factories >= 6)
                || (profile.difficulty >= AiDifficulty::Standard
                    && p.starbase.is_some()
                    && p.factories >= 120
                    && p.surface.germanium < 25
                    && avail_prod_res >= alch_cost.saturating_mul(2))
            {
                let cnt = if emp.race.has_lrt(Lrt::Ma) {
                    1
                } else {
                    ((avail_prod_res * 40 / 100) / alch_cost).clamp(1, 6)
                };
                manual.push(BuildQueueItem::new(QueueItemKind::MineralAlchemy, cnt));
            }
            if !p.has_scanner && p.population >= 30_000 && p.surface.germanium >= 70 {
                manual.push(BuildQueueItem::new(QueueItemKind::Scanner, 1));
            }
        } else if inv.raw_miners < 2
            && (emp.race.has_lrt(Lrt::Ma)
                || (emp.tech.electronics >= 1 && emp.tech.construction >= 2))
            && (p.surface.ironium < 60 || p.surface.germanium < 25)
        {
            let ma_cnt = ((avail_prod_res * 35 / 100) / alch_cost).clamp(1, 8);
            manual.push(BuildQueueItem::new(QueueItemKind::MineralAlchemy, ma_cnt));
        }
        let best_miner_rate: u32 = emp
            .designs
            .iter()
            .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate)
            .max()
            .unwrap_or(0);
        let planet_miner_id = if is_ar_col {
            emp.designs
                .iter()
                .filter(|d| {
                    let mr = compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate;
                    mr > 0
                        && (best_miner_rate < 40 || mr * 10 >= best_miner_rate * 9)
                        && fits_dock(d.id)
                })
                .max_by_key(|d| {
                    let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                    (
                        st.mining_rate * 100 / st.cost.minerals.ironium.max(1),
                        st.mining_rate,
                    )
                })
                .or_else(|| {
                    emp.designs
                        .iter()
                        .filter(|d| {
                            let mr =
                                compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate;
                            mr > 0
                                && (best_miner_rate < 40 || mr * 2 >= best_miner_rate)
                                && fits_dock(d.id)
                        })
                        .max_by_key(|d| {
                            compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate
                        })
                })
                .map(|d| d.id)
        } else {
            emp.designs
                .iter()
                .filter(|d| {
                    let mr = compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate;
                    mr > 0 && (best_miner_rate < 40 || mr * 2 >= best_miner_rate) && fits_dock(d.id)
                })
                .max_by_key(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate)
                .map(|d| d.id)
        };
        let planet_freighter_id = emp
            .designs
            .iter()
            .filter(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50 && fits_dock(d.id)
            })
            .max_by_key(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).cargo_capacity)
            .map(|d| d.id)
            .or(freighter_design_id);

        let mut resolved_sb_upgrade_id = None;
        let frontier = is_frontier_col(p);
        let pkt_catcher_target_id = if profile.difficulty == AiDifficulty::Expert
            && incoming_pkt_warp > cur_sb_driver
            && !is_ar_col
        {
            if p.starbase.is_none() {
                catcher_sb_id.or(light_sb_id)
            } else {
                light_sb_id
            }
        } else {
            None
        };
        let needs_sb_upgrade = if let Some(pkt_sb_id) =
            pkt_catcher_target_id.filter(|_| p.starbase.is_some())
        {
            let pkt_ok = emp
                .designs
                .iter()
                .find(|d| d.id == pkt_sb_id)
                .is_some_and(|bd| {
                    let cur_d = p
                        .starbase
                        .and_then(|cid| emp.designs.iter().find(|d| d.id == cid));
                    let up_cost = sim_core::rules::starbase_upgrade_cost_for_race(
                        cur_d, bd, &emp.tech, &emp.race,
                    );
                    p.surface.ironium >= up_cost.minerals.ironium
                        && p.surface.boranium >= up_cost.minerals.boranium
                        && p.surface.germanium >= up_cost.minerals.germanium
                });
            if pkt_ok && queued_sb_upgrades < 2 {
                resolved_sb_upgrade_id = Some(pkt_sb_id);
                true
            } else {
                false
            }
        } else if let (Some(cur_id), Some(cur_d)) = (
            p.starbase,
            p.starbase
                .and_then(|cid| emp.designs.iter().find(|d| d.id == cid)),
        ) {
            let cur_hs = hull_spec(cur_d.hull);
            let cur_st = compute_design_stats_for_race(cur_d, &emp.tech, &emp.race);
            let max_sb_up = if is_ar_col {
                10
            } else if under_packet_threat || (emp.race.prt == Prt::Is && threats.enemy_has_cloak) {
                2
            } else {
                1
            };

            let target_sb_id = if is_ar_col {
                if cur_hs.dock_capacity.is_some() {
                    crate::ai_t2::pick_starbase_id_for_role(
                        emp,
                        crate::ai_t2::StarbaseRole::LightHub,
                        Some(HullId::OrbitalStarbase),
                    )
                    .or(light_sb_id)
                } else if cur_d.hull == HullId::OrbitalStarbase
                    || cur_d.hull == HullId::UltraStation
                {
                    let cur_cap = sim_core::rules::planet_max_pop(p, emp).max(1);
                    let hab_up_pct = profile.tuning.ar_habitat_up_pct.unwrap_or(30).clamp(15, 90);
                    let need_habitat_up = p.population * 100 >= cur_cap * hab_up_pct;
                    let fort_pop_min = profile.tuning.ar_sb_fortress_pop_min.unwrap_or(650_000);
                    let big_hull = if emp.tech.construction >= 17 {
                        Some(HullId::DeathStar)
                    } else if emp.tech.construction >= 12 {
                        Some(HullId::UltraStation)
                    } else {
                        None
                    };
                    if need_habitat_up {
                        big_hull
                            .filter(|&bh| bh != cur_d.hull)
                            .and_then(|bh| {
                                crate::ai_t2::pick_starbase_id_for_role(
                                    emp,
                                    crate::ai_t2::StarbaseRole::LightHub,
                                    Some(bh),
                                )
                            })
                            .or(if p.is_homeworld || (frontier && p.population >= 250_000) {
                                fortress_sb_id
                            } else {
                                light_sb_id
                            })
                    } else if p.is_homeworld
                        || (frontier && p.population >= 250_000)
                        || p.population >= fort_pop_min
                    {
                        fortress_sb_id
                    } else {
                        light_sb_id
                    }
                } else if p.is_homeworld
                    || (frontier && p.population >= 250_000)
                    || p.population >= profile.tuning.ar_sb_fortress_pop_min.unwrap_or(650_000)
                {
                    fortress_sb_id
                } else {
                    light_sb_id
                }
            } else if frontier || p.is_homeworld {
                let allow_ultra = cur_d.hull != HullId::OrbitalStarbase
                    || match emp.race.prt {
                        Prt::It => {
                            view.year >= 2495
                                && inv.warships >= 50
                                && (p.is_homeworld || p.factories >= 180)
                        }
                        Prt::Pp => {
                            p.surface.ironium >= 240 && (p.is_homeworld || p.population >= 300_000)
                        }
                        _ => true,
                    };
                if allow_ultra {
                    fortress_sb_id
                } else {
                    let orb_fort_id = crate::ai_t2::pick_starbase_id_for_role(
                        emp,
                        crate::ai_t2::StarbaseRole::Fortress,
                        Some(HullId::OrbitalStarbase),
                    );
                    let orb_fort_latest =
                        orb_fort_id
                            .and_then(|oid| didx.get(oid))
                            .is_some_and(|ocd| {
                                light_sb_id.and_then(|lid| didx.get(lid)).is_none_or(|lcd| {
                                    ocd.stats.driver_warp >= lcd.stats.driver_warp
                                        && ocd.stats.stargate_range >= lcd.stats.stargate_range
                                        && ocd.stats.stargate_mass >= lcd.stats.stargate_mass
                                })
                            });
                    if orb_fort_latest {
                        orb_fort_id.or(light_sb_id)
                    } else {
                        light_sb_id
                    }
                }
            } else {
                light_sb_id
            };

            let check_upgrade = |bd: &sim_core::state::ShipDesign| {
                let best_hs = hull_spec(bd.hull);
                // Never downgrade an unlimited-dock OrbitalStarbase to dock-capped SpaceDock.
                if cur_hs.dock_capacity.is_none() && best_hs.dock_capacity.is_some() {
                    return false;
                }
                let best_st = compute_design_stats_for_race(bd, &emp.tech, &emp.race);
                let up_cost = sim_core::rules::starbase_upgrade_cost_for_race(
                    Some(cur_d),
                    bd,
                    &emp.tech,
                    &emp.race,
                );
                let minerals_ready = p.surface.ironium >= up_cost.minerals.ironium
                    && p.surface.boranium >= up_cost.minerals.boranium
                    && p.surface.germanium >= up_cost.minerals.germanium;
                let catcher_fort_hold = cur_d.hull == HullId::OrbitalFort
                    && cur_st.driver_warp > 0
                    && !is_ar_col
                    && p.factories < 28;
                let urgent_dock = !catcher_fort_hold
                    && (cur_hs.dock_capacity == Some(0)
                        || (cur_hs.dock_capacity.is_some() && best_hs.dock_capacity.is_none()));
                let hub_fac_min = if profile.difficulty == AiDifficulty::Expert {
                    28
                } else {
                    35
                };
                let ar_hab_pct = profile.tuning.ar_habitat_up_pct.unwrap_or(30).clamp(15, 90);
                let ar_pop_upgrade = is_ar_col
                    && best_hs.req_construction > cur_hs.req_construction
                    && p.population * 100
                        >= sim_core::rules::planet_max_pop(p, emp).max(1) * ar_hab_pct;
                let affordable_res = if is_ar_col {
                    if urgent_dock || ar_pop_upgrade {
                        up_cost.resources <= p_res_est.saturating_mul(16).max(650)
                    } else {
                        up_cost.resources <= p_res_est.saturating_mul(8).max(450)
                    }
                } else {
                    up_cost.resources <= p_res_est.saturating_mul(6).max(200)
                };
                let prt_driver_upgrade = (emp.race.prt == Prt::Pp
                    || (is_ar_col
                        && planet_has_unlimited_dock(p, emp)
                        && cur_st.driver_warp == 0
                        && cur_d.hull == bd.hull))
                    && best_st.driver_warp > cur_st.driver_warp;
                let prt_gate_upgrade = matches!(emp.race.prt, Prt::It | Prt::Ar)
                    && (best_st.stargate_range > cur_st.stargate_range
                        || (best_st.stargate_mass >= 10_000 && cur_st.stargate_mass < 10_000));
                let packet_catcher_upgrade =
                    under_packet_threat && best_st.driver_warp > cur_st.driver_warp;
                let tachyon_sb_upgrade = emp.race.prt == Prt::Is
                    && threats.enemy_has_cloak
                    && best_st.tachyon_detectors > cur_st.tachyon_detectors;
                let rich_surplus = p.surface.ironium >= up_cost.minerals.ironium * 3 / 2
                    && p.surface.boranium >= up_cost.minerals.boranium * 3 / 2
                    && p.surface.germanium >= up_cost.minerals.germanium * 3 / 2;
                let best_max_rng = best_st.weapons.iter().map(|w| w.range).max().unwrap_or(0);
                let cur_max_rng = cur_st.weapons.iter().map(|w| w.range).max().unwrap_or(0);
                let ar_modernize_sb = is_ar_col
                    && (best_st.shields >= cur_st.shields.saturating_mul(2).max(1)
                        || best_max_rng >= cur_max_rng.saturating_add(2));
                let flagship_upgrade = (best_st.cost.resources > cur_st.cost.resources
                    || ar_modernize_sb)
                    && (frontier || p.is_homeworld || rich_surplus || ar_modernize_sb)
                    && ((p.is_homeworld
                        || (is_ar_col && p.population >= 250_000)
                        || p.factories >= hub_fac_min)
                        && (inv.warships >= 8 || best_st.is_armed() && !cur_st.is_armed()));
                minerals_ready
                    && affordable_res
                    && (urgent_dock
                        || ar_pop_upgrade
                        || prt_driver_upgrade
                        || prt_gate_upgrade
                        || packet_catcher_upgrade
                        || tachyon_sb_upgrade
                        || flagship_upgrade)
            };

            let ar_unlim_now = view
                .owned_planets
                .iter()
                .filter(|op| planet_has_unlimited_dock(op, emp))
                .count();
            let default_unlim_target = if inv.warships < 20 && view.year < 2450 {
                4
            } else {
                (view.owned_planets.len() as u32 / 2).clamp(10, 48) as usize
            };
            let ar_unlim_target = profile
                .tuning
                .ar_unlim_sb_target
                .unwrap_or(default_unlim_target)
                .clamp(2, 64);
            let ar_sb_expansion_ok = !is_ar_col
                || if cur_hs.dock_capacity.is_some() {
                    ar_unlim_now < ar_unlim_target
                        || inv.warships >= 24
                        || p.population >= 100_000
                        || view.year >= 2465
                } else {
                    inv.warships >= 20
                        || p.population >= 200_000
                        || p.is_homeworld
                        || view.year >= 2455
                };
            let try_arm_ar_fort = || -> Option<DesignId> {
                if !(is_ar_col
                    && profile.difficulty >= AiDifficulty::Hard
                    && (rush_alarm || !crate::ai_t2::hull_unlocked(emp, HullId::OrbitalStarbase))
                    && cur_d.hull == HullId::OrbitalFort
                    && !cur_st.is_armed())
                {
                    return None;
                }
                armed_dock_id
                    .filter(|&aid| aid != cur_id)
                    .and_then(|aid| emp.designs.iter().find(|d| d.id == aid))
                    .and_then(|ad| {
                        let up = sim_core::rules::starbase_upgrade_cost_for_race(
                            Some(cur_d),
                            ad,
                            &emp.tech,
                            &emp.race,
                        );
                        (p.surface.ironium >= up.minerals.ironium
                            && p.surface.boranium >= up.minerals.boranium
                            && p.surface.germanium >= up.minerals.germanium)
                            .then_some(ad.id)
                    })
            };
            let ar_has_catcher_hub = is_ar_col
                && view.owned_planets.iter().any(|op| {
                    planet_has_unlimited_dock(op, emp)
                        && op
                            .starbase
                            .and_then(|sbid| didx.get(sbid))
                            .is_some_and(|c| c.stats.driver_warp > 0)
                });
            let try_refit_ar_packet_spoke = || -> Option<DesignId> {
                if !(is_ar_col
                    && profile.difficulty >= AiDifficulty::Hard
                    && inv.raw_miners >= 1
                    && ar_has_catcher_hub
                    && cur_d.hull == HullId::OrbitalFort
                    && cur_st.driver_warp == 0
                    && !cur_st.is_armed()
                    && !rush_alarm
                    && ((p.surface.germanium < 165 && p.surface.ironium >= 115)
                        || (p.population < 120_000
                            && (p.surface.ironium >= 220 || p.surface.boranium >= 350))))
                {
                    return None;
                }
                catcher_sb_id
                    .filter(|&cid| cid != cur_id)
                    .and_then(|cid| emp.designs.iter().find(|d| d.id == cid))
                    .and_then(|cd| {
                        let up = sim_core::rules::starbase_upgrade_cost_for_race(
                            Some(cur_d),
                            cd,
                            &emp.tech,
                            &emp.race,
                        );
                        (p.surface.ironium >= up.minerals.ironium
                            && p.surface.boranium >= up.minerals.boranium
                            && p.surface.germanium >= up.minerals.germanium)
                            .then_some(cd.id)
                    })
            };
            if queued_sb_upgrades < max_sb_up
                && ar_sb_expansion_ok
                && (!is_ar_col || inv.raw_miners >= 1 || p.surface.ironium >= 80)
                && (is_ar_col || p.factories >= 18 || (under_packet_threat && p.factories >= 12))
            {
                let primary_ok = target_sb_id
                    .filter(|&bid| bid != cur_id)
                    .and_then(|bid| emp.designs.iter().find(|d| d.id == bid))
                    .is_some_and(|bd| {
                        if check_upgrade(bd) {
                            resolved_sb_upgrade_id = Some(bd.id);
                            true
                        } else {
                            false
                        }
                    });
                if primary_ok {
                    true
                } else if let Some(ad_id) = try_arm_ar_fort() {
                    resolved_sb_upgrade_id = Some(ad_id);
                    true
                } else if let Some(pk_id) = try_refit_ar_packet_spoke() {
                    resolved_sb_upgrade_id = Some(pk_id);
                    true
                } else if !is_ar_col
                    && light_sb_id.is_some_and(|lid| lid != cur_id && Some(lid) != target_sb_id)
                {
                    light_sb_id
                        .and_then(|lid| emp.designs.iter().find(|d| d.id == lid))
                        .is_some_and(|ld| {
                            let cur_wpns: u32 = cur_st.weapons.iter().map(|w| w.count).sum();
                            let ld_st = compute_design_stats_for_race(ld, &emp.tech, &emp.race);
                            let ld_wpns: u32 = ld_st.weapons.iter().map(|w| w.count).sum();
                            let utility_upgrade = (emp.race.prt == Prt::Is
                                && threats.enemy_has_cloak
                                && ld_st.tachyon_detectors > cur_st.tachyon_detectors)
                                || (emp.race.prt == Prt::Pp
                                    && ld_st.driver_warp > cur_st.driver_warp)
                                || (emp.race.prt == Prt::It
                                    && (ld_st.stargate_range > cur_st.stargate_range
                                        || (ld_st.stargate_mass >= 10_000
                                            && cur_st.stargate_mass < 10_000)))
                                || (under_packet_threat && ld_st.driver_warp > cur_st.driver_warp);
                            if cur_wpns <= ld_wpns.saturating_add(4)
                                && utility_upgrade
                                && check_upgrade(ld)
                            {
                                resolved_sb_upgrade_id = Some(ld.id);
                                true
                            } else {
                                false
                            }
                        })
                } else {
                    false
                }
            } else if queued_sb_upgrades < max_sb_up {
                if let Some(ad_id) = try_arm_ar_fort() {
                    resolved_sb_upgrade_id = Some(ad_id);
                    true
                } else if let Some(pk_id) = try_refit_ar_packet_spoke() {
                    resolved_sb_upgrade_id = Some(pk_id);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if needs_sb_upgrade {
            queued_sb_upgrades += 1;
        }
        let mut selected_new_sb_id = light_sb_id.or(starbase_design_id);
        let queue_new_sb = if p.starbase.is_none() {
            if is_ar_col {
                true
            } else if let Some(cid) = pkt_catcher_target_id {
                let c_ok = emp.designs.iter().find(|d| d.id == cid).is_some_and(|bd| {
                    let c = sim_core::rules::starbase_upgrade_cost_for_race(
                        None, bd, &emp.tech, &emp.race,
                    );
                    p.surface.ironium >= c.minerals.ironium
                        && p.surface.boranium >= c.minerals.boranium
                        && p.surface.germanium >= c.minerals.germanium
                });
                if c_ok {
                    selected_new_sb_id = Some(cid);
                    true
                } else {
                    false
                }
            } else if p.factories >= 10 || p.population >= 45_000 {
                if profile.difficulty >= AiDifficulty::Standard {
                    let sb_cost = selected_new_sb_id
                        .and_then(|sbid| emp.designs.iter().find(|d| d.id == sbid))
                        .map(|bd| {
                            sim_core::rules::starbase_upgrade_cost_for_race(
                                None, bd, &emp.tech, &emp.race,
                            )
                        });
                    let ge_save_up = profile.difficulty == AiDifficulty::Expert
                        && p.factories >= 24
                        && sb_cost.as_ref().is_some_and(|c| {
                            p.surface.ironium >= c.minerals.ironium
                                && p.surface.boranium >= c.minerals.boranium
                                && p.surface.germanium >= c.minerals.germanium / 2
                                && c.resources <= p_res_est.saturating_mul(6).max(200)
                        });
                    let minerals_ready = ge_save_up
                        || sb_cost.as_ref().is_some_and(|c| {
                            p.surface.ironium >= c.minerals.ironium
                                && p.surface.boranium >= c.minerals.boranium
                                && p.surface.germanium >= c.minerals.germanium
                        });
                    let fac_thresh = if profile.difficulty == AiDifficulty::Expert {
                        if emp.race.prt == Prt::He && owned_sb_count >= 8 {
                            96
                        } else {
                            18
                        }
                    } else {
                        22
                    };
                    let eco_ready = sb_cost.as_ref().is_some_and(|c| {
                        p.is_homeworld
                            || owned_sb_count == 0
                            || p.factories >= fac_thresh
                            || (emp.race.prt != Prt::He && p.population >= 75_000)
                            || (emp.race.prt == Prt::He && p.population >= 130_000)
                            || (p.factories >= 14
                                && (emp.race.prt != Prt::He || owned_sb_count < 8)
                                && c.resources <= p.factories * 8)
                    });
                    let new_sb_cap = if view.year < 2415 {
                        1
                    } else if view.year < 2425 {
                        2
                    } else {
                        (view.owned_planets.len() as u32 / 6).clamp(2, 10)
                    };
                    let he_total_sbs = owned_sb_count as u32 + queued_new_sbs;
                    let he_sb_soft_cap = if view.year < 2465 {
                        9
                    } else {
                        ((view.owned_planets.len() as u32) / 5).clamp(10, 15)
                    };
                    let he_sb_saturated = emp.race.prt == Prt::He
                        && he_total_sbs >= he_sb_soft_cap
                        && (p.factories < 180 || (he_total_sbs >= 15 && !frontier));
                    let mines_starved = p.mines < mine_cap
                        && (p.surface.ironium == 0
                            || (emp.race.prt == Prt::Wm
                                && p.mines < 15
                                && p.surface.germanium < 35));
                    !he_sb_saturated
                        && !mines_starved
                        && minerals_ready
                        && eco_ready
                        && queued_new_sbs < new_sb_cap
                } else {
                    true
                }
            } else {
                false
            }
        } else {
            false
        };
        if queue_new_sb || needs_sb_upgrade {
            if let Some(sbid) = if needs_sb_upgrade {
                resolved_sb_upgrade_id
                    .or(light_sb_id)
                    .or(starbase_design_id)
            } else {
                selected_new_sb_id
            } {
                manual.push(BuildQueueItem::new(QueueItemKind::Starbase(sbid), 1));
                if queue_new_sb {
                    queued_new_sbs += 1;
                }
            }
        } else if p.starbase.is_some() {
            let ar_yard_ready = !is_ar_col
                || p.is_homeworld
                || p.population >= 12_000
                || view.owned_planets.len() <= 2;
            let miner_scale = profile
                .tuning
                .ar_miner_scale_pct
                .unwrap_or(70)
                .clamp(40, 200);
            let ar_miner_max_base = if view.width >= 1000.0 { 52 } else { 36 };
            let ar_miner_target = {
                let base_t = if best_miner_rate >= 100 {
                    ((view.owned_planets.len() as u32 * 2) / 3 + 4).clamp(8, ar_miner_max_base)
                } else {
                    (view.owned_planets.len() as u32 / 2 + 3).clamp(6, 18)
                };
                ((base_t * miner_scale + 50) / 100).max(2)
            };
            let ar_unlim_sbs_est = view
                .owned_planets
                .iter()
                .filter(|op| planet_has_unlimited_dock(op, emp))
                .count() as u32;
            let sb_col_cap = if is_ar_col {
                (ar_unlim_sbs_est * 2 + 4)
                    .min(colonizer_cap)
                    .min(if view.year >= 2450 { 8 } else { 12 })
            } else if profile.difficulty >= AiDifficulty::Standard {
                (owned_sb_count as u32 * 3 + 2).min(colonizer_cap)
            } else {
                colonizer_cap
            };
            let need_first_fr = profile.difficulty >= AiDifficulty::Standard
                && view.owned_planets.len() >= 2
                && inv.freighters + queued_freights == 0
                && planet_freighter_id.is_some_and(fits_dock)
                && (fac_ready || (is_ar_col && (inv.raw_miners >= 1 || planet_miner_id.is_none())));
            let need_garrison = profile.difficulty >= AiDifficulty::Standard
                && inv.warships + queued_warships < 3
                && (view.year >= 2414 || rush_alarm || owned_sb_count >= 2)
                && ((is_ar_col && p.population >= 50_000) || (!is_ar_col && p.factories >= 16))
                && warship_design_id.is_some_and(fits_dock)
                && (rush_alarm
                    || inv.colony_ships + queued_cols >= if is_ar_col { 2 } else { 1 }
                    || colonizer_cap == 0);
            let skip_for_mines = profile.difficulty >= AiDifficulty::Standard
                && !is_ar_col
                && p.mines < mine_cap
                && (p.surface.ironium == 0
                    || (emp.race.prt == Prt::Wm && p.mines < 15 && p.surface.germanium < 35));
            let ship_minerals_ok = |did: DesignId| -> bool {
                emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                    let c = compute_design_stats_for_race(d, &emp.tech, &emp.race).cost;
                    p.surface.ironium >= c.minerals.ironium
                        && p.surface.boranium >= c.minerals.boranium
                        && p.surface.germanium >= c.minerals.germanium
                })
            };
            let ar_or_any_minerals_ok = |did: DesignId| !is_ar_col || ship_minerals_ok(did);
            let early_ar_miners = {
                let base_m = if best_miner_rate >= 100 {
                    (view.owned_planets.len() as u32 / 3 + 3).clamp(5, 10)
                } else {
                    (view.owned_planets.len() as u32 / 3 + 2).clamp(3, 8)
                };
                ((base_m * miner_scale + 50) / 100).max(2)
            };
            let ar_miner_cost_res = if is_ar_col {
                planet_miner_id
                    .and_then(|id| didx.get(id))
                    .map(|c| c.stats.cost.resources)
                    .unwrap_or(0)
            } else {
                0
            };
            let ar_miner_is_heavy = is_ar_col && ar_miner_cost_res >= 500;
            let ar_has_mature_hub = is_ar_col
                && view.owned_planets.iter().any(|op| {
                    planet_has_unlimited_dock(op, emp)
                        && (op.is_homeworld
                            || op.population >= 250_000
                            || planet_gross_resources(op, emp) >= 120)
                });
            let ar_heavy_miner_yard_ok = !ar_miner_is_heavy
                || !ar_has_mature_hub
                || p.is_homeworld
                || p.population >= 250_000
                || p_res_est >= 120;
            let miner_concurrent_cap = if is_ar_col {
                if ar_miner_is_heavy && inv.raw_miners >= 5 {
                    if rush_alarm || (view.year >= 2460 && inv.warships < 35) {
                        1
                    } else if view.width >= 1000.0 && ar_unlim_sbs_est >= 14 {
                        3
                    } else {
                        2
                    }
                } else if inv.miners < early_ar_miners {
                    4
                } else {
                    3
                }
            } else {
                1
            };
            let ar_unlim_sbs = view
                .owned_planets
                .iter()
                .filter(|op| {
                    op.starbase.is_some_and(|sbid| {
                        emp.designs
                            .iter()
                            .find(|d| d.id == sbid)
                            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_none())
                    })
                })
                .count() as u32;
            let ar_col_hold_for_unlim_sb = is_ar_col
                && p.starbase.is_some_and(|sbid| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == sbid)
                        .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_some())
                })
                && crate::ai_t2::hull_unlocked(emp, HullId::OrbitalStarbase)
                && p.surface.germanium >= 135
                && p.surface.ironium >= 90
                && !rush_alarm;
            let ar_wf_min_sbs = profile
                .tuning
                .ar_warship_first_min_sbs
                .unwrap_or(1)
                .clamp(1, 8);
            let ar_wf_min_fr = profile
                .tuning
                .ar_warship_first_min_fr
                .unwrap_or(5)
                .clamp(1, 10);
            let ar_wf_cap = profile
                .tuning
                .ar_warship_first_cap
                .unwrap_or(12)
                .clamp(6, 60);
            let ar_need_warships_first = is_ar_col
                && (ar_unlim_sbs >= ar_wf_min_sbs || rush_alarm)
                && inv.raw_miners >= 4
                && inv.warships < ar_wf_cap
                && inv.freighters >= ar_wf_min_fr;
            let ar_early_fr_cap = profile
                .tuning
                .ar_early_freighter_cap
                .unwrap_or(6)
                .clamp(1, 14);
            let early_ar_freighters =
                ((view.owned_planets.len() as u32) / 3).clamp(2, ar_early_fr_cap.max(2));
            let qj5_scout_ok = has_lr_scout_design || inv.raw_scouts + queued_scouts < 5;
            let has_recon_scout_design = didx.iter().any(|c| {
                c.design.hull == HullId::Scout
                    && !c.stats.is_armed()
                    && c.stats.scanner_range >= 40.0
                    && c.stats.fuel_capacity >= 200
            });
            let mut recon_scouts_owned: u32 = view
                .owned_fleets
                .iter()
                .flat_map(|f| f.ships.iter())
                .filter(|(&did, &cnt)| {
                    cnt > 0
                        && didx.get(did).is_some_and(|c| {
                            c.design.hull == HullId::Scout
                                && !c.stats.is_armed()
                                && c.stats.scanner_range >= 40.0
                                && c.stats.fuel_capacity >= 200
                        })
                })
                .map(|(_, &cnt)| cnt)
                .sum();
            for op in &view.owned_planets {
                for it in &op.queue {
                    if let QueueItemKind::Ship(did) = it.kind {
                        if didx.get(did).is_some_and(|c| {
                            c.design.hull == HullId::Scout
                                && !c.stats.is_armed()
                                && c.stats.scanner_range >= 40.0
                                && c.stats.fuel_capacity >= 200
                        }) {
                            recon_scouts_owned += it.count;
                        }
                    }
                }
            }
            let has_hostile_world = view.planet_reports.iter().any(|pr| {
                pr.intel
                    .as_ref()
                    .and_then(|i| i.owner)
                    .is_some_and(|o| is_hostile_empire(view, o))
            });
            let frigate_needs_lr_scouts = profile.archetype
                == crate::ai_profile::AiArchetype::FrigateRushCheese
                && !has_hostile_world
                && ((has_lr_scout_design && inv.scouts + queued_scouts < 2)
                    || (!has_lr_scout_design
                        && has_recon_scout_design
                        && recon_scouts_owned == 0));
            if skip_for_mines {
                // Keep manual empty so zero-mineral AutoMine breaks mineral starvation first.
            } else if is_ar_col
                && planet_miner_id.is_some_and(ship_minerals_ok)
                && ar_yard_ready
                && ar_heavy_miner_yard_ok
                && queued_miners < miner_concurrent_cap
                && inv.miners + queued_miners
                    < if ar_miner_is_heavy && inv.raw_miners >= 5 {
                        early_ar_miners.min(2)
                    } else {
                        early_ar_miners
                    }
                && (inv.colony_ships + queued_cols >= 2 || colonizer_cap == 0 || inv.raw_miners < 2)
            {
                if let Some(mid) = planet_miner_id {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(mid), 1));
                    queued_miners += 1;
                }
                // Scale early Ar remote miners alongside colonies so orbital habitats get Fe/Ge to upgrade!
            } else if need_first_fr && inv.colony_ships + queued_cols >= 1 {
                if let Some(fid_des) =
                    planet_freighter_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(fid_des), 1));
                    queued_freights += 1;
                }
            } else if need_garrison {
                if let Some(wid) =
                    warship_design_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(wid), 2));
                    queued_warships += 2;
                }
            } else if frigate_needs_lr_scouts && p.factories >= 8 {
                if let Some(sid) =
                    scout_design_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(sid), 1));
                    queued_scouts += 1;
                }
            } else if inv.colony_ships + queued_cols < sb_col_cap
                && (!is_ar_col
                    || ((!ar_need_warships_first && (inv.colony_ships < 6 || starved_yards < 4))
                        && (inv.raw_miners >= 1
                            || inv.colony_ships == 0
                            || planet_miner_id.is_none())))
            {
                if let Some(cid) =
                    colony_design_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(cid), 1));
                    queued_cols += 1;
                }
            } else if is_ar_col
                && ar_yard_ready
                && !ar_need_warships_first
                && inv.freighters + queued_freights < early_ar_freighters.min(freighter_cap)
                && (inv.raw_miners >= 2 || planet_miner_id.is_none())
                && planet_freighter_id.is_some_and(|id| fits_dock(id) && ar_or_any_minerals_ok(id))
            {
                // Queue AR pop-spreading freighters ahead of secondary miners/scouts, without ever
                // preempting the ColonyShip wave!
                if let Some(fid_des) = planet_freighter_id {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(fid_des), 1));
                    queued_freights += 1;
                }
            } else if is_ar_col
                && !ar_need_warships_first
                && planet_miner_id.is_some_and(|id| {
                    ship_minerals_ok(id)
                        || (best_miner_rate >= 60
                            && inv.miners < 4
                            && p.surface.ironium >= 40
                            && p.surface.germanium >= 15)
                })
                && ar_yard_ready
                && ar_heavy_miner_yard_ok
                && queued_miners < miner_concurrent_cap
                && inv.miners + queued_miners < ar_miner_target
            {
                if let Some(mid) = planet_miner_id {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(mid), 1));
                    queued_miners += 1;
                }
            } else if (unvisited_count > 3 || emp.race.has_lrt(Lrt::Nas))
                && (!ar_need_warships_first || inv.scouts + queued_scouts < 3)
                && inv.scouts + queued_scouts < scout_cap
                && qj5_scout_ok
                && ((is_ar_col && (inv.raw_miners >= 1 || planet_miner_id.is_none()))
                    || p.factories >= 8)
            {
                if let Some(sid) =
                    scout_design_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(sid), 1));
                    queued_scouts += 1;
                }
            } else if inv.freighters + queued_freights < freighter_cap
                && !ar_need_warships_first
                && (fac_ready
                    || (is_ar_col
                        && ar_yard_ready
                        && (inv.raw_miners >= 1 || planet_miner_id.is_none())))
            {
                if let Some(fid_des) =
                    planet_freighter_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(fid_des), 1));
                    queued_freights += 1;
                }
            } else if view.width >= 1200.0
                && tankers_owned + queued_tankers
                    < if profile.difficulty >= AiDifficulty::Standard && view.width >= 1800.0 {
                        4
                    } else {
                        2
                    }
                && (fac_ready || (is_ar_col && ar_yard_ready && inv.raw_miners >= 1))
            {
                if let Some(tid) =
                    tanker_design_id.filter(|&id| fits_dock(id) && ar_or_any_minerals_ok(id))
                {
                    manual.push(BuildQueueItem::new(QueueItemKind::Ship(tid), 1));
                    queued_tankers += 1;
                }
            } else if let Some(spec_did) = match emp.race.prt {
                Prt::Sd
                    if minelayers_owned + queued_specialists
                        < ((view.owned_planets.len() as u32) / 6).clamp(3, 8) =>
                {
                    minelayer_design_id
                }
                Prt::Ca if adjusters_owned + queued_specialists < 2 => adjuster_design_id,
                Prt::Ss if raiders_owned + queued_specialists < 2 => raider_design_id,
                _ => None,
            }
            .filter(|&id| fits_dock(id))
            {
                manual.push(BuildQueueItem::new(QueueItemKind::Ship(spec_did), 1));
                queued_specialists += 1;
            } else if !is_ar_col {
                if let Some(mid) = planet_miner_id {
                    let non_ar_miner_cap =
                        if best_miner_rate >= 80 && starved_yards >= 3 && view.year >= 2440 {
                            6
                        } else if best_miner_rate >= 40 && starved_yards >= 2 && view.year >= 2435 {
                            4
                        } else {
                            2
                        };
                    if inv.miners + queued_miners < non_ar_miner_cap && view.year >= 2408 {
                        manual.push(BuildQueueItem::new(QueueItemKind::Ship(mid), 1));
                        queued_miners += 1;
                    }
                }
            }

            let ar_combat_ready = is_ar_col
                && !ar_col_hold_for_unlim_sb
                && (planet_has_unlimited_dock(p, emp) || rush_alarm)
                && ((ar_unlim_sbs >= 2 && inv.raw_miners >= 4)
                    || rush_alarm
                    || (p.population >= 60_000 && inv.raw_miners >= 4 && inv.warships < 8));
            if manual.is_empty() && (fac_ready || ar_combat_ready) {
                let p_res = p_res_est.max(1);
                let fits_budget = |cost: &sim_core::state::Cost| -> bool {
                    let res_mult = if is_ar_col { 8 } else { 5 };
                    cost.resources <= (p_res * res_mult).max(200)
                        && cost.minerals.ironium <= p.surface.ironium
                        && cost.minerals.boranium <= p.surface.boranium
                        && cost.minerals.germanium <= p.surface.germanium
                };
                // Mature factory gate keeps young colonies booming unless P2 early rush alarm demands defenders.
                let ship_fac_gate = ar_combat_ready || rush_alarm || p.factories >= fac_cap.min(24);
                let best_bomber_pwr: u32 = bomber_design_id
                    .and_then(|id| didx.get(id))
                    .map(|c| c.total_bomb_power)
                    .unwrap_or(0);
                let unlim_sbs_for_bmb = view
                    .owned_planets
                    .iter()
                    .filter(|op| planet_has_unlimited_dock(op, emp))
                    .count();
                let require_modern_bomber = best_bomber_pwr >= 1_000 && unlim_sbs_for_bmb >= 2;
                let chosen_bomber = emp
                    .designs
                    .iter()
                    .filter(|d| {
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        let b_pwr = st.bomb_power + st.bomb_smart_pop;
                        b_pwr > 0
                            && (!require_modern_bomber
                                || b_pwr.saturating_mul(2) >= best_bomber_pwr)
                            && fits_dock(d.id)
                            && fits_budget(&st.cost)
                    })
                    .max_by_key(|d| {
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        st.bomb_power + st.bomb_smart_pop
                    })
                    .map(|d| d.id)
                    .or_else(|| {
                        bomber_design_id.filter(|&id| {
                            fits_dock(id)
                                && p_res >= 120
                                && p.surface.ironium >= 20
                                && p.surface.germanium >= 15
                        })
                    });
                if ship_fac_gate {
                    let bomber_cap = {
                        let max_b = if view.width >= 1200.0 { 28 } else { 20 };
                        let base_b = if profile.difficulty >= AiDifficulty::Hard {
                            (inv.warships / 3)
                                .max((view.owned_planets.len() as u32 / 3).min(inv.warships / 2))
                                .clamp(4, max_b)
                        } else if profile.difficulty == AiDifficulty::Standard {
                            (inv.warships / 4)
                                .min((view.owned_planets.len() as u32 / 2).max(4))
                                .clamp(3, 12)
                        } else {
                            3
                        };
                        let default_b_scale = if is_ar_col { 85 } else { 100 };
                        let b_scale = profile
                            .tuning
                            .bomber_cap_scale_pct
                            .unwrap_or(default_b_scale)
                            .clamp(25, 200);
                        let raw_cap = ((base_b * b_scale + 50) / 100).max(2);
                        if is_ar_col && inv.warships < 60 {
                            raw_cap.min((inv.warships / 4).max(4))
                        } else {
                            raw_cap
                        }
                    };
                    if let Some(bid) = chosen_bomber {
                        if inv.bombers + queued_bombers < bomber_cap
                            && inv.warships >= 6
                            && view.year.is_multiple_of(2)
                            && (is_ar_col || p.factories >= 16)
                        {
                            manual.push(BuildQueueItem::new(QueueItemKind::Ship(bid), 2));
                            queued_bombers += 2;
                        }
                    }
                }
                if manual.is_empty()
                    && ship_fac_gate
                    && (is_ar_col || p.factories >= 16 || (rush_alarm && p.factories >= 10))
                {
                    let hostile_mines_seen = view
                        .visible_minefields
                        .iter()
                        .any(|mf| is_hostile_empire(view, mf.owner) && mf.mines > 0);
                    let support_cap = (inv.warships / 6).min(16);
                    let need_tach_support = emp.race.prt == Prt::Is
                        && threats.enemy_has_cloak
                        && support_owned < 2
                        && support_dd_id.is_some_and(|sid| {
                            fits_dock(sid)
                                && didx.get(sid).is_some_and(|c| c.stats.tachyon_detectors > 0)
                        });
                    if profile.difficulty >= AiDifficulty::Hard
                        && queued_support == 0
                        && inv.warships >= 4
                        && (support_owned < support_cap
                            || (hostile_mines_seen && support_owned < 4)
                            || need_tach_support)
                    {
                        if need_tach_support {
                            if let Some(sid) = support_dd_id.filter(|&id| fits_dock(id)) {
                                manual.push(BuildQueueItem::new(QueueItemKind::Ship(sid), 1));
                                queued_support += 1;
                            }
                        } else if hostile_mines_seen && support_owned < 4 {
                            if let Some(sid) = support_dd_id.filter(|&id| fits_dock(id)) {
                                manual.push(BuildQueueItem::new(QueueItemKind::Ship(sid), 2));
                                queued_support += 2;
                            }
                        } else if threats.enemy_torps > threats.enemy_beams && inv.warships >= 12 {
                            if let Some(cid) = chaff_design_id.filter(|&id| fits_dock(id)) {
                                manual.push(BuildQueueItem::new(QueueItemKind::Ship(cid), 2));
                                queued_support += 2;
                            }
                        } else if threats.enemy_shields > threats.enemy_armor {
                            if let Some(sid) = support_dd_id.filter(|&id| fits_dock(id)) {
                                manual.push(BuildQueueItem::new(QueueItemKind::Ship(sid), 1));
                                queued_support += 1;
                            }
                        }
                    }
                    if manual.is_empty() {
                        let best_war_req = warship_design_id
                            .and_then(|id| didx.get(id))
                            .map(|c| c.hull_spec.req_construction)
                            .unwrap_or(0);
                        let unlim_sbs = view
                            .owned_planets
                            .iter()
                            .filter(|op| planet_has_unlimited_dock(op, emp))
                            .count();
                        let fits_cap_hull = best_war_req >= 13
                            && inv.warships >= 10
                            && warship_design_id.is_some_and(fits_dock)
                            && profile.difficulty >= AiDifficulty::Hard
                            && unlim_sbs >= 2
                            && didx.iter().any(|c| {
                                c.is_main_warship
                                    && c.hull_spec.req_construction >= 13
                                    && fits_dock(c.design.id)
                                    && fits_budget(&c.stats.cost)
                            });
                        let want_battleship_floor = best_war_req >= 13
                            && inv.warships >= 12
                            && warship_design_id.is_some_and(fits_dock)
                            && profile.difficulty >= AiDifficulty::Hard
                            && unlim_sbs >= 2
                            && (!rush_alarm || (is_ar_col && emp.tech.weapons >= 16))
                            && p_res >= if is_ar_col { 100 } else { 150 }
                            && (fits_cap_hull
                                || ((p.factories >= 40 || (is_ar_col && p.population >= 80_000))
                                    && if is_ar_col {
                                        p.surface.ironium >= 35
                                            && p.surface.boranium >= 30
                                            && p.surface.germanium >= 10
                                    } else {
                                        p.surface.ironium >= 90
                                            && p.surface.boranium >= 50
                                            && p.surface.germanium >= 15
                                    }));
                        let modern_hull_floor = if want_battleship_floor {
                            13u8
                        } else if best_war_req >= 9
                            && inv.warships >= 6
                            && warship_design_id.is_some_and(fits_dock)
                            && ((is_ar_col && ar_unlim_sbs >= 2)
                                || (profile.difficulty >= AiDifficulty::Hard && unlim_sbs >= 2))
                        {
                            9u8
                        } else {
                            0u8
                        };
                        let ar_skip_obsolete_dock_warship = is_ar_col
                            && ar_unlim_sbs >= 2
                            && best_war_req >= 9
                            && !warship_design_id.is_some_and(fits_dock)
                            && !rush_alarm;
                        let chosen_warship = if ar_skip_obsolete_dock_warship {
                            None
                        } else {
                            didx.iter()
                                .filter(|c| {
                                    c.is_main_warship
                                        && c.hull_spec.req_construction >= modern_hull_floor
                                        && fits_dock(c.design.id)
                                        && fits_budget(&c.stats.cost)
                                        && (!is_ar_col
                                            || modern_hull_floor < 13
                                            || warship_design_id.is_none()
                                            || Some(c.design.id) == warship_design_id
                                            || Some(c.design.id) == ar_secondary_beam_id)
                                })
                                .max_by_key(|c| {
                                    if is_ar_col {
                                        (
                                            c.hull_spec.req_construction,
                                            Some(c.design.id) == warship_design_id,
                                            c.design.id,
                                            c.design.id,
                                        )
                                    } else {
                                        (
                                            c.hull_spec.req_construction,
                                            c.stats.is_ramscoop,
                                            c.stats.cost.resources,
                                            c.design.id,
                                        )
                                    }
                                })
                                .map(|c| c.design.id)
                                .or_else(|| {
                                    let fallback_id = if is_ar_col
                                        && p.surface.ironium < 450
                                        && p.surface.boranium >= 400
                                        && ar_secondary_beam_id.is_some_and(fits_dock)
                                    {
                                        ar_secondary_beam_id
                                    } else {
                                        warship_design_id
                                    };
                                    fallback_id.filter(|&id| {
                                        fits_dock(id)
                                            && p.surface.ironium >= 25
                                            && p.surface.boranium >= 15
                                            && p.surface.germanium >= 5
                                    })
                                })
                        };
                        if let Some(wid) = chosen_warship {
                            let wid_fits_full =
                                didx.get(wid).is_some_and(|c| fits_budget(&c.stats.cost));
                            let mut batch = if profile.difficulty == AiDifficulty::Expert {
                                if is_ar_col && p_res >= 800 {
                                    5
                                } else if p.factories >= 48 || p_res >= 400 {
                                    4
                                } else if p.factories >= 26
                                    || (is_ar_col && p.population >= 150_000)
                                {
                                    3
                                } else {
                                    2
                                }
                            } else if p.factories >= 32 {
                                3
                            } else {
                                2
                            };
                            if !wid_fits_full || (is_ar_col && p.surface.ironium < 200) {
                                batch = batch.min(if wid_fits_full { 2 } else { 1 });
                            }
                            manual.push(BuildQueueItem::new(QueueItemKind::Ship(wid), batch));
                        }
                    }
                }
            }
        }

        // Only update queue if manual ships/buildings were added OR standing Auto* orders are not yet configured,
        // except mature (>=20f) colonies missing AutoDefense hardening (Standard+).
        let need_passive_def = profile.difficulty >= AiDifficulty::Standard
            && !is_ar_col
            && ((p.factories >= 16 && p.defenses < 18)
                || (incoming_pkt_warp > 0 && p.defenses < 22))
            && !p
                .queue
                .iter()
                .any(|it| it.kind == QueueItemKind::AutoDefense);
        if manual.is_empty() && has_auto && !need_passive_def {
            continue;
        }

        let mut q = manual;
        if !is_ar_col {
            let germ_min = if profile.difficulty >= AiDifficulty::Standard {
                if emp.race.prt == Prt::Wm || p.mines < mine_cap.min(20) {
                    36
                } else {
                    26
                }
            } else {
                16
            };
            let germ_tight = p.surface.germanium < germ_min && p.mines < mine_cap;
            if germ_tight {
                q.push(BuildQueueItem::new(QueueItemKind::AutoMine, 50));
                q.push(BuildQueueItem::new(QueueItemKind::AutoFactory, 50));
            } else {
                q.push(BuildQueueItem::new(QueueItemKind::AutoFactory, 50));
                q.push(BuildQueueItem::new(QueueItemKind::AutoMine, 50));
            }
            if emp.race.prt != Prt::Ca {
                if let Some(rep) = report_by_id.get(&p.id) {
                    if let (Some(hn), Some(ha)) = (rep.hab_now, rep.hab_after_terraform) {
                        if ha > hn + 3 {
                            q.push(BuildQueueItem::new(QueueItemKind::AutoTerraform, 3));
                        }
                    }
                }
            }
            let def_target = if emp.race.prt == Prt::Is {
                40
            } else if profile.difficulty >= AiDifficulty::Standard {
                22
            } else {
                20
            };
            let def_batch = if profile.difficulty >= AiDifficulty::Standard {
                6
            } else {
                4
            };
            if p.defenses < def_target && p.factories >= 12 {
                q.push(BuildQueueItem::new(QueueItemKind::AutoDefense, def_batch));
            }
        }

        if is_ar_col
            && q.is_empty()
            && avail_prod_res >= alch_cost
            && ((inv.raw_miners < 2
                && (p.surface.ironium < 60
                    || (!planet_has_unlimited_dock(p, emp) && p.surface.germanium < 205)))
                || (emp.race.has_lrt(Lrt::Ma)
                    && planet_has_unlimited_dock(p, emp)
                    && p.surface.ironium < profile.tuning.ar_ma_iron_thresh.unwrap_or(180)))
        {
            // Keep MA Alchemy strictly on active unlimited shipyards (never OrbitalForts) so
            // outer AR habitats spill 100% of their surplus resources into Research!
            let ma_cnt = if emp.race.has_lrt(Lrt::Ma) {
                if p.surface.ironium < 60 {
                    ((avail_prod_res * 65 / 100) / alch_cost).clamp(2, 24)
                } else {
                    ((avail_prod_res * 35 / 100) / alch_cost).clamp(1, 12)
                }
            } else {
                alch_batch
            };
            q.push(BuildQueueItem::new(QueueItemKind::MineralAlchemy, ma_cnt));
        }

        let queue_unchanged = p.queue.len() == q.len()
            && p.queue
                .iter()
                .zip(q.iter())
                .all(|(a, b)| a.kind == b.kind && a.count == b.count);
        if !q.is_empty() && !queue_unchanged {
            orders.planet_queues.insert(p.id, q);
            *micro_left = micro_left.saturating_sub(1);
        }
    }
}

pub fn is_colonizable_candidate(emp: &Empire, pr: &PlanetReportView, profile: &AiProfile) -> bool {
    is_colonizable_candidate_for_year(emp, pr, profile, 2420)
}

/// Year-aware colonization filter: Expert focuses on >=26% core worlds before Yr 2426,
/// then expands aggressively across all viable >=15% / terraformable worlds.
pub fn is_colonizable_candidate_for_year(
    emp: &Empire,
    pr: &PlanetReportView,
    profile: &AiProfile,
    year: u32,
) -> bool {
    if !pr.intel.as_ref().is_some_and(|i| i.owner.is_none()) {
        return false;
    }
    let hn = pr.hab_now.unwrap_or(-45);
    let ha = pr.hab_after_terraform.unwrap_or(hn);
    if profile.difficulty == AiDifficulty::Expert {
        let min_hab = if year < 2426 {
            profile.min_colonize_hab
        } else {
            15
        };
        if hn >= min_hab || (year >= 2426 && ha >= 22 && hn >= 0) {
            return true;
        }
    } else if hn >= profile.min_colonize_hab {
        return true;
    }
    if emp.race.prt == Prt::Ar {
        return hn >= 1 || (year >= 2420 && hn >= 0);
    }
    if emp.race.prt == Prt::Ca {
        return ha >= 15;
    }
    if emp.race.has_lrt(Lrt::Tt) && profile.difficulty >= AiDifficulty::Standard {
        return ha >= 20 && hn >= profile.max_terraform_reach_hab;
    }
    false
}

/// Consolidate co-located idle fleets to obey human-like fleet caps and avoid 1-ship combat spam.
pub fn consolidate_idle_fleets_t1(
    view: &PlayerView,
    profile: &AiProfile,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) -> BTreeSet<FleetId> {
    let didx = DesignIndex::new(&view.empire);
    consolidate_idle_fleets_t1_with_index(view, profile, &didx, orders, micro_left)
}

pub fn consolidate_idle_fleets_t1_with_index(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) -> BTreeSet<FleetId> {
    let mut merged_away = BTreeSet::new();
    let active_cap = ((view.owned_planets.len().max(2) as f32) * profile.max_active_fleets_scale)
        .round() as usize;
    let over_cap = view.owned_fleets.len() > active_cap;

    type MergeGroups = BTreeMap<(i32, i32, Option<PlanetId>), Vec<(FleetId, u32)>>;
    let mut warships_by_pos: MergeGroups = BTreeMap::new();
    let mut bombers_by_pos: MergeGroups = BTreeMap::new();
    let mut scouts_by_pos: MergeGroups = BTreeMap::new();
    let mut freighters_by_pos: MergeGroups = BTreeMap::new();

    for f in &view.owned_fleets {
        let moving = fleet_is_moving(f);
        // Also merge co-located warships sharing the exact same single `WaypointTask::None`
        // planet destination so parallel 3-ship rally/attack waves merge cleanly into one stack.
        let shared_dest_pid = if !moving {
            None
        } else if f.waypoints.len() == 1
            && f.waypoints[0].task == WaypointTask::None
            && f.waypoints[0].planet_id.is_some()
        {
            f.waypoints[0].planet_id
        } else {
            continue;
        };
        let mut armed = false;
        let mut bomber = false;
        let mut col = false;
        let mut freighter = false;
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(cd) = didx.get(did) {
                let st = &cd.stats;
                if st.can_colonize {
                    col = true;
                } else if cd.is_bomber {
                    bomber = true;
                } else if st.is_armed() || cd.is_support_warship {
                    armed = true;
                } else if st.cargo_capacity >= 50 {
                    freighter = true;
                }
            }
        }
        let key = (
            (f.x * 2.0).round() as i32,
            (f.y * 2.0).round() as i32,
            shared_dest_pid,
        );
        let ships = f.total_ships();
        if bomber && !moving {
            bombers_by_pos.entry(key).or_default().push((f.id, ships));
        } else if armed {
            warships_by_pos.entry(key).or_default().push((f.id, ships));
        } else if !moving && !col && freighter {
            freighters_by_pos
                .entry(key)
                .or_default()
                .push((f.id, ships));
        } else if !moving && !col && over_cap {
            scouts_by_pos.entry(key).or_default().push((f.id, ships));
        }
    }

    let mut do_merge = |groups: MergeGroups, max_stack: u32, force_merge: bool| {
        for fids in groups.values() {
            if fids.len() < 2 || (!force_merge && *micro_left == 0) {
                continue;
            }
            let mut host = fids[0].0;
            let mut host_ships = fids[0].1;
            let mut did_any = false;
            for &(src, ships) in &fids[1..] {
                if host_ships >= max_stack {
                    host = src;
                    host_ships = ships;
                    continue;
                }
                orders.fleet_ops.push(FleetOp::Merge {
                    source_fleet_id: src,
                    target_fleet_id: host,
                });
                merged_away.insert(src);
                host_ships = host_ships.saturating_add(ships);
                did_any = true;
            }
            if did_any {
                *micro_left = micro_left.saturating_sub(1);
            }
        }
    };

    let warship_merge_cap = if profile.archetype
        == crate::ai_profile::AiArchetype::FrigateRushCheese
        && view.year <= 2465
        && view.empire.tech.construction < 9
    {
        24
    } else {
        MAX_WARSHIP_MERGE_STACK
    };
    do_merge(warships_by_pos, warship_merge_cap, true);
    do_merge(bombers_by_pos, 16, false);
    if over_cap {
        do_merge(freighters_by_pos, u32::MAX, false);
        do_merge(scouts_by_pos, u32::MAX, false);
    }

    merged_away
}

pub fn fleet_ideal_warp(f: &Fleet, emp: &Empire) -> u8 {
    let mut min_ideal = u8::MAX;
    for (&did, &cnt) in &f.ships {
        if cnt == 0 {
            continue;
        }
        if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            if st.warp_speed > 0 {
                min_ideal = min_ideal.min(st.warp_speed);
            }
        }
    }
    if min_ideal == u8::MAX {
        6
    } else {
        min_ideal.clamp(5, 10)
    }
}

pub fn safe_fuel_warp_t1(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    dest: (f32, f32),
    desired_warp: u8,
) -> u8 {
    let mut w = desired_warp;
    let dx = dest.0 - f.x;
    let dy = dest.1 - f.y;
    let len2 = dx * dx + dy * dy;
    let bonus = match emp.race.prt {
        Prt::Ss => 1u8,
        Prt::Sd => 2u8,
        _ => 0u8,
    };
    for mf in hostile_mfs {
        let t = if len2 > 0.001 {
            (((mf.x - f.x) * dx + (mf.y - f.y) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = f.x + t * dx;
        let cy = f.y + t * dy;
        if (cx - mf.x).powi(2) + (cy - mf.y).powi(2) <= mf.mines as f32 {
            let safe = sim_core::rules::mine_type_stats(mf.mine_type)
                .0
                .saturating_add(bonus);
            w = w.min(safe);
        }
    }
    let mut max_w = w.max(1);
    let free_w = fleet_free_warp(f, emp);
    let dist = len2.sqrt();
    if dist >= 0.5 {
        while max_w > free_w && fleet_leg_fuel(f, emp, max_w, dist) > f.fuel {
            max_w -= 1;
        }
    }
    max_w.max(1)
}

/// Builds 1- or 2-leg waypoints to `dest`, flying at high warp up to ~5 ly before a distant
/// hostile minefield perimeter so long-range warships don't crawl hundreds of ly at mine-safe warp.
pub fn mine_aware_leg_waypoints(
    f: &Fleet,
    emp: &Empire,
    hostile_mfs: &[&Minefield],
    dest: (f32, f32),
    dest_planet: Option<PlanetId>,
    task: WaypointTask,
    desired_warp: u8,
) -> Vec<Waypoint> {
    let w_cross = safe_fuel_warp_t1(f, emp, hostile_mfs, dest, desired_warp);
    let w_unmined = safe_fuel_warp_t1(f, emp, &[], dest, desired_warp);
    let dx = dest.0 - f.x;
    let dy = dest.1 - f.y;
    let len2 = dx * dx + dy * dy;
    let dist = len2.sqrt();
    if w_unmined <= w_cross || dist < 15.0 || hostile_mfs.is_empty() {
        return vec![Waypoint {
            x: dest.0,
            y: dest.1,
            planet_id: dest_planet,
            target_fleet_id: None,
            warp: w_cross,
            task,
        }];
    }

    let ux = dx / dist;
    let uy = dy / dist;
    let bonus = match emp.race.prt {
        Prt::Ss => 1u8,
        Prt::Sd => 2u8,
        _ => 0u8,
    };
    let mut min_enter = f32::INFINITY;
    for mf in hostile_mfs {
        let safe = sim_core::rules::mine_type_stats(mf.mine_type)
            .0
            .saturating_add(bonus);
        if safe >= w_unmined {
            continue;
        }
        let r2 = mf.mines as f32;
        let ocx = mf.x - f.x;
        let ocy = mf.y - f.y;
        let proj = ocx * ux + ocy * uy;
        let t_clamped = (proj / dist).clamp(0.0, 1.0);
        let cx = t_clamped * dx - ocx;
        let cy = t_clamped * dy - ocy;
        if cx * cx + cy * cy > r2 {
            continue;
        }
        let d2_perp = (ocx * ocx + ocy * ocy) - proj * proj;
        let half_chord = (r2 - d2_perp).max(0.0).sqrt();
        let enter_d = (proj - half_chord).max(0.0);
        if enter_d < min_enter {
            min_enter = enter_d;
        }
    }

    if min_enter.is_finite() && min_enter > 15.0 {
        let approach_d = (min_enter - 5.0).max(0.0);
        if approach_d >= 5.0 {
            let ax = f.x + ux * approach_d;
            let ay = f.y + uy * approach_d;
            let w_app = safe_fuel_warp_t1(f, emp, hostile_mfs, (ax, ay), desired_warp);
            let mut f_at_a = f.clone();
            f_at_a.x = ax;
            f_at_a.y = ay;
            f_at_a.fuel = f
                .fuel
                .saturating_sub(fleet_leg_fuel(f, emp, w_app, approach_d));
            let w_leg2 = safe_fuel_warp_t1(&f_at_a, emp, hostile_mfs, dest, desired_warp);
            if w_app > w_leg2 {
                return vec![
                    Waypoint {
                        x: ax,
                        y: ay,
                        planet_id: None,
                        target_fleet_id: None,
                        warp: w_app,
                        task: WaypointTask::None,
                    },
                    Waypoint {
                        x: dest.0,
                        y: dest.1,
                        planet_id: dest_planet,
                        target_fleet_id: None,
                        warp: w_leg2,
                        task,
                    },
                ];
            }
        }
    }

    vec![Waypoint {
        x: dest.0,
        y: dest.1,
        planet_id: dest_planet,
        target_fleet_id: None,
        warp: w_cross,
        task,
    }]
}

fn yard_head_deficit(p: &Planet, emp: &Empire) -> (u32, u32, u32) {
    let Some(it) = p.queue.first() else {
        return (0, 0, 0);
    };
    let c_mins = match it.kind {
        QueueItemKind::Ship(did) => emp.designs.iter().find(|d| d.id == did).map(|d| {
            compute_design_stats_for_race(d, &emp.tech, &emp.race)
                .cost
                .minerals
        }),
        QueueItemKind::Starbase(did) => emp.designs.iter().find(|d| d.id == did).map(|new_d| {
            let old_d = p
                .starbase
                .and_then(|oid| emp.designs.iter().find(|d| d.id == oid));
            starbase_upgrade_cost_for_race(old_d, new_d, &emp.tech, &emp.race).minerals
        }),
        _ => None,
    };
    let Some(c) = c_mins else {
        return (0, 0, 0);
    };
    let rem_fe = c.ironium.saturating_sub(it.partial_paid.minerals.ironium);
    let rem_bo = c.boranium.saturating_sub(it.partial_paid.minerals.boranium);
    let rem_ge = c
        .germanium
        .saturating_sub(it.partial_paid.minerals.germanium);
    (
        rem_fe.saturating_sub(p.surface.ironium),
        rem_bo.saturating_sub(p.surface.boranium),
        rem_ge.saturating_sub(p.surface.germanium),
    )
}

fn yard_head_stalled_minerals(p: &Planet, emp: &Empire) -> (bool, bool) {
    let (need_fe, need_bo, need_ge) = yard_head_deficit(p, emp);
    (need_fe > 0 || need_bo > 0 || need_ge > 0, need_fe > 0)
}

/// Hard/Expert breeder-world colonist ferrying + Germanium freighter logistics.
pub fn try_breeder_or_germ_freight_t1(
    f: &Fleet,
    view: &PlayerView,
    profile: &AiProfile,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    hostile_mfs: &[&Minefield],
    orders: &mut EmpireOrders,
) -> bool {
    let emp = &view.empire;
    if view.owned_planets.len() < 2 {
        return false;
    }

    if profile.difficulty >= AiDifficulty::Standard
        && !fleet_has_ramscoop(f, emp)
        && f.fuel * 6 < fleet_fuel_capacity(f, emp)
        && !view
            .owned_planets
            .iter()
            .any(|p| planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y))
    {
        if let Some(sb_p) = view
            .owned_planets
            .iter()
            .filter(|p| planet_can_refuel(p, emp))
            .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
        {
            let w = safe_fuel_warp_t1(f, emp, hostile_mfs, (sb_p.x, sb_p.y), 6);
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: sb_p.x,
                    y: sb_p.y,
                    planet_id: Some(sb_p.id),
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::None,
                }],
            );
            return true;
        }
    }

    // 1. Breeder ferrying on Hard/Expert when a colony exceeds breeder_ferry_threshold_pct.
    // Invert breeder priority when Starbases are starved or multiple spokes have stranded minerals.
    let freighter_warp = if fleet_has_ramscoop(f, emp) {
        fleet_ideal_warp(f, emp)
    } else {
        fleet_ideal_warp(f, emp).clamp(5, 8)
    };
    let is_ar = emp.race.prt == Prt::Ar;
    let is_active_sb = |p: &Planet| -> bool {
        if is_ar {
            planet_has_unlimited_dock(p, emp)
        } else {
            p.starbase.is_some()
        }
    };
    let starved_fe_lim = if is_ar {
        180
    } else if view.year >= 2460 {
        240
    } else {
        110
    };
    let starved_sb_count = view
        .owned_planets
        .iter()
        .filter(|p| {
            is_active_sb(p)
                && (p.surface.ironium < starved_fe_lim
                    || p.surface.boranium < 45
                    || p.surface.germanium < 45)
        })
        .count();
    let stranded_spoke_count = view
        .owned_planets
        .iter()
        .filter(|p| {
            (!is_active_sb(p) && p.surface.total() > if is_ar { 80 } else { 200 })
                || (is_ar && !planet_has_unlimited_dock(p, emp) && p.surface.ironium > 45)
        })
        .count()
        + if is_ar {
            view.planet_reports
                .iter()
                .filter(|pr| {
                    pr.intel.as_ref().is_some_and(|i| {
                        i.owner.is_none() && i.surface.is_some_and(|s| s.ironium >= 160)
                    })
                })
                .count()
        } else {
            0
        };
    let skip_breeder_for_minerals = profile.difficulty >= AiDifficulty::Standard
        && f.cargo_colonists == 0
        && stranded_spoke_count > 0
        && if is_ar {
            (starved_sb_count >= 3 && view.year >= 2435)
                || (starved_sb_count >= 4 && !f.id.is_multiple_of(4))
                || (starved_sb_count >= 2 && f.id.is_multiple_of(2))
        } else {
            (starved_sb_count >= 3 && !f.id.is_multiple_of(4))
                || ((starved_sb_count > 0 || stranded_spoke_count > 5) && !f.id.is_multiple_of(3))
        };

    let mut claimed_breeder_srcs: BTreeSet<PlanetId> = BTreeSet::new();
    let mut claimed_breeder_dsts: BTreeSet<PlanetId> = BTreeSet::new();
    let mut claimed_freight_srcs: BTreeSet<PlanetId> = BTreeSet::new();
    let mut freight_dest_counts: BTreeMap<PlanetId, u32> = BTreeMap::new();
    if profile.difficulty >= AiDifficulty::Standard {
        for of in &view.owned_fleets {
            if of.id == f.id {
                continue;
            }
            let is_fr = of.ships.iter().any(|(&did, &cnt)| {
                cnt > 0
                    && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50
                    })
            });
            if !is_fr {
                continue;
            }
            let wps = orders.fleet_waypoints.get(&of.id).unwrap_or(&of.waypoints);
            for w in wps {
                if let Some(pid) = w.planet_id {
                    match &w.task {
                        WaypointTask::Transport(t)
                            if matches!(t.colonists, CargoAction::LoadAll)
                                || (is_ar && matches!(t.colonists, CargoAction::LoadAmount(_))) =>
                        {
                            claimed_breeder_srcs.insert(pid);
                        }
                        WaypointTask::UnloadAll if of.cargo_colonists > 0 => {
                            claimed_breeder_dsts.insert(pid);
                        }
                        WaypointTask::Transport(t)
                            if matches!(
                                t.ironium,
                                CargoAction::SetWaypointTo(_) | CargoAction::LoadAll
                            ) || matches!(
                                t.boranium,
                                CargoAction::SetWaypointTo(_) | CargoAction::LoadAll
                            ) || matches!(
                                t.germanium,
                                CargoAction::SetWaypointTo(_) | CargoAction::LoadAll
                            ) =>
                        {
                            claimed_freight_srcs.insert(pid);
                        }
                        WaypointTask::UnloadAll
                        | WaypointTask::Transport(TransportOrder {
                            germanium: CargoAction::UnloadAll,
                            ..
                        }) if (!is_ar || wps.len() >= 2 || of.cargo_minerals.total() >= 120) => {
                            *freight_dest_counts.entry(pid).or_insert(0) += 1;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    let try_breeder_ferry = |orders: &mut EmpireOrders| -> bool {
        if profile.breeder_ferry_threshold_pct > 100 {
            return false;
        }
        let mut donors: Vec<(&Planet, u32, u32)> = Vec::new(); // (planet, cap_pct, surplus_cols)
        let mut breeders: Vec<(&Planet, u32, u32)> = Vec::new(); // (planet, cap_pct, need_cols)
        for p in &view.owned_planets {
            let max_pop = report_by_id
                .get(&p.id)
                .and_then(|r| r.max_pop)
                .unwrap_or(1_000_000)
                .max(10_000);
            let cap_pct = ((p.population as u64 * 100) / max_pop as u64) as u32;
            let hab = report_by_id
                .get(&p.id)
                .and_then(|r| r.hab_now)
                .unwrap_or(50);
            let ar_donor_thresh = if is_ar {
                (profile.breeder_ferry_threshold_pct as u32).min(20)
            } else {
                profile.breeder_ferry_threshold_pct as u32
            };
            if cap_pct >= ar_donor_thresh || (is_ar && p.population >= 160_000) {
                // Keep >=45% capacity on normal donors; for AR sqrt(pop) favors wide pop spreading!
                let keep = if is_ar {
                    ((max_pop * 24) / 100).max(80_000)
                } else {
                    (max_pop * 45) / 100
                };
                if p.population > keep + 2_500 {
                    donors.push((p, cap_pct, p.population - keep));
                }
            } else if (hab >= 35 && cap_pct < 30)
                || (is_ar && hab >= 1 && (p.population < 100_000 || cap_pct < 32))
            {
                let goal = if is_ar {
                    if max_pop <= 250_000 {
                        (max_pop * 28) / 100
                    } else {
                        ((max_pop * 30) / 100).max(100_000)
                    }
                } else {
                    (max_pop * 35) / 100
                };
                if goal > p.population + 1_000 {
                    breeders.push((p, cap_pct, goal - p.population));
                }
            }
        }

        let pick_breeder = |allow_claimed: bool| {
            let iter = breeders
                .iter()
                .filter(|b| allow_claimed || !claimed_breeder_dsts.contains(&b.0.id));
            if profile.difficulty == AiDifficulty::Expert {
                iter.max_by_key(|b| {
                    let hab = report_by_id
                        .get(&b.0.id)
                        .and_then(|r| r.hab_now)
                        .unwrap_or(40);
                    let dist = ((b.0.x - f.x).powi(2) + (b.0.y - f.y).powi(2)).sqrt() as i32;
                    if is_ar {
                        // In AR sqrt(pop) economy, seeding low-pop high-hab worlds yields maximum
                        // marginal resource gain (hab_eff.max(25) scales resources 4x from 25%->100%).
                        let hab_eff = hab.max(25);
                        let low_pop_bonus = if b.0.population < 25_000 {
                            28
                        } else if b.0.population < 60_000 {
                            16
                        } else {
                            8
                        };
                        hab_eff * ((40 - b.1 as i32).max(1) + low_pop_bonus) - dist / 5
                    } else {
                        hab * (35 - b.1 as i32).max(1) - dist / 6
                    }
                })
                .copied()
            } else {
                iter.min_by_key(|b| ((b.0.x - f.x).powi(2) + (b.0.y - f.y).powi(2)) as i32)
                    .copied()
            }
        };
        let chosen_breeder = pick_breeder(false).or_else(|| pick_breeder(true));
        let chosen_donor = donors
            .iter()
            .filter(|d| !claimed_breeder_srcs.contains(&d.0.id))
            .max_by_key(|d| d.1)
            .or_else(|| donors.iter().max_by_key(|d| d.1))
            .copied();

        if f.cargo_colonists >= 100 {
            if let Some(dst) = chosen_breeder.map(|(p, _, _)| p).or_else(|| {
                view.owned_planets
                    .iter()
                    .filter(|p| !at_same_pos(p.x, p.y, f.x, f.y))
                    .max_by_key(|p| report_by_id.get(&p.id).and_then(|r| r.hab_now).unwrap_or(0))
                    .or_else(|| view.owned_planets.first())
            }) {
                let w = safe_fuel_warp_t1(f, emp, hostile_mfs, (dst.x, dst.y), freighter_warp);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: dst.x,
                        y: dst.y,
                        planet_id: Some(dst.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::UnloadAll,
                    }],
                );
                return true;
            }
        }

        if is_ar {
            let total_ar_pop: u64 = view.owned_planets.iter().map(|p| p.population as u64).sum();
            let ar_cols_in_flight: u64 = view
                .owned_fleets
                .iter()
                .map(|of| of.cargo_colonists as u64)
                .sum();
            if total_ar_pop > 0
                && ar_cols_in_flight.saturating_mul(100) >= total_ar_pop.saturating_mul(20)
            {
                return false;
            }
        }

        if let (Some((donor, _, surplus)), Some((dst, _, need_cols))) =
            (chosen_donor, chosen_breeder)
        {
            let cap_kt = fleet_cargo_capacity(f, emp);
            let used_kt = fleet_used_cargo(f);
            let can_load_colonists =
                profile.difficulty < AiDifficulty::Standard || !fleet_has_radiating(f, emp);
            let at_donor = (donor.x - f.x).abs() < 0.5 && (donor.y - f.y).abs() < 0.5;
            let free_kt = cap_kt.saturating_sub(used_kt);
            let raw_load = if is_ar {
                surplus.min(need_cols).min(free_kt * 100)
            } else {
                surplus.min(free_kt * 100)
            };
            let load_cols = if is_ar
                && !fleet_has_ramscoop(f, emp)
                && freighter_warp >= 5
                && raw_load >= 500
            {
                let start_fuel = if at_donor {
                    f.fuel
                } else if planet_can_refuel(donor, emp) {
                    fleet_fuel_capacity(f, emp)
                } else {
                    f.fuel
                };
                let mut picked = None;
                for cand in [raw_load, 60_000, 40_000, 25_000, 15_000, 10_000] {
                    if cand > raw_load || cand < 2_000 {
                        continue;
                    }
                    let mut f_test = f.clone();
                    f_test.x = donor.x;
                    f_test.y = donor.y;
                    f_test.fuel = start_fuel;
                    f_test.cargo_colonists = f.cargo_colonists.saturating_add(cand);
                    if safe_fuel_warp_t1(&f_test, emp, hostile_mfs, (dst.x, dst.y), freighter_warp)
                        >= 5
                    {
                        picked = Some(cand);
                        break;
                    }
                }
                picked.unwrap_or_else(|| raw_load.min(15_000))
            } else {
                raw_load
            };
            if can_load_colonists && at_donor {
                if load_cols >= 500 {
                    orders.fleet_ops.push(FleetOp::TransferCargo {
                        fleet_id: f.id,
                        planet_id: donor.id,
                        ironium: 0,
                        boranium: 0,
                        germanium: 0,
                        colonists: load_cols as i32,
                    });
                    let mut f_loaded = f.clone();
                    f_loaded.cargo_colonists = f.cargo_colonists.saturating_add(load_cols);
                    let w = safe_fuel_warp_t1(
                        &f_loaded,
                        emp,
                        hostile_mfs,
                        (dst.x, dst.y),
                        freighter_warp,
                    );
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: dst.x,
                            y: dst.y,
                            planet_id: Some(dst.id),
                            target_fleet_id: None,
                            warp: w,
                            task: WaypointTask::UnloadAll,
                        }],
                    );
                    return true;
                }
            } else if can_load_colonists && (!is_ar || load_cols >= 500) {
                let w = safe_fuel_warp_t1(f, emp, hostile_mfs, (donor.x, donor.y), freighter_warp);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: donor.x,
                        y: donor.y,
                        planet_id: Some(donor.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::Transport(TransportOrder {
                            colonists: if is_ar {
                                CargoAction::LoadAmount(load_cols)
                            } else {
                                CargoAction::LoadAll
                            },
                            ..Default::default()
                        }),
                    }],
                );
                return true;
            }
        }
        false
    };

    if (f.cargo_colonists >= 100 || !skip_breeder_for_minerals) && try_breeder_ferry(orders) {
        return true;
    }

    // 2. P4 Spoke-to-Hub Fe/Bo/Ge mineral balancing (>160 kT spoke or >140 kT Ar/SpaceDock spoke -> starved SB, de-duplicated, Standard+).
    if profile.difficulty >= AiDifficulty::Standard
        && f.waypoints.len() < 2
        && f.cargo_colonists == 0
    {
        let cap_kt = fleet_cargo_capacity(f, emp);
        let used_kt = fleet_used_cargo(f);
        let max_dest_pend = if cap_kt < 1_500 { 3 } else { 2 };
        let is_expert = profile.difficulty == AiDifficulty::Expert;
        let ar_upg_target = if emp.race.prt == Prt::Ar {
            view.owned_planets
                .iter()
                .filter(|p| {
                    p.starbase.is_some_and(|sid| {
                        emp.designs
                            .iter()
                            .find(|d| d.id == sid)
                            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_some())
                    }) && freight_dest_counts.get(&p.id).copied().unwrap_or(0) < max_dest_pend
                        && (p.surface.germanium < 205
                            || p.surface.ironium < 100
                            || p.surface.boranium < 80)
                })
                .max_by_key(|p| {
                    let dist_pen = if is_expert {
                        ((p.x - f.x).hypot(p.y - f.y) / 4.0) as i32
                    } else {
                        0
                    };
                    p.population as i32 / 1_000 - dist_pen
                })
        } else {
            None
        };
        let starved_sb = view
            .owned_planets
            .iter()
            .filter(|p| {
                is_active_sb(p)
                    && freight_dest_counts.get(&p.id).copied().unwrap_or(0) < max_dest_pend
                    && (yard_head_stalled_minerals(p, emp).0
                        || p.surface.ironium < starved_fe_lim
                        || p.surface.boranium < 45
                        || p.surface.germanium < 45)
            })
            .max_by_key(|p| {
                let pending = freight_dest_counts.get(&p.id).copied().unwrap_or(0);
                let (st_any, st_fe) = yard_head_stalled_minerals(p, emp);
                let fe_urgent = if p.surface.ironium < 40 {
                    400
                } else if p.surface.ironium < 85 {
                    180
                } else {
                    0
                };
                let base_prio = if is_ar {
                    (p.population / 1_000) as i32
                        + if p.surface.ironium < 60 {
                            500
                        } else {
                            fe_urgent
                        }
                } else {
                    p.factories as i32 + fe_urgent
                };
                let dist_pen = if is_expert {
                    ((p.x - f.x).hypot(p.y - f.y) / 4.0) as i32
                } else {
                    0
                };
                (
                    std::cmp::Reverse(pending),
                    st_fe,
                    st_any,
                    base_prio - dist_pen,
                )
            })
            .or(ar_upg_target)
            .or_else(|| {
                let unbased_ge_needy = !is_ar
                    && view
                        .owned_planets
                        .iter()
                        .any(|p| p.surface.germanium >= 500)
                    && view.owned_planets.iter().any(|p| {
                        p.starbase.is_none()
                            && p.population >= 40_000
                            && p.surface.germanium < 160
                            && freight_dest_counts.get(&p.id).copied().unwrap_or(0) < 2
                    });
                if !is_expert || (unbased_ge_needy && f.id.is_multiple_of(3)) {
                    return None;
                }
                // Proactive spoke drain: target nearest active starbased hub with <600 kT lowest mineral.
                view.owned_planets
                    .iter()
                    .filter(|p| {
                        is_active_sb(p)
                            && freight_dest_counts.get(&p.id).copied().unwrap_or(0) < max_dest_pend
                            && (p.surface.ironium < 600
                                || p.surface.boranium < 600
                                || p.surface.germanium < 600)
                    })
                    .min_by_key(|p| {
                        let dist = (p.x - f.x).hypot(p.y - f.y) as i32;
                        let min_m = p
                            .surface
                            .ironium
                            .min(p.surface.boranium)
                            .min(p.surface.germanium) as i32;
                        dist + min_m / 2
                    })
            })
            .or_else(|| {
                view.owned_planets
                    .iter()
                    .filter(|p| {
                        is_active_sb(p)
                            && (yard_head_stalled_minerals(p, emp).0
                                || p.surface.ironium < starved_fe_lim
                                || p.surface.boranium < 45
                                || p.surface.germanium < 45)
                    })
                    .max_by_key(|p| {
                        let (st_any, st_fe) = yard_head_stalled_minerals(p, emp);
                        (
                            st_fe,
                            st_any,
                            if is_ar { p.population } else { p.factories },
                        )
                    })
            });
        if let Some(dst_sb) = starved_sb {
            let (dst_stalled_any, dst_stalled_on_fe) = yard_head_stalled_minerals(dst_sb, emp);
            let (def_fe, def_bo, def_ge) = yard_head_deficit(dst_sb, emp);
            let dst_is_ar_sd = is_ar && !planet_has_unlimited_dock(dst_sb, emp);
            let (mut want_fe_lim, mut want_bo_lim, mut want_ge_lim) = if dst_is_ar_sd {
                (100u32, 80u32, 210u32)
            } else if is_ar
                && (dst_sb.surface.ironium < 120
                    || dst_sb.surface.boranium < 55
                    || dst_sb.surface.germanium < 55
                    || dst_stalled_any)
            {
                (320u32, 120u32, 120u32)
            } else if dst_sb.surface.ironium < 85
                || dst_sb.surface.boranium < 55
                || dst_sb.surface.germanium < 55
                || dst_stalled_any
            {
                (180u32, 100u32, 100u32)
            } else {
                (500u32, 500u32, 500u32)
            };
            if !dst_is_ar_sd && (dst_stalled_on_fe || dst_stalled_any || view.year >= 2460) {
                want_fe_lim = want_fe_lim.max(
                    dst_sb
                        .surface
                        .ironium
                        .saturating_add(def_fe)
                        .saturating_add(240)
                        .max(if is_ar { 480 } else { 320 }),
                );
                if def_bo > 0 {
                    want_bo_lim = want_bo_lim.max(
                        dst_sb
                            .surface
                            .boranium
                            .saturating_add(def_bo)
                            .saturating_add(100),
                    );
                }
                if def_ge > 0 {
                    want_ge_lim = want_ge_lim.max(
                        dst_sb
                            .surface
                            .germanium
                            .saturating_add(def_ge)
                            .saturating_add(100),
                    );
                }
            }
            if used_kt >= 40 {
                let w =
                    safe_fuel_warp_t1(f, emp, hostile_mfs, (dst_sb.x, dst_sb.y), freighter_warp);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: dst_sb.x,
                        y: dst_sb.y,
                        planet_id: Some(dst_sb.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::UnloadAll,
                    }],
                );
                return true;
            }
            let max_r = if view.width >= 1200.0 && fleet_has_ramscoop(f, emp) {
                if is_expert {
                    750.0f32
                } else {
                    view.width
                }
            } else if view.width >= 1200.0 {
                700.0f32
            } else {
                360.0f32
            };
            let spoke_thresholds = |p: &Planet| -> (u32, u32) {
                let is_space_dock = p.starbase.is_some_and(|sbid| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == sbid)
                        .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_some())
                });
                if p.starbase.is_none() {
                    if dst_sb.surface.ironium < 40 || dst_stalled_on_fe {
                        (90, 25)
                    } else {
                        (160, 70)
                    }
                } else if is_ar && !planet_has_unlimited_dock(p, emp) {
                    if p.surface.germanium >= 165 && p.population >= 40_000 {
                        (155, 125)
                    } else {
                        (45, 10)
                    }
                } else if is_ar {
                    (280, 140)
                } else if is_space_dock {
                    (140, 45)
                } else {
                    (450, 220)
                }
            };
            let ar_sd_protect_ge = |p: &Planet| -> bool {
                emp.race.prt == Prt::Ar
                    && p.surface.germanium >= 90
                    && dst_sb.surface.germanium >= 55
                    && p.starbase.is_some_and(|sbid| {
                        emp.designs
                            .iter()
                            .find(|d| d.id == sbid)
                            .is_some_and(|sd| hull_spec(sd.hull).dock_capacity.is_some())
                    })
            };
            let has_donor_surplus = |p: &Planet, dst_sb: &Planet| -> bool {
                let (min_surplus, _) = spoke_thresholds(p);
                let drain_thresh = if !dst_stalled_any
                    && dst_sb.surface.ironium >= 55
                    && dst_sb.surface.boranium >= 55
                    && dst_sb.surface.germanium >= 55
                {
                    min_surplus.max(250)
                } else {
                    min_surplus
                };
                (dst_sb.surface.ironium < want_fe_lim && p.surface.ironium > drain_thresh)
                    || (dst_sb.surface.boranium < want_bo_lim && p.surface.boranium > drain_thresh)
                    || (!ar_sd_protect_ge(p)
                        && dst_sb.surface.germanium < want_ge_lim
                        && p.surface.germanium > drain_thresh)
            };
            let need_fe_most = dst_stalled_on_fe || dst_sb.surface.ironium < want_fe_lim;
            let pick_spoke = |allow_claimed: bool, r_lim: f32| {
                let r2_lim = r_lim * r_lim;
                view.owned_planets
                    .iter()
                    .filter(|p| {
                        p.id != dst_sb.id
                            && (allow_claimed || !claimed_freight_srcs.contains(&p.id))
                            && (!allow_claimed || p.surface.total() > 1_200)
                            && ((p.x - dst_sb.x).powi(2) + (p.y - dst_sb.y).powi(2)) <= r2_lim
                            && has_donor_surplus(p, dst_sb)
                    })
                    .max_by_key(|p| {
                        let (_, keep_reserve) = spoke_thresholds(p);
                        let fe_s = p
                            .surface
                            .ironium
                            .saturating_sub(keep_reserve)
                            .min(cap_kt * 2);
                        let bo_s = p.surface.boranium.saturating_sub(keep_reserve).min(cap_kt);
                        let ge_s = p.surface.germanium.saturating_sub(keep_reserve).min(cap_kt);
                        let surplus = if need_fe_most {
                            fe_s.saturating_mul(4)
                                .saturating_add(bo_s)
                                .saturating_add(ge_s)
                        } else {
                            (fe_s + bo_s + ge_s).min(cap_kt * 3)
                        };
                        let sb_pen = if is_ar
                            && planet_has_unlimited_dock(p, emp)
                            && dst_sb.surface.ironium < 120
                            && p.surface.ironium >= 600
                            && !yard_head_stalled_minerals(p, emp).0
                        {
                            250i32
                        } else if p.starbase.is_some()
                            && (!is_ar || planet_has_unlimited_dock(p, emp))
                        {
                            1_200i32
                        } else {
                            0
                        };
                        let dist_pickup = (p.x - f.x).hypot(p.y - f.y);
                        let dist_haul = if is_expert {
                            (p.x - dst_sb.x).hypot(p.y - dst_sb.y) * 1.5
                        } else {
                            0.0
                        };
                        let dist = (dist_pickup * 2.0 + dist_haul) as i32;
                        surplus as i32 - sb_pen - dist
                    })
            };
            if is_ar {
                enum ArFreightSrc<'a> {
                    Owned(&'a Planet),
                    Unowned(&'a PlanetReportView),
                }
                let score_owned = |p: &Planet| -> Option<(i32, u32)> {
                    let (_, keep_reserve) = spoke_thresholds(p);
                    let fe_avail = if dst_sb.surface.ironium < want_fe_lim {
                        p.surface.ironium.saturating_sub(keep_reserve).min(cap_kt)
                    } else {
                        0
                    };
                    let bo_avail = if dst_sb.surface.boranium < want_bo_lim {
                        p.surface.boranium.saturating_sub(keep_reserve).min(cap_kt)
                    } else {
                        0
                    };
                    let ge_avail = if !ar_sd_protect_ge(p) && dst_sb.surface.germanium < want_ge_lim
                    {
                        p.surface.germanium.saturating_sub(keep_reserve).min(cap_kt)
                    } else {
                        0
                    };
                    if fe_avail.saturating_add(bo_avail).saturating_add(ge_avail) < 30 {
                        return None;
                    }
                    let sb_pen = if planet_has_unlimited_dock(p, emp)
                        && dst_sb.surface.ironium < 120
                        && p.surface.ironium >= 600
                        && !yard_head_stalled_minerals(p, emp).0
                    {
                        250i32
                    } else if p.starbase.is_some() && planet_has_unlimited_dock(p, emp) {
                        1_200i32
                    } else {
                        0
                    };
                    let dist = ((p.x - f.x).hypot(p.y - f.y) * 2.0
                        + (p.x - dst_sb.x).hypot(p.y - dst_sb.y) * 1.5)
                        as i32;
                    let sc = (fe_avail
                        .saturating_mul(6)
                        .saturating_add(bo_avail)
                        .saturating_add(ge_avail)) as i32
                        - sb_pen
                        - dist;
                    Some((sc, fe_avail))
                };
                let pick_ar_owned = |allow_shared: bool,
                                     r_lim: f32,
                                     min_fe_req: u32|
                 -> Option<(i32, u32, &Planet)> {
                    let r2_lim = r_lim * r_lim;
                    view.owned_planets
                        .iter()
                        .filter(|p| {
                            p.id != dst_sb.id
                                && (!claimed_freight_srcs.contains(&p.id)
                                    || (allow_shared && p.surface.ironium >= cap_kt.min(900)))
                                && ((p.x - dst_sb.x).powi(2) + (p.y - dst_sb.y).powi(2)) <= r2_lim
                                && has_donor_surplus(p, dst_sb)
                        })
                        .filter_map(|p| {
                            let (sc, fe_a) = score_owned(p)?;
                            (fe_a >= min_fe_req).then_some((sc, fe_a, p))
                        })
                        .max_by_key(|c| (c.0, c.1, c.2.id))
                };
                let pick_ar_unowned = |allow_shared: bool,
                                       min_fe_req: u32|
                 -> Option<(i32, u32, &PlanetReportView)> {
                    view.planet_reports
                        .iter()
                        .filter_map(|pr| {
                            let intel = pr.intel.as_ref()?;
                            if intel.owner.is_some() {
                                return None;
                            }
                            let hostile_near = view.scanned_fleets.iter().any(|sf| {
                                is_hostile_empire(view, sf.owner)
                                    && sf.total_ships > 0
                                    && (sf.x - pr.x).hypot(sf.y - pr.y) < 50.0
                            });
                            if hostile_near {
                                return None;
                            }
                            let s = intel.surface?;
                            let can_share = allow_shared && s.ironium >= cap_kt.min(900);
                            if claimed_freight_srcs.contains(&pr.id) && !can_share {
                                return None;
                            }
                            let fe_avail =
                                if dst_sb.surface.ironium < want_fe_lim && s.ironium >= 60 {
                                    s.ironium.min(cap_kt)
                                } else {
                                    0
                                };
                            let bo_avail =
                                if dst_sb.surface.boranium < want_bo_lim && s.boranium >= 50 {
                                    s.boranium.min(cap_kt)
                                } else {
                                    0
                                };
                            let ge_avail =
                                if dst_sb.surface.germanium < want_ge_lim && s.germanium >= 50 {
                                    s.germanium.min(cap_kt)
                                } else {
                                    0
                                };
                            if fe_avail < min_fe_req
                                || (fe_avail == 0 && bo_avail == 0 && ge_avail == 0)
                            {
                                return None;
                            }
                            let dist = ((pr.x - f.x).hypot(pr.y - f.y) * 2.0
                                + (pr.x - dst_sb.x).hypot(pr.y - dst_sb.y) * 1.5)
                                as i32;
                            let sc = (fe_avail
                                .saturating_mul(6)
                                .saturating_add(bo_avail)
                                .saturating_add(ge_avail))
                                as i32
                                - dist;
                            Some((sc, fe_avail, pr))
                        })
                        .max_by_key(|c| (c.0, c.1, c.2.id))
                };

                let best_owned = if cap_kt >= 600 && need_fe_most {
                    pick_ar_owned(false, max_r, 120)
                        .or_else(|| pick_ar_owned(true, max_r, 120))
                        .or_else(|| pick_ar_owned(false, max_r, 40))
                        .or_else(|| pick_ar_owned(true, view.width, 40))
                        .or_else(|| pick_ar_owned(true, view.width, 0))
                } else if need_fe_most {
                    pick_ar_owned(false, max_r, 40)
                        .or_else(|| pick_ar_owned(true, view.width, 40))
                        .or_else(|| pick_ar_owned(true, view.width, 0))
                } else {
                    pick_ar_owned(false, max_r, 0).or_else(|| pick_ar_owned(true, view.width, 0))
                };
                let best_unowned = if cap_kt >= 600 && need_fe_most {
                    pick_ar_unowned(false, 120)
                        .or_else(|| pick_ar_unowned(true, 120))
                        .or_else(|| pick_ar_unowned(false, 60))
                        .or_else(|| pick_ar_unowned(true, 60))
                } else if need_fe_most {
                    pick_ar_unowned(false, 60).or_else(|| pick_ar_unowned(true, 60))
                } else {
                    pick_ar_unowned(false, 0).or_else(|| pick_ar_unowned(true, 0))
                };
                let chosen_src = match (best_owned, best_unowned) {
                    (Some((os, ofe, op)), Some((us, ufe, up))) => {
                        if (need_fe_most && ofe < 40 && ufe >= 60) || us > os {
                            Some(ArFreightSrc::Unowned(up))
                        } else {
                            Some(ArFreightSrc::Owned(op))
                        }
                    }
                    (Some((_, _, op)), None) => Some(ArFreightSrc::Owned(op)),
                    (None, Some((_, _, up))) => Some(ArFreightSrc::Unowned(up)),
                    (None, None) => None,
                };
                match chosen_src {
                    Some(ArFreightSrc::Owned(src)) => {
                        let (min_surplus, keep_reserve) = spoke_thresholds(src);
                        let mut rem = cap_kt;
                        let mut want_fe = if dst_sb.surface.ironium < want_fe_lim
                            && src.surface.ironium > min_surplus
                        {
                            (src.surface.ironium - keep_reserve).min(rem)
                        } else {
                            0
                        };
                        rem = rem.saturating_sub(want_fe);
                        let mut want_bo = if dst_sb.surface.boranium < want_bo_lim
                            && src.surface.boranium > min_surplus
                        {
                            (src.surface.boranium - keep_reserve).min(rem)
                        } else {
                            0
                        };
                        rem = rem.saturating_sub(want_bo);
                        let mut want_ge = if !ar_sd_protect_ge(src)
                            && dst_sb.surface.germanium < want_ge_lim
                            && src.surface.germanium > min_surplus
                        {
                            (src.surface.germanium - keep_reserve).min(rem)
                        } else {
                            0
                        };
                        rem = rem.saturating_sub(want_ge);
                        if rem >= 40 {
                            if dst_sb.surface.ironium < 200 {
                                let extra = src
                                    .surface
                                    .ironium
                                    .saturating_sub(keep_reserve + want_fe)
                                    .min(rem);
                                want_fe += extra;
                                rem = rem.saturating_sub(extra);
                            }
                            if !ar_sd_protect_ge(src) && dst_sb.surface.germanium < 200 && rem > 0 {
                                let extra = src
                                    .surface
                                    .germanium
                                    .saturating_sub(keep_reserve + want_ge)
                                    .min(rem);
                                want_ge += extra;
                                rem = rem.saturating_sub(extra);
                            }
                            if dst_sb.surface.boranium < 200 && rem > 0 {
                                let extra = src
                                    .surface
                                    .boranium
                                    .saturating_sub(keep_reserve + want_bo)
                                    .min(rem);
                                want_bo += extra;
                            }
                        }
                        if want_fe + want_bo + want_ge >= 30 {
                            let w1 = safe_fuel_warp_t1(
                                f,
                                emp,
                                hostile_mfs,
                                (src.x, src.y),
                                freighter_warp,
                            );
                            let w2 = safe_fuel_warp_t1(
                                f,
                                emp,
                                hostile_mfs,
                                (dst_sb.x, dst_sb.y),
                                freighter_warp,
                            );
                            orders.fleet_waypoints.insert(
                                f.id,
                                vec![
                                    Waypoint {
                                        x: src.x,
                                        y: src.y,
                                        planet_id: Some(src.id),
                                        target_fleet_id: None,
                                        warp: w1,
                                        task: WaypointTask::Transport(TransportOrder {
                                            ironium: if want_fe > 0 {
                                                CargoAction::SetWaypointTo(want_fe)
                                            } else {
                                                CargoAction::NoAction
                                            },
                                            boranium: if want_bo > 0 {
                                                CargoAction::SetWaypointTo(want_bo)
                                            } else {
                                                CargoAction::NoAction
                                            },
                                            germanium: if want_ge > 0 {
                                                CargoAction::SetWaypointTo(want_ge)
                                            } else {
                                                CargoAction::NoAction
                                            },
                                            ..Default::default()
                                        }),
                                    },
                                    Waypoint {
                                        x: dst_sb.x,
                                        y: dst_sb.y,
                                        planet_id: Some(dst_sb.id),
                                        target_fleet_id: None,
                                        warp: w2,
                                        task: WaypointTask::UnloadAll,
                                    },
                                ],
                            );
                            return true;
                        }
                    }
                    Some(ArFreightSrc::Unowned(u_src)) => {
                        let w1 = safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (u_src.x, u_src.y),
                            freighter_warp,
                        );
                        let w2 = safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (dst_sb.x, dst_sb.y),
                            freighter_warp,
                        );
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![
                                Waypoint {
                                    x: u_src.x,
                                    y: u_src.y,
                                    planet_id: Some(u_src.id),
                                    target_fleet_id: None,
                                    warp: w1,
                                    task: WaypointTask::Transport(TransportOrder {
                                        ironium: if dst_sb.surface.ironium < want_fe_lim {
                                            CargoAction::LoadAll
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        boranium: if dst_sb.surface.boranium < want_bo_lim {
                                            let want = want_bo_lim
                                                .saturating_sub(dst_sb.surface.boranium)
                                                .min((cap_kt / 2).max(1));
                                            CargoAction::LoadAmount(want)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        germanium: if dst_sb.surface.germanium < want_ge_lim {
                                            let want = want_ge_lim
                                                .saturating_sub(dst_sb.surface.germanium)
                                                .min((cap_kt / 2).max(1));
                                            CargoAction::LoadAmount(want)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        colonists: CargoAction::NoAction,
                                        fuel: CargoAction::NoAction,
                                    }),
                                },
                                Waypoint {
                                    x: dst_sb.x,
                                    y: dst_sb.y,
                                    planet_id: Some(dst_sb.id),
                                    target_fleet_id: None,
                                    warp: w2,
                                    task: WaypointTask::UnloadAll,
                                },
                            ],
                        );
                        return true;
                    }
                    None => {}
                }
                if used_kt > 0 {
                    let w = safe_fuel_warp_t1(
                        f,
                        emp,
                        hostile_mfs,
                        (dst_sb.x, dst_sb.y),
                        freighter_warp,
                    );
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: dst_sb.x,
                            y: dst_sb.y,
                            planet_id: Some(dst_sb.id),
                            target_fleet_id: None,
                            warp: w,
                            task: WaypointTask::UnloadAll,
                        }],
                    );
                    return true;
                }
            } else {
                let rich_spoke = pick_spoke(false, max_r)
                    .or_else(|| pick_spoke(false, view.width))
                    .or_else(|| pick_spoke(true, view.width));
                if let Some(src) = rich_spoke {
                    let (min_surplus, keep_reserve) = spoke_thresholds(src);
                    let mut rem = cap_kt;
                    let mut want_fe = if dst_sb.surface.ironium < want_fe_lim
                        && src.surface.ironium > min_surplus
                    {
                        (src.surface.ironium - keep_reserve).min(rem)
                    } else {
                        0
                    };
                    rem = rem.saturating_sub(want_fe);
                    let mut want_bo = if dst_sb.surface.boranium < want_bo_lim
                        && src.surface.boranium > min_surplus
                    {
                        (src.surface.boranium - keep_reserve).min(rem)
                    } else {
                        0
                    };
                    rem = rem.saturating_sub(want_bo);
                    let mut want_ge = if !ar_sd_protect_ge(src)
                        && dst_sb.surface.germanium < want_ge_lim
                        && src.surface.germanium > min_surplus
                    {
                        (src.surface.germanium - keep_reserve).min(rem)
                    } else {
                        0
                    };
                    rem = rem.saturating_sub(want_ge);
                    // Top off remaining freighter capacity with any surplus mineral on the spoke when hub < 200 kT.
                    if rem >= 40 {
                        if dst_sb.surface.ironium < 200 {
                            let extra = src
                                .surface
                                .ironium
                                .saturating_sub(keep_reserve + want_fe)
                                .min(rem);
                            want_fe += extra;
                            rem = rem.saturating_sub(extra);
                        }
                        if !ar_sd_protect_ge(src) && dst_sb.surface.germanium < 200 && rem > 0 {
                            let extra = src
                                .surface
                                .germanium
                                .saturating_sub(keep_reserve + want_ge)
                                .min(rem);
                            want_ge += extra;
                            rem = rem.saturating_sub(extra);
                        }
                        if dst_sb.surface.boranium < 200 && rem > 0 {
                            let extra = src
                                .surface
                                .boranium
                                .saturating_sub(keep_reserve + want_bo)
                                .min(rem);
                            want_bo += extra;
                        }
                    }
                    if want_fe + want_bo + want_ge >= 30 {
                        let w1 =
                            safe_fuel_warp_t1(f, emp, hostile_mfs, (src.x, src.y), freighter_warp);
                        let w2 = safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (dst_sb.x, dst_sb.y),
                            freighter_warp,
                        );
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![
                                Waypoint {
                                    x: src.x,
                                    y: src.y,
                                    planet_id: Some(src.id),
                                    target_fleet_id: None,
                                    warp: w1,
                                    task: WaypointTask::Transport(TransportOrder {
                                        ironium: if want_fe > 0 {
                                            CargoAction::SetWaypointTo(want_fe)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        boranium: if want_bo > 0 {
                                            CargoAction::SetWaypointTo(want_bo)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        germanium: if want_ge > 0 {
                                            CargoAction::SetWaypointTo(want_ge)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        ..Default::default()
                                    }),
                                },
                                Waypoint {
                                    x: dst_sb.x,
                                    y: dst_sb.y,
                                    planet_id: Some(dst_sb.id),
                                    target_fleet_id: None,
                                    warp: w2,
                                    task: WaypointTask::UnloadAll,
                                },
                            ],
                        );
                        return true;
                    }
                } else if dst_sb.surface.ironium < want_fe_lim
                    || dst_sb.surface.boranium < want_bo_lim
                    || dst_sb.surface.germanium < want_ge_lim
                {
                    // Remote miners pile minerals on rich unowned worlds; haul them back to active shipyards!
                    if let Some(u_src) = view
                        .planet_reports
                        .iter()
                        .filter(|pr| {
                            let dist_round = (pr.x - f.x).hypot(pr.y - f.y)
                                + (pr.x - dst_sb.x).hypot(pr.y - dst_sb.y);
                            !claimed_freight_srcs.contains(&pr.id)
                                && (is_ar || dist_round <= max_r * 2.2)
                                && pr.intel.as_ref().is_some_and(|i| {
                                    i.owner.is_none()
                                        && i.surface.is_some_and(|s| {
                                            (dst_sb.surface.ironium < want_fe_lim
                                                && s.ironium >= 60)
                                                || (dst_sb.surface.boranium < want_bo_lim
                                                    && s.boranium >= 50)
                                                || (dst_sb.surface.germanium < want_ge_lim
                                                    && s.germanium >= 50)
                                        })
                                })
                        })
                        .max_by_key(|pr| {
                            let s = pr
                                .intel
                                .as_ref()
                                .and_then(|i| i.surface)
                                .unwrap_or_default();
                            let need_fe = if dst_sb.surface.ironium < want_fe_lim {
                                s.ironium
                            } else {
                                0
                            };
                            let need_bo = if dst_sb.surface.boranium < want_bo_lim {
                                s.boranium
                            } else {
                                0
                            };
                            let need_ge = if dst_sb.surface.germanium < want_ge_lim {
                                s.germanium
                            } else {
                                0
                            };
                            let score_kt = need_fe
                                .saturating_mul(2)
                                .saturating_add(need_bo)
                                .saturating_add(need_ge)
                                .min(cap_kt * 3);
                            let dist = ((pr.x - f.x).hypot(pr.y - f.y)
                                + (pr.x - dst_sb.x).hypot(pr.y - dst_sb.y))
                                as i32;
                            score_kt as i32 - dist
                        })
                    {
                        let w1 = safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (u_src.x, u_src.y),
                            freighter_warp,
                        );
                        let w2 = safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (dst_sb.x, dst_sb.y),
                            freighter_warp,
                        );
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![
                                Waypoint {
                                    x: u_src.x,
                                    y: u_src.y,
                                    planet_id: Some(u_src.id),
                                    target_fleet_id: None,
                                    warp: w1,
                                    task: WaypointTask::Transport(TransportOrder {
                                        ironium: if dst_sb.surface.ironium < want_fe_lim {
                                            CargoAction::LoadAll
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        boranium: if dst_sb.surface.boranium < want_bo_lim {
                                            let want = want_bo_lim
                                                .saturating_sub(dst_sb.surface.boranium)
                                                .min((cap_kt / 2).max(1));
                                            CargoAction::LoadAmount(want)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        germanium: if dst_sb.surface.germanium < want_ge_lim {
                                            let want = want_ge_lim
                                                .saturating_sub(dst_sb.surface.germanium)
                                                .min((cap_kt / 2).max(1));
                                            CargoAction::LoadAmount(want)
                                        } else {
                                            CargoAction::NoAction
                                        },
                                        colonists: CargoAction::NoAction,
                                        fuel: CargoAction::NoAction,
                                    }),
                                },
                                Waypoint {
                                    x: dst_sb.x,
                                    y: dst_sb.y,
                                    planet_id: Some(dst_sb.id),
                                    target_fleet_id: None,
                                    warp: w2,
                                    task: WaypointTask::UnloadAll,
                                },
                            ],
                        );
                        return true;
                    }
                }
            }
            if used_kt > 0 {
                let w =
                    safe_fuel_warp_t1(f, emp, hostile_mfs, (dst_sb.x, dst_sb.y), freighter_warp);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: dst_sb.x,
                        y: dst_sb.y,
                        planet_id: Some(dst_sb.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::UnloadAll,
                    }],
                );
                return true;
            }
        }
    }

    // 3. Fall back to Germanium freight haul when donor has excess Ge (de-duplicated across freighters).
    if f.waypoints.len() < 2 {
        let cap_kt = fleet_cargo_capacity(f, emp);
        let p_src = view
            .owned_planets
            .iter()
            .filter(|p| {
                p.surface.germanium >= 500
                    && (profile.difficulty < AiDifficulty::Standard
                        || !claimed_freight_srcs.contains(&p.id))
            })
            .max_by_key(|p| p.surface.germanium)
            .or_else(|| {
                view.owned_planets
                    .iter()
                    .filter(|p| {
                        p.surface.germanium >= 75
                            && (profile.difficulty < AiDifficulty::Standard
                                || !claimed_freight_srcs.contains(&p.id))
                    })
                    .max_by_key(|p| p.surface.germanium)
            })
            .or_else(|| {
                view.owned_planets
                    .iter()
                    .filter(|p| p.surface.germanium >= 500)
                    .max_by_key(|p| p.surface.germanium)
            });
        let p_dst = view
            .owned_planets
            .iter()
            .filter(|p| {
                let ge_sb_seed = !is_ar
                    && p.starbase.is_none()
                    && p.population >= 40_000
                    && p.surface.germanium < 160;
                (ge_sb_seed || p.surface.germanium < 30)
                    && (profile.difficulty < AiDifficulty::Standard
                        || freight_dest_counts.get(&p.id).copied().unwrap_or(0) < 2)
            })
            .max_by_key(|p| {
                let ge_sb_seed = !is_ar && p.starbase.is_none() && p.population >= 40_000;
                (ge_sb_seed, p.population)
            });
        if let (Some(src_p), Some(dst_p)) = (p_src, p_dst) {
            if src_p.id != dst_p.id {
                let load_ge = if src_p.surface.germanium >= 500 {
                    cap_kt.min(180).min(src_p.surface.germanium - 150)
                } else {
                    cap_kt
                        .min(90)
                        .min(src_p.surface.germanium.saturating_sub(25))
                        .max(60)
                };
                let w = safe_fuel_warp_t1(f, emp, hostile_mfs, (dst_p.x, dst_p.y), freighter_warp);
                if profile.difficulty < AiDifficulty::Standard {
                    orders.fleet_repeat_orders.insert(f.id, true);
                }
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![
                        Waypoint {
                            x: src_p.x,
                            y: src_p.y,
                            planet_id: Some(src_p.id),
                            target_fleet_id: None,
                            warp: w,
                            task: WaypointTask::Transport(TransportOrder {
                                germanium: CargoAction::SetWaypointTo(load_ge),
                                ..Default::default()
                            }),
                        },
                        Waypoint {
                            x: dst_p.x,
                            y: dst_p.y,
                            planet_id: Some(dst_p.id),
                            target_fleet_id: None,
                            warp: w,
                            task: WaypointTask::Transport(TransportOrder {
                                germanium: CargoAction::UnloadAll,
                                ..Default::default()
                            }),
                        },
                    ],
                );
                return true;
            }
        }
    }

    // 4. If mineral hauling had no available spoke, fall back to breeder colonist spreading so
    //    freighters never sit idle while colonies can grow faster.
    skip_breeder_for_minerals && try_breeder_ferry(orders)
}
