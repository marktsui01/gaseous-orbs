//! Shared per-turn design cache, canonical design roles, and geometry helpers for `sim_ai`.

use sim_core::rules::{compute_design_stats_for_race, hull_spec, same_team_map, HullSpec};
use sim_core::state::{
    ComponentId, ComputedShipStats, DesignId, Empire, EmpireId, Fleet, HullId, PlanetId,
    PlanetReportView, PlayerView, QueueItemKind, ShipDesign,
};
use std::collections::{BTreeMap, BTreeSet};

/// Canonical single-source-of-truth role for a ship or starbase blueprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignRole {
    Starbase,
    Colonizer,
    Miner,
    Minelayer,
    Adjuster,
    Raider,
    Bomber,
    SupportWarship,
    Warship,
    Freighter,
    Tanker,
    Scout,
    Other,
}

/// Precomputed per-turn metadata for one `ShipDesign`, avoiding repeated stat recomputation.
pub struct CachedDesign<'a> {
    pub design: &'a ShipDesign,
    pub stats: ComputedShipStats,
    pub hull_spec: HullSpec,
    pub role: DesignRole,
    pub has_beam_weapon: bool,
    pub has_fuel_mizer: bool,
    pub is_bomber: bool,
    pub is_support_warship: bool,
    pub is_main_warship: bool,
    pub is_dedicated_raider: bool,
    pub is_pure_scout: bool,
    pub is_freighter: bool,
    pub is_tanker: bool,
    pub total_bomb_power: u32,
    pub tactical_power: u32,
}

/// Shared physics-grounded combat power estimate used for both owned and scanned designs.
pub fn tactical_power_for_stats(hs: &HullSpec, st: &ComputedShipStats) -> u32 {
    let comp_bonus = st.computer_bonus.clamp(0.0, 0.90);
    let weap: u32 = st
        .weapons
        .iter()
        .map(|w| {
            let eff_acc = if !w.is_torpedo {
                1.0f32
            } else {
                (1.0 - (1.0 - w.base_accuracy) * (1.0 - comp_bonus)).clamp(w.base_accuracy, 0.95)
            };
            let cap_mult = if w.is_capital_missile {
                1.45f32
            } else {
                1.0f32
            };
            let range_mult = if w.range >= 6 {
                1.30f32
            } else if w.range == 5 {
                1.15f32
            } else if w.range <= 1 {
                0.80f32
            } else {
                1.0f32
            };
            let per_shot =
                (w.damage_per_shot as f32 * eff_acc * cap_mult * range_mult).round() as u32;
            per_shot.saturating_mul(w.count) + w.count * 8
        })
        .sum();
    if weap == 0 {
        0
    } else {
        weap + (hs.req_construction as u32) * 12 + (st.armor + st.shields) / 6
    }
}

impl<'a> CachedDesign<'a> {
    pub fn from_design(design: &'a ShipDesign, emp: &Empire) -> Self {
        let stats = compute_design_stats_for_race(design, &emp.tech, &emp.race);
        let hs = hull_spec(design.hull);
        let is_bomber = stats.bomb_power > 0 || stats.bomb_smart_pop > 0;
        let is_support_warship =
            design.name.starts_with("Support DD ") || design.name.starts_with("Chaff ");
        let is_main_warship = !hs.is_starbase
            && stats.is_armed()
            && stats.mine_layers.is_empty()
            && !is_support_warship;
        let is_dedicated_raider =
            !hs.is_starbase && stats.steal_cargo && !stats.is_armed() && !is_bomber;
        let is_pure_scout = design.hull == HullId::Scout
            && !stats.is_armed()
            && stats.terraform_rate == 0
            && !stats.steal_cargo;
        let is_freighter = !stats.can_colonize && !stats.is_armed() && stats.cargo_capacity >= 50;
        let is_tanker = !stats.can_colonize
            && !stats.is_armed()
            && stats.cargo_capacity == 0
            && stats.fuel_capacity >= 700
            && stats.fuel_gen_per_year > 0;
        let has_beam_weapon = stats.weapons.iter().any(|w| !w.is_torpedo);
        let has_fuel_mizer = design
            .slots
            .iter()
            .any(|s| s.component == ComponentId::FuelMizer);
        let total_bomb_power = stats.bomb_power + stats.bomb_smart_pop;
        let tactical_power = tactical_power_for_stats(&hs, &stats);

        let role = if hs.is_starbase {
            DesignRole::Starbase
        } else if stats.can_colonize {
            DesignRole::Colonizer
        } else if stats.mining_rate > 0 {
            DesignRole::Miner
        } else if !stats.mine_layers.is_empty() {
            DesignRole::Minelayer
        } else if stats.terraform_rate > 0 {
            DesignRole::Adjuster
        } else if is_dedicated_raider {
            DesignRole::Raider
        } else if is_bomber {
            DesignRole::Bomber
        } else if is_support_warship {
            DesignRole::SupportWarship
        } else if stats.is_armed() {
            DesignRole::Warship
        } else if is_tanker {
            DesignRole::Tanker
        } else if is_freighter {
            DesignRole::Freighter
        } else if is_pure_scout {
            DesignRole::Scout
        } else {
            DesignRole::Other
        };

        Self {
            design,
            stats,
            hull_spec: hs,
            role,
            has_beam_weapon,
            has_fuel_mizer,
            is_bomber,
            is_support_warship,
            is_main_warship,
            is_dedicated_raider,
            is_pure_scout,
            is_freighter,
            is_tanker,
            total_bomb_power,
            tactical_power,
        }
    }

    pub fn is_free_warp_scout(&self) -> bool {
        self.stats.is_ramscoop || self.has_fuel_mizer
    }

    pub fn combat_score(&self) -> u32 {
        let dps: u32 = self
            .stats
            .weapons
            .iter()
            .map(|w| w.damage_per_shot * w.count)
            .sum();
        let hp = self.stats.armor + self.stats.shields;
        dps.saturating_mul(2) + hp / 10 + u32::from(self.hull_spec.req_construction) * 20
    }
}

/// Per-turn indexed view of an empire's designs and precomputed stats.
pub struct DesignIndex<'a> {
    by_id: BTreeMap<DesignId, CachedDesign<'a>>,
    order: Vec<DesignId>,
}

impl<'a> DesignIndex<'a> {
    pub fn new(emp: &'a Empire) -> Self {
        let mut by_id = BTreeMap::new();
        let mut order = Vec::with_capacity(emp.designs.len());
        for d in &emp.designs {
            order.push(d.id);
            by_id.insert(d.id, CachedDesign::from_design(d, emp));
        }
        Self { by_id, order }
    }

    #[inline]
    pub fn get(&self, id: DesignId) -> Option<&CachedDesign<'a>> {
        self.by_id.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &CachedDesign<'a>> {
        self.order.iter().filter_map(|id| self.by_id.get(id))
    }

    pub fn ship_design_count(&self) -> usize {
        self.iter().filter(|c| !c.hull_spec.is_starbase).count()
    }

    pub fn starbase_design_count(&self) -> usize {
        self.iter().filter(|c| c.hull_spec.is_starbase).count()
    }

    pub fn best_warship_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.is_main_warship)
            .max_by_key(|c| {
                (
                    c.hull_spec.req_construction,
                    c.stats.is_ramscoop,
                    c.stats.cost.resources,
                    c.design.id,
                )
            })
            .map(|c| c.design.id)
    }

    pub fn best_warship_id_for_emp(&self, emp: &Empire) -> Option<DesignId> {
        if emp.race.prt == sim_core::state::Prt::Ar {
            self.iter()
                .filter(|c| c.is_main_warship)
                .max_by_key(|c| {
                    (
                        c.hull_spec.req_construction,
                        !c.design.name.starts_with("Beam "),
                        c.design.id,
                    )
                })
                .map(|c| c.design.id)
        } else {
            self.best_warship_id()
        }
    }

    pub fn best_bomber_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.is_bomber)
            .max_by_key(|c| c.total_bomb_power)
            .map(|c| c.design.id)
    }

    pub fn best_scout_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.is_pure_scout)
            .max_by_key(|c| (c.stats.is_ramscoop, c.stats.warp_speed, c.design.id))
            .map(|c| c.design.id)
    }

    pub fn best_colonizer_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.stats.can_colonize)
            .max_by_key(|c| {
                (
                    !c.stats.is_radiating,
                    c.stats.is_ramscoop,
                    c.stats.warp_speed,
                    c.design.id,
                )
            })
            .map(|c| c.design.id)
    }

    pub fn best_freighter_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.is_freighter)
            .max_by_key(|c| {
                (
                    c.stats.cargo_capacity,
                    c.stats.is_ramscoop,
                    c.stats.warp_speed,
                    c.design.id,
                )
            })
            .map(|c| c.design.id)
    }

    pub fn best_tanker_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.is_tanker)
            .max_by_key(|c| c.stats.fuel_capacity)
            .map(|c| c.design.id)
    }

    pub fn best_miner_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.stats.mining_rate > 0)
            .max_by_key(|c| (c.stats.mining_rate, c.design.id))
            .map(|c| c.design.id)
    }

    pub fn best_minelayer_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| !c.stats.mine_layers.is_empty())
            .max_by_key(|c| c.stats.mine_layers.iter().map(|(_, m)| *m).sum::<u32>())
            .map(|c| c.design.id)
    }

    pub fn best_adjuster_id(&self) -> Option<DesignId> {
        self.iter()
            .find(|c| c.stats.terraform_rate > 0)
            .map(|c| c.design.id)
    }

    pub fn best_raider_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.is_dedicated_raider)
            .max_by_key(|c| c.design.id)
            .map(|c| c.design.id)
    }

    pub fn chaff_id(&self) -> Option<DesignId> {
        self.iter()
            .find(|c| c.design.name.starts_with("Chaff "))
            .map(|c| c.design.id)
    }

    pub fn support_dd_id(&self) -> Option<DesignId> {
        self.iter()
            .filter(|c| c.design.name.starts_with("Support DD "))
            .max_by_key(|c| (c.stats.tachyon_detectors > 0, c.design.id))
            .map(|c| c.design.id)
    }
}

/// Returns true if a fleet has an active movement waypoint away from its current coordinates.
#[inline]
pub fn fleet_is_moving(f: &Fleet) -> bool {
    f.waypoints.len() > 1
        || f.waypoints
            .first()
            .is_some_and(|w| (w.x - f.x).abs() > 0.5 || (w.y - f.y).abs() > 0.5)
}

/// Returns true when two positions are co-located within standard orbit tolerance (`0.5` ly).
#[inline]
pub fn at_same_pos(ax: f32, ay: f32, bx: f32, by: f32) -> bool {
    (ax - bx).abs() < 0.5 && (ay - by).abs() < 0.5
}

/// Squared Euclidean distance truncated to `i32` for deterministic `min_by_key` nearest-target queries.
#[inline]
pub fn dist_sq_i32(ax: f32, ay: f32, bx: f32, by: f32) -> i32 {
    ((ax - bx).powi(2) + (ay - by).powi(2)) as i32
}

/// The view with some designs hidden, along with the fleets and queue items that use them.
pub fn without_designs(view: &PlayerView, hide: fn(&ShipDesign) -> bool) -> PlayerView {
    let designs = view.empire.designs.iter().filter(|d| hide(d));
    let hidden: BTreeSet<_> = designs.map(|d| d.id).collect();
    let mut v = view.clone();
    v.owned_fleets
        .retain(|f| !f.ships.keys().any(|id| hidden.contains(id)));
    v.empire.designs.retain(|d| !hidden.contains(&d.id));
    for p in &mut v.owned_planets {
        p.queue
            .retain(|q| !matches!(q.kind, QueueItemKind::Ship(id) if hidden.contains(&id)));
    }
    v
}

/// Returns true if `other` belongs to the viewing empire's team (including self).
#[inline]
pub fn is_ally_empire(view: &PlayerView, other: EmpireId) -> bool {
    same_team_map(&view.teams, view.empire.id, other)
}

/// Returns true if `other` is a different empire on the viewing empire's team.
#[inline]
pub fn is_teammate_empire(view: &PlayerView, other: EmpireId) -> bool {
    other != view.empire.id && is_ally_empire(view, other)
}

/// Returns true if `other` is hostile to the viewing empire (not self and not a teammate).
#[inline]
pub fn is_hostile_empire(view: &PlayerView, other: EmpireId) -> bool {
    !is_ally_empire(view, other)
}

/// Parses `"<empire_id>:<design_id>"` keys in `seen_designs` and filters out teammate blueprints.
#[inline]
pub fn seen_design_is_hostile(view: &PlayerView, key: &str) -> bool {
    key.split(':')
        .next()
        .and_then(|s| s.parse::<EmpireId>().ok())
        .is_none_or(|owner| is_hostile_empire(view, owner))
}

/// Returns true if `pid` is owned by us or is a known teammate starbase planet.
pub fn is_friendly_starbase_planet(
    view: &PlayerView,
    report_by_id: &BTreeMap<PlanetId, &PlanetReportView>,
    pid: PlanetId,
) -> bool {
    view.owned_planets.iter().any(|op| op.id == pid)
        || report_by_id
            .get(&pid)
            .and_then(|pr| pr.intel.as_ref())
            .is_some_and(|i| {
                i.has_starbase && i.owner.is_some_and(|o| is_teammate_empire(view, o))
            })
}

/// Returns the nearest friendly starbase `(planet_id, x, y)` suitable for refueling or armor repair.
pub fn nearest_friendly_starbase(
    view: &PlayerView,
    f: &Fleet,
    for_refuel: bool,
) -> Option<(PlanetId, f32, f32)> {
    let own_best = view
        .owned_planets
        .iter()
        .filter(|p| crate::ai_t1::planet_can_refuel(p, &view.empire))
        .min_by_key(|p| dist_sq_i32(p.x, p.y, f.x, f.y))
        .map(|p| (p.id, p.x, p.y, (p.x - f.x).hypot(p.y - f.y)));

    let ally_best = view
        .planet_reports
        .iter()
        .filter(|pr| {
            pr.intel.as_ref().is_some_and(|i| {
                i.has_starbase && i.owner.is_some_and(|o| is_teammate_empire(view, o))
            }) && (!for_refuel || !at_same_pos(pr.x, pr.y, f.x, f.y))
        })
        .min_by_key(|pr| dist_sq_i32(pr.x, pr.y, f.x, f.y))
        .map(|pr| (pr.id, pr.x, pr.y, (pr.x - f.x).hypot(pr.y - f.y)));

    match (own_best, ally_best) {
        (Some(own), Some(ally)) => {
            let prefer_ally = if for_refuel {
                ally.3 < own.3 * 0.75
                    || (view.ally_stargates.contains_key(&ally.0) && ally.3 < own.3)
            } else {
                ally.3 < own.3
            };
            if prefer_ally {
                Some((ally.0, ally.1, ally.2))
            } else {
                Some((own.0, own.1, own.2))
            }
        }
        (Some(own), None) => Some((own.0, own.1, own.2)),
        (None, Some(ally)) => Some((ally.0, ally.1, ally.2)),
        (None, None) => None,
    }
}
