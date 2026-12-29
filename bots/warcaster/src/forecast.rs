//! Runs the real combat code on battles that have not happened yet.

use bot_kit::sim_core::combat::{resolve_battle_with_races, BattleParticipant};
use bot_kit::sim_core::rules::{compute_design_stats_for_race, hull_spec, race_preset};
use bot_kit::sim_core::state::{
    BattlePlan, BattleTactic, ComponentId, ComputedShipStats, DesignId, Empire, HullId, Prt,
    RaceConfig, ShipDesign, TargetPriority, TechLevels,
};
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use std::cell::Cell;
use std::collections::BTreeMap;

const ME: u32 = 1;
const THEM: u32 = 2;
const MOBILE: u32 = 1;
const BASE: u32 = 2;

/// One side of a battle: a merged fleet and, if the fight is at a planet, its starbase.
#[derive(Debug, Clone, Default)]
pub struct Side {
    pub ships: BTreeMap<DesignId, Stack>,
    pub starbase: Option<ShipDesign>,
}

#[derive(Debug, Clone)]
pub struct Stack {
    pub design: ShipDesign,
    pub count: u32,
    pub armor_damage: u32,
}

impl Side {
    pub fn add(&mut self, design: &ShipDesign, count: u32, armor_damage: u32) {
        if count == 0 || hull_spec(design.hull).is_starbase {
            return;
        }
        let stack = self.ships.entry(design.id).or_insert_with(|| Stack {
            design: design.clone(),
            count: 0,
            armor_damage: 0,
        });
        stack.count = stack.count.saturating_add(count);
        stack.armor_damage = stack.armor_damage.saturating_add(armor_damage);
    }

    pub fn is_empty(&self) -> bool {
        self.ships.is_empty() && self.starbase.is_none()
    }
}

/// Losses are in resources plus minerals.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Outcome {
    pub my_value: f64,
    pub my_loss: f64,
    pub their_value: f64,
    pub their_loss: f64,
    /// Every armed enemy ship and starbase is dead and some of my ships are not.
    pub won: bool,
}

impl Outcome {
    pub fn my_loss_share(&self) -> f64 {
        self.my_loss / self.my_value.max(1.0)
    }
}

/// Simulates battles until this turn's budget runs out.
pub struct Forecaster<'a> {
    emp: &'a Empire,
    budget: Cell<u32>,
}

impl<'a> Forecaster<'a> {
    pub fn new(emp: &'a Empire, budget: u32) -> Self {
        Self {
            emp,
            budget: Cell::new(budget),
        }
    }

    pub fn budget_left(&self) -> u32 {
        self.budget.get()
    }

    pub fn my_stats(&self, d: &ShipDesign) -> ComputedShipStats {
        compute_design_stats_for_race(d, &self.emp.tech, &self.emp.race)
    }

    pub fn their_stats(&self, d: &ShipDesign) -> ComputedShipStats {
        compute_design_stats_for_race(d, &self.emp.tech, &likely_race(d))
    }

    /// `None` when out of budget.
    pub fn fight(&self, mine: &Side, tactic: BattleTactic, theirs: &Side) -> Option<Outcome> {
        if self.budget.get() == 0 {
            return None;
        }
        let their_race = theirs
            .ships
            .values()
            .map(|s| &s.design)
            .chain(theirs.starbase.as_ref())
            .map(likely_race)
            .find(|r| r.prt == Prt::Wm)
            .unwrap_or_default();
        let their_tactic = house_tactic(theirs, |d| self.their_stats(d));
        let mut parts = participants(ME, &self.emp.tech, mine, tactic);
        parts.extend(participants(THEM, &self.emp.tech, theirs, their_tactic));
        let races = BTreeMap::from([(ME, self.emp.race.clone()), (THEM, their_race.clone())]);
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let (replay, end) =
            resolve_battle_with_races(2400, 0.0, 0.0, None, &parts, &races, &mut rng);
        self.charge(replay.events.len(), tactic, their_tactic);

        let tally = |who: u32, side: &Side, race: &RaceConfig| {
            let (mut value, mut loss, mut armed_left) = (0.0, 0.0, 0u32);
            let left = end.fleet_ships.get(&(who * 10 + MOBILE));
            let hurt = end.fleet_armor_damage.get(&(who * 10 + MOBILE));
            for (id, s) in &side.ships {
                let st = compute_design_stats_for_race(&s.design, &self.emp.tech, race);
                let alive = left.and_then(|m| m.get(id)).copied().unwrap_or(0);
                let new_damage = hurt
                    .and_then(|m| m.get(id))
                    .map_or(0, |d| d.saturating_sub(s.armor_damage));
                let dead = f64::from(s.count.saturating_sub(alive))
                    + 0.5 * f64::from(new_damage) / f64::from(st.armor.max(1));
                let cost = price(&st);
                value += cost * f64::from(s.count);
                loss += cost * dead.min(f64::from(s.count));
                if st.is_armed() {
                    armed_left = armed_left.saturating_add(alive);
                }
            }
            let mut base_left = false;
            if let Some(d) = &side.starbase {
                let cost = price(&compute_design_stats_for_race(d, &self.emp.tech, race));
                base_left = end.surviving_starbases.contains(&(who * 10 + BASE));
                value += cost;
                if !base_left {
                    loss += cost;
                }
            }
            (value, loss, armed_left > 0, base_left)
        };
        let (my_value, my_loss, my_ships, _) = tally(ME, mine, &self.emp.race);
        let (their_value, their_loss, their_ships, their_base) = tally(THEM, theirs, &their_race);
        Some(Outcome {
            my_value,
            my_loss,
            their_value,
            their_loss,
            won: my_ships && !their_ships && !their_base,
        })
    }

    /// Kiting looks several moves ahead, which costs far more fuel than closing in.
    fn charge(&self, events: usize, mine: BattleTactic, theirs: BattleTactic) {
        let kite = |t, cost| if t == BattleTactic::Kite { cost } else { 0 };
        let per_event = 1 + kite(mine, 5) + kite(theirs, 3);
        let cost = u32::try_from(events)
            .unwrap_or(u32::MAX)
            .saturating_add(5)
            .saturating_mul(per_event);
        self.budget.set(self.budget.get().saturating_sub(cost));
    }

    /// Tries each tactic and keeps the one with the best trade.
    pub fn best_fight(&self, mine: &Side, theirs: &Side) -> Option<(BattleTactic, Outcome)> {
        [BattleTactic::MaximizeDamage, BattleTactic::Kite]
            .into_iter()
            .filter_map(|t| Some((t, self.fight(mine, t, theirs)?)))
            .max_by(|a, b| {
                let gain = |o: &Outcome| o.their_loss - o.my_loss;
                gain(&a.1).total_cmp(&gain(&b.1))
            })
    }
}

fn price(st: &ComputedShipStats) -> f64 {
    f64::from(st.cost.resources.max(1)) + f64::from(st.cost.minerals.total())
}

fn participants(
    who: u32,
    tech: &TechLevels,
    side: &Side,
    tactic: BattleTactic,
) -> Vec<BattleParticipant> {
    let plan = |tactic| BattlePlan {
        primary: TargetPriority::ArmedShips,
        secondary: TargetPriority::Any,
        tactic,
        disengage_round: 6,
        allow_mine_sweep: true,
    };
    let mut out = Vec::new();
    if !side.ships.is_empty() {
        out.push(BattleParticipant {
            fleet_id: Some(who * 10 + MOBILE),
            planet_id: None,
            empire_id: who,
            tech: *tech,
            battle_plan: plan(tactic),
            ships: side
                .ships
                .values()
                .map(|s| (s.design.clone(), s.count))
                .collect(),
            armor_damage: side
                .ships
                .iter()
                .map(|(id, s)| (*id, s.armor_damage))
                .collect(),
        });
    }
    if let Some(d) = &side.starbase {
        out.push(BattleParticipant {
            fleet_id: None,
            planet_id: Some(who * 10 + BASE),
            empire_id: who,
            tech: *tech,
            battle_plan: plan(BattleTactic::MaximizeDamage),
            ships: vec![(d.clone(), 1)],
            armor_damage: BTreeMap::new(),
        });
    }
    out
}

/// The tactic house AIs use: keep the distance when long-range torpedoes do most of the damage.
pub fn house_tactic(side: &Side, stats: impl Fn(&ShipDesign) -> ComputedShipStats) -> BattleTactic {
    let (mut torpedo, mut total) = (0u64, 0u64);
    for s in side.ships.values() {
        for w in &stats(&s.design).weapons {
            let damage = u64::from(w.damage_per_shot)
                .saturating_mul(u64::from(w.count))
                .saturating_mul(u64::from(s.count));
            total = total.saturating_add(damage);
            if w.is_torpedo && w.range >= 4 {
                torpedo = torpedo.saturating_add(damage);
            }
        }
    }
    if total > 0 && torpedo.saturating_mul(10) >= total.saturating_mul(6) {
        BattleTactic::Kite
    } else {
        BattleTactic::MaximizeDamage
    }
}

/// Enemy races are not shown, but some parts can only come from a War Monger.
fn likely_race(d: &ShipDesign) -> RaceConfig {
    let war_monger = matches!(d.hull, HullId::BattleCruiser | HullId::Dreadnought)
        || d.slots.iter().any(|s| {
            matches!(
                s.component,
                ComponentId::Blunderbuss | ComponentId::GatlingNeutrinoCannon
            )
        });
    if war_monger {
        race_preset(Prt::Wm)
    } else {
        RaceConfig::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_view;
    use bot_kit::sim_core::state::SlotAssignment;

    fn armed_side(emp: &Empire, count: u32) -> Side {
        let design = ShipDesign {
            id: 7,
            name: "Test".to_string(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        };
        assert!(compute_design_stats_for_race(&design, &emp.tech, &emp.race).is_armed());
        let mut side = Side::default();
        side.add(&design, count, 0);
        side
    }

    #[test]
    fn bigger_fleet_wins_and_smaller_fleet_loses() {
        let view = test_view();
        let forecaster = Forecaster::new(&view.empire, 100_000);
        let (big, small) = (armed_side(&view.empire, 30), armed_side(&view.empire, 2));
        let (_, up) = forecaster.best_fight(&big, &small).unwrap();
        assert!(up.won && up.their_loss > up.my_loss);
        let (_, down) = forecaster.best_fight(&small, &big).unwrap();
        assert!(!down.won && down.my_loss > down.their_loss);
    }

    #[test]
    fn forecasts_stop_when_the_budget_is_spent() {
        let view = test_view();
        let forecaster = Forecaster::new(&view.empire, 1);
        let side = armed_side(&view.empire, 3);
        assert!(forecaster.fight(&side, BattleTactic::Kite, &side).is_some());
        assert_eq!(forecaster.budget_left(), 0);
        assert!(forecaster.fight(&side, BattleTactic::Kite, &side).is_none());
    }

    #[test]
    fn same_design_joins_one_stack() {
        let view = test_view();
        let mut side = armed_side(&view.empire, 3);
        let design = side.ships[&7].design.clone();
        side.add(&design, 2, 50);
        side.add(&design, 0, 99);
        assert_eq!(
            (
                side.ships.len(),
                side.ships[&7].count,
                side.ships[&7].armor_damage
            ),
            (1, 5, 50)
        );
    }
}
