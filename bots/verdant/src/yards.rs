//! Fills shipyards that Expert leaves mostly idle: it queues one order per yard at a time, so a rich
//! world builds one ship and sends the rest of its output to research.

use bot_kit::knob;
use bot_kit::sim_ai::ai_common::DesignIndex;
use bot_kit::sim_core::rules::{hull_spec, planet_gross_resources};
use bot_kit::sim_core::state::{
    BuildQueueItem, Cost, DesignId, Empire, EmpireOrders, Minerals, Planet, PlayerView,
    QueueItemKind,
};

/// What one yard can still pay for this year.
pub struct Yard<'a> {
    pub planet: &'a Planet,
    pub left: Cost,
    dock: Option<u32>,
}

impl<'a> Yard<'a> {
    /// `None` when the planet cannot build ships.
    pub fn open(
        p: &'a Planet,
        emp: &Empire,
        orders: &EmpireOrders,
        didx: &DesignIndex,
    ) -> Option<Self> {
        let base = didx.get(p.starbase?)?;
        let dock = hull_spec(base.design.hull).dock_capacity;
        if dock == Some(0) {
            return None;
        }
        let tax = u32::from(orders.research_pct.unwrap_or(emp.research_pct).min(100));
        Some(Self {
            planet: p,
            left: Cost {
                resources: planet_gross_resources(p, emp) * (100 - tax) / 100,
                minerals: p.surface,
            },
            dock,
        })
    }

    pub fn affordable(&self, didx: &DesignIndex, id: DesignId, reserve: Minerals) -> u32 {
        let Some(c) = didx.get(id) else { return 0 };
        if self.dock.is_some_and(|d| c.stats.mass > d) {
            return 0;
        }
        let spare = self.left.minerals.saturating_sub(reserve);
        let need = c.stats.cost;
        [
            (self.left.resources, need.resources),
            (spare.ironium, need.minerals.ironium),
            (spare.boranium, need.minerals.boranium),
            (spare.germanium, need.minerals.germanium),
        ]
        .into_iter()
        .map(|(have, cost)| if cost == 0 { u32::MAX } else { have / cost })
        .min()
        .unwrap_or(0)
        .min(100)
    }

    /// Puts ships ahead of everything else in the queue and charges them to this year's budget.
    pub fn order(
        &mut self,
        didx: &DesignIndex,
        orders: &mut EmpireOrders,
        id: DesignId,
        count: u32,
    ) {
        let Some(c) = didx.get(id) else { return };
        if count == 0 {
            return;
        }
        self.charge(&c.stats.cost, count);
        let queue = orders
            .planet_queues
            .entry(self.planet.id)
            .or_insert_with(|| self.planet.queue.clone());
        queue.insert(0, BuildQueueItem::new(QueueItemKind::Ship(id), count));
    }

    fn charge(&mut self, cost: &Cost, count: u32) {
        self.left.resources = self
            .left
            .resources
            .saturating_sub(cost.resources.saturating_mul(count));
        self.left.minerals = self.left.minerals.saturating_sub(Minerals {
            ironium: cost.minerals.ironium.saturating_mul(count),
            boranium: cost.minerals.boranium.saturating_mul(count),
            germanium: cost.minerals.germanium.saturating_mul(count),
        });
    }

    /// Charges the ships and starbases already queued, which keep their claim on the budget.
    fn charge_queue(&mut self, orders: &EmpireOrders, didx: &DesignIndex) {
        let queue = orders
            .planet_queues
            .get(&self.planet.id)
            .unwrap_or(&self.planet.queue);
        for item in queue {
            if let QueueItemKind::Ship(id) | QueueItemKind::Starbase(id) = item.kind {
                if let Some(c) = didx.get(id) {
                    self.charge(&c.stats.cost, item.count);
                }
            }
        }
    }
}

/// Mature yards turn what is left of this year's budget into warships.
pub fn spend_surplus(view: &PlayerView, orders: &mut EmpireOrders) {
    let emp = &view.empire;
    let didx = DesignIndex::new(emp);
    let Some(warship) =
        crate::arsenal::battleship(emp).or_else(|| didx.best_warship_id_for_emp(emp))
    else {
        return;
    };
    let share = knob("WAR", 1.0);
    if share <= 0.0 || f64::from(view.year) < 2400.0 + knob("WARYEAR", 60.0) {
        return;
    }
    for p in &view.owned_planets {
        let operable = (p.population / 10_000).saturating_mul(emp.race.factory_operable);
        if f64::from(p.factories) < f64::from(operable) * knob("WARFAC", 0.8) {
            continue;
        }
        let Some(mut yard) = Yard::open(p, emp, orders, &didx) else {
            continue;
        };
        yard.charge_queue(orders, &didx);
        yard.left.resources = (f64::from(yard.left.resources) * share) as u32;
        let n = yard.affordable(&didx, warship, Minerals::zero());
        // Behind Expert's own ships, so a starbase or bomber it is saving for is not delayed.
        yard.append(orders, warship, n);
    }
}

impl Yard<'_> {
    fn append(&self, orders: &mut EmpireOrders, id: DesignId, count: u32) {
        if count == 0 {
            return;
        }
        let queue = orders
            .planet_queues
            .entry(self.planet.id)
            .or_insert_with(|| self.planet.queue.clone());
        let at = queue
            .iter()
            .position(|i| i.kind.is_auto())
            .unwrap_or(queue.len());
        queue.insert(at, BuildQueueItem::new(QueueItemKind::Ship(id), count));
    }
}
