//! Where to besiege: which enemy shipyards, and where each layer parks.

use bot_kit::sim_core::state::{FleetId, PlanetId, PlanetReportView, PlayerView};
use bot_kit::{is_enemy, Turn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f32::consts::TAU;

/// Distance from a parked layer to the yard it covers. Short enough for one layer to keep the field
/// going, long enough that fields around one yard do not merge.
pub const STAND_OFF: f32 = 21.0;
pub const FIELDS_PER_YARD: usize = 5;

const FIELDS_PER_COLONY: usize = 3;
const MAX_YARDS: usize = 6;
const MAX_COLONIES: usize = 40;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Memory {
    /// Parking spot of each layer: yard planet and position on the ring.
    pub posts: BTreeMap<FleetId, (PlanetId, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Site {
    pub yard: PlanetId,
    pub slot: usize,
    /// A shipyard, not just a colony.
    pub is_yard: bool,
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
pub fn plan_sites(turn: &Turn) -> Vec<Site> {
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
    // The guess stands until a scout proves it wrong, or for the first 60 years.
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
    yards.truncate(MAX_YARDS);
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
    worlds.truncate(MAX_COLONIES);
    let mut sites: Vec<Site> = Vec::new();
    let targets = yards
        .iter()
        .map(|r| (r, FIELDS_PER_YARD))
        .map(|(r, n)| (r, 0..n))
        .chain(worlds.iter().map(|r| (r, 0..1)))
        .chain(worlds.iter().map(|r| (r, 1..FIELDS_PER_COLONY)));
    for (r, slots) in targets {
        let toward_home = (home.y - r.y).atan2(home.x - r.x);
        for slot in slots {
            let angle = toward_home + TAU * slot as f32 / FIELDS_PER_YARD as f32;
            let (x, y) = (r.x + STAND_OFF * angle.cos(), r.y + STAND_OFF * angle.sin());
            if x > 1.0 && y > 1.0 && x < view.width - 1.0 && y < view.height - 1.0 {
                sites.push(Site {
                    yard: r.id,
                    slot,
                    is_yard: yards.iter().any(|y| y.id == r.id),
                    x,
                    y,
                });
            }
        }
    }
    sites
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::covers;
    use crate::layers::{lay_percent, FUSE_YEARS, YEARLY_LOSS};
    use bot_kit::sim_core::state::{MineType, Minefield};

    fn example() -> Turn {
        let raw = include_str!("../../../docs/examples/bot_turn_request.json");
        let mut req: serde_json::Value = serde_json::from_str(raw).unwrap();
        Turn {
            turn_index: 0,
            view: serde_json::from_str(&req["view"].take().to_string()).unwrap(),
        }
    }

    fn report_at(like: &PlanetReportView, id: PlanetId, x: f32, y: f32) -> PlanetReportView {
        PlanetReportView {
            id,
            x,
            y,
            intel: None,
            ..like.clone()
        }
    }

    #[test]
    fn besieges_the_far_corner_from_the_first_year() {
        let mut t = example();
        t.view.width = 800.0;
        t.view.height = 800.0;
        t.view.owned_planets.truncate(1);
        let home = &mut t.view.owned_planets[0];
        (home.id, home.x, home.y, home.is_homeworld) = (1, 50.0, 50.0, true);
        let like = t.view.planet_reports[0].clone();
        t.view.planet_reports = vec![
            report_at(&like, 1, 50.0, 50.0),
            report_at(&like, 2, 400.0, 400.0),
            report_at(&like, 3, 740.0, 740.0),
        ];
        let sites = plan_sites(&t);
        assert_eq!(sites.len(), FIELDS_PER_YARD);
        assert!(sites.iter().all(|s| s.yard == 3));
        // The first post is on our side of the yard.
        assert!(sites[0].x < 740.0 && sites[0].y < 740.0);
    }

    #[test]
    fn a_field_reaches_the_yard_only_when_the_fuse_runs_out() {
        for rate in [80, 160, 320] {
            let mut m = Minefield {
                id: 1,
                owner: 1,
                x: 0.0,
                y: 0.0,
                mine_type: MineType::Standard,
                mines: (STAND_OFF * STAND_OFF) as u64 + 1,
            };
            assert!(covers(&m, STAND_OFF, 0.0));
            m.mines -= m.mines / 4;
            let pct = u32::from(lay_percent(m.mines, true, rate));
            let grow = |m: &mut Minefield| m.mines += u64::from(rate * pct / 100) - YEARLY_LOSS;
            for _ in 1..FUSE_YEARS {
                assert!(!covers(&m, STAND_OFF, 0.0));
                grow(&mut m);
            }
            m.mines += u64::from(rate * pct / 100);
            assert!(covers(&m, STAND_OFF, 0.0));
        }
    }

    #[test]
    fn fills_an_empty_field_at_full_speed_then_leaves_it_alone() {
        assert_eq!(lay_percent(0, false, 160), 100);
        assert_eq!(lay_percent(300, false, 160), 100);
        assert_eq!(lay_percent(300, true, 160), lay_percent(440, true, 160));
        assert!(lay_percent(330, true, 160) < 40);
    }
}
