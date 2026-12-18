//! Frozen legacy AI benchmark (strictly unmodified reference).

use crate::rules::{
    compute_design_stats_for_race, hull_spec, mine_type_stats, validate_design_for_race,
};
use crate::state::{
    BattlePlan, BattleTactic, BuildQueueItem, CargoAction, ComponentId, DesignId, EmpireOrders,
    FleetId, FleetOp, HullId, Minefield, PlayerView, Prt, QueueItemKind, ShipDesign,
    SlotAssignment, TargetPriority, TechField, TransportOrder, Waypoint, WaypointTask,
};
use crate::turn::{
    fleet_cargo_capacity, fleet_free_warp, fleet_fuel_capacity, fleet_has_ramscoop, fleet_leg_fuel,
    fleet_used_cargo,
};
use rand::Rng;
use rand_chacha::ChaCha8Rng;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn plan_turn_legacy(view: &PlayerView, rng: &mut ChaCha8Rng) -> EmpireOrders {
    let mut orders = EmpireOrders::default();
    let emp = &view.empire;

    // 1. Cycle balanced tech focus every few levels.
    let min_field = TechField::ALL
        .iter()
        .copied()
        .min_by_key(|f| emp.tech.get(*f))
        .unwrap_or(TechField::Weapons);
    let desired_field = if (emp.race.prt == Prt::Ar && emp.tech.energy < 10)
        || (emp.race.prt == Prt::Pp && emp.tech.energy < 8)
    {
        TechField::Energy
    } else if view.year.is_multiple_of(3) {
        min_field
    } else if emp.tech.weapons < emp.tech.construction + 2 {
        TechField::Weapons
    } else {
        TechField::Construction
    };
    orders.research_field = Some(desired_field);
    orders.research_pct = Some(if view.owned_planets.len() >= 2 {
        30
    } else {
        25
    });

    // 2. Counter-Design Ship Blueprinting from scanned / seen enemy designs.
    let mut enemy_torpedo_weight = 0u32;
    let mut enemy_beam_weight = 0u32;
    for d in emp.seen_designs.values() {
        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
        for w in &st.weapons {
            if w.is_torpedo {
                enemy_torpedo_weight += w.count;
            } else {
                enemy_beam_weight += w.count;
            }
        }
    }

    let mut warship_design_id: Option<DesignId> = emp
        .designs
        .iter()
        .filter(|d| {
            compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
                && !hull_spec(d.hull).is_starbase
        })
        .max_by_key(|d| {
            compute_design_stats_for_race(d, &emp.tech, &emp.race)
                .cost
                .resources
        })
        .map(|d| d.id);

    let want_counter_beam = enemy_torpedo_weight > enemy_beam_weight;
    let want_hull = if emp.tech.construction >= hull_spec(HullId::Cruiser).req_construction {
        HullId::Cruiser
    } else if emp.tech.construction >= hull_spec(HullId::Destroyer).req_construction {
        HullId::Destroyer
    } else {
        HullId::Frigate
    };

    let already_has_modern = warship_design_id
        .and_then(|id| emp.designs.iter().find(|d| d.id == id))
        .map(|d| d.hull == want_hull)
        .unwrap_or(false);

    if emp.tech.construction >= 2 && !already_has_modern && emp.designs.len() < 18 {
        if let Some(new_d) = build_counter_design(emp, want_hull, want_counter_beam, view.year) {
            if validate_design_for_race(&new_d, &emp.tech, &emp.race).is_ok() {
                orders.new_designs.push(new_d);
            }
        }
    }

    let bomber_design_id: Option<DesignId> = emp
        .designs
        .iter()
        .filter(|d| {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            st.bomb_power > 0 || st.bomb_smart_pop > 0
        })
        .max_by_key(|d| {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            st.bomb_power + st.bomb_smart_pop
        })
        .map(|d| d.id);

    let want_best_bomb =
        if emp.race.prt != Prt::Is && emp.tech.weapons >= 5 && emp.tech.biotechnology >= 7 {
            ComponentId::SmartBomb
        } else if emp.tech.weapons >= 5 {
            ComponentId::LbuBomb
        } else {
            ComponentId::CherryBomb
        };
    let already_has_modern_bomber = bomber_design_id
        .and_then(|id| emp.designs.iter().find(|d| d.id == id))
        .map(|d| d.slots.iter().any(|s| s.component == want_best_bomb))
        .unwrap_or(false);
    if emp.tech.construction >= hull_spec(HullId::Bomber).req_construction
        && emp.tech.weapons >= 4
        && !already_has_modern_bomber
        && emp.designs.len() + orders.new_designs.len() < 18
    {
        if let Some(new_b) = build_bomber_design(emp, want_best_bomb, view.year) {
            if validate_design_for_race(&new_b, &emp.tech, &emp.race).is_ok() {
                orders.new_designs.push(new_b);
            }
        }
    }

    let scout_design_id = emp
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .map(|d| d.id);
    let colony_design_id = emp
        .designs
        .iter()
        .find(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).can_colonize)
        .map(|d| d.id);
    let miner_design_id = emp
        .designs
        .iter()
        .find(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate > 0)
        .map(|d| d.id);

    // 3. Manual Colony Build Queues (Mines, Factories when Germanium available, Starbases & Warships).
    let unvisited_count = view
        .planet_reports
        .iter()
        .filter(|pr| pr.intel.as_ref().and_then(|i| i.env).is_none())
        .count();
    let starbase_design_id = emp
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .map(|d| d.id);
    let colonizable: Vec<_> = view
        .planet_reports
        .iter()
        .filter(|pr| {
            let hab_ok = if emp.race.prt == Prt::Ca {
                pr.hab_after_terraform.unwrap_or(-45) >= 15
            } else {
                pr.hab_now.unwrap_or(-45) >= 35
            };
            pr.intel.as_ref().is_some_and(|i| i.owner.is_none()) && hab_ok
        })
        .collect();

    let colony_ships_owned: u32 = view
        .owned_fleets
        .iter()
        .map(|f| {
            f.ships
                .iter()
                .filter(|(did, _)| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == **did)
                        .map(|d| {
                            compute_design_stats_for_race(d, &emp.tech, &emp.race).can_colonize
                        })
                        .unwrap_or(false)
                })
                .map(|(_, &c)| c)
                .sum::<u32>()
        })
        .sum();
    let bomber_ships_owned: u32 = view
        .owned_fleets
        .iter()
        .map(|f| {
            f.ships
                .iter()
                .filter(|(did, _)| {
                    emp.designs
                        .iter()
                        .find(|d| d.id == **did)
                        .map(|d| {
                            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                            st.bomb_power > 0 || st.bomb_smart_pop > 0
                        })
                        .unwrap_or(false)
                })
                .map(|(_, &c)| c)
                .sum::<u32>()
        })
        .sum();

    for p in &view.owned_planets {
        if !p.queue.is_empty() {
            continue;
        }
        let mut q = Vec::new();
        let is_ar_col = emp.race.prt == Prt::Ar && p.is_orbital_colony;
        if !is_ar_col {
            let max_ops = (p.population / 1_000).max(1);
            if p.factories < max_ops && p.surface.germanium >= 16 {
                q.push(BuildQueueItem::new(QueueItemKind::Factory, 3));
            }
            if p.mines < max_ops {
                q.push(BuildQueueItem::new(QueueItemKind::Mine, 3));
            }
            if !p.has_scanner && p.population >= 40_000 && p.surface.germanium >= 70 {
                q.push(BuildQueueItem::new(QueueItemKind::Scanner, 1));
            }
            if emp.race.prt != Prt::Ca {
                if let Some(rep) = view.planet_reports.iter().find(|r| r.id == p.id) {
                    if let (Some(hn), Some(ha)) = (rep.hab_now, rep.hab_after_terraform) {
                        if ha > hn + 5 && p.factories >= 10 {
                            q.push(BuildQueueItem::new(QueueItemKind::Terraform, 2));
                        }
                    }
                }
            }
            if p.defenses < 12 && p.factories >= 12 {
                q.push(BuildQueueItem::new(QueueItemKind::Defense, 2));
            }
        }
        if p.starbase.is_none() {
            if is_ar_col || p.factories >= 12 {
                if let Some(sbid) = starbase_design_id {
                    q.push(BuildQueueItem::new(QueueItemKind::Starbase(sbid), 1));
                }
            }
        } else {
            if colony_ships_owned < colonizable.len().min(2) as u32 {
                if let Some(cid) = colony_design_id {
                    q.push(BuildQueueItem::new(QueueItemKind::Ship(cid), 1));
                }
            }
            if let Some(mid) = miner_design_id {
                if view.owned_fleets.len() < 5 && (is_ar_col || view.year.is_multiple_of(3)) {
                    q.push(BuildQueueItem::new(QueueItemKind::Ship(mid), 1));
                }
            }
            if unvisited_count > 3 && view.owned_fleets.len() < 4 {
                if let Some(sid) = scout_design_id {
                    q.push(BuildQueueItem::new(QueueItemKind::Ship(sid), 1));
                }
            }
            if let Some(bid) = bomber_design_id {
                if bomber_ships_owned < 4 || view.year.is_multiple_of(2) {
                    q.push(BuildQueueItem::new(QueueItemKind::Ship(bid), 1));
                }
            }
            if let Some(wid) = warship_design_id {
                q.push(BuildQueueItem::new(
                    QueueItemKind::Ship(wid),
                    if p.factories >= 15 { 2 } else { 1 },
                ));
            }
        }
        if !q.is_empty() {
            orders.planet_queues.insert(p.id, q);
        }
    }

    // 4. Merge co-located idle armed warships into task forces, then dispatch fleets.
    let mut idle_warships_by_pos: BTreeMap<(i32, i32), Vec<FleetId>> = BTreeMap::new();

    for f in &view.owned_fleets {
        let is_moving = f.waypoints.len() > 1
            || f.waypoints
                .first()
                .map(|w| (w.x - f.x).abs() > 0.5 || (w.y - f.y).abs() > 0.5)
                .unwrap_or(false);
        let is_strike = f.ships.iter().any(|(did, &cnt)| {
            cnt > 0
                && emp
                    .designs
                    .iter()
                    .find(|d| d.id == *did)
                    .map(|d| {
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        st.is_armed() || st.bomb_power > 0 || st.bomb_smart_pop > 0
                    })
                    .unwrap_or(false)
        });
        if !is_moving && is_strike {
            let key = ((f.x * 2.0).round() as i32, (f.y * 2.0).round() as i32);
            idle_warships_by_pos.entry(key).or_default().push(f.id);
        }
    }
    let mut merged_away: BTreeSet<FleetId> = BTreeSet::new();
    for fids in idle_warships_by_pos.values() {
        if fids.len() >= 2 {
            let host = fids[0];
            for &src in &fids[1..] {
                orders.fleet_ops.push(FleetOp::Merge {
                    source_fleet_id: src,
                    target_fleet_id: host,
                });
                merged_away.insert(src);
            }
        }
    }

    let mut claimed_targets: BTreeSet<u32> = BTreeSet::new();
    let enemy_worlds: Vec<_> = view
        .planet_reports
        .iter()
        .filter(|pr| {
            pr.intel
                .as_ref()
                .and_then(|i| i.owner)
                .map(|o| o != emp.id)
                .unwrap_or(false)
        })
        .collect();

    let hostile_mfs: Vec<&Minefield> = view
        .visible_minefields
        .iter()
        .filter(|mf| mf.owner != emp.id && mf.mines > 0)
        .collect();
    let threat_mf = hostile_mfs
        .iter()
        .find(|mf| {
            view.owned_planets
                .iter()
                .any(|p| (p.x - mf.x).powi(2) + (p.y - mf.y).powi(2) <= mf.mines as f32)
        })
        .copied();

    for f in &view.owned_fleets {
        if merged_away.contains(&f.id) {
            continue;
        }
        let is_moving = f.waypoints.len() > 1
            || f.waypoints
                .first()
                .map(|w| (w.x - f.x).abs() > 0.5 || (w.y - f.y).abs() > 0.5)
                .unwrap_or(false);
        if is_moving {
            continue;
        }
        let can_colonize = f.ships.iter().any(|(did, &cnt)| {
            cnt > 0
                && emp
                    .designs
                    .iter()
                    .find(|d| d.id == *did)
                    .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).can_colonize)
                    .unwrap_or(false)
        });
        let is_armed = f.ships.iter().any(|(did, &cnt)| {
            cnt > 0
                && emp
                    .designs
                    .iter()
                    .find(|d| d.id == *did)
                    .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed())
                    .unwrap_or(false)
        });

        let has_bombs = f.ships.iter().any(|(did, &cnt)| {
            cnt > 0
                && emp
                    .designs
                    .iter()
                    .find(|d| d.id == *did)
                    .map(|d| {
                        let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                        st.bomb_power > 0 || st.bomb_smart_pop > 0
                    })
                    .unwrap_or(false)
        });

        if can_colonize {
            if f.cargo_colonists < 100 {
                let free_kt = fleet_cargo_capacity(f, emp).saturating_sub(fleet_used_cargo(f));
                let orbit_own = view.owned_planets.iter().find(|p| {
                    (p.x - f.x).abs() < 0.5 && (p.y - f.y).abs() < 0.5 && p.population >= 3_500
                });
                if let Some(p) = orbit_own {
                    let take = 2_500u32
                        .min(free_kt * 100)
                        .min(p.population.saturating_sub(1_000));
                    if take >= 100 {
                        orders.fleet_ops.push(FleetOp::TransferCargo {
                            fleet_id: f.id,
                            planet_id: p.id,
                            ironium: 0,
                            boranium: 0,
                            germanium: 0,
                            colonists: take as i32,
                        });
                    } else {
                        continue;
                    }
                } else {
                    if let Some(src_p) = view
                        .owned_planets
                        .iter()
                        .filter(|p| p.population >= 3_500)
                        .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
                    {
                        let w = safe_fuel_warp(f, emp, &hostile_mfs, (src_p.x, src_p.y), 6);
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![Waypoint {
                                x: src_p.x,
                                y: src_p.y,
                                planet_id: Some(src_p.id),
                                target_fleet_id: None,
                                warp: w,
                                task: WaypointTask::Transport(TransportOrder {
                                    colonists: CargoAction::LoadAll,
                                    ..Default::default()
                                }),
                            }],
                        );
                    }
                    continue;
                }
            }

            let refuel_sb =
                if !fleet_has_ramscoop(f, emp) && f.fuel * 5 < fleet_fuel_capacity(f, emp) {
                    view.owned_planets
                        .iter()
                        .filter(|p| p.starbase.is_some())
                        .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
                } else {
                    None
                };

            if let Some(sb_p) = refuel_sb {
                let d = ((sb_p.x - f.x).powi(2) + (sb_p.y - f.y).powi(2)).sqrt();
                if d >= 0.5 {
                    let w = safe_fuel_warp(f, emp, &hostile_mfs, (sb_p.x, sb_p.y), 6);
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
                    continue;
                }
            }

            if let Some(best) = colonizable
                .iter()
                .filter(|pr| !claimed_targets.contains(&pr.id))
                .min_by_key(|pr| {
                    let d2 = ((pr.x - f.x).powi(2) + (pr.y - f.y).powi(2)) as i32;
                    d2 - pr.hab_now.unwrap_or(0) * 20
                })
            {
                claimed_targets.insert(best.id);
                let w = safe_fuel_warp(f, emp, &hostile_mfs, (best.x, best.y), 6);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: best.x,
                        y: best.y,
                        planet_id: Some(best.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::Colonize,
                    }],
                );
            }
        } else if !is_armed && !has_bombs {
            // Check if this is a Freighter and we have >= 2 owned colonies -> set standing supply loop!
            let is_freighter = f.ships.iter().any(|(did, &cnt)| {
                cnt > 0
                    && emp
                        .designs
                        .iter()
                        .find(|d| d.id == *did)
                        .map(|d| {
                            compute_design_stats_for_race(d, &emp.tech, &emp.race).cargo_capacity
                                >= 50
                        })
                        .unwrap_or(false)
            });
            if is_freighter && view.owned_planets.len() >= 2 && f.waypoints.len() < 2 {
                let p_src = view
                    .owned_planets
                    .iter()
                    .max_by_key(|p| p.surface.germanium);
                let p_dst = view.owned_planets.iter().max_by_key(|p| p.population);
                if let (Some(src_p), Some(dst_p)) = (p_src, p_dst) {
                    if src_p.id != dst_p.id {
                        let w = safe_fuel_warp(f, emp, &hostile_mfs, (dst_p.x, dst_p.y), 5);
                        orders.fleet_repeat_orders.insert(f.id, true);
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
                                        germanium: CargoAction::SetWaypointTo(50),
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
                        continue;
                    }
                }
            }
            // Scout planets whose habitability has not yet been orbited/surveyed
            let unvisited: Vec<_> = view
                .planet_reports
                .iter()
                .filter(|pr| {
                    pr.intel.as_ref().and_then(|i| i.env).is_none()
                        && !claimed_targets.contains(&pr.id)
                })
                .collect();
            if let Some(next_star) = unvisited.iter().min_by_key(|pr| {
                ((pr.x - f.x).powi(2) + (pr.y - f.y).powi(2)) as i32 + rng.gen_range(0..500)
            }) {
                claimed_targets.insert(next_star.id);
                let w = safe_fuel_warp(f, emp, &hostile_mfs, (next_star.x, next_star.y), 5);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: next_star.x,
                        y: next_star.y,
                        planet_id: Some(next_star.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::None,
                    }],
                );
            }
        } else if has_bombs
            && enemy_worlds
                .iter()
                .any(|pr| (pr.x - f.x).abs() < 0.5 && (pr.y - f.y).abs() < 0.5)
        {
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: f.x,
                    y: f.y,
                    planet_id: enemy_worlds
                        .iter()
                        .find(|pr| (pr.x - f.x).abs() < 0.5 && (pr.y - f.y).abs() < 0.5)
                        .map(|pr| pr.id),
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::Bombard,
                }],
            );
        } else if !fleet_has_ramscoop(f, emp) && f.fuel * 4 < fleet_fuel_capacity(f, emp) {
            if let Some(sb_p) = view
                .owned_planets
                .iter()
                .filter(|p| p.starbase.is_some())
                .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
            {
                if ((sb_p.x - f.x).powi(2) + (sb_p.y - f.y).powi(2)).sqrt() >= 0.5 {
                    let w = safe_fuel_warp(f, emp, &hostile_mfs, (sb_p.x, sb_p.y), 6);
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
                }
            }
        } else if let Some(mf) = threat_mf {
            let w = safe_fuel_warp(f, emp, &hostile_mfs, (mf.x, mf.y), 6);
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: mf.x,
                    y: mf.y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::None,
                }],
            );
            orders
                .fleet_battle_plans
                .insert(f.id, BattlePlan::default());
        } else if (f.total_ships() >= 3 || (has_bombs && f.total_ships() >= 2))
            && !enemy_worlds.is_empty()
        {
            if let Some(target) = enemy_worlds
                .iter()
                .min_by_key(|pr| ((pr.x - f.x).powi(2) + (pr.y - f.y).powi(2)) as i32)
            {
                let w = safe_fuel_warp(f, emp, &hostile_mfs, (target.x, target.y), 7);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: target.x,
                        y: target.y,
                        planet_id: Some(target.id),
                        target_fleet_id: None,
                        warp: w,
                        task: if has_bombs {
                            WaypointTask::Bombard
                        } else {
                            WaypointTask::None
                        },
                    }],
                );
                let bp = BattlePlan {
                    primary: TargetPriority::ArmedShips,
                    secondary: TargetPriority::Starbases,
                    tactic: if want_counter_beam {
                        BattleTactic::MaximizeDamage
                    } else {
                        BattleTactic::Kite
                    },
                    disengage_round: 4,
                    allow_mine_sweep: true,
                };
                orders.fleet_battle_plans.insert(f.id, bp);
            }
        } else if f.total_ships() >= 2 && enemy_worlds.is_empty() {
            // Sweep unvisited or stale stars when no live enemy world is visible
            let search_target = view
                .planet_reports
                .iter()
                .filter(|pr| {
                    !claimed_targets.contains(&pr.id)
                        && !view.owned_planets.iter().any(|op| op.id == pr.id)
                        && pr
                            .intel
                            .as_ref()
                            .map(|i| i.env.is_none() || i.last_seen_year + 8 <= view.year)
                            .unwrap_or(true)
                })
                .min_by_key(|pr| ((pr.x - f.x).powi(2) + (pr.y - f.y).powi(2)) as i32);
            if let Some(target) = search_target {
                claimed_targets.insert(target.id);
                let w = safe_fuel_warp(f, emp, &hostile_mfs, (target.x, target.y), 6);
                orders.fleet_waypoints.insert(
                    f.id,
                    vec![Waypoint {
                        x: target.x,
                        y: target.y,
                        planet_id: Some(target.id),
                        target_fleet_id: None,
                        warp: w,
                        task: WaypointTask::None,
                    }],
                );
            }
        }
    }

    // Touch warship_design_id cleanly in case no new design needed
    let _ = &mut warship_design_id;
    orders
}

fn safe_fuel_warp(
    f: &crate::state::Fleet,
    emp: &crate::state::Empire,
    hostile_mfs: &[&Minefield],
    dest: (f32, f32),
    desired_warp: u8,
) -> u8 {
    let mut max_w = safe_warp_for_segment(hostile_mfs, f.x, f.y, dest.0, dest.1, desired_warp);
    let free_w = fleet_free_warp(f, emp);
    let dist = ((dest.0 - f.x).powi(2) + (dest.1 - f.y).powi(2)).sqrt();
    if dist < 0.5 {
        return max_w;
    }
    while max_w > free_w && fleet_leg_fuel(f, emp, max_w, dist) > f.fuel {
        max_w -= 1;
    }
    max_w.max(1)
}

fn safe_warp_for_segment(
    hostile_mfs: &[&Minefield],
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    desired_warp: u8,
) -> u8 {
    let mut w = desired_warp;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len2 = dx * dx + dy * dy;
    for mf in hostile_mfs {
        let t = if len2 > 0.001 {
            (((mf.x - x0) * dx + (mf.y - y0) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cx = x0 + t * dx;
        let cy = y0 + t * dy;
        let d2 = (cx - mf.x).powi(2) + (cy - mf.y).powi(2);
        if d2 <= mf.mines as f32 {
            let safe = mine_type_stats(mf.mine_type).0;
            w = w.min(safe);
        }
    }
    w.max(1)
}

fn build_counter_design(
    emp: &crate::state::Empire,
    hull: HullId,
    beam_rush: bool,
    year: u32,
) -> Option<ShipDesign> {
    let engine = if emp.tech.propulsion >= 9 && emp.tech.energy >= 3 {
        ComponentId::TransGalacticScoop
    } else if emp.tech.propulsion >= 8 && emp.tech.energy >= 2 {
        ComponentId::SubGalacticScoop
    } else if emp.tech.propulsion >= 5 {
        ComponentId::DaddyLongLegs7
    } else if emp.tech.propulsion >= 3 {
        ComponentId::LongHump6
    } else {
        ComponentId::QuickJump5
    };
    let beam = if emp.tech.weapons >= 6 {
        ComponentId::PhaserBazooka
    } else if emp.tech.weapons >= 3 {
        ComponentId::XRayLaser
    } else {
        ComponentId::Laser
    };
    let torp = if emp.tech.weapons >= 6 && emp.tech.propulsion >= 4 {
        ComponentId::BetaTorpedo
    } else if emp.tech.weapons >= 3 && emp.tech.propulsion >= 2 {
        ComponentId::AlphaTorpedo
    } else {
        beam
    };
    let shield = if emp.tech.energy >= 3 {
        ComponentId::CowHideShield
    } else {
        ComponentId::MoleSkinShield
    };
    let weapon = if beam_rush { beam } else { torp };

    let mut slots = vec![SlotAssignment {
        slot_index: 0,
        component: engine,
        count: 1,
    }];
    match hull {
        HullId::Frigate => {
            slots.push(SlotAssignment {
                slot_index: 1,
                component: weapon,
                count: 2,
            });
            slots.push(SlotAssignment {
                slot_index: 2,
                component: shield,
                count: 2,
            });
            if emp.tech.energy >= 2 && emp.tech.electronics >= 5 {
                slots.push(SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::StealthCloak,
                    count: 1,
                });
            } else if emp.tech.electronics >= 4 {
                slots.push(SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::MoleScanner,
                    count: 1,
                });
            }
        }
        HullId::Destroyer => {
            slots.push(SlotAssignment {
                slot_index: 1,
                component: weapon,
                count: 2,
            });
            slots.push(SlotAssignment {
                slot_index: 2,
                component: beam,
                count: 2,
            });
            slots.push(SlotAssignment {
                slot_index: 3,
                component: shield,
                count: 2,
            });
            if emp.tech.electronics >= 2 {
                slots.push(SlotAssignment {
                    slot_index: 4,
                    component: if beam_rush {
                        ComponentId::Jammer10
                    } else {
                        ComponentId::BattleComputer
                    },
                    count: 2,
                });
            }
            if emp.tech.energy >= 2 && emp.tech.biotechnology >= 4 {
                slots.push(SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::MineDispenser50,
                    count: 1,
                });
            }
        }
        HullId::Cruiser => {
            slots.push(SlotAssignment {
                slot_index: 1,
                component: weapon,
                count: 3,
            });
            slots.push(SlotAssignment {
                slot_index: 2,
                component: weapon,
                count: 3,
            });
            slots.push(SlotAssignment {
                slot_index: 3,
                component: shield,
                count: 3,
            });
            if emp.tech.electronics >= 2 {
                slots.push(SlotAssignment {
                    slot_index: 5,
                    component: if beam_rush {
                        ComponentId::Jammer10
                    } else {
                        ComponentId::BattleComputer
                    },
                    count: 2,
                });
            }
        }
        _ => return None,
    }

    Some(ShipDesign {
        id: 0,
        name: format!(
            "{} Mk-{}",
            if beam_rush { "Interceptor" } else { "Lancer" },
            year - 2399
        ),
        hull,
        slots,
    })
}

fn build_bomber_design(
    emp: &crate::state::Empire,
    bomb: ComponentId,
    year: u32,
) -> Option<ShipDesign> {
    let engine = if emp.tech.propulsion >= 9 && emp.tech.energy >= 3 {
        ComponentId::TransGalacticScoop
    } else if emp.tech.propulsion >= 8 && emp.tech.energy >= 2 {
        ComponentId::SubGalacticScoop
    } else if emp.tech.propulsion >= 5 {
        ComponentId::DaddyLongLegs7
    } else if emp.tech.propulsion >= 3 {
        ComponentId::LongHump6
    } else {
        ComponentId::QuickJump5
    };
    let shield = if emp.tech.energy >= 3 {
        ComponentId::CowHideShield
    } else {
        ComponentId::MoleSkinShield
    };
    let scanner = if emp.tech.electronics >= 1 {
        ComponentId::RhinoScanner
    } else {
        ComponentId::BatScanner
    };
    Some(ShipDesign {
        id: 0,
        name: format!("Siege Bomber Mk-{}", year - 2399),
        hull: HullId::Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: engine,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: bomb,
                count: 2,
            },
            SlotAssignment {
                slot_index: 2,
                component: bomb,
                count: 2,
            },
            SlotAssignment {
                slot_index: 3,
                component: shield,
                count: 2,
            },
            SlotAssignment {
                slot_index: 4,
                component: scanner,
                count: 1,
            },
        ],
    })
}
