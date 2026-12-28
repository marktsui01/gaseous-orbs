//! Where to besiege: which enemy shipyards, and where each layer parks.

use bot_kit::sim_core::state::{FleetId, PlanetId, PlanetReportView, PlayerView};
use bot_kit::{is_enemy, knob, Turn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f32::consts::TAU;

/// Distance from a parked layer to the yard it covers. Short enough for one layer to keep the field
/// going, long enough that fields around one yard do not merge.
pub const STAND_OFF: f32 = 21.0;
pub const FIELDS_PER_YARD: usize = 5;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Memory {
    /// Parking spot of each layer: yard planet and position on the ring.
    pub posts: BTreeMap<FleetId, (PlanetId, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Site {
    pub yard: PlanetId,
    pub slot: usize,
    pub x: f32,
    pub y: f32,
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Homes start as far apart as the map allows: the world furthest from the centre, and the world
/// furthest from that one. So a player who holds one of them knows where the other is.
fn likely_enemy_home(view: &PlayerView) -> Option<&PlanetReportView> {
    let furthest_from = |p: (f32, f32)| {
        view.planet_reports
            .iter()
            .max_by(|a, b| dist((a.x, a.y), p).total_cmp(&dist((b.x, b.y), p)))
    };
    let first = furthest_from((view.width / 2.0, view.height / 2.0))?;
    let second = furthest_from((first.x, first.y))?;
    let mine = |r: &PlanetReportView| {
        view.owned_planets
            .iter()
            .any(|p| p.id == r.id && p.is_homeworld)
    };
    if mine(first) {
        Some(second)
    } else if mine(second) {
        Some(first)
    } else {
        None
    }
}

fn is_enemy_yard(view: &PlayerView, r: &PlanetReportView) -> bool {
    r.intel
        .as_ref()
        .is_some_and(|i| i.has_starbase && i.owner.is_some_and(|o| is_enemy(view, o)))
}

/// Parking spots in the order they should be filled.
pub fn plan_sites(turn: &Turn, _memory: &mut Memory) -> Vec<Site> {
    let view = &turn.view;
    let Some(home) = view.owned_planets.iter().max_by_key(|p| p.population) else {
        return Vec::new();
    };
    let guess = likely_enemy_home(view)
        .filter(|r| {
            r.intel
                .as_ref()
                .is_none_or(|i| i.owner.is_none_or(|o| is_enemy(view, o)))
        })
        .map(|r| r.id);
    let mut yards: Vec<&PlanetReportView> = view
        .planet_reports
        .iter()
        .filter(|r| {
            is_enemy_yard(view, r)
                || (Some(r.id) == guess
                    && r.intel
                        .as_ref()
                        .is_none_or(|i| i.owner.is_none() && turn.turn_index < 60))
        })
        .collect();
    yards.sort_by_key(|r| {
        (
            Some(r.id) != guess,
            dist((r.x, r.y), (home.x, home.y)) as i32,
        )
    });
    yards.truncate(knob("YARDS", 6.0) as usize);
    let mut worlds: Vec<&PlanetReportView> = view
        .planet_reports
        .iter()
        .filter(|r| !yards.iter().any(|y| y.id == r.id))
        .filter(|r| {
            r.intel
                .as_ref()
                .is_some_and(|i| i.owner.is_some_and(|o| is_enemy(view, o)))
        })
        .collect();
    // Then the colonies closest to the main yard, where most of the traffic goes.
    let hub = yards.first().map_or((home.x, home.y), |r| (r.x, r.y));
    worlds.sort_by_key(|r| dist((r.x, r.y), hub) as i32);
    worlds.truncate(knob("WORLDS", 40.0) as usize);
    let mut sites: Vec<Site> = Vec::new();
    let targets = yards
        .iter()
        .map(|r| (r, FIELDS_PER_YARD))
        .chain(worlds.iter().map(|r| (r, 1)));
    for (r, fields) in targets {
        let toward_home = (home.y - r.y).atan2(home.x - r.x);
        for slot in 0..fields {
            let angle = toward_home + TAU * slot as f32 / FIELDS_PER_YARD as f32;
            let (x, y) = (r.x + STAND_OFF * angle.cos(), r.y + STAND_OFF * angle.sin());
            if x > 1.0 && y > 1.0 && x < view.width - 1.0 && y < view.height - 1.0 {
                sites.push(Site {
                    yard: r.id,
                    slot,
                    x,
                    y,
                });
            }
        }
    }
    sites
}
