//! What a world would earn us over the next decades if we settled it now.

use bot_kit::sim_core::rules::{best_terraformed_env, planet_habitability};
use bot_kit::sim_core::state::{Empire, PlanetReportView, TechLevels};

const HORIZON: u32 = 30;

/// Tech we expect to hold `years` from now. Biotechnology is cheap for this race and drives
/// terraforming, so it is assumed to grow fastest.
fn future_tech(now: &TechLevels, years: u32) -> TechLevels {
    let mut t = *now;
    let slow = (years / 5) as u8;
    let fast = (years / 4) as u8;
    t.energy = t.energy.saturating_add(slow).min(26);
    t.weapons = t.weapons.saturating_add(slow).min(26);
    t.propulsion = t.propulsion.saturating_add(slow).min(26);
    t.biotechnology = t.biotechnology.saturating_add(fast).min(26);
    t
}

/// Habitability after our terraforming, `years` from now.
pub fn future_hab(emp: &Empire, pr: &PlanetReportView, years: u32) -> Option<i32> {
    let intel = pr.intel.as_ref()?;
    let env = intel.env?;
    let orig = intel.original_env.unwrap_or(env);
    let env = best_terraformed_env(env, orig, &future_tech(&emp.tech, years), &emp.race);
    Some(planet_habitability(env, &emp.race))
}

/// Resources earned within the horizon by `settlers` landing after `travel` years.
pub fn projected_income(habs: [i32; 4], settlers: u32, travel: u32, growth_rate: f32) -> f32 {
    let mut pop = settlers as f32;
    let mut earned = 0.0;
    for year in travel..HORIZON {
        let hab = habs[(year as usize / 10).min(3)];
        pop = grown(pop, hab, growth_rate);
        // One resource per 1000 colonists, and about as much again from their factories.
        earned += pop / 1_000.0 * 2.0;
    }
    earned
}

fn grown(pop: f32, hab: i32, growth_rate: f32) -> f32 {
    if hab <= 0 {
        return pop * (1.0 + hab as f32 / 1_000.0);
    }
    let hab = hab as f32 / 100.0;
    let full = pop / (hab * 1_100_000.0);
    let crowding = if full <= 0.25 {
        1.0
    } else {
        16.0 / 9.0 * (1.0 - full).max(0.0).powi(2)
    };
    pop * (1.0 + growth_rate * hab * crowding)
}

/// Projected habitability now and 10, 20 and 30 years ahead.
pub fn hab_path(emp: &Empire, pr: &PlanetReportView) -> Option<[i32; 4]> {
    Some([
        future_hab(emp, pr, 0)?,
        future_hab(emp, pr, 10)?,
        future_hab(emp, pr, 20)?,
        future_hab(emp, pr, 30)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terraforming_can_make_a_poor_world_the_better_choice() {
        let improving = projected_income([20, 60, 90, 100], 10_000, 5, 0.2);
        let fair_forever = projected_income([40; 4], 10_000, 5, 0.2);
        assert!(improving > fair_forever);
    }

    #[test]
    fn a_long_flight_costs_income() {
        let near = projected_income([60; 4], 10_000, 4, 0.2);
        let far = projected_income([60; 4], 10_000, 15, 0.2);
        assert!(near > far * 2.0);
        assert_eq!(projected_income([60; 4], 10_000, 40, 0.2), 0.0);
    }

    #[test]
    fn a_full_world_stops_growing() {
        assert_eq!(grown(1_100_000.0, 100, 0.2), 1_100_000.0);
        assert!((grown(100_000.0, 100, 0.2) - 120_000.0).abs() < 1.0);
    }
}
