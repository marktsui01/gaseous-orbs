//! Render structured `TurnEvent` records into human-readable turn logs and UI metadata.

use crate::rules::same_team;
use crate::state::{
    BattleSummaryKind, BombardFailureReason, CargoOrderFailure, CargoOrderKind,
    ColonizeFailureReason, DesignId, EmpireId, FleetId, MineLayFailureReason, PlanetId,
    RemoteMineFailureReason, RenderedTurnLogEntry, StargateFailureReason, TurnEvent,
    TurnEventCategory, TurnEventTarget, UniverseState,
};
use std::collections::BTreeMap;

fn fleet_name(universe: &UniverseState, fid: FleetId) -> String {
    universe
        .fleets
        .get(&fid)
        .map(|f| f.name.clone())
        .or_else(|| universe.retired_fleets.get(&fid).cloned())
        .unwrap_or_else(|| format!("Fleet #{}", fid))
}

fn planet_name(universe: &UniverseState, pid: PlanetId) -> String {
    universe
        .planets
        .iter()
        .find(|p| p.id == pid)
        .map(|p| p.name.clone())
        .unwrap_or_else(|| format!("Planet #{}", pid))
}

fn design_name(universe: &UniverseState, viewer_empire_id: EmpireId, did: DesignId) -> String {
    universe
        .empires
        .get(&viewer_empire_id)
        .and_then(|emp| emp.designs.iter().find(|d| d.id == did))
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "Starbase".to_string())
}

fn fmt_ships(n: u32) -> String {
    if n == 1 {
        "1 ship".to_string()
    } else {
        format!("{} ships", n)
    }
}

fn live_owned_fleet_target(
    universe: &UniverseState,
    viewer_empire_id: EmpireId,
    fid: FleetId,
) -> Option<TurnEventTarget> {
    universe
        .fleets
        .get(&fid)
        .is_some_and(|f| f.owner == viewer_empire_id)
        .then_some(TurnEventTarget::Fleet(fid))
}

pub fn event_category(event: &TurnEvent) -> TurnEventCategory {
    match event {
        TurnEvent::BattleSummary { .. } => TurnEventCategory::Battle,
        TurnEvent::GroundInvasionCaptured { .. } => TurnEventCategory::Success,
        TurnEvent::MinefieldHitOwnFleet { .. }
        | TurnEvent::MinefieldStruckEnemy { .. }
        | TurnEvent::PacketStruckOwnPlanet { .. }
        | TurnEvent::InterceptLostTarget { .. }
        | TurnEvent::StargateFailed { .. }
        | TurnEvent::CheapEngineStalled { .. }
        | TurnEvent::OutOfFuel { .. }
        | TurnEvent::RadiationKilledColonists { .. }
        | TurnEvent::OrbitalColonyCollapsed { .. }
        | TurnEvent::ArSurfaceTroopsPerished { .. }
        | TurnEvent::TeammateColonistDropBlocked { .. }
        | TurnEvent::InvasionBlocked { .. }
        | TurnEvent::ForeignCargoLoadBlocked { .. }
        | TurnEvent::UninhabitedColonistLoadBlocked { .. }
        | TurnEvent::CargoOrderFailed { .. }
        | TurnEvent::RemoteMineFailed { .. }
        | TurnEvent::ColonizeFailed { .. }
        | TurnEvent::BombardFailed { .. }
        | TurnEvent::PlanetBombarded { .. }
        | TurnEvent::StealCargoMissingScanner { .. }
        | TurnEvent::StealthRaidersStoleCargo { .. }
        | TurnEvent::PlanetFellToInvasion { .. }
        | TurnEvent::GroundInvasionRepelled { .. }
        | TurnEvent::ColonyPerishedHostileEnv { .. }
        | TurnEvent::MineLayFailed { .. }
        | TurnEvent::MinefieldDetonationHitOwnFleet { .. }
        | TurnEvent::MinefieldSweptByEnemy { .. } => TurnEventCategory::Warning,
        TurnEvent::PlanetSurveyed { .. }
        | TurnEvent::PacketCaught { .. }
        | TurnEvent::PacketStruckEnemyPlanet { .. }
        | TurnEvent::PatrolScrambled { .. }
        | TurnEvent::StargateJumped { .. }
        | TurnEvent::FleetScrappedAtPlanet { .. }
        | TurnEvent::FleetScrappedInSpace { .. }
        | TurnEvent::RemoteMineArrived { .. }
        | TurnEvent::RemoteMined { .. }
        | TurnEvent::Colonized { .. }
        | TurnEvent::BombardedEnemy { .. }
        | TurnEvent::StoleCargo { .. }
        | TurnEvent::PlanetRepelledInvasion { .. }
        | TurnEvent::ScannerCompleted { .. }
        | TurnEvent::StarbaseCompleted { .. }
        | TurnEvent::ResearchComplete { .. }
        | TurnEvent::MinefieldDetonated { .. }
        | TurnEvent::MinefieldSweptByUs { .. }
        | TurnEvent::SalvageLoaded { .. }
        | TurnEvent::WormholeJump { .. }
        | TurnEvent::MysteryTraderArrived { .. }
        | TurnEvent::MysteryTraderDeparted { .. } => TurnEventCategory::Info,
        TurnEvent::WormholeCollapsed { .. } | TurnEvent::WasmBotNotice { .. } => {
            TurnEventCategory::Warning
        }
        TurnEvent::MysteryTraderTrade { .. } => TurnEventCategory::Success,
    }
}

pub fn event_target(
    universe: &UniverseState,
    viewer_empire_id: EmpireId,
    event: &TurnEvent,
) -> Option<TurnEventTarget> {
    match event {
        TurnEvent::ResearchComplete { .. } | TurnEvent::MysteryTraderTrade { .. } => {
            Some(TurnEventTarget::Tech)
        }
        TurnEvent::MinefieldHitOwnFleet { fleet_id, x, y, .. }
        | TurnEvent::FleetScrappedInSpace { fleet_id, x, y, .. }
        | TurnEvent::SalvageLoaded { fleet_id, x, y, .. } => {
            live_owned_fleet_target(universe, viewer_empire_id, *fleet_id)
                .or(Some(TurnEventTarget::Coords { x: *x, y: *y }))
        }
        TurnEvent::WormholeJump {
            fleet_id,
            to_x,
            to_y,
            ..
        } => live_owned_fleet_target(universe, viewer_empire_id, *fleet_id)
            .or(Some(TurnEventTarget::Coords { x: *to_x, y: *to_y })),
        TurnEvent::MinefieldStruckEnemy { x, y, .. }
        | TurnEvent::MinefieldDetonated { x, y, .. }
        | TurnEvent::MinefieldSweptByUs { x, y, .. }
        | TurnEvent::MinefieldSweptByEnemy { x, y, .. }
        | TurnEvent::WormholeCollapsed { x, y }
        | TurnEvent::MysteryTraderArrived { x, y, .. } => {
            Some(TurnEventTarget::Coords { x: *x, y: *y })
        }
        TurnEvent::MysteryTraderDeparted { .. } | TurnEvent::WasmBotNotice { .. } => None,
        TurnEvent::BattleSummary {
            planet_id, x, y, ..
        } => planet_id
            .map(TurnEventTarget::Planet)
            .or(Some(TurnEventTarget::Coords { x: *x, y: *y })),
        TurnEvent::PatrolScrambled { fleet_id, .. }
        | TurnEvent::InterceptLostTarget { fleet_id, .. }
        | TurnEvent::CheapEngineStalled { fleet_id }
        | TurnEvent::OutOfFuel { fleet_id, .. }
        | TurnEvent::RadiationKilledColonists { fleet_id, .. }
        | TurnEvent::StealCargoMissingScanner { fleet_id }
        | TurnEvent::MineLayFailed { fleet_id, .. }
        | TurnEvent::MinefieldDetonationHitOwnFleet { fleet_id, .. } => {
            live_owned_fleet_target(universe, viewer_empire_id, *fleet_id)
        }
        TurnEvent::StargateJumped {
            fleet_id,
            dest_planet_id,
            ..
        } => live_owned_fleet_target(universe, viewer_empire_id, *fleet_id)
            .or(Some(TurnEventTarget::Planet(*dest_planet_id))),
        TurnEvent::StargateFailed {
            fleet_id,
            origin_planet_id,
            reason,
        } => {
            live_owned_fleet_target(universe, viewer_empire_id, *fleet_id).or_else(|| match *reason
            {
                StargateFailureReason::RangeExceeded { dest_planet_id, .. }
                | StargateFailureReason::CrushedByOverload { dest_planet_id } => {
                    Some(TurnEventTarget::Planet(dest_planet_id))
                }
                _ => origin_planet_id.map(TurnEventTarget::Planet),
            })
        }
        TurnEvent::FleetScrappedAtPlanet {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::TeammateColonistDropBlocked {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::InvasionBlocked {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::ForeignCargoLoadBlocked {
            fleet_id,
            planet_id,
        }
        | TurnEvent::UninhabitedColonistLoadBlocked {
            fleet_id,
            planet_id,
        }
        | TurnEvent::RemoteMineArrived {
            fleet_id,
            planet_id,
        }
        | TurnEvent::StoleCargo {
            fleet_id,
            planet_id,
            ..
        } => live_owned_fleet_target(universe, viewer_empire_id, *fleet_id)
            .or(Some(TurnEventTarget::Planet(*planet_id))),
        TurnEvent::ArSurfaceTroopsPerished {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::RemoteMined {
            fleet_id,
            planet_id,
            ..
        } => fleet_id
            .and_then(|fid| live_owned_fleet_target(universe, viewer_empire_id, fid))
            .or(Some(TurnEventTarget::Planet(*planet_id))),
        TurnEvent::CargoOrderFailed {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::RemoteMineFailed {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::ColonizeFailed {
            fleet_id,
            planet_id,
            ..
        }
        | TurnEvent::BombardFailed {
            fleet_id,
            planet_id,
            ..
        } => live_owned_fleet_target(universe, viewer_empire_id, *fleet_id)
            .or_else(|| planet_id.map(TurnEventTarget::Planet)),
        TurnEvent::PlanetSurveyed { planet_id, .. }
        | TurnEvent::PacketCaught { planet_id, .. }
        | TurnEvent::PacketStruckOwnPlanet { planet_id, .. }
        | TurnEvent::PacketStruckEnemyPlanet { planet_id, .. }
        | TurnEvent::OrbitalColonyCollapsed { planet_id }
        | TurnEvent::Colonized { planet_id, .. }
        | TurnEvent::BombardedEnemy { planet_id, .. }
        | TurnEvent::PlanetBombarded { planet_id, .. }
        | TurnEvent::StealthRaidersStoleCargo { planet_id }
        | TurnEvent::GroundInvasionCaptured { planet_id, .. }
        | TurnEvent::PlanetFellToInvasion { planet_id, .. }
        | TurnEvent::GroundInvasionRepelled { planet_id, .. }
        | TurnEvent::PlanetRepelledInvasion { planet_id, .. }
        | TurnEvent::ColonyPerishedHostileEnv { planet_id, .. }
        | TurnEvent::ScannerCompleted { planet_id }
        | TurnEvent::StarbaseCompleted { planet_id, .. } => {
            Some(TurnEventTarget::Planet(*planet_id))
        }
    }
}

pub fn event_has_finite_coords(event: &TurnEvent) -> bool {
    match event {
        TurnEvent::MinefieldHitOwnFleet { x, y, .. }
        | TurnEvent::MinefieldStruckEnemy { x, y, .. }
        | TurnEvent::BattleSummary { x, y, .. }
        | TurnEvent::FleetScrappedInSpace { x, y, .. }
        | TurnEvent::MinefieldDetonated { x, y, .. }
        | TurnEvent::MinefieldSweptByUs { x, y, .. }
        | TurnEvent::MinefieldSweptByEnemy { x, y, .. }
        | TurnEvent::SalvageLoaded { x, y, .. }
        | TurnEvent::WormholeCollapsed { x, y } => x.is_finite() && y.is_finite(),
        TurnEvent::WormholeJump {
            from_x,
            from_y,
            to_x,
            to_y,
            ..
        } => from_x.is_finite() && from_y.is_finite() && to_x.is_finite() && to_y.is_finite(),
        TurnEvent::MysteryTraderArrived {
            x,
            y,
            dest_x,
            dest_y,
            ..
        } => x.is_finite() && y.is_finite() && dest_x.is_finite() && dest_y.is_finite(),
        _ => true,
    }
}

pub fn format_turn_event(
    universe: &UniverseState,
    viewer_empire_id: EmpireId,
    event: &TurnEvent,
) -> String {
    match *event {
        TurnEvent::PlanetSurveyed {
            planet_id,
            hab,
            hab_after_terra,
            concentrations,
            owner,
        } => {
            let pname = planet_name(universe, planet_id);
            let owner_suffix = match owner {
                Some(o) => format!(" [Empire #{}]", o),
                None => String::new(),
            };
            let terra_suffix = if hab_after_terra > hab {
                format!(" -> {}% terra", hab_after_terra)
            } else {
                String::new()
            };
            format!(
                "Surveyed {} — {}%{} hab (I:{}% B:{}% G:{}%){}",
                pname,
                hab,
                terra_suffix,
                concentrations.ironium,
                concentrations.boranium,
                concentrations.germanium,
                owner_suffix
            )
        }
        TurnEvent::MinefieldHitOwnFleet {
            fleet_id,
            mine_type,
            x,
            y,
            ships_lost,
        } => format!(
            "{} hit a {:?} minefield at ({:.0}, {:.0}) ({} ship(s) lost)!",
            fleet_name(universe, fleet_id),
            mine_type,
            x,
            y,
            ships_lost
        ),
        TurnEvent::MinefieldStruckEnemy {
            mine_type,
            x,
            y,
            ships_lost,
        } => format!(
            "Our {:?} minefield at ({:.0}, {:.0}) struck an enemy fleet ({} ship(s) lost)!",
            mine_type, x, y, ships_lost
        ),
        TurnEvent::PacketCaught {
            planet_id,
            minerals,
        } => format!(
            "Mass Driver at {} safely caught mineral packet ({}I/{}B/{}G).",
            planet_name(universe, planet_id),
            minerals.ironium,
            minerals.boranium,
            minerals.germanium
        ),
        TurnEvent::PacketStruckOwnPlanet {
            planet_id,
            warp,
            pop_lost,
            defenses_lost,
            salvaged,
        } => format!(
            "Uncaught Warp {} packet struck {} (-{} pop, -{} defenses; {}I/{}B/{}G salvaged)!",
            warp,
            planet_name(universe, planet_id),
            pop_lost,
            defenses_lost,
            salvaged.ironium,
            salvaged.boranium,
            salvaged.germanium
        ),
        TurnEvent::PacketStruckEnemyPlanet {
            planet_id,
            pop_lost,
            defenses_lost,
            wiped,
        } => format!(
            "Mineral packet struck {} (-{} pop, -{} def{}).",
            planet_name(universe, planet_id),
            pop_lost,
            defenses_lost,
            if wiped { ", COLONY WIPED" } else { "" }
        ),
        TurnEvent::PatrolScrambled {
            fleet_id,
            target_fleet_id,
            dist,
        } => format!(
            "{} on patrol scrambled to intercept {} ({} ly away).",
            fleet_name(universe, fleet_id),
            fleet_name(universe, target_fleet_id),
            dist
        ),
        TurnEvent::InterceptLostTarget {
            fleet_id,
            target_fleet_id,
        } => format!(
            "{} lost track of target Fleet #{} (destroyed or out of scanner range).",
            fleet_name(universe, fleet_id),
            target_fleet_id
        ),
        TurnEvent::StargateJumped {
            fleet_id,
            dest_planet_id,
            dist,
            ship_losses,
        } => format!(
            "{} gated {} ly to {}{}.",
            fleet_name(universe, fleet_id),
            dist,
            planet_name(universe, dest_planet_id),
            if ship_losses > 0 {
                format!(" ({} overload ship loss)", ship_losses)
            } else {
                String::new()
            }
        ),
        TurnEvent::StargateFailed {
            fleet_id,
            origin_planet_id,
            reason,
        } => {
            let fname = fleet_name(universe, fleet_id);
            match reason {
                StargateFailureReason::HeBarred => format!(
                    "{} cannot use Stargates: Hyper-Expansionist race is barred from gating.",
                    fname
                ),
                StargateFailureReason::TeammateColonistsBarred => format!(
                    "{} cannot gate from teammate starbase at {} while carrying colonists (non-IT fleets cannot gate colonists).",
                    fname,
                    origin_planet_id
                        .map(|pid| planet_name(universe, pid))
                        .unwrap_or_else(|| "origin".to_string())
                ),
                StargateFailureReason::MissingGate => format!(
                    "{} Stargate jump aborted: missing friendly Stargate at origin or destination.",
                    fname
                ),
                StargateFailureReason::RangeExceeded {
                    dest_planet_id,
                    dist,
                    safe_range,
                } => format!(
                    "{} attempted an impossible Stargate jump to {} ({} ly > 5x range {}) and vanished!",
                    fname,
                    planet_name(universe, dest_planet_id),
                    dist,
                    safe_range
                ),
                StargateFailureReason::CrushedByOverload { dest_planet_id } => format!(
                    "{} was crushed by Stargate overload jumping to {}!",
                    fname,
                    planet_name(universe, dest_planet_id)
                ),
            }
        }
        TurnEvent::CheapEngineStalled { fleet_id } => format!(
            "{}'s cheap engines stalled above Warp 6 this turn.",
            fleet_name(universe, fleet_id)
        ),
        TurnEvent::OutOfFuel {
            fleet_id,
            free_warp,
        } => format!(
            "{} ran out of fuel en route and slowed to Warp {}.",
            fleet_name(universe, fleet_id),
            free_warp
        ),
        TurnEvent::RadiationKilledColonists { fleet_id, deaths } => format!(
            "Radiation from Hydro-Ram Scoop killed {} colonists aboard {}!",
            deaths,
            fleet_name(universe, fleet_id)
        ),
        TurnEvent::OrbitalColonyCollapsed { planet_id } => format!(
            "Orbital colony at {} collapsed when its Starbase was destroyed!",
            planet_name(universe, planet_id)
        ),
        TurnEvent::BattleSummary {
            planet_id,
            x,
            y,
            summary,
            ..
        } => {
            let loc = planet_id
                .map(|pid| planet_name(universe, pid))
                .unwrap_or_else(|| "Deep Space".to_string());
            let detail = match summary {
                BattleSummaryKind::BothDisengaged => {
                    "Both sides disengaged (0 shots)".to_string()
                }
                BattleSummaryKind::SelfDisengaged => "Disengaged (0 shots)".to_string(),
                BattleSummaryKind::EnemyDisengaged => "Enemy disengaged (0 shots)".to_string(),
                BattleSummaryKind::NoShots => "No shots fired".to_string(),
                BattleSummaryKind::Resolved {
                    winner_empire,
                    my_ships_lost,
                    my_kt_lost,
                    enemy_ships_lost,
                    enemy_kt_lost,
                } => {
                    let outcome = match winner_empire {
                        Some(w) if w == viewer_empire_id => "Won".to_string(),
                        Some(w) if same_team(universe, viewer_empire_id, w) => {
                            format!("Won (Ally Empire #{})", w)
                        }
                        Some(w) => format!("Empire #{} won", w),
                        None => "Draw".to_string(),
                    };
                    format!(
                        "{} — Lost {} ({} kT), Enemy lost {} ({} kT)",
                        outcome,
                        fmt_ships(my_ships_lost),
                        my_kt_lost,
                        fmt_ships(enemy_ships_lost),
                        enemy_kt_lost
                    )
                }
            };
            format!("Battle at {} ({:.0}, {:.0}): {}.", loc, x, y, detail)
        }
        TurnEvent::FleetScrappedAtPlanet {
            fleet_id,
            planet_id,
            recycled,
            bonus_resources,
        } => format!(
            "Scrapped {} at {} (+I:{} B:{} G:{} kT{}).",
            fleet_name(universe, fleet_id),
            planet_name(universe, planet_id),
            recycled.ironium,
            recycled.boranium,
            recycled.germanium,
            if bonus_resources > 0 {
                format!(", +{} res", bonus_resources)
            } else {
                String::new()
            }
        ),
        TurnEvent::FleetScrappedInSpace {
            fleet_id,
            x,
            y,
            salvaged,
        } => {
            if salvaged.total() > 0 {
                format!(
                    "Scrapped {} in deep space ({:.0}, {:.0}) (+I:{} B:{} G:{} kT salvage).",
                    fleet_name(universe, fleet_id),
                    x,
                    y,
                    salvaged.ironium,
                    salvaged.boranium,
                    salvaged.germanium
                )
            } else {
                format!(
                    "Scrapped {} in deep space ({:.0}, {:.0}).",
                    fleet_name(universe, fleet_id),
                    x,
                    y
                )
            }
        }
        TurnEvent::ArSurfaceTroopsPerished {
            fleet_id,
            planet_id,
            troops,
        } => {
            let pname = planet_name(universe, planet_id);
            match fleet_id {
                Some(fid) => format!(
                    "Alternate Reality colonists cannot survive on planetary surfaces — {} troops from {} perished at {}.",
                    troops,
                    fleet_name(universe, fid),
                    pname
                ),
                None => format!(
                    "Alternate Reality colonists cannot survive on planetary surfaces — {} dropped troops perished at {}!",
                    troops, pname
                ),
            }
        }
        TurnEvent::TeammateColonistDropBlocked {
            fleet_id,
            planet_id,
            kept_colonists,
        } => match kept_colonists {
            Some(c) => format!(
                "{} cannot drop colonists onto teammate planet {} (kept {} colonists aboard).",
                fleet_name(universe, fleet_id),
                planet_name(universe, planet_id),
                c
            ),
            None => format!(
                "{} cannot drop colonists onto teammate planet {}.",
                fleet_name(universe, fleet_id),
                planet_name(universe, planet_id)
            ),
        },
        TurnEvent::InvasionBlocked {
            fleet_id,
            planet_id,
            by_starbase,
        } => format!(
            "{} cannot invade {}: {}.",
            fleet_name(universe, fleet_id),
            planet_name(universe, planet_id),
            if by_starbase {
                "enemy starbase blocks ground invasion"
            } else {
                "armed enemy warships guard orbit"
            }
        ),
        TurnEvent::ForeignCargoLoadBlocked {
            fleet_id,
            planet_id,
        } => format!(
            "{} cannot load cargo at {}: planet is not owned by your empire.",
            fleet_name(universe, fleet_id),
            planet_name(universe, planet_id)
        ),
        TurnEvent::UninhabitedColonistLoadBlocked {
            fleet_id,
            planet_id,
        } => format!(
            "{} cannot load colonists at {}: planet is uninhabited.",
            fleet_name(universe, fleet_id),
            planet_name(universe, planet_id)
        ),
        TurnEvent::CargoOrderFailed {
            fleet_id,
            planet_id,
            failure,
        } => {
            let fname = fleet_name(universe, fleet_id);
            match failure {
                CargoOrderFailure::NotInOrbit { kind } => {
                    let label = match kind {
                        CargoOrderKind::Load => "cargo order",
                        CargoOrderKind::Unload => "unload order",
                        CargoOrderKind::Transfer => "cargo transfer",
                        CargoOrderKind::Transport => "transport order",
                    };
                    format!("{} cannot complete {}: not in orbit of any planet.", fname, label)
                }
                _ => {
                    let pname = planet_id
                        .map(|pid| planet_name(universe, pid))
                        .unwrap_or_else(|| "deep space".to_string());
                    let detail = match failure {
                        CargoOrderFailure::ForeignLoadBlocked => {
                            "Cannot load cargo from another empire's planet"
                        }
                        CargoOrderFailure::TeammateColonistDropBlocked => {
                            "Cannot drop colonists onto a teammate's planet"
                        }
                        CargoOrderFailure::ArSurfaceColonists => {
                            "Alternate Reality colonists cannot survive on planetary surfaces"
                        }
                        CargoOrderFailure::OrbitalColonyInvasionBlocked => {
                            "Cannot ground-invade an orbital colony"
                        }
                        CargoOrderFailure::StarbaseBlocksInvasion => {
                            "Cannot invade planet protected by an Orbital Starbase"
                        }
                        CargoOrderFailure::ArmedOrbitersBlockInvasion => {
                            "Cannot invade while armed enemy warships guard the orbit"
                        }
                        CargoOrderFailure::Other | CargoOrderFailure::NotInOrbit { .. } => {
                            "Order could not be completed"
                        }
                    };
                    format!("{} cargo order failed at {}: {}", fname, pname, detail)
                }
            }
        }
        TurnEvent::RemoteMineFailed {
            fleet_id,
            planet_id,
            reason,
        } => {
            let fname = fleet_name(universe, fleet_id);
            match reason {
                RemoteMineFailureReason::NotInOrbit => {
                    format!("{} cannot remote-mine: not in orbit of any planet.", fname)
                }
                RemoteMineFailureReason::Colonized => format!(
                    "{} cannot remote-mine colonized {}.",
                    fname,
                    planet_id
                        .map(|pid| planet_name(universe, pid))
                        .unwrap_or_else(|| "planet".to_string())
                ),
                RemoteMineFailureReason::NoRoboMiners => format!(
                    "{} cannot remote-mine {}: no Robo-Miner modules fitted.",
                    fname,
                    planet_id
                        .map(|pid| planet_name(universe, pid))
                        .unwrap_or_else(|| "planet".to_string())
                ),
            }
        }
        TurnEvent::RemoteMineArrived {
            fleet_id,
            planet_id,
        } => format!(
            "{} arrived at {} and will begin remote mining next year.",
            fleet_name(universe, fleet_id),
            planet_name(universe, planet_id)
        ),
        TurnEvent::RemoteMined {
            fleet_id,
            fleet_count,
            planet_id,
            extracted,
        } => {
            let pname = planet_name(universe, planet_id);
            match fleet_id {
                Some(fid) if fleet_count <= 1 => format!(
                    "{} remote-mined {} (+I:{} B:{} G:{} kT to surface).",
                    fleet_name(universe, fid),
                    pname,
                    extracted.ironium,
                    extracted.boranium,
                    extracted.germanium
                ),
                _ => format!(
                    "{} fleets remote-mined {} (+I:{} B:{} G:{} kT to surface).",
                    fleet_count, pname, extracted.ironium, extracted.boranium, extracted.germanium
                ),
            }
        }
        TurnEvent::ColonizeFailed {
            fleet_id,
            planet_id,
            reason,
        } => {
            let fname = fleet_name(universe, fleet_id);
            let pname = planet_id
                .map(|pid| planet_name(universe, pid))
                .unwrap_or_else(|| "planet".to_string());
            match reason {
                ColonizeFailureReason::NotInOrbit => {
                    format!("{} cannot colonize: not in orbit of any planet.", fname)
                }
                ColonizeFailureReason::OccupiedByEmpire(eid) => format!(
                    "{} cannot colonize {}: already occupied by Empire #{}.",
                    fname, pname, eid
                ),
                ColonizeFailureReason::AlreadyOwned => format!(
                    "{} cannot colonize {}: already colonized by your empire.",
                    fname, pname
                ),
                ColonizeFailureReason::InsufficientColonists => format!(
                    "{} cannot colonize {}: requires at least 100 colonists aboard.",
                    fname, pname
                ),
                ColonizeFailureReason::ArRequiresOrbitalModule => format!(
                    "{} cannot colonize {}: AR requires an Orbital Construction Module.",
                    fname, pname
                ),
                ColonizeFailureReason::NoColonyShip => {
                    format!("{} cannot colonize {}: no colony ship in fleet.", fname, pname)
                }
            }
        }
        TurnEvent::Colonized {
            planet_id,
            is_orbital,
            colonists,
            recycled,
        } => format!(
            "Colonized{} {} with {} colonists (+I:{} B:{} G:{} kT hull salvage).",
            if is_orbital { " orbital station at" } else { "" },
            planet_name(universe, planet_id),
            colonists,
            recycled.ironium,
            recycled.boranium,
            recycled.germanium
        ),
        TurnEvent::BombardFailed {
            fleet_id,
            planet_id,
            reason,
        } => {
            let fname = fleet_name(universe, fleet_id);
            let pname = planet_id
                .map(|pid| planet_name(universe, pid))
                .unwrap_or_else(|| "planet".to_string());
            match reason {
                BombardFailureReason::NotInOrbit => {
                    format!("{} cannot bombard: not in orbit of any planet.", fname)
                }
                BombardFailureReason::OwnPlanet => {
                    format!("{} cannot bombard {}: planet belongs to your empire.", fname, pname)
                }
                BombardFailureReason::TeammatePlanet => {
                    format!("{} cannot bombard {}: planet belongs to a teammate.", fname, pname)
                }
                BombardFailureReason::StarbaseBlocks => format!(
                    "{} cannot bombard {}: enemy starbase blocks bombardment.",
                    fname, pname
                ),
                BombardFailureReason::OrbitalColonyImmune => format!(
                    "{} cannot bombard {}: orbital colony is immune to surface bombs.",
                    fname, pname
                ),
                BombardFailureReason::NoBombs => {
                    format!("{} cannot bombard {}: no bombs aboard.", fname, pname)
                }
                BombardFailureReason::Uninhabited => {
                    format!("{} cannot bombard {}: planet is uninhabited.", fname, pname)
                }
            }
        }
        TurnEvent::BombardedEnemy {
            planet_id,
            pop_lost,
            mines_lost,
            factories_lost,
            defenses_lost,
            defense_cov_pct,
        } => format!(
            "Bombarded {} (-{} pop, -{}M/-{}F/-{}D; def cov {}%).",
            planet_name(universe, planet_id),
            pop_lost,
            mines_lost,
            factories_lost,
            defenses_lost,
            defense_cov_pct
        ),
        TurnEvent::PlanetBombarded {
            planet_id,
            pop_lost,
            mines_lost,
            factories_lost,
            defenses_lost,
        } => format!(
            "{} was bombarded (-{} pop, -{} mines/-{} factories/-{} defenses)!",
            planet_name(universe, planet_id),
            pop_lost,
            mines_lost,
            factories_lost,
            defenses_lost
        ),
        TurnEvent::StealCargoMissingScanner { fleet_id } => format!(
            "{} cannot steal cargo: requires PickPocket or Robber Baron Scanner.",
            fleet_name(universe, fleet_id)
        ),
        TurnEvent::StoleCargo {
            fleet_id,
            planet_id,
            stolen,
        } => format!(
            "{} stole {}I/{}B/{}G kT near {}.",
            fleet_name(universe, fleet_id),
            stolen.ironium,
            stolen.boranium,
            stolen.germanium,
            planet_name(universe, planet_id)
        ),
        TurnEvent::StealthRaidersStoleCargo { planet_id } => format!(
            "Enemy stealth raiders stole cargo near {}!",
            planet_name(universe, planet_id)
        ),
        TurnEvent::GroundInvasionCaptured {
            planet_id,
            troops_sent,
            defenders_before,
            defense_cov_pct,
            survivors,
            remaining_defenses,
        } => format!(
            "Ground invasion captured {}! Sent {} troops, defeated {} defenders (def cov {}%), {} colonists survived (defenses -> {}).",
            planet_name(universe, planet_id),
            troops_sent,
            defenders_before,
            defense_cov_pct,
            survivors,
            remaining_defenses
        ),
        TurnEvent::PlanetFellToInvasion {
            planet_id,
            attacker_empire,
            troops_sent,
            defenders_before,
            defense_cov_pct,
            enemy_survivors,
        } => format!(
            "{} fell to Empire #{} ground invasion! {} attackers overcame {} defenders (def cov {}%); {} enemy colonists remain.",
            planet_name(universe, planet_id),
            attacker_empire,
            troops_sent,
            defenders_before,
            defense_cov_pct,
            enemy_survivors
        ),
        TurnEvent::GroundInvasionRepelled {
            planet_id,
            troops_sent,
            defenders_killed,
            defenders_before,
            defense_cov_pct,
            defenders_remaining,
        } => format!(
            "Ground invasion of {} was repelled! Your {} troops killed {} of {} defenders (def cov {}%); {} defenders remain.",
            planet_name(universe, planet_id),
            troops_sent,
            defenders_killed,
            defenders_before,
            defense_cov_pct,
            defenders_remaining
        ),
        TurnEvent::PlanetRepelledInvasion {
            planet_id,
            attacker_empire,
            troops_sent,
            defense_cov_pct,
            defenders_survived,
            defenders_before,
        } => format!(
            "{} repelled Empire #{} ground invasion! Killed all {} attackers (def cov {}%); {} of {} defenders survived.",
            planet_name(universe, planet_id),
            attacker_empire,
            troops_sent,
            defense_cov_pct,
            defenders_survived,
            defenders_before
        ),
        TurnEvent::ColonyPerishedHostileEnv { planet_id, hab } => format!(
            "{} colony perished due to hostile {}% environment!",
            planet_name(universe, planet_id),
            hab
        ),
        TurnEvent::ScannerCompleted { planet_id } => format!(
            "Completed Planetary Scanner at {}.",
            planet_name(universe, planet_id)
        ),
        TurnEvent::StarbaseCompleted {
            planet_id,
            design_id,
            is_upgrade,
        } => format!(
            "{} {} at {}.",
            if is_upgrade {
                "Upgraded to"
            } else {
                "Completed"
            },
            design_name(universe, viewer_empire_id, design_id),
            planet_name(universe, planet_id)
        ),
        TurnEvent::ResearchComplete { field, level } => {
            format!("Research complete: {:?} reached level {}!", field, level)
        }
        TurnEvent::MineLayFailed { fleet_id, reason } => {
            let fname = fleet_name(universe, fleet_id);
            match reason {
                MineLayFailureReason::NoMinelayers => {
                    format!("{} cannot lay mines: no minelayer modules in fleet.", fname)
                }
                MineLayFailureReason::EmpireLimitReached => {
                    format!("{} cannot lay new minefield: empire limit (512) reached.", fname)
                }
            }
        }
        TurnEvent::MinefieldDetonationHitOwnFleet {
            fleet_id,
            ships_lost,
        } => format!(
            "{} was caught in a Space Demolition minefield detonation ({} ship(s) lost)!",
            fleet_name(universe, fleet_id),
            ships_lost
        ),
        TurnEvent::MinefieldDetonated {
            x,
            y,
            fleets_struck,
        } => format!(
            "Detonated Standard minefield at ({:.0}, {:.0}); struck {} fleet(s).",
            x, y, fleets_struck
        ),
        TurnEvent::MinefieldSweptByUs {
            mine_type,
            x,
            y,
            swept,
            remaining,
        } => {
            if remaining == 0 {
                format!(
                    "Swept and cleared hostile {:?} minefield (-{} mines) at ({:.0}, {:.0})!",
                    mine_type, swept, x, y
                )
            } else {
                format!(
                    "Swept {} mines from hostile {:?} minefield ({} left) at ({:.0}, {:.0})!",
                    swept, mine_type, remaining, x, y
                )
            }
        }
        TurnEvent::MinefieldSweptByEnemy {
            mine_type,
            x,
            y,
            swept,
            remaining,
        } => {
            if remaining == 0 {
                format!(
                    "Enemy forces swept and cleared our {:?} minefield (-{} mines) at ({:.0}, {:.0})!",
                    mine_type, swept, x, y
                )
            } else {
                format!(
                    "Enemy forces swept {} mines from our {:?} minefield ({} left) at ({:.0}, {:.0})!",
                    swept, mine_type, remaining, x, y
                )
            }
        }
        TurnEvent::SalvageLoaded {
            fleet_id,
            x,
            y,
            minerals,
        } => format!(
            "{} loaded {}I/{}B/{}G kT from deep-space salvage at ({:.0}, {:.0}).",
            fleet_name(universe, fleet_id),
            minerals.ironium,
            minerals.boranium,
            minerals.germanium,
            x,
            y
        ),
        TurnEvent::WormholeJump {
            fleet_id,
            from_x,
            from_y,
            to_x,
            to_y,
        } => format!(
            "{} jumped through a wormhole from ({:.0}, {:.0}) to ({:.0}, {:.0})!",
            fleet_name(universe, fleet_id),
            from_x,
            from_y,
            to_x,
            to_y
        ),
        TurnEvent::WormholeCollapsed { x, y } => format!(
            "A known wormhole near ({:.0}, {:.0}) collapsed into subspace!",
            x, y
        ),
        TurnEvent::MysteryTraderArrived {
            x,
            y,
            dest_x,
            dest_y,
            warp,
            min_minerals,
            ..
        } => format!(
            "The Mystery Trader entered the galaxy at ({:.0}, {:.0}) heading for ({:.0}, {:.0}) at Warp {} (trade ≥{} kT minerals).",
            x, y, dest_x, dest_y, warp, min_minerals
        ),
        TurnEvent::MysteryTraderTrade {
            ref fleet_name,
            minerals_given,
            unlocked_part,
            ref tech_boosts,
        } => {
            let mut rewards = Vec::new();
            if let Some(cid) = unlocked_part {
                rewards.push(format!(
                    "unlocked {}",
                    crate::rules::component_spec(cid).name
                ));
            }
            for (field, lvl) in tech_boosts {
                rewards.push(format!("{:?} -> Lv {}", field, lvl));
            }
            let reward_txt = if rewards.is_empty() {
                "a mysterious blessing".to_string()
            } else {
                rewards.join(", ")
            };
            format!(
                "The Mystery Trader absorbed {} ({} kT minerals) and rewarded your empire: {}!",
                fleet_name, minerals_given, reward_txt
            )
        }
        TurnEvent::MysteryTraderDeparted { .. } => {
            "The Mystery Trader has departed the galaxy.".to_string()
        }
        TurnEvent::WasmBotNotice {
            ref empire_name,
            ref message,
        } => format!("{}: {}", empire_name, message),
    }
}

pub fn render_turn_event(
    universe: &UniverseState,
    viewer_empire_id: EmpireId,
    year: u32,
    event: &TurnEvent,
    replay_index_map: Option<&BTreeMap<usize, usize>>,
) -> RenderedTurnLogEntry {
    let replay_index = match event {
        TurnEvent::BattleSummary { replay_index, .. } => {
            replay_index_map.and_then(|m| m.get(replay_index).copied())
        }
        _ => None,
    };
    RenderedTurnLogEntry {
        year,
        event: event.clone(),
        category: event_category(event),
        message: format_turn_event(universe, viewer_empire_id, event),
        target: event_target(universe, viewer_empire_id, event),
        replay_index,
    }
}
