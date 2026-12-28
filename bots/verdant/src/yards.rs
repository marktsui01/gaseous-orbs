//! What each shipyard can still afford this year.

use bot_kit::sim_ai::ai_common::DesignIndex;
use bot_kit::sim_core::rules::{hull_spec, planet_gross_resources};
use bot_kit::sim_core::state::{
    BuildQueueItem, Cost, DesignId, Empire, EmpireOrders, Minerals, Planet, QueueItemKind,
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
        .map(|(have, cost)| have.checked_div(cost).unwrap_or(u32::MAX))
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
}
