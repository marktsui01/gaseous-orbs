//! Picks warship designs by fighting them, at equal cost, against the enemy designs seen so far.

use bot_kit::forecast::{house_tactic, Forecaster, Side};
use bot_kit::is_enemy;
use bot_kit::sim_ai::ai_t2::{
    analyze_seen_threats_from_view, best_engine_for_map, build_warship_design_t2_with_map,
    component_unlocked_any, hull_unlocked,
};
use bot_kit::sim_core::rules::{
    component_spec, hull_spec, planet_gross_resources, validate_design_strict_for_race,
    ComponentKind, MAX_SHIP_DESIGN_SLOTS,
};
use bot_kit::sim_core::state::{
    ComponentId, ComputedShipStats, Cost, DesignId, EmpireOrders, HullId, Planet, PlayerView,
    QueueItemKind, ShipDesign, SlotAssignment, SlotType,
};
use serde::{Deserialize, Serialize};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

const HULLS: [HullId; 6] = [
    HullId::Destroyer,
    HullId::Cruiser,
    HullId::BattleCruiser,
    HullId::Battleship,
    HullId::Dreadnought,
    HullId::Nubian,
];

/// Trial battles are at least this big, so losing a single ship does not swing the result.
const MIN_TRIAL_VALUE: f64 = 12_000.0;
/// Candidates fight with this share of the enemy's value. At even odds many designs score full marks.
const TRIAL_ODDS: f64 = 0.7;
/// Forecast budget the search must leave for fleet decisions.
const FLEET_RESERVE: u32 = 5_000;
const YEARS_BETWEEN_DESIGNS: u32 = 4;
/// How much better a new design has to score to be worth a design slot.
const MIN_GAIN: f64 = 0.1;

/// The best fit found so far for one hull.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Champion {
    slots: Vec<SlotAssignment>,
    score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Workshop {
    champions: BTreeMap<HullId, Champion>,
    /// Scores of designs already owned.
    owned: BTreeMap<DesignId, f64>,
    /// What the scores were measured against. They are redone when it changes.
    basis: u64,
    step: u32,
    last_new: u32,
}

fn price(st: &ComputedShipStats) -> f64 {
    f64::from(st.cost.resources.max(1)) + f64::from(st.cost.minerals.total())
}

/// A fleet of one design worth about `value`.
fn fleet(d: &ShipDesign, st: &ComputedShipStats, value: f64) -> Side {
    let mut side = Side::default();
    side.add(d, (value / price(st)).round().clamp(1.0, 500.0) as u32, 0);
    side
}

/// The battles every candidate has to fight: enemy warships in space, and an enemy starbase.
struct Trials {
    fights: Vec<(Side, f64)>,
    basis: u64,
}

impl Trials {
    fn new(view: &PlayerView, fc: &Forecaster) -> Self {
        let hostile = |key: &str| {
            key.split(':')
                .next()
                .and_then(|o| o.parse().ok())
                .is_some_and(|o| is_enemy(view, o))
        };
        let mut seen: Vec<(f64, &ShipDesign)> = view
            .empire
            .seen_designs
            .iter()
            .filter(|(k, _)| hostile(k))
            .map(|(_, d)| (d, fc.their_stats(d)))
            .filter(|(_, st)| st.is_armed())
            .map(|(d, st)| (price(&st), d))
            .collect();
        seen.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
        let base = seen
            .iter()
            .find(|(_, d)| hull_spec(d.hull).is_starbase)
            .copied();
        let mut ships: Vec<_> = seen
            .iter()
            .filter(|(_, d)| !hull_spec(d.hull).is_starbase)
            .take(2)
            .copied()
            .collect();
        if ships.is_empty() {
            // Nobody met yet: train against our own best ship.
            ships.extend(
                view.empire
                    .designs
                    .iter()
                    .map(|d| (d, fc.my_stats(d)))
                    .filter(|(_, st)| st.is_armed() && !st.is_starbase)
                    .map(|(d, st)| (price(&st), d))
                    .max_by(|a, b| a.0.total_cmp(&b.0)),
            );
        }
        let value = (ships.first().map_or(0.0, |s| s.0) * 12.0).max(MIN_TRIAL_VALUE);
        let mut fights = Vec::new();
        let mut basis = 0u64;
        let mut note = |id: DesignId| {
            basis = basis
                .wrapping_mul(1_000_003)
                .wrapping_add(u64::from(id) + 1)
        };
        for (_, d) in &ships {
            note(d.id);
            fights.push((fleet(d, &fc.their_stats(d), value), value * TRIAL_ODDS));
        }
        if let Some((cost, d)) = base {
            note(d.id);
            let side = Side {
                starbase: Some(d.clone()),
                ..Side::default()
            };
            fights.push((side, cost * 1.5));
        }
        let t = &view.empire.tech;
        for l in [
            t.energy,
            t.weapons,
            t.propulsion,
            t.construction,
            t.electronics,
            t.biotechnology,
        ] {
            note(l.into());
        }
        Self { fights, basis }
    }

    /// From -1 (lose everything, kill nothing) to 1 (the reverse).
    fn score(&self, d: &ShipDesign, fc: &Forecaster) -> Option<f64> {
        let st = fc.my_stats(d);
        let mut total = 0.0;
        for (theirs, value) in &self.fights {
            let mine = fleet(d, &st, *value);
            let o = fc.fight(&mine, house_tactic(&mine, |d| fc.my_stats(d)), theirs)?;
            total += o.their_loss / o.their_value.max(1.0) - o.my_loss / o.my_value.max(1.0);
        }
        Some(total / self.fights.len().max(1) as f64)
    }
}

/// Parts worth trying in a warship slot: the newest few of each kind, or nothing at all.
fn options(view: &PlayerView, allowed: &[SlotType]) -> Vec<Option<ComponentId>> {
    let mut by_kind: BTreeMap<u8, Vec<(u32, ComponentId)>> = BTreeMap::new();
    for id in ComponentId::ALL {
        let spec = component_spec(id);
        let (kind, power) = match spec.kind {
            ComponentKind::Beam {
                is_sapper: true,
                damage,
                ..
            } => (0, damage),
            ComponentKind::Beam {
                is_gatling: true,
                damage,
                ..
            } => (1, damage),
            ComponentKind::Beam { range, damage, .. } => (2 + range.min(3), damage),
            ComponentKind::Torpedo {
                is_capital_missile,
                damage,
                ..
            } => (6 + u8::from(is_capital_missile), damage),
            ComponentKind::Shield { shields } => (8, shields),
            ComponentKind::Armor { armor } => (9, armor),
            ComponentKind::Sharmor { shields, armor } => (10, shields + armor),
            ComponentKind::Computer { accuracy_bonus, .. } => (11, (accuracy_bonus * 100.0) as u32),
            ComponentKind::Capacitor { beam_mult_bonus }
            | ComponentKind::CapacitorWithInit {
                beam_mult_bonus, ..
            } => (12, (beam_mult_bonus * 100.0) as u32),
            ComponentKind::Deflector { .. } => (13, 1),
            ComponentKind::Jammer { jammer_pct } => (14, (jammer_pct * 100.0) as u32),
            ComponentKind::Thruster {
                speed_quarters_bonus,
            } => (15, speed_quarters_bonus.into()),
            _ => continue,
        };
        if component_unlocked_any(&view.empire, id, allowed) {
            by_kind.entry(kind).or_default().push((power, id));
        }
    }
    let mut out = vec![None];
    for parts in by_kind.values_mut() {
        parts.sort_by(|a, b| b.cmp(a));
        out.extend(parts.iter().take(2).map(|(_, id)| Some(*id)));
    }
    out
}

/// Every single-part change to a fit. Matching slots change together.
fn change(
    view: &PlayerView,
    hull: HullId,
    slots: &[SlotAssignment],
    step: u32,
) -> Option<Vec<SlotAssignment>> {
    let spec = hull_spec(hull);
    let mut groups: BTreeMap<(String, u8), Vec<usize>> = BTreeMap::new();
    for (i, s) in spec.slots.iter().enumerate() {
        if s.slot_type != SlotType::Engine {
            groups
                .entry((format!("{:?}", s.allowed_types), s.max_count))
                .or_default()
                .push(i);
        }
    }
    let mut changes: Vec<(Vec<usize>, Option<ComponentId>)> = Vec::new();
    for members in groups.values() {
        let first = members.first().and_then(|&i| spec.slots.get(i))?;
        for part in options(view, first.allowed_types) {
            changes.push((members.clone(), part));
            if members.len() > 1 {
                changes.extend(members.iter().map(|&i| (vec![i], part)));
            }
        }
    }
    let n = u32::try_from(changes.len()).ok().filter(|&n| n > 0)?;
    // A stride that shares no factor with most lengths mixes the slots up.
    let (members, part) = changes.get((step.wrapping_mul(7919) % n) as usize)?;
    let mut out: Vec<SlotAssignment> = slots
        .iter()
        .filter(|s| !members.contains(&s.slot_index))
        .copied()
        .collect();
    if let Some(component) = *part {
        for &i in members {
            out.push(SlotAssignment {
                slot_index: i,
                component,
                count: spec.slots.get(i)?.max_count,
            });
        }
    }
    out.sort_by_key(|s| s.slot_index);
    (out != slots).then_some(out)
}

pub fn improve(view: &PlayerView, orders: &mut EmpireOrders, shop: &mut Workshop, fc: &Forecaster) {
    let emp = &view.empire;
    let trials = Trials::new(view, fc);
    let make = |hull, slots: &[SlotAssignment]| ShipDesign {
        id: 0,
        name: format!("Caster {hull:?} {}", view.year),
        hull,
        slots: slots.to_vec(),
    };
    let valid = |d: &ShipDesign| {
        validate_design_strict_for_race(d, &emp.tech, &emp.race).is_ok()
            && fc.my_stats(d).is_armed()
    };
    if shop.basis != trials.basis {
        shop.basis = trials.basis;
        shop.owned.clear();
        let threats = analyze_seen_threats_from_view(view, true);
        for hull in HULLS.into_iter().filter(|h| hull_unlocked(emp, *h)) {
            let start = match shop.champions.get(&hull) {
                Some(c) => {
                    let mut slots = c.slots.clone();
                    if let Some(s) = slots.iter_mut().find(|s| {
                        hull_spec(hull)
                            .slots
                            .get(s.slot_index)
                            .is_some_and(|d| d.slot_type == SlotType::Engine)
                    }) {
                        s.component = best_engine_for_map(emp, true, view.width);
                    }
                    Some(slots)
                }
                None => build_warship_design_t2_with_map(
                    emp,
                    hull,
                    &threats,
                    view.width,
                    "Caster".to_string(),
                )
                .map(|d| d.slots),
            };
            if let Some(slots) = start {
                if let Some(score) = trials.score(&make(hull, &slots), fc) {
                    shop.champions.insert(hull, Champion { slots, score });
                }
            }
        }
    }
    let main_warships: Vec<&ShipDesign> = emp
        .designs
        .iter()
        .filter(|d| {
            HULLS.contains(&d.hull)
                && !d.name.starts_with("Chaff ")
                && !d.name.starts_with("Support DD ")
        })
        .filter(|d| {
            let st = fc.my_stats(d);
            st.is_armed() && st.mine_layers.is_empty() && st.bomb_power + st.bomb_smart_pop == 0
        })
        .collect();
    shop.owned
        .retain(|id, _| main_warships.iter().any(|d| d.id == *id));
    for d in &main_warships {
        if let Entry::Vacant(slot) = shop.owned.entry(d.id) {
            if let Some(s) = trials.score(d, fc) {
                slot.insert(s);
            }
        }
    }

    // Spend what is left on small changes to each hull's best fit.
    let hulls: Vec<HullId> = shop.champions.keys().copied().collect();
    let mut tries = 0;
    while fc.budget_left() > FLEET_RESERVE && !hulls.is_empty() && tries < 200 {
        tries += 1;
        shop.step = shop.step.wrapping_add(1);
        let Some(&hull) = hulls.get(shop.step as usize % hulls.len()) else {
            break;
        };
        let Some(c) = shop.champions.get_mut(&hull) else {
            break;
        };
        let Some(slots) = change(view, hull, &c.slots, shop.step / hulls.len() as u32) else {
            continue;
        };
        let d = make(hull, &slots);
        if !valid(&d) {
            continue;
        }
        let Some(score) = trials.score(&d, fc) else {
            break;
        };
        if score > c.score + 0.005 {
            *c = Champion { slots, score }
        }
    }

    // Register a clearly better design.
    let best_owned = shop.owned.values().copied().fold(-1.0, f64::max);
    let room = emp
        .designs
        .iter()
        .filter(|d| !hull_spec(d.hull).is_starbase)
        .count()
        < MAX_SHIP_DESIGN_SLOTS - 1;
    if room && view.year >= shop.last_new + YEARS_BETWEEN_DESIGNS {
        if let Some((hull, c)) = shop
            .champions
            .iter()
            .max_by(|a, b| a.1.score.total_cmp(&b.1.score))
        {
            let d = make(*hull, &c.slots);
            if c.score > best_owned + MIN_GAIN && valid(&d) {
                orders.new_designs.insert(0, d);
                shop.last_new = view.year;
            }
        }
    }
    requeue(view, orders, shop, &main_warships, fc);
}

/// Swaps queued warships for the best design each yard can build now.
fn requeue(
    view: &PlayerView,
    orders: &mut EmpireOrders,
    shop: &Workshop,
    warships: &[&ShipDesign],
    fc: &Forecaster,
) {
    let mut ranked: Vec<(f64, &ShipDesign, ComputedShipStats)> = warships
        .iter()
        .filter_map(|d| Some((*shop.owned.get(&d.id)?, *d, fc.my_stats(d))))
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    if let Some((_, best, _)) = ranked.first() {
        orders.delete_designs.retain(|id| *id != best.id);
    }
    let known: BTreeSet<DesignId> = warships.iter().map(|d| d.id).collect();
    for p in &view.owned_planets {
        let Some(queue) = orders.planet_queues.get_mut(&p.id) else {
            continue;
        };
        for item in queue.iter_mut() {
            let QueueItemKind::Ship(old) = item.kind else {
                continue;
            };
            if !known.contains(&old) || item.partial_paid != Cost::zero() {
                continue;
            }
            let Some(old_stats) = ranked.iter().find(|r| r.1.id == old).map(|r| &r.2) else {
                continue;
            };
            let Some((_, d, st)) = ranked
                .iter()
                .find(|(_, d, st)| d.id == old || buildable(view, p, st))
            else {
                continue;
            };
            if d.id != old {
                let count = (f64::from(item.count) * price(old_stats) / price(st))
                    .round()
                    .clamp(1.0, 40.0);
                item.kind = QueueItemKind::Ship(d.id);
                item.count = count as u32;
            }
        }
    }
}

fn buildable(view: &PlayerView, p: &Planet, st: &ComputedShipStats) -> bool {
    let dock = p
        .starbase
        .and_then(|id| view.empire.designs.iter().find(|d| d.id == id))
        .map(|d| hull_spec(d.hull).dock_capacity);
    let m = &st.cost.minerals;
    dock.is_some_and(|limit| limit.is_none_or(|kt| st.mass <= kt))
        && st.cost.resources
            <= planet_gross_resources(p, &view.empire)
                .saturating_mul(5)
                .max(200)
        && p.surface.ironium >= m.ironium
        && p.surface.boranium >= m.boranium
        && p.surface.germanium >= m.germanium
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_view;

    #[test]
    fn changes_keep_the_engine_and_fill_only_real_slots() {
        let view = test_view();
        let hull = HullId::Destroyer;
        let start = vec![SlotAssignment {
            slot_index: 0,
            component: ComponentId::QuickJump5,
            count: 1,
        }];
        let mut fits = 0;
        for step in 0..60 {
            let Some(slots) = change(&view, hull, &start, step) else {
                continue;
            };
            fits += 1;
            assert_eq!(slots.first(), start.first());
            for s in &slots {
                assert!(s.count <= hull_spec(hull).slots[s.slot_index].max_count);
            }
        }
        assert!(fits > 10);
    }

    #[test]
    fn full_memory_is_small() {
        let slots = vec![
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::TransGalacticSuperScoop,
                count: 10
            };
            16
        ];
        let shop = Workshop {
            champions: HULLS
                .into_iter()
                .map(|h| {
                    (
                        h,
                        Champion {
                            slots: slots.clone(),
                            score: 0.123_456_789,
                        },
                    )
                })
                .collect(),
            owned: (0..24).map(|id| (id + 1_000_000, 0.123_456_789)).collect(),
            ..Workshop::default()
        };
        assert!(bot_kit::save(&shop).unwrap().len() < 16_000);
    }
}
