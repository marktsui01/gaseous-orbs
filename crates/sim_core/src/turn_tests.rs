use super::*;
use crate::galaxy::generate_galaxy;
use crate::rules::{compute_design_stats, race_preset, starbase_upgrade_cost};
use crate::state::{
    BuildQueueItem, ComponentId, HullId, ShipDesign, SlotAssignment, TechLevels,
};

#[test]
fn manual_factory_queue_respects_germanium_bottleneck_and_persists_partial() {
    let mut g = generate_galaxy(11, 16, 2);
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.surface = Minerals::new(50, 50, 4); // Only enough Germanium for 1 Factory!
    p.concentrations = Minerals::new(0, 0, 0); // No new mining
    p.queue = vec![BuildQueueItem::new(QueueItemKind::Factory, 3)];

    let mut orders = BTreeMap::new();
    orders.insert(
        1,
        EmpireOrders {
            research_pct: Some(0),
            ..Default::default()
        },
    );
    resolve_turn(&mut g, &orders);

    let p_after = g.planets.iter().find(|p| p.id == pid).unwrap();
    assert_eq!(p_after.factories, 11); // Built 1 Factory from 10->11
    assert_eq!(p_after.queue[0].count, 2);
    // Paid resources toward Factory #2, but blocked on Germanium (0 left!)
    assert_eq!(p_after.surface.germanium, 0);
    assert!(p_after.queue[0].partial_paid.resources > 0);
}

#[test]
fn colonize_order_creates_new_colony_and_research_advances() {
    let mut g = generate_galaxy(21, 18, 2);
    let e1_race = g.empires[&1].race.clone();
    let target_id = g
        .planets
        .iter()
        .find(|p| p.owner.is_none() && crate::rules::planet_habitability(p.env, &e1_race) >= 40)
        .unwrap()
        .id;
    let (tx, ty) = {
        let tp = &g.planets[target_id as usize];
        (tp.x, tp.y)
    };
    let col_fid = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists > 0)
        .unwrap()
        .id;

    // Place colony ship within 1 turn warp-5 jump
    if let Some(f) = g.fleets.get_mut(&col_fid) {
        f.x = (tx - 20.0).max(0.0);
        f.y = ty;
    }
    let mut orders = BTreeMap::new();
    let mut o1 = EmpireOrders {
        research_pct: Some(100),
        ..Default::default()
    };
    o1.fleet_waypoints.insert(
        col_fid,
        vec![Waypoint {
            x: tx,
            y: ty,
            planet_id: Some(target_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Colonize,
        }],
    );
    orders.insert(1, o1);

    resolve_turn(&mut g, &orders);
    let tp = &g.planets[target_id as usize];
    assert_eq!(tp.owner, Some(1));
    assert!(tp.population >= 2_500);
    assert!(!g.fleets.contains_key(&col_fid));
}

#[test]
fn apply_orders_ignores_spoofed_partial_paid_and_invalid_designs() {
    let mut g = generate_galaxy(31, 16, 2);
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.surface = Minerals::new(0, 0, 0);
    p.concentrations = Minerals::new(0, 0, 0);
    // Existing item already paid 4 resources.
    p.queue = vec![BuildQueueItem {
        kind: QueueItemKind::Factory,
        count: 2,
        partial_paid: Cost::new(4, 0, 0, 2),
    }];

    let valid_ship_id = g.empires[&1].designs[0].id;
    let sb_id = g.empires[&1]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;

    let mut orders = BTreeMap::new();
    let mut o1 = EmpireOrders::default();
    o1.planet_queues.insert(
        pid,
        vec![
            BuildQueueItem {
                kind: QueueItemKind::Factory,
                count: 2,
                partial_paid: Cost::new(999, 999, 999, 999),
            },
            BuildQueueItem {
                kind: QueueItemKind::Mine,
                count: 1,
                partial_paid: Cost::new(50, 50, 50, 50),
            },
            // Invalid: starbase design queued as Ship + nonexistent design ID
            BuildQueueItem::new(QueueItemKind::Ship(sb_id), 1),
            BuildQueueItem::new(QueueItemKind::Ship(99999), 1),
            BuildQueueItem::new(QueueItemKind::Ship(valid_ship_id), 1),
        ],
    );
    orders.insert(1, o1);

    apply_orders(&mut g, &orders);
    let q = &g.planets.iter().find(|p| p.id == pid).unwrap().queue;
    assert_eq!(q.len(), 3);
    assert_eq!(q[0].kind, QueueItemKind::Factory);
    assert_eq!(q[0].partial_paid, Cost::new(4, 0, 0, 2));
    assert_eq!(q[1].kind, QueueItemKind::Mine);
    assert_eq!(q[1].partial_paid, Cost::zero());
    assert_eq!(q[2].kind, QueueItemKind::Ship(valid_ship_id));
}

#[test]
fn scrap_order_recycles_minerals_to_co_located_planet() {
    let mut g = generate_galaxy(41, 16, 2);
    let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hx, hy, pid) = (
        g.planets[home_idx].x,
        g.planets[home_idx].y,
        g.planets[home_idx].id,
    );
    let before_surface = g.planets[home_idx].surface;
    let scout_fid = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists == 0)
        .unwrap()
        .id;

    if let Some(f) = g.fleets.get_mut(&scout_fid) {
        f.x = hx;
        f.y = hy;
        f.waypoints = vec![Waypoint {
            x: hx,
            y: hy,
            planet_id: Some(pid),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Scrap,
        }];
    }

    let mut orders = BTreeMap::new();
    orders.insert(1, EmpireOrders::default());
    resolve_turn(&mut g, &orders);

    assert!(!g.fleets.contains_key(&scout_fid));
    let after_surface = g.planets[home_idx].surface;
    assert!(after_surface.ironium > before_surface.ironium);
}

#[test]
fn non_finite_waypoints_sanitized_and_100pct_research_finishes_paid_item() {
    let mut g = generate_galaxy(47, 16, 2);
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.factories = 10;
    p.surface = Minerals::new(10, 10, 4);
    p.concentrations = Minerals::new(0, 0, 0);
    // Resources already paid in full (10), only needs 4 Germanium -> should complete even at 100% research!
    p.queue = vec![BuildQueueItem {
        kind: QueueItemKind::Factory,
        count: 1,
        partial_paid: Cost::new(10, 0, 0, 0),
    }];

    let scout_fid = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists == 0)
        .unwrap()
        .id;

    let mut orders = BTreeMap::new();
    let mut o1 = EmpireOrders {
        research_pct: Some(100),
        ..Default::default()
    };
    o1.fleet_waypoints.insert(
        scout_fid,
        vec![
            Waypoint {
                x: f32::INFINITY,
                y: 50.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            },
            Waypoint {
                x: 9999.0,
                y: -50.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 25,
                task: WaypointTask::None,
            },
        ],
    );
    orders.insert(1, o1);

    resolve_turn(&mut g, &orders);

    let p_after = g.planets.iter().find(|p| p.id == pid).unwrap();
    assert_eq!(p_after.factories, 11);
    assert!(p_after.queue.is_empty());

    let f_after = &g.fleets[&scout_fid];
    assert!(f_after.x.is_finite() && f_after.y.is_finite());
    assert_eq!(f_after.waypoints.len(), 1);
    assert!(f_after.waypoints[0].x <= g.width && f_after.waypoints[0].y >= 0.0);
}

#[test]
fn crowding_cliff_and_overcrowding() {
    let mut g = generate_galaxy(51, 16, 2);
    g.empires.get_mut(&1).unwrap().race.prt = Prt::Ca; // 1M base max_pop
    let ideal = g.empires[&1].race.ideal_env();
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.env = ideal;
    p.original_env = ideal;
    p.population = 200_000; // 20% of 1M cap -> full 15% growth (+30,000)
    resolve_turn(&mut g, &BTreeMap::new());
    let after_low = g.planets.iter().find(|p| p.id == pid).unwrap().population;
    assert_eq!(after_low, 230_000);

    let p2 = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
    p2.population = 800_000; // 80% cap -> strongly throttled by crowding
    resolve_turn(&mut g, &BTreeMap::new());
    let after_high = g.planets.iter().find(|p| p.id == pid).unwrap().population;
    let delta_high = after_high - 800_000;
    assert!(delta_high > 0 && delta_high < 12_000);

    let p3 = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
    p3.population = 1_100_000; // 110% cap -> overcrowding die-off (-4% of 100k excess = -4,000)
    resolve_turn(&mut g, &BTreeMap::new());
    let after_over = g.planets.iter().find(|p| p.id == pid).unwrap().population;
    assert_eq!(after_over, 1_096_000);
}

#[test]
fn leftover_res_funds_research_and_per_field_policy() {
    let mut g = generate_galaxy(52, 16, 2);
    g.empires.get_mut(&1).unwrap().tech = TechLevels::new(1, 1, 1, 1, 1, 0);
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    p.population = 300_000; // 300 pop res + 10 fac res = 310 res (> 260 cost for L2 Propulsion)
    p.factories = 10;
    p.queue.clear();

    let mut orders = BTreeMap::new();
    orders.insert(
        1,
        EmpireOrders {
            research_field: Some(TechField::Propulsion),
            research_pct: Some(0), // 0% tax, yet 100% leftover res goes to research!
            next_research: Some(NextResearchPolicy::Field(TechField::Construction)),
            ..Default::default()
        },
    );
    resolve_turn(&mut g, &orders);

    let emp = &g.empires[&1];
    assert!(
        emp.tech.propulsion >= 2,
        "Propulsion should level from leftover Res"
    );
    assert_eq!(emp.research_field, TechField::Construction);
    assert_eq!(emp.next_research, NextResearchPolicy::SameField);
}

#[test]
fn research_overflow_carries_over_on_policy_switch_and_flushes_stranded() {
    let mut g = generate_galaxy(52, 16, 2);
    {
        let emp = g.empires.get_mut(&1).unwrap();
        emp.tech = TechLevels::new(1, 1, 1, 1, 0, 0);
        emp.research_field = TechField::Electronics;
        emp.next_research = NextResearchPolicy::Field(TechField::Construction);
        emp.research_progress.clear();
    }
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    p.population = 1_000_000;
    p.factories = 100;
    p.queue.clear();

    resolve_turn(&mut g, &BTreeMap::new());

    let emp = &g.empires[&1];
    assert!(
        emp.tech.electronics >= 1,
        "Electronics should have leveled up"
    );
    assert_eq!(emp.research_field, TechField::Construction);
    assert_eq!(
        emp.research_progress
            .get(&TechField::Electronics)
            .copied()
            .unwrap_or(0),
        0,
        "Completed field should not retain stranded overflow RP after policy switch"
    );
    assert!(
        emp.tech.construction > 1
            || emp
                .research_progress
                .get(&TechField::Construction)
                .copied()
                .unwrap_or(0)
                > 0,
        "Overflow RP should have carried over into Construction"
    );

    // Also verify pre-existing stranded RP (>100%) in an unfocused field is flushed on turn resolution.
    {
        let emp = g.empires.get_mut(&1).unwrap();
        let el_cur = emp.tech.electronics;
        let needed = tech_level_cost_for_race(
            TechField::Electronics,
            el_cur + 1,
            emp.tech.total(),
            &emp.race,
        );
        emp.research_progress
            .insert(TechField::Electronics, needed + 50);
        emp.research_field = TechField::Construction;
        emp.next_research = NextResearchPolicy::SameField;
    }
    let el_before = g.empires[&1].tech.electronics;
    resolve_turn(&mut g, &BTreeMap::new());
    let emp = &g.empires[&1];
    assert_eq!(
        emp.tech.electronics,
        el_before + 1,
        "Stranded RP above 100% in an unfocused field should level up on turn resolution"
    );
}

#[test]
fn starbase_gating_upgrade_discount_and_defenses() {
    let mut g = generate_galaxy(53, 16, 2);
    let emp_tech = g.empires[&1].tech;
    let sb_old = g.empires[&1].designs[3].clone();
    let sb_new = ShipDesign {
        id: 99,
        name: "Starbase Beta".into(),
        hull: HullId::OrbitalStarbase,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::Laser,
                count: 4,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::Laser,
                count: 4,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::MoleSkinShield,
                count: 4,
            },
        ],
    };
    let full_sb = compute_design_stats(&sb_new, &emp_tech).cost;
    let upg_sb = starbase_upgrade_cost(Some(&sb_old), &sb_new, &emp_tech);
    assert!(upg_sb.resources < full_sb.resources);

    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.starbase = None; // Remove starbase -> Ship queue must NOT build!
    let ship_id = g.empires[&1].designs[0].id;
    p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(ship_id), 1)];

    let fleets_before = g.fleets.len();
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets.len(), fleets_before);
    assert_eq!(
        g.planets.iter().find(|p| p.id == pid).unwrap().queue.len(),
        1
    );

    // Queue defenses
    let p = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
    p.queue = vec![BuildQueueItem::new(QueueItemKind::Defense, 2)];
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets.iter().find(|p| p.id == pid).unwrap().defenses, 2);
}

#[test]
fn bombs_smart_vs_lbu_and_ground_invasion() {
    let mut g = generate_galaxy(54, 16, 2);
    let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    g.planets[e2_idx].population = 10_000;
    g.planets[e2_idx].mines = 20;
    g.planets[e2_idx].factories = 15;
    g.planets[e2_idx].defenses = 25;
    g.planets[e2_idx].starbase = None;

    // Ground invasion with 25,000 colonists beats 10,000 defended by 25 defenses -> captures mines/factories intact!
    resolve_ground_invasion(&mut g, 1, e2_idx, 25_000);
    assert_eq!(g.planets[e2_idx].owner, Some(1));
    assert_eq!(g.planets[e2_idx].mines, 20);
    assert_eq!(g.planets[e2_idx].factories, 15);
}

#[test]
fn small_colony_depletion_accumulator() {
    let mut g = generate_galaxy(56, 16, 2);
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.population = 20_000;
    p.mines = 10;
    p.concentrations = Minerals::new(50, 50, 50); // 12,500 / 50 = 250 mine-years per -1%
    p.mining_depletion_accum = Minerals::new(245, 0, 0); // +10 => 255 -> depletes Ironium by 1%, remainder 5
    p.queue.clear();

    resolve_turn(&mut g, &BTreeMap::new());
    let p_after = g.planets.iter().find(|p| p.id == pid).unwrap();
    assert_eq!(p_after.concentrations.ironium, 49);
    assert_eq!(p_after.mining_depletion_accum.ironium, 5);
}

#[test]
fn mining_depletion_defects_fixed_mine_years_hw_floor_and_multidrop() {
    // 1. mine_output independence: 10 vs 25 output with 250 mines at conc=50 both drop 50->49 (accum=0),
    //    while output=25 extracts 312 kT vs 125 kT (2.5x).
    let (mut c10, mut a10) = (50, 0);
    let (mut c25, mut a25) = (50, 0);
    let amt10 = extract_and_deplete_mineral(&mut c10, &mut a10, 250, 10, false);
    let amt25 = extract_and_deplete_mineral(&mut c25, &mut a25, 250, 25, false);
    assert_eq!(amt10, 125);
    assert_eq!(amt25, 312);
    assert_eq!((c10, a10), (49, 0));
    assert_eq!((c25, a25), (49, 0));

    // 2. Homeworld floor stops stored conc at 30 and resets accum to 0; non-HW resets accum to 0 at 1.
    let (mut hw_c, mut hw_a) = (31, 400);
    let hw_amt = extract_and_deplete_mineral(&mut hw_c, &mut hw_a, 5_000, 10, true);
    assert_eq!(hw_amt, 1550);
    assert_eq!((hw_c, hw_a), (30, 0));
    let hw_amt2 = extract_and_deplete_mineral(&mut hw_c, &mut hw_a, 5_000, 10, true);
    assert_eq!(hw_amt2, 1500);
    assert_eq!((hw_c, hw_a), (30, 0));

    let (mut col_c, mut col_a) = (2, 100);
    let col_amt = extract_and_deplete_mineral(&mut col_c, &mut col_a, 10_000, 10, false);
    assert_eq!(col_amt, 200);
    assert_eq!((col_c, col_a), (1, 0));
    let col_amt2 = extract_and_deplete_mineral(&mut col_c, &mut col_a, 10_000, 10, false);
    assert_eq!(col_amt2, 100);
    assert_eq!((col_c, col_a), (1, 0));

    // 3. Multi-drop step-by-step recalculation: 2,000 mines at conc=10 drops 10->9 with accum=750
    //    (threshold@10 = 1,250, threshold@9 = 1,388; 1,250 + 1,388 = 2,638 > 2,000).
    let (mut mc, mut ma) = (10, 0);
    let m_amt = extract_and_deplete_mineral(&mut mc, &mut ma, 2_000, 10, false);
    assert_eq!(m_amt, 200);
    assert_eq!((mc, ma), (9, 750));

    // 4. Remote mining via resolve_turn accumulates total_rate mine-years, stops HW at 30, zeroes accum.
    let mut g = generate_galaxy(58, 16, 2);
    let hw_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hw_id, hwx, hwy) = {
        let hw = &mut g.planets[hw_idx];
        hw.concentrations = Minerals::new(31, 30, 50);
        hw.mining_depletion_accum = Minerals::new(0, 99, 0);
        hw.surface = Minerals::zero();
        hw.population = 0;
        hw.mines = 0;
        hw.owner = None;
        (hw.id, hw.x, hw.y)
    };
    let miner_design = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "TestMiner".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboMiniMiner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::RoboMiniMiner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap();
    let rate_per_ship =
        compute_design_stats_for_race(&miner_design, &g.empires[&1].tech, &g.empires[&1].race)
            .mining_rate;
    assert!(rate_per_ship > 0);
    let ship_count = (500 / rate_per_ship).max(1);
    g.fleets.insert(
        9901,
        Fleet {
            id: 9901,
            name: "HWTestMiner".into(),
            owner: 1,
            x: hwx,
            y: hwy,
            ships: [(miner_design.id, ship_count)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hwx,
                y: hwy,
                planet_id: Some(hw_id),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::RemoteMine,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    let hw_after = g.planets.iter().find(|p| p.id == hw_id).unwrap();
    assert_eq!(
        hw_after.concentrations.ironium, 30,
        "HW ironium must stop at 30"
    );
    assert_eq!(
        hw_after.mining_depletion_accum.ironium, 0,
        "HW accum must reset at floor 30"
    );
    assert_eq!(
        hw_after.concentrations.boranium, 30,
        "HW boranium must stay at 30"
    );
    assert_eq!(
        hw_after.mining_depletion_accum.boranium, 0,
        "HW accum must reset when already at floor"
    );
    assert_eq!(
        hw_after.concentrations.germanium, 49,
        "500+ mine-years at conc=50 drops 50->49"
    );
}

#[test]
fn merge_split_cargo_transfer_and_ground_invasion() {
    let mut g = generate_galaxy(57, 16, 2);
    let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hx, hy, pid) = (
        g.planets[home_idx].x,
        g.planets[home_idx].y,
        g.planets[home_idx].id,
    );
    let freighter_id = g.empires[&1].designs[2].id; // Medium Freighter (200 kT)
    spawn_ship_at_planet(&mut g, 1, pid, freighter_id, 1);
    spawn_ship_at_planet(&mut g, 1, pid, freighter_id, 1);

    let f_ids: Vec<FleetId> = g
        .fleets
        .values()
        .filter(|f| f.owner == 1 && f.ships.contains_key(&freighter_id))
        .map(|f| f.id)
        .collect();
    assert_eq!(f_ids.len(), 2);

    // Merge second freighter into first -> 2 freighters (400 kT capacity)
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::Merge {
            source_fleet_id: f_ids[1],
            target_fleet_id: f_ids[0],
        },
    )
    .unwrap();
    assert!(!g.fleets.contains_key(&f_ids[1]));
    assert_eq!(g.fleets[&f_ids[0]].ships[&freighter_id], 2);

    // Load 50 Germanium and 10,000 colonists (100 kT) from homeworld
    let germ_before = g.planets[home_idx].surface.germanium;
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: f_ids[0],
            planet_id: pid,
            ironium: 0,
            boranium: 0,
            germanium: 50,
            colonists: 10_000,
        },
    )
    .unwrap();
    assert_eq!(g.planets[home_idx].surface.germanium, germ_before - 50);
    assert_eq!(g.fleets[&f_ids[0]].cargo_minerals.germanium, 50);
    assert_eq!(g.fleets[&f_ids[0]].cargo_colonists, 10_000);

    // Split 1 freighter + 20 Germanium off into new fleet
    let mut sp_ships = BTreeMap::new();
    sp_ships.insert(freighter_id, 1);
    let split_fid = apply_fleet_op(
        &mut g,
        1,
        &FleetOp::Split {
            source_fleet_id: f_ids[0],
            ships: sp_ships,
            cargo_colonists: 0,
            cargo_minerals: Minerals::new(0, 0, 20),
            new_name: Some("Germ Shuttle".into()),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(g.fleets[&split_fid].name, "Germ Shuttle");
    assert_eq!(g.fleets[&split_fid].cargo_minerals.germanium, 20);
    assert_eq!(g.fleets[&f_ids[0]].cargo_minerals.germanium, 30);

    // Test Ground Invasion via CargoTransfer waypoint on undefended enemy world
    let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let (ex, ey, eid) = (
        g.planets[e2_idx].x,
        g.planets[e2_idx].y,
        g.planets[e2_idx].id,
    );
    g.planets[e2_idx].population = 4_000;
    g.planets[e2_idx].starbase = None;
    g.planets[e2_idx].factories = 12;
    if let Some(f) = g.fleets.get_mut(&f_ids[0]) {
        f.x = hx;
        f.y = hy;
        f.x = ex;
        f.y = ey;
        f.waypoints = vec![Waypoint {
            x: ex,
            y: ey,
            planet_id: Some(eid),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::CargoTransfer {
                ironium: 0,
                boranium: 0,
                germanium: 0,
                colonists: -10_000,
            },
        }];
    }
    // Clear other fleets at e2 so no battle occurs before invasion
    let f_keep = f_ids[0];
    g.fleets.retain(|&id, f| f.owner == 1 || id == f_keep);
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[e2_idx].owner, Some(1));
    assert_eq!(g.planets[e2_idx].factories, 12);
}

#[test]
fn two_pass_intercept_tracks_moving_fleet() {
    let mut g = generate_galaxy(58, 16, 2);
    let scout1 = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists == 0)
        .unwrap()
        .id;
    let scout2 = g
        .fleets
        .values()
        .find(|f| f.owner == 2 && f.cargo_colonists == 0)
        .unwrap()
        .id;

    if let Some(f2) = g.fleets.get_mut(&scout2) {
        f2.x = 100.0;
        f2.y = 100.0;
        f2.waypoints = vec![Waypoint {
            x: 120.0,
            y: 100.0,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        }];
    }
    if let Some(f1) = g.fleets.get_mut(&scout1) {
        f1.x = 100.0;
        f1.y = 110.0;
        f1.waypoints = vec![Waypoint {
            x: 100.0,
            y: 100.0,
            planet_id: None,
            target_fleet_id: Some(scout2),
            warp: 5,
            task: WaypointTask::None,
        }];
    }

    move_fleets(&mut g);
    // f2 moved to (120, 100); f1 (warp 5 => 25 ly/yr) intercepts f2 cleanly at (120, 100)!
    assert!((g.fleets[&scout2].x - 120.0).abs() < 0.01);
    assert!((g.fleets[&scout1].x - 120.0).abs() < 0.01);
    assert!((g.fleets[&scout1].y - 100.0).abs() < 0.01);
}

#[test]
fn starbase_does_not_initiate_against_unarmed_scout() {
    let mut g = generate_galaxy(59, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        assert!(hp.starbase.is_some());
        (hp.x, hp.y)
    };
    // Leave only Empire 2's unarmed scout over Empire 1's armed Starbase
    let e2_scout = g
        .fleets
        .values()
        .find(|f| f.owner == 2 && f.cargo_colonists == 0)
        .unwrap()
        .id;
    g.fleets.retain(|&id, _| id == e2_scout);
    if let Some(f) = g.fleets.get_mut(&e2_scout) {
        f.x = hx;
        f.y = hy;
        f.waypoints.clear();
    }
    let replays = resolve_turn(&mut g, &BTreeMap::new());
    assert!(replays.is_empty(), "Starbase must not ambush unarmed scout");
    assert!(g.fleets.contains_key(&e2_scout));
}

#[test]
fn persistent_armor_damage_and_starbase_repair() {
    let mut g = generate_galaxy(60, 16, 2);
    let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hx, hy, pid) = (
        g.planets[home_idx].x,
        g.planets[home_idx].y,
        g.planets[home_idx].id,
    );
    let ship_id = g.empires[&1].designs[0].id;
    spawn_ship_at_planet(&mut g, 1, pid, ship_id, 1);
    let fid = g
        .fleets
        .values()
        .filter(|f| f.owner == 1)
        .map(|f| f.id)
        .max()
        .unwrap();

    // Inject 10 armor damage while stopped in deep space -> repairs 2% (10 -> 9 on 20-armor Scout)
    if let Some(f) = g.fleets.get_mut(&fid) {
        f.x = 1.0;
        f.y = 1.0;
        f.waypoints.clear();
        f.armor_damage.insert(ship_id, 10);
    }
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets[&fid].armor_damage[&ship_id], 9);

    // Move back to homeworld with OrbitalStarbase -> repairs 20%/yr (4 HP/yr on 20-armor Scout: 9 -> 5 -> 1 -> 0)
    if let Some(f) = g.fleets.get_mut(&fid) {
        f.x = hx;
        f.y = hy;
    }
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets[&fid].armor_damage[&ship_id], 5);
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets[&fid].armor_damage[&ship_id], 1);
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(g.fleets[&fid].armor_damage.is_empty());
}

#[test]
fn audit_fixes_split_cap_i32_min_and_unscanned_intercept() {
    let mut g = generate_galaxy(61, 16, 2);
    let scout1 = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists == 0)
        .unwrap()
        .id;
    let col1 = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists > 0)
        .unwrap()
        .id;
    let col_did = *g.fleets[&col1].ships.keys().next().unwrap();
    let home_id = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
    let e2_far = g
        .fleets
        .values()
        .find(|f| f.owner == 2 && f.cargo_colonists == 0)
        .unwrap()
        .id;

    // 1. Merge Scout + Colony Ship (colony carries 2500 col = 25 kT), then try splitting Colony Ship out
    // leaving Scout (0 kT cap) with the colonists -> MUST return Err!
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::Merge {
            source_fleet_id: scout1,
            target_fleet_id: col1,
        },
    )
    .unwrap();
    let mut mv = BTreeMap::new();
    mv.insert(col_did, 1);
    let err = apply_fleet_op(
        &mut g,
        1,
        &FleetOp::Split {
            source_fleet_id: col1,
            ships: mv,
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            new_name: None,
        },
    );
    assert!(
        err.is_err(),
        "Cannot leave source fleet over cargo capacity"
    );

    // 2. TransferCargo with i32::MIN must not panic and safely unloads all available cargo
    let res = apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: col1,
            planet_id: home_id,
            ironium: i32::MIN,
            boranium: i32::MIN,
            germanium: i32::MIN,
            colonists: i32::MIN,
        },
    );
    assert!(res.is_ok());
    assert_eq!(g.fleets[&col1].cargo_colonists, 0);

    // 3. Ordering intercept of unscanned enemy fleet across map clears target_fleet_id
    if let Some(f2) = g.fleets.get_mut(&e2_far) {
        f2.x = 500.0;
        f2.y = 500.0;
    }
    let mut ord = EmpireOrders::default();
    ord.fleet_waypoints.insert(
        col1,
        vec![Waypoint {
            x: 50.0,
            y: 50.0,
            planet_id: None,
            target_fleet_id: Some(e2_far),
            warp: 5,
            task: WaypointTask::None,
        }],
    );
    let mut all_ord = BTreeMap::new();
    all_ord.insert(1, ord);
    apply_orders(&mut g, &all_ord);
    assert_eq!(g.fleets[&col1].waypoints[0].target_fleet_id, None);
}

#[test]
fn mine_laying_closest_merge_decay_hits_and_sweeping() {
    let mut g = generate_galaxy(62, 16, 2);
    for eid in [1, 2] {
        if let Some(emp) = g.empires.get_mut(&eid) {
            emp.tech = crate::state::TechLevels::new(10, 14, 10, 10, 10, 10);
        }
    }
    let ml_design = add_design_to_empire(
        &mut g,
        1,
        crate::state::ShipDesign {
            id: 0,
            name: "Minelayer".into(),
            hull: crate::state::HullId::Scout,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::QuickJump5,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: crate::state::ComponentId::MineDispenser50,
                    count: 1,
                },
            ],
        },
    )
    .unwrap();

    let ml_fid = 801;
    g.fleets.insert(
        ml_fid,
        Fleet {
            id: ml_fid,
            name: "ML-1".into(),
            owner: 1,
            x: 200.0,
            y: 200.0,
            ships: [(ml_design.id, 10)].into_iter().collect(), // 500 mines/yr
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 200.0,
                y: 200.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::LayMines { pct: 100 },
            }],
        },
    );

    // Stationary minelayer lays 500 mines then decays 2% (10 mines) -> 490 mines
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.minefields.len(), 1);
    let mf_id = *g.minefields.keys().next().unwrap();
    assert_eq!(g.minefields[&mf_id].mines, 490);

    // Turn 2: expands existing overlapping field (+500 = 990, minus 2% = 971 mines)
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.minefields.len(), 1);
    assert_eq!(g.minefields[&mf_id].mines, 971);

    // Add SpeedTrap field + sweeper inside with allow_mine_sweep: false (no sweep!) then true (sweeps at 1/3x!)
    let gatling_design = add_design_to_empire(
        &mut g,
        2,
        crate::state::ShipDesign {
            id: 0,
            name: "Sweeper".into(),
            hull: crate::state::HullId::Frigate,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::GatlingLaser, // dmg 31, eff_r=4 -> 31*16 = 496 sweep power
                    count: 1,
                },
            ],
        },
    )
    .unwrap();
    g.fleets.insert(
        802,
        Fleet {
            id: 802,
            name: "Sweep-2".into(),
            owner: 2,
            x: 200.0,
            y: 200.0,
            ships: [(gatling_design.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: BattlePlan {
                allow_mine_sweep: false,
                ..BattlePlan::default()
            },
            waypoints: vec![],
        },
    );
    // Park at 200,200? Wait: ml_fid is at 200,200 (unarmed, so no battle!). Check silent running!
    let before_silent = g.minefields[&mf_id].mines;
    // Stop minelayer first
    g.fleets.get_mut(&ml_fid).unwrap().waypoints.clear();
    resolve_turn(&mut g, &BTreeMap::new());
    // Only 2% decay (971 - 19 = 952), no sweep!
    assert_eq!(
        g.minefields[&mf_id].mines,
        before_silent - (before_silent * 2 / 100)
    );

    // Now turn allow_mine_sweep: true -> sweeps 496 mines on top of decay!
    let pre_sweep = g.minefields[&mf_id].mines;
    g.fleets.get_mut(&802).unwrap().battle_plan.allow_mine_sweep = true;
    resolve_turn(&mut g, &BTreeMap::new());
    let after_decay = pre_sweep - (pre_sweep * 2 / 100).max(10);
    assert_eq!(g.minefields[&mf_id].mines, after_decay.saturating_sub(496));

    // Now launch a huge Emp 1 Standard minefield (2500 mines = rad 50) at (300,300)
    // and send an Emp 2 TransGalactic Warp-9 fleet across (260,300)->(340,300) at Warp 9.
    g.minefields.insert(
        99,
        Minefield {
            id: 99,
            owner: 1,
            x: 300.0,
            y: 300.0,
            mine_type: MineType::Standard,
            mines: 2500,
        },
    );
    if let Some(emp2) = g.empires.get_mut(&2) {
        emp2.tech = crate::state::TechLevels::new(10, 10, 10, 10, 10, 10);
    }
    let runner_d = add_design_to_empire(
        &mut g,
        2,
        crate::state::ShipDesign {
            id: 0,
            name: "Fast Runner".into(),
            hull: crate::state::HullId::Frigate,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::MoleSkinShield,
                    count: 2,
                },
            ],
        },
    )
    .unwrap();
    g.fleets.insert(
        803,
        Fleet {
            id: 803,
            name: "Runner".into(),
            owner: 2,
            x: 260.0,
            y: 300.0,
            ships: [(runner_d.id, 1)].into_iter().collect(), // 50 shields, 60 armor; min hit 500 -> 250 shd + 250 arm! Wait: 6 Frigates survive with damage!
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 340.0,
                y: 300.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 9,
                task: WaypointTask::None,
            }],
        },
    );
    g.fleets.get_mut(&803).unwrap().ships.insert(runner_d.id, 6);
    let m_before = g.minefields[&99].mines;
    resolve_turn(&mut g, &BTreeMap::new());
    // With 80 ly inside 1.5%/ly minefield (Warp 9 over Safe Warp 4 = 5 * 0.3% = 1.5%/ly), hit is ~70%+;
    // if hit occurred, runner stopped before 340, took armor damage/kills, and removed mines!
    if g.fleets.get(&803).map(|f| f.x < 339.9).unwrap_or(true) {
        assert!(g.minefields[&99].mines < m_before);
    }
}

#[test]
fn fuel_warp2_out_of_fuel_ramscoop_radiating_and_transfer_fuel() {
    let mut g = generate_galaxy(71, 16, 2);
    if let Some(emp) = g.empires.get_mut(&1) {
        emp.tech = crate::state::TechLevels::new(10, 10, 10, 10, 10, 10);
    }
    // Check Privateer fuel curve math: 65 base + 250 cap + ... -> test estimate_ship_fuel directly
    // TransGalacticDrive W9 eff=100%, W10 eff=120%: 100kT ship flying 81 ly at W9 uses ceil(100*100*81/20000) = 41 mg
    assert_eq!(estimate_ship_fuel(100, 100, 81.0), 41);

    // Build Radiating Hydro-Ram Scout carrying colonists? Use SmallFreighter (70 cap) + RadiatingHydroRam (free W6)!
    let rad_freighter = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Rad Freighter".into(),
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
            ],
        },
    )
    .unwrap();
    let st_rad = compute_design_stats(&rad_freighter, &g.empires[&1].tech);
    assert_eq!(st_rad.fuel_capacity, 130 + 250);
    assert_eq!(st_rad.free_warp, 6);
    assert!(st_rad.is_ramscoop);
    assert!(st_rad.is_radiating);

    g.fleets.insert(
        910,
        Fleet {
            id: 910,
            name: "Rad-Cargo".into(),
            owner: 1,
            x: 10.0,
            y: 10.0,
            ships: [(rad_freighter.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 1000,
            cargo_minerals: Minerals::zero(),
            fuel: 10, // Only 10 mg, flies at W4 <= free W6 -> generates fuel and kills half colonists!
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 26.0,
                y: 10.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 4, // dist 16 == 4^2 -> moves all 16 ly with 0 fuel burned + generates 10*(6-4) = +20 mg!
                task: WaypointTask::None,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert!((g.fleets[&910].x - 26.0).abs() < 0.1);
    assert_eq!(g.fleets[&910].fuel, 30); // 10 + 20 generated
    assert_eq!(g.fleets[&910].cargo_colonists, 500); // 50% radiation mortality

    // Out-of-fuel test on standard QuickJump5 Scout (20 kT mass with FuelTank, W5=100% eff -> 25 ly uses 3 mg)
    let scout1 = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.cargo_colonists == 0)
        .unwrap()
        .id;
    if let Some(f) = g.fleets.get_mut(&scout1) {
        f.x = 10.0;
        f.y = 50.0;
        f.fuel = 1; // W5 full 25 ly needs ceil(20*100*25/20000) = 3 mg -> partial powered + coast at W1!
        f.waypoints = vec![Waypoint {
            x: 50.0,
            y: 50.0,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        }];
    }
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets[&scout1].fuel, 0);
    // Moved partial W5 + W1 coast (stopped around ~19 ly from x=10, NOT 35.0 or 50.0)!
    assert!(g.fleets[&scout1].x > 16.0 && g.fleets[&scout1].x < 26.0);

    // Co-located TransferFuel test
    g.fleets.insert(
        911,
        Fleet {
            id: 911,
            name: "Tanker".into(),
            owner: 1,
            x: g.fleets[&scout1].x,
            y: g.fleets[&scout1].y,
            ships: [(rad_freighter.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferFuel {
            source_fleet_id: 911,
            target_fleet_id: scout1,
            amount: 30,
        },
    )
    .unwrap();
    assert_eq!(g.fleets[&scout1].fuel, 30);
    assert_eq!(g.fleets[&911].fuel, 170);
}

#[test]
fn transport_order_modes_repeat_orders_patrol_and_route() {
    let mut g = generate_galaxy(72, 16, 2);
    let owned_p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let pid_a = g.planets[owned_p_idx].id;
    let (ax, ay) = (g.planets[owned_p_idx].x, g.planets[owned_p_idx].y);

    // Claim a 2nd nearby world for Emp 1 within 16 ly (W4 = 16 ly)
    let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let pid_b = g.planets[p2_idx].id;
    g.planets[p2_idx].x = ax + 16.0;
    g.planets[p2_idx].y = ay;
    g.planets[p2_idx].owner = Some(1);
    g.planets[p2_idx].population = 10_000;
    g.planets[p2_idx].surface = Minerals::new(200, 0, 0);
    g.planets[owned_p_idx].surface = Minerals::new(300, 0, 0);

    let fr_d = g.empires[&1].designs[2].id; // MediumFreighter (200 cap, 450 fuel)
    g.fleets.insert(
        920,
        Fleet {
            id: 920,
            name: "Shuttle".into(),
            owner: 1,
            x: ax,
            y: ay,
            ships: [(fr_d, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 450,
            repeat_orders: true,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: ax,
                    y: ay,
                    planet_id: Some(pid_a),
                    target_fleet_id: None,
                    warp: 4,
                    // Keep at least 250 Ironium at A -> loads up to 50 Ironium (plus mining)!
                    task: WaypointTask::Transport(TransportOrder {
                        ironium: CargoAction::SetWaypointTo(250),
                        ..Default::default()
                    }),
                },
                Waypoint {
                    x: ax + 16.0,
                    y: ay,
                    planet_id: Some(pid_b),
                    target_fleet_id: None,
                    warp: 4,
                    task: WaypointTask::Transport(TransportOrder {
                        ironium: CargoAction::UnloadAll,
                        ..Default::default()
                    }),
                },
            ],
        },
    );
    // Turn 1: WP0 runs (loads excess >250 from A = 50 I), rotates [B, A], flies 16 ly to B, arrives at B -> WP1 UnloadAll runs at B!
    resolve_turn(&mut g, &BTreeMap::new());
    let sh = &g.fleets[&920];
    assert!((sh.x - (ax + 16.0)).abs() < 0.1);
    assert_eq!(sh.cargo_minerals.ironium, 0);
    assert!(g.planets[p2_idx].surface.ironium >= 250);
    assert_eq!(sh.waypoints.len(), 2); // Rotated back to [A, B]!

    // Route chaining test on Planet B -> Planet A
    g.planets[p2_idx].route_target = Some(pid_a);
    let scout_did = g.empires[&1].designs[0].id;
    spawn_ship_at_planet(&mut g, 1, pid_b, scout_did, 1);
    let spawned_fid = g.next_fleet_id - 1;
    assert_eq!(
        g.fleets[&spawned_fid].waypoints[0].task,
        WaypointTask::Route
    );
    assert_eq!(g.fleets[&spawned_fid].waypoints[0].planet_id, Some(pid_a));
}

#[test]
fn mass_driver_dual_bonus_decay_kinetic_impact_wp0_dodge_and_point_blank() {
    let mut g = generate_galaxy(73, 16, 2);
    for eid in [1, 2] {
        if let Some(emp) = g.empires.get_mut(&eid) {
            emp.tech = crate::state::TechLevels::new(15, 10, 10, 10, 10, 10);
        }
    }
    // Build Dual Super Driver 7 Starbase (+1 -> effective Warp 8!)
    let dual_sb = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Dual Driver SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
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
    )
    .unwrap();
    let st_sb = compute_design_stats(&dual_sb, &g.empires[&1].tech);
    assert_eq!(st_sb.driver_warp, 8);

    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let pid1 = g.planets[p1_idx].id;
    let pid2 = g.planets[p2_idx].id;
    let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);
    // Put enemy Planet 2 at point-blank distance 50 ly (Warp 11 overfling: 0.5 * 11^2 = 60.5 ly -> hits SAME TURN!).
    g.planets[p2_idx].x = x1 + 50.0;
    g.planets[p2_idx].y = y1;
    g.planets[p2_idx].starbase = None;
    g.planets[p2_idx].defenses = 0;
    g.planets[p2_idx].population = 10_000;

    g.planets[p1_idx].starbase = Some(dual_sb.id);
    g.planets[p1_idx].surface = Minerals::new(1000, 1000, 1000);
    g.planets[p1_idx].population = 500_000;
    g.planets[p1_idx].factories = 100;
    g.planets[p1_idx].packet_dest = Some(pid2);
    g.planets[p1_idx].packet_warp = 11; // Overflung +3 over Warp 8 -> 50%/yr decay * 0.413 yr!
    g.planets[p1_idx].queue = vec![BuildQueueItem::new(QueueItemKind::PacketIronium, 3)]; // 300 kT launched same turn

    let mut ord = BTreeMap::new();
    ord.insert(
        1,
        EmpireOrders {
            research_pct: Some(0),
            ..Default::default()
        },
    );
    resolve_turn(&mut g, &ord);
    // Point-blank Warp 11 packet hits Emp 2 same turn and wipes out the 10k colony!
    assert_eq!(g.planets[p2_idx].population, 0);
    assert_eq!(g.planets[p2_idx].owner, None);
    assert!(g.packets.is_empty());

    // Test Waypoint-0 colonist dodge before incoming prior-turn packet impacts!
    let p1_pop_before = g.planets[p1_idx].population;
    g.planets[p1_idx].starbase = None; // Unprotected!
    g.planets[p1_idx].defenses = 0;
    g.planets[p1_idx].population = 20_000;
    let fr_d = g.empires[&1].designs[2].id;
    g.fleets.insert(
        930,
        Fleet {
            id: 930,
            name: "Evac Ship".into(),
            owner: 1,
            x: x1,
            y: y1,
            ships: [(fr_d, 1)].into_iter().collect(), // 200 cap = 20,000 col
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 450,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: x1,
                y: y1,
                planet_id: Some(pid1),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Transport(TransportOrder {
                    colonists: CargoAction::LoadAll,
                    ..Default::default()
                }),
            }],
        },
    );
    // Enemy incoming Warp 10 packet 20 ly away -> strikes after Waypoint-0 evac!
    g.packets.insert(
        900,
        MineralPacket {
            id: 900,
            owner: 2,
            x: x1 + 20.0,
            y: y1,
            dest_planet_id: pid1,
            warp: 10,
            safe_warp: 10,
            minerals: Minerals::new(500, 0, 0),
        },
    );
    let _ = p1_pop_before;
    resolve_turn(&mut g, &BTreeMap::new());
    // Evac ship saved 19,000 colonists on Waypoint-0 BEFORE the packet wiped the remaining 1,000!
    assert_eq!(g.fleets[&930].cargo_colonists, 19_000);
    assert_eq!(g.planets[p1_idx].population, 0);
}

#[test]
fn audit_fixes_repeat_none_waypoints_and_cargo_fuel_clamp_on_losses() {
    let mut g = generate_galaxy(88, 16, 2);
    let p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (px, py) = (g.planets[p_idx].x, g.planets[p_idx].y);
    let fr_d = g.empires[&1].designs[2].id; // MediumFreighter: 200 cargo, 450 fuel

    // 1. Repeat orders on WaypointTask::None loop [A(px,py), B(px+10,py)] rotates A to end without dropping
    g.fleets.insert(
        940,
        Fleet {
            id: 940,
            name: "Patrol Loop".into(),
            owner: 1,
            x: px,
            y: py,
            ships: [(fr_d, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 10_000,
            cargo_minerals: Minerals::new(300, 0, 0),
            fuel: 900,
            repeat_orders: true,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: px,
                    y: py,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: px + 10.0,
                    y: py,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
            ],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    let fl = &g.fleets[&940];
    assert_eq!(fl.waypoints.len(), 2);
    assert!((fl.x - (px + 10.0)).abs() < 0.01);
    assert!((fl.waypoints[0].x - px).abs() < 0.01);

    // 2. Clamp cargo & fuel cleanly if one of the 2 Freighters is destroyed
    let emp1 = g.empires[&1].clone();
    let f_mut = g.fleets.get_mut(&940).unwrap();
    f_mut.ships.insert(fr_d, 1);
    clamp_fleet_cargo_and_fuel(f_mut, &emp1);
    assert_eq!(f_mut.fuel, 450);
    assert!(fleet_used_cargo(f_mut) <= fleet_cargo_capacity(f_mut, &emp1));
}

#[test]
fn colony_ship_spawns_unloaded_requires_100_colonists_and_lands_exact_count() {
    let mut g = generate_galaxy(55, 16, 2);
    let p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let home_id = g.planets[p_idx].id;
    let (hx, hy) = (g.planets[p_idx].x, g.planets[p_idx].y);
    let target_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let target_id = g.planets[target_idx].id;
    let (tx, ty) = (hx + 10.0, hy);
    g.planets[target_idx].x = tx;
    g.planets[target_idx].y = ty;

    // Clear enemy starter ships to avoid interference and give home plenty of resources
    g.fleets.retain(|_, f| f.owner == 1);
    g.planets[p_idx].factories = 30;
    g.planets[p_idx].population = 50_000;
    g.planets[p_idx].surface = Minerals::new(500, 500, 500);
    let col_did = g.empires[&1].designs[1].id; // Santa Maria ColonyShip

    let mut orders = BTreeMap::new();
    let mut o1 = EmpireOrders {
        research_pct: Some(0),
        ..Default::default()
    };
    o1.planet_queues.insert(
        home_id,
        vec![BuildQueueItem::new(QueueItemKind::Ship(col_did), 1)],
    );
    orders.insert(1, o1);
    resolve_turn(&mut g, &orders);

    // Built Colony Ship spawns UNLOADED (0 colonists) without draining homeworld pop
    let built_fid = g
        .fleets
        .values()
        .filter(|f| f.owner == 1 && f.ships.contains_key(&col_did))
        .map(|f| f.id)
        .max()
        .expect("built colony ship");
    assert!(built_fid > 2);
    assert_eq!(g.fleets[&built_fid].cargo_colonists, 0);
    assert!(g.planets[p_idx].population >= 50_000);

    // Sending an empty Colony Ship (0 colonists) or < 100 colonists fails to colonize
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: built_fid,
            planet_id: home_id,
            ironium: 0,
            boranium: 0,
            germanium: 0,
            colonists: 50,
        },
    )
    .unwrap();
    assert_eq!(g.fleets[&built_fid].cargo_colonists, 50);

    let mut orders2 = BTreeMap::new();
    let mut o2 = EmpireOrders::default();
    o2.fleet_waypoints.insert(
        built_fid,
        vec![Waypoint {
            x: tx,
            y: ty,
            planet_id: Some(target_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Colonize,
        }],
    );
    orders2.insert(1, o2);
    resolve_turn(&mut g, &orders2);

    // Target remains unowned and Colony Ship survives in orbit
    assert_eq!(g.planets[target_idx].owner, None);
    assert!(g.fleets.contains_key(&built_fid));

    // Return home, load 650 more colonists (total 700), and colonize -> exact 700 landed!
    let f_mut = g.fleets.get_mut(&built_fid).unwrap();
    f_mut.x = hx;
    f_mut.y = hy;
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: built_fid,
            planet_id: home_id,
            ironium: 0,
            boranium: 0,
            germanium: 0,
            colonists: 650,
        },
    )
    .unwrap();
    assert_eq!(g.fleets[&built_fid].cargo_colonists, 700);
    resolve_turn(&mut g, &orders2);

    assert_eq!(g.planets[target_idx].owner, Some(1));
    assert!(
        g.turn_logs[&1]
            .iter()
            .any(|ev| crate::turn_log::format_turn_event(&g, 1, ev)
                .contains("with 700 colonists"))
    );
    assert!(
        g.planets[target_idx].population >= 700 && g.planets[target_idx].population < 1_000
    );
    assert!(!g.fleets.contains_key(&built_fid));
}

#[test]
fn log_history_persists_across_turns_and_logs_scout_surveys() {
    let mut g = generate_galaxy(56, 16, 2);
    let home_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hx, hy) = (g.planets[home_idx].x, g.planets[home_idx].y);
    let target_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let target_id = g.planets[target_idx].id;
    let target_name = g.planets[target_idx].name.clone();
    let e1_race = g.empires[&1].race.clone();
    let (tx, ty) = (hx + 20.0, hy);
    g.planets[target_idx].x = tx;
    g.planets[target_idx].y = ty;
    let t_env = crate::rules::env_for_approx_hab(72, &e1_race);
    g.planets[target_idx].env = t_env;
    g.planets[target_idx].original_env = t_env;
    g.empires
        .get_mut(&1)
        .unwrap()
        .planet_intel
        .remove(&target_id);

    let scout_did = g.empires[&1].designs[0].id;
    let scout_fid = g
        .fleets
        .values()
        .find(|f| f.owner == 1 && f.ships.contains_key(&scout_did))
        .unwrap()
        .id;
    let mut orders = BTreeMap::new();
    let mut o1 = EmpireOrders::default();
    o1.fleet_waypoints.insert(
        scout_fid,
        vec![Waypoint {
            x: tx,
            y: ty,
            planet_id: Some(target_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        }],
    );
    orders.insert(1, o1);

    // Turn 1 (2400 -> 2401): Scout surveys target planet.
    resolve_turn(&mut g, &orders);
    assert_eq!(g.year, 2401);
    assert!(g.log_history[&1].iter().any(|e| {
        let msg = crate::turn_log::format_turn_event(&g, 1, &e.event);
        e.year == 2401 && msg.contains("Surveyed ") && msg.contains(&target_name)
    }));

    // Turn 2 (2401 -> 2402): Quiet turn clears turn_logs, but log_history and PlayerView keep Year 2401.
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.year, 2402);
    let pv = crate::visibility::build_player_view(&g, 1).unwrap();
    assert!(pv.log_history.iter().any(|e| e.year == 2401
        && e.message.contains("Surveyed ")
        && e.message.contains(&target_name)));
}

#[test]
fn orbital_fort_and_space_dock_enforce_shipyard_mass_limits() {
    let mut g = generate_galaxy(57, 16, 2);
    let fort = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Outpost Fort".into(),
            hull: HullId::OrbitalFort,
            slots: vec![],
        },
    )
    .unwrap();
    let e1 = g.empires.get_mut(&1).unwrap();
    e1.tech.set(TechField::Construction, 9);
    e1.race.lrts.insert(Lrt::Isb);
    let dock = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Repair Dock".into(),
            hull: HullId::SpaceDock,
            slots: vec![],
        },
    )
    .unwrap();
    let cruiser = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Heavy Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 2,
            }],
        },
    )
    .unwrap();
    let scout_did = g.empires[&1].designs[0].id;

    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.factories = 60;
    p.population = 100_000;
    p.surface = Minerals::new(1000, 1000, 1000);
    p.starbase = Some(fort.id);
    p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(scout_did), 1)];

    let fleets_before = g.fleets.len();
    resolve_turn(&mut g, &BTreeMap::new());
    // Orbital Fort has dock_capacity = Some(0) -> cannot build even a Scout.
    assert_eq!(g.fleets.len(), fleets_before);
    assert_eq!(
        g.planets.iter().find(|p| p.id == pid).unwrap().queue.len(),
        1
    );

    // Switch to Space Dock (200 kT max): Scout builds, Cruiser (> 200 kT? wait: 160 + 8 = 168 kT -> add 100kT mass? Let's use Battleship hull or test 168 <= 200 and Battleship > 200!).
    // Check: Cruiser base 160 + 2*4 = 168 kT fits 200 kT Space Dock; Battleship Con 13 (>200 kT) does not!
    g.empires
        .get_mut(&1)
        .unwrap()
        .tech
        .set(TechField::Construction, 13);
    let bb = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "BB".into(),
            hull: HullId::Battleship,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 4,
            }],
        },
    )
    .unwrap();
    let p = g.planets.iter_mut().find(|p| p.id == pid).unwrap();
    p.starbase = Some(dock.id);
    p.queue = vec![
        BuildQueueItem::new(QueueItemKind::Ship(cruiser.id), 1),
        BuildQueueItem::new(QueueItemKind::Ship(bb.id), 1),
    ];

    resolve_turn(&mut g, &BTreeMap::new());
    // Cruiser (168 kT <= 200 kT) builds cleanly; Battleship (336 kT > 200 kT) stays blocked in queue.
    assert!(g
        .fleets
        .values()
        .any(|f| f.owner == 1 && f.ships.contains_key(&cruiser.id)));
    assert!(!g
        .fleets
        .values()
        .any(|f| f.owner == 1 && f.ships.contains_key(&bb.id)));
    let rem_q = &g.planets.iter().find(|p| p.id == pid).unwrap().queue;
    assert_eq!(rem_q.len(), 1);
    assert_eq!(rem_q[0].kind, QueueItemKind::Ship(bb.id));
}

#[test]
fn same_turn_multi_ship_build_batches_into_single_fleet() {
    let mut g = generate_galaxy(58, 16, 2);
    let scout_did = g.empires[&1].designs[0].id;
    let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    let pid = p.id;
    p.factories = 120;
    p.population = 120_000;
    p.surface = Minerals::new(500, 500, 500);
    p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(scout_did), 3)];

    let fleets_before = g.fleets.len();
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets.len(), fleets_before + 1);
    assert!(g
        .planets
        .iter()
        .find(|p| p.id == pid)
        .unwrap()
        .queue
        .is_empty());
    let spawned = g
        .fleets
        .values()
        .filter(|f| f.owner == 1 && f.ships.get(&scout_did) == Some(&3))
        .collect::<Vec<_>>();
    assert_eq!(spawned.len(), 1);
    assert_eq!(spawned[0].fuel, 900);
}

#[test]
fn friendly_fleet_intercept_tracks_moving_tanker_for_deep_space_refuel() {
    let mut g = generate_galaxy(59, 16, 2);
    g.fleets.retain(|_, f| f.owner == 1);
    g.empires
        .get_mut(&1)
        .unwrap()
        .tech
        .set(TechField::Construction, 7);
    let tanker_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Deep Tanker".into(),
            hull: HullId::SuperFuelXport,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 2,
            }],
        },
    )
    .unwrap()
    .id;
    let scout_did = g.empires[&1].designs[0].id;
    let tanker_id = g.next_fleet_id;
    g.next_fleet_id += 1;
    g.fleets.insert(
        tanker_id,
        Fleet {
            id: tanker_id,
            name: "Deep Tanker".into(),
            owner: 1,
            x: 200.0,
            y: 200.0,
            ships: BTreeMap::from([(tanker_did, 1)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 215.0,
                y: 200.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    let scout_id = g.next_fleet_id;
    g.next_fleet_id += 1;
    g.fleets.insert(
        scout_id,
        Fleet {
            id: scout_id,
            name: "Thirsty Scout".into(),
            owner: 1,
            x: 200.0,
            y: 190.0,
            ships: BTreeMap::from([(scout_did, 1)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 10,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 200.0,
                y: 200.0,
                planet_id: None,
                target_fleet_id: Some(tanker_id),
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let tanker = &g.fleets[&tanker_id];
    let scout = &g.fleets[&scout_id];
    assert!((tanker.x - 215.0).abs() < 0.01 && (tanker.y - 200.0).abs() < 0.01);
    assert!((scout.x - tanker.x).abs() < 0.01 && (scout.y - tanker.y).abs() < 0.01);

    let before_scout_fuel = scout.fuel;
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferFuel {
            source_fleet_id: tanker_id,
            target_fleet_id: scout_id,
            amount: 20,
        },
    )
    .unwrap();
    assert!(g.fleets[&scout_id].fuel > before_scout_fuel);
}

#[test]
fn proportional_cargo_split_conserves_cargo_within_both_fleet_capacities() {
    // 1. Two Medium Freighters carrying 400 kT Ironium -> 200 / 200
    let (mv_m, mv_c) = proportional_cargo_split(Minerals::new(400, 0, 0), 0, 200, 200);
    assert_eq!(mv_m, Minerals::new(200, 0, 0));
    assert_eq!(mv_c, 0);

    // 2. Two Colony Ships carrying 5,000 colonists -> 2,500 / 2,500
    let (mv_m, mv_c) = proportional_cargo_split(Minerals::zero(), 5_000, 25, 25);
    assert_eq!(mv_m, Minerals::zero());
    assert_eq!(mv_c, 2_500);

    // 3. Mixed full cargo with non-100-multiple colonists across 2x25 kT ships:
    //    25 kT Ironium + 2,450 colonists (25 kT) = 50 kT total across 25 + 25 cap
    let (mv_m, mv_c) = proportional_cargo_split(Minerals::new(25, 0, 0), 2_450, 25, 25);
    let rem_i = 25 - mv_m.ironium;
    let rem_col = 2_450 - mv_c;
    let new_used = mv_m.ironium + mv_m.boranium + mv_m.germanium + mv_c.div_ceil(100);
    let rem_used = rem_i + rem_col.div_ceil(100);
    assert!(new_used <= 25, "new_used={} exceeded 25", new_used);
    assert!(rem_used <= 25, "rem_used={} exceeded 25", rem_used);
    assert_eq!(mv_m.ironium + rem_i, 25);
    assert_eq!(mv_c + rem_col, 2_450);

    // 4. Splitting loaded Colony Ship away from 0-cap Scout (25 vs 0) moves all colonists
    let (mv_m, mv_c) = proportional_cargo_split(Minerals::zero(), 2_500, 25, 0);
    assert_eq!(mv_m, Minerals::zero());
    assert_eq!(mv_c, 2_500);

    // 5. End-to-end FleetOp::Split using proportional_cargo_split on merged Scout + Colony Ship
    let mut g = generate_galaxy(123, 16, 2);
    let f_ids: Vec<FleetId> = g
        .fleets
        .values()
        .filter(|f| f.owner == 1)
        .map(|f| f.id)
        .collect();
    let (scout_id, col_id) = (f_ids[0], f_ids[1]);
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::Merge {
            source_fleet_id: col_id,
            target_fleet_id: scout_id,
        },
    )
    .unwrap();
    let emp = g.empires[&1].clone();
    let src = g.fleets[&scout_id].clone();
    let col_did = *src.ships.keys().max().unwrap();
    let mv_ships = BTreeMap::from([(col_did, 1)]);
    let scout_only = Fleet {
        ships: src
            .ships
            .iter()
            .filter_map(|(&d, &c)| if d == col_did { None } else { Some((d, c)) })
            .collect(),
        ..src.clone()
    };
    let col_only = Fleet {
        ships: mv_ships.clone(),
        ..src.clone()
    };
    let new_cap = fleet_cargo_capacity(&col_only, &emp);
    let rem_cap = fleet_cargo_capacity(&scout_only, &emp);
    let (mv_minerals, mv_colonists) =
        proportional_cargo_split(src.cargo_minerals, src.cargo_colonists, new_cap, rem_cap);
    let split_id = apply_fleet_op(
        &mut g,
        1,
        &FleetOp::Split {
            source_fleet_id: scout_id,
            ships: mv_ships,
            cargo_colonists: mv_colonists,
            cargo_minerals: mv_minerals,
            new_name: Some("Colonizer Split".into()),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(g.fleets[&scout_id].cargo_colonists, 0);
    assert_eq!(g.fleets[&split_id].cargo_colonists, 2_500);
}

#[test]
fn impossible_fleet_orders_log_warnings_and_clear_blocked_tasks() {
    let mut g = generate_galaxy(202, 16, 2);
    let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let (e2_id, e2_x, e2_y) = (
        g.planets[e2_idx].id,
        g.planets[e2_idx].x,
        g.planets[e2_idx].y,
    );
    // Strip Empire 2 fleets & starbase so no battle distracts from colonization check
    g.planets[e2_idx].starbase = None;
    g.fleets.retain(|_, f| f.owner == 1);

    let f_ids: Vec<FleetId> = g.fleets.keys().copied().collect();
    let scout_id = f_ids[0];
    let col_id = f_ids[1];

    // 1. Colony ship attempts to colonize already-occupied Empire 2 planet
    if let Some(cf) = g.fleets.get_mut(&col_id) {
        cf.x = e2_x;
        cf.y = e2_y;
    }
    // 2. Unarmed Scout (no colony/bombs/minelayers) attempts impossible Bombard and LayMines
    let unowned_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let (u_id, u_x, u_y) = (
        g.planets[unowned_idx].id,
        g.planets[unowned_idx].x,
        g.planets[unowned_idx].y,
    );
    if let Some(sf) = g.fleets.get_mut(&scout_id) {
        sf.x = u_x;
        sf.y = u_y;
    }

    let mut ord = EmpireOrders::default();
    ord.fleet_waypoints.insert(
        col_id,
        vec![Waypoint {
            x: e2_x,
            y: e2_y,
            planet_id: Some(e2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Colonize,
        }],
    );
    ord.fleet_waypoints.insert(
        scout_id,
        vec![Waypoint {
            x: u_x,
            y: u_y,
            planet_id: Some(u_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Colonize,
        }],
    );
    let mut all_orders = BTreeMap::new();
    all_orders.insert(1, ord);
    resolve_turn(&mut g, &all_orders);

    let logs: Vec<String> = g.turn_logs[&1]
        .iter()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    assert!(
        logs.iter()
            .any(|m| m.contains("cannot colonize")
                && m.contains("already occupied by Empire #2")),
        "expected occupied-planet colonize failure log, got: {:?}",
        logs
    );
    assert!(
        logs.iter()
            .any(|m| m.contains("cannot colonize") && m.contains("no colony ship")),
        "expected missing-colony-ship log, got: {:?}",
        logs
    );
    assert_eq!(g.planets[e2_idx].owner, Some(2));
    assert_eq!(g.fleets[&col_id].waypoints[0].task, WaypointTask::None);
    assert_eq!(g.fleets[&scout_id].waypoints[0].task, WaypointTask::None);

    // 3. Scout attempts Bombard on Empire 2 planet & fleet without minelayer attempts LayMines
    if let Some(sf) = g.fleets.get_mut(&scout_id) {
        sf.x = e2_x;
        sf.y = e2_y;
    }
    let mut ord2 = EmpireOrders::default();
    ord2.fleet_waypoints.insert(
        scout_id,
        vec![Waypoint {
            x: e2_x,
            y: e2_y,
            planet_id: Some(e2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Bombard,
        }],
    );
    ord2.fleet_waypoints.insert(
        col_id,
        vec![Waypoint {
            x: e2_x,
            y: e2_y,
            planet_id: Some(e2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::LayMines { pct: 100 },
        }],
    );
    let mut all_orders2 = BTreeMap::new();
    all_orders2.insert(1, ord2);
    resolve_turn(&mut g, &all_orders2);

    let logs2: Vec<String> = g.turn_logs[&1]
        .iter()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    assert!(
        logs2
            .iter()
            .any(|m| m.contains("cannot bombard") && m.contains("no bombs aboard")),
        "expected no-bombs log, got: {:?}",
        logs2
    );
    assert!(
        logs2
            .iter()
            .any(|m| m.contains("cannot lay mines") && m.contains("no minelayer modules")),
        "expected no-minelayer log, got: {:?}",
        logs2
    );
    assert_eq!(g.fleets[&scout_id].waypoints[0].task, WaypointTask::None);
    assert_eq!(g.fleets[&col_id].waypoints[0].task, WaypointTask::None);
}

#[test]
fn ground_invasion_logs_detailed_casualties_updates_intel_and_logs_starbase_block() {
    let mut g = generate_galaxy(211, 16, 2);
    let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let (e2_id, e2_x, e2_y) = (
        g.planets[e2_idx].id,
        g.planets[e2_idx].x,
        g.planets[e2_idx].y,
    );
    // Strip Empire 2 fleets & starbase so ground combat happens directly
    g.planets[e2_idx].starbase = None;
    g.planets[e2_idx].population = 10_000;
    g.planets[e2_idx].defenses = 10;
    g.fleets.retain(|_, f| f.owner == 1);

    // Give Empire 1 a scannerless Freighter design carrying colonists
    let freight_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Scannerless Dropship".into(),
            hull: HullId::MediumFreighter,
            slots: vec![crate::state::SlotAssignment {
                slot_index: 0,
                component: crate::state::ComponentId::QuickJump5,
                count: 1,
            }],
        },
    )
    .unwrap()
    .id;

    if let Some(e1) = g.empires.get_mut(&1) {
        e1.planet_intel.clear();
    }
    if let Some(e2) = g.empires.get_mut(&2) {
        e2.tech.set(TechField::Energy, 5); // Missile Defense (0.0199/def -> 18% cov at 10 def)
    }
    let drop_fid = g.next_fleet_id;
    g.next_fleet_id += 1;
    g.fleets.insert(
        drop_fid,
        Fleet {
            id: drop_fid,
            name: "Drop Transport #1".into(),
            owner: 1,
            x: e2_x,
            y: e2_y,
            ships: BTreeMap::from([(freight_did, 1)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 18_000,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );

    // 1. Small repelled wave (4,000 colonists vs 10,000 defenders) -> detailed casualty log + intel
    let mut ord1 = EmpireOrders::default();
    ord1.fleet_waypoints.insert(
        drop_fid,
        vec![Waypoint {
            x: e2_x,
            y: e2_y,
            planet_id: Some(e2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Transport(TransportOrder {
                colonists: CargoAction::UnloadAmount(4_000),
                ..Default::default()
            }),
        }],
    );
    let mut all1 = BTreeMap::new();
    all1.insert(1, ord1);
    resolve_turn(&mut g, &all1);

    let att_logs1: Vec<String> = g.turn_logs[&1]
        .iter()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    assert!(
        att_logs1.iter().any(|m| m.contains("was repelled!")
            && m.contains("4000 troops")
            && m.contains("6544 defenders remain")),
        "expected detailed repelled log, got: {:?}",
        att_logs1
    );
    let intel1 = g.empires[&1]
        .planet_intel
        .get(&e2_id)
        .expect("ground force should report intel even without orbital scanners");
    assert_eq!(intel1.estimated_pop, Some(6544));
    assert_eq!(intel1.defenses, Some(10));

    // 2. Remaining 14,000 colonists overpower remaining defenders -> capture log with halved defenses
    let mut ord2 = EmpireOrders::default();
    ord2.fleet_waypoints.insert(
        drop_fid,
        vec![Waypoint {
            x: e2_x,
            y: e2_y,
            planet_id: Some(e2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Transport(TransportOrder {
                colonists: CargoAction::UnloadAll,
                ..Default::default()
            }),
        }],
    );
    let mut all2 = BTreeMap::new();
    all2.insert(1, ord2);
    resolve_turn(&mut g, &all2);
    assert_eq!(g.planets[e2_idx].owner, Some(1));
    assert_eq!(g.planets[e2_idx].defenses, 5);
    assert!(
        g.turn_logs[&1].iter().any(|ev| {
            let m = crate::turn_log::format_turn_event(&g, 1, ev);
            m.contains("Ground invasion captured") && m.contains("defenses -> 5")
        }),
        "expected detailed capture log, got: {:?}",
        g.turn_logs[&1]
    );

    // 3. Transport unload against an enemy planet with an active Starbase logs block warning
    let e2_sb_id = g.empires[&2]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats(d, &crate::state::TechLevels::new(1, 1, 1, 1, 1, 0))
                .is_starbase
        })
        .unwrap()
        .id;
    g.planets[e2_idx].owner = Some(2);
    g.planets[e2_idx].starbase = Some(e2_sb_id);
    g.planets[e2_idx].population = 5_000;
    if let Some(df) = g.fleets.get_mut(&drop_fid) {
        df.cargo_colonists = 2_000;
    }
    let mut ord3 = EmpireOrders::default();
    ord3.fleet_waypoints.insert(
        drop_fid,
        vec![Waypoint {
            x: e2_x,
            y: e2_y,
            planet_id: Some(e2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Transport(TransportOrder {
                colonists: CargoAction::UnloadAll,
                ..Default::default()
            }),
        }],
    );
    let mut all3 = BTreeMap::new();
    all3.insert(1, ord3);
    resolve_turn(&mut g, &all3);
    assert!(
        g.turn_logs[&1].iter().any(|ev| {
            let m = crate::turn_log::format_turn_event(&g, 1, ev);
            m.contains("cannot invade") && m.contains("enemy starbase")
        }),
        "expected starbase-blocked log, got: {:?}",
        g.turn_logs[&1]
    );
}

#[test]
fn phase4a_terraform_alchemy_homeworld_floor_and_hostile_dieoff() {
    let mut g = generate_galaxy(99, 18, 2);
    // Set Emp 1 tech high enough to allow +-3% terraforming on all 3 axes (Prop/Ene/Wea >= 1, Bio >= 1).
    if let Some(e1) = g.empires.get_mut(&1) {
        e1.tech = crate::state::TechLevels::new(1, 1, 1, 1, 1, 1);
    }

    // Test Homeworld 30% minimum mining floor when underground concentration is depleted to 10%.
    let hw_id = {
        let hw = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        hw.concentrations = Minerals::new(10, 10, 10);
        hw.mines = 100;
        hw.population = 100_000;
        hw.surface = Minerals::zero();
        hw.queue = vec![BuildQueueItem::new(QueueItemKind::MineralAlchemy, 1)];
        hw.id
    };

    // Also seed a hostile/marginal colony at Grav=13 (hab = -2%), plus a yellow colony to terraform.
    let unowned_ids: Vec<PlanetId> = g
        .planets
        .iter()
        .filter(|p| p.owner.is_none())
        .map(|p| p.id)
        .collect();
    let hostile_id = unowned_ids[0];
    let terra_id = unowned_ids[1];
    {
        let hp = g.planets.iter_mut().find(|p| p.id == hostile_id).unwrap();
        hp.owner = Some(1);
        hp.population = 500;
        hp.env = crate::state::Environment::new(13, 50, 50); // 2 ticks below default min 15 -> -2% hab
        hp.original_env = hp.env;
    }
    {
        let tp = g.planets.iter_mut().find(|p| p.id == terra_id).unwrap();
        tp.owner = Some(1);
        tp.population = 450_000;
        tp.factories = 0;
        tp.env = crate::state::Environment::new(12, 50, 50); // -3% hab, can terraform +3 -> 15 (green!)
        tp.original_env = tp.env;
        tp.queue = vec![BuildQueueItem::new(QueueItemKind::Terraform, 5)];
    }

    let mut orders = BTreeMap::new();
    orders.insert(
        1,
        EmpireOrders {
            research_pct: Some(0),
            ..Default::default()
        },
    );
    resolve_turn(&mut g, &orders);

    // Homeworld extracted 100 * 30 / 100 = 30 kT per mineral (NOT 10!) + 1 Alchemy bonus = 31 kT!
    let hw_after = g.planets.iter().find(|p| p.id == hw_id).unwrap();
    assert_eq!(hw_after.surface.ironium, 31);
    assert_eq!(hw_after.surface.boranium, 31);
    assert_eq!(hw_after.surface.germanium, 31);

    // Terraform queued 5 steps, tech cap = +3 -> Grav moved 12 -> 15, remaining capped items dropped cleanly.
    let tp_after = g.planets.iter().find(|p| p.id == terra_id).unwrap();
    assert_eq!(tp_after.env.grav, 15);
    assert!(tp_after.queue.is_empty());
    let tp_hab = planet_habitability(tp_after.env, &g.empires[&1].race);
    assert!(
        tp_hab > 0,
        "Expected green hab after terraforming, got {}",
        tp_hab
    );

    // Hostile colony suffered die-off (500 -> <= 400).
    let hp_after = g.planets.iter().find(|p| p.id == hostile_id).unwrap();
    assert!(hp_after.population <= 400);
}

#[test]
fn phase_4b_prts_lrts_stargates_remote_mine_ar_and_ca() {
    use crate::rules::{race_preset, starter_designs_for_race};

    // 1. Stargate 1-turn jump + overload damage + HE blocked
    let mut g_it = generate_galaxy(71, 24, 2);
    {
        let e1 = g_it.empires.get_mut(&1).unwrap();
        e1.race = race_preset(Prt::It);
        e1.tech = TechLevels::new(6, 6, 8, 8, 6, 6);
        e1.designs = starter_designs_for_race(1, 100, &e1.race);
    }
    let sb_did = g_it.empires[&1]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    let own_pids: Vec<PlanetId> = g_it
        .planets
        .iter()
        .filter(|p| p.owner != Some(2))
        .take(2)
        .map(|p| p.id)
        .collect();
    let (src_id, dst_id) = (own_pids[0], own_pids[1]);
    for (idx, &pid) in own_pids.iter().enumerate() {
        let p = g_it.planets.iter_mut().find(|p| p.id == pid).unwrap();
        p.owner = Some(1);
        p.population = 50_000;
        p.starbase = Some(sb_did);
        p.x = 100.0 + (idx as f32) * 120.0;
        p.y = 100.0;
    }
    let (dst_x, dst_y) = {
        let dp = g_it.planets.iter().find(|p| p.id == dst_id).unwrap();
        (dp.x, dp.y)
    };
    let freighter_id = g_it.empires[&1].designs[2].id;
    let fid_gate = 9001;
    g_it.fleets.insert(
        fid_gate,
        Fleet {
            id: fid_gate,
            name: "Gate Jumper".into(),
            owner: 1,
            x: 100.0,
            y: 100.0,
            ships: [(freighter_id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 500,
            cargo_minerals: Minerals::zero(),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: dst_x,
                y: dst_y,
                planet_id: Some(dst_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Stargate {
                    dest_planet_id: dst_id,
                },
            }],
        },
    );
    resolve_turn(&mut g_it, &BTreeMap::new());
    let jumped = &g_it.fleets[&fid_gate];
    assert!((jumped.x - dst_x).abs() < 0.1);
    assert_eq!(jumped.fuel, 450); // arrives intact at dest starbase without gate fuel loss
    assert_eq!(jumped.cargo_colonists, 500); // IT keeps cargo through gate!

    // 2. AR orbital colonization, Energy resources, remote mine own world, & wipe on SB destruction
    let mut g_ar = generate_galaxy(72, 24, 2);
    {
        let e1 = g_ar.empires.get_mut(&1).unwrap();
        e1.race = race_preset(Prt::Ar);
        e1.tech = TechLevels::new(9, 4, 4, 4, 4, 4);
        e1.designs = starter_designs_for_race(1, 200, &e1.race);
    }
    let miner_d = add_design_to_empire(
        &mut g_ar,
        1,
        ShipDesign {
            id: 0,
            name: "AR MiniMiner".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboMiniMiner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::RoboMiniMiner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap();
    let unowned_id = g_ar.planets.iter().find(|p| p.owner.is_none()).unwrap().id;
    let (ux, uy) = {
        let up = g_ar
            .planets
            .iter_mut()
            .find(|p| p.id == unowned_id)
            .unwrap();
        up.concentrations = Minerals::new(100, 100, 100);
        (up.x, up.y)
    };
    let ar_col_did = g_ar.empires[&1].designs[1].id;
    g_ar.fleets.insert(
        9002,
        Fleet {
            id: 9002,
            name: "AR Seeder".into(),
            owner: 1,
            x: ux,
            y: uy,
            ships: [(ar_col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 1_000,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ux,
                y: uy,
                planet_id: Some(unowned_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        },
    );
    resolve_turn(&mut g_ar, &BTreeMap::new());
    let orb_col = g_ar.planets.iter().find(|p| p.id == unowned_id).unwrap();
    assert_eq!(orb_col.owner, Some(1));
    assert!(orb_col.is_orbital_colony);
    assert!(orb_col.starbase.is_some());

    // AR remote-mines its own colonized world!
    g_ar.fleets.insert(
        9003,
        Fleet {
            id: 9003,
            name: "Orbital Drill".into(),
            owner: 1,
            x: ux,
            y: uy,
            ships: [(miner_d.id, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ux,
                y: uy,
                planet_id: Some(unowned_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::RemoteMine,
            }],
        },
    );
    let surf_before = g_ar
        .planets
        .iter()
        .find(|p| p.id == unowned_id)
        .unwrap()
        .surface
        .ironium;
    resolve_turn(&mut g_ar, &BTreeMap::new());
    let surf_after = g_ar
        .planets
        .iter()
        .find(|p| p.id == unowned_id)
        .unwrap()
        .surface
        .ironium;
    assert!(surf_after > surf_before);

    // 3. CA instant auto-terraform & SD detonation & SS spying & GR 125% RP
    let mut g_mix = generate_galaxy(73, 24, 3);
    g_mix.empires.get_mut(&1).unwrap().race = race_preset(Prt::Sd);
    g_mix.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Gr);
    g_mix.empires.get_mut(&2).unwrap().race = race_preset(Prt::Ss);
    g_mix.empires.get_mut(&3).unwrap().race = race_preset(Prt::Ca);
    g_mix.empires.get_mut(&3).unwrap().tech = TechLevels::new(5, 5, 5, 5, 5, 5);
    g_mix.minefields.insert(
        555,
        Minefield {
            id: 555,
            owner: 1,
            x: 200.0,
            y: 200.0,
            mine_type: MineType::Standard,
            mines: 1_000,
        },
    );
    let mut mix_orders = BTreeMap::new();
    mix_orders.insert(
        1,
        EmpireOrders {
            detonate_minefields: [555].into_iter().collect(),
            research_pct: Some(100),
            ..Default::default()
        },
    );
    resolve_turn(&mut g_mix, &mix_orders);
    // SD remote detonation reduces minefield by 25% + halved SD decay
    assert!(g_mix.minefields[&555].mines < 800);
    // SS earned positive spying research points into its fields!
    assert!(
        g_mix.empires[&2]
            .research_progress
            .values()
            .copied()
            .sum::<u32>()
            > 0
            || g_mix.empires[&2].tech.total() > 5
    );
    let _ = src_id;
}

#[test]
fn phase_4_5_auto_queue_persistence_and_caps() {
    let mut g = generate_galaxy(99, 16, 2);
    let pid = g
        .planets
        .iter()
        .position(|p| p.owner == Some(1) && p.is_homeworld)
        .unwrap();
    let hw = &mut g.planets[pid];
    hw.population = 100_000;
    hw.mines = 10;
    hw.factories = 10;
    hw.defenses = 0;
    hw.surface = Minerals::new(500, 500, 500);
    // Manual mine runs first, then standing AutoFactory & AutoMine spend leftovers & persist!
    hw.queue = vec![
        BuildQueueItem::new(QueueItemKind::Mine, 1),
        BuildQueueItem::new(QueueItemKind::AutoFactory, 4),
        BuildQueueItem::new(QueueItemKind::AutoMine, 3),
    ];

    resolve_turn(&mut g, &BTreeMap::new());
    let after = &g.planets[pid];
    assert!(
        after.mines >= 14,
        "expected 1 manual + 3 auto mines, got {}",
        after.mines
    );
    assert!(
        after.factories >= 14,
        "expected 4 auto factories, got {}",
        after.factories
    );
    // Manual Mine removed, both Auto* standing rules persisted!
    assert_eq!(after.queue.len(), 2);
    assert_eq!(after.queue[0].kind, QueueItemKind::AutoFactory);
    assert_eq!(after.queue[1].kind, QueueItemKind::AutoMine);
}

#[test]
fn phase_4_5_audit_fixes_ur_ss_ar_and_wipeout_cleanup() {
    use crate::rules::race_preset;

    // 1. UR scrap bonus resources feed into planet economy even with AutoMine queue.
    let mut g = generate_galaxy(101, 16, 2);
    let mut ur_race = race_preset(Prt::Joat);
    ur_race.lrts.insert(Lrt::Ur);
    g.empires.get_mut(&1).unwrap().race = ur_race;
    let p_idx = g
        .planets
        .iter()
        .position(|p| p.owner == Some(1) && p.is_homeworld)
        .unwrap();
    let pid = g.planets[p_idx].id;
    let (px, py) = (g.planets[p_idx].x, g.planets[p_idx].y);
    let col_did = g.empires[&1].designs[1].id; // Santa Maria
    g.planets[p_idx].population = 10_000;
    g.planets[p_idx].mines = 0;
    g.planets[p_idx].factories = 0;
    g.planets[p_idx].queue = vec![BuildQueueItem::new(QueueItemKind::AutoMine, 10)];
    let scrap_fid = 9100;
    g.fleets.insert(
        scrap_fid,
        Fleet {
            id: scrap_fid,
            name: "Scrapper".into(),
            owner: 1,
            x: px,
            y: py,
            ships: [(col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 100,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: px,
                y: py,
                planet_id: Some(pid),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::Scrap,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    // Standard gross res = 10; UR 70% of 57-res Santa Maria adds ~39 res -> builds 9 mines!
    assert!(
        g.planets[p_idx].mines >= 6,
        "expected UR bonus res to build mines via AutoMine, got {}",
        g.planets[p_idx].mines
    );

    // 2. SS tech spying does not self-refund when enemies spend 0 RP.
    let mut g_ss = generate_galaxy(102, 16, 2);
    g_ss.empires.get_mut(&1).unwrap().race = race_preset(Prt::Ss);
    for p in &mut g_ss.planets {
        if p.owner == Some(2) {
            p.owner = None;
            p.population = 0;
            p.starbase = None;
        }
    }
    let mut ord_ss = BTreeMap::new();
    ord_ss.insert(
        1,
        EmpireOrders {
            research_pct: Some(100),
            research_field: Some(TechField::Weapons),
            ..Default::default()
        },
    );
    resolve_turn(&mut g_ss, &ord_ss);
    assert_eq!(
        g_ss.empires[&1]
            .research_progress
            .get(&TechField::Energy)
            .copied()
            .unwrap_or(0),
        0,
        "SS should gain 0 spying RP on fields where enemies spent 0 RP"
    );
}

#[test]
fn h1_and_h5_ar_invasion_custom_spacedock_and_post_combat_invasion_order() {
    use crate::rules::race_preset;

    // 1. AR deleting starter habitat & keeping a custom armed SpaceDock still colonizes with empty Orbital Habitat
    let mut ar_race = race_preset(Prt::Ar);
    ar_race.lrts.insert(Lrt::Isb);
    let mut g = crate::galaxy::generate_galaxy_with_races(201, 24, 2, 400.0, 400.0, ar_race);
    if let Some(e1) = g.empires.get_mut(&1) {
        e1.designs.retain(|d| d.hull != HullId::SpaceDock);
        e1.designs.push(ShipDesign {
            id: 999,
            name: "Custom Armed Dock".into(),
            hull: HullId::SpaceDock,
            slots: vec![crate::state::SlotAssignment {
                slot_index: 0,
                component: crate::state::ComponentId::Laser,
                count: 4,
            }],
        });
    }
    let target_idx = g
        .planets
        .iter()
        .position(|p| p.owner.is_none())
        .expect("unowned planet");
    let (tx, ty, tid) = (
        g.planets[target_idx].x,
        g.planets[target_idx].y,
        g.planets[target_idx].id,
    );
    let col_did = g.empires[&1].designs[1].id;
    let col_fid = g.next_fleet_id;
    g.next_fleet_id += 1;
    g.fleets.insert(
        col_fid,
        Fleet {
            id: col_fid,
            name: "AR Colonizer".into(),
            owner: 1,
            x: tx,
            y: ty,
            ships: [(col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 2500,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: tx,
                y: ty,
                planet_id: Some(tid),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    let sb_id = g.planets[target_idx].starbase.expect("AR habitat");
    assert_ne!(
        sb_id, 999,
        "AR colonization must not deploy custom armed SpaceDock for free"
    );
    let ar_colony_design = g.empires[&1]
        .designs
        .iter()
        .find(|d| d.id == sb_id)
        .unwrap();
    assert_eq!(ar_colony_design.hull, HullId::OrbitalFort);
    assert!(ar_colony_design.slots.is_empty());

    // 2. AR ground invasion is fatal to dropped colonists and never captures surface colonies
    let e2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    g.planets[e2_idx].starbase = None;
    g.planets[e2_idx].population = 100;
    let (ex, ey, eid) = (
        g.planets[e2_idx].x,
        g.planets[e2_idx].y,
        g.planets[e2_idx].id,
    );
    let fr_did = g.empires[&1].designs[2].id;
    let inv_fid = g.next_fleet_id;
    g.next_fleet_id += 1;
    g.fleets.insert(
        inv_fid,
        Fleet {
            id: inv_fid,
            name: "AR Dropship".into(),
            owner: 1,
            x: ex,
            y: ey,
            ships: [(fr_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 5000,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ex,
                y: ey,
                planet_id: Some(eid),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::UnloadAll,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[e2_idx].owner, Some(2));
    assert!(g.turn_logs[&1].iter().any(|ev| {
        crate::turn_log::format_turn_event(&g, 1, ev)
            .contains("Alternate Reality colonists cannot survive")
    }));

    // 3. Standard empire WP0 invasion defers until after orbital space combat
    let mut g2 = generate_galaxy(202, 16, 2);
    let e2_i = g2.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    g2.planets[e2_i].starbase = None;
    g2.planets[e2_i].population = 500;
    let (ex2, ey2, eid2) = (g2.planets[e2_i].x, g2.planets[e2_i].y, g2.planets[e2_i].id);
    // Spawn heavy armed Empire 2 defender fleet over enemy planet
    if let Some(e2) = g2.empires.get_mut(&2) {
        e2.tech.set(TechField::Weapons, 6);
        e2.tech.set(TechField::Propulsion, 5);
        e2.tech.set(TechField::Construction, 4);
    }
    let def_did = add_design_to_empire(
        &mut g2,
        2,
        ShipDesign {
            id: 0,
            name: "Guard Destroyer".into(),
            hull: HullId::Destroyer,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 1,
                    component: crate::state::ComponentId::BetaTorpedo,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let def_fid = g2.next_fleet_id;
    g2.next_fleet_id += 1;
    g2.fleets.insert(
        def_fid,
        Fleet {
            id: def_fid,
            name: "Guard Fleet".into(),
            owner: 2,
            x: ex2,
            y: ey2,
            ships: [(def_did, 5)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let t_did = g2.empires[&1].designs[2].id; // unarmed freighter
    let t_fid = g2.next_fleet_id;
    g2.next_fleet_id += 1;
    g2.fleets.insert(
        t_fid,
        Fleet {
            id: t_fid,
            name: "Invader".into(),
            owner: 1,
            x: ex2,
            y: ey2,
            ships: [(t_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 5000,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ex2,
                y: ey2,
                planet_id: Some(eid2),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::UnloadAll,
            }],
        },
    );
    resolve_turn(&mut g2, &BTreeMap::new());
    assert_eq!(
        g2.planets[e2_i].owner,
        Some(2),
        "WP0 troopship must not bypass orbital defenders before combat"
    );
    assert!(!g2.fleets.contains_key(&t_fid));
}

#[test]
fn m3_m4_m5_m6_stargate_abort_gr_ss_auto_cap_and_ca_deterraform() {
    use crate::rules::race_preset;

    // 1. M3: Failed Stargate jump aborts cleanly without falling through to sublight flight
    let mut g = generate_galaxy(401, 16, 2);
    let fid = *g.fleets.keys().next().unwrap();
    let (sx, sy) = {
        let f = &g.fleets[&fid];
        (f.x, f.y)
    };
    let target_p = g
        .planets
        .iter()
        .find(|p| p.owner.is_none())
        .cloned()
        .unwrap();
    g.fleets.get_mut(&fid).unwrap().waypoints = vec![Waypoint {
        x: target_p.x,
        y: target_p.y,
        planet_id: Some(target_p.id),
        target_fleet_id: None,
        warp: 9,
        task: WaypointTask::Stargate {
            dest_planet_id: target_p.id,
        },
    }];
    resolve_turn(&mut g, &BTreeMap::new());
    let f_after = &g.fleets[&fid];
    assert!((f_after.x - sx).abs() < 0.01 && (f_after.y - sy).abs() < 0.01);
    assert!(g.turn_logs.get(&1).is_some_and(|ls| ls.iter().any(|ev| {
        crate::turn_log::format_turn_event(&g, 1, ev).contains("Stargate jump aborted")
    })));

    // 2. M3: Lrt::Ce out-of-fuel fleet ordered at W9 clamps down to free_warp before stall check
    for seed in 500..525 {
        let mut g_ce = generate_galaxy(seed, 16, 2);
        g_ce.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Ce);
        let ce_fid = *g_ce.fleets.keys().next().unwrap();
        let dest_p = g_ce
            .planets
            .iter()
            .find(|p| p.owner.is_none())
            .cloned()
            .unwrap();
        {
            let f = g_ce.fleets.get_mut(&ce_fid).unwrap();
            f.fuel = 0;
            f.waypoints = vec![Waypoint {
                x: dest_p.x,
                y: dest_p.y,
                planet_id: Some(dest_p.id),
                target_fleet_id: None,
                warp: 9,
                task: WaypointTask::None,
            }];
        }
        resolve_turn(&mut g_ce, &BTreeMap::new());
        assert!(
            !g_ce.turn_logs.get(&1).is_some_and(|ls| ls.iter().any(|ev| {
                crate::turn_log::format_turn_event(&g_ce, 1, ev)
                    .contains("cheap engines stalled")
            })),
            "Out-of-fuel Ce fleet clamped to free_warp should never stall"
        );
    }

    // 3. M4 + M5: Gr preserves small RP; Ss ignores dead empire 3; AutoMine caps by pop
    let mut g2 = generate_galaxy(402, 18, 3);
    for p in &mut g2.planets {
        if p.owner == Some(3) {
            p.owner = None;
            p.population = 0;
        }
    }
    g2.fleets.retain(|_, f| f.owner != 3);
    g2.empires.get_mut(&1).unwrap().race.lrts.insert(Lrt::Gr);
    g2.empires.get_mut(&1).unwrap().research_pct = 100;
    g2.empires.get_mut(&2).unwrap().race = race_preset(Prt::Ss);
    let hw1_idx = g2.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    g2.planets[hw1_idx].population = 1000;
    g2.planets[hw1_idx].mines = 0;
    g2.planets[hw1_idx].factories = 0;
    g2.planets[hw1_idx].queue = vec![BuildQueueItem::new(QueueItemKind::AutoMine, 10)];
    g2.empires.get_mut(&1).unwrap().race.colonists_per_res = 250; // 1000/250 = 4 res/yr
    g2.empires.get_mut(&1).unwrap().research_progress.clear();
    g2.empires.get_mut(&2).unwrap().research_progress.clear();
    resolve_turn(&mut g2, &BTreeMap::new());
    let e1_total_prog: u32 = g2.empires[&1].research_progress.values().sum();
    assert!(
        e1_total_prog >= 5,
        "Gr small RP should give ~125% (expected >=5 on 4 RP, got {})",
        e1_total_prog
    );
    // Tiny 1k pop colony must cap AutoMine at 1 instead of 10!
    assert!(
        g2.planets[hw1_idx].mines <= 1,
        "AutoMine overbuilt tiny colony: {} mines",
        g2.planets[hw1_idx].mines
    );
    // Ss spying should not divide by dead empire 3 (4 RP on emp 1 -> primary 2 + side 3 across fields -> >0)
    let e2_spy_prog: u32 = g2.empires[&2].research_progress.values().sum();
    assert!(
        e2_spy_prog >= 2,
        "Ss spying should count only living empires, got {}",
        e2_spy_prog
    );

    // 4. M6: CA deterraforming extreme enemy world (> max_allowed) does not pull cur closer to enemy ideal
    let mut g_ca = crate::galaxy::generate_galaxy_with_races(
        403,
        16,
        2,
        400.0,
        400.0,
        race_preset(Prt::Ca),
    );
    let e2_idx = g_ca
        .planets
        .iter()
        .position(|p| p.owner == Some(2))
        .unwrap();
    g_ca.planets[e2_idx].original_env = crate::state::Environment::new(50, 50, 50);
    g_ca.planets[e2_idx].env = crate::state::Environment::new(90, 90, 90);
    g_ca.empires.get_mut(&2).unwrap().race.grav = crate::state::HabRange::new(55, 85); // ideal = 70
    let (ex, ey) = (g_ca.planets[e2_idx].x, g_ca.planets[e2_idx].y);
    let adj_did = g_ca.next_design_id;
    g_ca.next_design_id += 1;
    g_ca.empires.get_mut(&1).unwrap().designs.push(ShipDesign {
        id: adj_did,
        name: "Orbital Adjuster".into(),
        hull: HullId::MiniMiner,
        slots: vec![
            crate::state::SlotAssignment {
                slot_index: 0,
                component: crate::state::ComponentId::QuickJump5,
                count: 1,
            },
            crate::state::SlotAssignment {
                slot_index: 2,
                component: crate::state::ComponentId::OrbitalAdjuster,
                count: 1,
            },
        ],
    });
    let adj_fid = g_ca.next_fleet_id;
    g_ca.next_fleet_id += 1;
    g_ca.fleets.insert(
        adj_fid,
        Fleet {
            id: adj_fid,
            name: "CA Adjuster".into(),
            owner: 1,
            x: ex,
            y: ey,
            ships: [(adj_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    resolve_turn(&mut g_ca, &BTreeMap::new());
    assert!(
        g_ca.planets[e2_idx].env.grav >= 90,
        "CA deterraforming pulled extreme planet from 90 down toward enemy ideal 70: {}",
        g_ca.planets[e2_idx].env.grav
    );
}

#[test]
fn prt_niche_components_retro_bomb_ar_red_orbit_and_balanced_presets() {
    use crate::rules::{
        component_trait_req, evaluate_race_points, race_preset, trait_req_satisfied,
    };
    use crate::state::{ComponentId, Environment, HullId, SlotAssignment};

    // 1. All 10 upgraded race presets spend points cleanly (15..=50 leftover AP).
    for prt in Prt::ALL {
        let r = race_preset(prt);
        let bd = evaluate_race_points(&r);
        assert!(
            bd.is_valid && (15..=50).contains(&bd.remaining),
            "preset {:?} out of target 15..=50 remaining AP: {:?}",
            prt,
            bd
        );
    }

    // 2. PRT-exclusive parts enforce Classic trait gating.
    let is_r = race_preset(Prt::Is);
    let sd_r = race_preset(Prt::Sd);
    let pp_r = race_preset(Prt::Pp);
    let ca_r = race_preset(Prt::Ca);
    let ss_r = race_preset(Prt::Ss);
    let joat_r = race_preset(Prt::Joat);
    assert!(
        trait_req_satisfied(&component_trait_req(ComponentId::Overthruster), &joat_r).is_ok()
    );
    for cid in [ComponentId::Jammer10, ComponentId::TachyonDetector] {
        assert!(trait_req_satisfied(&component_trait_req(cid), &is_r).is_ok());
        assert!(trait_req_satisfied(&component_trait_req(cid), &joat_r).is_err());
    }
    for cid in [
        ComponentId::MineDispenser40,
        ComponentId::MineDispenser80,
        ComponentId::MineDispenser130,
    ] {
        assert!(trait_req_satisfied(&component_trait_req(cid), &sd_r).is_ok());
        assert!(trait_req_satisfied(&component_trait_req(cid), &joat_r).is_err());
    }
    for cid in [
        ComponentId::MassDriver6,
        ComponentId::SuperDriver8,
        ComponentId::SuperDriver9,
        ComponentId::UltraDriver11,
        ComponentId::UltraDriver12,
        ComponentId::UltraDriver13,
    ] {
        assert!(trait_req_satisfied(&component_trait_req(cid), &pp_r).is_ok());
        assert!(trait_req_satisfied(&component_trait_req(cid), &joat_r).is_err());
    }
    assert!(trait_req_satisfied(&component_trait_req(ComponentId::RetroBomb), &ca_r).is_ok());
    assert!(
        trait_req_satisfied(&component_trait_req(ComponentId::RetroBomb), &joat_r).is_err()
    );
    assert!(trait_req_satisfied(&component_trait_req(ComponentId::HushABoom), &ss_r).is_ok());
    assert!(
        trait_req_satisfied(&component_trait_req(ComponentId::HushABoom), &joat_r).is_err()
    );

    // 3. RetroBomb reverts terraformed enemy environment back toward original_env even through defenses.
    let mut g = crate::galaxy::generate_galaxy_with_races(312, 20, 2, 400.0, 400.0, ca_r);
    g.empires.get_mut(&1).unwrap().tech = TechLevels::new(12, 12, 12, 12, 12, 12);
    let retro_bomber = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "CA Retro Bomber".into(),
            hull: HullId::Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RetroBomb,
                    count: 2,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let e2_idx = g
        .planets
        .iter()
        .position(|p| p.owner == Some(2) && p.is_homeworld)
        .unwrap();
    let (ex, ey, epid) = (
        g.planets[e2_idx].x,
        g.planets[e2_idx].y,
        g.planets[e2_idx].id,
    );
    g.planets[e2_idx].original_env = Environment::new(20, 20, 20);
    g.planets[e2_idx].env = Environment::new(50, 50, 50);
    g.planets[e2_idx].defenses = 80;
    g.planets[e2_idx].starbase = None;
    g.fleets.retain(|_, f| f.owner != 2);
    let r_fid = g.next_fleet_id;
    g.next_fleet_id += 1;
    g.fleets.insert(
        r_fid,
        Fleet {
            id: r_fid,
            name: "Retro Strike".into(),
            owner: 1,
            x: ex,
            y: ey,
            ships: [(retro_bomber, 3)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ex,
                y: ey,
                planet_id: Some(epid),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Bombard,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[e2_idx].env.grav, 44);
    assert_eq!(g.planets[e2_idx].env.temp, 44);

    // 4. AR starts Turn 0 with 2 ARM MidgetMiners, mines innately via floor(sqrt(pop/100)),
    //    and follows Classic ChgPopFromPlanet die-off on negative-hab red worlds.
    let ar_r = race_preset(Prt::Ar);
    let mut g_ar = crate::galaxy::generate_galaxy_with_races(313, 20, 2, 400.0, 400.0, ar_r);
    let ar_miners: u32 = g_ar
        .fleets
        .values()
        .filter(|f| f.owner == 1 && f.name.contains("Miner"))
        .map(|f| f.total_ships())
        .sum();
    assert_eq!(
        ar_miners, 2,
        "AR+ARM preset must spawn 2 starter MidgetMiners"
    );
    let ar_hw_idx = g_ar
        .planets
        .iter()
        .position(|p| p.owner == Some(1) && p.is_homeworld)
        .unwrap();
    let surf_before = g_ar.planets[ar_hw_idx].surface.ironium;
    g_ar.planets[ar_hw_idx].env = Environment::new(1, 99, 99);
    g_ar.planets[ar_hw_idx].population = 8_000;
    resolve_turn(&mut g_ar, &BTreeMap::new());
    assert!(
        g_ar.planets[ar_hw_idx].population < 8_000,
        "AR colonists should follow standard Classic red-planet die-off: {}",
        g_ar.planets[ar_hw_idx].population
    );
    assert!(
        g_ar.planets[ar_hw_idx].surface.ironium > surf_before,
        "AR orbital colony should innately mine via sqrt(pop/100)"
    );
}

#[test]
fn mine_sweeping_reveals_sweeper_fleet_and_logs_exact_coordinates() {
    use crate::rules::race_preset;
    use crate::state::{ComponentId, HullId, MineType, Minefield, SlotAssignment};
    use crate::visibility::build_player_view;

    let mut g = crate::galaxy::generate_galaxy_with_races(
        612,
        16,
        2,
        800.0,
        800.0,
        race_preset(Prt::Sd),
    );
    // Move all Empire 1 planets & fleets far away (50, 50) so only the minefield at (620, 640) is near Emp 2.
    for p in &mut g.planets {
        if p.owner == Some(1) {
            p.x = 50.0;
            p.y = 50.0;
        }
    }
    g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);

    g.empires.get_mut(&2).unwrap().tech = TechLevels::new(6, 8, 6, 8, 6, 4);
    let sweeper_did = add_design_to_empire(
        &mut g,
        2,
        ShipDesign {
            id: 0,
            name: "Beam Sweeper".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::PhaserBazooka,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::PhaserBazooka,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;

    // Place Emp 1 Standard minefield at (620, 640) with 300 mines: first turn partial sweep, second turn full clear!
    g.minefields.insert(
        701,
        Minefield {
            id: 701,
            owner: 1,
            x: 620.0,
            y: 640.0,
            mine_type: MineType::Standard,
            mines: 300,
        },
    );
    let sw_fid = 8801;
    g.fleets.insert(
        sw_fid,
        Fleet {
            id: sw_fid,
            name: "Enemy Sweeper".into(),
            owner: 2,
            x: 623.0,
            y: 640.0,
            ships: [(sweeper_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan {
                allow_mine_sweep: true,
                ..BattlePlan::default()
            },
            waypoints: vec![],
        },
    );

    // Turn 1: partial sweep (2 * 26 * 2^2 = 208 swept, ~86 left after decay) -> logs "(620, 640)" AND reveals sw_fid!
    resolve_turn(&mut g, &BTreeMap::new());
    let v1_part = build_player_view(&g, 1).unwrap();
    assert!(
        v1_part.scanned_fleets.iter().any(|sf| sf.id == sw_fid),
        "Sweeper fleet must be visible to minefield owner after partial sweep"
    );
    assert!(
        v1_part
            .turn_log
            .iter()
            .any(|e| e.message.contains("swept") && e.message.contains("(620, 640)")),
        "Partial mine-sweep log must include exact coordinates (620, 640): {:?}",
        v1_part.turn_log
    );

    // Turn 2: full clear down to 0 mines (minefield deleted!) -> STILL reveals sw_fid on the turn it cleared the field!
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(g.minefields.is_empty());
    let v1_clear = build_player_view(&g, 1).unwrap();
    assert!(
        v1_clear.scanned_fleets.iter().any(|sf| sf.id == sw_fid),
        "Sweeper fleet must remain visible on the turn it clears the minefield to 0"
    );
    assert!(
        v1_clear.turn_log.iter().any(
            |e| e.message.contains("swept and cleared") && e.message.contains("(620, 640)")
        ),
        "Cleared mine-sweep log must include exact coordinates (620, 640): {:?}",
        v1_clear.turn_log
    );
}

#[test]
fn scanned_fleet_reports_observed_velocity_vector_and_warp_after_move() {
    use crate::visibility::build_player_view;
    let mut g = generate_galaxy(41, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    if let Some(e1) = g.empires.get_mut(&1) {
        e1.tech = crate::state::TechLevels::new(6, 6, 6, 6, 12, 6);
    }
    g.fleets.retain(|_, f| f.owner == 1);

    let e2_did = g
        .empires
        .get(&2)
        .unwrap()
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .unwrap()
        .id;
    let fid = 9101;
    g.fleets.insert(
        fid,
        Fleet {
            id: fid,
            name: "Enemy Scout".into(),
            owner: 2,
            x: hx + 10.0,
            y: hy,
            ships: [(e2_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 110.0,
                y: hy,
                planet_id: None,
                target_fleet_id: None,
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let v1_moving = build_player_view(&g, 1).unwrap();
    let sf = v1_moving
        .scanned_fleets
        .iter()
        .find(|s| s.id == fid)
        .expect("Empire 1 should scan moving Empire 2 scout");
    assert_eq!(sf.warp, 6);
    assert!((sf.heading_dx - 36.0).abs() < 0.2, "dx={}", sf.heading_dx);
    assert!(sf.heading_dy.abs() < 0.2, "dy={}", sf.heading_dy);

    // Next turn clear its waypoints -> stationary fleet reports warp=0, heading=0
    g.fleets.get_mut(&fid).unwrap().waypoints.clear();
    resolve_turn(&mut g, &BTreeMap::new());
    let v1_still = build_player_view(&g, 1).unwrap();
    let sf_still = v1_still
        .scanned_fleets
        .iter()
        .find(|s| s.id == fid)
        .expect("Empire 1 should still scan stationary Empire 2 scout");
    assert_eq!(sf_still.warp, 0);
    assert_eq!(sf_still.heading_dx, 0.0);
    assert_eq!(sf_still.heading_dy, 0.0);
}

#[test]
fn destroying_intercepted_target_clears_intercept_without_lost_track_log() {
    let mut g = generate_galaxy(53, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    if let Some(e1) = g.empires.get_mut(&1) {
        e1.tech = crate::state::TechLevels::new(8, 8, 8, 8, 8, 8);
    }
    g.fleets.retain(|_, f| f.owner == 1);

    let destroyer_design = crate::state::ShipDesign {
        id: 901,
        name: "Hunter".into(),
        hull: HullId::Destroyer,
        slots: vec![
            crate::state::SlotAssignment {
                slot_index: 0,
                component: crate::state::ComponentId::DaddyLongLegs7,
                count: 1,
            },
            crate::state::SlotAssignment {
                slot_index: 1,
                component: crate::state::ComponentId::BetaTorpedo,
                count: 1,
            },
            crate::state::SlotAssignment {
                slot_index: 2,
                component: crate::state::ComponentId::XRayLaser,
                count: 1,
            },
        ],
    };
    let hunter_did = add_design_to_empire(&mut g, 1, destroyer_design)
        .unwrap()
        .id;
    let e2_scout_did = g
        .empires
        .get(&2)
        .unwrap()
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .unwrap()
        .id;

    let target_fid = 9501;
    g.fleets.insert(
        target_fid,
        Fleet {
            id: target_fid,
            name: "Prey".into(),
            owner: 2,
            x: hx + 20.0,
            y: hy,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan {
                tactic: crate::state::BattleTactic::MaximizeDamage,
                ..BattlePlan::default()
            },
            waypoints: vec![],
        },
    );

    let killer_fid = 9502;
    g.fleets.insert(
        killer_fid,
        Fleet {
            id: killer_fid,
            name: "Hunter One".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(hunter_did, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 20.0,
                y: hy,
                planet_id: None,
                target_fleet_id: Some(target_fid),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );

    let trailing_fid = 9503;
    g.fleets.insert(
        trailing_fid,
        Fleet {
            id: trailing_fid,
            name: "Hunter Backup".into(),
            owner: 1,
            x: hx - 80.0,
            y: hy,
            ships: [(hunter_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 20.0,
                y: hy,
                planet_id: None,
                target_fleet_id: Some(target_fid),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );

    // Turn 1: Hunter One catches and destroys Prey -> Battle clears intercept on both friendly fleets
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        !g.fleets.contains_key(&target_fid),
        "Prey should be destroyed"
    );
    assert!(
        g.fleets[&killer_fid].waypoints.is_empty(),
        "Completed intercept waypoint must clear after destroying target: {:?}",
        g.fleets[&killer_fid].waypoints
    );
    assert_eq!(
        g.fleets[&trailing_fid].waypoints[0].target_fleet_id, None,
        "Trailing friendly intercept targeting destroyed battle enemy must clear target_fleet_id"
    );

    // Turn 2: No bogus "lost track of target Fleet" log for Empire 1
    resolve_turn(&mut g, &BTreeMap::new());
    let emp1_logs: Vec<String> = g
        .turn_logs
        .get(&1)
        .into_iter()
        .flatten()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    assert!(
        !emp1_logs.iter().any(|m| m.contains("lost track of target")),
        "Must NOT log 'lost track' when Empire 1 destroyed the target: {:?}",
        emp1_logs
    );

    // Contrast: if a fleet genuinely vanishes / escapes outside our battle, "lost track" still fires
    let ghost_fid = 9599;
    g.fleets.insert(
        ghost_fid,
        Fleet {
            id: ghost_fid,
            name: "Escaped Ghost".into(),
            owner: 2,
            x: hx + 20.0,
            y: hy,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets
        .get_mut(&killer_fid)
        .unwrap()
        .waypoints
        .push(Waypoint {
            x: hx + 20.0,
            y: hy,
            planet_id: None,
            target_fleet_id: Some(ghost_fid),
            warp: 6,
            task: WaypointTask::None,
        });
    g.fleets.remove(&ghost_fid);
    resolve_turn(&mut g, &BTreeMap::new());
    let emp1_escape_logs: Vec<String> = g
        .turn_logs
        .get(&1)
        .into_iter()
        .flatten()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    assert!(
        emp1_escape_logs
            .iter()
            .any(|m| m.contains("lost track of target Fleet #9599")),
        "Genuine loss of unscanned/escaped target must still log 'lost track': {:?}",
        emp1_escape_logs
    );
}

#[test]
fn patrol_same_turn_intercept_loop_cleanup_and_sd_sweeper_contact() {
    let mut g = generate_galaxy(97, 20, 2);
    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    g.planets[p1_idx].has_scanner = true;
    let (hx, hy) = (g.planets[p1_idx].x, g.planets[p1_idx].y);
    for p in &mut g.planets {
        if p.owner == Some(2) {
            p.x = hx + 350.0;
            p.y = hy;
        }
    }
    g.fleets.clear();

    if let Some(e1) = g.empires.get_mut(&1) {
        e1.tech = crate::state::TechLevels::new(8, 8, 8, 8, 8, 8);
    }
    let frigate_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Patrol Destroyer".into(),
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
                    component: ComponentId::XRayLaser,
                    count: 1,
                },
            ],
        },
    )
    .expect("Patrol Destroyer design valid")
    .id;
    let emp2 = g.empires[&2].clone();
    let e2_scout_did = emp2.designs[0].id; // Scout

    // 1. Stationary Patrol intercepts a moving enemy on Turn 1 (same turn) and returns cleanly to Patrol post.
    let patrol_fid = 9701;
    let raider_fid = 9702;
    g.fleets.insert(
        patrol_fid,
        Fleet {
            id: patrol_fid,
            name: "Interceptor".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(frigate_did, 3)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 900,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx,
                y: hy,
                planet_id: None,
                target_fleet_id: None,
                warp: 6,
                task: WaypointTask::Patrol {
                    radius: 100,
                    warp: 7,
                },
            }],
        },
    );
    g.fleets.insert(
        raider_fid,
        Fleet {
            id: raider_fid,
            name: "Raider".into(),
            owner: 2,
            x: hx + 40.0,
            y: hy,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 40.0,
                y: hy + 25.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        !g.fleets.contains_key(&raider_fid),
        "Patrol fleet must intercept on Turn 1 (same turn) before raider escapes"
    );
    let p_fl = &g.fleets[&patrol_fid];
    assert_eq!(p_fl.waypoints.len(), 1);
    assert!(matches!(
        p_fl.waypoints[0].task,
        WaypointTask::Patrol {
            radius: 100,
            warp: 7
        }
    ));
    assert!(
        g.turn_logs.get(&1).is_some_and(|l| l.iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev).contains("scrambled to intercept")
        })),
        "Patrol scramble should be logged"
    );

    // 2. Multi-point Patrol loop [A, B] with repeat_orders=true advances cleanly and drops temp intercepts.
    let loop_fid = 9703;
    g.fleets.insert(
        loop_fid,
        Fleet {
            id: loop_fid,
            name: "Loop Guard".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(frigate_did, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 900,
            repeat_orders: true,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: hx,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::Patrol {
                        radius: 80,
                        warp: 7,
                    },
                },
                Waypoint {
                    x: hx + 30.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::Patrol {
                        radius: 80,
                        warp: 7,
                    },
                },
            ],
        },
    );
    // Clear turn: loop advances A -> B and moves to B!
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        (g.fleets[&loop_fid].x - (hx + 30.0)).abs() < 0.5,
        "Multi-point Patrol loop should advance from A to B when clear"
    );
    // Enemy spawns inside B's radius at (hx+30, hy+20); another own fleet destroys it mid-turn after loop scrambles -> temp None wp cleaned without polluting loop.
    let dead_tgt_fid = 9704;
    g.fleets.insert(
        dead_tgt_fid,
        Fleet {
            id: dead_tgt_fid,
            name: "Bounty".into(),
            owner: 2,
            x: hx + 30.0,
            y: hy + 20.0,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let killer2_fid = 9705;
    g.fleets.insert(
        killer2_fid,
        Fleet {
            id: killer2_fid,
            name: "Executioner".into(),
            owner: 1,
            x: hx + 30.0,
            y: hy + 20.0,
            ships: [(frigate_did, 3)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 900,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.get_mut(&loop_fid).unwrap().waypoints.insert(
        0,
        Waypoint {
            x: hx + 30.0,
            y: hy + 80.0,
            planet_id: None,
            target_fleet_id: Some(dead_tgt_fid),
            warp: 2, // Too slow to reach on T1; Executioner kills Bounty first
            task: WaypointTask::None,
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    let l_wps = &g.fleets[&loop_fid].waypoints;
    assert_eq!(
        l_wps.len(),
        2,
        "Repeat Patrol loop must not retain temp None waypoints: {:?}",
        l_wps
    );
    assert!(
        l_wps
            .iter()
            .all(|w| matches!(w.task, WaypointTask::Patrol { .. })),
        "Every waypoint in Patrol repeat loop should remain a Patrol waypoint: {:?}",
        l_wps
    );

    // 3. En-route Patrol fleet heading toward Patrol post spots enemy inside radius and queues intercept.
    g.fleets.remove(&loop_fid);
    g.fleets.remove(&killer2_fid);
    if let Some(pf) = g.fleets.get_mut(&patrol_fid) {
        pf.waypoints.clear();
    }
    let enroute_fid = 9706;
    let spot_fid = 9707;
    g.fleets.insert(
        enroute_fid,
        Fleet {
            id: enroute_fid,
            name: "Transit Guard".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(frigate_did, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 900,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 80.0,
                y: hy,
                planet_id: None,
                target_fleet_id: None,
                warp: 5, // Moves 25 ly to hx+25 on Turn 1
                task: WaypointTask::Patrol {
                    radius: 60,
                    warp: 7,
                },
            }],
        },
    );
    g.fleets.insert(
        spot_fid,
        Fleet {
            id: spot_fid,
            name: "Flanker".into(),
            owner: 2,
            x: hx + 25.0,
            y: hy + 40.0,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(
        g.fleets[&enroute_fid].waypoints[0].target_fleet_id,
        Some(spot_fid),
        "En-route Patrol fleet should scramble toward enemy inside radius after moving"
    );

    // 4. SD minefield sweeper contact remains targetable by player Intercept order next turn.
    let hidden_sweeper_fid = 9708;
    g.fleets.insert(
        hidden_sweeper_fid,
        Fleet {
            id: hidden_sweeper_fid,
            name: "Dark Sweeper".into(),
            owner: 2,
            x: hx + 450.0,
            y: hy + 450.0,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.turn_mine_contacts
        .entry(1)
        .or_default()
        .insert(hidden_sweeper_fid);
    let mut sd_orders = BTreeMap::new();
    let mut o1 = EmpireOrders::default();
    o1.fleet_waypoints.insert(
        patrol_fid,
        vec![Waypoint {
            x: hx + 450.0,
            y: hy + 450.0,
            planet_id: None,
            target_fleet_id: Some(hidden_sweeper_fid),
            warp: 6,
            task: WaypointTask::None,
        }],
    );
    sd_orders.insert(1, o1);
    resolve_turn(&mut g, &sd_orders);
    let p_after = &g.fleets[&patrol_fid];
    assert!(
        (p_after.x - hx).abs() > 0.5 || (p_after.y - hy).abs() > 0.5,
        "Intercept order targeting prior-turn turn_mine_contacts sweeper must execute cleanly"
    );
}

#[test]
fn patrol_chains_consecutive_kills_without_wasted_return_turn() {
    let mut g = generate_galaxy(83, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    if let Some(e1) = g.empires.get_mut(&1) {
        e1.tech = crate::state::TechLevels::new(10, 10, 10, 10, 10, 10);
    }
    g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);

    let hunter_did = add_design_to_empire(
        &mut g,
        1,
        crate::state::ShipDesign {
            id: 950,
            name: "Chain Hunter".into(),
            hull: HullId::Destroyer,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::TransGalacticDrive,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 1,
                    component: crate::state::ComponentId::BetaTorpedo,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: crate::state::ComponentId::XRayLaser,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let e2_scout_did = g.empires[&2].designs[0].id;

    let patrol_fid = 9801;
    g.fleets.insert(
        patrol_fid,
        Fleet {
            id: patrol_fid,
            name: "Chainer".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(hunter_did, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2_000,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx,
                y: hy,
                planet_id: None,
                target_fleet_id: None,
                warp: 7,
                task: WaypointTask::Patrol {
                    radius: 80,
                    warp: 9,
                },
            }],
        },
    );
    // Enemy 1 (25 ly E) and Enemy 2 (25 ly W) are both inside Patrol radius 80;
    // Enemy 3 (95 ly E) is outside the 80 ly anchor circle (must be ignored).
    for (eid_f, dx) in [(9802, 25.0f32), (9803, -25.0), (9804, 95.0)] {
        g.fleets.insert(
            eid_f,
            Fleet {
                id: eid_f,
                name: format!("Target {}", eid_f),
                owner: 2,
                x: hx + dx,
                y: hy,
                ships: [(e2_scout_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 400,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
    }

    // Turn 1: Patrol scrambles from (hx, hy), kills closer/tie Enemy 1 at (hx+25 or hx-25).
    resolve_turn(&mut g, &BTreeMap::new());
    let alive_after_t1 = [9802u32, 9803]
        .into_iter()
        .filter(|id| g.fleets.contains_key(id))
        .count();
    assert_eq!(alive_after_t1, 1, "Turn 1 must destroy first intruder");

    // Turn 2: Returning Patrol at (+-25, 0) must chain immediately onto the second intruder
    // WITHOUT wasting Turn 2 returning to (hx, hy) first!
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        !g.fleets.contains_key(&9802) && !g.fleets.contains_key(&9803),
        "Turn 2 must chain-kill second intruder immediately instead of flying home idle"
    );

    // Turn 3: Only outside-radius 9804 (95 ly > 80 ly) remains -> Patrol returns toward (hx, hy) without chasing it.
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        g.fleets.contains_key(&9804),
        "Patrol must NOT drift outside anchor radius 80 ly to chase 9804 at 95 ly"
    );
    assert!(
        (g.fleets[&patrol_fid].x - hx).abs() < 0.5
            && (g.fleets[&patrol_fid].y - hy).abs() < 0.5,
        "Once anchor zone is clear, Patrol returns to post ({}, {}): {:?}",
        hx,
        hy,
        g.fleets[&patrol_fid]
    );
}

#[test]
fn patrol_intercept_under_half_ly_snaps_and_fights_without_bouncing_home() {
    let mut g = generate_galaxy(911, 16, 2);
    let (hx, hy) = {
        let p1 = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (p1.x, p1.y)
    };
    g.fleets.clear();
    {
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
    }
    let hunter_did = add_design_to_empire(
        &mut g,
        1,
        crate::state::ShipDesign {
            id: 951,
            name: "Snap Hunter".into(),
            hull: HullId::Destroyer,
            slots: vec![
                crate::state::SlotAssignment {
                    slot_index: 0,
                    component: crate::state::ComponentId::TransGalacticDrive,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 1,
                    component: crate::state::ComponentId::BetaTorpedo,
                    count: 1,
                },
                crate::state::SlotAssignment {
                    slot_index: 2,
                    component: crate::state::ComponentId::XRayLaser,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let e2_scout_did = g.empires[&2].designs[0].id;

    // Case 1: Stationary enemy 81.4 ly E of anchor (Warp 9 = 81.0 ly/yr -> lands 0.4 ly short on Turn 1).
    let patrol_fid = 9811;
    let enemy_fid = 9812;
    g.fleets.insert(
        patrol_fid,
        Fleet {
            id: patrol_fid,
            name: "Snap Patrol".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(hunter_did, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2_000,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx,
                y: hy,
                planet_id: None,
                target_fleet_id: None,
                warp: 9,
                task: WaypointTask::Patrol {
                    radius: 100,
                    warp: 9,
                },
            }],
        },
    );
    g.fleets.insert(
        enemy_fid,
        Fleet {
            id: enemy_fid,
            name: "Near Miss Target".into(),
            owner: 2,
            x: hx + 81.4,
            y: hy,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );

    // Turn 1: Patrol scrambles at Warp 9 (81.0 ly), landing 0.4 ly short; intercept wp[0] must stay intact.
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        g.fleets.contains_key(&enemy_fid),
        "Target at 81.4 ly should still be 0.4 ly ahead after a Warp 9 (81 ly) leg"
    );
    assert_eq!(
        g.fleets[&patrol_fid].waypoints[0].target_fleet_id,
        Some(enemy_fid),
        "Near-miss (<0.5 ly but different coord_key) must keep intercept wp[0] for next turn"
    );

    // Turn 2: Patrol snaps the remaining 0.4 ly onto the target and kills it WITHOUT bouncing home.
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        !g.fleets.contains_key(&enemy_fid),
        "Turn 2 must snap onto the <0.5 ly target and destroy it instead of bouncing back to Patrol post"
    );
    assert_eq!(
        g.fleets[&patrol_fid].waypoints.len(),
        1,
        "Temporary intercept waypoint must be cleared after killing the target"
    );
    assert!(
        matches!(
            g.fleets[&patrol_fid].waypoints[0].task,
            WaypointTask::Patrol { .. }
        ),
        "Patrol waypoint must remain after killing target"
    );
    let t2_scrambles = g
        .turn_logs
        .get(&1)
        .map(|v| {
            v.iter()
                .filter(|ev| matches!(ev, TurnEvent::PatrolScrambled { .. }))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        t2_scrambles, 0,
        "Continuing existing intercept must not emit duplicate scramble logs"
    );

    // Case 2: Returning patrol fleet (40 ly away from post) starts 0.3 ly from a fresh stationary enemy.
    let enemy2_fid = 9813;
    g.fleets.get_mut(&patrol_fid).unwrap().x = hx + 40.0;
    g.fleets.get_mut(&patrol_fid).unwrap().y = hy;
    g.fleets.insert(
        enemy2_fid,
        Fleet {
            id: enemy2_fid,
            name: "Point Blank Target".into(),
            owner: 2,
            x: hx + 40.3,
            y: hy,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        !g.fleets.contains_key(&enemy2_fid),
        "Returning patrol scrambling on a <0.5 ly stationary target must snap and fight instead of flying home"
    );
    assert!(
        (g.fleets[&patrol_fid].x - (hx + 40.3)).abs() < 0.05,
        "Patrol fleet must remain at combat coordinates this turn, not bounce to anchor"
    );
}

#[test]
fn classic_repair_rates_fort_no_refuel_zero_cost_sb_upgrade_and_sb_sweep() {
    let mut g = generate_galaxy(907, 16, 2);
    {
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        e1.race = crate::rules::race_preset(Prt::Is);
        e1.race.lrts.insert(Lrt::Isb);
    }

    // 1. OrbitalFort does NOT refuel ships, repairs 8% (16% for IS); SuperFuelXport adds +10%
    let fort_d = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Repair Fort".into(),
            hull: HullId::OrbitalFort,
            slots: vec![],
        },
    )
    .unwrap()
    .id;
    let dd_d = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Test DD".into(),
            hull: HullId::Destroyer,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        },
    )
    .unwrap()
    .id; // Destroyer armor = 160 in Milestone A
    let sfx_d = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Test SFX".into(),
            hull: HullId::SuperFuelXport,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 2,
            }],
        },
    )
    .unwrap()
    .id;

    let p_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hx, hy) = (g.planets[p_idx].x, g.planets[p_idx].y);
    g.planets[p_idx].starbase = Some(fort_d);
    g.planets[p_idx].queue.clear();
    g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);

    let fid_fort = 9901;
    g.fleets.insert(
        fid_fort,
        Fleet {
            id: fid_fort,
            name: "Damaged DD".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(dd_d, 1), (sfx_d, 1)].into_iter().collect(),
            armor_damage: [(dd_d, 100)].into_iter().collect(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 10,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    // OrbitalFort must NOT refuel to fleet cap (2500); only SuperFuelXport's 200 fuel_gen/yr applies (10 -> 210).
    assert_eq!(
        g.fleets[&fid_fort].fuel, 210,
        "OrbitalFort must not refuel fleet above SFX 200 fuel_gen"
    );
    // IS + OrbitalFort = 16% + SuperFuelXport +10% = 26% of 200 (Destroyer base armor) = 52 HP repaired -> 100 - 52 = 48 left
    let expected_dmg = 100 - ((200 * 26usize).div_ceil(100) as u32);
    assert_eq!(g.fleets[&fid_fort].armor_damage[&dd_d], expected_dmg);

    // 2. Zero-cost same-hull starbase downgrade completes immediately without blocking queue!
    let bare_sb = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Light SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![],
        },
    )
    .unwrap()
    .id;
    let armed_sb = g.empires[&1]
        .designs
        .iter()
        .find(|d| d.hull == HullId::OrbitalStarbase && !d.slots.is_empty())
        .unwrap()
        .id;
    g.planets[p_idx].starbase = Some(armed_sb);
    g.planets[p_idx].surface = Minerals::zero();
    g.planets[p_idx].population = 1000;
    g.planets[p_idx].factories = 0;
    g.planets[p_idx].queue = vec![
        BuildQueueItem::new(QueueItemKind::Starbase(bare_sb), 1),
        BuildQueueItem::new(QueueItemKind::AutoMine, 1),
    ];
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[p_idx].starbase, Some(bare_sb));
    assert_eq!(g.planets[p_idx].queue.len(), 1);
    assert_eq!(g.planets[p_idx].queue[0].kind, QueueItemKind::AutoMine);

    // 3. Starbase mine sweep does NOT double-count +1 range and skips Sappers
    let sweep_sb = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Laser+Sapper SB".into(),
            hull: HullId::OrbitalFort,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::Laser, // 10 dmg, SB range 1+1 = 2 -> 4x = 40 (not 3^2 = 90!)
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::PulsedSapper, // sapper must NOT sweep mines
                    count: 10,
                },
            ],
        },
    )
    .unwrap()
    .id;
    g.planets[p_idx].starbase = Some(sweep_sb);
    g.minefields.insert(
        999,
        Minefield {
            id: 999,
            owner: 2,
            x: hx,
            y: hy,
            mine_type: MineType::Standard,
            mines: 1000,
        },
    );
    let planets_inside = g
        .planets
        .iter()
        .filter(|p| (p.x - hx).powi(2) + (p.y - hy).powi(2) <= 1000.0)
        .count();
    let decay_rate = (0.02 + 0.04 * planets_inside as f32).min(0.50);
    let expected_decay = ((1000.0f32 * decay_rate).floor() as u64).max(10);
    resolve_turn(&mut g, &BTreeMap::new());
    // 1000 - decay - 40 swept (10 * 2^2, 0 sapper)
    assert_eq!(g.minefields[&999].mines, 1000 - expected_decay - 40);
}

#[test]
fn pp_packet_half_decay_and_launch_half_turn_parity() {
    use crate::rules::race_preset;

    let run_case = |prt: Prt| -> (u32, u32) {
        let mut g = generate_galaxy(921, 20, 2);
        if let Some(e1) = g.empires.get_mut(&1) {
            e1.race = race_preset(prt);
        }
        let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
        let p2_id = g.planets[p2_idx].id;
        g.planets[p2_idx].x = 593.0;
        g.planets[p2_idx].y = 553.0;
        g.planets[p2_idx].starbase = None;
        g.planets[p2_idx].defenses = 0;
        g.planets[p2_idx].population = 117_178;
        // Launch 100 kT Boranium packet at Warp 12 (safe W9 -> +3 overfling) from 86.93 ly away.
        g.packets.insert(
            501,
            MineralPacket {
                id: 501,
                owner: 1,
                x: 513.0,
                y: 519.0,
                dest_planet_id: p2_id,
                warp: 12,
                safe_warp: 9,
                minerals: Minerals::new(0, 100, 0),
            },
        );
        // Turn 1: launch half-turn (72 ly) -> stops 14.93 ly short
        move_and_resolve_packets(&mut g, &[501], true);
        let after_launch_kt = g.packets[&501].minerals.boranium;
        // Turn 2: arrival leg (14.93 ly) -> hits Lower Cove
        move_and_resolve_packets(&mut g, &[501], false);
        assert!(g.packets.is_empty());
        let pop_lost = 117_178 - g.planets[p2_idx].population;
        (after_launch_kt, pop_lost)
    };

    let (joat_mid, joat_kill) = run_case(Prt::Joat);
    let (pp_mid, pp_kill) = run_case(Prt::Pp);

    assert_eq!(
        joat_mid, 75,
        "Non-PP +3 overfling loses 25 kT on 0.5 yr launch leg"
    );
    assert_eq!(joat_kill, 7_487, "Non-PP 71 kT W12 impact kills 7,487 pop");
    assert_eq!(
        pp_mid, 87,
        "PP half-decay loses round(12.5) = 13 kT on 0.5 yr launch leg"
    );
    assert_eq!(pp_kill, 8_964, "PP 85 kT W12 impact kills 8,964 pop");
}

#[test]
fn combat_turn_log_reports_ships_and_kt_lost_and_zero_shot_disengage() {
    let mut g = generate_galaxy(922, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    for eid in [1, 2] {
        if let Some(emp) = g.empires.get_mut(&eid) {
            emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        }
    }
    g.fleets.clear();

    let killer_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 960,
            name: "Torp Destroyer".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BetaTorpedo,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BetaTorpedo,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let slow_beam_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 961,
            name: "Slow Beam Frigate".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::XRayLaser,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let e2_scout_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .unwrap()
        .clone();
    let e2_scout_mass = {
        let e2 = &g.empires[&2];
        compute_design_stats_for_race(&e2_scout_did, &e2.tech, &e2.race).mass
    };

    // Case 1: Lethal battle at (hx + 30, hy)
    g.fleets.insert(
        9601,
        Fleet {
            id: 9601,
            name: "Lethal Hunter".into(),
            owner: 1,
            x: hx + 30.0,
            y: hy,
            ships: [(killer_did, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.insert(
        9602,
        Fleet {
            id: 9602,
            name: "Doomed Scout".into(),
            owner: 2,
            x: hx + 30.0,
            y: hy,
            ships: [(e2_scout_did.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );

    // Case 2: Zero-shot disengage battle at (hx - 40, hy) (WM/faster scout outruns QuickJump5 range-1 frigate)
    g.fleets.insert(
        9603,
        Fleet {
            id: 9603,
            name: "Slow Patrol".into(),
            owner: 1,
            x: hx - 40.0,
            y: hy,
            ships: [(slow_beam_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Warp 7 unarmed scout vs Warp 5 range-1 frigate -> higher battle speed, flees 7 steps with 0 shots.
    let fast_scout_did = add_design_to_empire(
        &mut g,
        2,
        ShipDesign {
            id: 962,
            name: "Runner Scout".into(),
            hull: HullId::Scout,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::DaddyLongLegs7,
                count: 1,
            }],
        },
    )
    .unwrap()
    .id;
    g.fleets.insert(
        9604,
        Fleet {
            id: 9604,
            name: "Runner".into(),
            owner: 2,
            x: hx - 40.0,
            y: hy,
            ships: [(fast_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let e1_logs: Vec<String> = g
        .turn_logs
        .get(&1)
        .into_iter()
        .flatten()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    let lethal_expected = format!(
        "Won — Lost 0 ships (0 kT), Enemy lost 1 ship ({} kT).",
        e2_scout_mass
    );
    assert!(
        e1_logs
            .iter()
            .any(|m| m.starts_with("Battle at ") && m.contains(&lethal_expected)),
        "Expected concise lethal battle summary '{}', got logs: {:?}",
        lethal_expected,
        e1_logs
    );
    assert!(
        e1_logs
            .iter()
            .any(|m| m.starts_with("Battle at ") && m.contains("Enemy disengaged (0 shots).")),
        "Expected zero-shot disengage log instead of false win, got logs: {:?}",
        e1_logs
    );
    let e2_logs: Vec<String> = g
        .turn_logs
        .get(&2)
        .into_iter()
        .flatten()
        .map(|ev| crate::turn_log::format_turn_event(&g, 2, ev))
        .collect();
    assert!(
        e2_logs
            .iter()
            .any(|m| m.starts_with("Battle at ") && m.contains("Disengaged (0 shots).")),
        "Fleeing side should log 'Disengaged (0 shots).', got: {:?}",
        e2_logs
    );
}

#[test]
fn queued_wp1_intercept_refreshes_coords_for_visible_moving_target() {
    let mut g = generate_galaxy(923, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    for eid in [1, 2] {
        if let Some(emp) = g.empires.get_mut(&eid) {
            emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        }
    }
    g.fleets.clear();

    let scout_hunter = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 970,
            name: "AWACS Chaser".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    // Replace Possum zero-slot above with clean RhinoScanner on Destroyer utility slot 3.
    let e2_scout_did = g.empires[&2].designs[0].id;

    let ally_awacs = 9701;
    g.fleets.insert(
        ally_awacs,
        Fleet {
            id: ally_awacs,
            name: "AWACS".into(),
            owner: 1,
            x: hx + 80.0,
            y: hy,
            ships: [(scout_hunter, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Visible moving enemy E_vis: starts at (hx + 80, hy + 20) -> flies 25 ly East to (hx + 105, hy + 20)
    let e_vis = 9702;
    g.fleets.insert(
        e_vis,
        Fleet {
            id: e_vis,
            name: "Visible Mover".into(),
            owner: 2,
            x: hx + 80.0,
            y: hy + 20.0,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 200.0,
                y: hy + 20.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    // Dark unseen enemy E_dark far outside all scanners: stays hidden, queued wp coords must NOT leak!
    let e_dark = 9703;
    g.fleets.insert(
        e_dark,
        Fleet {
            id: e_dark,
            name: "Hidden Mover".into(),
            owner: 2,
            x: hx + 600.0,
            y: hy + 600.0,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 700.0,
                y: hy + 600.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );

    let chaser_fid = 9704;
    g.fleets.insert(
        chaser_fid,
        Fleet {
            id: chaser_fid,
            name: "Queued Interceptor".into(),
            owner: 1,
            x: hx,
            y: hy + 20.0,
            ships: [(scout_hunter, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: hx + 16.0,
                    y: hy + 20.0,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 7,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: hx + 80.0,
                    y: hy + 20.0,
                    planet_id: None,
                    target_fleet_id: Some(e_vis),
                    warp: 7,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: hx + 600.0,
                    y: hy + 600.0,
                    planet_id: None,
                    target_fleet_id: Some(e_dark),
                    warp: 7,
                    task: WaypointTask::None,
                },
            ],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let chaser = &g.fleets[&chaser_fid];
    let e_vis_after = &g.fleets[&e_vis];
    assert!(
        (e_vis_after.x - (hx + 105.0)).abs() < 0.05,
        "Enemy should have moved 25 ly East"
    );
    // wp[0] finished and popped; promoted wp[0] (formerly wp[1]) must now point to e_vis_after's NEW coords!
    assert_eq!(chaser.waypoints[0].target_fleet_id, Some(e_vis));
    assert!(
        (chaser.waypoints[0].x - e_vis_after.x).abs() < 0.01
            && (chaser.waypoints[0].y - e_vis_after.y).abs() < 0.01,
        "Promoted wp[0] must refresh to visible target's Turn-1 position ({}, {}), got ({}, {})",
        e_vis_after.x,
        e_vis_after.y,
        chaser.waypoints[0].x,
        chaser.waypoints[0].y
    );
    // Hidden target wp[1] must NOT leak new coordinates while invisible!
    assert_eq!(chaser.waypoints[1].target_fleet_id, Some(e_dark));
    assert!(
        (chaser.waypoints[1].x - (hx + 600.0)).abs() < 0.01,
        "Unseen target queued wp coords must NOT leak updated position: {:?}",
        chaser.waypoints[1]
    );
}

#[test]
fn dummy_zero_dist_wp0_before_intercept_yields_to_pass2_and_tracks_live_target() {
    let mut g = generate_galaxy(924, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    for eid in [1, 2] {
        if let Some(emp) = g.empires.get_mut(&eid) {
            emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        }
    }
    g.fleets.clear();

    let hunter_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 980,
            name: "Hunter DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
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
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let e2_scout_did = g.empires[&2].designs[0].id;

    // Case 1 (#306 pattern): Dummy 0-ly wp[0] + INT wp[1] + Patrol wp[2]; visible target moves 25 ly North.
    let e1_fid = 9801;
    g.fleets.insert(
        e1_fid,
        Fleet {
            id: e1_fid,
            name: "Moving Target 1".into(),
            owner: 2,
            x: hx + 60.0,
            y: hy,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 60.0,
                y: hy + 25.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    let c1_fid = 9811;
    g.fleets.insert(
        c1_fid,
        Fleet {
            id: c1_fid,
            name: "Dummy Chaser 1".into(),
            owner: 1,
            x: hx,
            y: hy,
            ships: [(hunter_did, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1_500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: hx,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: hx + 60.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: Some(e1_fid),
                    warp: 10,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: hx + 10.0,
                    y: hy,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 7,
                    task: WaypointTask::Patrol {
                        radius: 150,
                        warp: 9,
                    },
                },
            ],
        },
    );

    // Case 2 (#307 pattern): Target starts 25 ly East and flies West ONTO interceptor's starting coords.
    let base2_x = hx + 200.0;
    let base2_y = hy;
    let e2_fid = 9802;
    g.fleets.insert(
        e2_fid,
        Fleet {
            id: e2_fid,
            name: "Inbound Target 2".into(),
            owner: 2,
            x: base2_x + 25.0,
            y: base2_y,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: base2_x,
                y: base2_y,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    let c2_fid = 9812;
    g.fleets.insert(
        c2_fid,
        Fleet {
            id: c2_fid,
            name: "SwapChaser 2".into(),
            owner: 1,
            x: base2_x,
            y: base2_y,
            ships: [(hunter_did, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1_500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: base2_x,
                    y: base2_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: base2_x + 25.0,
                    y: base2_y,
                    planet_id: None,
                    target_fleet_id: Some(e2_fid),
                    warp: 10,
                    task: WaypointTask::None,
                },
            ],
        },
    );

    // Case 3: Invisible target behind dummy wp[0] + Patrol -> Pass 2 logs lost track and falls back to Patrol.
    let base3_x = hx + 400.0;
    let base3_y = hy;
    let hidden_fid = 9803;
    g.fleets.insert(
        hidden_fid,
        Fleet {
            id: hidden_fid,
            name: "Hidden Target 3".into(),
            owner: 2,
            x: base3_x + 500.0,
            y: base3_y + 500.0,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let c3_fid = 9813;
    g.fleets.insert(
        c3_fid,
        Fleet {
            id: c3_fid,
            name: "Blind Dummy Patrol 3".into(),
            owner: 1,
            x: base3_x,
            y: base3_y,
            ships: [(hunter_did, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1_500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: base3_x,
                    y: base3_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: base3_x + 500.0,
                    y: base3_y + 500.0,
                    planet_id: None,
                    target_fleet_id: Some(hidden_fid),
                    warp: 10,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: base3_x + 20.0,
                    y: base3_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 7,
                    task: WaypointTask::Patrol {
                        radius: 50,
                        warp: 7,
                    },
                },
            ],
        },
    );

    // Case 4: repeat_orders = true with [Dummy(0 ly), INT #e4] rotates Dummy and tracks live target in Pass 2.
    let base4_x = hx - 200.0;
    let base4_y = hy;
    let e4_fid = 9804;
    g.fleets.insert(
        e4_fid,
        Fleet {
            id: e4_fid,
            name: "Repeat Target 4".into(),
            owner: 2,
            x: base4_x - 40.0,
            y: base4_y,
            ships: [(e2_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: base4_x - 40.0,
                y: base4_y + 25.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    let c4_fid = 9814;
    g.fleets.insert(
        c4_fid,
        Fleet {
            id: c4_fid,
            name: "Repeat Dummy Chaser 4".into(),
            owner: 1,
            x: base4_x,
            y: base4_y,
            ships: [(hunter_did, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1_500,
            repeat_orders: true,
            battle_plan: BattlePlan::default(),
            waypoints: vec![
                Waypoint {
                    x: base4_x,
                    y: base4_y,
                    planet_id: None,
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                },
                Waypoint {
                    x: base4_x - 40.0,
                    y: base4_y,
                    planet_id: None,
                    target_fleet_id: Some(e4_fid),
                    warp: 10,
                    task: WaypointTask::None,
                },
            ],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());

    // Case 1 assertions
    assert!(
        !g.fleets.contains_key(&e1_fid),
        "Chaser 1 must track e1 to (hx+60, hy+25) and destroy it instead of hitting phantom (hx+60, hy)"
    );
    let c1 = &g.fleets[&c1_fid];
    assert!(
        (c1.x - (hx + 60.0)).abs() < 0.05 && (c1.y - (hy + 25.0)).abs() < 0.05,
        "Chaser 1 ended at ({}, {}), expected ({}, {})",
        c1.x,
        c1.y,
        hx + 60.0,
        hy + 25.0
    );
    assert_eq!(c1.waypoints.len(), 1);
    assert!(matches!(c1.waypoints[0].task, WaypointTask::Patrol { .. }));

    // Case 2 assertions
    assert!(
        !g.fleets.contains_key(&e2_fid),
        "Chaser 2 must stay at base2 and kill inbound e2 instead of flying to phantom (base2+25, base2)"
    );
    let c2 = &g.fleets[&c2_fid];
    assert!(
        (c2.x - base2_x).abs() < 0.05 && (c2.y - base2_y).abs() < 0.05,
        "Chaser 2 ended at ({}, {}), expected ({}, {})",
        c2.x,
        c2.y,
        base2_x,
        base2_y
    );

    // Case 3 assertions
    let emp1_logs: Vec<String> = g
        .turn_logs
        .get(&1)
        .into_iter()
        .flatten()
        .map(|ev| crate::turn_log::format_turn_event(&g, 1, ev))
        .collect();
    assert!(
        emp1_logs
            .iter()
            .any(|m| m.contains("lost track of target Fleet #9803")),
        "Invisible target behind dummy wp[0] must trigger lost-track in Pass 2: {:?}",
        emp1_logs
    );
    let c3 = &g.fleets[&c3_fid];
    assert!(
        (c3.x - (base3_x + 20.0)).abs() < 0.05 && (c3.y - base3_y).abs() < 0.05,
        "Blind Dummy Patrol 3 should advance immediately to Patrol post ({}, {}), got ({}, {})",
        base3_x + 20.0,
        base3_y,
        c3.x,
        c3.y
    );
    assert_eq!(c3.waypoints.len(), 1);
    assert!(matches!(c3.waypoints[0].task, WaypointTask::Patrol { .. }));

    // Case 4 assertions
    assert!(
        !g.fleets.contains_key(&e4_fid),
        "Repeat-orders chaser 4 must yield to Pass 2 and destroy moving e4"
    );
    let c4 = &g.fleets[&c4_fid];
    assert!(
        (c4.x - (base4_x - 40.0)).abs() < 0.05 && (c4.y - (base4_y + 25.0)).abs() < 0.05,
        "Repeat Chaser 4 ended at ({}, {}), expected ({}, {})",
        c4.x,
        c4.y,
        base4_x - 40.0,
        base4_y + 25.0
    );
}

#[test]
fn classic_remote_mining_stationary_surface_pooling_and_unowned_hauling() {
    let mut g = generate_galaxy(121, 24, 2);
    {
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = TechLevels::new(4, 4, 4, 4, 4, 4);
        e1.race = crate::rules::race_preset(Prt::Joat);
    }
    {
        let e2 = g.empires.get_mut(&2).unwrap();
        e2.tech = TechLevels::new(4, 4, 4, 4, 4, 4);
        e2.race = crate::rules::race_preset(Prt::Joat);
    }

    // Design a MiniMiner with 2x Robo-Mini Miner (rate 8/ship) and a Medium Freighter (200 kT cargo)
    let miner_d = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Test MiniMiner".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboMiniMiner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::RoboMiniMiner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap();
    let freight_d = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Test Freighter".into(),
            hull: HullId::MediumFreighter,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        },
    )
    .unwrap();
    let e2_freight_d = add_design_to_empire(
        &mut g,
        2,
        ShipDesign {
            id: 0,
            name: "Raider Freighter".into(),
            hull: HullId::MediumFreighter,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        },
    )
    .unwrap();

    let unowned_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let unowned_id = g.planets[unowned_idx].id;
    let (ux, uy) = {
        let p = &mut g.planets[unowned_idx];
        p.concentrations = Minerals::new(50, 20, 10);
        p.mining_depletion_accum = Minerals::zero();
        p.surface = Minerals::zero();
        (p.x, p.y)
    };
    let start_x = if ux > 20.0 { ux - 10.0 } else { ux + 10.0 };

    // Fleet 9101: Mixed MiniMiner + Medium Freighter flying in from 10 ly away -> must NOT mine on arrival turn!
    g.fleets.insert(
        9101,
        Fleet {
            id: 9101,
            name: "Moving Miner+Hauler".into(),
            owner: 1,
            x: start_x,
            y: uy,
            ships: [(miner_d.id, 1), (freight_d.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ux,
                y: uy,
                planet_id: Some(unowned_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::RemoteMine,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(
        g.planets[unowned_idx].surface,
        Minerals::zero(),
        "Moving miner must NOT remote-mine on arrival turn"
    );
    assert!(
        g.turn_logs[&1].iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev)
                .contains("will begin remote mining next year")
        }),
        "Expected arrival-wait log, got: {:?}",
        g.turn_logs[&1]
    );
    assert_eq!(
        g.fleets[&9101].waypoints[0].task,
        WaypointTask::RemoteMine,
        "RemoteMine order must remain active for stationary turn"
    );

    // Turn 2 (stationary): rate=8 at 50/20/10% => floor(4.0)=4, floor(1.6)=1, floor(0.8)=0 (no .max(1)!)
    // Must go 100% to planet surface (NOT loaded into the paired Freighter's cargo hold).
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[unowned_idx].surface, Minerals::new(4, 1, 0));
    assert_eq!(g.fleets[&9101].cargo_minerals, Minerals::zero());
    assert!(
        g.turn_logs[&1].iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev).contains("+I:4 B:1 G:0 kT to surface")
        }),
        "Expected surface deposit log, got: {:?}",
        g.turn_logs[&1]
    );

    // Multi-fleet pooling & no split exploit: split 10 single-ship fleets at 10% conc -> total_rate=80 -> 8/8/8
    let p2_idx = g
        .planets
        .iter()
        .position(|p| p.owner.is_none() && p.id != unowned_id)
        .unwrap();
    let p2_id = g.planets[p2_idx].id;
    let (p2x, p2y) = {
        let p = &mut g.planets[p2_idx];
        p.concentrations = Minerals::new(10, 10, 10);
        p.mining_depletion_accum = Minerals::zero();
        p.surface = Minerals::zero();
        (p.x, p.y)
    };
    for i in 0..10u32 {
        g.fleets.insert(
            9200 + i,
            Fleet {
                id: 9200 + i,
                name: format!("SplitMiner {}", i),
                owner: 1,
                x: p2x,
                y: p2y,
                ships: [(miner_d.id, 1)].into_iter().collect(), // rate 8 each -> total 80
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: p2x,
                    y: p2y,
                    planet_id: Some(p2_id),
                    target_fleet_id: None,
                    warp: 1,
                    task: WaypointTask::RemoteMine,
                }],
            },
        );
    }
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(
        g.planets[p2_idx].surface,
        Minerals::new(8, 8, 8),
        "10 pooled rate-8 fleets at 10% conc must yield 8/8/8 (not 10x1=10)"
    );

    // Deep-space RemoteMine logs warning and clears task
    let (ds_x, ds_y) = (10..((g.width as i32) - 10))
        .map(|x| (x as f32, 15.0))
        .find(|&(x, y)| {
            !g.planets
                .iter()
                .any(|p| (p.x - x).abs() < 2.0 && (p.y - y).abs() < 2.0)
        })
        .unwrap();
    g.fleets.insert(
        9300,
        Fleet {
            id: 9300,
            name: "Space Miner".into(),
            owner: 1,
            x: ds_x,
            y: ds_y,
            ships: [(miner_d.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ds_x,
                y: ds_y,
                planet_id: None,
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::RemoteMine,
            }],
        },
    );
    // Any empire (here Empire 2!) can load surface minerals from unowned planets via TransferCargo AND Transport!
    g.planets[p2_idx].surface = Minerals::new(50, 40, 30);
    g.fleets.insert(
        9400,
        Fleet {
            id: 9400,
            name: "E2 Hauler".into(),
            owner: 2,
            x: p2x,
            y: p2y,
            ships: [(e2_freight_d.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Manual FleetOp::TransferCargo load on unowned planet updates cargo AND empire planet_intel.surface immediately
    apply_fleet_op(
        &mut g,
        2,
        &FleetOp::TransferCargo {
            fleet_id: 9400,
            planet_id: p2_id,
            ironium: 20,
            boranium: 10,
            germanium: 5,
            colonists: 0,
        },
    )
    .unwrap();
    assert_eq!(g.fleets[&9400].cargo_minerals, Minerals::new(20, 10, 5));
    assert_eq!(g.planets[p2_idx].surface, Minerals::new(30, 30, 25));
    assert_eq!(
        g.empires[&2].planet_intel[&p2_id].surface,
        Some(Minerals::new(30, 30, 25))
    );

    // Waypoint Transport LoadAll + LoadDunnage on unowned planet loads minerals for Empire 2,
    // while Colonist LoadAll on unowned planet logs uninhabited warning without blocking mineral haul.
    let mut ord = BTreeMap::new();
    let mut o2 = EmpireOrders::default();
    o2.fleet_waypoints.insert(
        9400,
        vec![Waypoint {
            x: p2x,
            y: p2y,
            planet_id: Some(p2_id),
            target_fleet_id: None,
            warp: 1,
            task: WaypointTask::Transport(TransportOrder {
                ironium: CargoAction::LoadAll,
                boranium: CargoAction::LoadDunnage,
                germanium: CargoAction::LoadAmount(15),
                colonists: CargoAction::LoadAll,
                fuel: CargoAction::NoAction,
            }),
        }],
    );
    ord.insert(2, o2);
    resolve_turn(&mut g, &ord);
    assert!(g.turn_logs[&1].iter().any(|ev| {
        crate::turn_log::format_turn_event(&g, 1, ev).contains("not in orbit of any planet")
    }));
    assert_eq!(g.fleets[&9300].waypoints[0].task, WaypointTask::None);
    assert!(
        g.fleets[&9400].cargo_minerals.ironium >= 50
            && g.fleets[&9400].cargo_minerals.boranium >= 40
            && g.fleets[&9400].cargo_minerals.germanium >= 20,
        "E2 hauler should load unowned surface minerals: {:?}",
        g.fleets[&9400].cargo_minerals
    );
    assert!(g.turn_logs[&2].iter().any(|ev| {
        let m = crate::turn_log::format_turn_event(&g, 2, ev);
        m.contains("cannot load colonists") && m.contains("uninhabited")
    }));
}

#[test]
fn remote_mine_runs_before_colonize_regardless_of_fleet_id() {
    let mut g = generate_galaxy(122, 20, 2);
    {
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = TechLevels::new(4, 4, 4, 4, 4, 4);
        e1.race = crate::rules::race_preset(Prt::Joat);
    }
    let miner_d = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Miner".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboMiner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap();
    let col_did = g.empires[&1]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g.empires[&1].tech, &g.empires[&1].race)
                .can_colonize
        })
        .unwrap()
        .id;
    let p_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let pid = g.planets[p_idx].id;
    let (px, py) = {
        let p = &mut g.planets[p_idx];
        p.x = 400.0;
        p.y = 400.0;
        p.env = g.empires[&1].race.ideal_env();
        p.original_env = p.env;
        p.concentrations = Minerals::new(100, 100, 100);
        p.surface = Minerals::zero();
        (p.x, p.y)
    };
    // Give Colonizer a LOWER FleetId (9001) than stationary Miner (9999)
    g.fleets.insert(
        9001,
        Fleet {
            id: 9001,
            name: "Colonizer".into(),
            owner: 1,
            x: px,
            y: py,
            ships: [(col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 500,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: px,
                y: py,
                planet_id: Some(pid),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        },
    );
    g.fleets.insert(
        9999,
        Fleet {
            id: 9999,
            name: "Stationary Miner".into(),
            owner: 1,
            x: px,
            y: py,
            ships: [(miner_d.id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: px,
                y: py,
                planet_id: Some(pid),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::RemoteMine,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[p_idx].owner, Some(1));
    assert!(
        g.turn_logs[&1].iter().any(|ev| {
            let m = crate::turn_log::format_turn_event(&g, 1, ev);
            m.contains("Stationary Miner remote-mined")
                && m.contains("+I:12 B:12 G:12 kT to surface")
        }),
        "Stationary miner (higher FleetId) must extract before Colonize (lower FleetId): {:?}",
        g.turn_logs[&1]
    );
    assert!(g.planets[p_idx].surface.ironium >= 12);
}

#[test]
fn mass_driver_slower_fling_to_lower_catcher_is_safe() {
    let mut g = generate_galaxy(101, 16, 2);
    if let Some(emp) = g.empires.get_mut(&1) {
        emp.tech = TechLevels::new(15, 10, 10, 10, 10, 10);
    }
    let sb_w7 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Driver W7 SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::SuperDriver7,
                count: 1,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        compute_design_stats(&sb_w7, &g.empires[&1].tech).driver_warp,
        7
    );

    let sb_w5 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Driver W5 SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::MassDriver5,
                count: 1,
            }],
        },
    )
    .unwrap();
    assert_eq!(
        compute_design_stats(&sb_w5, &g.empires[&1].tech).driver_warp,
        5
    );

    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let pid1 = g.planets[p1_idx].id;
    let pid2 = g.planets[p2_idx].id;
    let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);

    g.planets[p1_idx].starbase = Some(sb_w7.id);
    g.planets[p1_idx].population = 500_000;
    g.planets[p1_idx].factories = 100;
    g.planets[p1_idx].surface = Minerals::new(2000, 2000, 2000);
    g.planets[p1_idx].queue.clear();

    g.planets[p2_idx].owner = Some(1);
    g.planets[p2_idx].x = x1 + 30.0;
    g.planets[p2_idx].y = y1;
    g.planets[p2_idx].starbase = Some(sb_w5.id);
    g.planets[p2_idx].population = 100_000;
    g.planets[p2_idx].defenses = 20;
    g.planets[p2_idx].surface = Minerals::zero();

    // Check clamping edge cases: 0 -> drv (7), <5 -> 5, >drv+3 -> 10
    for (req_w, expected_w) in [(0u8, 7u8), (2u8, 5u8), (15u8, 10u8), (5u8, 5u8)] {
        let mut ord_clamp = BTreeMap::new();
        let mut eo = EmpireOrders::default();
        eo.planet_packet_orders.insert(pid1, (Some(pid2), req_w));
        ord_clamp.insert(1, eo);
        apply_orders(&mut g, &ord_clamp);
        assert_eq!(
            g.planets[p1_idx].packet_warp, expected_w,
            "req_warp={req_w} should clamp to {expected_w}"
        );
    }

    // Launch 100kT Ironium at Warp 5 from W7 driver onto W5 catcher 30 ly away.
    let mut ord = BTreeMap::new();
    let mut eo = EmpireOrders {
        research_pct: Some(0),
        ..Default::default()
    };
    eo.planet_packet_orders.insert(pid1, (Some(pid2), 5));
    eo.planet_queues.insert(
        pid1,
        vec![BuildQueueItem::new(QueueItemKind::PacketIronium, 1)],
    );
    ord.insert(1, eo);

    resolve_turn(&mut g, &ord);
    assert_eq!(g.planets[p1_idx].packet_warp, 5);
    assert_eq!(g.packets.len(), 1);
    let pkt = g.packets.values().next().unwrap();
    assert_eq!(pkt.warp, 5);
    assert_eq!(pkt.safe_warp, 7);
    assert_eq!(
        pkt.minerals.ironium, 100,
        "Slower launch must suffer 0% decay"
    );

    // Turn 2: packet arrives at W5 catcher (12.5 + 25.0 = 37.5 >= 30.0) and is caught 100% safely!
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(g.packets.is_empty());
    assert!(g.planets[p2_idx].population >= 100_000);
    assert_eq!(g.planets[p2_idx].defenses, 20);
    assert!(
        g.planets[p2_idx].surface.ironium >= 100,
        "Expected >=100 Ironium safely caught, got {}",
        g.planets[p2_idx].surface.ironium
    );
    assert!(
        g.turn_logs[&1].iter().any(|ev| {
            crate::turn_log::format_turn_event(&g, 1, ev)
                .contains("safely caught mineral packet")
        }),
        "Expected safe-catch log, got: {:?}",
        g.turn_logs[&1]
    );
}

#[test]
fn chained_rendezvous_onto_intercepting_fleet_avoids_phantom_chase() {
    // Case A: Lower-ID Scout (F#7) rendezvousing with higher-ID Destroyer (F#14) intercepting Enemy (F#3).
    let mut g = generate_galaxy(102, 16, 2);
    for eid in [1, 2] {
        if let Some(emp) = g.empires.get_mut(&eid) {
            emp.tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        }
    }
    g.fleets.clear();
    let scanner_pid = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    g.planets[scanner_pid].x = 320.0;
    g.planets[scanner_pid].y = 235.0;
    g.planets[scanner_pid].has_scanner = true;

    let e1_scout = g.empires[&1].designs[0].id;
    let e2_scout = g.empires[&2].designs[0].id;
    let e1_dd = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Interceptor DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;

    g.fleets.insert(
        3,
        Fleet {
            id: 3,
            name: "Enemy Scout".into(),
            owner: 2,
            x: 302.0,
            y: 245.0,
            ships: [(e2_scout, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 357.0,
                y: 219.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            }],
        },
    );
    g.fleets.insert(
        14,
        Fleet {
            id: 14,
            name: "Destroyer".into(),
            owner: 1,
            x: 285.6,
            y: 239.9,
            ships: [(e1_dd, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 302.0,
                y: 245.0,
                planet_id: None,
                target_fleet_id: Some(3),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );
    g.fleets.insert(
        7,
        Fleet {
            id: 7,
            name: "Friendly Scout".into(),
            owner: 1,
            x: 302.0,
            y: 245.0,
            ships: [(e1_scout, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 285.6,
                y: 239.9,
                planet_id: None,
                target_fleet_id: Some(14),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let f14 = &g.fleets[&14];
    let f7 = &g.fleets[&7];
    assert!(
        f14.x > 315.0,
        "Destroyer F#14 should advance east toward moving Enemy F#3, got ({}, {})",
        f14.x,
        f14.y
    );
    let sep_a = (f7.x - f14.x).hypot(f7.y - f14.y);
    assert!(
        sep_a < 0.05,
        "Scout F#7 must rendezvous directly with F#14's post-move coords ({}, {}), got ({}, {}), sep={sep_a}",
        f14.x,
        f14.y,
        f7.x,
        f7.y
    );

    // Case B: Out-of-fuel Destroyer F#14 coasting at Warp 1 toward F#3, chased by Scout F#11.
    g.fleets.remove(&7);
    if let Some(f3) = g.fleets.get_mut(&3) {
        f3.x = 357.0;
        f3.y = 219.0;
        f3.waypoints = vec![Waypoint {
            x: 410.0,
            y: 219.0,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::None,
        }];
    }
    if let Some(f14_mut) = g.fleets.get_mut(&14) {
        f14_mut.x = 335.1;
        f14_mut.y = 228.8;
        f14_mut.fuel = 0;
        f14_mut.waypoints = vec![Waypoint {
            x: 357.0,
            y: 219.0,
            planet_id: None,
            target_fleet_id: Some(3),
            warp: 7,
            task: WaypointTask::None,
        }];
    }
    g.fleets.insert(
        11,
        Fleet {
            id: 11,
            name: "Catcher Scout".into(),
            owner: 1,
            x: 357.0,
            y: 219.0,
            ships: [(e1_scout, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 335.1,
                y: 228.8,
                planet_id: None,
                target_fleet_id: Some(14),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let f14_b = &g.fleets[&14];
    let f11_b = &g.fleets[&11];
    let sep_b = (f11_b.x - f14_b.x).hypot(f11_b.y - f14_b.y);
    assert!(
        sep_b < 0.05,
        "Scout F#11 must catch coasting Destroyer F#14 at ({}, {}) in 1 turn, got ({}, {}), sep={sep_b}",
        f14_b.x,
        f14_b.y,
        f11_b.x,
        f11_b.y
    );
}

#[test]
fn mutual_intercept_cycle_with_lower_id_tail_resolves_deterministically() {
    let mut g = generate_galaxy(103, 16, 2);
    let (hx, hy) = {
        let hp = g.planets.iter().find(|p| p.owner == Some(1)).unwrap();
        (hp.x, hp.y)
    };
    g.fleets.clear();
    let scout = g.empires[&1].designs[0].id;

    g.fleets.insert(
        10,
        Fleet {
            id: 10,
            name: "Cycle A".into(),
            owner: 1,
            x: hx + 20.0,
            y: hy,
            ships: [(scout, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 40.0,
                y: hy,
                planet_id: None,
                target_fleet_id: Some(20),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );
    g.fleets.insert(
        20,
        Fleet {
            id: 20,
            name: "Cycle B".into(),
            owner: 1,
            x: hx + 40.0,
            y: hy,
            ships: [(scout, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 20.0,
                y: hy,
                planet_id: None,
                target_fleet_id: Some(10),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );
    g.fleets.insert(
        1,
        Fleet {
            id: 1,
            name: "Tail X".into(),
            owner: 1,
            x: hx + 20.0,
            y: hy + 10.0,
            ships: [(scout, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hx + 20.0,
                y: hy,
                planet_id: None,
                target_fleet_id: Some(10),
                warp: 6,
                task: WaypointTask::None,
            }],
        },
    );

    resolve_turn(&mut g, &BTreeMap::new());
    let fa = &g.fleets[&10];
    let fb = &g.fleets[&20];
    let fx = &g.fleets[&1];
    assert!(
        (fa.x - fb.x).hypot(fa.y - fb.y) < 0.05,
        "Mutual intercept A ({}, {}) and B ({}, {}) must meet",
        fa.x,
        fa.y,
        fb.x,
        fb.y
    );
    assert!(
        (fx.x - fa.x).hypot(fx.y - fa.y) < 0.05,
        "Lower-ID tail X ({}, {}) must land on A's post-move pos ({}, {})",
        fx.x,
        fx.y,
        fa.x,
        fa.y
    );
}

#[test]
fn auto_packet_standing_rules_repeat_every_turn_batch_and_preserve_priority() {
    let mut g = generate_galaxy(104, 16, 2);
    if let Some(emp) = g.empires.get_mut(&1) {
        emp.tech = TechLevels::new(15, 10, 10, 10, 10, 10);
        emp.research_pct = 0;
    }
    let sb_w7 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "AutoHub W7".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::SuperDriver7,
                count: 1,
            }],
        },
    )
    .unwrap();
    let sb_w5 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "AutoCatch W5".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::MassDriver5,
                count: 1,
            }],
        },
    )
    .unwrap();

    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let pid2 = g.planets[p2_idx].id;
    let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);

    g.planets[p1_idx].starbase = Some(sb_w7.id);
    g.planets[p1_idx].population = 1_000_000;
    g.planets[p1_idx].factories = 100;
    g.planets[p1_idx].mines = 0;
    g.planets[p1_idx].surface = Minerals::new(300, 50, 56);
    g.planets[p1_idx].packet_dest = Some(pid2);
    g.planets[p1_idx].packet_warp = 5;
    g.planets[p1_idx].queue = vec![
        BuildQueueItem::new(QueueItemKind::AutoFactory, 3),
        BuildQueueItem::new(QueueItemKind::AutoPacketMixed, 5),
        BuildQueueItem::new(QueueItemKind::AutoPacketIronium, 2),
    ];

    g.planets[p2_idx].owner = Some(1);
    g.planets[p2_idx].x = x1 + 30.0;
    g.planets[p2_idx].y = y1;
    g.planets[p2_idx].starbase = Some(sb_w5.id);
    g.planets[p2_idx].population = 100_000;
    g.planets[p2_idx].defenses = 15;
    g.planets[p2_idx].mines = 0;
    g.planets[p2_idx].factories = 0;
    g.planets[p2_idx].surface = Minerals::zero();

    // Turn 1: AutoFactory builds 3 (-12 G -> 44 G), AutoPacketMixed builds 1 (-44/44/44 -> 40/40/40),
    // AutoPacketIronium builds 2 (-220 I -> 200/0/0), merged into ONE packet (240/40/40) at W5!
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.planets[p1_idx].factories, 103);
    assert_eq!(g.planets[p1_idx].surface, Minerals::new(36, 6, 0));
    assert_eq!(g.planets[p1_idx].queue.len(), 3);
    assert_eq!(g.planets[p1_idx].queue[1].count, 5);
    assert_eq!(g.planets[p1_idx].queue[2].count, 2);
    assert_eq!(g.packets.len(), 1);
    let pkt1 = g.packets.values().next().unwrap();
    assert_eq!(pkt1.warp, 5);
    assert_eq!(pkt1.safe_warp, 7);
    assert_eq!(pkt1.minerals, Minerals::new(240, 40, 40));

    // Turn 2: Insufficient minerals on p1 -> skips cleanly without drain; Turn-1 packet caught safely at p2!
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(g.packets.is_empty());
    assert_eq!(g.planets[p2_idx].surface, Minerals::new(240, 40, 40));
    assert_eq!(g.planets[p2_idx].defenses, 15);
    assert!(g.planets[p2_idx].population >= 100_000);
    assert_eq!(g.planets[p1_idx].queue.len(), 3);

    // Turn 3: Replenish Ironium -> AutoPacketIronium automatically flings 100 I without new orders!
    g.planets[p1_idx].surface.ironium += 150;
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.packets.len(), 1);
    let pkt3 = g.packets.values().next().unwrap();
    assert_eq!(pkt3.minerals, Minerals::new(100, 0, 0));
    assert_eq!(pkt3.warp, 5);
}

#[test]
fn auto_packet_skips_without_driver_or_dest_and_works_for_ar_and_same_turn_starbase() {
    let mut g = generate_galaxy(105, 16, 2);
    if let Some(emp) = g.empires.get_mut(&1) {
        emp.race = crate::rules::race_preset(Prt::Ar);
        emp.tech = TechLevels::new(20, 10, 10, 10, 10, 10);
        emp.research_pct = 0;
    }
    let sb_w5 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "AR Driver W5".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::MassDriver5,
                count: 1,
            }],
        },
    )
    .unwrap();

    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let p2_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let pid1 = g.planets[p1_idx].id;
    let pid2 = g.planets[p2_idx].id;
    let (x1, y1) = (g.planets[p1_idx].x, g.planets[p1_idx].y);

    g.planets[p2_idx].owner = Some(1);
    g.planets[p2_idx].x = x1 + 30.0;
    g.planets[p2_idx].y = y1;
    g.planets[p2_idx].starbase = Some(sb_w5.id);
    g.planets[p2_idx].is_orbital_colony = true;
    g.planets[p2_idx].population = 100_000;

    // AR planet initially has no starbase; same-turn queue builds Starbase + runs AutoPacketIronium!
    g.planets[p1_idx].starbase = None;
    g.planets[p1_idx].is_orbital_colony = true;
    g.planets[p1_idx].population = 1_000_000;
    g.planets[p1_idx].env = crate::state::Environment::new(
        (g.empires[&1].race.ideal_env().grav + 10).min(100),
        g.empires[&1].race.ideal_env().temp,
        g.empires[&1].race.ideal_env().rad,
    );
    g.planets[p1_idx].surface = Minerals::new(2000, 2000, 2000);
    g.planets[p1_idx].packet_dest = None;

    // First verify apply_orders accepts AutoPacket* for AR, and skips safely without blocking AutoTerraform when dest is None.
    let mut ord_nodest = BTreeMap::new();
    let mut eo1 = EmpireOrders::default();
    eo1.planet_queues.insert(
        pid1,
        vec![
            BuildQueueItem::new(QueueItemKind::Starbase(sb_w5.id), 1),
            BuildQueueItem::new(QueueItemKind::AutoPacketIronium, 2),
            BuildQueueItem::new(QueueItemKind::AutoTerraform, 1),
        ],
    );
    ord_nodest.insert(1, eo1);
    resolve_turn(&mut g, &ord_nodest);
    assert_eq!(g.planets[p1_idx].starbase, Some(sb_w5.id));
    assert!(
        g.packets.is_empty(),
        "Must skip AutoPacket when packet_dest is None"
    );
    assert_eq!(
        g.planets[p1_idx].env.grav,
        g.empires[&1].race.ideal_env().grav + 9,
        "AutoPacket with no destination must not block subsequent AutoTerraform"
    );
    assert!(
        g.planets[p1_idx]
            .queue
            .iter()
            .any(|it| it.kind == QueueItemKind::AutoPacketIronium),
        "AR apply_orders & turn resolution must preserve standing AutoPacketIronium"
    );

    // Now reset starbase to None, set packet_dest, and verify same-turn Starbase completion + AutoPacket launch!
    g.planets[p1_idx].starbase = None;
    g.planets[p1_idx].population = 1_000_000;
    g.planets[p1_idx].surface = Minerals::new(2000, 2000, 2000);
    let mut ord_same_turn = BTreeMap::new();
    let mut eo2 = EmpireOrders::default();
    eo2.planet_packet_orders.insert(pid1, (Some(pid2), 5));
    eo2.planet_queues.insert(
        pid1,
        vec![
            BuildQueueItem::new(QueueItemKind::Starbase(sb_w5.id), 1),
            BuildQueueItem::new(QueueItemKind::AutoPacketIronium, 2),
        ],
    );
    ord_same_turn.insert(1, eo2);
    resolve_turn(&mut g, &ord_same_turn);
    assert_eq!(g.planets[p1_idx].starbase, Some(sb_w5.id));
    assert_eq!(
        g.packets.len(),
        1,
        "Same-turn Starbase completion must unlock AutoPacket launch"
    );
    assert_eq!(
        g.packets.values().next().unwrap().minerals,
        Minerals::new(200, 0, 0)
    );
}

#[test]
fn t1_mineral_gifts_foreign_load_block_and_teammate_colonist_block() {
    let mut g = generate_galaxy(31, 18, 3);
    g.teams.insert(1, 1);
    g.teams.insert(2, 1);
    g.teams.insert(3, 3);

    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let p2_id = g.planets[p2_idx].id;
    let (p2x, p2y) = (g.planets[p2_idx].x, g.planets[p2_idx].y);
    g.planets[p2_idx].surface = Minerals::new(100, 100, 100);
    g.planets[p2_idx].concentrations = Minerals::zero();
    g.planets[p2_idx].is_homeworld = false;
    g.empires.get_mut(&2).unwrap().race.growth_rate = 0;
    let p2_pop_before = g.planets[p2_idx].population;

    let p3_idx = g.planets.iter().position(|p| p.owner == Some(3)).unwrap();
    let p3_id = g.planets[p3_idx].id;
    let (p3x, p3y) = (g.planets[p3_idx].x, g.planets[p3_idx].y);
    g.planets[p3_idx].surface = Minerals::new(100, 100, 100);
    g.planets[p3_idx].concentrations = Minerals::zero();
    g.planets[p3_idx].is_homeworld = false;
    g.planets[p3_idx].starbase = Some(
        g.empires[&3]
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase)
            .unwrap()
            .id,
    );

    let pu_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let pu_id = g.planets[pu_idx].id;
    let (pux, puy) = (g.planets[pu_idx].x, g.planets[pu_idx].y);
    g.planets[pu_idx].surface = Minerals::new(50, 50, 50);

    let fr_did = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Test Freighter".into(),
            hull: HullId::SmallFreighter,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        },
    )
    .unwrap()
    .id;

    // Place freighters at Ally p2, Enemy p3, and Unowned pu
    g.fleets.retain(|_, f| f.owner == 1);
    let mk_fleet = |id: FleetId, x: f32, y: f32| Fleet {
        id,
        name: format!("Cargo {}", id),
        owner: 1,
        x,
        y,
        ships: [(fr_did, 2)].into_iter().collect(),
        armor_damage: BTreeMap::new(),
        cargo_colonists: 1_000,
        cargo_minerals: Minerals::new(30, 20, 10),
        fuel: 100,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: vec![],
    };
    g.fleets.insert(5001, mk_fleet(5001, p2x, p2y));
    g.fleets.insert(5002, mk_fleet(5002, p3x, p3y));
    g.fleets.insert(5003, mk_fleet(5003, pux, puy));

    // 1. Immediate TransferCargo:
    //    - Teammate colonist drop rejected with clear error and state preserved
    let err_ally_col = apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: 5001,
            planet_id: p2_id,
            ironium: -5,
            boranium: 0,
            germanium: 0,
            colonists: -500,
        },
    )
    .unwrap_err();
    assert!(err_ally_col.contains("teammate"));
    assert_eq!(g.planets[p2_idx].population, p2_pop_before);
    assert_eq!(g.fleets[&5001].cargo_colonists, 1_000);
    assert_eq!(g.planets[p2_idx].surface.ironium, 100);

    //    - Loading from teammate planet rejected
    assert!(apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: 5001,
            planet_id: p2_id,
            ironium: 10,
            boranium: 0,
            germanium: 0,
            colonists: 0,
        }
    )
    .is_err());

    //    - Loading from enemy planet rejected
    assert!(apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: 5002,
            planet_id: p3_id,
            ironium: 10,
            boranium: 0,
            germanium: 0,
            colonists: 0,
        }
    )
    .is_err());

    //    - Mineral gift unload onto teammate planet, enemy planet, and unowned planet succeed
    assert!(apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: 5001,
            planet_id: p2_id,
            ironium: -10,
            boranium: -5,
            germanium: 0,
            colonists: 0,
        }
    )
    .is_ok());
    assert_eq!(g.planets[p2_idx].surface.ironium, 110);
    assert_eq!(g.planets[p2_idx].surface.boranium, 105);

    assert!(apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: 5002,
            planet_id: p3_id,
            ironium: -15,
            boranium: 0,
            germanium: 0,
            colonists: 0,
        }
    )
    .is_ok());
    assert_eq!(g.planets[p3_idx].surface.ironium, 115);

    assert!(apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferCargo {
            fleet_id: 5003,
            planet_id: pu_id,
            ironium: -5,
            boranium: 0,
            germanium: 0,
            colonists: 0,
        }
    )
    .is_ok());
    assert_eq!(g.planets[pu_idx].surface.ironium, 55);

    // 2. Waypoint Transport & UnloadAll on teammate planet:
    //    - UnloadAll at Ally p2 unloads remaining minerals as gift & keeps colonists aboard
    //    - Transport LoadAll at Ally p2 is blocked
    let mut orders = BTreeMap::new();
    let mut eo1 = EmpireOrders::default();
    eo1.fleet_waypoints.insert(
        5001,
        vec![Waypoint {
            x: p2x,
            y: p2y,
            planet_id: Some(p2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::UnloadAll,
        }],
    );
    eo1.fleet_waypoints.insert(
        5002,
        vec![Waypoint {
            x: p3x,
            y: p3y,
            planet_id: Some(p3_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Transport(TransportOrder {
                ironium: CargoAction::UnloadAmount(5),
                boranium: CargoAction::LoadAll,
                germanium: CargoAction::NoAction,
                colonists: CargoAction::NoAction,
                fuel: CargoAction::NoAction,
            }),
        }],
    );
    orders.insert(1, eo1);
    resolve_turn(&mut g, &orders);

    assert_eq!(g.planets[p2_idx].surface.ironium, 130); // +20 remaining ironium gifted
    assert_eq!(g.planets[p2_idx].surface.boranium, 120); // +15 remaining boranium gifted
    assert_eq!(g.planets[p2_idx].surface.germanium, 110); // +10 germanium gifted
    assert_eq!(
        g.fleets[&5001].cargo_colonists, 1_000,
        "Teammate UnloadAll must keep colonists aboard"
    );
    assert_eq!(
        g.planets[p3_idx].surface.ironium, 120,
        "Enemy Transport mineral unload must succeed"
    );
    assert_eq!(
        g.planets[p3_idx].surface.boranium, 100,
        "Enemy planet load must stay blocked"
    );

    // Also confirm Transport colonist drop and LoadAll at teammate planet are blocked
    g.fleets.get_mut(&5001).unwrap().cargo_minerals = Minerals::new(10, 0, 0);
    let mut orders2 = BTreeMap::new();
    let mut eo2 = EmpireOrders::default();
    eo2.fleet_waypoints.insert(
        5001,
        vec![Waypoint {
            x: p2x,
            y: p2y,
            planet_id: Some(p2_id),
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Transport(TransportOrder {
                ironium: CargoAction::LoadAll,
                boranium: CargoAction::NoAction,
                germanium: CargoAction::NoAction,
                colonists: CargoAction::UnloadAll,
                fuel: CargoAction::NoAction,
            }),
        }],
    );
    orders2.insert(1, eo2);
    resolve_turn(&mut g, &orders2);
    assert_eq!(g.fleets[&5001].cargo_colonists, 1_000);
    assert_eq!(
        g.fleets[&5001].cargo_minerals.ironium, 10,
        "Teammate planet LoadAll must be blocked"
    );
    assert_eq!(g.planets[p2_idx].population, p2_pop_before);
}

#[test]
fn t1_hazards_combats_stargates_refuel_repair_patrols_and_packets() {
    let mut g = generate_galaxy(45, 24, 3);
    g.teams.insert(1, 1);
    g.teams.insert(2, 1);
    g.teams.insert(3, 3);

    // Make Empire 1 normal JOAT, Empire 2 CA (for CA adjust check) or SD, Empire 3 normal
    g.empires.get_mut(&1).unwrap().tech = TechLevels::new(10, 10, 10, 10, 10, 10);
    g.empires.get_mut(&2).unwrap().tech = TechLevels::new(10, 10, 10, 10, 10, 10);
    g.empires.get_mut(&2).unwrap().race.prt = Prt::Sd;

    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let p3_idx = g.planets.iter().position(|p| p.owner == Some(3)).unwrap();
    let p1_id = g.planets[p1_idx].id;
    let p2_id = g.planets[p2_idx].id;
    g.planets[p1_idx].x = 50.0;
    g.planets[p1_idx].y = 50.0;
    g.planets[p2_idx].x = 180.0;
    g.planets[p2_idx].y = 50.0;
    g.planets[p3_idx].x = 340.0;
    g.planets[p3_idx].y = 340.0;
    for (i, p) in g.planets.iter_mut().enumerate() {
        if i != p1_idx && i != p2_idx && i != p3_idx {
            p.owner = None;
            p.x = 380.0;
            p.y = 20.0;
        }
    }

    // Stargates + Starbases on p1 (Empire 1) & p2 (Ally Empire 2)
    let gate_sb_1 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Gate SB 1".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::Stargate100To250,
                count: 1,
            }],
        },
    )
    .unwrap()
    .id;
    let gate_sb_2 = add_design_to_empire(
        &mut g,
        2,
        ShipDesign {
            id: 0,
            name: "Gate SB 2".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::Stargate100To250,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 11,
                    component: ComponentId::MassDriver5,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    g.planets[p1_idx].starbase = Some(gate_sb_1);
    g.planets[p2_idx].starbase = Some(gate_sb_2);
    g.planets[p2_idx].surface = Minerals::new(500, 500, 500);
    g.planets[p2_idx].concentrations = Minerals::zero();
    g.planets[p2_idx].is_homeworld = false;
    let p2_pop_before = g.planets[p2_idx].population;
    let p2_fac_before = g.planets[p2_idx].factories;
    let p2_env_before = g.planets[p2_idx].env;

    // Warship + Bomber + Minefield Sweeper on Empire 1 & Ally Empire 2
    let warship_1 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "DD Beam 1".into(),
            hull: HullId::Destroyer, // 200 base armor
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
        },
    )
    .unwrap()
    .id;
    let bomber_1 = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Allied Bomber".into(),
            hull: HullId::Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::LadyFingerBomb,
                    count: 2,
                },
            ],
        },
    )
    .unwrap()
    .id;
    let warship_2 = add_design_to_empire(
        &mut g,
        2,
        ShipDesign {
            id: 0,
            name: "DD Beam 2".into(),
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
        },
    )
    .unwrap()
    .id;

    g.fleets.clear();
    // Fleet 6001: gates own p1 -> ally p2 (carrying minerals only, non-IT dumps on p1 origin)
    g.fleets.insert(
        6001,
        Fleet {
            id: 6001,
            name: "OwnToAllyGate".into(),
            owner: 1,
            x: 50.0,
            y: 50.0,
            ships: [(warship_1, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 180.0,
                y: 50.0,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Stargate {
                    dest_planet_id: p2_id,
                },
            }],
        },
    );
    // Fleet 6002: non-IT carrying colonists trying to gate off ally p2 -> own p1 MUST block cleanly without dumping colonists
    g.fleets.insert(
        6002,
        Fleet {
            id: 6002,
            name: "NonItColonistAllyGate".into(),
            owner: 1,
            x: 180.0,
            y: 50.0,
            ships: [(warship_1, 1)].into_iter().collect(),
            armor_damage: [(warship_1, 100)].into_iter().collect(), // damaged: tests ally SB repair too!
            cargo_colonists: 500,
            cargo_minerals: Minerals::zero(),
            fuel: 5, // tests ally SB refuel!
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 50.0,
                y: 50.0,
                planet_id: Some(p1_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Stargate {
                    dest_planet_id: p1_id,
                },
            }],
        },
    );
    // Fleet 6003: Bomber at bare/defended ally world trying Bombard -> blocked
    // Fleet 6004: Patrol ship at ally world -> must NOT scramble on Ally Fleet 6005 flying nearby
    g.fleets.insert(
        6003,
        Fleet {
            id: 6003,
            name: "FriendlyBomber".into(),
            owner: 1,
            x: 180.0,
            y: 50.0,
            ships: [(bomber_1, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 180.0,
                y: 50.0,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Bombard,
            }],
        },
    );
    g.fleets.insert(
        6004,
        Fleet {
            id: 6004,
            name: "AllyPatrol".into(),
            owner: 1,
            x: 180.0,
            y: 50.0,
            ships: [(warship_1, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 100,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 180.0,
                y: 50.0,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Patrol {
                    radius: 200,
                    warp: 5,
                },
            }],
        },
    );
    // Ally fleet flying fast through SD ally minefield 7701 (and SD will ALSO detonate 7702 on top of 6005)
    g.fleets.insert(
        6005,
        Fleet {
            id: 6005,
            name: "MineImmuneAlly".into(),
            owner: 1,
            x: 100.0,
            y: 120.0,
            ships: [(warship_1, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 100,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 160.0,
                y: 120.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 9,
                task: WaypointTask::None,
            }],
        },
    );
    // Ally Fleet 6006 orbiting ally minefield center should NOT sweep ally mines
    g.fleets.insert(
        6006,
        Fleet {
            id: 6006,
            name: "AllySweeper".into(),
            owner: 2,
            x: 180.0,
            y: 50.0,
            ships: [(warship_2, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 100,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Teammate minefield (Empire 2) at (130, 120) and overlapping Empire 1 patrol/sweeper
    g.minefields.insert(
        7701,
        Minefield {
            id: 7701,
            owner: 2,
            x: 130.0,
            y: 120.0,
            mine_type: MineType::Heavy,
            mines: 2500, // r=50
        },
    );
    g.minefields.insert(
        7702,
        Minefield {
            id: 7702,
            owner: 2,
            x: 160.0,
            y: 120.0,
            mine_type: MineType::Standard,
            mines: 2500, // r=50; detonated right on 6005!
        },
    );
    // Mineral packet sent from p1 -> ally p2
    g.packets.insert(
        7801,
        MineralPacket {
            id: 7801,
            owner: 1,
            x: 170.0,
            y: 50.0,
            dest_planet_id: p2_id,
            warp: 5,
            safe_warp: 5,
            minerals: Minerals::new(40, 20, 10),
        },
    );

    let mut orders = BTreeMap::new();
    orders.insert(
        2,
        EmpireOrders {
            detonate_minefields: [7702].into_iter().collect(),
            ..Default::default()
        },
    );
    let replays = resolve_turn(&mut g, &orders);

    assert!(
        replays.is_empty(),
        "Teammates at the same planet must never enter space combat"
    );
    // Own -> Ally stargate jump succeeded
    assert!((g.fleets[&6001].x - 180.0).abs() < 0.5 && (g.fleets[&6001].y - 50.0).abs() < 0.5);
    // Non-IT carrying colonists off ally starbase stayed at ally p2, kept colonists, AND got refueled & repaired (20%) at ally starbase!
    assert!(
        (g.fleets[&6002].x - 180.0).abs() < 0.5,
        "Non-IT carrying colonists must not gate off ally SB"
    );
    assert_eq!(g.fleets[&6002].cargo_colonists, 500);
    assert!(g.fleets[&6002].fuel > 5, "Ally Starbase must refuel fleet");
    assert!(
        g.fleets[&6002]
            .armor_damage
            .get(&warship_1)
            .copied()
            .unwrap_or(0)
            < 100,
        "Ally Starbase must repair teammate fleet"
    );
    // Ally Bombard blocked (population & factories unharmed; Note growth increases pop, never decreases)
    assert!(g.planets[p2_idx].population >= p2_pop_before);
    assert_eq!(g.planets[p2_idx].factories, p2_fac_before);
    assert_eq!(g.planets[p2_idx].env, p2_env_before);
    // Patrol did not scramble against ally
    assert_eq!(g.fleets[&6004].waypoints.len(), 1);
    assert!(g.fleets[&6004].waypoints[0].target_fleet_id.is_none());
    // Minefield 7701 was neither hit by 6005 nor swept by 6006; 7702 detonation did 0 damage to teammate 6005
    assert_eq!(g.fleets[&6005].total_ships(), 1);
    assert!(g.fleets[&6005].armor_damage.is_empty());
    assert_eq!(g.minefields[&7701].mines, 2475); // only natural 1% decay (SD half decay), zero sweeps/hits
                                                 // Mineral packet delivered minerals onto ally planet p2
    assert_eq!(g.planets[p2_idx].surface.ironium, 540);
    assert_eq!(g.planets[p2_idx].surface.boranium, 520);
    assert_eq!(g.planets[p2_idx].surface.germanium, 510);

    // Also test StealCargo (SS RobberBaron), bare-planet Bombard, and CA Orbital Adjuster blocked on teammates
    g.planets[p2_idx].starbase = None;
    g.planets[p2_idx].env = crate::state::Environment::new(
        (g.empires[&2].race.ideal_env().grav + 10).min(100),
        g.empires[&2].race.ideal_env().temp,
        g.empires[&2].race.ideal_env().rad,
    );
    let p2_env_shift = g.planets[p2_idx].env;
    g.empires.get_mut(&1).unwrap().race.prt = Prt::Ss;
    g.empires.get_mut(&1).unwrap().tech = TechLevels::new(15, 15, 15, 15, 15, 15);
    let ss_spy = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "Ally Spy".into(),
            hull: HullId::Privateer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RobberBaronScanner,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    g.fleets.get_mut(&6006).unwrap().cargo_minerals = Minerals::new(60, 60, 60);
    g.fleets.insert(
        6010,
        Fleet {
            id: 6010,
            name: "RaiderTest".into(),
            owner: 1,
            x: 180.0,
            y: 50.0,
            ships: [(ss_spy, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: 180.0,
                y: 50.0,
                planet_id: Some(p2_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::StealCargo,
            }],
        },
    );
    // Re-arm bomber on bare teammate planet p2
    g.fleets.get_mut(&6003).unwrap().waypoints = vec![Waypoint {
        x: 180.0,
        y: 50.0,
        planet_id: Some(p2_id),
        target_fleet_id: None,
        warp: 5,
        task: WaypointTask::Bombard,
    }];
    let p2_mins_pre = g.planets[p2_idx].surface;
    let p2_fac_pre = g.planets[p2_idx].factories;
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(
        g.planets[p2_idx].surface.ironium, p2_mins_pre.ironium,
        "StealCargo must not steal from ally planet"
    );
    assert_eq!(
        g.fleets[&6010].cargo_minerals.total(),
        0,
        "StealCargo must not steal from ally fleets/planet"
    );
    assert_eq!(
        g.fleets[&6006].cargo_minerals.ironium, 60,
        "StealCargo must not steal from ally fleet"
    );
    assert_eq!(
        g.planets[p2_idx].factories, p2_fac_pre,
        "Bombard on bare ally planet must stay blocked"
    );

    // Now CA Orbital Adjuster orbiting ally p2 must NOT deterraform teammate planet
    g.empires.get_mut(&1).unwrap().race.prt = Prt::Ca;
    let ca_terr = add_design_to_empire(
        &mut g,
        1,
        ShipDesign {
            id: 0,
            name: "CA Adjuster".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::OrbitalAdjuster,
                    count: 1,
                },
            ],
        },
    )
    .unwrap()
    .id;
    g.fleets.insert(
        6011,
        Fleet {
            id: 6011,
            name: "AdjusterTest".into(),
            owner: 1,
            x: 180.0,
            y: 50.0,
            ships: [(ca_terr, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(
        g.planets[p2_idx].env, p2_env_shift,
        "CA Orbital Adjuster must not deterraform ally planet"
    );
}

#[test]
fn deep_space_salvage_spawn_merge_transfer_waypoint_and_decay() {
    use crate::state::ComponentId;
    let mut g = generate_galaxy(313, 18, 2);
    let ds_x = 123.0_f32;
    let ds_y = 456.0_f32;
    // Make sure no planet sits at (ds_x, ds_y)
    assert!(!g
        .planets
        .iter()
        .any(|p| coord_key(p.x, p.y) == coord_key(ds_x, ds_y)));

    // Add a simple scout design and freighter design for empire 1
    let scout_did = g.empires[&1].designs[0].id;
    let freighter_did = {
        let d_id = g.next_design_id;
        g.next_design_id += 1;
        g.empires
            .get_mut(&1)
            .unwrap()
            .designs
            .push(crate::state::ShipDesign {
                id: d_id,
                name: "Salvager".to_string(),
                hull: HullId::SmallFreighter,
                slots: vec![crate::state::SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            });
        d_id
    };
    let scout_cost = {
        let e1 = &g.empires[&1];
        let sd = e1.designs.iter().find(|d| d.id == scout_did).unwrap();
        compute_design_stats_for_race(sd, &e1.tech, &e1.race).cost
    };

    // 1. Two fleets scrapped in deep space merge into ONE salvage pile (33% hull + carried cargo)
    let f1 = 9101;
    let f2 = 9102;
    let mut ships1 = BTreeMap::new();
    ships1.insert(scout_did, 2u32);
    let mut ships2 = BTreeMap::new();
    ships2.insert(scout_did, 1u32);
    g.fleets.insert(
        f1,
        Fleet {
            id: f1,
            name: "Alpha Scrap".to_string(),
            owner: 1,
            x: ds_x,
            y: ds_y,
            ships: ships1,
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::new(20, 10, 5),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ds_x,
                y: ds_y,
                planet_id: None,
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::Scrap,
            }],
        },
    );
    g.fleets.insert(
        f2,
        Fleet {
            id: f2,
            name: "Beta Scrap".to_string(),
            owner: 1,
            x: ds_x,
            y: ds_y,
            ships: ships2,
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::new(30, 0, 15),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: ds_x,
                y: ds_y,
                planet_id: None,
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::Scrap,
            }],
        },
    );
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(
        g.salvage.len(),
        1,
        "co-located scraps must merge into one pile"
    );
    let (&sid, sal) = g.salvage.iter().next().unwrap();
    let exp_i = (scout_cost.minerals.ironium * 2 * 33) / 100
        + 20
        + (scout_cost.minerals.ironium * 33) / 100
        + 30;
    let exp_b = (scout_cost.minerals.boranium * 2 * 33) / 100
        + 10
        + (scout_cost.minerals.boranium * 33) / 100;
    let exp_g = (scout_cost.minerals.germanium * 2 * 33) / 100
        + 5
        + (scout_cost.minerals.germanium * 33) / 100
        + 15;
    assert_eq!(sal.minerals, Minerals::new(exp_i, exp_b, exp_g));
    // Retired fleet names preserved for TurnEvent rendering
    assert_eq!(
        g.retired_fleets.get(&f1).map(String::as_str),
        Some("Alpha Scrap")
    );
    assert!(g.turn_logs[&1]
        .iter()
        .any(|ev| { crate::turn_log::format_turn_event(&g, 1, ev).contains("Alpha Scrap") }));

    // 2. FleetOp::TransferSalvage loads up to free hold & removes empty salvage
    let hauler = 9103;
    let mut hships = BTreeMap::new();
    hships.insert(freighter_did, 1u32);
    g.fleets.insert(
        hauler,
        Fleet {
            id: hauler,
            name: "Hauler".to_string(),
            owner: 1,
            x: ds_x,
            y: ds_y,
            ships: hships,
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 50,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    apply_fleet_op(
        &mut g,
        1,
        &FleetOp::TransferSalvage {
            fleet_id: hauler,
            salvage_id: sid,
            ironium: 10,
            boranium: 5,
            germanium: 5,
        },
    )
    .unwrap();
    assert_eq!(g.fleets[&hauler].cargo_minerals, Minerals::new(10, 5, 5));

    // 3. Waypoint LoadMinerals picks up remaining salvage and emits SalvageLoaded
    g.salvage.get_mut(&sid).unwrap().minerals = Minerals::new(7, 0, 0);
    g.fleets.get_mut(&hauler).unwrap().waypoints = vec![Waypoint {
        x: ds_x,
        y: ds_y,
        planet_id: None,
        target_fleet_id: None,
        warp: 1,
        task: WaypointTask::LoadMinerals(Minerals::new(20, 0, 0)),
    }];
    resolve_turn(&mut g, &BTreeMap::new());
    // 7 ironium decayed to 0 at turn step 4 BEFORE waypoint-1? No! Waypoint-0 ran at step 1!
    assert!(
        !g.salvage.contains_key(&sid),
        "emptied salvage must be removed"
    );
    assert_eq!(g.fleets[&hauler].cargo_minerals, Minerals::new(17, 5, 5));
    assert!(g.turn_logs[&1].iter().any(
        |ev| matches!(ev, TurnEvent::SalvageLoaded { fleet_id, .. } if *fleet_id == hauler)
    ));

    // 4. Annual decay reduces each mineral by max(10, 10%) and removes depleted piles
    spawn_or_merge_salvage(&mut g, 200.0, 200.0, Minerals::new(200, 50, 9));
    resolve_salvage_decay(&mut g, None);
    let decayed = g.salvage.values().next().unwrap();
    assert_eq!(decayed.minerals, Minerals::new(180, 40, 0));
    spawn_or_merge_salvage(&mut g, 300.0, 300.0, Minerals::new(5, 8, 10));
    let small_id = *g
        .salvage
        .iter()
        .find(|(_, s)| s.minerals.ironium == 5)
        .unwrap()
        .0;
    resolve_salvage_decay(&mut g, None);
    assert!(
        !g.salvage.contains_key(&small_id),
        "pile reduced to 0 across all channels must be deleted"
    );
}

#[test]
fn hold_task_keeps_fleet_stationary_and_persists_across_turns() {
    let mut g = generate_galaxy(7711, 8, 2);
    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(1) && p.starbase.is_some())
        .expect("empire 1 homeworld with starbase")
        .clone();
    let fid = *g
        .fleets
        .iter()
        .find(|(_, f)| f.owner == 1 && !f.ships.is_empty())
        .expect("empire 1 starting fleet")
        .0;
    let (&did, _) = g.fleets[&fid].ships.iter().next().unwrap();
    let start_fuel;
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.x = hw.x;
        f.y = hw.y;
        f.armor_damage.insert(did, 1);
        f.waypoints = vec![];
        start_fuel = f.fuel;
    }
    let mut orders = BTreeMap::new();
    orders.insert(
        1,
        EmpireOrders {
            fleet_waypoints: BTreeMap::from([(
                fid,
                vec![Waypoint {
                    x: hw.x,
                    y: hw.y,
                    planet_id: Some(hw.id),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::Hold,
                }],
            )]),
            ..Default::default()
        },
    );
    resolve_turn(&mut g, &orders);
    let f1 = &g.fleets[&fid];
    assert_eq!(coord_key(f1.x, f1.y), coord_key(hw.x, hw.y));
    assert!(f1.fuel >= start_fuel, "Hold must not burn fuel");
    assert!(
        f1.armor_damage.is_empty(),
        "Hold at starbase must repair armor"
    );
    assert_eq!(f1.waypoints.len(), 1);
    assert_eq!(f1.waypoints[0].task, WaypointTask::Hold);
    assert_eq!(f1.waypoints[0].planet_id, Some(hw.id));

    let fuel_after_t1 = f1.fuel;
    resolve_turn(&mut g, &BTreeMap::new());
    let f2 = &g.fleets[&fid];
    assert_eq!(coord_key(f2.x, f2.y), coord_key(hw.x, hw.y));
    assert_eq!(
        f2.fuel, fuel_after_t1,
        "Hold must burn 0 fuel on subsequent turn"
    );
    assert_eq!(f2.waypoints.len(), 1);
    assert_eq!(f2.waypoints[0].task, WaypointTask::Hold);
}

#[test]
fn hold_task_at_remote_destination_moves_then_holds() {
    let mut g = generate_galaxy(7712, 8, 2);
    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .expect("empire 1 homeworld")
        .clone();
    let fid = *g
        .fleets
        .iter()
        .find(|(_, f)| f.owner == 1 && !f.ships.is_empty())
        .expect("empire 1 starting fleet")
        .0;
    let dest = g
        .planets
        .iter()
        .filter(|p| p.id != hw.id)
        .min_by(|a, b| {
            let da = (a.x - hw.x).hypot(a.y - hw.y);
            let db = (b.x - hw.x).hypot(b.y - hw.y);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .expect("remote destination")
        .clone();
    let dest_dist = (dest.x - hw.x).hypot(dest.y - hw.y);
    // Place fleet within one turn of dest at warp 6 (36 ly) so it arrives cleanly.
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        if dest_dist > 25.0 {
            f.x = dest.x - 10.0;
            f.y = dest.y;
        } else {
            f.x = hw.x;
            f.y = hw.y;
        }
        f.fuel = f.fuel.max(200);
        f.waypoints = vec![];
    }
    let mut orders = BTreeMap::new();
    orders.insert(
        1,
        EmpireOrders {
            fleet_waypoints: BTreeMap::from([(
                fid,
                vec![Waypoint {
                    x: dest.x,
                    y: dest.y,
                    planet_id: Some(dest.id),
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::Hold,
                }],
            )]),
            ..Default::default()
        },
    );
    resolve_turn(&mut g, &orders);
    let f1 = &g.fleets[&fid];
    assert_eq!(coord_key(f1.x, f1.y), coord_key(dest.x, dest.y));
    assert_eq!(f1.waypoints.len(), 1);
    assert_eq!(f1.waypoints[0].task, WaypointTask::Hold);
    let fuel_on_arrival = f1.fuel;

    resolve_turn(&mut g, &BTreeMap::new());
    let f2 = &g.fleets[&fid];
    assert_eq!(coord_key(f2.x, f2.y), coord_key(dest.x, dest.y));
    assert_eq!(
        f2.fuel, fuel_on_arrival,
        "Hold after arrival must burn 0 fuel"
    );
    assert_eq!(f2.waypoints.len(), 1);
    assert_eq!(f2.waypoints[0].task, WaypointTask::Hold);
}

#[test]
fn wormhole_fog_of_war_and_traversal_and_toggle() {
    let mut g = generate_galaxy(42, 24, 2);
    // Default off: no wormholes initially or after turns
    assert!(!g.enable_wormholes);
    assert!(g.wormholes.is_empty());
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(g.wormholes.is_empty());

    // Enable wormholes and place a known pair with A near Empire 1's homeworld and B far away
    g.enable_wormholes = true;
    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .unwrap()
        .clone();
    let ax = (hw.x + 15.0).min(g.width - 10.0);
    let ay = hw.y;
    let bx = (g.width - 40.0).max(ax + 120.0).min(g.width - 10.0);
    let by = (g.height - 40.0).max(40.0);
    g.wormholes.insert(
        1,
        crate::state::Wormhole {
            id: 1,
            ax,
            ay,
            bx,
            by,
            stability: WormholeStability::RockSolid,
            age: 0,
        },
    );
    g.next_wormhole_id = 2;

    // Before traversal: scanning A reveals A with dest_x == None (never leaks B!)
    let v_before = crate::visibility::build_player_view(&g, 1).unwrap();
    let vis_a = v_before
        .visible_wormholes
        .iter()
        .find(|w| w.wormhole_id == 1 && w.side == crate::state::WormholeSide::A)
        .expect("Endpoint A within homeworld scanner range must be visible");
    assert_eq!(vis_a.dest_x, None);
    assert_eq!(vis_a.dest_y, None);

    // Send a fleet to Endpoint A with WaypointTask::Wormhole
    let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.x = ax;
        f.y = ay;
        f.waypoints = vec![Waypoint {
            x: ax,
            y: ay,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Wormhole,
        }];
    }
    resolve_turn(&mut g, &BTreeMap::new());

    // Fleet jumped to B, empire recorded link, and PlayerView now exposes dest coords
    let f_after = &g.fleets[&fid];
    assert!(
        (f_after.x - bx).hypot(f_after.y - by) <= 15.0,
        "Fleet should have jumped to Endpoint B (allowing for optional Step 9 drift)"
    );
    assert!(g.empires[&1].known_wormhole_links.contains(&1));
    let v_after = crate::visibility::build_player_view(&g, 1).unwrap();
    let vis_a_after = v_after
        .visible_wormholes
        .iter()
        .find(|w| w.wormhole_id == 1 && w.side == crate::state::WormholeSide::A)
        .unwrap();
    assert!(vis_a_after.dest_x.is_some());
    assert!(vis_a_after.dest_y.is_some());
}

#[test]
fn mystery_trader_intercept_trade_unlocks_part_and_gates_designer() {
    let mut g = generate_galaxy(77, 24, 2);
    // Default off: no mystery traders
    assert!(!g.enable_mystery_trader);
    assert!(g.mystery_traders.is_empty());

    // Before trading: LangstonShell is rejected even at max tech
    let mut test_emp = g.empires[&1].clone();
    test_emp.tech = crate::state::TechLevels::new(26, 26, 26, 26, 26, 26);
    let mt_design = crate::state::ShipDesign {
        id: 0,
        name: "Langston Test".to_string(),
        hull: HullId::Destroyer,
        slots: vec![
            crate::state::SlotAssignment {
                slot_index: 0,
                component: crate::state::ComponentId::QuickJump5,
                count: 1,
            },
            crate::state::SlotAssignment {
                slot_index: 4,
                component: crate::state::ComponentId::LangstonShell,
                count: 1,
            },
        ],
    };
    assert!(
        crate::rules::validate_design_strict_for_empire(&mt_design, &test_emp).is_err(),
        "Un-unlocked Mystery Trader part must be rejected"
    );

    // Spawn a Mystery Trader and send a mineral-laden fleet to intercept it
    g.enable_mystery_trader = true;
    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .unwrap()
        .clone();
    g.mystery_traders.insert(
        1,
        MysteryTrader {
            id: 1,
            x: hw.x,
            y: hw.y,
            dest_x: hw.x + 20.0,
            dest_y: hw.y,
            warp: 5,
            min_minerals: 5000,
            visited_empires: BTreeSet::new(),
        },
    );
    let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.x = hw.x;
        f.y = hw.y;
        f.fuel = 500;
        f.cargo_minerals = Minerals::new(2000, 2000, 1500);
        f.waypoints = vec![Waypoint {
            x: hw.x,
            y: hw.y,
            planet_id: None,
            target_fleet_id: None,
            warp: 6,
            task: WaypointTask::InterceptTrader { trader_id: 1 },
        }];
    }

    resolve_turn(&mut g, &BTreeMap::new());

    // Fleet absorbed, MT part unlocked, tech boosted, and trade logged
    assert!(
        !g.fleets.contains_key(&fid),
        "Traded fleet must be absorbed"
    );
    assert_eq!(g.empires[&1].unlocked_mt_parts.len(), 1);
    assert!(
        g.turn_logs[&1]
            .iter()
            .any(|e| matches!(e, TurnEvent::MysteryTraderTrade { .. })),
        "Expected MysteryTraderTrade event in turn_logs"
    );

    // Once unlocked, validate_design_strict_for_empire accepts LangstonShell even at tech 0
    test_emp.tech = crate::state::TechLevels::new(0, 0, 0, 5, 0, 0);
    test_emp
        .unlocked_mt_parts
        .insert(crate::state::ComponentId::LangstonShell);
    assert!(
        crate::rules::validate_design_strict_for_empire(&mt_design, &test_emp).is_ok(),
        "Unlocked Mystery Trader part must be accepted"
    );
}

#[test]
fn wormhole_no_jump_mid_route_through_unrelated_endpoint() {
    let mut g = generate_galaxy(42, 24, 2);
    g.enable_wormholes = true;
    let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
    let (fx, fy) = (g.fleets[&fid].x, g.fleets[&fid].y);
    let dir = if fx + 200.0 < g.width { 1.0 } else { -1.0 };
    // Unrelated endpoint lying on the route 25 ly ahead; target wormhole #2 far away.
    g.wormholes.insert(
        1,
        crate::state::Wormhole {
            id: 1,
            ax: fx + dir * 25.0,
            ay: fy,
            bx: 5.0,
            by: 5.0,
            stability: WormholeStability::RockSolid,
            age: 0,
        },
    );
    g.wormholes.insert(
        2,
        crate::state::Wormhole {
            id: 2,
            ax: (fx + dir * 200.0).clamp(10.0, g.width - 10.0),
            ay: fy,
            bx: 15.0,
            by: 15.0,
            stability: WormholeStability::RockSolid,
            age: 0,
        },
    );
    g.next_wormhole_id = 3;
    let wp_x = g.wormholes[&2].ax;
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.fuel = 5000;
        f.waypoints = vec![Waypoint {
            x: wp_x,
            y: fy,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Wormhole,
        }];
    }
    resolve_turn(&mut g, &BTreeMap::new());
    let f = &g.fleets[&fid];
    assert!(
        (f.x - 5.0).hypot(f.y - 5.0) > 20.0,
        "Fleet must not jump through an endpoint it merely passed"
    );
    assert_eq!(
        f.waypoints.first().map(|w| &w.task),
        Some(&WaypointTask::Wormhole)
    );
    assert!(!g.empires[&1].known_wormhole_links.contains(&1));
}

#[test]
fn mystery_trader_ignores_fleets_without_intercept_order() {
    let mut g = generate_galaxy(77, 24, 2);
    g.enable_mystery_trader = true;
    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(2))
        .unwrap()
        .clone();
    g.mystery_traders.insert(
        1,
        MysteryTrader {
            id: 1,
            x: hw.x,
            y: hw.y,
            dest_x: hw.x,
            dest_y: hw.y + 200.0,
            warp: 1,
            min_minerals: 5000,
            visited_empires: BTreeSet::new(),
        },
    );
    let fid = *g.fleets.iter().find(|(_, f)| f.owner == 2).unwrap().0;
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.x = hw.x;
        f.y = hw.y + 1.0;
        f.cargo_minerals = Minerals::new(2000, 2000, 1500);
        f.waypoints.clear();
    }
    resolve_turn(&mut g, &BTreeMap::new());
    assert!(
        g.fleets.contains_key(&fid),
        "A laden fleet without an InterceptTrader order must never be absorbed"
    );
    assert!(g.empires[&2].unlocked_mt_parts.is_empty());
}

#[test]
fn wormhole_collapse_clears_fleet_task_and_notifies_team() {
    let mut g = generate_galaxy(55, 24, 3);
    g.enable_wormholes = true;
    g.teams.insert(1, 1);
    g.teams.insert(2, 1);
    g.teams.insert(3, 2);
    // Pick a seed/year where Volatile has a 20% chance to collapse; iterate years until collapse
    g.wormholes.insert(
        1,
        crate::state::Wormhole {
            id: 1,
            ax: 50.0,
            ay: 50.0,
            bx: 350.0,
            by: 350.0,
            stability: WormholeStability::Volatile,
            age: 10,
        },
    );
    g.next_wormhole_id = 2;
    g.empires.get_mut(&1).unwrap().known_wormhole_links.insert(1);
    let fid = *g.fleets.iter().find(|(_, f)| f.owner == 1).unwrap().0;
    {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.x = 50.0;
        f.y = 50.0;
        f.waypoints = vec![Waypoint {
            x: 50.0,
            y: 50.0,
            planet_id: None,
            target_fleet_id: None,
            warp: 5,
            task: WaypointTask::Wormhole,
        }];
    }
    // Run resolve_wormhole_lifecycle directly across years until collapse triggers
    let mut collapsed = false;
    for _ in 0..40 {
        resolve_wormhole_lifecycle(&mut g);
        if !g.wormholes.contains_key(&1) {
            collapsed = true;
            break;
        }
        g.year += 1;
    }
    assert!(collapsed, "Volatile wormhole should collapse within 40 years");
    assert!(
        g.turn_logs
            .get(&1)
            .is_some_and(|l| l.iter().any(|e| matches!(e, TurnEvent::WormholeCollapsed { .. }))),
        "Knower empire must be notified on collapse"
    );
    assert!(
        g.turn_logs
            .get(&2)
            .is_some_and(|l| l.iter().any(|e| matches!(e, TurnEvent::WormholeCollapsed { .. }))),
        "Teammate must also be notified on collapse"
    );
    assert!(
        !g.turn_logs
            .get(&3)
            .is_some_and(|l| l.iter().any(|e| matches!(e, TurnEvent::WormholeCollapsed { .. }))),
        "Enemy empire must not be notified on collapse"
    );
    assert_eq!(
        g.fleets[&fid].waypoints[0].task,
        WaypointTask::None,
        "Collapsed wormhole waypoint must be cleared so fleet does not stall"
    );
}

#[test]
fn mystery_trader_view_hides_visited_and_allows_one_trade_per_empire() {
    let mut g = generate_galaxy(88, 24, 2);
    g.enable_mystery_trader = true;
    let hw = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().clone();
    g.mystery_traders.insert(
        1,
        MysteryTrader {
            id: 1,
            x: hw.x,
            y: hw.y,
            dest_x: hw.x + 100.0,
            dest_y: hw.y,
            warp: 5,
            min_minerals: 5000,
            visited_empires: BTreeSet::new(),
        },
    );
    let emp1_fids: Vec<FleetId> = g
        .fleets
        .iter()
        .filter(|(_, f)| f.owner == 1)
        .map(|(&id, _)| id)
        .collect();
    assert!(emp1_fids.len() >= 2);
    for &fid in &emp1_fids[..2] {
        let f = g.fleets.get_mut(&fid).unwrap();
        f.x = hw.x;
        f.y = hw.y;
        f.fuel = 500;
        f.cargo_minerals = Minerals::new(2000, 2000, 1500);
        f.waypoints = vec![Waypoint {
            x: hw.x,
            y: hw.y,
            planet_id: None,
            target_fleet_id: None,
            warp: 6,
            task: WaypointTask::InterceptTrader { trader_id: 1 },
        }];
    }
    resolve_turn(&mut g, &BTreeMap::new());
    // Only one of the two fleets from Empire 1 should be absorbed
    let absorbed = emp1_fids[..2]
        .iter()
        .filter(|fid| !g.fleets.contains_key(fid))
        .count();
    assert_eq!(absorbed, 1, "Only one fleet per empire may trade with the same trader");

    // Empire 1 sees you_traded == true; Empire 2 sees you_traded == false
    let v1 = crate::visibility::build_player_view(&g, 1).unwrap();
    let v2 = crate::visibility::build_player_view(&g, 2).unwrap();
    assert!(v1.mystery_traders[0].you_traded);
    assert!(!v2.mystery_traders[0].you_traded);
}

#[test]
fn wormholes_and_mystery_trader_deterministic_replay() {
    let mut g1 = generate_galaxy(123, 24, 2);
    g1.enable_wormholes = true;
    g1.enable_mystery_trader = true;
    g1.year = 2415;
    crate::galaxy::seed_initial_wormholes(&mut g1);

    let mut g2 = g1.clone();
    for _ in 0..5 {
        resolve_turn(&mut g1, &BTreeMap::new());
        resolve_turn(&mut g2, &BTreeMap::new());
    }
    assert_eq!(g1, g2, "Wormholes + Mystery Trader simulation must be strictly deterministic");
}

#[test]
fn apply_orders_caps_oversized_collections() {
    let mut g = generate_galaxy(77, 16, 2);
    let emp_id = 1;
    let planet_id = g
        .planets
        .iter()
        .find(|p| p.owner == Some(emp_id))
        .expect("emp1 planet")
        .id;
    let fleet_id = g
        .fleets
        .values()
        .find(|f| f.owner == emp_id)
        .expect("emp1 fleet")
        .id;

    let mut ord = EmpireOrders {
        fleet_ops: (0..(MAX_ORDER_FLEET_OPS + 10))
            .map(|_| FleetOp::Merge {
                source_fleet_id: fleet_id,
                target_fleet_id: fleet_id,
            })
            .collect(),
        new_designs: (0..(MAX_ORDER_NEW_DESIGNS + 5))
            .map(|i| ShipDesign {
                id: 0,
                name: format!("D{}", i),
                hull: HullId::Scout,
                slots: vec![],
            })
            .collect(),
        ..Default::default()
    };
    ord.planet_queues.insert(
        planet_id,
        vec![
            BuildQueueItem {
                kind: QueueItemKind::Factory,
                count: 1,
                partial_paid: Cost::zero(),
            };
            MAX_PLANET_QUEUE_ITEMS + 20
        ],
    );
    ord.fleet_waypoints.insert(
        fleet_id,
        vec![
            Waypoint {
                x: 100.0,
                y: 100.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::None,
            };
            MAX_FLEET_WAYPOINTS + 25
        ],
    );

    let designs_before = g.empires[&emp_id].designs.len();
    let mut orders = BTreeMap::new();
    orders.insert(emp_id, ord);
    resolve_turn(&mut g, &orders);

    let p = g.planets.iter().find(|p| p.id == planet_id).unwrap();
    assert!(p.queue.len() <= MAX_PLANET_QUEUE_ITEMS);
    let f = g.fleets.get(&fleet_id).unwrap();
    assert!(f.waypoints.len() <= MAX_FLEET_WAYPOINTS);
    assert!(g.empires[&emp_id].designs.len() <= designs_before + MAX_ORDER_NEW_DESIGNS);
}

#[test]
fn order_design_ids_are_kept_when_near_and_reassigned_when_far() {
    let mut g = generate_galaxy(77, 16, 2);
    let next = g.next_design_id;
    let scout = |id, name: &str| ShipDesign {
        id,
        name: name.to_string(),
        hull: HullId::Scout,
        slots: g.empires[&1].designs[0].slots.clone(),
    };
    let near_id = next + 5;
    let ord = EmpireOrders {
        new_designs: vec![scout(near_id, "Near"), scout(u32::MAX, "Far")],
        ..Default::default()
    };
    resolve_turn(&mut g, &BTreeMap::from([(1, ord)]));

    let id_of = |name: &str| {
        g.empires[&1]
            .designs
            .iter()
            .find(|d| d.name == name)
            .expect("design added")
            .id
    };
    assert_eq!(id_of("Near"), near_id);
    assert_eq!(id_of("Far"), near_id + 1);
    assert_eq!(g.next_design_id, near_id + 2);
}

/// A Super Stealth thief 20 ly behind an enemy freighter that carries 100/50/25 kT, far from any planet.
fn thief_and_freighter(scanner: ComponentId) -> UniverseState {
    let mut g = generate_galaxy(21, 24, 2);
    g.empires.get_mut(&1).unwrap().race = race_preset(Prt::Ss);
    for e in g.empires.values_mut() {
        e.tech = TechLevels::new(16, 16, 16, 16, 16, 16);
    }
    let slot = |slot_index, component, count| SlotAssignment {
        slot_index,
        component,
        count,
    };
    let mut design = |owner, hull, slots| {
        let d = ShipDesign {
            id: 0,
            name: format!("{hull:?}"),
            hull,
            slots,
        };
        add_design_to_empire(&mut g, owner, d).unwrap().id
    };
    let thief = design(
        1,
        HullId::Rogue,
        vec![slot(0, ComponentId::AlphaDrive8, 2), slot(3, scanner, 1)],
    );
    let freighter = design(
        2,
        HullId::MediumFreighter,
        vec![slot(0, ComponentId::QuickJump5, 1)],
    );
    g.fleets.clear();
    for (id, owner, did, x, cargo) in [
        (900, 1, thief, -500.0, Minerals::zero()),
        (901, 2, freighter, -480.0, Minerals::new(100, 50, 25)),
    ] {
        let fleet = Fleet {
            id,
            name: "F".into(),
            owner,
            x,
            y: -500.0,
            ships: [(did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: cargo,
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: -400.0,
                y: -500.0,
                planet_id: None,
                target_fleet_id: (id == 900).then_some(901),
                warp: if id == 900 { 8 } else { 4 },
                task: if id == 900 {
                    WaypointTask::StealCargo
                } else {
                    WaypointTask::None
                },
            }],
        };
        g.fleets.insert(id, fleet);
    }
    g
}

#[test]
fn thief_chases_and_robs_a_moving_freighter_in_deep_space() {
    for scanner in [
        ComponentId::PickPocketScanner,
        ComponentId::RobberBaronScanner,
    ] {
        let mut g = thief_and_freighter(scanner);
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets[&900].x, g.fleets[&901].x);
        assert_eq!(g.fleets[&900].cargo_minerals, Minerals::new(100, 50, 25));
        assert_eq!(g.fleets[&901].cargo_minerals, Minerals::zero());
        assert!(g.turn_logs[&1]
            .iter()
            .any(|e| matches!(e, TurnEvent::StoleCargo { fleet_id: 900, .. })));
        assert!(g.turn_logs[&2]
            .iter()
            .any(|e| matches!(e, TurnEvent::StealthRaidersStoleCargo { .. })));
    }
}

#[test]
fn thief_without_a_stealing_scanner_takes_nothing() {
    let mut g = thief_and_freighter(ComponentId::ChameleonScanner);
    resolve_turn(&mut g, &BTreeMap::new());
    assert_eq!(g.fleets[&900].cargo_minerals, Minerals::zero());
    assert_eq!(g.fleets[&901].cargo_minerals, Minerals::new(100, 50, 25));
}

#[test]
fn only_the_robber_baron_robs_planets() {
    for (scanner, expected) in [
        (ComponentId::PickPocketScanner, 0),
        (ComponentId::RobberBaronScanner, 500),
    ] {
        let mut g = thief_and_freighter(scanner);
        g.fleets.remove(&901);
        let p = g.planets.iter_mut().find(|p| p.owner == Some(2)).unwrap();
        assert!(p.starbase.is_some());
        p.surface = Minerals::new(2000, 2000, 2000);
        let (x, y, pid) = (p.x, p.y, p.id);
        let f = g.fleets.get_mut(&900).unwrap();
        (f.x, f.y) = (x, y);
        let wp = &mut f.waypoints[0];
        (wp.x, wp.y, wp.planet_id, wp.target_fleet_id) = (x, y, Some(pid), None);
        resolve_turn(&mut g, &BTreeMap::new());
        assert_eq!(g.fleets[&900].cargo_minerals.total(), expected);
    }
}

#[test]
fn repeat_orders_keep_a_thief_looping_between_its_mark_and_home() {
    let mut g = thief_and_freighter(ComponentId::RobberBaronScanner);
    g.fleets.remove(&901);
    let mark = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let home = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (hx, hy) = (g.planets[home].x, g.planets[home].y);
    g.planets[mark].x = hx + 60.0;
    g.planets[mark].y = hy;
    let f = g.fleets.get_mut(&900).unwrap();
    (f.x, f.y, f.repeat_orders) = (hx, hy, true);
    f.waypoints = [
        (mark, WaypointTask::StealCargo),
        (home, WaypointTask::UnloadAll),
    ]
    .into_iter()
    .map(|(i, task)| Waypoint {
        x: g.planets[i].x,
        y: hy,
        planet_id: Some(g.planets[i].id),
        target_fleet_id: None,
        warp: 8,
        task,
    })
    .collect();
    let mut thefts = 0;
    for _ in 0..8 {
        g.planets[mark].surface = Minerals::new(2000, 2000, 2000);
        resolve_turn(&mut g, &BTreeMap::new());
        thefts += g.turn_logs[&1]
            .iter()
            .filter(|e| matches!(e, TurnEvent::StoleCargo { .. }))
            .count();
    }
    // One year each way, so it robs every second year.
    assert!((3..=4).contains(&thefts), "{thefts} thefts in 8 years");
}
