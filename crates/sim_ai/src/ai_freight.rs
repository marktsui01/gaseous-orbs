//! What an idle freighter does next: refuel, move colonists, or balance minerals between planets.

use crate::ai_common::{at_same_pos, is_hostile_empire};
use crate::ai_profile::AiProfile;
use crate::ai_t1::{
    fleet_ideal_warp, planet_can_refuel, planet_has_unlimited_dock, safe_fuel_warp_t1,
};
use sim_core::rules::{compute_design_stats_for_race, starbase_upgrade_cost_for_race};
use sim_core::state::{
    AiDifficulty, CargoAction, Empire, EmpireOrders, Fleet, FleetOp, Minefield, Planet, PlanetId,
    PlanetReportView, PlayerView, Prt, QueueItemKind, TransportOrder, Waypoint, WaypointTask,
};
use sim_core::turn::{
    fleet_cargo_capacity, fleet_fuel_capacity, fleet_has_radiating, fleet_has_ramscoop,
    fleet_used_cargo,
};
use std::collections::{BTreeMap, BTreeSet};

/// Gives the freighter an errand. Returns false if there is nothing useful for it to do.
pub fn plan_freighter(
    f: &Fleet,
    view: &PlayerView,
    profile: &AiProfile,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    hostile_mfs: &[&Minefield],
    orders: &mut EmpireOrders,
) -> bool {
    if view.owned_planets.len() < 2 {
        return false;
    }
    let ctx = Hauler::new(f, view, profile, report_by_id, hostile_mfs, orders);
    if ctx.refuel_if_nearly_empty(orders) {
        return true;
    }
    // Balance minerals first when starbases are starved or several spokes have stranded minerals,
    // but still ferry colonists afterwards rather than leave the freighter idle.
    let minerals_first = ctx.minerals_outrank_breeding();
    if (f.cargo_colonists >= 100 || !minerals_first) && ctx.ferry_colonists(orders) {
        return true;
    }
    ctx.balance_minerals(orders)
        || ctx.haul_germanium(orders)
        || (minerals_first && ctx.ferry_colonists(orders))
}

/// One freighter, and what it needs to know about the empire to choose an errand.
struct Hauler<'a> {
    f: &'a Fleet,
    view: &'a PlayerView,
    profile: &'a AiProfile,
    emp: &'a Empire,
    report_by_id: &'a BTreeMap<PlanetId, &'a PlanetReportView>,
    hostile_mfs: &'a [&'a Minefield],
    is_ar: bool,
    is_expert: bool,
    freighter_warp: u8,
    cap_kt: u32,
    used_kt: u32,
    starved_fe_lim: u32,
    claims: FreightClaims,
}

/// Planets other freighters are already heading for.
#[derive(Default)]
struct FreightClaims {
    claimed_breeder_srcs: BTreeSet<PlanetId>,
    claimed_breeder_dsts: BTreeSet<PlanetId>,
    claimed_freight_srcs: BTreeSet<PlanetId>,
    freight_dest_counts: BTreeMap<PlanetId, u32>,
}

impl FreightClaims {
    fn collect(f: &Fleet, view: &PlayerView, orders: &EmpireOrders) -> Self {
        let emp = &view.empire;
        let is_ar = emp.race.prt == Prt::Ar;
        let mut claimed_breeder_srcs: BTreeSet<PlanetId> = BTreeSet::new();
        let mut claimed_breeder_dsts: BTreeSet<PlanetId> = BTreeSet::new();
        let mut claimed_freight_srcs: BTreeSet<PlanetId> = BTreeSet::new();
        let mut freight_dest_counts: BTreeMap<PlanetId, u32> = BTreeMap::new();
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
        Self {
            claimed_breeder_srcs,
            claimed_breeder_dsts,
            claimed_freight_srcs,
            freight_dest_counts,
        }
    }

    fn inbound(&self, id: PlanetId) -> u32 {
        self.freight_dest_counts.get(&id).copied().unwrap_or(0)
    }
}

/// `(planet, population as % of capacity, colonists to give or take)`.
type ColonistNeed<'a> = (&'a Planet, u32, u32);

impl<'a> Hauler<'a> {
    fn new(
        f: &'a Fleet,
        view: &'a PlayerView,
        profile: &'a AiProfile,
        report_by_id: &'a BTreeMap<PlanetId, &'a PlanetReportView>,
        hostile_mfs: &'a [&'a Minefield],
        orders: &EmpireOrders,
    ) -> Self {
        let emp = &view.empire;
        let freighter_warp = if fleet_has_ramscoop(f, emp) {
            fleet_ideal_warp(f, emp)
        } else {
            fleet_ideal_warp(f, emp).clamp(5, 8)
        };
        let is_ar = emp.race.prt == Prt::Ar;
        let starved_fe_lim = if is_ar {
            180
        } else if view.year >= 2460 {
            240
        } else {
            110
        };
        Self {
            f,
            view,
            profile,
            emp,
            report_by_id,
            hostile_mfs,
            is_ar,
            is_expert: profile.difficulty == AiDifficulty::Expert,
            freighter_warp,
            cap_kt: fleet_cargo_capacity(f, emp),
            used_kt: fleet_used_cargo(f),
            starved_fe_lim,
            claims: if profile.difficulty >= AiDifficulty::Standard {
                FreightClaims::collect(f, view, orders)
            } else {
                FreightClaims::default()
            },
        }
    }

    /// A shipyard worth feeding; AR's capped docks only count as spokes.
    fn is_active_sb(&self, p: &Planet) -> bool {
        if self.is_ar {
            planet_has_unlimited_dock(p, self.emp)
        } else {
            p.starbase.is_some()
        }
    }

    fn is_short_of_minerals(&self, p: &Planet) -> bool {
        p.surface.ironium < self.starved_fe_lim
            || p.surface.boranium < 45
            || p.surface.germanium < 45
    }

    /// Travel distance as a scoring penalty; only Expert weighs it.
    fn detour_penalty(&self, p: &Planet) -> i32 {
        if self.is_expert {
            ((p.x - self.f.x).hypot(p.y - self.f.y) / 4.0) as i32
        } else {
            0
        }
    }

    /// The fastest warp the freighter's fuel allows, loaded as in `f`.
    fn warp_to(&self, f: &Fleet, (x, y): (f32, f32)) -> u8 {
        safe_fuel_warp_t1(f, self.emp, self.hostile_mfs, (x, y), self.freighter_warp)
    }

    fn unload_at(&self, orders: &mut EmpireOrders, dst: &Planet, warp: u8) -> bool {
        self.send(orders, vec![stop(dst, warp, WaypointTask::UnloadAll)])
    }

    /// Pick up `load` at `(x, y)`, then drop everything at `dst`.
    fn fetch(
        &self,
        orders: &mut EmpireOrders,
        (x, y, src_id): (f32, f32, PlanetId),
        load: TransportOrder,
        dst: &Planet,
    ) -> bool {
        let pickup = Waypoint {
            x,
            y,
            planet_id: Some(src_id),
            target_fleet_id: None,
            warp: self.warp_to(self.f, (x, y)),
            task: WaypointTask::Transport(load),
        };
        let warp = self.warp_to(self.f, (dst.x, dst.y));
        self.send(
            orders,
            vec![pickup, stop(dst, warp, WaypointTask::UnloadAll)],
        )
    }

    fn send(&self, orders: &mut EmpireOrders, waypoints: Vec<Waypoint>) -> bool {
        orders.fleet_waypoints.insert(self.f.id, waypoints);
        true
    }

    fn refuel_if_nearly_empty(&self, orders: &mut EmpireOrders) -> bool {
        let Hauler {
            f,
            view,
            profile,
            emp,
            hostile_mfs,
            ..
        } = *self;
        let stranded = profile.difficulty >= AiDifficulty::Standard
            && !fleet_has_ramscoop(f, emp)
            && f.fuel * 6 < fleet_fuel_capacity(f, emp)
            && !view
                .owned_planets
                .iter()
                .any(|p| planet_can_refuel(p, emp) && at_same_pos(p.x, p.y, f.x, f.y));
        if !stranded {
            return false;
        }
        let nearest = view
            .owned_planets
            .iter()
            .filter(|p| planet_can_refuel(p, emp))
            .min_by_key(|p| ((p.x - f.x).powi(2) + (p.y - f.y).powi(2)) as i32);
        let Some(sb_p) = nearest else {
            return false;
        };
        let w = safe_fuel_warp_t1(f, emp, hostile_mfs, (sb_p.x, sb_p.y), 6);
        self.send(orders, vec![stop(sb_p, w, WaypointTask::None)])
    }

    fn minerals_outrank_breeding(&self) -> bool {
        let Hauler {
            f,
            view,
            profile,
            emp,
            is_ar,
            ..
        } = *self;
        let starved_sb_count = view
            .owned_planets
            .iter()
            .filter(|p| self.is_active_sb(p) && self.is_short_of_minerals(p))
            .count();
        let stranded_spoke_count = view
            .owned_planets
            .iter()
            .filter(|p| {
                (!self.is_active_sb(p) && p.surface.total() > if is_ar { 80 } else { 200 })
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
        profile.difficulty >= AiDifficulty::Standard
            && f.cargo_colonists == 0
            && stranded_spoke_count > 0
            && if is_ar {
                (starved_sb_count >= 3 && view.year >= 2435)
                    || (starved_sb_count >= 4 && !f.id.is_multiple_of(4))
                    || (starved_sb_count >= 2 && f.id.is_multiple_of(2))
            } else {
                (starved_sb_count >= 3 && !f.id.is_multiple_of(4))
                    || ((starved_sb_count > 0 || stranded_spoke_count > 5)
                        && !f.id.is_multiple_of(3))
            }
    }

    /// Moves colonists from crowded worlds to ones with room to grow.
    fn ferry_colonists(&self, orders: &mut EmpireOrders) -> bool {
        let Hauler {
            f,
            view,
            profile,
            emp,
            report_by_id,
            is_ar,
            ref claims,
            ..
        } = *self;
        if profile.breeder_ferry_threshold_pct > 100 {
            return false;
        }
        let (donors, breeders) = self.colonist_donors_and_breeders();
        let chosen_breeder = self
            .pick_breeder(&breeders, false)
            .or_else(|| self.pick_breeder(&breeders, true));
        let chosen_donor = donors
            .iter()
            .filter(|d| !claims.claimed_breeder_srcs.contains(&d.0.id))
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
                let w = self.warp_to(f, (dst.x, dst.y));
                return self.unload_at(orders, dst, w);
            }
        }
        if is_ar && self.too_many_colonists_in_flight() {
            return false;
        }

        let (Some((donor, _, surplus)), Some((dst, _, need_cols))) = (chosen_donor, chosen_breeder)
        else {
            return false;
        };
        if profile.difficulty >= AiDifficulty::Standard && fleet_has_radiating(f, emp) {
            return false;
        }
        let at_donor = (donor.x - f.x).abs() < 0.5 && (donor.y - f.y).abs() < 0.5;
        let load_cols = self.colonist_load(donor, at_donor, surplus, dst, need_cols);
        if at_donor {
            if load_cols < 500 {
                return false;
            }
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
            let w = self.warp_to(&f_loaded, (dst.x, dst.y));
            return self.unload_at(orders, dst, w);
        }
        if is_ar && load_cols < 500 {
            return false;
        }
        let load = TransportOrder {
            colonists: if is_ar {
                CargoAction::LoadAmount(load_cols)
            } else {
                CargoAction::LoadAll
            },
            ..Default::default()
        };
        let w = self.warp_to(f, (donor.x, donor.y));
        self.send(orders, vec![stop(donor, w, WaypointTask::Transport(load))])
    }

    fn colonist_donors_and_breeders(&self) -> (Vec<ColonistNeed<'a>>, Vec<ColonistNeed<'a>>) {
        let Hauler {
            view,
            profile,
            report_by_id,
            is_ar,
            ..
        } = *self;
        let mut donors = Vec::new();
        let mut breeders = Vec::new();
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
        (donors, breeders)
    }

    fn pick_breeder(
        &self,
        breeders: &[ColonistNeed<'a>],
        allow_claimed: bool,
    ) -> Option<ColonistNeed<'a>> {
        let Hauler {
            f,
            profile,
            report_by_id,
            is_ar,
            ref claims,
            ..
        } = *self;
        let iter = breeders
            .iter()
            .filter(|b| allow_claimed || !claims.claimed_breeder_dsts.contains(&b.0.id));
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
    }

    /// AR colonists live on starbases, so having a fifth of them in space stunts the economy.
    fn too_many_colonists_in_flight(&self) -> bool {
        let Hauler { view, .. } = *self;
        let total_ar_pop: u64 = view.owned_planets.iter().map(|p| p.population as u64).sum();
        let ar_cols_in_flight: u64 = view
            .owned_fleets
            .iter()
            .map(|of| of.cargo_colonists as u64)
            .sum();
        total_ar_pop > 0 && ar_cols_in_flight.saturating_mul(100) >= total_ar_pop.saturating_mul(20)
    }

    /// How many colonists to load at `donor`. AR loads are cut until the fuel lasts to `dst`.
    fn colonist_load(
        &self,
        donor: &Planet,
        at_donor: bool,
        surplus: u32,
        dst: &Planet,
        need_cols: u32,
    ) -> u32 {
        let Hauler {
            f,
            emp,
            is_ar,
            freighter_warp,
            cap_kt,
            used_kt,
            ..
        } = *self;
        let free_kt = cap_kt.saturating_sub(used_kt);
        if !is_ar {
            return surplus.min(free_kt * 100);
        }
        let raw_load = surplus.min(need_cols).min(free_kt * 100);
        if fleet_has_ramscoop(f, emp) || freighter_warp < 5 || raw_load < 500 {
            return raw_load;
        }
        let mut loaded = f.clone();
        loaded.x = donor.x;
        loaded.y = donor.y;
        if !at_donor && planet_can_refuel(donor, emp) {
            loaded.fuel = fleet_fuel_capacity(f, emp);
        }
        [raw_load, 60_000, 40_000, 25_000, 15_000, 10_000]
            .into_iter()
            .filter(|&cand| cand <= raw_load && cand >= 2_000)
            .find(|&cand| {
                loaded.cargo_colonists = f.cargo_colonists.saturating_add(cand);
                self.warp_to(&loaded, (dst.x, dst.y)) >= 5
            })
            .unwrap_or_else(|| raw_load.min(15_000))
    }

    /// Hauls minerals from well-stocked spokes to a shipyard that is short of them.
    fn balance_minerals(&self, orders: &mut EmpireOrders) -> bool {
        let Hauler {
            f,
            profile,
            used_kt,
            ..
        } = *self;
        if profile.difficulty < AiDifficulty::Standard
            || f.waypoints.len() >= 2
            || f.cargo_colonists != 0
        {
            return false;
        }
        let Some(dst_sb) = self.neediest_hub() else {
            return false;
        };
        let hub = HubNeed::new(self, dst_sb);
        if used_kt < 40 {
            let sent = match hub.pick_source() {
                Some(Source::Owned(src)) => hub.haul_from_owned(orders, src),
                Some(Source::Unowned(src)) => hub.haul_from_unowned(orders, src),
                None => false,
            };
            if sent {
                return true;
            }
        }
        // Whatever is already aboard should not sit in space.
        used_kt > 0 && self.unload_at(orders, dst_sb, self.warp_to(f, (dst_sb.x, dst_sb.y)))
    }

    fn neediest_hub(&self) -> Option<&'a Planet> {
        let Hauler {
            view,
            emp,
            is_ar,
            cap_kt,
            ref claims,
            ..
        } = *self;
        let max_dest_pend = if cap_kt < 1_500 { 3 } else { 2 };
        let has_room = |p: &Planet| claims.inbound(p.id) < max_dest_pend;
        let starved = |p: &Planet| {
            self.is_active_sb(p)
                && (yard_head_stalled_minerals(p, emp).0 || self.is_short_of_minerals(p))
        };
        view.owned_planets
            .iter()
            .filter(|p| has_room(p) && starved(p))
            .max_by_key(|p| {
                let pending = claims.inbound(p.id);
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
                (
                    std::cmp::Reverse(pending),
                    st_fe,
                    st_any,
                    base_prio - self.detour_penalty(p),
                )
            })
            .or_else(|| self.ar_dock_awaiting_upgrade(max_dest_pend))
            .or_else(|| self.hub_with_room_to_stockpile(max_dest_pend))
            .or_else(|| {
                view.owned_planets
                    .iter()
                    .filter(|p| starved(p))
                    .max_by_key(|p| {
                        let (st_any, st_fe) = yard_head_stalled_minerals(p, emp);
                        (
                            st_fe,
                            st_any,
                            if is_ar { p.population } else { p.factories },
                        )
                    })
            })
    }

    /// An AR colony still on a capped dock, which needs minerals to become a full starbase.
    fn ar_dock_awaiting_upgrade(&self, max_dest_pend: u32) -> Option<&'a Planet> {
        let Hauler {
            view,
            emp,
            is_ar,
            ref claims,
            ..
        } = *self;
        if !is_ar {
            return None;
        }
        view.owned_planets
            .iter()
            .filter(|p| {
                has_capped_dock(p, emp)
                    && claims.inbound(p.id) < max_dest_pend
                    && (p.surface.germanium < 205
                        || p.surface.ironium < 100
                        || p.surface.boranium < 80)
            })
            .max_by_key(|p| p.population as i32 / 1_000 - self.detour_penalty(p))
    }

    /// Proactive spoke drain: target nearest active starbased hub with <600 kT lowest mineral.
    fn hub_with_room_to_stockpile(&self, max_dest_pend: u32) -> Option<&'a Planet> {
        let Hauler {
            f,
            view,
            is_ar,
            is_expert,
            ref claims,
            ..
        } = *self;
        let unbased_ge_needy = !is_ar
            && view
                .owned_planets
                .iter()
                .any(|p| p.surface.germanium >= 500)
            && view.owned_planets.iter().any(|p| {
                p.starbase.is_none()
                    && p.population >= 40_000
                    && p.surface.germanium < 160
                    && claims.inbound(p.id) < 2
            });
        if !is_expert || (unbased_ge_needy && f.id.is_multiple_of(3)) {
            return None;
        }
        view.owned_planets
            .iter()
            .filter(|p| {
                self.is_active_sb(p)
                    && claims.inbound(p.id) < max_dest_pend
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
    }

    /// Fall back to Germanium freight haul when donor has excess Ge (de-duplicated across freighters).
    fn haul_germanium(&self, orders: &mut EmpireOrders) -> bool {
        let Hauler {
            f,
            view,
            profile,
            is_ar,
            cap_kt,
            ref claims,
            ..
        } = *self;
        if f.waypoints.len() >= 2 {
            return false;
        }
        let p_src = view
            .owned_planets
            .iter()
            .filter(|p| {
                p.surface.germanium >= 500
                    && (profile.difficulty < AiDifficulty::Standard
                        || !claims.claimed_freight_srcs.contains(&p.id))
            })
            .max_by_key(|p| p.surface.germanium)
            .or_else(|| {
                view.owned_planets
                    .iter()
                    .filter(|p| {
                        p.surface.germanium >= 75
                            && (profile.difficulty < AiDifficulty::Standard
                                || !claims.claimed_freight_srcs.contains(&p.id))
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
                    && (profile.difficulty < AiDifficulty::Standard || claims.inbound(p.id) < 2)
            })
            .max_by_key(|p| {
                let ge_sb_seed = !is_ar && p.starbase.is_none() && p.population >= 40_000;
                (ge_sb_seed, p.population)
            });
        let (Some(src_p), Some(dst_p)) = (p_src, p_dst) else {
            return false;
        };
        if src_p.id == dst_p.id {
            return false;
        }
        let load_ge = if src_p.surface.germanium >= 500 {
            cap_kt.min(180).min(src_p.surface.germanium - 150)
        } else {
            cap_kt
                .min(90)
                .min(src_p.surface.germanium.saturating_sub(25))
                .max(60)
        };
        let w = self.warp_to(f, (dst_p.x, dst_p.y));
        if profile.difficulty < AiDifficulty::Standard {
            orders.fleet_repeat_orders.insert(f.id, true);
        }
        let germanium_only = |germanium: CargoAction| {
            WaypointTask::Transport(TransportOrder {
                germanium,
                ..Default::default()
            })
        };
        self.send(
            orders,
            vec![
                stop(
                    src_p,
                    w,
                    germanium_only(CargoAction::SetWaypointTo(load_ge)),
                ),
                stop(dst_p, w, germanium_only(CargoAction::UnloadAll)),
            ],
        )
    }
}

fn stop(p: &Planet, warp: u8, task: WaypointTask) -> Waypoint {
    Waypoint {
        x: p.x,
        y: p.y,
        planet_id: Some(p.id),
        target_fleet_id: None,
        warp,
        task,
    }
}

fn has_capped_dock(p: &Planet, emp: &Empire) -> bool {
    p.starbase.is_some() && !planet_has_unlimited_dock(p, emp)
}

enum Source<'a> {
    Owned(&'a Planet),
    /// Remote miners pile minerals on unowned worlds.
    Unowned(&'a PlanetReportView),
}

/// The shipyard being supplied, and how much of each mineral is worth bringing it.
struct HubNeed<'a> {
    ctx: &'a Hauler<'a>,
    dst_sb: &'a Planet,
    dst_stalled_any: bool,
    dst_stalled_on_fe: bool,
    want_fe_lim: u32,
    want_bo_lim: u32,
    want_ge_lim: u32,
    need_fe_most: bool,
    max_r: f32,
}

impl<'a> HubNeed<'a> {
    fn new(ctx: &'a Hauler<'a>, dst_sb: &'a Planet) -> Self {
        let Hauler {
            f,
            view,
            emp,
            is_ar,
            is_expert,
            ..
        } = *ctx;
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
        Self {
            ctx,
            dst_sb,
            dst_stalled_any,
            dst_stalled_on_fe,
            want_fe_lim,
            want_bo_lim,
            want_ge_lim,
            need_fe_most: dst_stalled_on_fe || dst_sb.surface.ironium < want_fe_lim,
            max_r,
        }
    }

    fn wants_fe(&self) -> bool {
        self.dst_sb.surface.ironium < self.want_fe_lim
    }

    fn wants_bo(&self) -> bool {
        self.dst_sb.surface.boranium < self.want_bo_lim
    }

    fn wants_ge(&self) -> bool {
        self.dst_sb.surface.germanium < self.want_ge_lim
    }

    /// `(surplus a spoke needs before we take any, reserve we leave behind)`.
    fn spoke_thresholds(&self, p: &Planet) -> (u32, u32) {
        let Hauler { emp, is_ar, .. } = *self.ctx;
        let HubNeed {
            dst_sb,
            dst_stalled_on_fe,
            ..
        } = *self;
        let is_space_dock = has_capped_dock(p, emp);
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
    }

    /// AR docks save germanium for their own starbase upgrade.
    fn may_take_ge(&self, p: &Planet) -> bool {
        !(self.ctx.is_ar
            && p.surface.germanium >= 90
            && self.dst_sb.surface.germanium >= 55
            && has_capped_dock(p, self.ctx.emp))
    }

    fn has_donor_surplus(&self, p: &Planet) -> bool {
        let HubNeed {
            dst_sb,
            dst_stalled_any,
            ..
        } = *self;
        let (min_surplus, _) = self.spoke_thresholds(p);
        let drain_thresh = if !dst_stalled_any
            && dst_sb.surface.ironium >= 55
            && dst_sb.surface.boranium >= 55
            && dst_sb.surface.germanium >= 55
        {
            min_surplus.max(250)
        } else {
            min_surplus
        };
        (self.wants_fe() && p.surface.ironium > drain_thresh)
            || (self.wants_bo() && p.surface.boranium > drain_thresh)
            || (self.may_take_ge(p) && self.wants_ge() && p.surface.germanium > drain_thresh)
    }

    fn pick_source(&self) -> Option<Source<'a>> {
        if self.ctx.is_ar {
            return self.pick_ar_source();
        }
        let width = self.ctx.view.width;
        self.pick_spoke(false, self.max_r)
            .or_else(|| self.pick_spoke(false, width))
            .or_else(|| self.pick_spoke(true, width))
            .map(Source::Owned)
            .or_else(|| self.pick_mineral_pile().map(Source::Unowned))
    }

    fn within(&self, p: &Planet, r_lim: f32) -> bool {
        (p.x - self.dst_sb.x).powi(2) + (p.y - self.dst_sb.y).powi(2) <= r_lim * r_lim
    }

    /// Score penalty for draining a planet that is itself a shipyard.
    fn yard_penalty(&self, p: &Planet) -> i32 {
        let Hauler { emp, is_ar, .. } = *self.ctx;
        let HubNeed { dst_sb, .. } = *self;
        if is_ar
            && planet_has_unlimited_dock(p, emp)
            && dst_sb.surface.ironium < 120
            && p.surface.ironium >= 600
            && !yard_head_stalled_minerals(p, emp).0
        {
            250i32
        } else if p.starbase.is_some() && (!is_ar || planet_has_unlimited_dock(p, emp)) {
            1_200i32
        } else {
            0
        }
    }

    fn pick_spoke(&self, allow_claimed: bool, r_lim: f32) -> Option<&'a Planet> {
        let Hauler {
            f,
            view,
            is_expert,
            cap_kt,
            ref claims,
            ..
        } = *self.ctx;
        let HubNeed {
            dst_sb,
            need_fe_most,
            ..
        } = *self;
        view.owned_planets
            .iter()
            .filter(|p| {
                p.id != dst_sb.id
                    && (allow_claimed || !claims.claimed_freight_srcs.contains(&p.id))
                    && (!allow_claimed || p.surface.total() > 1_200)
                    && self.within(p, r_lim)
                    && self.has_donor_surplus(p)
            })
            .max_by_key(|p| {
                let (_, keep_reserve) = self.spoke_thresholds(p);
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
                let sb_pen = self.yard_penalty(p);
                let dist_pickup = (p.x - f.x).hypot(p.y - f.y);
                let dist_haul = if is_expert {
                    (p.x - dst_sb.x).hypot(p.y - dst_sb.y) * 1.5
                } else {
                    0.0
                };
                let dist = (dist_pickup * 2.0 + dist_haul) as i32;
                surplus as i32 - sb_pen - dist
            })
    }

    /// The richest unowned world on the way whose minerals the hub can use.
    fn pick_mineral_pile(&self) -> Option<&'a PlanetReportView> {
        let Hauler {
            f,
            view,
            cap_kt,
            ref claims,
            ..
        } = *self.ctx;
        let HubNeed { dst_sb, max_r, .. } = *self;
        view.planet_reports
            .iter()
            .filter(|pr| {
                let dist_round =
                    (pr.x - f.x).hypot(pr.y - f.y) + (pr.x - dst_sb.x).hypot(pr.y - dst_sb.y);
                !claims.claimed_freight_srcs.contains(&pr.id)
                    && dist_round <= max_r * 2.2
                    && pr.intel.as_ref().is_some_and(|i| {
                        i.owner.is_none()
                            && i.surface.is_some_and(|s| {
                                (self.wants_fe() && s.ironium >= 60)
                                    || (self.wants_bo() && s.boranium >= 50)
                                    || (self.wants_ge() && s.germanium >= 50)
                            })
                    })
            })
            .max_by_key(|pr| {
                let s = pr
                    .intel
                    .as_ref()
                    .and_then(|i| i.surface)
                    .unwrap_or_default();
                let need_fe = if self.wants_fe() { s.ironium } else { 0 };
                let need_bo = if self.wants_bo() { s.boranium } else { 0 };
                let need_ge = if self.wants_ge() { s.germanium } else { 0 };
                let score_kt = need_fe
                    .saturating_mul(2)
                    .saturating_add(need_bo)
                    .saturating_add(need_ge)
                    .min(cap_kt * 3);
                let dist = ((pr.x - f.x).hypot(pr.y - f.y)
                    + (pr.x - dst_sb.x).hypot(pr.y - dst_sb.y)) as i32;
                score_kt as i32 - dist
            })
    }

    /// AR scores owned spokes and unowned piles together, since its remote miners feed both.
    fn pick_ar_source(&self) -> Option<Source<'a>> {
        let Hauler { view, cap_kt, .. } = *self.ctx;
        let HubNeed {
            need_fe_most,
            max_r,
            ..
        } = *self;
        // (claimed sources allowed, search radius, least ironium worth the trip)
        // Prefer unclaimed sources with a full load of ironium, then settle for less.
        let owned_tries: &[(bool, f32, u32)] = match (need_fe_most, cap_kt >= 600) {
            (true, true) => &[
                (false, max_r, 120),
                (true, max_r, 120),
                (false, max_r, 40),
                (true, view.width, 40),
                (true, view.width, 0),
            ],
            (true, false) => &[
                (false, max_r, 40),
                (true, view.width, 40),
                (true, view.width, 0),
            ],
            (false, _) => &[(false, max_r, 0), (true, view.width, 0)],
        };
        let unowned_tries: &[(bool, u32)] = match (need_fe_most, cap_kt >= 600) {
            (true, true) => &[(false, 120), (true, 120), (false, 60), (true, 60)],
            (true, false) => &[(false, 60), (true, 60)],
            (false, _) => &[(false, 0), (true, 0)],
        };
        let best_owned = owned_tries
            .iter()
            .find_map(|&(shared, r, min_fe)| self.pick_ar_owned(shared, r, min_fe));
        let best_unowned = unowned_tries
            .iter()
            .find_map(|&(shared, min_fe)| self.pick_ar_unowned(shared, min_fe));
        match (best_owned, best_unowned) {
            (Some((os, ofe, op)), Some((us, ufe, up))) => {
                if (need_fe_most && ofe < 40 && ufe >= 60) || us > os {
                    Some(Source::Unowned(up))
                } else {
                    Some(Source::Owned(op))
                }
            }
            (Some((_, _, op)), None) => Some(Source::Owned(op)),
            (None, Some((_, _, up))) => Some(Source::Unowned(up)),
            (None, None) => None,
        }
    }

    /// `(score, ironium available, planet)` of the best owned spoke.
    fn pick_ar_owned(
        &self,
        allow_shared: bool,
        r_lim: f32,
        min_fe_req: u32,
    ) -> Option<(i32, u32, &'a Planet)> {
        let Hauler {
            view,
            cap_kt,
            ref claims,
            ..
        } = *self.ctx;
        let HubNeed { dst_sb, .. } = *self;
        view.owned_planets
            .iter()
            .filter(|p| {
                p.id != dst_sb.id
                    && (!claims.claimed_freight_srcs.contains(&p.id)
                        || (allow_shared && p.surface.ironium >= cap_kt.min(900)))
                    && self.within(p, r_lim)
                    && self.has_donor_surplus(p)
            })
            .filter_map(|p| {
                let (_, keep_reserve) = self.spoke_thresholds(p);
                let avail = |wanted: bool, kt: u32| {
                    if wanted {
                        kt.saturating_sub(keep_reserve).min(cap_kt)
                    } else {
                        0
                    }
                };
                let fe_avail = avail(self.wants_fe(), p.surface.ironium);
                let bo_avail = avail(self.wants_bo(), p.surface.boranium);
                let ge_avail = avail(self.may_take_ge(p) && self.wants_ge(), p.surface.germanium);
                let total = fe_avail.saturating_add(bo_avail).saturating_add(ge_avail);
                if total < 30 || fe_avail < min_fe_req {
                    return None;
                }
                let score = self.ar_score((p.x, p.y), (fe_avail, bo_avail, ge_avail));
                Some((score - self.yard_penalty(p), fe_avail, p))
            })
            .max_by_key(|c| (c.0, c.1, c.2.id))
    }

    /// `(score, ironium available, planet)` of the best unowned pile.
    fn pick_ar_unowned(
        &self,
        allow_shared: bool,
        min_fe_req: u32,
    ) -> Option<(i32, u32, &'a PlanetReportView)> {
        let Hauler {
            view,
            cap_kt,
            ref claims,
            ..
        } = *self.ctx;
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
                if claims.claimed_freight_srcs.contains(&pr.id) && !can_share {
                    return None;
                }
                let avail = |wanted: bool, kt: u32, worthwhile: u32| {
                    if wanted && kt >= worthwhile {
                        kt.min(cap_kt)
                    } else {
                        0
                    }
                };
                let fe_avail = avail(self.wants_fe(), s.ironium, 60);
                let bo_avail = avail(self.wants_bo(), s.boranium, 50);
                let ge_avail = avail(self.wants_ge(), s.germanium, 50);
                if fe_avail < min_fe_req || (fe_avail == 0 && bo_avail == 0 && ge_avail == 0) {
                    return None;
                }
                let score = self.ar_score((pr.x, pr.y), (fe_avail, bo_avail, ge_avail));
                Some((score, fe_avail, pr))
            })
            .max_by_key(|c| (c.0, c.1, c.2.id))
    }

    fn ar_score(&self, (x, y): (f32, f32), (fe, bo, ge): (u32, u32, u32)) -> i32 {
        let dist = ((x - self.ctx.f.x).hypot(y - self.ctx.f.y) * 2.0
            + (x - self.dst_sb.x).hypot(y - self.dst_sb.y) * 1.5) as i32;
        fe.saturating_mul(6).saturating_add(bo).saturating_add(ge) as i32 - dist
    }

    fn haul_from_owned(&self, orders: &mut EmpireOrders, src: &Planet) -> bool {
        let HubNeed { dst_sb, .. } = *self;
        let (min_surplus, keep_reserve) = self.spoke_thresholds(src);
        let mut rem = self.ctx.cap_kt;
        let mut take = |wanted: bool, on_surface: u32| {
            if !wanted || on_surface <= min_surplus {
                return 0;
            }
            let kt = (on_surface - keep_reserve).min(rem);
            rem -= kt;
            kt
        };
        let take_ge = self.may_take_ge(src);
        let mut want_fe = take(self.wants_fe(), src.surface.ironium);
        let mut want_bo = take(self.wants_bo(), src.surface.boranium);
        let mut want_ge = take(take_ge && self.wants_ge(), src.surface.germanium);
        // Top off remaining freighter capacity with any surplus mineral on the spoke when hub < 200 kT.
        if rem >= 40 {
            let mut top_off = |hub_kt: u32, on_surface: u32, taken: &mut u32| {
                if hub_kt < 200 {
                    let extra = on_surface.saturating_sub(keep_reserve + *taken).min(rem);
                    *taken += extra;
                    rem -= extra;
                }
            };
            top_off(dst_sb.surface.ironium, src.surface.ironium, &mut want_fe);
            if take_ge {
                top_off(
                    dst_sb.surface.germanium,
                    src.surface.germanium,
                    &mut want_ge,
                );
            }
            top_off(dst_sb.surface.boranium, src.surface.boranium, &mut want_bo);
        }
        if want_fe + want_bo + want_ge < 30 {
            return false;
        }
        let action = |kt: u32| {
            if kt > 0 {
                CargoAction::SetWaypointTo(kt)
            } else {
                CargoAction::NoAction
            }
        };
        let load = TransportOrder {
            ironium: action(want_fe),
            boranium: action(want_bo),
            germanium: action(want_ge),
            ..Default::default()
        };
        self.ctx.fetch(orders, (src.x, src.y, src.id), load, dst_sb)
    }

    fn haul_from_unowned(&self, orders: &mut EmpireOrders, src: &PlanetReportView) -> bool {
        let HubNeed {
            dst_sb,
            want_bo_lim,
            want_ge_lim,
            ..
        } = *self;
        let up_to = |lim: u32, hub_kt: u32| {
            if hub_kt < lim {
                CargoAction::LoadAmount((lim - hub_kt).min((self.ctx.cap_kt / 2).max(1)))
            } else {
                CargoAction::NoAction
            }
        };
        let load = TransportOrder {
            ironium: if self.wants_fe() {
                CargoAction::LoadAll
            } else {
                CargoAction::NoAction
            },
            boranium: up_to(want_bo_lim, dst_sb.surface.boranium),
            germanium: up_to(want_ge_lim, dst_sb.surface.germanium),
            ..Default::default()
        };
        self.ctx.fetch(orders, (src.x, src.y, src.id), load, dst_sb)
    }
}

/// Minerals the item at the head of the queue still lacks.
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
