use crate::ai_common::{
    at_same_pos, dist_sq_i32, fleet_is_moving, is_ally_empire, is_hostile_empire, DesignIndex,
};
use crate::ai_t1;
use sim_core::rules::compute_design_stats_for_race;
use sim_core::state::{
    BuildQueueItem, Empire, EmpireOrders, Fleet, FleetId, PlanetId, PlanetReportView, PlayerView,
    Prt, QueueItemKind, Waypoint, WaypointTask,
};
use std::collections::{BTreeMap, BTreeSet};

pub type GatedPlanet = (PlanetId, f32, f32, u32, u32);

pub fn collect_gated_planets(view: &PlayerView) -> Vec<GatedPlanet> {
    let emp = &view.empire;
    let mut gated: Vec<GatedPlanet> = view
        .owned_planets
        .iter()
        .filter_map(|p| {
            let sbid = p.starbase?;
            let d = emp.designs.iter().find(|d| d.id == sbid)?;
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            if st.stargate_mass > 0 && st.stargate_range > 0 {
                Some((p.id, p.x, p.y, st.stargate_mass, st.stargate_range))
            } else {
                None
            }
        })
        .collect();
    if !view.ally_stargates.is_empty() {
        let report_xy: BTreeMap<PlanetId, (f32, f32)> =
            view.planet_reports.iter().map(|pr| (pr.id, (pr.x, pr.y))).collect();
        for (&pid, &(mass, range)) in &view.ally_stargates {
            if mass > 0 && range > 0 && !gated.iter().any(|g| g.0 == pid) {
                if let Some(&(x, y)) = report_xy.get(&pid) {
                    gated.push((pid, x, y, mass, range));
                }
            }
        }
    }
    gated
}

/// Returns a safe zero-fuel Stargate hop waypoint if `f` is currently orbiting a friendly gated
/// world and another owned gate brings it at least 25 ly closer to `dest` within safe range/mass.
pub fn try_stargate_shortcut_t3(
    f: &Fleet,
    emp: &Empire,
    dest: (f32, f32),
    gated: &[GatedPlanet],
) -> Option<Waypoint> {
    if emp.race.prt == Prt::He || gated.len() < 2 {
        return None;
    }
    if emp.race.prt != Prt::It && (f.cargo_colonists > 0 || f.cargo_minerals.total() > 0) {
        return None;
    }
    let src = gated
        .iter()
        .find(|g| (g.1 - f.x).abs() < 0.5 && (g.2 - f.y).abs() < 0.5)?;
    let max_ship_mass: u32 = f
        .ships
        .iter()
        .filter(|(_, &c)| c > 0)
        .filter_map(|(&did, _)| emp.designs.iter().find(|d| d.id == did))
        .map(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mass)
        .max()
        .unwrap_or(0);

    let cur_dist = ((dest.0 - src.1).powi(2) + (dest.1 - src.2).powi(2)).sqrt();
    let mut best: Option<(f32, &GatedPlanet)> = None;
    for dst in gated {
        if dst.0 == src.0 {
            continue;
        }
        let safe_mass = src.3.min(dst.3);
        let safe_range = src.4.min(dst.4);
        if safe_mass < 100_000 && max_ship_mass > safe_mass {
            continue;
        }
        let jump_dist = ((dst.1 - src.1).powi(2) + (dst.2 - src.2).powi(2)).sqrt();
        if safe_range < 100_000 && jump_dist > safe_range as f32 {
            continue;
        }
        let after_dist = ((dest.0 - dst.1).powi(2) + (dest.1 - dst.2).powi(2)).sqrt();
        if after_dist + 25.0 < cur_dist && best.is_none_or(|b| after_dist < b.0) {
            best = Some((after_dist, dst));
        }
    }

    best.map(|(_, dst)| Waypoint {
        x: dst.1,
        y: dst.2,
        planet_id: Some(dst.0),
        target_fleet_id: None,
        warp: 1,
        task: WaypointTask::Stargate {
            dest_planet_id: dst.0,
        },
    })
}

fn is_packet_kind(kind: QueueItemKind) -> bool {
    matches!(
        kind,
        QueueItemKind::PacketMixed
            | QueueItemKind::PacketIronium
            | QueueItemKind::PacketBoranium
            | QueueItemKind::PacketGermanium
    )
}

/// Inserts a manual packet queue item before any standing Auto* tail without clobbering partial build state.
fn queue_packet_before_auto(
    existing_queue: &[BuildQueueItem],
    orders: &mut EmpireOrders,
    planet_id: PlanetId,
    kind: QueueItemKind,
) {
    let base = orders
        .planet_queues
        .get(&planet_id)
        .map(|q| q.as_slice())
        .unwrap_or(existing_queue);
    if base.iter().any(|it| is_packet_kind(it.kind)) {
        return;
    }
    let mut updated = base.to_vec();
    let insert_idx = updated
        .iter()
        .position(|it| it.kind.is_auto())
        .unwrap_or(updated.len());
    updated.insert(insert_idx, BuildQueueItem::new(kind, 1));
    orders.planet_queues.insert(planet_id, updated);
}

/// Inserts an AR packet batch at queue head (index 0) after stripping stale packet orders.
fn queue_ar_packet_head(
    existing_queue: &[BuildQueueItem],
    orders: &mut EmpireOrders,
    planet_id: PlanetId,
    kind: QueueItemKind,
    count: u32,
) {
    let base = orders
        .planet_queues
        .get(&planet_id)
        .map(|q| q.as_slice())
        .unwrap_or(existing_queue);
    let mut updated: Vec<BuildQueueItem> = base
        .iter()
        .filter(|it| !is_packet_kind(it.kind))
        .cloned()
        .collect();
    updated.insert(0, BuildQueueItem::new(kind, count.max(1)));
    orders.planet_queues.insert(planet_id, updated);
}

/// Dispatches all PRT/LRT signature mechanics (Pp packets, Sd mines & detonation, Ar remote mining,
/// Ss stealth cargo stealing, Ca orbital terraforming/deterraforming) within `micro_left`.
pub fn plan_prt_signatures_t3(
    view: &PlayerView,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    enemy_worlds: &[&PlanetReportView],
    hostile_mfs: &[&sim_core::state::Minefield],
    claimed_targets: &mut BTreeSet<PlanetId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) -> BTreeSet<FleetId> {
    let didx = DesignIndex::new(&view.empire);
    plan_prt_signatures_t3_with_index(
        view,
        &didx,
        report_by_id,
        enemy_worlds,
        hostile_mfs,
        claimed_targets,
        orders,
        micro_left,
    )
}

fn eff_queue_has_ship(pl: &sim_core::state::Planet, orders: &EmpireOrders, is_ar: bool) -> bool {
    let q = if is_ar {
        orders
            .planet_queues
            .get(&pl.id)
            .map(|v| v.as_slice())
            .unwrap_or(&pl.queue)
    } else {
        &pl.queue
    };
    q.first()
        .is_some_and(|it| matches!(it.kind, QueueItemKind::Ship(_) | QueueItemKind::Starbase(_)))
}

fn plan_mass_driver_packets_t3(
    view: &PlayerView,
    didx: &DesignIndex<'_>,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    enemy_worlds: &[&PlanetReportView],
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let mut drivers: Vec<(PlanetId, f32, f32, u8, u32)> = Vec::new();
    for p in &view.owned_planets {
        let p_drv_warp = p
            .starbase
            .and_then(|sbid| didx.get(sbid))
            .map(|c| {
                if c.stats.driver_warp > 0 {
                    drivers.push((p.id, p.x, p.y, c.stats.driver_warp, p.surface.total()));
                }
                c.stats.driver_warp
            })
            .unwrap_or(0);
        let donor_has_ship_q = p.queue.first().is_some_and(|it| {
            matches!(it.kind, QueueItemKind::Ship(_) | QueueItemKind::Starbase(_))
        });
        // Safety clear: never keep firing persistent packets onto own planets lacking a fast-enough
        // catcher, or onto starved yards / shielded enemy starbase catchers that absorb free minerals.
        if let Some(dst_id) = p.packet_dest {
            if let Some(own_dst) = view.owned_planets.iter().find(|op| op.id == dst_id) {
                let dst_drv = own_dst
                    .starbase
                    .and_then(|sbid| didx.get(sbid))
                    .map(|c| c.stats.driver_warp)
                    .unwrap_or(0);
                if dst_drv == 0 || p.packet_warp > dst_drv + 1 {
                    orders.planet_packet_orders.insert(p.id, (None, 0));
                }
            } else {
                let dst_is_ally = report_by_id
                    .get(&dst_id)
                    .and_then(|pr| pr.intel.as_ref())
                    .and_then(|i| i.owner)
                    .is_some_and(|o| is_ally_empire(view, o));
                let target_has_sb = enemy_worlds
                    .iter()
                    .any(|ew| ew.id == dst_id && ew.intel.as_ref().is_some_and(|i| i.has_starbase));
                let yard_needs_fe = donor_has_ship_q && p.surface.ironium < 220;
                if dst_is_ally
                    || p.surface.total() < 200
                    || (yard_needs_fe && p.surface.boranium < 180 && p.surface.germanium < 200)
                    || (target_has_sb && p_drv_warp < 10)
                {
                    orders.planet_packet_orders.insert(p.id, (None, 0));
                }
            }
        }
        if emp.race.prt == Prt::Ar {
            let eff_has_dest = orders
                .planet_packet_orders
                .get(&p.id)
                .map(|(dst, _)| dst.is_some())
                .unwrap_or(p.packet_dest.is_some());
            if p_drv_warp == 0 || !eff_has_dest {
                let eff_q = orders
                    .planet_queues
                    .get(&p.id)
                    .map(|q| q.as_slice())
                    .unwrap_or(&p.queue);
                if eff_q.iter().any(|it| is_packet_kind(it.kind)) {
                    let cleaned: Vec<BuildQueueItem> = eff_q
                        .iter()
                        .filter(|it| !is_packet_kind(it.kind))
                        .cloned()
                        .collect();
                    orders.planet_queues.insert(p.id, cleaned);
                }
            }
        }
    }
    let mut in_flight_minerals: BTreeMap<PlanetId, (u32, u32, u32)> = BTreeMap::new();
    let mut claimed_off_dests: BTreeSet<PlanetId> = BTreeSet::new();
    for pk in &view.visible_packets {
        if pk.owner == emp.id {
            claimed_off_dests.insert(pk.dest_planet_id);
            let entry = in_flight_minerals
                .entry(pk.dest_planet_id)
                .or_insert((0, 0, 0));
            entry.0 = entry.0.saturating_add(pk.minerals.ironium);
            entry.1 = entry.1.saturating_add(pk.minerals.boranium);
            entry.2 = entry.2.saturating_add(pk.minerals.germanium);
        }
    }
    if emp.race.prt != Prt::Pp && drivers.len() < 2 {
        return;
    }
    let mut friendly_planet_targets: BTreeSet<PlanetId> = BTreeSet::new();
    for of in &view.owned_fleets {
        let is_col_or_troop = of.cargo_colonists > 0
            || of
                .ships
                .iter()
                .any(|(&did, &cnt)| cnt > 0 && didx.get(did).is_some_and(|c| c.stats.can_colonize));
        if is_col_or_troop {
            let wps = orders.fleet_waypoints.get(&of.id).unwrap_or(&of.waypoints);
            for w in wps {
                if let Some(pid) = w.planet_id {
                    friendly_planet_targets.insert(pid);
                }
            }
        }
    }
    let is_ar = emp.race.prt == Prt::Ar;
    let res_pct = orders.research_pct.unwrap_or(emp.research_pct).min(100) as u32;
    for p in &view.owned_planets {
        if *micro_left == 0 {
            break;
        }
        let Some(&(_, _, _, d_warp, _)) = drivers.iter().find(|d| d.0 == p.id) else {
            continue;
        };
        if p.surface.total() < 160 && !(is_ar && p.surface.ironium >= 115) {
            continue;
        }
        let avail_prod_res = if is_ar {
            let r = (sim_core::rules::planet_gross_resources(p, emp) * (100 - res_pct)) / 100;
            if r < 10 {
                continue;
            }
            r
        } else {
            0
        };
        let eff_q = orders
            .planet_queues
            .get(&p.id)
            .map(|q| q.as_slice())
            .unwrap_or(&p.queue);
        let head_rem: (u32, u32, u32) = if is_ar {
            if let Some(head) = eff_q.first() {
                if head.kind == QueueItemKind::MineralAlchemy {
                    continue;
                }
                let unit_mins = match head.kind {
                    QueueItemKind::Ship(did) => didx.get(did).map(|c| c.stats.cost.minerals),
                    QueueItemKind::Starbase(did) => didx.get(did).map(|c| {
                        let old_d = p.starbase.and_then(|oid| didx.get(oid).map(|oc| oc.design));
                        sim_core::rules::starbase_upgrade_cost_for_race(
                            old_d, c.design, &emp.tech, &emp.race,
                        )
                        .minerals
                    }),
                    _ => None,
                };
                unit_mins.map_or((0, 0, 0), |m| {
                    (
                        m.ironium.saturating_sub(head.partial_paid.minerals.ironium),
                        m.boranium
                            .saturating_sub(head.partial_paid.minerals.boranium),
                        m.germanium
                            .saturating_sub(head.partial_paid.minerals.germanium),
                    )
                })
            } else {
                (0, 0, 0)
            }
        } else {
            (0, 0, 0)
        };
        let donor_has_ship_q = eff_queue_has_ship(p, orders, is_ar);
        let cushion = if is_ar && donor_has_ship_q {
            50u32
        } else {
            0u32
        };
        let pkt_avail_fe = p.surface.ironium.saturating_sub(head_rem.0);
        let pkt_avail_bo = p.surface.boranium.saturating_sub(head_rem.1);
        let pkt_avail_ge = p.surface.germanium.saturating_sub(head_rem.2);
        let ar_spoke = is_ar && !crate::ai_t1::planet_has_unlimited_dock(p, emp);
        let ar_spoke_saving_sb = ar_spoke && p.surface.germanium >= 165 && p.population >= 40_000;
        let donor_min = if ar_spoke_saving_sb {
            240u32
        } else if donor_has_ship_q {
            if emp.race.prt == Prt::Pp {
                240u32
            } else if is_ar {
                320u32
            } else {
                280u32
            }
        } else if emp.race.prt == Prt::Pp {
            140u32
        } else if is_ar {
            115u32
        } else {
            180u32
        };
        let ge_donor_min = if ar_spoke { 350u32 } else { donor_min };
        let starved_dst = drivers
            .iter()
            .filter_map(|&(dst_id, _, _, dst_warp, _)| {
                if dst_id == p.id {
                    return None;
                }
                let op = view.owned_planets.iter().find(|op| op.id == dst_id)?;
                let dst_has_ship_q = eff_queue_has_ship(op, orders, is_ar);
                let ar_dst_unlim = is_ar && crate::ai_t1::planet_has_unlimited_dock(op, emp);
                if is_ar && !dst_has_ship_q && !ar_dst_unlim {
                    return None;
                }
                let (in_fe, in_bo, in_ge) = in_flight_minerals
                    .get(&dst_id)
                    .copied()
                    .unwrap_or((0, 0, 0));
                let fe_lim = if dst_has_ship_q {
                    if is_ar {
                        520u32
                    } else if view.year >= 2460 {
                        480u32
                    } else {
                        280u32
                    }
                } else if ar_dst_unlim {
                    320u32
                } else {
                    70u32
                };
                let bo_lim = if dst_has_ship_q {
                    if is_ar && emp.tech.construction >= 13 {
                        360u32
                    } else if is_ar {
                        180u32
                    } else {
                        120u32
                    }
                } else {
                    60u32
                };
                let ge_lim = if dst_has_ship_q { 100u32 } else { 60u32 };
                let eff_fe = op.surface.ironium.saturating_add(in_fe);
                let eff_bo = op.surface.boranium.saturating_add(in_bo);
                let eff_ge = op.surface.germanium.saturating_add(in_ge);
                if !dst_has_ship_q && !ar_dst_unlim && (in_fe + in_bo + in_ge) > 0 {
                    return None;
                }
                let need_fe = eff_fe < fe_lim
                    && p.surface.ironium >= donor_min
                    && (!is_ar || pkt_avail_fe >= 110 + cushion);
                let need_bo = eff_bo < bo_lim
                    && p.surface.boranium >= donor_min
                    && (!is_ar || pkt_avail_bo >= 110 + cushion);
                let need_ge = eff_ge < ge_lim
                    && p.surface.germanium >= ge_donor_min
                    && (!is_ar || pkt_avail_ge >= 110 + cushion);
                if !(need_fe || need_bo || need_ge) {
                    return None;
                }
                let kind = if dst_has_ship_q || ar_dst_unlim {
                    if need_fe {
                        QueueItemKind::PacketIronium
                    } else if need_bo {
                        QueueItemKind::PacketBoranium
                    } else {
                        QueueItemKind::PacketGermanium
                    }
                } else {
                    let mut choices: Vec<(u32, u8, QueueItemKind)> = Vec::new();
                    if need_ge {
                        choices.push((eff_ge, 0, QueueItemKind::PacketGermanium));
                    }
                    if need_fe {
                        choices.push((eff_fe, 1, QueueItemKind::PacketIronium));
                    }
                    if need_bo {
                        choices.push((eff_bo, 2, QueueItemKind::PacketBoranium));
                    }
                    choices.sort_by_key(|c| (c.0, c.1));
                    choices[0].2
                };
                let dst_def = match kind {
                    QueueItemKind::PacketIronium => fe_lim.saturating_sub(eff_fe),
                    QueueItemKind::PacketBoranium => bo_lim.saturating_sub(eff_bo),
                    QueueItemKind::PacketGermanium => ge_lim.saturating_sub(eff_ge),
                    _ => 0,
                };
                let score = (
                    dst_has_ship_q,
                    need_fe,
                    fe_lim.saturating_sub(eff_fe),
                    op.factories.max(op.population / 1_000),
                );
                Some((score, dst_id, dst_warp, kind, dst_def))
            })
            .max_by_key(|cand| (cand.0, cand.1));
        if let Some((_, dst_id, dst_warp, kind, dst_def)) = starved_dst {
            let safe_w = d_warp.min(dst_warp);
            orders
                .planet_packet_orders
                .insert(p.id, (Some(dst_id), safe_w));
            if is_ar {
                let src_avail = match kind {
                    QueueItemKind::PacketIronium => pkt_avail_fe,
                    QueueItemKind::PacketBoranium => pkt_avail_bo,
                    QueueItemKind::PacketGermanium => pkt_avail_ge,
                    _ => 0,
                };
                let by_surplus = (src_avail.saturating_sub(cushion) / 110).clamp(1, 3);
                let by_deficit = dst_def.div_ceil(100).clamp(1, 3);
                let by_res = (avail_prod_res / 30).clamp(1, 3);
                let pkt_cnt = by_surplus.min(by_deficit).min(by_res).max(1);
                let entry = in_flight_minerals.entry(dst_id).or_insert((0, 0, 0));
                match kind {
                    QueueItemKind::PacketIronium => {
                        entry.0 = entry.0.saturating_add(pkt_cnt * 100);
                    }
                    QueueItemKind::PacketBoranium => {
                        entry.1 = entry.1.saturating_add(pkt_cnt * 100);
                    }
                    QueueItemKind::PacketGermanium => {
                        entry.2 = entry.2.saturating_add(pkt_cnt * 100);
                    }
                    _ => {}
                }
                queue_ar_packet_head(&p.queue, orders, p.id, kind, pkt_cnt);
            } else {
                let entry = in_flight_minerals.entry(dst_id).or_insert((0, 0, 0));
                match kind {
                    QueueItemKind::PacketIronium => entry.0 = entry.0.saturating_add(100),
                    QueueItemKind::PacketBoranium => entry.1 = entry.1.saturating_add(100),
                    QueueItemKind::PacketGermanium => entry.2 = entry.2.saturating_add(100),
                    _ => {}
                }
                queue_packet_before_auto(&p.queue, orders, p.id, kind);
            }
            *micro_left = micro_left.saturating_sub(1);
            continue;
        }
        if emp.race.prt == Prt::Pp {
            let off_kind = if donor_has_ship_q && p.surface.ironium < 160 {
                None
            } else if p.surface.boranium >= 220 && p.surface.boranium >= p.surface.ironium {
                Some(QueueItemKind::PacketBoranium)
            } else if p.surface.germanium >= 240 && p.surface.germanium > p.surface.ironium {
                Some(QueueItemKind::PacketGermanium)
            } else {
                let min_fe = if donor_has_ship_q { 320 } else { 180 };
                (p.surface.ironium >= min_fe).then_some(QueueItemKind::PacketIronium)
            };
            if let Some(pkt_kind) = off_kind {
                let w1 = (d_warp + 1).min(13);
                let w2 = (d_warp + 2).min(13);
                // Avoid sending 100 kT packets on >5.5 yr flights where 10%/yr decay evaporates them,
                // and NEVER gift minerals to enemy Starbase catchers unless our driver can overwhelm them cleanly.
                let max_range_w1 = (w1 as f32).powi(2) * 5.5;
                let max_range_w2_sb = (w2 as f32).powi(2) * 3.0;
                let max_range_w2_early_sb = (w2 as f32).powi(2) * 2.0;
                let best_enemy = enemy_worlds
                    .iter()
                    .filter(|ew| {
                        if friendly_planet_targets.contains(&ew.id) {
                            return false;
                        }
                        let pop_ok = ew
                            .intel
                            .as_ref()
                            .is_some_and(|i| i.estimated_pop.is_none_or(|pop| pop >= 15_000));
                        if !pop_ok {
                            return false;
                        }
                        let d = (ew.x - p.x).hypot(ew.y - p.y);
                        let ew_has_sb = ew.intel.as_ref().is_some_and(|i| i.has_starbase);
                        if ew_has_sb {
                            (d_warp >= 10 && d <= max_range_w2_sb)
                                || (view.year < 2465 && d_warp >= 8 && d <= max_range_w2_early_sb)
                        } else {
                            d <= max_range_w1
                        }
                    })
                    .min_by_key(|ew| {
                        let ew_has_sb = ew.intel.as_ref().is_some_and(|i| i.has_starbase);
                        let already_claimed = claimed_off_dests.contains(&ew.id);
                        (
                            already_claimed,
                            ew_has_sb,
                            dist_sq_i32(ew.x, ew.y, p.x, p.y),
                        )
                    });
                if let Some(ew) = best_enemy {
                    let ew_has_sb = ew.intel.as_ref().is_some_and(|i| i.has_starbase);
                    let dist = (ew.x - p.x).hypot(ew.y - p.y);
                    let launch_warp = if ew_has_sb || dist <= (w2 as f32).powi(2) * 1.5 {
                        w2
                    } else {
                        w1
                    };
                    claimed_off_dests.insert(ew.id);
                    orders
                        .planet_packet_orders
                        .insert(p.id, (Some(ew.id), launch_warp));
                    queue_packet_before_auto(&p.queue, orders, p.id, pkt_kind);
                    *micro_left = micro_left.saturating_sub(1);
                }
            }
        }
    }
}

fn plan_sd_detonation_t3(view: &PlayerView, didx: &DesignIndex<'_>, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    if emp.race.prt != Prt::Sd {
        return;
    }
    for mf in &view.visible_minefields {
        if mf.owner == emp.id && mf.mines > 0 {
            let friendly_squad_inside = view.owned_fleets.iter().any(|of| {
                (of.x - mf.x).powi(2) + (of.y - mf.y).powi(2) <= mf.mines as f32
                    && of.ships.iter().any(|(&did, &cnt)| {
                        cnt > 0
                            && didx.get(did).is_some_and(|cd| {
                                cd.stats.is_armed() && cd.stats.mine_layers.is_empty()
                            })
                    })
                    && of.total_ships() >= 4
            });
            if friendly_squad_inside {
                continue;
            }
            let hit = view.scanned_fleets.iter().any(|sf| {
                is_hostile_empire(view, sf.owner)
                    && (sf.x - mf.x).powi(2) + (sf.y - mf.y).powi(2) <= mf.mines as f32
                    && (mf.mines < 3_500 || sf.total_ships >= 3 || sf.estimated_mass >= 120)
            });
            if hit {
                orders.detonate_minefields.insert(mf.id);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_ss_raider_fleet_t3(
    f: &Fleet,
    can_steal_planet: bool,
    view: &PlayerView,
    enemy_worlds: &[&PlanetReportView],
    hostile_mfs: &[&sim_core::state::Minefield],
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let cap = sim_core::turn::fleet_cargo_capacity(f, emp);
    let stolen = f.cargo_minerals.total();
    if stolen > 0 && cap > 0 && stolen.saturating_mul(2) >= cap {
        if let Some(drop_p) = view
            .owned_planets
            .iter()
            .filter(|p| p.starbase.is_some())
            .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
            .or_else(|| {
                view.owned_planets
                    .iter()
                    .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
            })
        {
            let w = ai_t1::safe_fuel_warp_t1(
                f,
                emp,
                hostile_mfs,
                (drop_p.x, drop_p.y),
                ai_t1::fleet_ideal_warp(f, emp),
            );
            orders.fleet_waypoints.insert(
                f.id,
                vec![Waypoint {
                    x: drop_p.x,
                    y: drop_p.y,
                    planet_id: Some(drop_p.id),
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::UnloadAll,
                }],
            );
            *micro_left = micro_left.saturating_sub(1);
            return;
        }
    }
    let planet_target = if can_steal_planet {
        enemy_worlds
            .iter()
            .min_by_key(|ew| dist_sq_i32(ew.x, ew.y, f.x, f.y))
            .copied()
    } else {
        None
    };
    let sf_target = view
        .scanned_fleets
        .iter()
        .filter(|sf| is_hostile_empire(view, sf.owner))
        .min_by_key(|sf| dist_sq_i32(sf.x, sf.y, f.x, f.y));
    if let Some(ew) = planet_target {
        let w = ai_t1::safe_fuel_warp_t1(
            f,
            emp,
            hostile_mfs,
            (ew.x, ew.y),
            ai_t1::fleet_ideal_warp(f, emp),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: ew.x,
                y: ew.y,
                planet_id: Some(ew.id),
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::StealCargo,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    } else if let Some(sf) = sf_target {
        let w = ai_t1::safe_fuel_warp_t1(
            f,
            emp,
            hostile_mfs,
            (sf.x, sf.y),
            ai_t1::fleet_ideal_warp(f, emp),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: sf.x,
                y: sf.y,
                planet_id: None,
                target_fleet_id: Some(sf.id),
                warp: w,
                task: WaypointTask::StealCargo,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    } else if let Some(ew) = enemy_worlds
        .iter()
        .min_by_key(|ew| dist_sq_i32(ew.x, ew.y, f.x, f.y))
    {
        let w = ai_t1::safe_fuel_warp_t1(
            f,
            emp,
            hostile_mfs,
            (ew.x, ew.y),
            ai_t1::fleet_ideal_warp(f, emp),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: ew.x,
                y: ew.y,
                planet_id: Some(ew.id),
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::StealCargo,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_ca_adjuster_fleet_t3(
    f: &Fleet,
    view: &PlayerView,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    enemy_worlds: &[&PlanetReportView],
    hostile_mfs: &[&sim_core::state::Minefield],
    claimed_targets: &mut BTreeSet<PlanetId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let emp = &view.empire;
    let cur_needs_own = view.owned_planets.iter().find(|p| {
        at_same_pos(p.x, p.y, f.x, f.y)
            && report_by_id.get(&p.id).is_some_and(|r| {
                r.hab_now.unwrap_or(100) < 92
                    && r.hab_after_terraform.unwrap_or(0) > r.hab_now.unwrap_or(0)
            })
    });
    if cur_needs_own.is_some() {
        return;
    }
    let own_target = view
        .owned_planets
        .iter()
        .filter(|p| {
            !claimed_targets.contains(&p.id)
                && report_by_id.get(&p.id).is_some_and(|r| {
                    r.hab_now.unwrap_or(100) < 92
                        && r.hab_after_terraform.unwrap_or(0) > r.hab_now.unwrap_or(0) + 2
                })
        })
        .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y));
    if let Some(p) = own_target {
        claimed_targets.insert(p.id);
        let w = ai_t1::safe_fuel_warp_t1(
            f,
            emp,
            hostile_mfs,
            (p.x, p.y),
            ai_t1::fleet_ideal_warp(f, emp).min(8),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: p.x,
                y: p.y,
                planet_id: Some(p.id),
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::None,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    } else if let Some(ew) = enemy_worlds
        .iter()
        .filter(|ew| !claimed_targets.contains(&ew.id))
        .min_by_key(|ew| dist_sq_i32(ew.x, ew.y, f.x, f.y))
    {
        claimed_targets.insert(ew.id);
        let w = ai_t1::safe_fuel_warp_t1(
            f,
            emp,
            hostile_mfs,
            (ew.x, ew.y),
            ai_t1::fleet_ideal_warp(f, emp).min(8),
        );
        orders.fleet_waypoints.insert(
            f.id,
            vec![Waypoint {
                x: ew.x,
                y: ew.y,
                planet_id: Some(ew.id),
                target_fleet_id: None,
                warp: w,
                task: WaypointTask::None,
            }],
        );
        *micro_left = micro_left.saturating_sub(1);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn plan_prt_signatures_t3_with_index(
    view: &PlayerView,
    didx: &DesignIndex<'_>,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    enemy_worlds: &[&PlanetReportView],
    hostile_mfs: &[&sim_core::state::Minefield],
    claimed_targets: &mut BTreeSet<PlanetId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) -> BTreeSet<FleetId> {
    let emp = &view.empire;
    let mut handled: BTreeSet<FleetId> = BTreeSet::new();

    // 1. P4 Safe Inter-Colony Mass Driver Mineral Highways + Pp Offensive Packets.
    plan_mass_driver_packets_t3(view, didx, report_by_id, enemy_worlds, orders, micro_left);

    // 2. Sd: Detonate friendly minefields when enemy fleets enter their perimeter.
    plan_sd_detonation_t3(view, didx, orders);

    // 3. Specialist Fleet Dispatch (Minelayers, Remote Miners, Stealth Raiders, Orbital Adjusters).
    let gated = collect_gated_planets(view);
    let own_mines: Vec<_> = view
        .visible_minefields
        .iter()
        .filter(|mf| mf.owner == emp.id && mf.mines > 0)
        .collect();
    let mut claimed_mine_pts: Vec<(f32, f32)> = Vec::new();
    if emp.race.prt == Prt::Sd {
        for of in &view.owned_fleets {
            let is_ml = of.ships.iter().any(|(&did, &cnt)| {
                cnt > 0
                    && didx
                        .get(did)
                        .is_some_and(|cd| !cd.stats.mine_layers.is_empty())
            });
            if !is_ml {
                continue;
            }
            if fleet_is_moving(of) {
                if let Some(wp) = of.waypoints.last() {
                    claimed_mine_pts.push((wp.x, wp.y));
                }
            } else if of
                .waypoints
                .first()
                .is_some_and(|w| matches!(w.task, WaypointTask::LayMines { .. }))
            {
                claimed_mine_pts.push((of.x, of.y));
            }
        }
    }
    let ar_need_ge_up = emp.race.prt == Prt::Ar
        && view.owned_planets.iter().any(|op| {
            op.surface.germanium < 190
                && op
                    .starbase
                    .and_then(|sid| didx.get(sid))
                    .is_some_and(|cd| cd.hull_spec.dock_capacity.is_some())
        });
    let mut ar_miner_claims: BTreeMap<PlanetId, u32> = BTreeMap::new();
    let mut ar_stationary_mined_pid: BTreeMap<FleetId, PlanetId> = BTreeMap::new();
    if emp.race.prt == Prt::Ar {
        for of in &view.owned_fleets {
            let is_of_miner = of.ships.iter().any(|(&did, &c)| {
                c > 0 && didx.get(did).is_some_and(|cd| cd.stats.mining_rate > 0)
            });
            if !is_of_miner {
                continue;
            }
            if fleet_is_moving(of) {
                if let Some(pid) = of
                    .waypoints
                    .last()
                    .filter(|w| w.task == WaypointTask::RemoteMine)
                    .and_then(|w| w.planet_id)
                {
                    *ar_miner_claims.entry(pid).or_insert(0) += 1;
                }
            } else if let Some(op) = view
                .owned_planets
                .iter()
                .find(|op| (op.x - of.x).abs() < 0.5 && (op.y - of.y).abs() < 0.5)
            {
                *ar_miner_claims.entry(op.id).or_insert(0) += 1;
                ar_stationary_mined_pid.insert(of.id, op.id);
            }
        }
    }

    let best_miner_rate: u32 = didx.iter().map(|c| c.stats.mining_rate).max().unwrap_or(0);
    let modern_miner_ships: u32 = if best_miner_rate >= 80 {
        view.owned_fleets
            .iter()
            .map(|of| {
                of.ships
                    .iter()
                    .filter_map(|(&did, &cnt)| {
                        (cnt > 0).then_some(())?;
                        let mr = didx.get(did)?.stats.mining_rate;
                        (mr * 2 >= best_miner_rate).then_some(cnt)
                    })
                    .sum::<u32>()
            })
            .sum()
    } else {
        0
    };

    for f in &view.owned_fleets {
        if *micro_left == 0 {
            break;
        }
        let is_moving = fleet_is_moving(f);

        let mut is_minelayer = false;
        let mut is_miner = false;
        let mut is_raider = false;
        let mut is_bomber = false;
        let mut is_adjuster = false;
        let mut is_warship = false;
        let mut can_steal_planet = false;
        for (&did, &cnt) in &f.ships {
            if cnt == 0 {
                continue;
            }
            if let Some(cd) = didx.get(did) {
                let st = &cd.stats;
                is_minelayer |= !st.mine_layers.is_empty();
                is_miner |= st.mining_rate > 0;
                is_raider |= cd.is_dedicated_raider;
                can_steal_planet |= st.steal_planet;
                is_bomber |= cd.is_bomber;
                is_adjuster |= st.terraform_rate > 0;
                is_warship |=
                    st.is_armed() && !cd.hull_spec.is_starbase && st.mine_layers.is_empty();
            }
        }

        let moving_obsolete_or_crawl_miner = is_moving
            && is_miner
            && !is_warship
            && !f
                .waypoints
                .first()
                .is_some_and(|w| w.task == WaypointTask::Scrap)
            && ((emp.race.prt == Prt::Ar
                && best_miner_rate >= 80
                && modern_miner_ships >= 4
                && !f.ships.is_empty()
                && f.ships.iter().all(|(&did, &cnt)| {
                    cnt == 0
                        || emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                            let mr =
                                compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate;
                            mr > 0 && mr * 3 < best_miner_rate
                        })
                }))
                || (!sim_core::turn::fleet_has_ramscoop(f, emp)
                    && f.waypoints.first().is_some_and(|w| w.warp <= 2)));

        if is_moving && !moving_obsolete_or_crawl_miner {
            continue;
        }

        if is_minelayer && !is_warship {
            handled.insert(f.id);
            let local_mf = own_mines.iter().find(|mf| {
                (mf.x - f.x).powi(2) + (mf.y - f.y).powi(2) <= (mf.radius() * 0.7).powi(2)
            });
            let already_in_field = local_mf.is_some();
            let local_under_cap = local_mf.is_some_and(|mf| mf.mines < 3_500);
            let corridor_cand = view
                .owned_planets
                .iter()
                .filter_map(|own_p| {
                    let ew = enemy_worlds.iter().min_by_key(|ew| {
                        ((ew.x - own_p.x).powi(2) + (ew.y - own_p.y).powi(2)) as i32
                    })?;
                    let pt = (
                        (own_p.x * 0.65 + ew.x * 0.35).clamp(20.0, view.width - 20.0),
                        (own_p.y * 0.65 + ew.y * 0.35).clamp(20.0, view.height - 20.0),
                    );
                    let dense = own_mines
                        .iter()
                        .any(|mf| mf.mines >= 3_500 && (mf.x - pt.0).hypot(mf.y - pt.1) <= 90.0);
                    let claimed = claimed_mine_pts
                        .iter()
                        .any(|&(cx, cy)| (cx - pt.0).hypot(cy - pt.1) <= 90.0);
                    let d_en = (ew.x - own_p.x).hypot(ew.y - own_p.y) as i32;
                    Some(((dense || claimed, d_en), pt))
                })
                .min_by_key(|&(key, _)| key);
            let target_xy = if already_in_field && local_under_cap {
                (f.x, f.y)
            } else if let Some((_, pt)) = corridor_cand {
                pt
            } else if !already_in_field {
                (f.x, f.y)
            } else {
                (
                    (f.x + 28.0).clamp(20.0, view.width - 20.0),
                    (f.y + 18.0).clamp(20.0, view.height - 20.0),
                )
            };
            claimed_mine_pts.push(target_xy);
            let at_target = (target_xy.0 - f.x).hypot(target_xy.1 - f.y) < 0.5;
            let already_laying_here = at_target
                && f.waypoints.len() == 1
                && (f.waypoints[0].x - f.x).abs() < 0.5
                && (f.waypoints[0].y - f.y).abs() < 0.5
                && matches!(f.waypoints[0].task, WaypointTask::LayMines { pct: 100 });
            if !already_laying_here {
                let w = ai_t1::safe_fuel_warp_t1(f, emp, hostile_mfs, target_xy, 6);
                let mut wps = Vec::new();
                if !at_target {
                    if let Some(gwp) = try_stargate_shortcut_t3(f, emp, target_xy, &gated) {
                        wps.push(gwp);
                    }
                }
                wps.push(Waypoint {
                    x: target_xy.0,
                    y: target_xy.1,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::LayMines { pct: 100 },
                });
                orders.fleet_waypoints.insert(f.id, wps);
                *micro_left = micro_left.saturating_sub(1);
            }
            continue;
        }

        if is_miner && !is_warship {
            handled.insert(f.id);
            let is_obsolete_ar_miner = emp.race.prt == Prt::Ar
                && best_miner_rate >= 80
                && !f.ships.is_empty()
                && f.ships.iter().all(|(&did, &cnt)| {
                    cnt == 0
                        || emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                            let mr =
                                compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate;
                            mr > 0
                                && mr * 3 < best_miner_rate
                                && (mr <= 20 && modern_miner_ships >= 4 || modern_miner_ships >= 10)
                        })
                });
            if is_obsolete_ar_miner {
                let scrap_dst = view
                    .owned_planets
                    .iter()
                    .filter(|p| ai_t1::planet_has_unlimited_dock(p, emp))
                    .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
                    .or_else(|| {
                        view.owned_planets
                            .iter()
                            .filter(|p| p.starbase.is_some())
                            .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
                    });
                if let Some(sb_p) = scrap_dst {
                    let w = ai_t1::safe_fuel_warp_t1(
                        f,
                        emp,
                        hostile_mfs,
                        (sb_p.x, sb_p.y),
                        ai_t1::fleet_ideal_warp(f, emp).min(8),
                    );
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: sb_p.x,
                            y: sb_p.y,
                            planet_id: Some(sb_p.id),
                            target_fleet_id: None,
                            warp: w,
                            task: WaypointTask::Scrap,
                        }],
                    );
                    *micro_left = micro_left.saturating_sub(1);
                    continue;
                }
            }
            let can_mine_owned_ar = |pr: &PlanetReportView| -> bool {
                emp.race.prt == Prt::Ar
                    && pr.intel.as_ref().is_some_and(|i| {
                        let c_tot = i.concentrations.map(|c| c.total()).unwrap_or(0);
                        let c_fe = i.concentrations.map(|c| c.ironium).unwrap_or(0);
                        let c_ge = i.concentrations.map(|c| c.germanium).unwrap_or(0);
                        let max_claims = if c_fe >= 65 {
                            4
                        } else if c_fe >= 45 || c_tot >= 160 || c_ge >= 55 {
                            3
                        } else if c_fe >= 30 || c_tot >= 90 {
                            2
                        } else {
                            1
                        };
                        let mut cur_claims = ar_miner_claims.get(&pr.id).copied().unwrap_or(0);
                        if ar_stationary_mined_pid.get(&f.id) == Some(&pr.id) {
                            cur_claims = cur_claims.saturating_sub(1);
                        }
                        i.owner == Some(emp.id) && c_tot >= 25 && cur_claims < max_claims
                    })
            };
            let ar_any_starved_yard = emp.race.prt == Prt::Ar
                && view.owned_planets.iter().any(|op| {
                    let is_yard = ai_t1::planet_has_unlimited_dock(op, emp);
                    (is_yard && op.surface.ironium < 120)
                        || (!is_yard && op.surface.germanium < 185)
                });
            let at_owned_ar = emp.race.prt == Prt::Ar
                && view.planet_reports.iter().any(|pr| {
                    let c_fe = pr
                        .intel
                        .as_ref()
                        .and_then(|i| i.concentrations)
                        .map(|c| c.ironium)
                        .unwrap_or(0);
                    (pr.x - f.x).abs() < 0.5
                        && (pr.y - f.y).abs() < 0.5
                        && can_mine_owned_ar(pr)
                        && (!ar_any_starved_yard
                            || (c_fe >= 35
                                && view
                                    .owned_planets
                                    .iter()
                                    .find(|op| op.id == pr.id)
                                    .is_none_or(|op| {
                                        op.surface.ironium < 350
                                            || op.surface.germanium < 250
                                            || op.surface.boranium < 250
                                    })))
                });
            let at_unowned_rich = view.planet_reports.iter().find(|pr| {
                (pr.x - f.x).abs() < 0.5
                    && (pr.y - f.y).abs() < 0.5
                    && (can_mine_owned_ar(pr)
                        || (!claimed_targets.contains(&pr.id)
                            && pr.intel.as_ref().is_some_and(|i| {
                                let conc_ok = i.concentrations.is_some_and(|c| c.total() >= 30);
                                if emp.race.prt == Prt::Ar {
                                    i.owner.is_none() && conc_ok && !at_owned_ar
                                } else {
                                    i.owner.is_none() && conc_ok
                                }
                            })))
            });
            if let Some(cur_p) = at_unowned_rich {
                if cur_p.intel.as_ref().and_then(|i| i.owner) == Some(emp.id) {
                    if ar_stationary_mined_pid.get(&f.id) != Some(&cur_p.id) {
                        *ar_miner_claims.entry(cur_p.id).or_insert(0) += 1;
                    }
                } else {
                    claimed_targets.insert(cur_p.id);
                }
                let already_mining_here = f.waypoints.len() == 1
                    && f.waypoints[0].planet_id == Some(cur_p.id)
                    && f.waypoints[0].task == WaypointTask::RemoteMine;
                if !already_mining_here {
                    orders.fleet_waypoints.insert(
                        f.id,
                        vec![Waypoint {
                            x: cur_p.x,
                            y: cur_p.y,
                            planet_id: Some(cur_p.id),
                            target_fleet_id: None,
                            warp: 1,
                            task: WaypointTask::RemoteMine,
                        }],
                    );
                    *micro_left = micro_left.saturating_sub(1);
                }
                continue;
            }
            let miner_has_ram = sim_core::turn::fleet_has_ramscoop(f, emp);
            let miner_ideal_w = ai_t1::fleet_ideal_warp(f, emp).min(8);
            if !miner_has_ram && f.fuel * 3 < sim_core::turn::fleet_fuel_capacity(f, emp) {
                if let Some(sb_p) = view
                    .owned_planets
                    .iter()
                    .filter(|p| ai_t1::planet_can_refuel(p, emp))
                    .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32)
                {
                    if (sb_p.x - f.x).hypot(sb_p.y - f.y) >= 0.5 {
                        let w = ai_t1::safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (sb_p.x, sb_p.y),
                            miner_ideal_w,
                        );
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
                        *micro_left = micro_left.saturating_sub(1);
                        continue;
                    }
                }
            }
            let best_target = view
                .planet_reports
                .iter()
                .filter(|pr| {
                    can_mine_owned_ar(pr)
                        || (!claimed_targets.contains(&pr.id)
                            && pr
                                .intel
                                .as_ref()
                                .is_some_and(|i| i.owner.is_none() && i.concentrations.is_some()))
                })
                .max_by_key(|pr| {
                    let ar_need_fe_yard = emp.race.prt == Prt::Ar
                        && view.owned_planets.iter().any(|op| {
                            ai_t1::planet_has_unlimited_dock(op, emp) && op.surface.ironium < 120
                        });
                    let conc = pr
                        .intel
                        .as_ref()
                        .and_then(|i| i.concentrations)
                        .map(|c| {
                            let ar_bonus = if emp.race.prt == Prt::Ar {
                                let ge_w = if ar_need_ge_up {
                                    (c.germanium as i32 * 9) / 5
                                } else {
                                    c.germanium as i32 / 2
                                };
                                let fe_w = if ar_need_fe_yard {
                                    c.ironium as i32 * 4 - if c.ironium < 35 { 180 } else { 0 }
                                } else {
                                    c.ironium as i32 * 2
                                };
                                fe_w + ge_w
                            } else {
                                0
                            };
                            c.total() as i32 + ar_bonus
                        })
                        .unwrap_or(0);
                    let dist = ((pr.x - f.x).powi(2) + (pr.y - f.y).powi(2)).sqrt() as i32;
                    let owner_adj = if let Some(owner) = pr.intel.as_ref().and_then(|i| i.owner) {
                        if emp.race.prt == Prt::Ar && owner == emp.id {
                            // Strongly prefer owned Ar colonies where mined ore lands directly on surface.
                            let target_fe_conc = pr
                                .intel
                                .as_ref()
                                .and_then(|i| i.concentrations)
                                .map(|c| c.ironium)
                                .unwrap_or(0);
                            let starved_yard_bonus = view
                                .owned_planets
                                .iter()
                                .find(|op| op.id == pr.id)
                                .map(|op| {
                                    let mut b = 40i32;
                                    let is_yard = ai_t1::planet_has_unlimited_dock(op, emp);
                                    if op.surface.ironium < 60 && is_yard {
                                        b += 360;
                                    } else if op.surface.ironium < 120 && is_yard {
                                        b += 240;
                                    } else if op.surface.ironium < 80 {
                                        b += 110;
                                    }
                                    if is_yard && op.surface.ironium < 220 && target_fe_conc >= 35 {
                                        b += 220;
                                    }
                                    if op.surface.germanium < 185 && !is_yard {
                                        b += 150;
                                    } else if op.surface.germanium < 185 {
                                        b += 80;
                                    }
                                    if op.surface.boranium < 65 {
                                        b += 70;
                                    }
                                    if op.surface.ironium >= 350
                                        && op.surface.germanium >= 250
                                        && op.surface.boranium >= 250
                                    {
                                        b -= 180;
                                    }
                                    b
                                })
                                .unwrap_or(40);
                            starved_yard_bonus
                        } else {
                            -80
                        }
                    } else {
                        0
                    };
                    let crawl_pen = if !miner_has_ram {
                        let leg_w = ai_t1::safe_fuel_warp_t1(
                            f,
                            emp,
                            hostile_mfs,
                            (pr.x, pr.y),
                            miner_ideal_w,
                        );
                        if leg_w <= 2 {
                            -6_000
                        } else if leg_w == 3 {
                            -2_000
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    conc - dist / 4 + owner_adj + crawl_pen
                });
            if let Some(target) = best_target {
                if target.intel.as_ref().and_then(|i| i.owner) == Some(emp.id) {
                    *ar_miner_claims.entry(target.id).or_insert(0) += 1;
                } else {
                    claimed_targets.insert(target.id);
                }
                let w = ai_t1::safe_fuel_warp_t1(
                    f,
                    emp,
                    hostile_mfs,
                    (target.x, target.y),
                    ai_t1::fleet_ideal_warp(f, emp).min(8),
                );
                let mut wps = Vec::new();
                if let Some(gwp) = try_stargate_shortcut_t3(f, emp, (target.x, target.y), &gated) {
                    wps.push(gwp);
                }
                wps.push(Waypoint {
                    x: target.x,
                    y: target.y,
                    planet_id: Some(target.id),
                    target_fleet_id: None,
                    warp: w,
                    task: WaypointTask::RemoteMine,
                });
                orders.fleet_waypoints.insert(f.id, wps);
                *micro_left = micro_left.saturating_sub(1);
            }
            continue;
        }

        if is_raider && !is_warship && !is_bomber {
            handled.insert(f.id);
            dispatch_ss_raider_fleet_t3(
                f,
                can_steal_planet,
                view,
                enemy_worlds,
                hostile_mfs,
                orders,
                micro_left,
            );
            continue;
        }

        if is_adjuster && !is_warship {
            handled.insert(f.id);
            dispatch_ca_adjuster_fleet_t3(
                f,
                view,
                report_by_id,
                enemy_worlds,
                hostile_mfs,
                claimed_targets,
                orders,
                micro_left,
            );
        }
    }

    handled
}
