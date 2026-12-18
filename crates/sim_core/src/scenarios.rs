use crate::galaxy::generate_galaxy;
use crate::rules::{add_design_to_empire_strict, compute_design_stats};
use crate::state::{
    BattlePlan, BuildQueueItem, CargoAction, ComponentId, DesignId, EmpireId, EmpireOrders, Fleet,
    HullId, MineType, Minefield, MineralPacket, Minerals, PlanetId, QueueItemKind, ShipDesign,
    SlotAssignment, TechLevels, TransportOrder, UniverseState, Waypoint, WaypointTask,
};
use crate::visibility::refresh_all_intel;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct ScenarioMeta {
    pub id: &'static str,
    pub milestone: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub year: u32,
    pub num_planets: usize,
    pub num_empires: usize,
}

#[derive(Debug, Clone)]
pub struct ScenarioBuild {
    pub meta: ScenarioMeta,
    pub human_empire_id: EmpireId,
    pub universe: UniverseState,
    pub staged_orders: EmpireOrders,
}

pub fn all_scenario_metas() -> Vec<ScenarioMeta> {
    vec![
        ScenarioMeta {
            id: "m1_expansion_and_colonize",
            milestone: "Chunk 1A-1D",
            name: "M1: Frontier Expansion & Colonization",
            description: "Start at Year 2400 with two habitable worlds nearby, tight homeworld Germanium, an unloaded Colony Ship (>=100 colonists required), a Freighter, and a Rhino Scout.",
            year: 2400,
            num_planets: 20,
            num_empires: 2,
        },
        ScenarioMeta {
            id: "m1_tactical_siege",
            milestone: "Chunk 1B/1.5",
            name: "M1: Tactical Fleet Clash & Starbase Siege",
            description: "Lead a mixed Destroyer and LBU-17 Bomber strike force 22 ly from an enemy forward colony with a fortified Starbase and patrolling escorts.",
            year: 2435,
            num_planets: 20,
            num_empires: 2,
        },
        ScenarioMeta {
            id: "m2_stealth_and_mines",
            milestone: "Chunk 2",
            name: "M2: Stealth, Dual Scanners & Minefields",
            description: "Counter cloaked frigates and layered Standard/Heavy/Speed-Trap minefields with Dolphin Pen-Scanners, Tachyon Detectors, and Gatling sweepers.",
            year: 2445,
            num_planets: 20,
            num_empires: 2,
        },
        ScenarioMeta {
            id: "m3_fuel_freight_packets",
            milestone: "Chunk 3",
            name: "M3: Fuel Curves, Ramscoops & Mass Drivers",
            description: "Operate a Ramscoop Freighter repeat-order shuttle, a Super Fuel Xport tanker refueling a half-empty Cruiser, a Radiating Hydro-Ram, and dual Super Driver 7 packet lanes.",
            year: 2455,
            num_planets: 20,
            num_empires: 2,
        },
        ScenarioMeta {
            id: "m3_endgame_victory",
            milestone: "Full Game (Ch 1-3)",
            name: "M3: Endgame Siege to Victory",
            description: "Command a 5-colony mid/late-game empire with Battleships, Smart-Bomb Siege Bombers, Mass Drivers, and mine barriers poised for a decisive campaign to victory.",
            year: 2520,
            num_planets: 20,
            num_empires: 2,
        },
    ]
}

pub fn build_scenario(id: &str) -> Option<ScenarioBuild> {
    let meta = all_scenario_metas().into_iter().find(|m| m.id == id)?;
    let universe = match id {
        "m1_expansion_and_colonize" => build_m1_expansion(),
        "m1_tactical_siege" => build_m1_tactical_siege(),
        "m2_stealth_and_mines" => build_m2_stealth_and_mines(),
        "m3_fuel_freight_packets" => build_m3_fuel_freight_packets(),
        "m3_endgame_victory" => build_m3_endgame_victory(),
        _ => return None,
    };
    Some(ScenarioBuild {
        meta,
        human_empire_id: 1,
        universe,
        staged_orders: EmpireOrders::default(),
    })
}

fn add_valid_design(
    universe: &mut UniverseState,
    emp_id: EmpireId,
    design: ShipDesign,
) -> DesignId {
    add_design_to_empire_strict(universe, emp_id, design)
        .expect("scenario design must satisfy tech and slot rules")
        .id
}

fn spawn_fleet(
    universe: &mut UniverseState,
    owner: EmpireId,
    name: &str,
    pos: (f32, f32),
    stacks: &[(DesignId, u32)],
    waypoints: Vec<Waypoint>,
) -> crate::state::FleetId {
    let fid = universe.next_fleet_id;
    universe.next_fleet_id += 1;
    let emp = &universe.empires[&owner];
    let mut ships = BTreeMap::new();
    let mut fuel_cap = 0u32;
    for &(did, cnt) in stacks {
        if cnt == 0 {
            continue;
        }
        ships.insert(did, cnt);
        if let Some(d) = emp.designs.iter().find(|x| x.id == did) {
            fuel_cap += compute_design_stats(d, &emp.tech).fuel_capacity * cnt;
        }
    }
    universe.fleets.insert(
        fid,
        Fleet {
            id: fid,
            name: name.to_string(),
            owner,
            x: pos.0,
            y: pos.1,
            ships,
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: fuel_cap,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints,
        },
    );
    fid
}

fn home_idx(universe: &UniverseState, owner: EmpireId) -> usize {
    universe
        .planets
        .iter()
        .position(|p| p.owner == Some(owner))
        .expect("empire must own a homeworld")
}

fn offset_in_bounds(universe: &UniverseState, x: f32, y: f32, dx: f32, dy: f32) -> (f32, f32) {
    let nx = if x + dx > universe.width - 15.0 || x + dx < 15.0 {
        x - dx
    } else {
        x + dx
    };
    let ny = if y + dy > universe.height - 15.0 || y + dy < 15.0 {
        y - dy
    } else {
        y + dy
    };
    (
        nx.clamp(15.0, universe.width - 15.0),
        ny.clamp(15.0, universe.height - 15.0),
    )
}

fn nearest_unowned_sorted(universe: &UniverseState, x: f32, y: f32) -> Vec<usize> {
    let mut indices: Vec<usize> = universe
        .planets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.owner.is_none())
        .map(|(i, _)| i)
        .collect();
    indices.sort_by(|&a, &b| {
        let da = (universe.planets[a].x - x).powi(2) + (universe.planets[a].y - y).powi(2);
        let db = (universe.planets[b].x - x).powi(2) + (universe.planets[b].y - y).powi(2);
        da.total_cmp(&db)
    });
    indices
}

fn build_m1_expansion() -> UniverseState {
    let mut u = generate_galaxy(101, 20, 2);
    let h1 = home_idx(&u, 1);
    let (hx, hy) = (u.planets[h1].x, u.planets[h1].y);
    u.planets[h1].surface = Minerals::new(320, 180, 18);

    // Place two rich colonization prospects 24 ly and 38 ly from Sol
    let targets = nearest_unowned_sorted(&u, hx, hy);
    let (p1x, p1y) = offset_in_bounds(&u, hx, hy, 24.0, 4.0);
    let p1 = targets[0];
    let e1_race = u.empires[&1].race.clone();
    u.planets[p1].x = p1x;
    u.planets[p1].y = p1y;
    let p1_env = crate::rules::env_for_approx_hab(85, &e1_race);
    u.planets[p1].env = p1_env;
    u.planets[p1].original_env = p1_env;
    u.planets[p1].concentrations = Minerals::new(82, 55, 76);

    let (p2x, p2y) = offset_in_bounds(&u, hx, hy, -22.0, 31.0);
    let p2 = targets[1];
    u.planets[p2].x = p2x;
    u.planets[p2].y = p2y;
    let p2_env = crate::rules::env_for_approx_hab(75, &e1_race);
    u.planets[p2].env = p2_env;
    u.planets[p2].original_env = p2_env;
    u.planets[p2].concentrations = Minerals::new(65, 88, 60);

    let colony_did = u.empires[&1].designs[1].id;
    let freighter_did = u.empires[&1].designs[2].id;

    // Unloaded newly built Colony Ship + empty Medium Freighter ready in orbit
    spawn_fleet(
        &mut u,
        1,
        "Mayflower II (Empty)",
        (hx, hy),
        &[(colony_did, 1)],
        vec![],
    );
    spawn_fleet(
        &mut u,
        1,
        "Orbital Hauler #1",
        (hx, hy),
        &[(freighter_did, 1)],
        vec![],
    );

    refresh_all_intel(&mut u);
    u
}

fn build_m1_tactical_siege() -> UniverseState {
    let mut u = generate_galaxy(102, 20, 2);
    u.year = 2435;
    let tech = TechLevels::new(5, 6, 5, 6, 4, 2);
    for emp in u.empires.values_mut() {
        emp.tech = tech;
        if emp.id == 2 {
            emp.race.prt = crate::state::Prt::Sd;
        }
    }

    let h1 = home_idx(&u, 1);
    let (h1x, h1y) = (u.planets[h1].x, u.planets[h1].y);
    u.planets[h1].population = 120_000;
    u.planets[h1].mines = 45;
    u.planets[h1].factories = 55;
    u.planets[h1].defenses = 20;
    u.planets[h1].surface = Minerals::new(750, 500, 400);

    let h2 = home_idx(&u, 2);
    u.planets[h2].population = 110_000;
    u.planets[h2].mines = 40;
    u.planets[h2].factories = 45;

    let dd1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Valiant Destroyer".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::XRayLaser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BetaTorpedo,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::Crobmnium,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
            ],
        },
    );
    let bomb1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Battering Bomber".into(),
            hull: HullId::Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BlackCatBomb,
                    count: 2,
                },
            ],
        },
    );

    let dd2 = add_valid_design(
        &mut u,
        2,
        ShipDesign {
            id: 0,
            name: "Syndicate Raider".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BetaTorpedo,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::XRayLaser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
            ],
        },
    );
    let sb2 = add_valid_design(
        &mut u,
        2,
        ShipDesign {
            id: 0,
            name: "Bastion Citadel".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::XRayLaser,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BetaTorpedo,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::CowHideShield,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::Tritanium,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
            ],
        },
    );

    // Place contested forward enemy colony within scanner & 1-turn jump range
    let targets = nearest_unowned_sorted(&u, h1x, h1y);
    let f_col_idx = targets[0];
    let (fx, fy) = offset_in_bounds(&u, h1x, h1y, 58.0, 12.0);
    u.planets[f_col_idx].x = fx;
    u.planets[f_col_idx].y = fy;
    u.planets[f_col_idx].owner = Some(2);
    u.planets[f_col_idx].population = 35_000;
    u.planets[f_col_idx].mines = 18;
    u.planets[f_col_idx].factories = 22;
    u.planets[f_col_idx].defenses = 20;
    u.planets[f_col_idx].starbase = Some(sb2);
    let f_col_id = u.planets[f_col_idx].id;

    let (sx, sy) = offset_in_bounds(&u, fx, fy, -22.0, 0.0);
    let (px, py) = offset_in_bounds(&u, fx, fy, -10.0, 12.0);

    let enemy_patrol = spawn_fleet(
        &mut u,
        2,
        "Syndicate Picket",
        (px, py),
        &[(dd2, 3)],
        vec![Waypoint {
            x: fx,
            y: fy,
            planet_id: Some(f_col_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        }],
    );
    let _ = enemy_patrol;

    spawn_fleet(
        &mut u,
        1,
        "Task Force Vanguard",
        (sx, sy),
        &[(dd1, 4), (bomb1, 2)],
        vec![Waypoint {
            x: fx,
            y: fy,
            planet_id: Some(f_col_id),
            target_fleet_id: None,
            warp: 6,
            task: WaypointTask::Bombard,
        }],
    );

    refresh_all_intel(&mut u);
    u
}

fn build_m2_stealth_and_mines() -> UniverseState {
    let mut u = generate_galaxy(103, 20, 2);
    u.year = 2445;
    let tech = TechLevels::new(6, 11, 6, 6, 12, 10);
    for emp in u.empires.values_mut() {
        emp.tech = tech;
        if emp.id == 2 {
            emp.race.prt = crate::state::Prt::Sd;
        }
    }

    let h1 = home_idx(&u, 1);
    let (h1x, h1y) = (u.planets[h1].x, u.planets[h1].y);
    u.planets[h1].has_scanner = true;
    u.planets[h1].population = 140_000;
    u.planets[h1].factories = 60;
    u.planets[h1].mines = 50;
    u.planets[h1].surface = Minerals::new(800, 650, 450);

    let cloaker1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Spectre Frigate".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::SuperStealthCloak,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CowHideShield,
                    count: 2,
                },
            ],
        },
    );
    let sweeper1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Tachyon Sweeper".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::GatlingLaser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::XRayLaser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::Crobmnium,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
            ],
        },
    );
    let pen_scout = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Dolphin AWACS".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::DolphinScanner,
                    count: 1,
                },
            ],
        },
    );

    let cloaker2 = add_valid_design(
        &mut u,
        2,
        ShipDesign {
            id: 0,
            name: "Shadow Corsair".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::SuperStealthCloak,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CowHideShield,
                    count: 2,
                },
            ],
        },
    );
    let layer2 = add_valid_design(
        &mut u,
        2,
        ShipDesign {
            id: 0,
            name: "Viper Minelayer".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::XRayLaser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::HeavyDispenser50,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::Crobmnium,
                    count: 2,
                },
            ],
        },
    );

    let (mx1, my1) = offset_in_bounds(&u, h1x, h1y, 30.0, 0.0);
    let (mx2, my2) = offset_in_bounds(&u, h1x, h1y, 75.0, 15.0);
    let (mx3, my3) = offset_in_bounds(&u, h1x, h1y, 55.0, -35.0);

    // Seed Standard, Heavy, and Speed-Trap minefields inside scanner view
    u.minefields.insert(
        1,
        Minefield {
            id: 1,
            owner: 1,
            x: mx1,
            y: my1,
            mine_type: MineType::Standard,
            mines: 1600,
        },
    );
    u.minefields.insert(
        2,
        Minefield {
            id: 2,
            owner: 2,
            x: mx2,
            y: my2,
            mine_type: MineType::Heavy,
            mines: 2500,
        },
    );
    u.minefields.insert(
        3,
        Minefield {
            id: 3,
            owner: 2,
            x: mx3,
            y: my3,
            mine_type: MineType::SpeedTrap,
            mines: 900,
        },
    );
    u.next_minefield_id = 4;

    let (sx_sweeper, sy_sweeper) = offset_in_bounds(&u, mx2, my2, -30.0, -5.0);
    spawn_fleet(
        &mut u,
        1,
        "AEGIS Sweeper Squadron",
        (sx_sweeper, sy_sweeper),
        &[(sweeper1, 2)],
        vec![],
    );
    spawn_fleet(
        &mut u,
        1,
        "Dolphin Recon #1",
        (h1x, h1y),
        &[(pen_scout, 1)],
        vec![],
    );
    spawn_fleet(
        &mut u,
        1,
        "Spectre Recon",
        (mx1, my1),
        &[(cloaker1, 2)],
        vec![],
    );

    // Enemy cloaked raiders lurking near sweeper & enemy minelayer holding Heavy field
    spawn_fleet(
        &mut u,
        2,
        "Ghost Stalker",
        (sx_sweeper + 10.0, sy_sweeper),
        &[(cloaker2, 2)],
        vec![],
    );
    spawn_fleet(
        &mut u,
        2,
        "Viper Layer",
        (mx2, my2),
        &[(layer2, 2)],
        vec![Waypoint {
            x: mx2,
            y: my2,
            planet_id: None,
            target_fleet_id: None,
            warp: 1,
            task: WaypointTask::LayMines { pct: 100 },
        }],
    );

    refresh_all_intel(&mut u);
    u
}

fn build_m3_fuel_freight_packets() -> UniverseState {
    let mut u = generate_galaxy(104, 20, 2);
    u.year = 2455;
    let tech = TechLevels::new(10, 8, 9, 14, 8, 5);
    for emp in u.empires.values_mut() {
        emp.tech = tech;
        if emp.id == 2 {
            emp.race.prt = crate::state::Prt::Sd;
        }
    }

    let driver_sb = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Dual Mass-Driver Base".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::PhaserBazooka,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::CowHideShield,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::SuperDriver7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 11,
                    component: ComponentId::SuperDriver7,
                    count: 1,
                },
            ],
        },
    );
    let scoop_freighter = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Ramscoop Courier".into(),
            hull: HullId::MediumFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::CargoPod,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
            ],
        },
    );
    let fuel_tanker = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Super Tanker Xport".into(),
            hull: HullId::SuperFuelXport,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::CowHideShield,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
            ],
        },
    );
    let cruiser1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Star Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::PhaserBazooka,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::BetaTorpedo,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::CowHideShield,
                    count: 2,
                },
            ],
        },
    );
    let rad_runner = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Radiating Hydro Runner".into(),
            hull: HullId::SmallFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::RadiatingHydroRam,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::FuelTank,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
            ],
        },
    );

    let h1 = home_idx(&u, 1);
    let (h1x, h1y) = (u.planets[h1].x, u.planets[h1].y);
    let home_id: PlanetId = u.planets[h1].id;
    u.planets[h1].population = 180_000;
    u.planets[h1].mines = 60;
    u.planets[h1].factories = 80;
    u.planets[h1].has_scanner = true;
    u.planets[h1].starbase = Some(driver_sb);

    // Claim Mining Outpost (55 ly away) and Forward Hub (75 ly away) for Emp 1
    let nearby = nearest_unowned_sorted(&u, h1x, h1y);
    let mine_idx = nearby[0];
    let (mx, my) = offset_in_bounds(&u, h1x, h1y, 55.0, 0.0);
    u.planets[mine_idx].x = mx;
    u.planets[mine_idx].y = my;
    u.planets[mine_idx].owner = Some(1);
    u.planets[mine_idx].population = 65_000;
    u.planets[mine_idx].mines = 60;
    u.planets[mine_idx].factories = 35;
    u.planets[mine_idx].concentrations = Minerals::new(95, 75, 85);
    u.planets[mine_idx].surface = Minerals::new(900, 600, 600);
    u.planets[mine_idx].starbase = Some(driver_sb);
    u.planets[mine_idx].packet_dest = Some(home_id);
    u.planets[mine_idx].packet_warp = 8; // Dual SuperDriver7 gives safe W8!
    u.planets[mine_idx].route_target = Some(home_id);
    u.planets[mine_idx].queue = vec![BuildQueueItem::new(QueueItemKind::PacketIronium, 1)];
    let mine_pid = u.planets[mine_idx].id;

    let hub_idx = nearby[1];
    let (hub_x, hub_y) = offset_in_bounds(&u, h1x, h1y, -25.0, 48.0);
    u.planets[hub_idx].x = hub_x;
    u.planets[hub_idx].y = hub_y;
    u.planets[hub_idx].owner = Some(1);
    u.planets[hub_idx].population = 50_000;
    u.planets[hub_idx].mines = 30;
    u.planets[hub_idx].factories = 35;
    u.planets[hub_idx].starbase = Some(u.empires[&1].designs[3].id);

    // Standing repeat-order Ramscoop Freighter shuttle
    let ore_fid = spawn_fleet(
        &mut u,
        1,
        "Ore Express #1",
        (mx, my),
        &[(scoop_freighter, 1)],
        vec![
            Waypoint {
                x: mx,
                y: my,
                planet_id: Some(mine_pid),
                target_fleet_id: None,
                warp: 8,
                task: WaypointTask::Transport(TransportOrder {
                    ironium: CargoAction::LoadAll,
                    boranium: CargoAction::LoadDunnage,
                    ..Default::default()
                }),
            },
            Waypoint {
                x: h1x,
                y: h1y,
                planet_id: Some(home_id),
                target_fleet_id: None,
                warp: 8,
                task: WaypointTask::Transport(TransportOrder {
                    ironium: CargoAction::UnloadAll,
                    boranium: CargoAction::UnloadAll,
                    ..Default::default()
                }),
            },
        ],
    );
    u.fleets.get_mut(&ore_fid).unwrap().repeat_orders = true;

    // Tanker & low-fuel Cruiser co-located in open space ready for /fleets/fuel transfer
    let (tx, ty) = offset_in_bounds(&u, h1x, h1y, 26.0, -18.0);
    spawn_fleet(
        &mut u,
        1,
        "Fuel Depot Alpha",
        (tx, ty),
        &[(fuel_tanker, 1)],
        vec![],
    );
    let low_fid = spawn_fleet(
        &mut u,
        1,
        "Low-Fuel Cruiser",
        (tx, ty),
        &[(cruiser1, 1)],
        vec![],
    );
    if let Some(low_fl) = u.fleets.get_mut(&low_fid) {
        low_fl.fuel = (low_fl.fuel as f32 * 0.35).round() as u32;
    }
    spawn_fleet(
        &mut u,
        1,
        "Rad Hydro Testbed",
        (h1x, h1y),
        &[(rad_runner, 1)],
        vec![],
    );

    // Active MineralPacket already en route from Mining Outpost toward Homeworld
    let pid = u.next_packet_id;
    u.next_packet_id += 1;
    u.packets.insert(
        pid,
        MineralPacket {
            id: pid,
            owner: 1,
            x: (mx + h1x) * 0.5,
            y: (my + h1y) * 0.5,
            dest_planet_id: home_id,
            warp: 8,
            safe_warp: 8,
            minerals: Minerals::new(100, 0, 0),
        },
    );

    refresh_all_intel(&mut u);
    u
}

fn build_m3_endgame_victory() -> UniverseState {
    let mut u = generate_galaxy(105, 20, 2);
    u.year = 2520;
    u.empires.get_mut(&1).unwrap().tech = TechLevels::new(12, 16, 12, 14, 12, 10);
    u.empires.get_mut(&2).unwrap().tech = TechLevels::new(10, 14, 10, 12, 10, 8);

    let driver_sb1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Empire Fortress".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::HeavyBlaster,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::JihadMissile,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::WolverineShield,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::OrganicArmor,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::SuperComputer,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::SuperDriver7,
                    count: 1,
                },
            ],
        },
    );
    let bb1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Sovereign Battleship".into(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticSuperScoop,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::DolphinScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BearNeutrinoBarrier,
                    count: 8,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::HeavyBlaster,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::JihadMissile,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::OrganicArmor,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 9,
                    component: ComponentId::SuperComputer,
                    count: 3,
                },
            ],
        },
    );
    let smart_bomber1 = add_valid_design(
        &mut u,
        1,
        ShipDesign {
            id: 0,
            name: "Smart Siege Bomber".into(),
            hull: HullId::Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticSuperScoop,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::NeutronBomb,
                    count: 2,
                },
            ],
        },
    );

    let sb2 = add_valid_design(
        &mut u,
        2,
        ShipDesign {
            id: 0,
            name: "Syndicate Citadel".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::PhaserBazooka,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::EpsilonTorpedo,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::WolverineShield,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::EnergyCapacitor,
                    count: 1,
                },
            ],
        },
    );
    let cruiser2 = add_valid_design(
        &mut u,
        2,
        ShipDesign {
            id: 0,
            name: "Defender Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::WolverineShield,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::PhaserBazooka,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::EpsilonTorpedo,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::WolverineShield,
                    count: 2,
                },
            ],
        },
    );

    let h1 = home_idx(&u, 1);
    let (h1x, h1y) = (u.planets[h1].x, u.planets[h1].y);
    let emp1_nearby = nearest_unowned_sorted(&u, h1x, h1y);
    for &idx in std::iter::once(&h1).chain(emp1_nearby.iter().take(4)) {
        u.planets[idx].owner = Some(1);
        u.planets[idx].population = 260_000;
        u.planets[idx].mines = 120;
        u.planets[idx].factories = 150;
        u.planets[idx].defenses = 45;
        u.planets[idx].has_scanner = true;
        u.planets[idx].starbase = Some(driver_sb1);
        u.planets[idx].surface = Minerals::new(1500, 1200, 1100);
    }

    let h2 = home_idx(&u, 2);
    let (h2x, h2y) = (u.planets[h2].x, u.planets[h2].y);
    let emp2_nearby = nearest_unowned_sorted(&u, h2x, h2y);
    let emp2_worlds: Vec<usize> = std::iter::once(h2)
        .chain(emp2_nearby.into_iter().take(2))
        .collect();
    for &idx in &emp2_worlds {
        u.planets[idx].owner = Some(2);
        u.planets[idx].population = 180_000;
        u.planets[idx].mines = 80;
        u.planets[idx].factories = 90;
        u.planets[idx].defenses = 30;
        u.planets[idx].has_scanner = true;
        u.planets[idx].starbase = Some(sb2);
        u.planets[idx].surface = Minerals::new(900, 800, 700);
        let px = u.planets[idx].x;
        let py = u.planets[idx].y;
        spawn_fleet(
            &mut u,
            2,
            "Defense Armada",
            (px, py),
            &[(cruiser2, 2)],
            vec![],
        );
    }

    // Two heavy Emp 1 assault fleets ready for final push
    let target2_pid = u.planets[emp2_worlds[0]].id;
    let target2_x = u.planets[emp2_worlds[0]].x;
    let target2_y = u.planets[emp2_worlds[0]].y;
    spawn_fleet(
        &mut u,
        1,
        "1st Dreadnought Armada",
        (h1x, h1y),
        &[(bb1, 3), (smart_bomber1, 4)],
        vec![Waypoint {
            x: target2_x,
            y: target2_y,
            planet_id: Some(target2_pid),
            target_fleet_id: None,
            warp: 9,
            task: WaypointTask::Bombard,
        }],
    );
    let forward_col = u.planets[emp1_nearby[0]].id;
    let fcx = u.planets[emp1_nearby[0]].x;
    let fcy = u.planets[emp1_nearby[0]].y;
    let _ = forward_col;
    spawn_fleet(
        &mut u,
        1,
        "2nd Siege Group",
        (fcx, fcy),
        &[(bb1, 2), (smart_bomber1, 3)],
        vec![],
    );

    refresh_all_intel(&mut u);
    u
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::validate_design_for_race;
    use crate::visibility::build_player_view;

    #[test]
    fn all_scenarios_build_valid_designs_and_roundtrip_json() {
        let metas = all_scenario_metas();
        assert_eq!(metas.len(), 5);
        for meta in &metas {
            let built = build_scenario(meta.id).expect("scenario builds");
            for emp in built.universe.empires.values() {
                assert!(
                    emp.designs
                        .iter()
                        .all(|d| validate_design_for_race(d, &emp.tech, &emp.race).is_ok()),
                    "invalid design in scenario {}",
                    meta.id
                );
                assert!(
                    emp.designs
                        .iter()
                        .all(|d| d.id < built.universe.next_design_id),
                    "next_design_id behind in {}",
                    meta.id
                );
            }
            assert!(
                built
                    .universe
                    .fleets
                    .keys()
                    .all(|&fid| fid < built.universe.next_fleet_id),
                "next_fleet_id behind in {}",
                meta.id
            );
            assert!(
                built
                    .universe
                    .minefields
                    .keys()
                    .all(|&mid| mid < built.universe.next_minefield_id),
                "next_minefield_id behind in {}",
                meta.id
            );
            assert!(
                built
                    .universe
                    .packets
                    .keys()
                    .all(|&pid| pid < built.universe.next_packet_id),
                "next_packet_id behind in {}",
                meta.id
            );

            let view = build_player_view(&built.universe, built.human_empire_id)
                .expect("player view builds");
            assert!(!view.owned_planets.is_empty());

            let json = serde_json::to_string(&built.universe).expect("serialize");
            let back: UniverseState = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(back.year, meta.year);

            for emp in built.universe.empires.values() {
                for design in &emp.designs {
                    crate::rules::validate_design_strict_for_race(design, &emp.tech, &emp.race)
                        .unwrap_or_else(|e| {
                            panic!(
                                "scenario {} emp {} design {} invalid under strict Classic rules: {}",
                                meta.id, emp.id, design.name, e
                            )
                        });
                }
            }
        }
        assert!(build_scenario("does_not_exist").is_none());
    }
}
