//! Production planning: what each owned planet's build queue should hold this turn.
//!
//! [`EmpirePlan`] holds facts shared by every yard, [`Yard`] facts about one planet, and
//! [`QueuedBuilds`] the running count of what has already been ordered.

use crate::ai_common::{is_hostile_empire, CachedDesign, DesignIndex};
use crate::ai_profile::AiProfile;
use crate::ai_t1::{
    count_fleet_inventory_with_index, early_rush_alarm_radius, is_colonizable_candidate_for_year,
    planet_has_unlimited_dock, FleetInventory,
};
use crate::ai_t2::SeenThreatProfile;
use sim_core::rules::{
    compute_design_stats_for_race, hull_spec, planet_gross_resources,
    starbase_upgrade_cost_for_race, HullSpec,
};
use sim_core::state::{
    AiDifficulty, BuildQueueItem, ComputedShipStats, Cost, DesignId, Empire, EmpireOrders, HullId,
    Lrt, Minerals, Planet, PlanetId, PlanetReportView, PlayerView, Prt, QueueItemKind, ShipDesign,
};
use std::collections::{BTreeMap, BTreeSet};

#[allow(clippy::too_many_arguments)]
pub fn plan_yard_queues(
    view: &PlayerView,
    profile: &AiProfile,
    didx: &DesignIndex<'_>,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    warship_design_id: Option<DesignId>,
    bomber_design_id: Option<DesignId>,
    orders: &mut EmpireOrders,
    micro_left: &mut usize,
) {
    let ctx = EmpirePlan::new(
        view,
        profile,
        didx,
        report_by_id,
        warship_design_id,
        bomber_design_id,
    );
    let mut queued = QueuedBuilds::count(view, didx);
    for p in yards_by_output(view) {
        if *micro_left == 0 {
            break;
        }
        let yard = Yard::new(&ctx, p, orders);
        if let Some(queue) = plan_yard_queue(&ctx, &yard, &mut queued) {
            orders.planet_queues.insert(p.id, queue);
            *micro_left = micro_left.saturating_sub(1);
        }
    }
}

/// Facts about the whole empire that every yard's plan depends on.
struct EmpirePlan<'a> {
    view: &'a PlayerView,
    profile: &'a AiProfile,
    emp: &'a Empire,
    didx: &'a DesignIndex<'a>,
    report_by_id: &'a BTreeMap<PlanetId, &'a PlanetReportView>,
    inv: FleetInventory,
    threats: SeenThreatProfile,
    fortress_sb_id: Option<DesignId>,
    light_sb_id: Option<DesignId>,
    armed_dock_id: Option<DesignId>,
    catcher_sb_id: Option<DesignId>,
    warship_design_id: Option<DesignId>,
    ar_secondary_beam_id: Option<DesignId>,
    bomber_design_id: Option<DesignId>,
    scout_design_id: Option<DesignId>,
    colony_design_id: Option<DesignId>,
    freighter_design_id: Option<DesignId>,
    tanker_design_id: Option<DesignId>,
    chaff_design_id: Option<DesignId>,
    support_dd_id: Option<DesignId>,
    minelayer_design_id: Option<DesignId>,
    adjuster_design_id: Option<DesignId>,
    raider_design_id: Option<DesignId>,
    has_lr_scout_design: bool,
    tankers_owned: u32,
    support_owned: u32,
    minelayers_owned: u32,
    adjusters_owned: u32,
    raiders_owned: u32,
    rush_alarm: bool,
    under_packet_threat: bool,
    incoming_pkt_by_planet: BTreeMap<PlanetId, u8>,
    outer_frontier_ids: BTreeSet<PlanetId>,
    unvisited_count: usize,
    scout_cap: u32,
    colonizer_cap: u32,
    freighter_cap: u32,
    owned_sb_count: usize,
    unlimited_docks: usize,
    starved_yards: u32,
}

impl<'a> EmpirePlan<'a> {
    fn new(
        view: &'a PlayerView,
        profile: &'a AiProfile,
        didx: &'a DesignIndex<'a>,
        report_by_id: &'a BTreeMap<PlanetId, &'a PlanetReportView>,
        warship_design_id: Option<DesignId>,
        bomber_design_id: Option<DesignId>,
    ) -> Self {
        let emp = &view.empire;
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
        let armed_dock_id = crate::ai_t2::pick_starbase_id_for_role(
            emp,
            crate::ai_t2::StarbaseRole::ArmedDock,
            None,
        );
        let catcher_sb_id = crate::ai_t2::pick_starbase_id_for_role(
            emp,
            crate::ai_t2::StarbaseRole::PacketCatcher,
            Some(HullId::OrbitalFort),
        );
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
        let tanker_design_id = didx.best_tanker_id();
        let chaff_design_id = didx.chaff_id();
        let support_dd_id = didx.support_dd_id();
        let owned = |wanted: &dyn Fn(&CachedDesign<'_>) -> bool| -> u32 {
            view.owned_fleets
                .iter()
                .flat_map(|f| f.ships.iter())
                .filter(|(did, _)| didx.get(**did).is_some_and(wanted))
                .map(|(_, &c)| c)
                .sum()
        };
        let is_design = |c: &CachedDesign<'_>, id: Option<DesignId>| id == Some(c.design.id);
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
        let under_packet_threat = profile.difficulty == AiDifficulty::Expert
            && (view
                .visible_packets
                .iter()
                .any(|pk| is_hostile_empire(view, pk.owner))
                || view.log_history.iter().rev().take(24).any(|e| {
                    matches!(
                        e.event,
                        sim_core::state::TurnEvent::PacketStruckOwnPlanet { .. }
                    )
                }));
        let mut incoming_pkt_by_planet: BTreeMap<PlanetId, u8> = BTreeMap::new();
        for pk in &view.visible_packets {
            if is_hostile_empire(view, pk.owner) {
                let entry = incoming_pkt_by_planet.entry(pk.dest_planet_id).or_insert(0);
                *entry = (*entry).max(pk.warp);
            }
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

        Self {
            view,
            profile,
            emp,
            didx,
            report_by_id,
            inv: count_fleet_inventory_with_index(view, didx),
            threats: crate::ai_t2::analyze_seen_threats_from_view(
                view,
                profile.enable_counter_design,
            ),
            fortress_sb_id,
            light_sb_id,
            armed_dock_id,
            catcher_sb_id,
            warship_design_id,
            ar_secondary_beam_id,
            bomber_design_id,
            scout_design_id: didx.best_scout_id(),
            colony_design_id: didx.best_colonizer_id(),
            freighter_design_id: didx.best_freighter_id(),
            tanker_design_id,
            chaff_design_id,
            support_dd_id,
            minelayer_design_id: didx.best_minelayer_id(),
            adjuster_design_id: didx.best_adjuster_id(),
            raider_design_id: didx.best_raider_id(),
            has_lr_scout_design,
            tankers_owned: owned(&|c| is_design(c, tanker_design_id)),
            support_owned: owned(&|c| is_design(c, chaff_design_id) || is_design(c, support_dd_id)),
            minelayers_owned: owned(&|c| !c.stats.mine_layers.is_empty()),
            adjusters_owned: owned(&|c| c.stats.terraform_rate > 0),
            raiders_owned: owned(&|c| c.is_dedicated_raider),
            rush_alarm,
            under_packet_threat,
            incoming_pkt_by_planet,
            outer_frontier_ids: outermost_planets(view),
            unvisited_count,
            scout_cap: scout_cap(view, profile, unvisited_count),
            colonizer_cap: colonizer_cap(view, profile, colonizable_count),
            freighter_cap: freighter_cap(view, profile),
            owned_sb_count: view
                .owned_planets
                .iter()
                .filter(|p| p.starbase.is_some())
                .count(),
            unlimited_docks: view
                .owned_planets
                .iter()
                .filter(|op| planet_has_unlimited_dock(op, emp))
                .count(),
            starved_yards,
        }
    }

    fn design(&self, id: DesignId) -> Option<&'a ShipDesign> {
        self.emp.designs.iter().find(|d| d.id == id)
    }

    fn is_frontier(&self, op: &Planet) -> bool {
        let view = self.view;
        if op.is_homeworld || (view.year >= 2418 && self.outer_frontier_ids.contains(&op.id)) {
            return true;
        }
        let frontier_radius = if view.width >= 1200.0 {
            340.0f32
        } else {
            260.0f32
        };
        let frontier_r2 = frontier_radius * frontier_radius;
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
    }
}

/// The two owned planets furthest from the empire's centre.
fn outermost_planets(view: &PlayerView) -> BTreeSet<PlanetId> {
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
    out_ids.into_iter().take(2).map(|(_, id)| id).collect()
}

fn scout_cap(view: &PlayerView, profile: &AiProfile, unvisited_count: usize) -> u32 {
    let max_scouts = if view.width >= 1800.0 && profile.difficulty >= AiDifficulty::Standard {
        24
    } else if view.width >= 1200.0 && profile.difficulty >= AiDifficulty::Standard {
        12
    } else if view.width >= 1200.0 {
        8
    } else {
        4
    };
    let nas_min_scouts = if view.empire.race.has_lrt(Lrt::Nas) && view.year >= 2415 {
        if view.width >= 1200.0 {
            8
        } else {
            6
        }
    } else {
        1
    };
    ((unvisited_count as f32 * 0.14 * profile.scout_target_ratio).ceil() as u32)
        .clamp(nas_min_scouts, max_scouts.max(nas_min_scouts))
}

fn colonizer_cap(view: &PlayerView, profile: &AiProfile, colonizable_count: usize) -> u32 {
    if colonizable_count == 0 {
        return 0;
    }
    let large_bonus = if colonizable_count > 20 && view.width >= 1200.0 {
        3
    } else {
        0
    };
    ((colonizable_count as f32 * 0.50 * profile.colonizer_target_ratio).ceil() as u32).clamp(
        1,
        (10.0 * profile.colonizer_target_ratio).ceil().max(1.0) as u32 + large_bonus,
    )
}

fn freighter_cap(view: &PlayerView, profile: &AiProfile) -> u32 {
    if view.owned_planets.len() < 2 {
        return 0;
    }
    let cols_u32 = view.owned_planets.len() as u32;
    let max_fr = if view.width >= 1800.0 && profile.difficulty >= AiDifficulty::Standard {
        cols_u32.clamp(36, 72)
    } else if view.width >= 1200.0 {
        if profile.difficulty >= AiDifficulty::Standard {
            cols_u32.clamp(30, 60)
        } else {
            22
        }
    } else if view.empire.race.prt == Prt::Ar {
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
}

/// Ships and starbases sitting in build queues, including those ordered so far this turn.
#[derive(Default)]
struct QueuedBuilds {
    scouts: u32,
    colony_ships: u32,
    freighters: u32,
    miners: u32,
    specialists: u32,
    sb_upgrades: u32,
    new_starbases: u32,
    warships: u32,
    bombers: u32,
    support: u32,
    tankers: u32,
}

impl QueuedBuilds {
    fn count(view: &PlayerView, didx: &DesignIndex<'_>) -> Self {
        let mut queued = Self::default();
        for op in &view.owned_planets {
            for it in &op.queue {
                match it.kind {
                    QueueItemKind::Starbase(_) => {
                        if op.starbase.is_some() {
                            queued.sb_upgrades += it.count;
                        } else {
                            queued.new_starbases += it.count;
                        }
                    }
                    QueueItemKind::Ship(did) => {
                        if let Some(cd) = didx.get(did) {
                            let st = &cd.stats;
                            if cd.is_support_warship {
                                queued.support += it.count;
                            } else if st.can_colonize {
                                queued.colony_ships += it.count;
                            } else if st.mining_rate > 0 {
                                queued.miners += it.count;
                            } else if !st.mine_layers.is_empty()
                                || st.terraform_rate > 0
                                || cd.is_dedicated_raider
                            {
                                queued.specialists += it.count;
                            } else if cd.is_bomber {
                                queued.bombers += it.count;
                            } else if st.is_armed() {
                                queued.warships += it.count;
                            } else if !st.is_armed() && st.cargo_capacity >= 50 {
                                queued.freighters += it.count;
                            } else if !st.is_armed()
                                && st.fuel_capacity >= 700
                                && st.fuel_gen_per_year > 0
                            {
                                queued.tankers += it.count;
                            } else if cd.design.hull == HullId::Scout && !st.is_armed() {
                                queued.scouts += it.count;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        queued
    }

    fn add(&mut self, role: ShipRole, count: u32) {
        *match role {
            ShipRole::Scout => &mut self.scouts,
            ShipRole::ColonyShip => &mut self.colony_ships,
            ShipRole::Freighter => &mut self.freighters,
            ShipRole::Miner => &mut self.miners,
            ShipRole::Specialist => &mut self.specialists,
            ShipRole::Garrison => &mut self.warships,
            ShipRole::Bomber => &mut self.bombers,
            ShipRole::Support => &mut self.support,
            ShipRole::Tanker => &mut self.tankers,
            // Main-line warships have no cap, so only garrison orders are counted.
            ShipRole::Warship => return,
        } += count;
    }
}

#[derive(Clone, Copy)]
enum ShipRole {
    Scout,
    ColonyShip,
    Freighter,
    Miner,
    /// Minelayers, terraformers and raiders.
    Specialist,
    /// The first few warships an empire needs for home defense.
    Garrison,
    Warship,
    Bomber,
    Support,
    Tanker,
}

type ShipOrder = (ShipRole, DesignId, u32);

/// Owned planets with the most productive yards first, so they get first pick of the ship caps.
fn yards_by_output(view: &PlayerView) -> Vec<&Planet> {
    let mut sorted_planets: Vec<&Planet> = view.owned_planets.iter().collect();
    if view.empire.race.prt == Prt::Ar {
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
    sorted_planets
}

/// Facts about one planet and its shipyard.
struct Yard<'a> {
    p: &'a Planet,
    emp: &'a Empire,
    is_ar_col: bool,
    max_dock_mass: Option<u32>,
    frontier: bool,
    incoming_pkt_warp: u8,
    cur_sb_driver: u8,
    mine_cap: u32,
    fac_cap: u32,
    fac_ready: bool,
    p_res_est: u32,
    avail_prod_res: u32,
    alch_cost: u32,
}

impl<'a> Yard<'a> {
    fn new(ctx: &EmpirePlan<'a>, p: &'a Planet, orders: &EmpireOrders) -> Self {
        let EmpirePlan {
            view,
            profile,
            emp,
            ref incoming_pkt_by_planet,
            ..
        } = *ctx;
        let is_ar_col = emp.race.prt == Prt::Ar && p.is_orbital_colony;
        let starbase = p.starbase.and_then(|sbid| ctx.design(sbid));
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
        Self {
            p,
            emp,
            is_ar_col,
            max_dock_mass: starbase.and_then(|sb| hull_spec(sb.hull).dock_capacity),
            frontier: ctx.is_frontier(p),
            incoming_pkt_warp: if profile.difficulty == AiDifficulty::Expert {
                incoming_pkt_by_planet.get(&p.id).copied().unwrap_or(0)
            } else {
                0
            },
            cur_sb_driver: starbase
                .map(|sd| compute_design_stats_for_race(sd, &emp.tech, &emp.race).driver_warp)
                .unwrap_or(0),
            mine_cap,
            fac_cap,
            fac_ready,
            p_res_est,
            avail_prod_res,
            alch_cost,
        }
    }

    fn fits_dock(&self, did: DesignId) -> bool {
        self.max_dock_mass.is_none_or(|lim| {
            self.emp
                .designs
                .iter()
                .find(|d| d.id == did)
                .is_some_and(|d| {
                    compute_design_stats_for_race(d, &self.emp.tech, &self.emp.race).mass <= lim
                })
        })
    }

    fn has_minerals(&self, c: &Minerals) -> bool {
        self.p.surface.ironium >= c.ironium
            && self.p.surface.boranium >= c.boranium
            && self.p.surface.germanium >= c.germanium
    }

    /// Cost of putting starbase `to` here in place of `from`, if the surface minerals cover it.
    fn affordable_starbase(&self, from: Option<&ShipDesign>, to: &ShipDesign) -> bool {
        let cost = starbase_upgrade_cost_for_race(from, to, &self.emp.tech, &self.emp.race);
        self.has_minerals(&cost.minerals)
    }

    /// Alchemy batch sized to `ma_pct` (Mineral Alchemy races) or `pct` percent of output.
    fn alchemy(&self, (ma_pct, ma_min, ma_max): Batch, (pct, min, max): Batch) -> BuildQueueItem {
        let (pct, min, max) = if self.emp.race.has_lrt(Lrt::Ma) {
            (ma_pct, ma_min, ma_max)
        } else {
            (pct, min, max)
        };
        let count = ((self.avail_prod_res * pct / 100) / self.alch_cost).clamp(min, max);
        BuildQueueItem::new(QueueItemKind::MineralAlchemy, count)
    }
}

/// `(percent of output, fewest, most)`.
type Batch = (u32, u32, u32);

/// The planet's new build queue, or `None` to leave it alone.
fn plan_yard_queue(
    ctx: &EmpirePlan,
    yard: &Yard,
    queued: &mut QueuedBuilds,
) -> Option<Vec<BuildQueueItem>> {
    let profile = ctx.profile;
    let Yard {
        p,
        is_ar_col,
        incoming_pkt_warp,
        ..
    } = *yard;
    let has_manual = p.queue.iter().any(|it| !it.kind.is_auto());
    let has_auto = p.queue.iter().any(|it| it.kind.is_auto());
    let head = ar_warship_head_fix(ctx, yard);

    // Preserve in-progress manual work so we never wipe partial_paid or churn queues every turn,
    // except unpayable 0-progress Ar orders deadlocked on missing SpaceDock capacity or Fe/Bo,
    // or Expert colonies urgently preempting to build a PacketCatcher against incoming packets.
    if has_manual && !needs_urgent_packet_catcher(ctx, yard) {
        if let Some(repaired) = repair_manual_queue(ctx, yard, &head) {
            return Some(repaired);
        }
        if !ar_manual_queue_stalled(ctx, yard, &head) {
            return None;
        }
    }

    let mut q = utility_builds(ctx, yard);
    if p.starbase.is_none() {
        if let Some(sbid) = choose_new_starbase(ctx, yard, queued) {
            q.push(BuildQueueItem::new(QueueItemKind::Starbase(sbid), 1));
            queued.new_starbases += 1;
        }
    } else if let Some(sbid) = choose_starbase_upgrade(ctx, yard, queued) {
        q.push(BuildQueueItem::new(QueueItemKind::Starbase(sbid), 1));
        queued.sb_upgrades += 1;
    } else {
        let mut order = next_economy_ship(ctx, yard, queued);
        if q.is_empty() && order.is_none() {
            order = next_combat_ship(ctx, yard, queued);
        }
        if let Some((role, did, count)) = order {
            q.push(BuildQueueItem::new(QueueItemKind::Ship(did), count));
            queued.add(role, count);
        }
    }

    // Only update queue if manual ships/buildings were added OR standing Auto* orders are not yet configured,
    // except mature (>=20f) colonies missing AutoDefense hardening (Standard+).
    let need_passive_def = profile.difficulty >= AiDifficulty::Standard
        && !is_ar_col
        && ((p.factories >= 16 && p.defenses < 18) || (incoming_pkt_warp > 0 && p.defenses < 22))
        && !p
            .queue
            .iter()
            .any(|it| it.kind == QueueItemKind::AutoDefense);
    if q.is_empty() && has_auto && !need_passive_def {
        return None;
    }
    if is_ar_col {
        if q.is_empty() && ar_wants_alchemy(ctx, yard) {
            // Keep MA Alchemy strictly on active unlimited shipyards (never OrbitalForts) so
            // outer AR habitats spill 100% of their surplus resources into Research!
            let ma_batch = if p.surface.ironium < 60 {
                (65, 2, 24)
            } else {
                (35, 1, 12)
            };
            q.push(yard.alchemy(ma_batch, (30, 1, 4)));
        }
    } else {
        push_standing_orders(ctx, yard, &mut q);
    }

    let queue_unchanged = p.queue.len() == q.len()
        && p.queue
            .iter()
            .zip(q.iter())
            .all(|(a, b)| a.kind == b.kind && a.count == b.count);
    (!q.is_empty() && !queue_unchanged).then_some(q)
}

/// What to do about a warship an AR yard has at the head of its queue but cannot pay for.
#[derive(Default)]
struct ArHeadFix {
    /// Drop the order and plan the yard afresh.
    replan: bool,
    /// Build this lighter design instead.
    low_fe_swap: Option<DesignId>,
    /// Finish the obsolete ship in progress, but none after it.
    trim_batch: bool,
}

fn ar_warship_head_fix(ctx: &EmpirePlan, yard: &Yard) -> ArHeadFix {
    let EmpirePlan {
        profile,
        didx,
        warship_design_id,
        ar_secondary_beam_id,
        ..
    } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    if !is_ar_col || profile.difficulty < AiDifficulty::Standard {
        return ArHeadFix::default();
    }
    let Some(it) = p.queue.first() else {
        return ArHeadFix::default();
    };
    let QueueItemKind::Ship(did) = it.kind else {
        return ArHeadFix::default();
    };
    let Some(cd) = didx.get(did).filter(|c| c.is_main_warship) else {
        return ArHeadFix::default();
    };
    let alternatives = || {
        [ar_secondary_beam_id, warship_design_id]
            .into_iter()
            .flatten()
            .filter(|&alt_id| alt_id != did && yard.fits_dock(alt_id))
            .filter_map(|alt_id| Some((alt_id, didx.get(alt_id)?.stats.cost.minerals)))
    };
    let fe_cost = cd.stats.cost.minerals.ironium;
    let rem_fe = fe_cost.saturating_sub(it.partial_paid.minerals.ironium);
    let is_obsolete = Some(did) != warship_design_id && Some(did) != ar_secondary_beam_id;
    let alt_ready = alternatives().any(|(_, mc)| yard.has_minerals(&mc));
    let fe_deadlocked = rem_fe > p.surface.ironium + 300
        && it.partial_paid.minerals.ironium.saturating_mul(4) < fe_cost;
    let replan = alt_ready
        && ((it.partial_paid.resources == 0 && (fe_cost > p.surface.ironium + 100 || is_obsolete))
            || (it.partial_paid.resources > 0 && fe_deadlocked));
    let low_fe_swap = if !replan && fe_deadlocked {
        alternatives()
            .filter(|(_, mc)| {
                mc.ironium.saturating_mul(2) <= rem_fe
                    && mc.boranium <= p.surface.boranium
                    && mc.germanium <= p.surface.germanium
            })
            .map(|(alt_id, mc)| (mc.ironium, alt_id))
            .min()
            .map(|(_, id)| id)
    } else {
        None
    };
    ArHeadFix {
        replan,
        low_fe_swap,
        trim_batch: !replan
            && low_fe_swap.is_none()
            && it.partial_paid.resources > 0
            && it.count > 1
            && is_obsolete
            && alt_ready,
    }
}

/// True when an AR yard's manual order has made no progress and cannot make any.
fn ar_manual_queue_stalled(ctx: &EmpirePlan, yard: &Yard, head: &ArHeadFix) -> bool {
    let EmpirePlan { profile, emp, .. } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    is_ar_col
        && profile.difficulty >= AiDifficulty::Standard
        && (head.replan
            || p.queue.first().is_some_and(|it| {
                if it.partial_paid.resources > 0 {
                    return false;
                }
                match it.kind {
                    QueueItemKind::Ship(did) => {
                        !yard.fits_dock(did)
                            || ctx.design(did).is_some_and(|d| {
                                let cost =
                                    compute_design_stats_for_race(d, &emp.tech, &emp.race).cost;
                                (cost.minerals.ironium > p.surface.ironium + 15
                                    && p.surface.ironium < 20)
                                    || (cost.minerals.boranium > p.surface.boranium + 15
                                        && p.surface.boranium < 15)
                            })
                    }
                    QueueItemKind::Starbase(sbid) => {
                        if let (Some(cur_id), Some(bd)) = (p.starbase, ctx.design(sbid)) {
                            !yard.affordable_starbase(ctx.design(cur_id), bd)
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
            }))
}

/// True when a packet is inbound faster than this starbase can catch and nothing queued fixes it.
fn needs_urgent_packet_catcher(ctx: &EmpirePlan, yard: &Yard) -> bool {
    let EmpirePlan { profile, emp, .. } = *ctx;
    let Yard {
        p,
        is_ar_col,
        incoming_pkt_warp,
        cur_sb_driver,
        ..
    } = *yard;
    let catches_faster = |sbid: DesignId| {
        ctx.design(sbid).is_some_and(|sd| {
            compute_design_stats_for_race(sd, &emp.tech, &emp.race).driver_warp > cur_sb_driver
        })
    };
    profile.difficulty == AiDifficulty::Expert
        && incoming_pkt_warp > cur_sb_driver
        && !is_ar_col
        && p.queue.first().is_some_and(|it| {
            !(it.partial_paid.resources > 0 && matches!(it.kind, QueueItemKind::Starbase(_)))
        })
        && !p
            .queue
            .iter()
            .any(|it| matches!(it.kind, QueueItemKind::Starbase(sbid) if catches_faster(sbid)))
}

/// Unblocks a manual order that is short of minerals, or `None` if it needs no repair.
fn repair_manual_queue(
    ctx: &EmpirePlan,
    yard: &Yard,
    head: &ArHeadFix,
) -> Option<Vec<BuildQueueItem>> {
    let Yard {
        p,
        is_ar_col,
        avail_prod_res,
        alch_cost,
        ..
    } = *yard;
    let mut updated = p.queue.clone();
    if head.trim_batch {
        updated[0].count = 1;
        return Some(updated);
    }
    let ar_alchemy = || yard.alchemy((65, 2, 24), (20, 1, 3));
    if let Some(swap_id) = head.low_fe_swap {
        updated[0] = BuildQueueItem::new(QueueItemKind::Ship(swap_id), 1);
        if p.surface.ironium == 0 && avail_prod_res >= alch_cost.saturating_mul(3) {
            updated.insert(0, ar_alchemy());
        }
        return Some(updated);
    }
    if !head.replan && head_needs_alchemy(ctx, yard) {
        let alchemy = if is_ar_col {
            ar_alchemy()
        } else {
            yard.alchemy((60, 1, 10), (60, 1, 10))
        };
        updated.insert(0, alchemy);
        return Some(updated);
    }
    None
}

/// True when the ship or starbase being built waits on minerals this yard could make itself.
fn head_needs_alchemy(ctx: &EmpirePlan, yard: &Yard) -> bool {
    let EmpirePlan {
        profile, emp, didx, ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        avail_prod_res,
        alch_cost,
        ..
    } = *yard;
    // Unblock high-output non-AR shipyards deadlocked on missing Fe/Bo/Ge, and gently unblock
    // AR shipyards ONLY when a ship/SB is literally at 0 surface minerals (avoiding 100-res Alchemy
    // draining AR's Research spill). Lower HE factory threshold (45) so 500k-cap HE yards unblock.
    let fac_min = if emp.race.prt == Prt::He { 45 } else { 80 };
    profile.difficulty >= AiDifficulty::Standard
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
                    starbase_upgrade_cost_for_race(old_d, cd.design, &emp.tech, &emp.race).minerals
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
        })
}

fn ar_wants_alchemy(ctx: &EmpirePlan, yard: &Yard) -> bool {
    let EmpirePlan {
        profile,
        emp,
        ref inv,
        ..
    } = *ctx;
    let Yard {
        p,
        avail_prod_res,
        alch_cost,
        ..
    } = *yard;
    avail_prod_res >= alch_cost
        && ((inv.raw_miners < 2
            && (p.surface.ironium < 60
                || (!planet_has_unlimited_dock(p, emp) && p.surface.germanium < 205)))
            || (emp.race.has_lrt(Lrt::Ma)
                && planet_has_unlimited_dock(p, emp)
                && p.surface.ironium < profile.tuning.ar_ma_iron_thresh.unwrap_or(180)))
}

/// Alchemy and planetary scanners worth building ahead of starbases and ships.
fn utility_builds(ctx: &EmpirePlan, yard: &Yard) -> Vec<BuildQueueItem> {
    let EmpirePlan {
        profile,
        emp,
        ref inv,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        avail_prod_res,
        alch_cost,
        ..
    } = *yard;
    let mut manual: Vec<BuildQueueItem> = Vec::new();
    if !is_ar_col {
        if (emp.race.has_lrt(Lrt::Ma) && p.surface.germanium < 12 && p.factories >= 6)
            || (profile.difficulty >= AiDifficulty::Standard
                && p.starbase.is_some()
                && p.factories >= 120
                && p.surface.germanium < 25
                && avail_prod_res >= alch_cost.saturating_mul(2))
        {
            manual.push(yard.alchemy((0, 1, 1), (40, 1, 6)));
        }
        if !p.has_scanner && p.population >= 30_000 && p.surface.germanium >= 70 {
            manual.push(BuildQueueItem::new(QueueItemKind::Scanner, 1));
        }
    } else if inv.raw_miners < 2
        && (emp.race.has_lrt(Lrt::Ma) || (emp.tech.electronics >= 1 && emp.tech.construction >= 2))
        && (p.surface.ironium < 60 || p.surface.germanium < 25)
    {
        manual.push(yard.alchemy((35, 1, 8), (35, 1, 8)));
    }
    manual
}

/// The starbase to found on a planet without one, once it can afford it.
fn choose_new_starbase(ctx: &EmpirePlan, yard: &Yard, queued: &QueuedBuilds) -> Option<DesignId> {
    let EmpirePlan {
        view,
        profile,
        emp,
        light_sb_id,
        catcher_sb_id,
        owned_sb_count,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        frontier,
        p_res_est,
        ..
    } = *yard;
    if is_ar_col {
        return light_sb_id;
    }
    if packet_threatens(ctx, yard) {
        if let Some(cid) = catcher_sb_id.or(light_sb_id) {
            return ctx
                .design(cid)
                .is_some_and(|bd| yard.affordable_starbase(None, bd))
                .then_some(cid);
        }
    }
    if p.factories < 10 && p.population < 45_000 {
        return None;
    }
    if profile.difficulty < AiDifficulty::Standard {
        return light_sb_id;
    }
    let design = light_sb_id.and_then(|sbid| ctx.design(sbid))?;
    let c = starbase_upgrade_cost_for_race(None, design, &emp.tech, &emp.race);
    let ge_save_up = profile.difficulty == AiDifficulty::Expert
        && p.factories >= 24
        && p.surface.ironium >= c.minerals.ironium
        && p.surface.boranium >= c.minerals.boranium
        && p.surface.germanium >= c.minerals.germanium / 2
        && c.resources <= p_res_est.saturating_mul(6).max(200);
    let minerals_ready = ge_save_up || yard.has_minerals(&c.minerals);
    let fac_thresh = if profile.difficulty == AiDifficulty::Expert {
        if emp.race.prt == Prt::He && owned_sb_count >= 8 {
            96
        } else {
            18
        }
    } else {
        22
    };
    let eco_ready = p.is_homeworld
        || owned_sb_count == 0
        || p.factories >= fac_thresh
        || (emp.race.prt != Prt::He && p.population >= 75_000)
        || (emp.race.prt == Prt::He && p.population >= 130_000)
        || (p.factories >= 14
            && (emp.race.prt != Prt::He || owned_sb_count < 8)
            && c.resources <= p.factories * 8);
    let new_sb_cap = if view.year < 2415 {
        1
    } else if view.year < 2425 {
        2
    } else {
        (view.owned_planets.len() as u32 / 6).clamp(2, 10)
    };
    let he_total_sbs = owned_sb_count as u32 + queued.new_starbases;
    let he_sb_soft_cap = if view.year < 2465 {
        9
    } else {
        ((view.owned_planets.len() as u32) / 5).clamp(10, 15)
    };
    let he_sb_saturated = emp.race.prt == Prt::He
        && he_total_sbs >= he_sb_soft_cap
        && (p.factories < 180 || (he_total_sbs >= 15 && !frontier));
    let ready = !he_sb_saturated
        && !yard_mines_starved(ctx, yard)
        && minerals_ready
        && eco_ready
        && queued.new_starbases < new_sb_cap;
    ready.then_some(design.id)
}

/// Too few mines and no minerals to build with: let AutoMine run first.
fn yard_mines_starved(ctx: &EmpirePlan, yard: &Yard) -> bool {
    let EmpirePlan { emp, .. } = *ctx;
    let Yard { p, mine_cap, .. } = *yard;
    p.mines < mine_cap
        && (p.surface.ironium == 0
            || (emp.race.prt == Prt::Wm && p.mines < 15 && p.surface.germanium < 35))
}

fn packet_threatens(ctx: &EmpirePlan, yard: &Yard) -> bool {
    ctx.profile.difficulty == AiDifficulty::Expert
        && yard.incoming_pkt_warp > yard.cur_sb_driver
        && !yard.is_ar_col
}

/// The current starbase and what it can do.
struct CurrentBase<'a> {
    cur_d: &'a ShipDesign,
    cur_hs: HullSpec,
    cur_st: ComputedShipStats,
}

/// The starbase design this yard should be refitted to now, if any.
fn choose_starbase_upgrade(
    ctx: &EmpirePlan,
    yard: &Yard,
    queued: &QueuedBuilds,
) -> Option<DesignId> {
    let EmpirePlan {
        emp,
        ref inv,
        ref threats,
        light_sb_id,
        under_packet_threat,
        ..
    } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    let current = p.starbase.and_then(|cid| ctx.design(cid));
    if packet_threatens(ctx, yard) {
        if let Some(pkt_sb_id) = light_sb_id {
            let ready = ctx
                .design(pkt_sb_id)
                .is_some_and(|bd| yard.affordable_starbase(current, bd))
                && queued.sb_upgrades < 2;
            return ready.then_some(pkt_sb_id);
        }
    }
    let cur_d = current?;
    let base = CurrentBase {
        cur_d,
        cur_hs: hull_spec(cur_d.hull),
        cur_st: compute_design_stats_for_race(cur_d, &emp.tech, &emp.race),
    };
    let max_sb_up = if is_ar_col {
        10
    } else if under_packet_threat || (emp.race.prt == Prt::Is && threats.enemy_has_cloak) {
        2
    } else {
        1
    };
    if queued.sb_upgrades >= max_sb_up {
        return None;
    }

    let may_modernize = ar_may_expand_starbases(ctx, yard, &base)
        && (!is_ar_col || inv.raw_miners >= 1 || p.surface.ironium >= 80)
        && (is_ar_col || p.factories >= 18 || (under_packet_threat && p.factories >= 12));
    let target_sb_id = target_starbase(ctx, yard, &base);
    let different = |id: &DesignId| *id != cur_d.id;
    target_sb_id
        .filter(|_| may_modernize)
        .filter(different)
        .and_then(|bid| ctx.design(bid))
        .filter(|bd| upgrade_worthwhile(ctx, yard, &base, bd))
        .or_else(|| arm_ar_fort(ctx, yard, &base))
        .or_else(|| refit_ar_packet_spoke(ctx, yard, &base))
        .or_else(|| {
            light_sb_id
                .filter(|_| may_modernize && !is_ar_col && light_sb_id != target_sb_id)
                .filter(different)
                .and_then(|lid| ctx.design(lid))
                .filter(|ld| {
                    light_hub_adds_utility(ctx, &base, ld)
                        && upgrade_worthwhile(ctx, yard, &base, ld)
                })
        })
        .map(|d| d.id)
}

/// The starbase role this planet deserves, whether or not it is affordable yet.
fn target_starbase(ctx: &EmpirePlan, yard: &Yard, base: &CurrentBase) -> Option<DesignId> {
    let EmpirePlan {
        view,
        emp,
        didx,
        ref inv,
        fortress_sb_id,
        light_sb_id,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        frontier,
        ..
    } = *yard;
    let CurrentBase { cur_d, .. } = *base;
    if is_ar_col {
        ar_target_starbase(ctx, yard, base)
    } else if frontier || p.is_homeworld {
        let allow_ultra = cur_d.hull != HullId::OrbitalStarbase
            || match emp.race.prt {
                Prt::It => {
                    view.year >= 2495
                        && inv.warships >= 50
                        && (p.is_homeworld || p.factories >= 180)
                }
                Prt::Pp => p.surface.ironium >= 240 && (p.is_homeworld || p.population >= 300_000),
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
            let orb_fort_latest = orb_fort_id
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
    }
}

fn ar_target_starbase(ctx: &EmpirePlan, yard: &Yard, base: &CurrentBase) -> Option<DesignId> {
    let EmpirePlan {
        profile,
        emp,
        fortress_sb_id,
        light_sb_id,
        ..
    } = *ctx;
    let Yard { p, frontier, .. } = *yard;
    let CurrentBase {
        cur_d, ref cur_hs, ..
    } = *base;
    if cur_hs.dock_capacity.is_some() {
        crate::ai_t2::pick_starbase_id_for_role(
            emp,
            crate::ai_t2::StarbaseRole::LightHub,
            Some(HullId::OrbitalStarbase),
        )
        .or(light_sb_id)
    } else if cur_d.hull == HullId::OrbitalStarbase || cur_d.hull == HullId::UltraStation {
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
}

/// Whether swapping the current starbase for `bd` is affordable and buys something that matters.
fn upgrade_worthwhile(ctx: &EmpirePlan, yard: &Yard, base: &CurrentBase, bd: &ShipDesign) -> bool {
    let EmpirePlan {
        profile,
        emp,
        ref inv,
        ref threats,
        under_packet_threat,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        frontier,
        p_res_est,
        ..
    } = *yard;
    let CurrentBase {
        cur_d,
        ref cur_hs,
        ref cur_st,
        ..
    } = *base;
    let best_hs = hull_spec(bd.hull);
    // Never downgrade an unlimited-dock OrbitalStarbase to dock-capped SpaceDock.
    if cur_hs.dock_capacity.is_none() && best_hs.dock_capacity.is_some() {
        return false;
    }
    let best_st = compute_design_stats_for_race(bd, &emp.tech, &emp.race);
    let up_cost = starbase_upgrade_cost_for_race(Some(cur_d), bd, &emp.tech, &emp.race);
    let minerals_ready = yard.has_minerals(&up_cost.minerals);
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
        && p.population * 100 >= sim_core::rules::planet_max_pop(p, emp).max(1) * ar_hab_pct;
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
    let packet_catcher_upgrade = under_packet_threat && best_st.driver_warp > cur_st.driver_warp;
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
    let flagship_upgrade = (best_st.cost.resources > cur_st.cost.resources || ar_modernize_sb)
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
}

fn ar_may_expand_starbases(ctx: &EmpirePlan, yard: &Yard, base: &CurrentBase) -> bool {
    let EmpirePlan {
        view,
        profile,
        ref inv,
        unlimited_docks,
        ..
    } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    let CurrentBase { ref cur_hs, .. } = *base;
    let ar_unlim_now = unlimited_docks;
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
    !is_ar_col
        || if cur_hs.dock_capacity.is_some() {
            ar_unlim_now < ar_unlim_target
                || inv.warships >= 24
                || p.population >= 100_000
                || view.year >= 2465
        } else {
            inv.warships >= 20 || p.population >= 200_000 || p.is_homeworld || view.year >= 2455
        }
}

fn arm_ar_fort<'a>(
    ctx: &EmpirePlan<'a>,
    yard: &Yard,
    base: &CurrentBase,
) -> Option<&'a ShipDesign> {
    let EmpirePlan {
        profile,
        emp,
        armed_dock_id,
        rush_alarm,
        ..
    } = *ctx;
    let Yard { is_ar_col, .. } = *yard;
    let CurrentBase {
        cur_d, ref cur_st, ..
    } = *base;
    if !(is_ar_col
        && profile.difficulty >= AiDifficulty::Hard
        && (rush_alarm || !crate::ai_t2::hull_unlocked(emp, HullId::OrbitalStarbase))
        && cur_d.hull == HullId::OrbitalFort
        && !cur_st.is_armed())
    {
        return None;
    }
    armed_dock_id
        .filter(|&aid| aid != cur_d.id)
        .and_then(|aid| ctx.design(aid))
        .filter(|ad| yard.affordable_starbase(Some(cur_d), ad))
}

/// Gives a plain AR fort a mass driver so it can feed minerals to a catching hub.
fn refit_ar_packet_spoke<'a>(
    ctx: &EmpirePlan<'a>,
    yard: &Yard,
    base: &CurrentBase,
) -> Option<&'a ShipDesign> {
    let EmpirePlan {
        view,
        profile,
        emp,
        didx,
        ref inv,
        catcher_sb_id,
        rush_alarm,
        ..
    } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    let CurrentBase {
        cur_d, ref cur_st, ..
    } = *base;
    let ar_has_catcher_hub = is_ar_col
        && view.owned_planets.iter().any(|op| {
            planet_has_unlimited_dock(op, emp)
                && op
                    .starbase
                    .and_then(|sbid| didx.get(sbid))
                    .is_some_and(|c| c.stats.driver_warp > 0)
        });
    if !(is_ar_col
        && profile.difficulty >= AiDifficulty::Hard
        && inv.raw_miners >= 1
        && ar_has_catcher_hub
        && cur_d.hull == HullId::OrbitalFort
        && cur_st.driver_warp == 0
        && !cur_st.is_armed()
        && !rush_alarm
        && ((p.surface.germanium < 165 && p.surface.ironium >= 115)
            || (p.population < 120_000 && (p.surface.ironium >= 220 || p.surface.boranium >= 350))))
    {
        return None;
    }
    catcher_sb_id
        .filter(|&cid| cid != cur_d.id)
        .and_then(|cid| ctx.design(cid))
        .filter(|cd| yard.affordable_starbase(Some(cur_d), cd))
}

/// Whether the light hub improves on gates, drivers or detectors without giving up much firepower.
fn light_hub_adds_utility(ctx: &EmpirePlan, base: &CurrentBase, ld: &ShipDesign) -> bool {
    let EmpirePlan {
        emp,
        ref threats,
        under_packet_threat,
        ..
    } = *ctx;
    let CurrentBase { ref cur_st, .. } = *base;
    let cur_wpns: u32 = cur_st.weapons.iter().map(|w| w.count).sum();
    let ld_st = compute_design_stats_for_race(ld, &emp.tech, &emp.race);
    let ld_wpns: u32 = ld_st.weapons.iter().map(|w| w.count).sum();
    let utility_upgrade = (emp.race.prt == Prt::Is
        && threats.enemy_has_cloak
        && ld_st.tachyon_detectors > cur_st.tachyon_detectors)
        || (emp.race.prt == Prt::Pp && ld_st.driver_warp > cur_st.driver_warp)
        || (emp.race.prt == Prt::It
            && (ld_st.stargate_range > cur_st.stargate_range
                || (ld_st.stargate_mass >= 10_000 && cur_st.stargate_mass < 10_000)))
        || (under_packet_threat && ld_st.driver_warp > cur_st.driver_warp);
    cur_wpns <= ld_wpns.saturating_add(4) && utility_upgrade
}

/// Remote-miner and freighter designs that fit this yard's dock.
struct YardDesigns {
    best_miner_rate: u32,
    planet_miner_id: Option<DesignId>,
    planet_freighter_id: Option<DesignId>,
}

fn yard_designs(ctx: &EmpirePlan, yard: &Yard) -> YardDesigns {
    let EmpirePlan {
        emp,
        freighter_design_id,
        ..
    } = *ctx;
    let Yard { is_ar_col, .. } = *yard;
    let fits_dock = |did: DesignId| yard.fits_dock(did);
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
                        let mr = compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate;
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

    YardDesigns {
        best_miner_rate,
        planet_miner_id,
        planet_freighter_id,
    }
}

/// Fleet-building goals for Alternate Reality (AR) yards, which have no mines and so juggle remote
/// miners, freighters and warships against scarce surface minerals.
struct ArGoals {
    ar_yard_ready: bool,
    ar_miner_target: u32,
    early_ar_miners: u32,
    ar_miner_is_heavy: bool,
    ar_heavy_miner_yard_ok: bool,
    miner_concurrent_cap: u32,
    ar_need_warships_first: bool,
    early_ar_freighters: u32,
}

fn ar_goals(ctx: &EmpirePlan, yard: &Yard, designs: &YardDesigns) -> ArGoals {
    let EmpirePlan {
        view,
        profile,
        emp,
        didx,
        ref inv,
        rush_alarm,
        unlimited_docks,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        p_res_est,
        ..
    } = *yard;
    let YardDesigns {
        best_miner_rate,
        planet_miner_id,
        ..
    } = *designs;
    let ar_unlim_sbs = unlimited_docks as u32;
    let ar_unlim_sbs_est = ar_unlim_sbs;
    let ar_yard_ready =
        !is_ar_col || p.is_homeworld || p.population >= 12_000 || view.owned_planets.len() <= 2;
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
    ArGoals {
        ar_yard_ready,
        ar_miner_target,
        early_ar_miners,
        ar_miner_is_heavy,
        ar_heavy_miner_yard_ok,
        miner_concurrent_cap,
        ar_need_warships_first,
        early_ar_freighters,
    }
}

/// The colony ship, miner, freighter, scout or other non-battle ship the empire needs most.
fn next_economy_ship(ctx: &EmpirePlan, yard: &Yard, queued: &QueuedBuilds) -> Option<ShipOrder> {
    let EmpirePlan {
        view,
        profile,
        emp,
        ref inv,
        warship_design_id,
        scout_design_id,
        colony_design_id,
        tanker_design_id,
        has_lr_scout_design,
        tankers_owned,
        rush_alarm,
        unvisited_count,
        scout_cap,
        colonizer_cap,
        freighter_cap,
        owned_sb_count,
        unlimited_docks,
        starved_yards,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        fac_ready,
        ..
    } = *yard;
    if profile.difficulty >= AiDifficulty::Standard && !is_ar_col && yard_mines_starved(ctx, yard) {
        // Order nothing, so zero-mineral AutoMine breaks mineral starvation first.
        return None;
    }
    let designs = yard_designs(ctx, yard);
    let goals = ar_goals(ctx, yard, &designs);
    let YardDesigns {
        best_miner_rate,
        planet_miner_id,
        planet_freighter_id,
        ..
    } = designs;
    let ArGoals {
        ar_yard_ready,
        ar_miner_target,
        early_ar_miners,
        ar_miner_is_heavy,
        ar_heavy_miner_yard_ok,
        miner_concurrent_cap,
        ar_need_warships_first,
        early_ar_freighters,
        ..
    } = goals;
    let fits_dock = |did: DesignId| yard.fits_dock(did);
    let ship_minerals_ok = |did: DesignId| -> bool {
        ctx.design(did).is_some_and(|d| {
            let c = compute_design_stats_for_race(d, &emp.tech, &emp.race).cost;
            yard.has_minerals(&c.minerals)
        })
    };
    let buildable = |role: ShipRole, id: Option<DesignId>, count: u32| -> Option<ShipOrder> {
        id.filter(|&id| fits_dock(id) && (!is_ar_col || ship_minerals_ok(id)))
            .map(|id| (role, id, count))
    };
    let ar_unlim_sbs_est = unlimited_docks as u32;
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
        && inv.freighters + queued.freighters == 0
        && planet_freighter_id.is_some_and(fits_dock)
        && (fac_ready || (is_ar_col && (inv.raw_miners >= 1 || planet_miner_id.is_none())));
    let need_garrison = profile.difficulty >= AiDifficulty::Standard
        && inv.warships + queued.warships < 3
        && (view.year >= 2414 || rush_alarm || owned_sb_count >= 2)
        && ((is_ar_col && p.population >= 50_000) || (!is_ar_col && p.factories >= 16))
        && warship_design_id.is_some_and(fits_dock)
        && (rush_alarm
            || inv.colony_ships + queued.colony_ships >= if is_ar_col { 2 } else { 1 }
            || colonizer_cap == 0);
    let qj5_scout_ok = has_lr_scout_design || inv.raw_scouts + queued.scouts < 5;

    if is_ar_col
        && planet_miner_id.is_some_and(ship_minerals_ok)
        && ar_yard_ready
        && ar_heavy_miner_yard_ok
        && queued.miners < miner_concurrent_cap
        && inv.miners + queued.miners
            < if ar_miner_is_heavy && inv.raw_miners >= 5 {
                early_ar_miners.min(2)
            } else {
                early_ar_miners
            }
        && (inv.colony_ships + queued.colony_ships >= 2 || colonizer_cap == 0 || inv.raw_miners < 2)
    {
        // Scale early Ar remote miners alongside colonies so orbital habitats get Fe/Ge to upgrade!
        planet_miner_id.map(|mid| (ShipRole::Miner, mid, 1))
    } else if need_first_fr && inv.colony_ships + queued.colony_ships >= 1 {
        buildable(ShipRole::Freighter, planet_freighter_id, 1)
    } else if need_garrison {
        buildable(ShipRole::Garrison, warship_design_id, 2)
    } else if p.factories >= 8 && rush_needs_scouts(ctx, queued) {
        buildable(ShipRole::Scout, scout_design_id, 1)
    } else if inv.colony_ships + queued.colony_ships < sb_col_cap
        && (!is_ar_col
            || ((!ar_need_warships_first && (inv.colony_ships < 6 || starved_yards < 4))
                && (inv.raw_miners >= 1 || inv.colony_ships == 0 || planet_miner_id.is_none())))
    {
        buildable(ShipRole::ColonyShip, colony_design_id, 1)
    } else if is_ar_col
        && ar_yard_ready
        && !ar_need_warships_first
        && inv.freighters + queued.freighters < early_ar_freighters.min(freighter_cap)
        && (inv.raw_miners >= 2 || planet_miner_id.is_none())
        && buildable(ShipRole::Freighter, planet_freighter_id, 1).is_some()
    {
        // Queue AR pop-spreading freighters ahead of secondary miners/scouts, without ever
        // preempting the ColonyShip wave!
        buildable(ShipRole::Freighter, planet_freighter_id, 1)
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
        && queued.miners < miner_concurrent_cap
        && inv.miners + queued.miners < ar_miner_target
    {
        planet_miner_id.map(|mid| (ShipRole::Miner, mid, 1))
    } else if (unvisited_count > 3 || emp.race.has_lrt(Lrt::Nas))
        && (!ar_need_warships_first || inv.scouts + queued.scouts < 3)
        && inv.scouts + queued.scouts < scout_cap
        && qj5_scout_ok
        && ((is_ar_col && (inv.raw_miners >= 1 || planet_miner_id.is_none())) || p.factories >= 8)
    {
        buildable(ShipRole::Scout, scout_design_id, 1)
    } else if inv.freighters + queued.freighters < freighter_cap
        && !ar_need_warships_first
        && (fac_ready
            || (is_ar_col && ar_yard_ready && (inv.raw_miners >= 1 || planet_miner_id.is_none())))
    {
        buildable(ShipRole::Freighter, planet_freighter_id, 1)
    } else if view.width >= 1200.0
        && tankers_owned + queued.tankers
            < if profile.difficulty >= AiDifficulty::Standard && view.width >= 1800.0 {
                4
            } else {
                2
            }
        && (fac_ready || (is_ar_col && ar_yard_ready && inv.raw_miners >= 1))
    {
        buildable(ShipRole::Tanker, tanker_design_id, 1)
    } else if let Some(spec_did) = specialist_design(ctx, queued).filter(|&id| fits_dock(id)) {
        Some((ShipRole::Specialist, spec_did, 1))
    } else if !is_ar_col {
        let non_ar_miner_cap = if best_miner_rate >= 80 && starved_yards >= 3 && view.year >= 2440 {
            6
        } else if best_miner_rate >= 40 && starved_yards >= 2 && view.year >= 2435 {
            4
        } else {
            2
        };
        planet_miner_id
            .filter(|_| inv.miners + queued.miners < non_ar_miner_cap && view.year >= 2408)
            .map(|mid| (ShipRole::Miner, mid, 1))
    } else {
        None
    }
}

/// The primary race trait's signature support ship, while the empire has too few.
fn specialist_design(ctx: &EmpirePlan, queued: &QueuedBuilds) -> Option<DesignId> {
    let EmpirePlan {
        view,
        emp,
        minelayer_design_id,
        adjuster_design_id,
        raider_design_id,
        minelayers_owned,
        adjusters_owned,
        raiders_owned,
        ..
    } = *ctx;
    match emp.race.prt {
        Prt::Sd
            if minelayers_owned + queued.specialists
                < ((view.owned_planets.len() as u32) / 6).clamp(3, 8) =>
        {
            minelayer_design_id
        }
        Prt::Ca if adjusters_owned + queued.specialists < 2 => adjuster_design_id,
        Prt::Ss if raiders_owned + queued.specialists < 2 => raider_design_id,
        _ => None,
    }
}

/// The frigate-rush opening needs a long-range scout until it has found someone to attack.
fn rush_needs_scouts(ctx: &EmpirePlan, queued: &QueuedBuilds) -> bool {
    let EmpirePlan {
        view,
        profile,
        didx,
        ref inv,
        has_lr_scout_design,
        ..
    } = *ctx;
    if profile.archetype != crate::ai_profile::AiArchetype::FrigateRushCheese {
        return false;
    }
    let has_hostile_world = view.planet_reports.iter().any(|pr| {
        pr.intel
            .as_ref()
            .and_then(|i| i.owner)
            .is_some_and(|o| is_hostile_empire(view, o))
    });
    if has_hostile_world {
        return false;
    }
    if has_lr_scout_design {
        return inv.scouts + queued.scouts < 2;
    }
    let is_recon_scout = |c: &CachedDesign<'_>| {
        c.design.hull == HullId::Scout
            && !c.stats.is_armed()
            && c.stats.scanner_range >= 40.0
            && c.stats.fuel_capacity >= 200
    };
    let recon = |did: DesignId| didx.get(did).is_some_and(is_recon_scout);
    let have_one = view
        .owned_fleets
        .iter()
        .flat_map(|f| f.ships.iter())
        .any(|(&did, &cnt)| cnt > 0 && recon(did))
        || view
            .owned_planets
            .iter()
            .flat_map(|op| op.queue.iter())
            .any(|it| matches!(it.kind, QueueItemKind::Ship(did) if it.count > 0 && recon(did)));
    didx.iter().any(is_recon_scout) && !have_one
}

/// Whether an AR yard is established enough to spend minerals on warships.
fn ar_combat_ready(ctx: &EmpirePlan, yard: &Yard) -> bool {
    let EmpirePlan {
        emp,
        ref inv,
        rush_alarm,
        unlimited_docks,
        ..
    } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    let ar_unlim_sbs = unlimited_docks;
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
    is_ar_col
        && !ar_col_hold_for_unlim_sb
        && (planet_has_unlimited_dock(p, emp) || rush_alarm)
        && ((ar_unlim_sbs >= 2 && inv.raw_miners >= 4)
            || rush_alarm
            || (p.population >= 60_000 && inv.raw_miners >= 4 && inv.warships < 8))
}

fn fits_budget(yard: &Yard, cost: &Cost) -> bool {
    let res_mult = if yard.is_ar_col { 8 } else { 5 };
    cost.resources <= (yard.p_res_est.max(1) * res_mult).max(200)
        && yard.has_minerals(&cost.minerals)
}

/// A bomber, support ship or warship for a yard with nothing better to do.
fn next_combat_ship(ctx: &EmpirePlan, yard: &Yard, queued: &QueuedBuilds) -> Option<ShipOrder> {
    let EmpirePlan {
        view,
        ref inv,
        rush_alarm,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        fac_cap,
        fac_ready,
        ..
    } = *yard;
    let ar_combat_ready = ar_combat_ready(ctx, yard);
    if !fac_ready && !ar_combat_ready {
        return None;
    }
    // Mature factory gate keeps young colonies booming unless P2 early rush alarm demands defenders.
    if !(ar_combat_ready || rush_alarm || p.factories >= fac_cap.min(24)) {
        return None;
    }
    if (is_ar_col || p.factories >= 16)
        && inv.warships >= 6
        && view.year.is_multiple_of(2)
        && inv.bombers + queued.bombers < bomber_cap(ctx, yard)
    {
        if let Some(bid) = choose_bomber(ctx, yard) {
            return Some((ShipRole::Bomber, bid, 2));
        }
    }
    if !(is_ar_col || p.factories >= 16 || (rush_alarm && p.factories >= 10)) {
        return None;
    }
    next_support_ship(ctx, yard, queued).or_else(|| {
        choose_warship(ctx, yard).map(|wid| (ShipRole::Warship, wid, warship_batch(ctx, yard, wid)))
    })
}

fn bomber_cap(ctx: &EmpirePlan, yard: &Yard) -> u32 {
    let EmpirePlan {
        view,
        profile,
        ref inv,
        ..
    } = *ctx;
    let Yard { is_ar_col, .. } = *yard;
    let max_b = if profile.sustained_bombing {
        60
    } else if view.width >= 1200.0 {
        28
    } else {
        20
    };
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
}

fn choose_bomber(ctx: &EmpirePlan, yard: &Yard) -> Option<DesignId> {
    let EmpirePlan {
        emp,
        didx,
        bomber_design_id,
        unlimited_docks,
        ..
    } = *ctx;
    let Yard { p, p_res_est, .. } = *yard;
    let fits_dock = |did: DesignId| yard.fits_dock(did);
    let best_bomber_pwr: u32 = bomber_design_id
        .and_then(|id| didx.get(id))
        .map(|c| c.total_bomb_power)
        .unwrap_or(0);
    let p_res = p_res_est.max(1);
    let require_modern_bomber = best_bomber_pwr >= 1_000 && unlimited_docks >= 2;
    emp.designs
        .iter()
        .filter(|d| {
            let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
            let b_pwr = st.bomb_power + st.bomb_smart_pop;
            b_pwr > 0
                && (!require_modern_bomber || b_pwr.saturating_mul(2) >= best_bomber_pwr)
                && fits_dock(d.id)
                && fits_budget(yard, &st.cost)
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
        })
}

/// Chaff or support destroyers answering the threats seen so far.
fn next_support_ship(ctx: &EmpirePlan, yard: &Yard, queued: &QueuedBuilds) -> Option<ShipOrder> {
    let EmpirePlan {
        view,
        profile,
        emp,
        didx,
        ref inv,
        ref threats,
        chaff_design_id,
        support_dd_id,
        support_owned,
        ..
    } = *ctx;
    let fits_dock = |did: DesignId| yard.fits_dock(did);
    let hostile_mines_seen = view
        .visible_minefields
        .iter()
        .any(|mf| is_hostile_empire(view, mf.owner) && mf.mines > 0);
    let support_cap = (inv.warships / 6).min(16);
    let need_tach_support = emp.race.prt == Prt::Is
        && threats.enemy_has_cloak
        && support_owned < 2
        && support_dd_id.is_some_and(|sid| {
            fits_dock(sid) && didx.get(sid).is_some_and(|c| c.stats.tachyon_detectors > 0)
        });
    if profile.difficulty < AiDifficulty::Hard || queued.support > 0 || inv.warships < 4 {
        return None;
    }
    if support_owned >= support_cap
        && !(hostile_mines_seen && support_owned < 4)
        && !need_tach_support
    {
        return None;
    }
    let (design, count) = if need_tach_support {
        (support_dd_id, 1)
    } else if hostile_mines_seen && support_owned < 4 {
        (support_dd_id, 2)
    } else if threats.enemy_torps > threats.enemy_beams && inv.warships >= 12 {
        (chaff_design_id, 2)
    } else if threats.enemy_shields > threats.enemy_armor {
        (support_dd_id, 1)
    } else {
        (None, 0)
    };
    design
        .filter(|&id| fits_dock(id))
        .map(|id| (ShipRole::Support, id, count))
}

/// The oldest hull (by construction level) this yard should still build warships on.
fn modern_hull_floor(ctx: &EmpirePlan, yard: &Yard, best_war_req: u8) -> u8 {
    let EmpirePlan {
        profile,
        emp,
        didx,
        ref inv,
        warship_design_id,
        rush_alarm,
        unlimited_docks,
        ..
    } = *ctx;
    let Yard {
        p,
        is_ar_col,
        p_res_est,
        ..
    } = *yard;
    let fits_dock = |did: DesignId| yard.fits_dock(did);
    let p_res = p_res_est.max(1);
    let unlim_sbs = unlimited_docks;
    let ar_unlim_sbs = unlimited_docks;
    let fits_cap_hull = best_war_req >= 13
        && inv.warships >= 10
        && warship_design_id.is_some_and(fits_dock)
        && profile.difficulty >= AiDifficulty::Hard
        && unlim_sbs >= 2
        && didx.iter().any(|c| {
            c.is_main_warship
                && c.hull_spec.req_construction >= 13
                && fits_dock(c.design.id)
                && fits_budget(yard, &c.stats.cost)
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
                    p.surface.ironium >= 35 && p.surface.boranium >= 30 && p.surface.germanium >= 10
                } else {
                    p.surface.ironium >= 90 && p.surface.boranium >= 50 && p.surface.germanium >= 15
                }));
    if want_battleship_floor {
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
    }
}

fn choose_warship(ctx: &EmpirePlan, yard: &Yard) -> Option<DesignId> {
    let EmpirePlan {
        didx,
        warship_design_id,
        ar_secondary_beam_id,
        rush_alarm,
        unlimited_docks,
        ..
    } = *ctx;
    let Yard { p, is_ar_col, .. } = *yard;
    let fits_dock = |did: DesignId| yard.fits_dock(did);
    let ar_unlim_sbs = unlimited_docks;
    let best_war_req = warship_design_id
        .and_then(|id| didx.get(id))
        .map(|c| c.hull_spec.req_construction)
        .unwrap_or(0);
    let ar_skip_obsolete_dock_warship = is_ar_col
        && ar_unlim_sbs >= 2
        && best_war_req >= 9
        && !warship_design_id.is_some_and(fits_dock)
        && !rush_alarm;
    if ar_skip_obsolete_dock_warship {
        return None;
    }
    let modern_hull_floor = modern_hull_floor(ctx, yard, best_war_req);
    didx.iter()
        .filter(|c| {
            c.is_main_warship
                && c.hull_spec.req_construction >= modern_hull_floor
                && fits_dock(c.design.id)
                && fits_budget(yard, &c.stats.cost)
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
}

fn warship_batch(ctx: &EmpirePlan, yard: &Yard, wid: DesignId) -> u32 {
    let EmpirePlan { profile, didx, .. } = *ctx;
    let Yard {
        p,
        is_ar_col,
        p_res_est,
        ..
    } = *yard;
    let p_res = p_res_est.max(1);
    let wid_fits_full = didx
        .get(wid)
        .is_some_and(|c| fits_budget(yard, &c.stats.cost));
    let mut batch = if profile.difficulty == AiDifficulty::Expert {
        if is_ar_col && p_res >= 800 {
            5
        } else if p.factories >= 48 || p_res >= 400 {
            4
        } else if p.factories >= 26 || (is_ar_col && p.population >= 150_000) {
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
    batch
}

/// Auto-build orders that keep factories, mines, terraforming and defenses growing.
fn push_standing_orders(ctx: &EmpirePlan, yard: &Yard, q: &mut Vec<BuildQueueItem>) {
    let EmpirePlan {
        profile,
        emp,
        report_by_id,
        ..
    } = *ctx;
    let Yard { p, mine_cap, .. } = *yard;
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
