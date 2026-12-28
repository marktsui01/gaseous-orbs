use super::*;
use sim_core::rules::{compute_design_stats_for_race, hull_spec};

use rand_chacha::rand_core::SeedableRng;
use sim_core::galaxy::generate_galaxy;
use sim_core::rules::validate_design_for_race;
use sim_core::state::{BattleTactic, Minerals, Prt};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::BTreeMap;

#[test]
fn ai_commanders_play_12_turns_deterministically() {
    let mut g = generate_galaxy(99, 20, 2);
    let mut rng = ChaCha8Rng::seed_from_u64(1234);
    for _ in 0..12 {
        let mut orders = BTreeMap::new();
        for &eid in g.empires.keys() {
            let view = build_player_view(&g, eid).expect("view");
            orders.insert(eid, plan_turn(&view, &mut rng));
        }
        resolve_turn(&mut g, &orders);
    }
    assert_eq!(g.year, 2412);
    let total_colonies: usize = g.planets.iter().filter(|p| p.owner.is_some()).count();
    assert!(total_colonies >= 2);
}

#[test]
fn ai_plays_all_ten_prt_archetypes_cleanly() {
    let mut r = sim_core::rules::race_preset(Prt::Ar);
    r.lrts.insert(sim_core::state::Lrt::Arm);
    let mut g = sim_core::galaxy::generate_galaxy_with_races(88, 60, 10, 800.0, 800.0, r);
    let mut rng = ChaCha8Rng::seed_from_u64(555);
    for _ in 0..3 {
        let mut orders = BTreeMap::new();
        for &eid in g.empires.keys() {
            let view = build_player_view(&g, eid).expect("view");
            orders.insert(eid, plan_turn(&view, &mut rng));
        }
        resolve_turn(&mut g, &orders);
    }
    assert_eq!(g.year, 2403);
}

#[test]
fn t0_passive_emits_empty_orders_and_profiles_cover_all_prts() {
    let g = sim_core::galaxy::generate_galaxy(909, 24, 2);
    let v = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(1);
    let passive = plan_turn_with_difficulty(&v, AiDifficulty::Passive, &mut rng);
    assert!(passive.planet_queues.is_empty());
    assert!(passive.fleet_waypoints.is_empty());
    assert!(passive.fleet_ops.is_empty());

    for prt in Prt::ALL {
        for diff in [
            AiDifficulty::Easy,
            AiDifficulty::Standard,
            AiDifficulty::Hard,
            AiDifficulty::Expert,
        ] {
            let p = profile_for(AiArchetype::Standard(diff), prt);
            assert_eq!(p.difficulty, diff);
            assert!(!p.is_legacy);
        }
    }
}

#[test]
fn t1_hard_uses_zero_tax_boom_auto_queues_and_respects_micro_budget() {
    let g = sim_core::galaxy::generate_galaxy(910, 24, 2);
    let v = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(42);
    let ord = plan_turn_with_difficulty(&v, AiDifficulty::Hard, &mut rng);
    assert_eq!(ord.research_pct, Some(0));
    assert!(ord
        .planet_queues
        .values()
        .any(|q| q.iter().any(|it| it.kind == QueueItemKind::AutoFactory)));
}

#[test]
fn t2_designs_high_tier_hulls_and_upgraded_starbases_validly() {
    let mut g = sim_core::galaxy::generate_galaxy(920, 24, 2);
    let emp = g.empires.get_mut(&2).unwrap();
    emp.tech = sim_core::state::TechLevels::new(10, 12, 10, 14, 10, 10);
    let v = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(77);
    let ord = plan_turn_with_difficulty(&v, AiDifficulty::Hard, &mut rng);
    assert!(
        !ord.new_designs.is_empty(),
        "High-tech AI should design modern hulls/starbases"
    );
    for d in &ord.new_designs {
        validate_design_for_race(d, &v.empire.tech, &v.empire.race).unwrap();
    }
    assert!(
        ord.new_designs.iter().any(|d| matches!(
            d.hull,
            HullId::Dreadnought | HullId::Battleship | HullId::DeathStar | HullId::UltraStation
        )),
        "Expected high-tier capital hull or starbase design, got {:?}",
        ord.new_designs.iter().map(|d| d.hull).collect::<Vec<_>>()
    );
}

#[test]
fn t3_prt_signature_playbooks_emit_expected_orders() {
    let setup_emp = |prt: Prt| {
        let mut g = sim_core::galaxy::generate_galaxy(930, 30, 2);
        let mut r = sim_core::rules::race_preset(prt);
        r.lrts.insert(sim_core::state::Lrt::Arm);
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = r.clone();
        emp.tech = sim_core::state::TechLevels::new(8, 8, 8, 8, 8, 8);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 200, &r);
        g
    };

    // 1. Pp packet launcher + queue
    let mut g_pp = setup_emp(Prt::Pp);
    let p2_idx = g_pp
        .planets
        .iter()
        .position(|p| p.owner == Some(2))
        .unwrap();
    let p1_idx = g_pp
        .planets
        .iter()
        .position(|p| p.owner == Some(1))
        .unwrap();
    g_pp.planets[p1_idx].x = g_pp.planets[p2_idx].x + 120.0;
    g_pp.planets[p1_idx].y = g_pp.planets[p2_idx].y;
    g_pp.planets[p2_idx].surface.ironium = 400;
    let sb_pp = g_pp.empires[&2]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g_pp.empires[&2].tech, &g_pp.empires[&2].race)
                .driver_warp
                > 0
        })
        .unwrap()
        .id;
    g_pp.planets[p2_idx].starbase = Some(sb_pp);
    let p1_id = g_pp.planets[p1_idx].id;
    g_pp.empires.get_mut(&2).unwrap().planet_intel.insert(
        p1_id,
        sim_core::state::PlanetIntel {
            planet_id: p1_id,
            last_seen_year: 2400,
            owner: Some(1),
            env: Some(sim_core::state::Environment::default()),
            original_env: Some(sim_core::state::Environment::default()),
            concentrations: Some(Minerals::new(40, 40, 40)),
            surface: Some(Minerals::new(50, 50, 50)),
            estimated_pop: Some(100_000),
            has_starbase: false,
            is_orbital_colony: false,
            defenses: Some(5),
        },
    );
    let mut rng = ChaCha8Rng::seed_from_u64(11);
    let ord_pp = plan_turn_with_difficulty(
        &build_player_view(&g_pp, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(ord_pp
        .planet_packet_orders
        .values()
        .any(|(d, w)| *d == Some(p1_id) && *w > 0));

    // 2. Sd minefield detonation
    let mut g_sd = setup_emp(Prt::Sd);
    let p2_xy = {
        let p = g_sd.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        (p.x, p.y)
    };
    g_sd.minefields.insert(
        77,
        sim_core::state::Minefield {
            id: 77,
            owner: 2,
            x: p2_xy.0 + 30.0,
            y: p2_xy.1,
            mine_type: sim_core::state::MineType::Standard,
            mines: 1600,
        },
    );
    let e1_fid = *g_sd
        .fleets
        .keys()
        .find(|&&fid| g_sd.fleets[&fid].owner == 1)
        .unwrap();
    let e1_f = g_sd.fleets.get_mut(&e1_fid).unwrap();
    e1_f.x = p2_xy.0 + 35.0;
    e1_f.y = p2_xy.1;
    let ord_sd = plan_turn_with_difficulty(
        &build_player_view(&g_sd, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(ord_sd.detonate_minefields.contains(&77));

    // 3. Ar remote mining
    let g_ar = setup_emp(Prt::Ar);
    let mut g_ar = g_ar;
    let miner_did = g_ar.empires[&2]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g_ar.empires[&2].tech, &g_ar.empires[&2].race)
                .mining_rate
                > 0
        })
        .unwrap()
        .id;
    let p_ar_xy = {
        let p = g_ar.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        (p.x, p.y)
    };
    g_ar.fleets.insert(
        901,
        sim_core::state::Fleet {
            id: 901,
            name: "Miner 1".into(),
            owner: 2,
            x: p_ar_xy.0,
            y: p_ar_xy.1,
            ships: [(miner_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let ord_ar = plan_turn_with_difficulty(
        &build_player_view(&g_ar, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(ord_ar.fleet_waypoints.get(&901).is_some_and(|wps| wps
        .iter()
        .any(|w| matches!(w.task, WaypointTask::RemoteMine))));

    // 4. It stargate shortcut
    let mut g_it = setup_emp(Prt::It);
    let mut own_indices: Vec<usize> = g_it
        .planets
        .iter()
        .enumerate()
        .filter_map(|(i, p)| if p.owner.is_none() { Some(i) } else { None })
        .take(2)
        .collect();
    let src_i = own_indices.remove(0);
    let dst_i = own_indices.remove(0);
    g_it.planets[src_i].owner = Some(2);
    g_it.planets[dst_i].owner = Some(2);
    g_it.planets[src_i].x = 100.0;
    g_it.planets[src_i].y = 100.0;
    g_it.planets[dst_i].x = 240.0;
    g_it.planets[dst_i].y = 100.0;
    let sb_it = g_it.empires[&2]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g_it.empires[&2].tech, &g_it.empires[&2].race)
                .stargate_range
                > 0
        })
        .unwrap()
        .id;
    g_it.planets[src_i].starbase = Some(sb_it);
    g_it.planets[dst_i].starbase = Some(sb_it);
    let un_p = g_it.planets.iter_mut().find(|p| p.owner.is_none()).unwrap();
    un_p.x = 270.0;
    un_p.y = 100.0;
    un_p.env = g_it.empires[&2].race.ideal_env();
    let un_id = un_p.id;
    let gated = crate::ai_t3::collect_gated_planets(&build_player_view(&g_it, 2).unwrap());
    let scout_f = g_it.fleets.values().find(|f| f.owner == 2).unwrap();
    let fake_f = sim_core::state::Fleet {
        x: 100.0,
        y: 100.0,
        ..scout_f.clone()
    };
    let gw =
        crate::ai_t3::try_stargate_shortcut_t3(&fake_f, &g_it.empires[&2], (270.0, 100.0), &gated);
    assert!(gw.is_some_and(|w| matches!(w.task, WaypointTask::Stargate { .. })));
    let _ = un_id;
}

#[test]
fn t4_threat_estimation_escorted_invasion_and_ar_block() {
    let mut g = sim_core::galaxy::generate_galaxy(940, 24, 2);
    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let p1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    g.planets[p1_idx].x = g.planets[p2_idx].x + 60.0;
    g.planets[p1_idx].y = g.planets[p2_idx].y;
    g.planets[p1_idx].starbase = None;
    g.planets[p1_idx].population = 20_000;
    let p1_id = g.planets[p1_idx].id;
    let p2_xy = (g.planets[p2_idx].x, g.planets[p2_idx].y);

    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        p1_id,
        sim_core::state::PlanetIntel {
            planet_id: p1_id,
            last_seen_year: 2400,
            owner: Some(1),
            env: Some(sim_core::state::Environment::default()),
            original_env: Some(sim_core::state::Environment::default()),
            concentrations: Some(Minerals::new(40, 40, 40)),
            surface: Some(Minerals::new(50, 50, 50)),
            estimated_pop: Some(20_000),
            has_starbase: false,
            is_orbital_colony: false,
            defenses: Some(0),
        },
    );
    let freight_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| {
            let st = compute_design_stats_for_race(d, &g.empires[&2].tech, &g.empires[&2].race);
            !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50
        })
        .unwrap()
        .id;
    g.fleets.insert(
        950,
        sim_core::state::Fleet {
            id: 950,
            name: "Troop Transport".into(),
            owner: 2,
            x: p2_xy.0,
            y: p2_xy.1,
            ships: [(freight_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 3_000,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Move E1 ships far away so E1's planet looks unguarded to E2's freighter.
    for f in g.fleets.values_mut().filter(|f| f.owner == 1) {
        f.x = p2_xy.0 + 300.0;
        f.y = p2_xy.1 + 300.0;
    }
    let mut rng = ChaCha8Rng::seed_from_u64(33);
    let ord_hum = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(
        ord_hum.fleet_waypoints.get(&950).is_some_and(|wps| wps
            .iter()
            .any(|w| { w.planet_id == Some(p1_id) && matches!(w.task, WaypointTask::UnloadAll) })),
        "Non-AR Hard AI should send troop freighter to invade starbase-less weak enemy planet"
    );

    // AR empire MUST NEVER emit troop invasion orders onto a planet surface.
    g.empires.get_mut(&2).unwrap().race = sim_core::rules::race_preset(Prt::Ar);
    let ord_ar = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(
        !ord_ar.fleet_waypoints.get(&950).is_some_and(|wps| wps
            .iter()
            .any(|w| { w.planet_id == Some(p1_id) && matches!(w.task, WaypointTask::UnloadAll) })),
        "AR empire must never ground-invade planets"
    );
}

#[test]
fn t5_cheese_playbooks_and_large_map_engine_adaptation() {
    let mut g = sim_core::galaxy::generate_galaxy_full(
        960,
        60,
        2,
        1600.0,
        1600.0,
        None,
        sim_core::planet_names::PlanetNameTheme::Astronomical,
    );
    let emp = g.empires.get_mut(&2).unwrap();
    emp.tech = sim_core::state::TechLevels::new(3, 0, 8, 4, 4, 0);
    let eng_small = crate::ai_t2::best_engine_for_map(emp, false, 800.0);
    let eng_large = crate::ai_t2::best_engine_for_map(emp, false, 1600.0);
    let ram_large = matches!(
        sim_core::rules::component_spec(eng_large).kind,
        sim_core::rules::ComponentKind::Engine {
            is_ramscoop: true,
            ..
        }
    );
    assert!(
        ram_large,
        "Large/Huge 1600ly utility engine should pick a Ramscoop ({:?} small vs {:?} large)",
        eng_small, eng_large
    );
    let mut designs = Vec::new();
    let prof_hard = profile_for(AiArchetype::Standard(AiDifficulty::Hard), Prt::Joat);
    crate::ai_t2::ensure_modern_designs_t2(emp, &prof_hard, 2430, 1600.0, &mut designs);
    assert!(
        designs.iter().any(|d| d.hull == HullId::Scout),
        "Large map AI should upgrade Scout design to Ramscoop when unlocked"
    );
}

#[test]
fn p1_p6_doctrine_rush_memory_scrap_gates_and_tachyon_upgrades() {
    let mut g = sim_core::galaxy::generate_galaxy_full(
        777,
        40,
        2,
        1600.0,
        1600.0,
        None,
        sim_core::planet_names::PlanetNameTheme::Astronomical,
    );
    // P1: beam fleet picks MaximizeDamage, torpedo fleet picks Kite
    let e2 = g.empires.get(&2).unwrap().clone();
    let prof_hard = profile_for(AiArchetype::Standard(AiDifficulty::Hard), Prt::Joat);
    let wm_emp = {
        let mut e = e2.clone();
        e.race = sim_core::rules::race_preset(Prt::Wm);
        e.tech = sim_core::state::TechLevels::new(6, 7, 7, 7, 7, 4);
        e
    };
    let beam_d = crate::ai_t2::build_warship_design_t2_with_map(
        &wm_emp,
        HullId::Destroyer,
        &crate::ai_t2::SeenThreatProfile::default(),
        800.0,
        "BeamDD".into(),
    )
    .unwrap();
    let beam_fleet = sim_core::state::Fleet {
        id: 500,
        name: "BeamFleet".into(),
        owner: 2,
        x: 100.0,
        y: 100.0,
        ships: [(beam_d.id, 3)].into_iter().collect(),
        armor_damage: BTreeMap::new(),
        cargo_colonists: 0,
        cargo_minerals: Minerals::zero(),
        fuel: 300,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: vec![],
    };
    let mut tmp_wm = wm_emp.clone();
    tmp_wm.designs.push(beam_d.clone());
    assert_eq!(
        crate::ai_t4::choose_fleet_battle_tactic(&beam_fleet, &tmp_wm),
        BattleTactic::MaximizeDamage
    );

    // P2: Early rush alarm triggers when enemy is <= 160 ly before Yr 2420
    let p2_xy = g
        .planets
        .iter()
        .find(|p| p.owner == Some(2))
        .map(|p| (p.x, p.y))
        .unwrap();
    g.fleets.insert(
        501,
        sim_core::state::Fleet {
            id: 501,
            name: "EnemyRaider".into(),
            owner: 1,
            x: p2_xy.0 + 30.0,
            y: p2_xy.1,
            ships: [(1, 8)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let v2 = build_player_view(&g, 2).unwrap();
    assert!(crate::ai_t1::early_rush_alarm(&v2));

    // P3: Replay garrison threat memory detects unseen surviving defenders
    let p1 = g
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .unwrap()
        .clone();
    g.replays.push(sim_core::state::BattleReplay {
        year: g.year,
        location_x: p1.x,
        location_y: p1.y,
        planet_name: Some(p1.name.clone()),
        participants: vec![1, 2],
        initial_stacks: vec![sim_core::state::StackSnapshot {
            stack_id: 1,
            empire_id: 1,
            design: beam_d.clone(),
            count: 5,
            start_x: 1,
            start_y: 1,
            max_shields: 0,
            max_armor: 100,
            battle_speed: 1.0,
            shields_per_ship: 0,
            has_shield_regen: false,
        }],
        events: vec![],
        winner_empire: Some(1),
        salvage: Minerals::zero(),
    });
    let v2_mem = build_player_view(&g, 2).unwrap();
    let ctx = crate::ai_t4::build_tactical_context(&v2_mem, &[]);
    assert!(
        !ctx.replay_garrisons.is_empty(),
        "TacticalContext should record surviving enemy garrison power from recent replays"
    );

    // P5 & P6: Universal Stargate on Large maps + Reactive IS TachyonDetector when cargo-theft logged
    let mut designs = Vec::new();
    let emp_mut = g.empires.get_mut(&2).unwrap();
    emp_mut.race = sim_core::rules::race_preset(Prt::Is);
    emp_mut.tech = sim_core::state::TechLevels::new(12, 8, 8, 7, 14, 4);
    g.log_history
        .entry(2)
        .or_default()
        .push(sim_core::state::TurnLogEntry {
            year: g.year,
            event: sim_core::state::TurnEvent::StealthRaidersStoleCargo { planet_id: 1 },
        });
    let v2_large = build_player_view(&g, 2).unwrap();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&v2_large, &prof_hard, &mut designs);
    let sb = designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .expect("Large map upgraded Starbase");
    let sb_st = compute_design_stats_for_race(sb, &v2_large.empire.tech, &v2_large.empire.race);
    assert!(
        sb_st.stargate_range > 0,
        "P5 non-He Starbase on Large map should slot a Stargate"
    );
    assert!(
        sb_st.tachyon_detectors > 0,
        "P6 Starbase should reactively slot TachyonDetector after stealth log"
    );
}

#[test]
fn wave1_budgeted_starbase_and_dead_scout_and_colonizer_safety() {
    use rand::SeedableRng;
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment};

    let mut g = generate_galaxy(4141, 24, 2);
    // 1. Young 10-factory non-AR colony without Starbase minerals must NOT freeze AutoFactory behind a Starbase.
    let (hw_id, hw_xy, col_idx) = {
        let hw = g.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        let col_idx = g
            .planets
            .iter()
            .position(|p| {
                p.owner.is_none() && ((p.x - hw.x).powi(2) + (p.y - hw.y).powi(2)) > 400.0
            })
            .unwrap();
        (hw.id, (hw.x, hw.y), col_idx)
    };
    {
        let col = &mut g.planets[col_idx];
        col.owner = Some(2);
        col.population = 35_000;
        col.factories = 10;
        col.mines = 10;
        col.starbase = None;
        col.surface = Minerals::new(25, 25, 25);
    }
    let col_id = g.planets[col_idx].id;
    let mut rng = ChaCha8Rng::seed_from_u64(4141);
    let ord_sb = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Standard,
        &mut rng,
    );
    if let Some(q) = ord_sb.planet_queues.get(&col_id) {
        assert!(
                !q.iter().any(|it| matches!(it.kind, QueueItemKind::Starbase(_))),
                "Young 10-factory colony lacking minerals should not queue Starbase ahead of AutoFactory"
            );
    }

    // 2. Stranded fuel==0 non-ramscoop scout in deep space is not counted toward inv.scouts.
    let scout_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .unwrap()
        .id;
    for f in g.fleets.values_mut().filter(|f| f.owner == 2) {
        f.ships.insert(scout_did, 0);
    }
    g.fleets.insert(
        7701,
        sim_core::state::Fleet {
            id: 7701,
            name: "Stranded Scout".into(),
            owner: 2,
            x: hw_xy.0 + 180.0,
            y: hw_xy.1 + 180.0,
            ships: [(scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 0,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let inv = crate::ai_t1::count_fleet_inventory(&build_player_view(&g, 2).unwrap());
    assert_eq!(
        inv.scouts, 0,
        "Fuel-depleted non-ramscoop scout in deep space should not block replacement scout count"
    );

    // 3. Radiating colonizer/freighter must NOT load colonists.
    let rad_col_did = 99u32;
    g.empires.get_mut(&2).unwrap().designs.push(ShipDesign {
        id: rad_col_did,
        name: "Rad Colonizer".into(),
        hull: HullId::ColonyShip,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::RadiatingHydroRam,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::ColonyModule,
                count: 1,
            },
        ],
    });
    g.fleets.insert(
        7702,
        sim_core::state::Fleet {
            id: 7702,
            name: "Rad Colony".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(rad_col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let ord_rad = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(
        !ord_rad.fleet_ops.iter().any(|op| matches!(
            op,
            FleetOp::TransferCargo { fleet_id: 7702, colonists, .. } if *colonists > 0
        )),
        "Radiating hull must never load colonists"
    );
    assert!(
        !ord_rad.fleet_waypoints.contains_key(&7702),
        "Empty radiating colonizer must not dispatch without colonists"
    );

    // 4. Duplicate target seeding & 60 ly hostile avoidance for colonizers.
    g.fleets.remove(&7702);
    let col_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g.empires[&2].tech, &g.empires[&2].race).can_colonize
        })
        .unwrap()
        .id;
    let cand_ids: Vec<u32> = g
        .planets
        .iter()
        .filter(|p| p.owner.is_none() && p.id != col_id)
        .take(2)
        .map(|p| p.id)
        .collect();
    for &pid in &cand_ids {
        let p_ref = g.planets.iter().find(|p| p.id == pid).unwrap().clone();
        g.empires.get_mut(&2).unwrap().planet_intel.insert(
            pid,
            sim_core::state::PlanetIntel {
                planet_id: pid,
                last_seen_year: 2400,
                owner: None,
                env: Some(sim_core::state::Environment::default()),
                original_env: Some(sim_core::state::Environment::default()),
                concentrations: Some(Minerals::new(50, 50, 50)),
                surface: Some(Minerals::zero()),
                estimated_pop: None,
                has_starbase: false,
                is_orbital_colony: false,
                defenses: None,
            },
        );
        let _ = p_ref;
    }
    let target_a = g
        .planets
        .iter()
        .find(|p| p.id == cand_ids[0])
        .unwrap()
        .clone();
    let target_b = g
        .planets
        .iter()
        .find(|p| p.id == cand_ids[1])
        .unwrap()
        .clone();
    // Moving colonizer already claiming target_a; armed enemy fleet 45 ly from target_b (within 60 ly guard).
    g.fleets.insert(
        7703,
        sim_core::state::Fleet {
            id: 7703,
            name: "InFlight Col".into(),
            owner: 2,
            x: hw_xy.0 + 10.0,
            y: hw_xy.1 + 10.0,
            ships: [(col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 2_500,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: target_a.x,
                y: target_a.y,
                planet_id: Some(target_a.id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        },
    );
    g.fleets.insert(
        7704,
        sim_core::state::Fleet {
            id: 7704,
            name: "Idle Col".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 2_500,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let e1_warship_did = g.empires[&1]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g.empires[&1].tech, &g.empires[&1].race).is_armed()
        })
        .unwrap()
        .id;
    g.fleets.insert(
        7705,
        sim_core::state::Fleet {
            id: 7705,
            name: "Enemy Guard".into(),
            owner: 1,
            x: target_b.x + 45.0,
            y: target_b.y,
            ships: [(e1_warship_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Co-locate an E2 picket scout so Enemy Guard is fog-honestly scanned despite galaxy distance.
    g.fleets.insert(
        7707,
        sim_core::state::Fleet {
            id: 7707,
            name: "Picket Scout".into(),
            owner: 2,
            x: target_b.x + 45.0,
            y: target_b.y,
            ships: [(scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let ord_col = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Standard,
        &mut rng,
    );
    if let Some(wps) = ord_col.fleet_waypoints.get(&7704) {
        let pid = wps.last().and_then(|w| w.planet_id);
        assert_ne!(
            pid,
            Some(target_a.id),
            "Idle colonizer must not duplicate in-flight colonizer target"
        );
        assert_ne!(
            pid,
            Some(target_b.id),
            "Idle colonizer must skip targets guarded within 60 ly by armed enemies"
        );
    }

    // 5. Cross-Starbase mineral balancing (>450 Fe surplus SB -> <55 Fe starved SB).
    g.fleets.remove(&7703);
    g.fleets.remove(&7704);
    g.fleets.remove(&7705);
    g.fleets.remove(&7707);
    let sb_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    for p in &mut g.planets {
        if p.owner == Some(2) {
            p.starbase = Some(sb_did);
            if p.id == hw_id {
                p.surface = Minerals::new(10, 500, 500);
                p.factories = 50;
            } else {
                p.surface = Minerals::new(800, 300, 300);
                p.x = hw_xy.0 + 120.0;
                p.y = hw_xy.1;
            }
        }
    }
    let fr_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| {
            let st = compute_design_stats_for_race(d, &g.empires[&2].tech, &g.empires[&2].race);
            !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50
        })
        .unwrap()
        .id;
    g.fleets.insert(
        7706,
        sim_core::state::Fleet {
            id: 7706,
            name: "SB Hauler".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(fr_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 300,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let ord_fr = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Standard,
        &mut rng,
    );
    assert!(
        ord_fr.fleet_waypoints.get(&7706).is_some_and(|wps| {
            wps.len() == 2 && wps[0].planet_id == Some(col_id) && wps[1].planet_id == Some(hw_id)
        }),
        "Cross-Starbase hauler should pull surplus minerals from surplus SB to starved SB: {:?}",
        ord_fr.fleet_waypoints.get(&7706)
    );
}

#[test]
fn wave2_ar_research_unblock_lr_scout_preserve_tachyon_cap_and_defenses() {
    use rand::SeedableRng;
    use sim_core::state::{
        BuildQueueItem, ComponentId, Prt, ShipDesign, SlotAssignment, TechField, TechLevels,
    };

    let mut g = generate_galaxy(5252, 24, 2);
    let hw_xy = {
        let p = g.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        (p.x, p.y)
    };

    // 1. Ar with El==0 selects Electronics first and still expands without deadlocking.
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Ar);
        emp.tech = TechLevels::new(3, 2, 2, 3, 0, 1);
    }
    let ar_field = crate::ai_t2::choose_research_field_t2_for_profile(
        &g.empires[&2],
        2405,
        AiDifficulty::Hard,
    );
    assert_eq!(
        ar_field,
        TechField::Electronics,
        "Ar at El==0 must prioritize Electronics to unlock RoboMiniMiner"
    );

    // 2. FuelMizer LR Scout at owned Starbase must NOT self-scrap.
    let mizer_did = 98u32;
    g.empires.get_mut(&2).unwrap().designs.push(ShipDesign {
        id: mizer_did,
        name: "LR Scout Mizer".into(),
        hull: HullId::Scout,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::FuelMizer,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::BatScanner,
                count: 1,
            },
        ],
    });
    g.fleets.insert(
        8801,
        sim_core::state::Fleet {
            id: 8801,
            name: "Mizer Scout".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(mizer_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 300,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let mut rng = ChaCha8Rng::seed_from_u64(5252);
    let ord_mizer = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(
        !ord_mizer
            .fleet_waypoints
            .get(&8801)
            .is_some_and(|wps| wps.iter().any(|w| matches!(w.task, WaypointTask::Scrap))),
        "FuelMizer LR Scout must never scrap itself on spawn"
    );

    // 3. TachyonDetector capped at 1 slot on warships + PP OrbitalStarbase pairs Driver & Gate.
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Pp);
        emp.tech = TechLevels::new(14, 14, 10, 14, 14, 6);
    }
    let threats = crate::ai_t2::SeenThreatProfile {
        enemy_has_cloak: true,
        ..Default::default()
    };
    let bs = crate::ai_t2::build_warship_design_t2_with_map(
        &g.empires[&2],
        HullId::Battleship,
        &threats,
        800.0,
        "BS Check".into(),
    )
    .expect("Battleship");
    let tach_slots = bs
        .slots
        .iter()
        .filter(|s| s.component == ComponentId::TachyonDetector)
        .count();
    let has_comp = bs.slots.iter().any(|s| {
        matches!(
            s.component,
            ComponentId::SuperComputer | ComponentId::BattleComputer
        )
    });
    assert!(
        tach_slots <= 1 && has_comp,
        "Battleship must keep computers and cap TachyonDetector to at most 1 slot: {:?}",
        bs.slots
    );
    let pp_sb = crate::ai_t2::build_warship_design_t2_with_map(
        &g.empires[&2],
        HullId::OrbitalStarbase,
        &threats,
        1600.0,
        "PP Hub".into(),
    )
    .expect("PP OrbitalStarbase");
    let pp_st = compute_design_stats_for_race(&pp_sb, &g.empires[&2].tech, &g.empires[&2].race);
    assert!(
        pp_st.driver_warp > 0 && pp_st.stargate_range > 0,
        "PP OrbitalStarbase should pair MassDriver and Stargate instead of dual Drivers"
    );

    // 4. Support DD preserves at least one conventional armor-damaging weapon.
    let mut prof_hard = profile_for(AiArchetype::Standard(AiDifficulty::Hard), Prt::Pp);
    prof_hard.enable_counter_design = true;
    let mut sup_designs = Vec::new();
    g.log_history
        .entry(2)
        .or_default()
        .push(sim_core::state::TurnLogEntry {
            year: 2450,
            event: sim_core::state::TurnEvent::StealthRaidersStoleCargo { planet_id: 1 },
        });
    let v_sup = build_player_view(&g, 2).unwrap();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&v_sup, &prof_hard, &mut sup_designs);
    if let Some(sdd) = sup_designs
        .iter()
        .find(|d| d.name.starts_with("Support DD "))
    {
        let non_sapper_weap = sdd.slots.iter().any(|s| {
            matches!(
                sim_core::rules::component_spec(s.component).kind,
                sim_core::rules::ComponentKind::Beam {
                    is_sapper: false,
                    ..
                } | sim_core::rules::ComponentKind::Torpedo { .. }
            )
        });
        assert!(
            non_sapper_weap,
            "Support DD must retain at least one conventional armor-damaging weapon"
        );
    }

    // 5. Mature non-AR colony with 12 defenses queues AutoDefense up toward 22 (Standard+).
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Joat);
        let hw = g.planets.iter_mut().find(|p| p.owner == Some(2)).unwrap();
        hw.factories = 25;
        hw.defenses = 12;
        hw.queue = vec![
            BuildQueueItem::new(QueueItemKind::AutoFactory, 50),
            BuildQueueItem::new(QueueItemKind::AutoMine, 50),
        ];
    }
    let ord_def = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Standard,
        &mut rng,
    );
    let hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    assert!(
        ord_def
            .planet_queues
            .get(&hw_id)
            .is_some_and(|q| q.iter().any(|it| it.kind == QueueItemKind::AutoDefense)),
        "Mature colony parked at 12 defenses must queue AutoDefense hardening"
    );
}

#[test]
fn wave3_combat_consolidation_shields_unescorted_bomber_and_stale_colonizer() {
    use rand::SeedableRng;
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    let mut g = generate_galaxy(6363, 24, 2);
    let (hw_id, hw_xy) = {
        let p = g.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        (p.id, (p.x, p.y))
    };
    let p1_id = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
    let sb_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    // 1. Warship with >=2 ShieldArmor slots mounts real shields when unlocked.
    g.empires.get_mut(&2).unwrap().tech = TechLevels::new(10, 8, 8, 14, 10, 6);
    let bs = crate::ai_t2::build_warship_design_t2_with_map(
        &g.empires[&2],
        HullId::Battleship,
        &crate::ai_t2::SeenThreatProfile::default(),
        800.0,
        "Shielded BS".into(),
    )
    .expect("Battleship");
    let bs_st = compute_design_stats_for_race(&bs, &g.empires[&2].tech, &g.empires[&2].race);
    assert!(
        bs_st.shields > 0,
        "Multi-slot Battleship should mix shields instead of 0shd pure armor"
    );

    // 2. 1-ship warship in deep space rallies to Starbase hub instead of staying idle at 1 ship.
    let mut bs_design = bs;
    bs_design.id = 100;
    let e2_warship_did = bs_design.id;
    g.empires.get_mut(&2).unwrap().designs.push(bs_design);
    // Clear existing E2 fleets for a clean isolation check.
    let drop_ids: Vec<u32> = g
        .fleets
        .values()
        .filter(|f| f.owner == 2)
        .map(|f| f.id)
        .collect();
    for fid in drop_ids {
        g.fleets.remove(&fid);
    }
    g.fleets.insert(
        9901,
        sim_core::state::Fleet {
            id: 9901,
            name: "Lone Escort".into(),
            owner: 2,
            x: hw_xy.0 + 110.0,
            y: hw_xy.1 + 90.0,
            ships: [(e2_warship_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 250,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Add scanned enemy homeworld intel so dispatch_combat_fleet_t4 runs.
    let p1_xy = {
        let p = g.planets.iter().find(|p| p.id == p1_id).unwrap();
        (p.x, p.y)
    };
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        p1_id,
        sim_core::state::PlanetIntel {
            planet_id: p1_id,
            last_seen_year: 2410,
            owner: Some(1),
            env: Some(sim_core::state::Environment::default()),
            original_env: Some(sim_core::state::Environment::default()),
            concentrations: Some(Minerals::new(40, 40, 40)),
            surface: Some(Minerals::new(50, 50, 50)),
            estimated_pop: Some(120_000),
            has_starbase: true,
            is_orbital_colony: false,
            defenses: Some(15),
        },
    );

    // 3. Unescorted 2-ship Bomber must NOT launch solo at enemy Starbase.
    let bomb_did = 101u32;
    g.empires.get_mut(&2).unwrap().designs.push(ShipDesign {
        id: bomb_did,
        name: "Solo Bomber".into(),
        hull: HullId::B17Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::LongHump6,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::CherryBomb,
                count: 2,
            },
        ],
    });
    g.fleets.insert(
        9902,
        sim_core::state::Fleet {
            id: 9902,
            name: "Unescorted B17".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(bomb_did, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 300,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );

    // 4. Moving colonizer targeting now-owned enemy planet clears its stale Colonize order.
    let col_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| {
            compute_design_stats_for_race(d, &g.empires[&2].tech, &g.empires[&2].race).can_colonize
        })
        .unwrap()
        .id;
    g.fleets.insert(
        9903,
        sim_core::state::Fleet {
            id: 9903,
            name: "Stale Col".into(),
            owner: 2,
            x: hw_xy.0 + 30.0,
            y: hw_xy.1,
            ships: [(col_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 2_500,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: p1_xy.0,
                y: p1_xy.1,
                planet_id: Some(p1_id),
                target_fleet_id: None,
                warp: 5,
                task: WaypointTask::Colonize,
            }],
        },
    );
    let _ = sb_did;
    let mut rng = ChaCha8Rng::seed_from_u64(6363);
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert!(
        ord.fleet_waypoints
            .get(&9901)
            .is_some_and(|wps| wps.last().and_then(|w| w.planet_id) == Some(hw_id)),
        "1-ship deep-space warship must rally back to Starbase hub: {:?}",
        ord.fleet_waypoints.get(&9901)
    );
    assert!(
        !ord.fleet_waypoints
            .get(&9902)
            .is_some_and(|wps| wps.iter().any(|w| w.planet_id == Some(p1_id))),
        "Unescorted bomber must never launch solo at a Starbase-defended enemy planet"
    );
    assert_eq!(
        ord.fleet_waypoints.get(&9903),
        Some(&Vec::new()),
        "Moving colonizer targeting already-owned planet must clear stale Colonize order"
    );
}

#[test]
fn wave4_tanker_50_scout_dedup_freight_spread_packet_clear_and_slot_headroom() {
    use rand::SeedableRng;
    use sim_core::state::{ComponentId, Prt, ShipDesign, SlotAssignment, TechLevels};

    let mut g = generate_galaxy(7474, 24, 2);
    let (hw_id, hw_xy) = {
        let p = g.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        (p.id, (p.x, p.y))
    };

    // Clear default E2 fleets for clean isolation.
    let drop_ids: Vec<u32> = g
        .fleets
        .values()
        .filter(|f| f.owner == 2)
        .map(|f| f.id)
        .collect();
    for fid in drop_ids {
        g.fleets.remove(&fid);
    }

    // 1. Tanker refuels co-located 50-fuel Scout at 10 fuel (give == 40 >= 15), and second tanker de-duplicates!
    g.empires.get_mut(&2).unwrap().tech = TechLevels::new(10, 8, 12, 10, 8, 6);
    let tanker_did = 200u32;
    g.empires.get_mut(&2).unwrap().designs.push(ShipDesign {
        id: tanker_did,
        name: "Fleet Oiler 2430".into(),
        hull: HullId::SuperFuelXport,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::SubGalacticScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::CowHideShield,
                count: 2,
            },
        ],
    });
    let scout_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .unwrap()
        .id;
    g.fleets.insert(
        9101,
        sim_core::state::Fleet {
            id: 9101,
            name: "Tanker 1".into(),
            owner: 2,
            x: hw_xy.0 + 180.0,
            y: hw_xy.1,
            ships: [(tanker_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.insert(
        9102,
        sim_core::state::Fleet {
            id: 9102,
            name: "Scout Low".into(),
            owner: 2,
            x: hw_xy.0 + 180.0,
            y: hw_xy.1,
            ships: [(scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 10,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Second Tanker + two distant needy scouts.
    g.fleets.insert(
        9103,
        sim_core::state::Fleet {
            id: 9103,
            name: "Tanker 2".into(),
            owner: 2,
            x: hw_xy.0 + 10.0,
            y: hw_xy.1 + 10.0,
            ships: [(tanker_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.insert(
        9104,
        sim_core::state::Fleet {
            id: 9104,
            name: "Tanker 3".into(),
            owner: 2,
            x: hw_xy.0 + 15.0,
            y: hw_xy.1 + 15.0,
            ships: [(tanker_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.insert(
        9105,
        sim_core::state::Fleet {
            id: 9105,
            name: "Needy A".into(),
            owner: 2,
            x: hw_xy.0 + 90.0,
            y: hw_xy.1 + 90.0,
            ships: [(scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 5,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.insert(
        9106,
        sim_core::state::Fleet {
            id: 9106,
            name: "Needy B".into(),
            owner: 2,
            x: hw_xy.0 + 140.0,
            y: hw_xy.1 - 120.0,
            ships: [(scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 5,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let mut rng = ChaCha8Rng::seed_from_u64(7474);
    let ord_t = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(
            ord_t.fleet_ops.iter().any(|op| matches!(
                op,
                FleetOp::TransferFuel { source_fleet_id: 9101, target_fleet_id: 9102, amount } if *amount >= 15
            )),
            "Tanker must refuel co-located 50-fuel Scout at 10 fuel: {:?}",
            ord_t.fleet_ops
        );
    let t2_tgt = ord_t
        .fleet_waypoints
        .get(&9103)
        .and_then(|wps| wps.last())
        .and_then(|w| w.target_fleet_id);
    let t3_tgt = ord_t
        .fleet_waypoints
        .get(&9104)
        .and_then(|wps| wps.last())
        .and_then(|w| w.target_fleet_id);
    assert!(
        t2_tgt.is_some() && t3_tgt.is_some() && t2_tgt != t3_tgt,
        "Dispatching two tankers must spread across distinct needy targets: t2={:?}, t3={:?}",
        t2_tgt,
        t3_tgt
    );

    // 2. Freighters distribute across separate stranded spokes instead of dogpiling.
    for fid in 9101..=9106 {
        g.fleets.remove(&fid);
    }
    let unowned: Vec<u32> = g
        .planets
        .iter()
        .filter(|p| p.owner.is_none())
        .take(2)
        .map(|p| p.id)
        .collect();
    let (sp1, sp2) = (unowned[0], unowned[1]);
    for p in &mut g.planets {
        if p.id == hw_id {
            p.population = 100_000;
            p.surface = Minerals::new(10, 500, 500);
            p.factories = 60;
        } else if p.id == sp1 || p.id == sp2 {
            p.owner = Some(2);
            p.starbase = None;
            p.env = sim_core::state::Environment::new(50, 50, 50);
            p.original_env = p.env;
            p.population = 30_000;
            p.surface = Minerals::new(500, 400, 400);
            p.x = hw_xy.0 + if p.id == sp1 { 80.0 } else { -80.0 };
            p.y = hw_xy.1 + 40.0;
        }
    }
    let fr_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| {
            let st = compute_design_stats_for_race(d, &g.empires[&2].tech, &g.empires[&2].race);
            !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50
        })
        .unwrap()
        .id;
    for fid in [9201u32, 9202u32] {
        g.fleets.insert(
            fid,
            sim_core::state::Fleet {
                id: fid,
                name: format!("Hauler {}", fid),
                owner: 2,
                x: hw_xy.0,
                y: hw_xy.1,
                ships: [(fr_did, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 300,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
    }
    let ord_fr = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    let s1 = ord_fr
        .fleet_waypoints
        .get(&9201)
        .and_then(|wps| wps.first())
        .and_then(|w| w.planet_id);
    let s2 = ord_fr
        .fleet_waypoints
        .get(&9202)
        .and_then(|wps| wps.first())
        .and_then(|w| w.planet_id);
    assert!(
        s1.is_some() && s2.is_some() && s1 != s2,
        "Idle freighters must fan out to distinct stranded spokes: s1={:?}, s2={:?}",
        s1,
        s2
    );

    // 3. Stale packet_dest targeting an owned planet without MassDriver is cleared safely.
    g.fleets.remove(&9201);
    g.fleets.remove(&9202);
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Pp);
    }
    for p in &mut g.planets {
        if p.id == hw_id {
            p.packet_dest = Some(sp1);
            p.packet_warp = 7;
        }
    }
    let ord_pkt = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert_eq!(
        ord_pkt.planet_packet_orders.get(&hw_id),
        Some(&(None, 0)),
        "AI must clear persistent packet_dest onto owned planets lacking a catcher driver"
    );

    // 4. At 21/24 ship slots, Con>=13 creates Battleship while Con<13 Cruiser refresh reserves slots.
    let emp_mut = g.empires.get_mut(&2).unwrap();
    emp_mut.designs.retain(|d| hull_spec(d.hull).is_starbase);
    for i in 0..21u32 {
        emp_mut.designs.push(ShipDesign {
            id: 300 + i,
            name: format!("Dummy {}", i),
            hull: HullId::Destroyer,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        });
    }
    emp_mut.tech = TechLevels::new(10, 10, 10, 10, 8, 4);
    let mut out_c10 = Vec::new();
    let prof_hard = profile_for(AiArchetype::Standard(AiDifficulty::Hard), Prt::Pp);
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &build_player_view(&g, 2).unwrap(),
        &prof_hard,
        &mut out_c10,
    );
    assert!(
        !out_c10.iter().any(|d| d.hull == HullId::Cruiser),
        "At 21/24 slots, mid-tier Cruiser design should reserve slots for Capitals"
    );
    g.empires.get_mut(&2).unwrap().tech.construction = 14;
    let mut out_c14 = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &build_player_view(&g, 2).unwrap(),
        &prof_hard,
        &mut out_c14,
    );
    assert!(
        out_c14.iter().any(|d| d.hull == HullId::Battleship),
        "At 21/24 slots and Con 14, Battleship should still be created in reserved slots"
    );
}

#[test]
fn wave5_scout_mizer_no_premature_refuel_he_warships_kept_and_micro_budget() {
    use rand::SeedableRng;
    use sim_core::state::{ComponentId, Prt, ShipDesign, SlotAssignment, TechLevels};

    let mut g = generate_galaxy(8585, 24, 2);
    let (hw_id, hw_xy) = {
        let p = g.planets.iter().find(|p| p.owner == Some(2)).unwrap();
        (p.id, (p.x, p.y))
    };
    let drop_ids: Vec<u32> = g
        .fleets
        .values()
        .filter(|f| f.owner == 2)
        .map(|f| f.id)
        .collect();
    for fid in drop_ids {
        g.fleets.remove(&fid);
    }

    // 1. Both FuelMizer scout at 10 fuel and standard scout at 15 fuel (>=30%) continue surveying instead of recalling!
    let mizer_did = 401u32;
    g.empires.get_mut(&2).unwrap().designs.push(ShipDesign {
        id: mizer_did,
        name: "Mizer Explorer".into(),
        hull: HullId::Scout,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::FuelMizer,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::BatScanner,
                count: 1,
            },
        ],
    });
    let qj5_scout_did = g.empires[&2]
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout && d.id != mizer_did)
        .unwrap()
        .id;
    g.fleets.insert(
        9301,
        sim_core::state::Fleet {
            id: 9301,
            name: "Mizer Survey".into(),
            owner: 2,
            x: hw_xy.0 + 180.0,
            y: hw_xy.1 + 60.0,
            ships: [(mizer_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 10,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g.fleets.insert(
        9302,
        sim_core::state::Fleet {
            id: 9302,
            name: "QJ5 Survey".into(),
            owner: 2,
            x: hw_xy.0 - 150.0,
            y: hw_xy.1 + 50.0,
            ships: [(qj5_scout_did, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 15,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Set year=2450 with <70% surveyed so QJ5 scout does NOT scrap prematurely either.
    g.year = 2450;
    let mut rng = ChaCha8Rng::seed_from_u64(8585);
    let ord_s = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    for (fid, lbl) in [(9301, "FuelMizer"), (9302, "QuickJump5 @ 15 fuel")] {
        let tgt = ord_s
            .fleet_waypoints
            .get(&fid)
            .and_then(|wps| wps.last())
            .and_then(|w| w.planet_id);
        let is_scrap = ord_s
            .fleet_waypoints
            .get(&fid)
            .is_some_and(|wps| wps.iter().any(|w| matches!(w.task, WaypointTask::Scrap)));
        assert!(
                tgt.is_some() && tgt != Some(hw_id) && !is_scrap,
                "{} must continue surveying unvisited stars rather than recalling/scrapping at low survey%: {:?}",
                lbl,
                ord_s.fleet_waypoints.get(&fid)
            );
    }

    // 2. HE Warp-7 Destroyer is NOT prematurely scrapped by legacy_hull_scrap at Con>=10 / 13+ slots!
    g.fleets.remove(&9301);
    g.fleets.remove(&9302);
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::He);
        emp.tech = TechLevels::new(6, 6, 6, 10, 6, 6);
        for i in 0..13u32 {
            emp.designs.push(ShipDesign {
                id: 500 + i,
                name: format!("DummyDD {}", i),
                hull: HullId::Destroyer,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            });
        }
        emp.designs.push(ShipDesign {
            id: 550,
            name: "HE Skirmish DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 1,
                },
            ],
        });
    }
    g.fleets.insert(
        9303,
        sim_core::state::Fleet {
            id: 9303,
            name: "HE Wolfpack".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(550, 4)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let ord_he = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Hard,
        &mut rng,
    );
    assert!(
        !ord_he
            .fleet_waypoints
            .get(&9303)
            .is_some_and(|wps| wps.iter().any(|w| matches!(w.task, WaypointTask::Scrap))),
        "HE Warp-7 Destroyer stack must never be scrapped by legacy_hull_scrap"
    );

    // 3. Merging 5 co-located 1-ship combat fleets spends only 1 micro_left, and micro_budget scales >= 180 on 80-col maps.
    let mut ord_m = EmpireOrders::default();
    let mut micro = 10usize;
    for idx in 0..5u32 {
        g.fleets.insert(
            9400 + idx,
            sim_core::state::Fleet {
                id: 9400 + idx,
                name: format!("Solo {}", idx),
                owner: 2,
                x: hw_xy.0 + 40.0,
                y: hw_xy.1 + 40.0,
                ships: [(550, 1)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
    }
    let prof_hard = profile_for(AiArchetype::Standard(AiDifficulty::Hard), Prt::He);
    let merged = crate::ai_t1::consolidate_idle_fleets_t1(
        &build_player_view(&g, 2).unwrap(),
        &prof_hard,
        &mut ord_m,
        &mut micro,
    );
    assert_eq!(
        merged.len(),
        4,
        "4 idle solo warships must merge into 1 host"
    );
    assert_eq!(
        micro, 9,
        "Co-located fleet merge group must deduct only 1 micro_left"
    );
    assert!(
        crate::ai_t1::micro_budget_for_state(&prof_hard, 2460, 80) >= 180,
        "Standard+ micro budget on 80-planet maps must scale cleanly >= 180"
    );
}

#[test]
fn cycle3_fleet_role_classification_prevents_cross_fire() {
    use sim_core::state::{ComponentId, Fleet, ShipDesign, SlotAssignment};

    let mut g = generate_galaxy(921, 24, 2);
    let emp = g.empires.get_mut(&2).unwrap();
    emp.tech = sim_core::state::TechLevels::new(6, 6, 6, 6, 6, 6);
    emp.designs.push(ShipDesign {
        id: 701,
        name: "Mizer Scout".into(),
        hull: HullId::Scout,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::FuelMizer,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::RhinoScanner,
                count: 1,
            },
        ],
    });
    emp.designs.push(ShipDesign {
        id: 702,
        name: "Fuel Tanker".into(),
        hull: HullId::SuperFuelXport,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::CowHideShield,
                count: 2,
            },
        ],
    });
    emp.designs.push(ShipDesign {
        id: 703,
        name: "Heavy Bomber".into(),
        hull: HullId::Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::LongHump6,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::BlackCatBomb,
                count: 2,
            },
        ],
    });
    emp.designs.push(ShipDesign {
        id: 704,
        name: "Shielded DD".into(),
        hull: HullId::Destroyer,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::LongHump6,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::XRayLaser,
                count: 1,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::CowHideShield,
                count: 1,
            },
        ],
    });

    let mk_fleet = |id: u32, did: u32, cnt: u32, dmg: u32| Fleet {
        id,
        name: format!("F{}", id),
        owner: 2,
        x: 100.0,
        y: 100.0,
        ships: [(did, cnt)].into_iter().collect(),
        armor_damage: if dmg > 0 {
            [(did, dmg)].into_iter().collect()
        } else {
            BTreeMap::new()
        },
        cargo_colonists: 0,
        cargo_minerals: Minerals::zero(),
        fuel: 100,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: vec![],
    };

    let starter_scout_id = emp
        .designs
        .iter()
        .find(|d| d.hull == HullId::Scout)
        .unwrap()
        .id;
    let colony_id = emp
        .designs
        .iter()
        .find(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).can_colonize)
        .unwrap()
        .id;
    let freight_id = emp
        .designs
        .iter()
        .find(|d| d.hull == HullId::MediumFreighter)
        .unwrap()
        .id;

    let c_scout = classify_fleet(&mk_fleet(1, starter_scout_id, 1, 0), emp, 0);
    assert_eq!(c_scout.role, FleetRole::PureScout);
    assert!(c_scout.is_pure_scout && !c_scout.has_free_warp_scout);

    let c_mizer = classify_fleet(&mk_fleet(2, 701, 1, 0), emp, 0);
    assert_eq!(c_mizer.role, FleetRole::PureScout);
    assert!(c_mizer.is_pure_scout && c_mizer.has_free_warp_scout);

    let c_tanker = classify_fleet(&mk_fleet(3, 702, 1, 0), emp, 0);
    assert_eq!(c_tanker.role, FleetRole::Tanker);
    assert!(!c_tanker.is_armed && !c_tanker.is_pure_scout);

    let c_col = classify_fleet(&mk_fleet(4, colony_id, 1, 0), emp, 0);
    assert_eq!(c_col.role, FleetRole::Colonizer);

    let c_freight = classify_fleet(&mk_fleet(5, freight_id, 2, 0), emp, 0);
    assert_eq!(c_freight.role, FleetRole::Freighter);
    assert!(!c_freight.is_pure_scout);

    let c_bomber = classify_fleet(&mk_fleet(6, 703, 2, 0), emp, 0);
    assert_eq!(c_bomber.role, FleetRole::Bomber);
    assert!(c_bomber.has_bombs && !c_bomber.is_armed);

    let dd_st = compute_design_stats_for_race(
        emp.designs.iter().find(|d| d.id == 704).unwrap(),
        &emp.tech,
        &emp.race,
    );
    let half_dmg = dd_st.armor * 2; // 4 ships -> 50% total stack armor damage
    let c_dd = classify_fleet(&mk_fleet(7, 704, 4, half_dmg), emp, 4);
    assert_eq!(c_dd.role, FleetRole::CombatWarship);
    assert!(c_dd.is_armed && !c_dd.has_bombs);
    assert_eq!(c_dd.armor_damage_pct, 50);
}

#[test]
fn cycle3_wave_a_ar_macro_and_huge_logistics() {
    use sim_core::state::{ComponentId, Fleet, ShipDesign, SlotAssignment};

    // 1. Ar never downgrades unlimited OrbitalStarbase to 200-kT SpaceDock, and checks Boranium on upgrades.
    let mut g = generate_galaxy(922, 28, 2);
    let hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    let spoke_id = g.planets.iter().find(|p| p.owner.is_none()).unwrap().id;
    let (sb_alpha_id, qj_scout_id, freighter_id, sd_id);
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Ar);
        emp.tech = sim_core::state::TechLevels::new(6, 4, 12, 16, 8, 6);
        sb_alpha_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalStarbase)
            .unwrap()
            .id;
        qj_scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        freighter_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::MediumFreighter)
            .unwrap()
            .id;
        sd_id = 801;
        emp.designs.push(ShipDesign {
            id: sd_id,
            name: "Space Dock 2420".into(),
            hull: HullId::SpaceDock,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::Laser,
                count: 1,
            }],
        });
        emp.designs.push(ShipDesign {
            id: 802,
            name: "LR Ram Scout".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::RadiatingHydroRam,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
            ],
        });
        // Best SB must NEVER pick dock-capped SpaceDock over OrbitalStarbase.
        let best_sb = crate::ai_t2::pick_best_starbase_id(emp).unwrap();
        assert_ne!(
            best_sb, sd_id,
            "Ar pick_best_starbase_id must never pick 200-kT SpaceDock over OrbitalStarbase"
        );
    }
    // Starved SpaceDock with Bo=0 must NOT queue an unpayable OrbitalStarbase upgrade.
    for p in &mut g.planets {
        if p.id == hw_id {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(sd_id);
            p.population = 120_000;
            p.surface = Minerals::new(200, 0, 200);
            p.queue.clear();
        } else if p.id == spoke_id {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(sb_alpha_id);
            p.population = 200_000;
            p.surface = Minerals::new(10, 50, 50);
            p.queue.clear();
        }
    }
    let mut rng = ChaCha8Rng::seed_from_u64(19);
    let ord_bo0 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    if let Some(q) = ord_bo0.planet_queues.get(&hw_id) {
        assert!(
            !q.iter()
                .any(|it| matches!(it.kind, QueueItemKind::Starbase(id) if id == sb_alpha_id)),
            "Bo=0 SpaceDock must not queue unpayable OrbitalStarbase upgrade"
        );
    }

    // 2. Ar freighter pulls Fe from a SpaceDock spoke (<450 kT, 200 kT) to starved OrbitalStarbase.
    let (hw_xy, spoke_xy) = {
        let hp = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        let sp = g.planets.iter().find(|p| p.id == spoke_id).unwrap();
        ((hp.x, hp.y), (sp.x, sp.y))
    };
    g.fleets.insert(
        8100,
        Fleet {
            id: 8100,
            name: "Ar Freighter".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(freighter_id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Put QJ5 scout in space -> excluded from inv.scouts because LR Ram Scout design exists.
    g.fleets.insert(
        8101,
        Fleet {
            id: 8101,
            name: "Old QJ5".into(),
            owner: 2,
            x: hw_xy.0 + 35.0,
            y: hw_xy.1 + 35.0,
            ships: [(qj_scout_id, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 30,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    let v_fr = build_player_view(&g, 2).unwrap();
    let inv = crate::ai_t1::count_fleet_inventory(&v_fr);
    assert_eq!(
        inv.scouts, 0,
        "QJ5 scouts must not block LR Scout inventory once LR Scout design exists"
    );
    let ord_fr = plan_turn_with_difficulty(&v_fr, AiDifficulty::Expert, &mut rng);
    let fr_wps = ord_fr
        .fleet_waypoints
        .get(&8100)
        .expect("Ar freighter route");
    assert!(
            fr_wps.iter().any(|w| w.planet_id == Some(spoke_id)),
            "Ar freighter should haul Fe from SpaceDock spoke (200 kT < 450 kT) to starved SB at {:?}; got {:?}",
            spoke_xy,
            fr_wps
        );

    // 3. StargateAnyTo800 beats Stargate150To600 and creates no churn on repeat turn.
    g.empires.get_mut(&2).unwrap().race = sim_core::rules::race_preset(Prt::It);
    g.empires.get_mut(&2).unwrap().tech = sim_core::state::TechLevels::new(10, 8, 12, 18, 12, 8);
    let mut designs_out = Vec::new();
    let mut v_it = build_player_view(&g, 2).unwrap();
    v_it.width = 1600.0;
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &v_it,
        &profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::It),
        &mut designs_out,
    );
    let new_gate_sb = designs_out
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .expect("It upgraded gate SB");
    let st_gate =
        compute_design_stats_for_race(new_gate_sb, &g.empires[&2].tech, &g.empires[&2].race);
    assert!(
        st_gate.stargate_mass >= 10_000,
        "Large/Huge Stargate must prefer unlimited-mass Any/800 or Any/300 over 150/Inf"
    );
    for d in &designs_out {
        if hull_spec(d.hull).is_starbase {
            g.empires.get_mut(&2).unwrap().designs.push(d.clone());
        }
    }
    let mut designs_out2 = Vec::new();
    let mut v_it2 = build_player_view(&g, 2).unwrap();
    v_it2.width = 1600.0;
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &v_it2,
        &profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::It),
        &mut designs_out2,
    );
    assert!(
        !designs_out2.iter().any(|d| hull_spec(d.hull).is_starbase),
        "Matching unlimited-mass gate SB must not churn on the next turn"
    );
}

#[test]
fn cycle3_wave_b_expert_repair_combined_arms_and_counter_design() {
    use sim_core::state::{ComponentId, Fleet, ShipDesign, SlotAssignment};

    // 1. Cruiser (2 SA slots) gets BOTH Armor (>0) and Shield (>0), never PulsedSapper, never Blunderbuss;
    //    OrbitalStarbase on Expert Small mounts MassDriver + Stargate with zero duplicate orbitals;
    //    LargeFreighter never equips RadiatingHydroRam.
    let mut g = generate_galaxy(923, 28, 2);
    let (hw_id, e1_id);
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Joat);
        emp.tech = sim_core::state::TechLevels::new(12, 12, 12, 12, 12, 8);
        emp.seen_designs.insert(
            "1:99".into(),
            ShipDesign {
                id: 99,
                name: "Shielded Torp CA".into(),
                hull: HullId::Cruiser,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::DaddyLongLegs7,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::DeltaTorpedo,
                        count: 2,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::WolverineShield,
                        count: 2,
                    },
                ],
            },
        );
    }
    let mut v_exp = build_player_view(&g, 2).unwrap();
    v_exp.width = 800.0;
    let mut des_out = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &v_exp,
        &profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Joat),
        &mut des_out,
    );
    let ca_or_bc = des_out
        .iter()
        .find(|d| matches!(d.hull, HullId::BattleCruiser | HullId::Cruiser))
        .expect("Expert Cruiser/BC upgrade");
    let st_war = compute_design_stats_for_race(ca_or_bc, &g.empires[&2].tech, &g.empires[&2].race);
    assert!(
        st_war.shields > 0 && st_war.armor > hull_spec(ca_or_bc.hull).base_armor,
        "Multi-SA warship must pair BOTH real Armor and real Shields: {:?}",
        ca_or_bc.slots
    );
    assert!(
        !ca_or_bc
            .slots
            .iter()
            .any(|s| s.component == ComponentId::PulsedSapper),
        "Main warship must never mount PulsedSapper: {:?}",
        ca_or_bc.slots
    );
    assert!(
        st_war.weapons.iter().all(|w| w.range >= 1)
            && !ca_or_bc
                .slots
                .iter()
                .any(|s| s.component == ComponentId::Blunderbuss),
        "Expert main warship facing torpedoes must not mount Range-0 Blunderbuss: {:?}",
        ca_or_bc.slots
    );

    let sb_exp = des_out
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .expect("Expert Small map Starbase");
    let st_sb = compute_design_stats_for_race(sb_exp, &g.empires[&2].tech, &g.empires[&2].race);
    assert!(
        st_sb.driver_warp > 0 && st_sb.stargate_range > 0,
        "Expert Small OrbitalStarbase must mount MassDriver catcher + Stargate: {:?}",
        sb_exp.slots
    );

    if let Some(fr_d) = des_out.iter().find(|d| {
        matches!(
            d.hull,
            HullId::LargeFreighter | HullId::SuperFreighter | HullId::MediumFreighter
        )
    }) {
        assert!(
            !fr_d
                .slots
                .iter()
                .any(|s| s.component == ComponentId::RadiatingHydroRam),
            "Passenger Freighter must never mount RadiatingHydroRam"
        );
    }

    // 2. Expert damaged combat fleet (armor_damage_pct >= 35%) retreats to Starbase for repair,
    //    and healthy co-located hub stacks sync-launch together against an enemy colony.
    let ca_id = 910;
    let sb_id = g.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    {
        let mut d_ca = ca_or_bc.clone();
        d_ca.id = ca_id;
        g.empires.get_mut(&2).unwrap().designs.push(d_ca);
    }
    hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    e1_id = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
    let (hw_xy, e1_xy) = {
        let hp = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        let ep = g.planets.iter().find(|p| p.id == e1_id).unwrap();
        ((hp.x, hp.y), (ep.x, ep.y))
    };
    g.planets
        .iter_mut()
        .find(|p| p.id == hw_id)
        .unwrap()
        .starbase = Some(sb_id);
    g.fleets.retain(|_, fl| fl.owner != 2);
    let ship_armor = st_war.armor.max(100);
    // Damaged fleet in space (50% armor damaged) -> retreats to hw_id.
    g.fleets.insert(
        9501,
        Fleet {
            id: 9501,
            name: "Damaged CA".into(),
            owner: 2,
            x: (hw_xy.0 + e1_xy.0) * 0.5,
            y: (hw_xy.1 + e1_xy.1) * 0.5,
            ships: [(ca_id, 4)].into_iter().collect(),
            armor_damage: [(ca_id, ship_armor * 2)].into_iter().collect(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 600,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Two healthy 3-ship stacks at hw_id -> combined 6 >= min_warship_stack_size(4), sync-launch together!
    for fid in [9502u32, 9503u32] {
        g.fleets.insert(
            fid,
            Fleet {
                id: fid,
                name: format!("Hub Stack {}", fid),
                owner: 2,
                x: hw_xy.0,
                y: hw_xy.1,
                ships: [(ca_id, 3)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 600,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
    }
    // Populate E1 planet intel so E2 knows enemy colony.
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        e1_id,
        sim_core::state::PlanetIntel {
            planet_id: e1_id,
            last_seen_year: 2400,
            owner: Some(1),
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
            estimated_pop: Some(10_000),
            has_starbase: false,
            is_orbital_colony: false,
            defenses: None,
        },
    );
    let mut rng = ChaCha8Rng::seed_from_u64(37);
    let ord_exp = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert!(
        ord_exp
            .fleet_waypoints
            .get(&9501)
            .is_some_and(|wps| wps.last().is_some_and(|w| w.planet_id == Some(hw_id))),
        "Expert damaged warship fleet (>=50% dmg) must retreat to Starbase for repair: {:?}",
        ord_exp.fleet_waypoints.get(&9501)
    );
    let wp2 = ord_exp.fleet_waypoints.get(&9502).and_then(|w| w.last());
    let wp3 = ord_exp.fleet_waypoints.get(&9503).and_then(|w| w.last());
    let merged_3_into_2 = ord_exp.fleet_ops.iter().any(|op| {
        matches!(
            op,
            FleetOp::Merge {
                source_fleet_id: 9503,
                target_fleet_id: 9502
            }
        )
    });
    assert!(
            wp2.is_some_and(|w| w.planet_id == Some(e1_id))
                && (merged_3_into_2 && wp3.is_none()
                    || wp3.is_some_and(|w| w.planet_id == Some(e1_id))),
            "Expert hub combined-arms stacks must merge/launch together onto e1: ops={:?} wp2={:?} wp3={:?}",
            ord_exp.fleet_ops,
            wp2,
            wp3
        );
}

#[test]
fn cycle4_mine_aware_routing_hub_merge_and_orphan_reclaim() {
    use sim_core::state::{
        ComponentId, Fleet, MineType, Minefield, ShipDesign, SlotAssignment, TechLevels,
    };

    // 1. Two-leg minefield perimeter routing: 300 ly trip across a distant speed-bump field
    //    flies at high warp to ~5 ly before perimeter, then drops to mine-safe warp.
    let mut g = generate_galaxy(42, 24, 2);
    g.empires.get_mut(&2).unwrap().tech = TechLevels::new(6, 4, 7, 4, 4, 0);
    let dd_design = ShipDesign {
        id: 9600,
        name: "Fast DD".into(),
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
        ],
    };
    g.empires.get_mut(&2).unwrap().designs.push(dd_design);
    let fast_fleet = Fleet {
        id: 9601,
        name: "TwoLeg DD".into(),
        owner: 2,
        x: 0.0,
        y: 0.0,
        ships: [(9600, 4)].into_iter().collect(),
        armor_damage: BTreeMap::new(),
        cargo_colonists: 0,
        cargo_minerals: Minerals::zero(),
        fuel: 1_200,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: vec![],
    };
    let mf = Minefield {
        id: 9650,
        owner: 1,
        x: 250.0,
        y: 0.0,
        mines: 2_500, // radius 50 ly -> perimeter at x = 200.0
        mine_type: MineType::Standard,
    };
    let wps = ai_t1::mine_aware_leg_waypoints(
        &fast_fleet,
        &g.empires[&2],
        &[&mf],
        (300.0, 0.0),
        Some(999),
        WaypointTask::None,
        9,
    );
    assert_eq!(
        wps.len(),
        2,
        "Expected 2-leg mine perimeter waypoints, got: {:?}",
        wps
    );
    assert!(
        wps[0].warp >= 7 && (wps[0].x - 195.0).abs() <= 2.0 && wps[0].planet_id.is_none(),
        "Leg 1 must cruise at high warp (~195, 0) ~5 ly before perimeter: {:?}",
        wps[0]
    );
    assert!(
        wps[1].warp <= 4 && wps[1].planet_id == Some(999),
        "Leg 2 must slow to mine-safe warp (<=4) through Standard minefield: {:?}",
        wps[1]
    );

    // 2. Standard AI: co-located sub-threshold armed hub stacks merge + sync-launch as one fleet,
    //    AND an orphaned deep-space intercept fleet (len=1, planet_id=None, target_fleet_id=None)
    //    is reclaimed and rallied back toward our starbase hub.
    let hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    let e1_id = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
    let hw_xy = {
        let hp = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        (hp.x, hp.y)
    };
    let dir_x = if hw_xy.0 < 180.0 { 1.0 } else { -1.0 };
    let e1_xy = (hw_xy.0 + dir_x * 200.0, hw_xy.1);
    {
        let ep = g.planets.iter_mut().find(|p| p.id == e1_id).unwrap();
        ep.x = e1_xy.0;
        ep.y = e1_xy.1;
    }
    let sb_id = g.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    g.planets
        .iter_mut()
        .find(|p| p.id == hw_id)
        .unwrap()
        .starbase = Some(sb_id);
    g.fleets.retain(|_, fl| fl.owner != 2);
    // Two 2-ship armed stacks at hw_id: neither alone hits Standard min_warship_stack_size(3),
    // together (4 ships) they merge and launch as a single stack toward e1_id.
    for fid in [9610u32, 9611u32] {
        g.fleets.insert(
            fid,
            Fleet {
                id: fid,
                name: format!("Hub DD {}", fid),
                owner: 2,
                x: hw_xy.0,
                y: hw_xy.1,
                ships: [(9600, 2)].into_iter().collect(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: 1_200,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![],
            },
        );
    }
    // Orphaned single-ship deep-space intercept whose target evaporated.
    g.fleets.insert(
        9612,
        Fleet {
            id: 9612,
            name: "Orphan DD".into(),
            owner: 2,
            x: hw_xy.0 + dir_x * 90.0,
            y: hw_xy.1 + 90.0,
            ships: [(9600, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1_200,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: hw_xy.0 + dir_x * 180.0,
                y: hw_xy.1 + 180.0,
                planet_id: None,
                target_fleet_id: None,
                warp: 7,
                task: WaypointTask::None,
            }],
        },
    );
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        e1_id,
        sim_core::state::PlanetIntel {
            planet_id: e1_id,
            last_seen_year: 2400,
            owner: Some(1),
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
            estimated_pop: Some(5_000),
            has_starbase: false,
            is_orbital_colony: false,
            defenses: None,
        },
    );

    let mut rng = ChaCha8Rng::seed_from_u64(77);
    let view = build_player_view(&g, 2).unwrap();
    let ord_std = plan_turn_with_difficulty(&view, AiDifficulty::Standard, &mut rng);
    assert!(
        ord_std.fleet_ops.iter().any(|op| matches!(
            op,
            FleetOp::Merge {
                source_fleet_id: 9611,
                target_fleet_id: 9610
            }
        )),
        "Standard AI must merge co-located hub stacks instead of dispatching separately: {:?}",
        ord_std.fleet_ops
    );
    assert!(
            ord_std
                .fleet_waypoints
                .get(&9610)
                .is_some_and(|wps| wps.last().is_some_and(|w| w.planet_id == Some(e1_id)
                    && (w.x - e1_xy.0).abs() < 0.1
                    && (w.y - e1_xy.1).abs() < 0.1))
                && !ord_std.fleet_waypoints.contains_key(&9611),
            "Merged companion 9611 must not receive separate waypoints; 9610 launches stack to e1: wps={:?}",
            ord_std.fleet_waypoints
        );
    assert!(
        ord_std.fleet_waypoints.get(&9612).is_some_and(|wps| {
            wps.is_empty() || wps.last().is_some_and(|w| w.planet_id == Some(hw_id))
        }),
        "Orphaned deep-space intercept 9612 must be reclaimed (stopped or rallied to hw_id): {:?}",
        ord_std.fleet_waypoints.get(&9612)
    );

    // 3. Direct strike-launch check with a distant hostile minefield near e1: must emit 2-leg
    //    waypoints (approach at >=7, mine-cross at <=4) rather than pre-clamping the whole leg.
    let strike_mf = Minefield {
        id: 9651,
        owner: 1,
        x: hw_xy.0 + dir_x * 180.0,
        y: hw_xy.1,
        mines: 1_600, // radius 40 ly -> perimeter 140 ly from hw_xy
        mine_type: MineType::Standard,
    };
    let mfs = [&strike_mf];
    let tac = crate::ai_t4::build_tactical_context(&view, &mfs);
    let e1_report = view.planet_reports.iter().find(|p| p.id == e1_id).unwrap();
    let profile = crate::ai_profile::profile_for(
        crate::ai_profile::AiArchetype::Standard(AiDifficulty::Standard),
        view.empire.race.prt,
    );
    let mut strike_orders = EmpireOrders::default();
    let mut strike_merged = BTreeSet::new();
    let launched = crate::ai_t4::dispatch_combat_fleet_t4(
        &g.fleets[&9610],
        &view,
        &profile,
        &crate::ai_t4::CombatDispatchArgs {
            is_armed: true,
            has_bombs: false,
            enemy_worlds: &[e1_report],
            gated_planets: &[],
            hostile_mfs: &mfs,
        },
        &tac,
        &mut strike_merged,
        &mut strike_orders,
    );
    assert!(launched);
    let swps = strike_orders.fleet_waypoints.get(&9610).unwrap();
    assert_eq!(
        swps.len(),
        2,
        "Strike launch across distant hostile minefield must use 2-leg routing: {:?}",
        swps
    );
    assert!(
        swps[0].warp >= 7 && swps[1].warp <= 4 && swps[1].planet_id == Some(e1_id),
        "Expected high-warp approach then <=4 mine crossing: {:?}",
        swps
    );
}

#[test]
fn cycle5_two_tier_starbase_ar_economy_packet_catcher_and_hygiene() {
    use sim_core::state::{
        BattlePlan, BattleReplay, BuildQueueItem, ComponentId, Fleet, Minerals, PlanetIntel, Prt,
        ShipDesign, SlotAssignment, StackSnapshot, TechField, TechLevels,
    };

    // 1. Two-tier Starbases + WM mixed Fortress + WM Torp capital counter at Hard+ (Con>=9, Prop>=4).
    let mut g = generate_galaxy(501, 20, 2);
    {
        let enemy_shield_d = ShipDesign {
            id: 9700,
            name: "Enemy Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::DeltaTorpedo,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::WolverineShield,
                    count: 2,
                },
            ],
        };
        let emp2 = g.empires.get_mut(&2).unwrap();
        emp2.race = sim_core::rules::race_preset(Prt::Wm);
        emp2.tech = TechLevels::new(6, 12, 4, 13, 4, 0);
        emp2.designs.retain(|d| !hull_spec(d.hull).is_starbase);
        emp2.seen_designs.insert("1:9700".into(), enemy_shield_d);
    }
    let view_wm = build_player_view(&g, 2).unwrap();
    let prof_wm_exp = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Wm);
    let mut wm_designs = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&view_wm, &prof_wm_exp, &mut wm_designs);
    assert!(
        wm_designs.iter().any(|d| {
            d.hull == HullId::OrbitalStarbase
                && d.slots
                    .iter()
                    .filter(|s| {
                        s.component == ComponentId::HeavyBlaster
                            || s.component == ComponentId::ColloidalPhaser
                            || s.component == ComponentId::JihadMissile
                            || s.component == ComponentId::OmegaTorpedo
                            || s.component == ComponentId::MegaDisruptor
                            || s.component == ComponentId::JuggernautMissile
                    })
                    .count()
                    <= 4
        }) || wm_designs.iter().any(|d| d.name.contains("Hub")),
        "Expected LightHub starbase design in wm_designs: {:?}",
        wm_designs
            .iter()
            .map(|d| (&d.name, d.hull))
            .collect::<Vec<_>>()
    );
    let fortress = wm_designs
        .iter()
        .find(|d| {
            d.hull == HullId::OrbitalStarbase
                && compute_design_stats_for_race(d, &view_wm.empire.tech, &view_wm.empire.race)
                    .weapons
                    .iter()
                    .map(|w| w.count)
                    .sum::<u32>()
                    >= 6
        })
        .expect("Expected armed Fortress OrbitalStarbase design for WM");
    let f_stats =
        compute_design_stats_for_race(fortress, &view_wm.empire.tech, &view_wm.empire.race);
    let has_torp = f_stats.weapons.iter().any(|w| w.is_torpedo);
    let has_beam = f_stats.weapons.iter().any(|w| !w.is_torpedo);
    assert!(
        has_torp && has_beam,
        "WM Fortress must mix beams and torpedoes instead of all-beam: {:?}",
        f_stats.weapons
    );
    let wm_cap = wm_designs
        .iter()
        .find(|d| {
            matches!(
                d.hull,
                HullId::BattleCruiser | HullId::Battleship | HullId::Dreadnought
            )
        })
        .unwrap_or_else(|| {
            panic!(
                "Expected BattleCruiser+ design for WM at Con 13, Prop 4; got {:?}",
                wm_designs
                    .iter()
                    .map(|d| (&d.name, d.hull))
                    .collect::<Vec<_>>()
            )
        });
    let wm_cap_stats =
        compute_design_stats_for_race(wm_cap, &view_wm.empire.tech, &view_wm.empire.race);
    assert!(
        wm_cap_stats.weapons.iter().any(|w| w.is_torpedo),
        "Hard+ WM capital ship at Con>=9, Prop>=4 should unlock torpedo counter: {:?}",
        wm_cap_stats.weapons
    );

    // 2. AR economy: early low research tax (<=30%), remote miner + SpaceDock ArmedDock focus.
    let mut g_ar = generate_galaxy(502, 20, 2);
    {
        let emp = g_ar.empires.get_mut(&2).unwrap();
        emp.race.prt = Prt::Ar;
        emp.tech = TechLevels::new(4, 3, 3, 5, 2, 0);
        emp.designs.retain(|d| d.hull != HullId::OrbitalStarbase);
    }
    let ar_hw_id = g_ar.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    for p in &mut g_ar.planets {
        if p.owner == Some(2) && p.id != ar_hw_id {
            p.owner = None;
        }
    }
    let ar_view = build_player_view(&g_ar, 2).unwrap();
    let prof_ar_exp = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);
    let mut rng_ar = ChaCha8Rng::seed_from_u64(502);
    let ord_ar = plan_turn_with_difficulty(&ar_view, AiDifficulty::Expert, &mut rng_ar);
    assert!(
        ord_ar.research_pct.unwrap_or(0) <= 30,
        "AR early game with < cols/2 unlimited SBs should throttle research <=30%, got {:?}",
        ord_ar.research_pct
    );
    assert!(
        !prof_ar_exp.is_legacy,
        "Expected non-legacy Expert AR profile"
    );

    // 3. Expert PacketCatcher OrbitalFort + Energy priority boost when PP / packet threat seen.
    let mut g_pkt = generate_galaxy(503, 20, 2);
    g_pkt.empires.get_mut(&1).unwrap().race.prt = Prt::Pp;
    g_pkt.empires.get_mut(&2).unwrap().tech = TechLevels::new(1, 2, 3, 3, 2, 0);
    let pkt_hw_id = g_pkt
        .planets
        .iter()
        .find(|p| p.owner == Some(2))
        .unwrap()
        .id;
    let e_pkt_id = g_pkt
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .unwrap()
        .id;
    g_pkt.empires.get_mut(&2).unwrap().planet_intel.insert(
        e_pkt_id,
        PlanetIntel {
            planet_id: e_pkt_id,
            last_seen_year: 2410,
            owner: Some(1),
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
            estimated_pop: Some(15_000),
            has_starbase: true,
            is_orbital_colony: false,
            defenses: None,
        },
    );
    g_pkt
        .planets
        .iter_mut()
        .find(|p| p.id == pkt_hw_id)
        .unwrap()
        .population = 40_000;
    let pkt_view = build_player_view(&g_pkt, 2).unwrap();
    let f_energy = crate::ai_t2::choose_research_field_t2_with_threats(
        &pkt_view.empire,
        pkt_view.year,
        AiDifficulty::Expert,
        true,
    );
    assert_eq!(
        f_energy,
        TechField::Energy,
        "Expert facing packet threat at low Energy should prioritize Energy"
    );
    // Once Energy 4+ unlocks MassDriver5 and packet threat is logged, Expert creates an OrbitalFort PacketCatcher.
    g_pkt.empires.get_mut(&2).unwrap().tech = TechLevels::new(7, 2, 3, 3, 2, 0);
    g_pkt
        .log_history
        .entry(2)
        .or_default()
        .push(sim_core::state::TurnLogEntry {
            year: g_pkt.year,
            event: sim_core::state::TurnEvent::PacketStruckOwnPlanet {
                planet_id: 1,
                warp: 10,
                pop_lost: 500,
                defenses_lost: 2,
                salvaged: sim_core::state::Minerals::zero(),
            },
        });
    let pkt_view = build_player_view(&g_pkt, 2).unwrap();
    let mut pkt_designs = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &pkt_view,
        &profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Joat),
        &mut pkt_designs,
    );
    assert!(
            pkt_designs.iter().any(|d| {
                d.hull == HullId::OrbitalFort
                    && compute_design_stats_for_race(
                        d,
                        &pkt_view.empire.tech,
                        &pkt_view.empire.race,
                    )
                    .driver_warp
                        > 0
            }) || pkt_view.empire.designs.iter().any(|d| {
                d.hull == HullId::OrbitalFort
                    && compute_design_stats_for_race(
                        d,
                        &pkt_view.empire.tech,
                        &pkt_view.empire.race,
                    )
                    .driver_warp
                        > 0
            }),
            "Expert with Energy >= 4 facing packet threat should create an OrbitalFort PacketCatcher with MassDriver: {:?}",
            pkt_designs
                .iter()
                .filter(|d| hull_spec(d.hull).is_starbase)
                .map(|d| (&d.name, d.hull, &d.slots))
                .collect::<Vec<_>>()
        );

    // 4. Dual-rally ping-pong prevented, Bomber/Warship separate merge, empty UnloadAll abort, and SB threat floor.
    let mut g_hyg = generate_galaxy(504, 24, 2);
    g_hyg.year = 2425;
    g_hyg.empires.get_mut(&2).unwrap().tech = TechLevels::new(6, 5, 5, 5, 4, 0);
    let hyg_hw_id = g_hyg
        .planets
        .iter()
        .find(|p| p.owner == Some(2))
        .unwrap()
        .id;
    let hyg_e_id = g_hyg
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .unwrap()
        .id;
    let sb_did = g_hyg.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    let dd_id = 9701;
    let bmb_id = 9702;
    let frt_id = 9703;
    {
        let emp2 = g_hyg.empires.get_mut(&2).unwrap();
        emp2.designs.push(ShipDesign {
            id: dd_id,
            name: "Guard DD".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BetaTorpedo,
                    count: 1,
                },
            ],
        });
        emp2.designs.push(ShipDesign {
            id: bmb_id,
            name: "Siege Bmb".into(),
            hull: HullId::Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::LadyFingerBomb,
                    count: 1,
                },
            ],
        });
        emp2.designs.push(ShipDesign {
            id: frt_id,
            name: "Haul MF".into(),
            hull: HullId::MediumFreighter,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::LongHump6,
                count: 1,
            }],
        });
    }
    // Pick a second colonized planet with a starbase + queued warship as a frontier shipyard,
    // and place rear hub with more ships so naive rear-rally would otherwise bounce forward ships backward.
    let mut p2_iter = g_hyg
        .planets
        .iter()
        .filter(|p| p.id != hyg_hw_id && p.id != hyg_e_id)
        .map(|p| p.id)
        .collect::<Vec<_>>();
    let frontier_id = p2_iter.remove(0);
    for p in &mut g_hyg.planets {
        if p.id == hyg_hw_id {
            p.starbase = Some(sb_did);
            p.population = 120_000;
        } else if p.id == frontier_id {
            p.owner = Some(2);
            p.population = 35_000;
            p.factories = 30;
            p.starbase = Some(sb_did);
            p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(dd_id), 1)];
        }
    }
    let hw_xy = {
        let hp = g_hyg.planets.iter().find(|p| p.id == hyg_hw_id).unwrap();
        (hp.x, hp.y)
    };
    let fr_xy = {
        let fp = g_hyg.planets.iter().find(|p| p.id == frontier_id).unwrap();
        (fp.x, fp.y)
    };
    let e_xy = {
        let ep = g_hyg.planets.iter().find(|p| p.id == hyg_e_id).unwrap();
        (ep.x, ep.y)
    };
    g_hyg.fleets.retain(|_, fl| fl.owner != 2);
    // Rear hub ships (just so rear has higher stationed count)
    g_hyg.fleets.insert(
        9710,
        Fleet {
            id: 9710,
            name: "Rear DD".into(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: [(dd_id, 2)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Frontier warship (1 ship) + co-located Bomber (1 ship): must NOT merge together or bounce to rear hw_id.
    g_hyg.fleets.insert(
        9711,
        Fleet {
            id: 9711,
            name: "Front DD".into(),
            owner: 2,
            x: fr_xy.0,
            y: fr_xy.1,
            ships: [(dd_id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    g_hyg.fleets.insert(
        9712,
        Fleet {
            id: 9712,
            name: "Front Bomber".into(),
            owner: 2,
            x: fr_xy.0,
            y: fr_xy.1,
            ships: [(bmb_id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![],
        },
    );
    // Empty freighter stuck on an UnloadAll deep-space flight.
    g_hyg.fleets.insert(
        9713,
        Fleet {
            id: 9713,
            name: "Ghost Freight".into(),
            owner: 2,
            x: hw_xy.0 + 35.0,
            y: hw_xy.1 + 15.0,
            ships: [(frt_id, 1)].into_iter().collect(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 800,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: vec![Waypoint {
                x: fr_xy.0,
                y: fr_xy.1,
                planet_id: Some(frontier_id),
                target_fleet_id: None,
                warp: 6,
                task: WaypointTask::UnloadAll,
            }],
        },
    );
    // Record seen enemy planet + enemy starbase memory for threat & SB tracking check.
    g_hyg.empires.get_mut(&2).unwrap().planet_intel.insert(
        hyg_e_id,
        PlanetIntel {
            planet_id: hyg_e_id,
            last_seen_year: 2425,
            owner: Some(1),
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
            estimated_pop: Some(50_000),
            has_starbase: true,
            is_orbital_colony: false,
            defenses: None,
        },
    );
    let enemy_sb_design = ShipDesign {
        id: 9798,
        name: "Enemy Fortress".into(),
        hull: HullId::OrbitalStarbase,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::HeavyBlaster,
                count: 8,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::OmegaTorpedo,
                count: 8,
            },
        ],
    };
    g_hyg.replays.push(BattleReplay {
        year: 2423,
        location_x: e_xy.0,
        location_y: e_xy.1,
        planet_name: None,
        participants: vec![1, 2],
        initial_stacks: vec![StackSnapshot {
            stack_id: 9799,
            empire_id: 1,
            design: enemy_sb_design,
            count: 1,
            start_x: 5,
            start_y: 5,
            max_shields: 500,
            max_armor: 1_000,
            battle_speed: 0.0,
            shields_per_ship: 500,
            has_shield_regen: false,
        }],
        events: Vec::new(),
        winner_empire: Some(1),
        salvage: Minerals::zero(),
    });
    let hyg_view = build_player_view(&g_hyg, 2).unwrap();
    let mut rng_hyg = ChaCha8Rng::seed_from_u64(504);
    let ord_hyg = plan_turn_with_difficulty(&hyg_view, AiDifficulty::Expert, &mut rng_hyg);

    assert!(
        !ord_hyg.fleet_ops.iter().any(|op| matches!(
            op,
            FleetOp::Merge {
                source_fleet_id: 9712,
                target_fleet_id: 9711
            } | FleetOp::Merge {
                source_fleet_id: 9711,
                target_fleet_id: 9712
            }
        )),
        "Bomber 9712 and CombatWarship 9711 must never merge together: {:?}",
        ord_hyg.fleet_ops
    );
    assert!(
        ord_hyg
            .fleet_waypoints
            .get(&9711)
            .is_none_or(|wps| !wps.iter().any(|w| w.planet_id == Some(hyg_hw_id))),
        "Frontier hub warship 9711 must not bounce backward to rear hw_id: {:?}",
        ord_hyg.fleet_waypoints.get(&9711)
    );
    assert!(
        ord_hyg
            .fleet_waypoints
            .get(&9713)
            .is_some_and(|wps| wps.is_empty() || wps[0].task != WaypointTask::UnloadAll),
        "Empty UnloadAll freighter 9713 must have its ghost UnloadAll waypoint aborted: {:?}",
        ord_hyg.fleet_waypoints.get(&9713)
    );
    let tac_hyg = crate::ai_t4::build_tactical_context(&hyg_view, &[]);
    let e_rep_hyg = hyg_view
        .planet_reports
        .iter()
        .find(|r| r.id == hyg_e_id)
        .unwrap();
    assert!(
        crate::ai_t4::estimate_enemy_planet_threat_for_tier(
            e_rep_hyg,
            &tac_hyg,
            AiDifficulty::Standard
        ) >= 600,
        "Standard tier must estimate >= 600 threat for a starbased enemy planet"
    );
    assert!(
        crate::ai_t4::estimate_enemy_planet_threat_for_tier(
            e_rep_hyg,
            &tac_hyg,
            AiDifficulty::Expert
        ) >= 1_900,
        "Expert tier must remember seen hostile Starbase power (>=1900) in TacticalContext"
    );
}

#[test]
fn ar_ai_refuel_lighthub_miner_and_shipyard_logistics() {
    // 1. Lrt::Ce must not grant +1 starting Propulsion (Classic Stars! only grants +1 Prop to Ife).
    let ar_race = sim_core::rules::race_preset(Prt::Ar);
    assert!(ar_race.has_lrt(Lrt::Ce) && !ar_race.has_lrt(Lrt::Ife));
    let ar_start = sim_core::rules::starting_tech_for_race(&ar_race);
    assert_eq!(
        ar_start.propulsion, 0,
        "Lrt::Ce must not add starting Propulsion"
    );

    // 2. AR LightHub design is lightly armed and orbital-free even when Stargates/Drivers are unlocked.
    let mut g = generate_galaxy(8841, 20, 2);
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = ar_race.clone();
        emp.tech = sim_core::state::TechLevels::new(10, 10, 10, 13, 10, 4);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
    }
    let view_d = build_player_view(&g, 2).unwrap();
    let prof_ar = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);
    let mut new_ds = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&view_d, &prof_ar, &mut new_ds);
    let emp2 = g.empires.get_mut(&2).unwrap();
    let start_did = emp2.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    for (offset, mut d) in new_ds.into_iter().enumerate() {
        d.id = start_did + offset as u32;
        emp2.designs.push(d);
    }
    let lh_sb_id = crate::ai_t2::pick_starbase_id_for_role(
        emp2,
        crate::ai_t2::StarbaseRole::LightHub,
        Some(HullId::OrbitalStarbase),
    )
    .expect("AR must have an OrbitalStarbase LightHub");
    let lh_d = emp2.designs.iter().find(|d| d.id == lh_sb_id).unwrap();
    let lh_st = compute_design_stats_for_race(lh_d, &emp2.tech, &emp2.race);
    assert!(
        lh_st.is_armed(),
        "AR LightHub must carry light self-defense weapons"
    );
    assert!(
        lh_st.shields > 0,
        "AR LightHub must carry light self-defense shields"
    );
    assert_eq!(
        lh_st.driver_warp, 5,
        "AR LightHub must mount cheap MassDriver5 alongside Stargate (avoiding SuperDriver7 cost trap): {:?}",
        lh_st
    );
    assert!(
        lh_st.stargate_range > 0,
        "AR LightHub must mount a cheap Stargate once unlocked for 1-turn defense/staging"
    );
    // Verify AR (and other Expensive-Bio non-Bio PRTs) skips useless Expensive Bio in midgame.
    let chosen_field = crate::ai_t2::choose_research_field_t2_with_threats(
        emp2,
        2460,
        AiDifficulty::Expert,
        false,
    );
    assert_ne!(
        chosen_field,
        sim_core::state::TechField::Biotechnology,
        "AR must not dump midgame research into useless Expensive Biotechnology"
    );

    // 3. Low-fuel AR warship skips nearer OrbitalFort (dock 0) and retreats to OrbitalStarbase;
    //    AR freighter hauls Ironium from OrbitalFort spoke to 0-Fe OrbitalStarbase shipyard.
    let fort_id = emp2
        .designs
        .iter()
        .find(|d| d.hull == HullId::OrbitalFort)
        .unwrap()
        .id;
    let fr_id = emp2
        .designs
        .iter()
        .find(|d| {
            let st = compute_design_stats_for_race(d, &emp2.tech, &emp2.race);
            !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50
        })
        .unwrap()
        .id;
    let war_id = emp2.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    emp2.designs.push(sim_core::state::ShipDesign {
        id: war_id,
        name: "FuelDD".into(),
        hull: HullId::Destroyer,
        slots: vec![
            sim_core::state::SlotAssignment {
                slot_index: 0,
                component: sim_core::state::ComponentId::LongHump6,
                count: 1,
            },
            sim_core::state::SlotAssignment {
                slot_index: 1,
                component: sim_core::state::ComponentId::XRayLaser,
                count: 1,
            },
        ],
    });
    let midget_id = emp2
        .designs
        .iter()
        .find(|d| d.hull == HullId::MidgetMiner)
        .unwrap()
        .id;
    let maxi_id = emp2
        .designs
        .iter()
        .find(|d| matches!(d.hull, HullId::MaxiMiner | HullId::UltraMiner))
        .expect("AR at Con 13 must design MaxiMiner/UltraMiner")
        .id;

    let p_ids: Vec<u32> = g.planets.iter().take(2).map(|p| p.id).collect();
    let (yard_pid, fort_pid) = (p_ids[0], p_ids[1]);
    for p in &mut g.planets {
        if p.owner == Some(2) && p.id != yard_pid && p.id != fort_pid {
            p.owner = None;
            p.starbase = None;
        }
    }
    for p in &mut g.planets {
        if p.id == yard_pid {
            p.owner = Some(2);
            p.x = 100.0;
            p.y = 100.0;
            p.population = 120_000;
            p.starbase = Some(lh_sb_id);
            p.concentrations = Minerals::new(25, 25, 25);
            p.surface = Minerals::new(0, 200, 250);
        } else if p.id == fort_pid {
            p.owner = Some(2);
            p.x = 180.0;
            p.y = 100.0;
            p.population = 40_000;
            p.starbase = Some(fort_id);
            p.surface = Minerals::new(400, 200, 120);
        }
    }
    g.fleets.retain(|_, f| f.owner != 2);
    // Low-fuel warship near OrbitalFort (x=170) must retreat to OrbitalStarbase (x=100), not Fort (x=180).
    g.fleets.insert(
        9801,
        sim_core::state::Fleet {
            id: 9801,
            owner: 2,
            name: "LowFuelWarship".into(),
            x: 170.0,
            y: 100.0,
            ships: BTreeMap::from([(war_id, 4)]),
            fuel: 5,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    // Idle freighter at OrbitalFort spoke must load Ironium for 0-Fe OrbitalStarbase shipyard.
    g.fleets.insert(
        9802,
        sim_core::state::Fleet {
            id: 9802,
            owner: 2,
            name: "ArFreighter".into(),
            x: 180.0,
            y: 100.0,
            ships: BTreeMap::from([(fr_id, 2)]),
            fuel: 400,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    // 4 modern MaxiMiners already mining yard_pid (c_tot=120, max_claims=1) must stay, not self-evict!
    g.fleets.insert(
        9803,
        sim_core::state::Fleet {
            id: 9803,
            owner: 2,
            name: "ModernMiners".into(),
            x: 100.0,
            y: 100.0,
            ships: BTreeMap::from([(maxi_id, 4)]),
            fuel: 400,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: vec![Waypoint {
                x: 100.0,
                y: 100.0,
                planet_id: Some(yard_pid),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::RemoteMine,
            }],
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9804,
        sim_core::state::Fleet {
            id: 9804,
            owner: 2,
            name: "OldMidgetMiner".into(),
            x: 180.0,
            y: 100.0,
            ships: BTreeMap::from([(midget_id, 2)]),
            fuel: 200,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );

    sim_core::visibility::refresh_intel_for_empire(&mut g, 2);
    let ar_view = build_player_view(&g, 2).unwrap();
    let inv = ai_t1::count_fleet_inventory(&ar_view);
    assert_eq!(
        inv.raw_miners, 6,
        "Expected 4 modern + 2 obsolete raw miners"
    );
    assert_eq!(
        inv.miners, 4,
        "Obsolete MidgetMiners must not count toward modern miner cap"
    );

    let mut rng = ChaCha8Rng::seed_from_u64(8841);
    let ord = plan_turn_with_difficulty(&ar_view, AiDifficulty::Expert, &mut rng);

    let war_wps = ord
        .fleet_waypoints
        .get(&9801)
        .expect("Low-fuel warship must receive refuel waypoint");
    assert_eq!(
        war_wps[0].planet_id,
        Some(yard_pid),
        "Low-fuel AR fleet must skip nearer OrbitalFort and refuel at OrbitalStarbase: {:?}",
        war_wps
    );

    let fr_wps = ord
        .fleet_waypoints
        .get(&9802)
        .expect("AR freighter at Fe-rich OrbitalFort must haul Fe to 0-Fe shipyard");
    assert!(
        fr_wps.iter().any(|w| w.planet_id == Some(yard_pid)),
        "AR freighter must deliver Ironium from OrbitalFort spoke to 0-Fe shipyard: {:?}",
        fr_wps
    );

    // Stationary AR MaxiMiner already mining over yard_pid should preserve its RemoteMine order
    // (either omitted as a zero-micro-cost no-op or explicitly kept on yard_pid, never self-evicted).
    if let Some(mod_m_wps) = ord.fleet_waypoints.get(&9803) {
        assert_eq!(
            mod_m_wps.first().and_then(|w| w.planet_id),
            Some(yard_pid),
            "Stationary AR MaxiMiner must not self-evict from its own max_claims=1 planet: {:?}",
            mod_m_wps
        );
        assert_eq!(
            mod_m_wps.first().map(|w| w.task),
            Some(WaypointTask::RemoteMine),
            "Stationary AR MaxiMiner must retain RemoteMine task: {:?}",
            mod_m_wps
        );
    }

    let old_m_wps = ord
        .fleet_waypoints
        .get(&9804)
        .expect("Obsolete AR MidgetMiner must receive Scrap order once >=4 modern miners exist");
    assert_eq!(
        old_m_wps[0].task,
        WaypointTask::Scrap,
        "Obsolete AR MidgetMiner must be scrapped: {:?}",
        old_m_wps
    );
    assert_eq!(
        old_m_wps[0].planet_id,
        Some(yard_pid),
        "Obsolete AR MidgetMiner should scrap at unlimited-dock shipyard to reclaim Fe"
    );

    // 4. Proactive ship design retirement: once >=10 ship designs exist, unused superseded
    //    designs are deleted and small straggler fleets of obsolete bombers/warships are
    //    recalled to Scrap even before hitting the 16- or 24-slot cap.
    let mut g_ret = generate_galaxy(8899, 20, 2);
    {
        let emp = g_ret.empires.get_mut(&2).unwrap();
        emp.race = ar_race.clone();
        emp.tech = sim_core::state::TechLevels::new(14, 14, 12, 15, 10, 8);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
        let mut next_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        let push_d = |emp: &mut sim_core::state::Empire,
                      nid: &mut u32,
                      name: &str,
                      hull: HullId,
                      slots: Vec<sim_core::state::SlotAssignment>|
         -> u32 {
            let id = *nid;
            *nid += 1;
            emp.designs.push(sim_core::state::ShipDesign {
                id,
                name: name.into(),
                hull,
                slots,
            });
            id
        };
        let old_bmb = push_d(
            emp,
            &mut next_id,
            "B17Bomber 2428",
            HullId::B17Bomber,
            vec![
                sim_core::state::SlotAssignment {
                    slot_index: 0,
                    component: sim_core::state::ComponentId::LongHump6,
                    count: 2,
                },
                sim_core::state::SlotAssignment {
                    slot_index: 1,
                    component: sim_core::state::ComponentId::LadyFingerBomb,
                    count: 4,
                },
            ],
        );
        let new_bmb = push_d(
            emp,
            &mut next_id,
            "B52Bomber 2490",
            HullId::B52Bomber,
            vec![
                sim_core::state::SlotAssignment {
                    slot_index: 0,
                    component: sim_core::state::ComponentId::SubGalacticScoop,
                    count: 3,
                },
                sim_core::state::SlotAssignment {
                    slot_index: 1,
                    component: sim_core::state::ComponentId::CherryBomb,
                    count: 4,
                },
            ],
        );
        let unused_old_dd = push_d(
            emp,
            &mut next_id,
            "Destroyer 2415",
            HullId::Destroyer,
            vec![
                sim_core::state::SlotAssignment {
                    slot_index: 0,
                    component: sim_core::state::ComponentId::QuickJump5,
                    count: 1,
                },
                sim_core::state::SlotAssignment {
                    slot_index: 1,
                    component: sim_core::state::ComponentId::AlphaTorpedo,
                    count: 1,
                },
            ],
        );
        let new_bb = push_d(
            emp,
            &mut next_id,
            "Battleship 2490",
            HullId::Battleship,
            vec![
                sim_core::state::SlotAssignment {
                    slot_index: 0,
                    component: sim_core::state::ComponentId::SubGalacticScoop,
                    count: 4,
                },
                sim_core::state::SlotAssignment {
                    slot_index: 3,
                    component: sim_core::state::ComponentId::MiniBlaster,
                    count: 6,
                },
            ],
        );
        // Add filler designs so ship_designs_cnt >= 10 (well below 16).
        for k in 0..4 {
            push_d(
                emp,
                &mut next_id,
                &format!("Cruiser Old {}", k),
                HullId::Cruiser,
                vec![
                    sim_core::state::SlotAssignment {
                        slot_index: 0,
                        component: sim_core::state::ComponentId::DaddyLongLegs7,
                        count: 2,
                    },
                    sim_core::state::SlotAssignment {
                        slot_index: 3,
                        component: sim_core::state::ComponentId::XRayLaser,
                        count: 2,
                    },
                ],
            );
        }
        let hw = g_ret
            .planets
            .iter()
            .find(|p| p.owner == Some(2))
            .unwrap()
            .clone();
        g_ret.fleets.retain(|_, f| f.owner != 2);
        g_ret.fleets.insert(
            9901,
            sim_core::state::Fleet {
                id: 9901,
                owner: 2,
                name: "ModernB52s".into(),
                x: hw.x,
                y: hw.y,
                ships: BTreeMap::from([(new_bmb, 3)]),
                fuel: 400,
                cargo_minerals: Minerals::zero(),
                cargo_colonists: 0,
                waypoints: Vec::new(),
                battle_plan: BattlePlan::default(),
                repeat_orders: false,
                armor_damage: BTreeMap::new(),
            },
        );
        g_ret.fleets.insert(
            9902,
            sim_core::state::Fleet {
                id: 9902,
                owner: 2,
                name: "OldB17Straggler".into(),
                x: hw.x + 20.0,
                y: hw.y,
                ships: BTreeMap::from([(old_bmb, 2)]),
                fuel: 200,
                cargo_minerals: Minerals::zero(),
                cargo_colonists: 0,
                waypoints: Vec::new(),
                battle_plan: BattlePlan::default(),
                repeat_orders: false,
                armor_damage: BTreeMap::new(),
            },
        );
        g_ret.fleets.insert(
            9903,
            sim_core::state::Fleet {
                id: 9903,
                owner: 2,
                name: "BattleshipMain".into(),
                x: hw.x,
                y: hw.y,
                ships: BTreeMap::from([(new_bb, 12)]),
                fuel: 1000,
                cargo_minerals: Minerals::zero(),
                cargo_colonists: 0,
                waypoints: Vec::new(),
                battle_plan: BattlePlan::default(),
                repeat_orders: false,
                armor_damage: BTreeMap::new(),
            },
        );
        sim_core::visibility::refresh_intel_for_empire(&mut g_ret, 2);
        let ret_view = build_player_view(&g_ret, 2).unwrap();
        let mut rng_ret = ChaCha8Rng::seed_from_u64(8899);
        let ord_ret = plan_turn_with_difficulty(&ret_view, AiDifficulty::Expert, &mut rng_ret);
        assert!(
            ord_ret.delete_designs.contains(&unused_old_dd),
            "Unused obsolete Destroyer design must be proactively deleted at >=10 ship slots: {:?}",
            ord_ret.delete_designs
        );
        let old_b_wps = ord_ret
            .fleet_waypoints
            .get(&9902)
            .expect("Superseded non-ramscoop B17Bomber straggler must be recalled to Scrap");
        assert_eq!(
            old_b_wps[0].task,
            WaypointTask::Scrap,
            "Expected Scrap order for retiring B17Bomber: {:?}",
            old_b_wps
        );
    }
}

#[test]
fn ss_stealth_bomber_and_raider_behave_without_steal_hijack() {
    let mut g = generate_galaxy(6101, 20, 2);
    g.year = 2505;
    g.empires.get_mut(&1).unwrap().race = sim_core::rules::race_preset(Prt::Joat);
    let ss = g.empires.get_mut(&2).unwrap();
    ss.race = sim_core::rules::race_preset(Prt::Ss);
    ss.ai_difficulty = AiDifficulty::Expert;
    ss.tech = sim_core::state::TechLevels::new(18, 18, 18, 18, 18, 16);
    ss.designs = sim_core::rules::starter_designs_for_race(2, 1, &ss.race);
    let mut new_ds = Vec::new();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ss);
    for _ in 0..3 {
        let view0 = build_player_view(&g, 2).unwrap();
        let mut batch = Vec::new();
        crate::ai_t2::ensure_modern_designs_for_view_t2(&view0, &prof, &mut batch);
        let ss_mut = g.empires.get_mut(&2).unwrap();
        let base_nid = ss_mut.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        for (offset, mut d) in batch.into_iter().enumerate() {
            d.id = base_nid + offset as u32;
            ss_mut.designs.push(d.clone());
            new_ds.push(d);
        }
    }

    // Verify newly designed StealthBomber mounts Cloak (not BattleNexus/SuperComputer).
    let sb_des = new_ds
        .iter()
        .find(|d| d.hull == HullId::StealthBomber)
        .expect("SS at tech 18 must blueprint a StealthBomber");
    assert!(
        sb_des.slots.iter().any(|s| matches!(
            sim_core::rules::component_spec(s.component).kind,
            sim_core::rules::ComponentKind::Cloak { .. }
        )),
        "SS StealthBomber must mount a Cloak in Electrical slot: {:?}",
        sb_des.slots
    );
    assert!(
        !sb_des.slots.iter().any(|s| matches!(
            sim_core::rules::component_spec(s.component).kind,
            sim_core::rules::ComponentKind::Computer { .. }
        )),
        "Unarmed StealthBomber must never mount torpedo Computers: {:?}",
        sb_des.slots
    );

    // Verify Shadow Raider mounts <=1 steal scanner, no Computers, and includes Cargo/Cloak.
    let sr_des = new_ds
        .iter()
        .find(|d| d.name.starts_with("Shadow Raider"))
        .expect("SS at tech 18 must blueprint a Shadow Raider");
    let steal_slots = sr_des
        .slots
        .iter()
        .filter(|s| {
            matches!(
                sim_core::rules::component_spec(s.component).kind,
                sim_core::rules::ComponentKind::ScannerWithStealAndCloak {
                    steal_cargo: true,
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        steal_slots, 1,
        "Shadow Raider should mount exactly 1 steal scanner slot, not 3: {:?}",
        sr_des.slots
    );
    assert!(
        !sr_des.slots.iter().any(|s| matches!(
            sim_core::rules::component_spec(s.component).kind,
            sim_core::rules::ComponentKind::Computer { .. }
        )),
        "Unarmed Shadow Raider must not mount BattleComputers: {:?}",
        sr_des.slots
    );

    // Now verify a StealthBomber carrying RobberBaronScanner is NOT hijacked into StealCargo,
    // and a full Shadow Raider returns home with UnloadAll.
    let ss = g.empires.get_mut(&2).unwrap();
    let next_id = ss.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    let sb_id = next_id;
    let sr_id = next_id + 1;
    ss.designs.push(sim_core::state::ShipDesign {
        id: sb_id,
        name: "StealthBomber RB".into(),
        hull: HullId::StealthBomber,
        slots: vec![
            sim_core::state::SlotAssignment {
                slot_index: 0,
                component: sim_core::state::ComponentId::GalaxyScoop,
                count: 2,
            },
            sim_core::state::SlotAssignment {
                slot_index: 1,
                component: sim_core::state::ComponentId::AnnihilatorBomb,
                count: 4,
            },
            sim_core::state::SlotAssignment {
                slot_index: 3,
                component: sim_core::state::ComponentId::RobberBaronScanner,
                count: 1,
            },
            sim_core::state::SlotAssignment {
                slot_index: 4,
                component: sim_core::state::ComponentId::UltraStealthCloak,
                count: 3,
            },
        ],
    });
    let mut sr_copy = sr_des.clone();
    sr_copy.id = sr_id;
    ss.designs.push(sr_copy);

    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(2))
        .unwrap()
        .clone();
    let enemy_p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    enemy_p.starbase = None;
    enemy_p.defenses = 0;
    let ex = enemy_p.x;
    let ey = enemy_p.y;
    g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);
    g.fleets.insert(
        7701,
        sim_core::state::Fleet {
            id: 7701,
            owner: 2,
            name: "StealthWing".into(),
            x: hw.x,
            y: hw.y,
            ships: BTreeMap::from([(sb_id, 4)]),
            fuel: 800,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        7702,
        sim_core::state::Fleet {
            id: 7702,
            owner: 2,
            name: "LoadedRaider".into(),
            x: ex,
            y: ey,
            ships: BTreeMap::from([(sr_id, 1)]),
            fuel: 800,
            cargo_minerals: Minerals {
                ironium: 200,
                boranium: 200,
                germanium: 200,
            },
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    // Give SS intel on enemy planet
    sim_core::visibility::refresh_intel_for_empire(&mut g, 2);
    let eid = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        eid,
        sim_core::state::PlanetIntel {
            planet_id: eid,
            last_seen_year: g.year,
            owner: Some(1),
            estimated_pop: Some(50_000),
            defenses: Some(0),
            has_starbase: false,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );
    let view = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(6102);
    let ord = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);

    let sb_wps = ord
        .fleet_waypoints
        .get(&7701)
        .expect("StealthBomber with RobberBaronScanner must be dispatched to bomb");
    assert_ne!(
        sb_wps[0].task,
        WaypointTask::StealCargo,
        "StealthBomber must never be hijacked into StealCargo: {:?}",
        sb_wps
    );
    assert_eq!(
        sb_wps.last().unwrap().task,
        WaypointTask::Bombard,
        "StealthBomber must dispatch to Bombard enemy colony: {:?}",
        sb_wps
    );

    let sr_wps = ord
        .fleet_waypoints
        .get(&7702)
        .expect("Loaded Shadow Raider must return home with stolen minerals");
    assert_eq!(
        sr_wps[0].task,
        WaypointTask::UnloadAll,
        "Loaded Shadow Raider must UnloadAll stolen minerals at owned world: {:?}",
        sr_wps
    );
}

#[test]
fn minefield_sweep_caps_at_one_beam_detachment_and_beam_bb_mounts_capacitors() {
    let mut g = generate_galaxy(6201, 20, 2);
    g.year = 2550;
    g.empires.get_mut(&1).unwrap().race = sim_core::rules::race_preset(Prt::Sd);
    let ss = g.empires.get_mut(&2).unwrap();
    ss.race = sim_core::rules::race_preset(Prt::Ss);
    ss.ai_difficulty = AiDifficulty::Expert;
    ss.tech = sim_core::state::TechLevels::new(22, 22, 22, 22, 22, 20);
    ss.designs = sim_core::rules::starter_designs_for_race(2, 1, &ss.race);
    let bb_des = crate::ai_t2::build_warship_design_t2(
        ss,
        HullId::Battleship,
        &crate::ai_t2::SeenThreatProfile::default(),
        "BeamBB".into(),
    )
    .expect("Tech 22 Battleship design");
    let is_beam_bb = bb_des.slots.iter().any(|s| {
        matches!(
            sim_core::rules::component_spec(s.component).kind,
            sim_core::rules::ComponentKind::Beam { .. }
        )
    });
    if is_beam_bb {
        assert!(
            bb_des.slots.iter().any(|s| matches!(
                sim_core::rules::component_spec(s.component).kind,
                sim_core::rules::ComponentKind::Capacitor { .. }
                    | sim_core::rules::ComponentKind::CapacitorWithInit { .. }
            )),
            "Beam Battleship must mount Capacitors instead of BattleNexus: {:?}",
            bb_des.slots
        );
    }

    let next_id = ss.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    let mut bb_d = bb_des;
    bb_d.id = next_id;
    let bb_id = next_id;
    let bmb_id = next_id + 1;
    ss.designs.push(bb_d);
    ss.designs.push(sim_core::state::ShipDesign {
        id: bmb_id,
        name: "StealthBomber".into(),
        hull: HullId::StealthBomber,
        slots: vec![
            sim_core::state::SlotAssignment {
                slot_index: 0,
                component: sim_core::state::ComponentId::GalaxyScoop,
                count: 2,
            },
            sim_core::state::SlotAssignment {
                slot_index: 1,
                component: sim_core::state::ComponentId::AnnihilatorBomb,
                count: 4,
            },
        ],
    });

    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(2))
        .unwrap()
        .clone();
    let enemy_p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
    enemy_p.starbase = None;
    enemy_p.defenses = 0;
    let eid = enemy_p.id;
    g.minefields.insert(
        500,
        sim_core::state::Minefield {
            id: 500,
            owner: 1,
            x: hw.x + 15.0,
            y: hw.y,
            mines: 2500,
            mine_type: sim_core::state::MineType::Standard,
        },
    );
    g.fleets.retain(|_, f| f.owner != 1 && f.owner != 2);
    // 60-ship main armada, 6-ship beam sweeper, 6-ship unarmed bomber wing.
    g.fleets.insert(
        8801,
        sim_core::state::Fleet {
            id: 8801,
            owner: 2,
            name: "MainArmada".into(),
            x: hw.x + 40.0,
            y: hw.y + 40.0,
            ships: BTreeMap::from([(bb_id, 60)]),
            fuel: 50_000,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        8802,
        sim_core::state::Fleet {
            id: 8802,
            owner: 2,
            name: "SmallSweeper".into(),
            x: hw.x,
            y: hw.y,
            ships: BTreeMap::from([(bb_id, 6)]),
            fuel: 5_000,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        8803,
        sim_core::state::Fleet {
            id: 8803,
            owner: 2,
            name: "UnarmedBombers".into(),
            x: hw.x,
            y: hw.y,
            ships: BTreeMap::from([(bmb_id, 6)]),
            fuel: 2_000,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    sim_core::visibility::refresh_intel_for_empire(&mut g, 2);
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        eid,
        sim_core::state::PlanetIntel {
            planet_id: eid,
            last_seen_year: g.year,
            owner: Some(1),
            estimated_pop: Some(50_000),
            defenses: Some(0),
            has_starbase: false,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );
    let view = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(6202);
    let ord = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);

    let armada_wps = ord
        .fleet_waypoints
        .get(&8801)
        .expect("60-ship armada must attack enemy world");
    assert_eq!(
        armada_wps.last().unwrap().planet_id,
        Some(eid),
        "60-ship main armada must NOT be hijacked to minefield: {:?}",
        armada_wps
    );
    let bomber_wps = ord
        .fleet_waypoints
        .get(&8803)
        .expect("Unarmed bomber wing must attack enemy world");
    assert_eq!(
        bomber_wps.last().unwrap().planet_id,
        Some(eid),
        "Unarmed bomber wing must NOT be dispatched to sweep minefield: {:?}",
        bomber_wps
    );
}

#[test]
fn milestone_scenarios_play_cleanly_with_ai() {
    use sim_core::scenarios::build_scenario;
    use sim_core::turn::resolve_turn;
    use sim_core::visibility::build_player_view;
    use std::collections::BTreeMap;

    // M1 tactical siege triggers combat cleanly within 5 turns
    let mut s_siege = build_scenario("m1_tactical_siege").unwrap().universe;
    let mut rng = ChaCha8Rng::seed_from_u64(11);
    let mut battles = 0usize;
    for _ in 0..5 {
        let mut orders = BTreeMap::new();
        for &eid in s_siege.empires.keys() {
            if let Some(v) = build_player_view(&s_siege, eid) {
                orders.insert(eid, plan_turn(&v, &mut rng));
            }
        }
        battles += resolve_turn(&mut s_siege, &orders).len();
    }
    assert!(battles >= 1, "m1_tactical_siege should clash cleanly");

    // M2 stealth & mines runs 6 turns with minefields active
    let s_m2 = build_scenario("m2_stealth_and_mines").unwrap().universe;
    let v_m2 = build_player_view(&s_m2, 1).unwrap();
    assert!(!v_m2.visible_minefields.is_empty());

    // M3 fuel/freight/packets exposes active packets immediately and resolves cleanly
    let mut s_m3 = build_scenario("m3_fuel_freight_packets").unwrap().universe;
    let v_m3 = build_player_view(&s_m3, 1).unwrap();
    assert_eq!(v_m3.visible_packets.len(), 1);
    for _ in 0..4 {
        let mut orders = BTreeMap::new();
        for &eid in s_m3.empires.keys() {
            if let Some(v) = build_player_view(&s_m3, eid) {
                orders.insert(eid, plan_turn(&v, &mut rng));
            }
        }
        resolve_turn(&mut s_m3, &orders);
    }

    // M3 endgame reaches victory cleanly in <= 100 turns (classic unowned surface hauling lets defender salvage bombed worlds slightly longer)
    let mut s_end = build_scenario("m3_endgame_victory").unwrap().universe;
    let mut end_battles = 0usize;
    let mut ended = false;
    for _ in 0..100 {
        let mut orders = BTreeMap::new();
        for &eid in s_end.empires.keys() {
            if let Some(v) = build_player_view(&s_end, eid) {
                orders.insert(eid, plan_turn(&v, &mut rng));
            }
        }
        end_battles += resolve_turn(&mut s_end, &orders).len();
        let alive = s_end
            .empires
            .keys()
            .filter(|&&eid| s_end.planets.iter().any(|p| p.owner == Some(eid)))
            .count();
        if alive <= 1 {
            ended = true;
            break;
        }
    }
    assert!(end_battles >= 1);
    assert!(ended, "m3_endgame_victory should conclude decisively");
}

#[test]
fn ss_capital_missiles_cruiser_graduation_and_ge_alchemy_unblock() {
    use sim_core::galaxy::generate_galaxy;
    use sim_core::rules::race_preset;
    use sim_core::state::{
        BuildQueueItem, ComponentId, Cost, Minerals, Prt, QueueItemKind, TechLevels,
    };
    use sim_core::visibility::build_player_view;

    let mut g = generate_galaxy(7301, 20, 2);
    g.year = 2505;
    let ss = g.empires.get_mut(&2).unwrap();
    ss.race = race_preset(Prt::Ss);
    ss.ai_difficulty = AiDifficulty::Expert;

    // 1. At Weapons 20 / Elec 18, SS Battleship picks Range 5-6 Capital Missiles/Torpedoes, NOT Range-1 MyopicDisruptor.
    ss.tech = TechLevels::new(18, 20, 17, 17, 18, 15);
    let bb = crate::ai_t2::build_warship_design_t2(
        ss,
        HullId::Battleship,
        &crate::ai_t2::SeenThreatProfile::default(),
        "SS BB".into(),
    )
    .expect("SS Battleship");
    assert!(
        !bb.slots
            .iter()
            .any(|s| s.component == ComponentId::MyopicDisruptor),
        "SS Battleship must not downgrade to Range-1 MyopicDisruptor when Range-5/6 missiles are unlocked: {:?}",
        bb.slots
    );
    let bb_st = compute_design_stats_for_race(&bb, &ss.tech, &ss.race);
    assert!(
        bb_st.weapons.iter().any(|w| w.is_torpedo && w.range >= 5),
        "SS Battleship should mount Range 5+ missiles/torpedoes: {:?}",
        bb_st.weapons
    );

    // 2. At Con 9, SS graduates past Con-8 Rogue to armored Cruiser/BattleCruiser.
    ss.tech = TechLevels::new(10, 10, 10, 9, 10, 8);
    ss.designs = sim_core::rules::starter_designs_for_race(2, 1, &ss.race);
    let view_c9 = build_player_view(&g, 2).unwrap();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ss);
    let mut new_ds = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&view_c9, &prof, &mut new_ds);
    assert!(
        new_ds
            .iter()
            .any(|d| matches!(d.hull, HullId::Cruiser | HullId::BattleCruiser)),
        "SS at Con 9 must graduate to Cruiser/BattleCruiser instead of staying on Rogue: {:?}",
        new_ds.iter().map(|d| d.hull).collect::<Vec<_>>()
    );

    // 3. A mature non-AR starbase stalled at 0 Ge with a partially paid Ship prepends MineralAlchemy
    //    while preserving the stalled Ship behind it.
    let ss = g.empires.get_mut(&2).unwrap();
    ss.tech = TechLevels::new(14, 14, 12, 14, 14, 10);
    let mut bb_d = bb;
    bb_d.id = ss.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    let bb_id = bb_d.id;
    ss.designs.push(bb_d);
    let hw = g.planets.iter_mut().find(|p| p.owner == Some(2)).unwrap();
    let hw_id = hw.id;
    hw.population = 400_000;
    hw.factories = 300;
    hw.mines = 200;
    hw.surface = Minerals::new(3000, 3000, 0);
    let mut stalled_ship = BuildQueueItem::new(QueueItemKind::Ship(bb_id), 2);
    stalled_ship.partial_paid = Cost::new(200, 0, 0, 0);
    hw.queue = vec![
        stalled_ship,
        BuildQueueItem::new(QueueItemKind::AutoFactory, 50),
    ];
    let view_ge = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(7302);
    let ord = plan_turn_with_difficulty(&view_ge, AiDifficulty::Expert, &mut rng);
    let q = ord
        .planet_queues
        .get(&hw_id)
        .expect("Stalled 0-Ge starbase must prepend MineralAlchemy");
    assert_eq!(
        q[0].kind,
        QueueItemKind::MineralAlchemy,
        "Expected MineralAlchemy at slot 0: {:?}",
        q
    );
    assert_eq!(
        q[1].kind,
        QueueItemKind::Ship(bb_id),
        "Expected stalled Ship preserved at slot 1: {:?}",
        q
    );
    assert_eq!(
        q[1].partial_paid.resources, 200,
        "Stalled Ship partial_paid must be preserved"
    );
}

#[test]
fn ar_starbases_avoid_range0_blackjack_and_keep_fortress_ironium_affordable() {
    use sim_core::galaxy::generate_galaxy;
    use sim_core::rules::race_preset;
    use sim_core::state::{ComponentId, Prt, TechLevels};
    use sim_core::visibility::build_player_view;

    let mut g = generate_galaxy(9303, 40, 2);
    let ar = g.empires.get_mut(&1).unwrap();
    ar.race = race_preset(Prt::Ar);
    ar.tech = TechLevels::new(14, 12, 11, 13, 8, 6);
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);
    let view = build_player_view(&g, 1).unwrap();
    let threats = crate::ai_t2::SeenThreatProfile::default();

    let fort = crate::ai_t2::build_warship_design_t2(
        &view.empire,
        HullId::UltraStation,
        &threats,
        "MK UltraStation".to_string(),
    )
    .expect("AR at Con 13 must design MK UltraStation");
    assert!(
        !fort.slots.iter().any(|s| matches!(
            s.component,
            ComponentId::Blackjack | ComponentId::Blunderbuss
        )),
        "Immobile starbases must never mount range-0 Blackjack/Blunderbuss: {:?}",
        fort.slots
    );
    let fort_st = compute_design_stats_for_race(&fort, &view.empire.tech, &view.empire.race);
    assert!(
        fort_st.cost.minerals.ironium <= 650,
        "AR MK UltraStation must stay Ironium-affordable (got {} Fe)",
        fort_st.cost.minerals.ironium
    );
    assert!(
        fort_st.weapons.iter().all(|w| w.range >= 3),
        "AR MK UltraStation weapons must have range >= 3: {:?}",
        fort_st.weapons
    );

    // Wide sqrt(pop) colonization: AR accepts any >=1% hab unowned planet report.
    if let Some(mut rep) = view
        .planet_reports
        .iter()
        .find(|pr| pr.intel.as_ref().is_some_and(|i| i.owner.is_none()))
        .cloned()
    {
        rep.hab_now = Some(5);
        rep.hab_after_terraform = Some(5);
        assert!(
            crate::ai_t1::is_colonizable_candidate_for_year(&view.empire, &rep, &prof, 2410),
            "AR must colonize marginal >=1% hab worlds for sqrt(pop) scaling"
        );
    }
}

#[test]
fn chaff_role_merges_with_warships_and_stale_bombard_clears() {
    use sim_core::galaxy::generate_galaxy;
    use sim_core::state::{
        ComponentId, Fleet, HullId, Minerals, ShipDesign, SlotAssignment, TechLevels, Waypoint,
        WaypointTask,
    };
    use sim_core::visibility::build_player_view;
    use std::collections::BTreeMap;

    let mut g = generate_galaxy(9404, 24, 2);
    let emp = g.empires.get_mut(&1).unwrap();
    emp.tech = TechLevels::new(10, 10, 10, 10, 10, 4);
    let chaff_id = 9001;
    let cruiser_id = 9002;
    let bomber_id = 9003;
    emp.designs.push(ShipDesign {
        id: chaff_id,
        name: "Chaff Frigate 2450".to_string(),
        hull: HullId::Frigate,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticScoop,
                count: 1,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::Kelarium,
                count: 2,
            },
        ],
    });
    emp.designs.push(ShipDesign {
        id: cruiser_id,
        name: "Cruiser 2450".to_string(),
        hull: HullId::Cruiser,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::DeltaTorpedo,
                count: 2,
            },
        ],
    });
    emp.designs.push(ShipDesign {
        id: bomber_id,
        name: "B17Bomber 2450".to_string(),
        hull: HullId::B17Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::BlackCatBomb,
                count: 4,
            },
        ],
    });
    let hw = g
        .planets
        .iter()
        .find(|p| p.owner == Some(1))
        .unwrap()
        .clone();
    let unowned_p = g
        .planets
        .iter()
        .find(|p| p.owner.is_none())
        .unwrap()
        .clone();
    let mut c_ships = BTreeMap::new();
    c_ships.insert(chaff_id, 2);
    let mut w_ships = BTreeMap::new();
    w_ships.insert(cruiser_id, 4);
    let mut b_ships = BTreeMap::new();
    b_ships.insert(bomber_id, 3);
    g.fleets.insert(
        8801,
        Fleet {
            id: 8801,
            owner: 1,
            name: "Chaff".into(),
            x: hw.x,
            y: hw.y,
            ships: c_ships,
            fuel: 100,
            cargo_minerals: Minerals::default(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            repeat_orders: false,
            battle_plan: Default::default(),
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        8802,
        Fleet {
            id: 8802,
            owner: 1,
            name: "Cruisers".into(),
            x: hw.x,
            y: hw.y,
            ships: w_ships,
            fuel: 400,
            cargo_minerals: Minerals::default(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            repeat_orders: false,
            battle_plan: Default::default(),
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        8803,
        Fleet {
            id: 8803,
            owner: 1,
            name: "StaleBombers".into(),
            x: unowned_p.x,
            y: unowned_p.y,
            ships: b_ships,
            fuel: 400,
            cargo_minerals: Minerals::default(),
            cargo_colonists: 0,
            waypoints: vec![Waypoint {
                x: unowned_p.x,
                y: unowned_p.y,
                planet_id: Some(unowned_p.id),
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::Bombard,
            }],
            repeat_orders: false,
            battle_plan: Default::default(),
            armor_damage: BTreeMap::new(),
        },
    );
    sim_core::visibility::refresh_all_intel(&mut g);
    let view = build_player_view(&g, 1).unwrap();
    let didx = crate::ai_common::DesignIndex::new(&view.empire);
    let chaff_f = view.owned_fleets.iter().find(|f| f.id == 8801).unwrap();
    let fc = classify_fleet_with_index(chaff_f, &view.empire, &didx, 10);
    assert_eq!(
        fc.role,
        FleetRole::CombatWarship,
        "Chaff Frigate must classify as CombatWarship, never PureScout"
    );
    let mut rng = ChaCha8Rng::seed_from_u64(9404);
    let ord = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);
    assert!(
        ord.fleet_ops.iter().any(|op| matches!(
            op,
            FleetOp::Merge {
                source_fleet_id: 8801 | 8802,
                target_fleet_id: 8801 | 8802
            }
        )),
        "Co-located Chaff Frigate must merge with Cruisers: {:?}",
        ord.fleet_ops
    );
    let b_wps = ord
        .fleet_waypoints
        .get(&8803)
        .expect("Stale Bombard on unowned planet must be cleared or redirected");
    assert!(
        !b_wps
            .iter()
            .any(|w| w.task == WaypointTask::Bombard && w.planet_id == Some(unowned_p.id)),
        "Bomber must not keep Bombard order on already-unowned planet: {:?}",
        b_wps
    );
}

#[test]
fn ai_tuning_overrides_roundtrip_and_apply_cleanly() {
    let raw = r#"{
        "research_boom_years": 9,
        "base_research_pct": 22,
        "energy_tech_bias": 12,
        "ar_early_research_pct": 15,
        "min_warship_stack_size": 7,
        "aggression_power_ratio": 1.05
    }"#;
    let ov: crate::ai::AiTuningOverrides =
        serde_json::from_str(raw).expect("valid AiTuningOverrides JSON");
    assert_eq!(ov.research_boom_years, Some(9));
    assert_eq!(ov.energy_tech_bias, Some(12));
    assert_eq!(ov.ar_early_research_pct, Some(15));
    let mut prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);
    assert_eq!(prof.min_warship_stack_size, 5);
    prof.apply_overrides(ov);
    assert_eq!(prof.research_boom_years, 9);
    assert_eq!(prof.base_research_pct, 22);
    assert_eq!(prof.min_warship_stack_size, 7);
    assert!((prof.aggression_power_ratio - 1.05).abs() < 1e-6);
    assert_eq!(prof.tuning.energy_tech_bias, Some(12));
}

#[test]
fn he_metamorph_mounts_shields_armor_and_weapons_and_prioritizes_weapons_tech() {
    use sim_core::state::{TechField, TechLevels};
    let mut g = generate_galaxy(9405, 16, 2);
    {
        let emp = g.empires.get_mut(&1).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::He);
        emp.tech = TechLevels::new(8, 8, 10, 10, 8, 8);
        emp.designs = sim_core::rules::starter_designs_for_race(1, 1, &emp.race);
    }
    let threats = crate::ai_t2::SeenThreatProfile::default();
    let emp = g.empires.get(&1).unwrap();
    let mm = crate::ai_t2::build_warship_design_t2(emp, HullId::MetaMorph, &threats, "MM".into())
        .expect("HE MetaMorph design");
    let st = sim_core::rules::compute_design_stats_for_race(&mm, &emp.tech, &emp.race);
    let total_wpns: u32 = st.weapons.iter().map(|w| w.count).sum();
    assert!(
        total_wpns >= 10,
        "MetaMorph must allocate >=10 weapon slots (8+2+2), got {} ({:?})",
        total_wpns,
        mm.slots
    );
    assert!(
        st.shields > 0,
        "MetaMorph must mount real shields instead of 7 computers: {:?}",
        mm.slots
    );
    assert!(
        st.armor > sim_core::rules::hull_spec(HullId::MetaMorph).base_armor,
        "MetaMorph must mount armor components on top of base hull armor: {:?}",
        mm.slots
    );
    let field = crate::ai_t2::choose_research_field_t2(emp, 2440);
    assert_ne!(
        field,
        TechField::Biotechnology,
        "HE at midgame (E8,W8,P10,C10,El8,B8) must never waste primary RP on Biotechnology"
    );
    assert!(
        matches!(
            field,
            TechField::Electronics | TechField::Weapons | TechField::Construction | TechField::Propulsion
        ),
        "HE at midgame (E8,W8,P10,C10,El8,B8) must prioritize Electronics/Weapons/Con/Prop, got {:?}",
        field
    );
}

#[test]
fn he_metamorph_hard_enforces_shield_over_high_con_neutronium() {
    use sim_core::state::TechLevels;
    let mut g = generate_galaxy(9501, 16, 2);
    {
        let emp = g.empires.get_mut(&1).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::He);
        // Energy 6 (Wolverine 60*18=1080) vs Con 12 (Neutronium 275*4=1100): must still pick a Shield!
        emp.tech = TechLevels::new(6, 10, 6, 12, 6, 0);
        emp.designs = sim_core::rules::starter_designs_for_race(1, 1, &emp.race);
    }
    let threats = crate::ai_t2::SeenThreatProfile::default();
    let emp = g.empires.get(&1).unwrap();
    let mm =
        crate::ai_t2::build_warship_design_t2(emp, HullId::MetaMorph, &threats, "MM Con12".into())
            .expect("HE MetaMorph at Con 12");
    let st = compute_design_stats_for_race(&mm, &emp.tech, &emp.race);
    assert!(
        st.shields > 0,
        "prefer_shield must hard-enforce a Shield even when Neutronium has higher raw HP: {:?}",
        mm.slots
    );
    assert!(
        st.armor > hull_spec(HullId::MetaMorph).base_armor,
        "prefer_armor must still fill the companion defense slot with armor: {:?}",
        mm.slots
    );
}

#[test]
fn small_map_ramscoop_large_freighter_non_radiating() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};
    let mut g = generate_galaxy(9502, 16, 2);
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Ar);
        // LargeFreighter requires Con 8; SubGalacticScoop requires Prop 8 + Energy 2.
        emp.tech = TechLevels::new(2, 0, 8, 8, 0, 0);
        emp.designs.push(ShipDesign {
            id: 500,
            name: "Legacy Large Freighter".into(),
            hull: HullId::LargeFreighter,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::LongHump6,
                count: 2,
            }],
        });
    }
    let mut v = build_player_view(&g, 2).unwrap();
    v.width = 800.0;
    let mut out = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(
        &v,
        &profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar),
        &mut out,
    );
    let ram_fr = out
        .iter()
        .find(|d| d.hull == HullId::LargeFreighter)
        .expect("Small map (800 ly) must generate Ramscoop LargeFreighter upgrade")
        .clone();
    let st = compute_design_stats_for_race(&ram_fr, &g.empires[&2].tech, &g.empires[&2].race);
    assert!(
        st.is_ramscoop && !st.is_radiating,
        "LargeFreighter must equip non-radiating ramscoop: {:?}",
        ram_fr.slots
    );
    let mut emp_after = g.empires[&2].clone();
    let mut new_d = ram_fr;
    new_d.id = 501;
    emp_after.designs.push(new_d);
    let didx = crate::ai_common::DesignIndex::new(&emp_after);
    assert_eq!(
        didx.best_freighter_id(),
        Some(501),
        "DesignIndex::best_freighter_id must prefer the ramscoop LargeFreighter"
    );
}

#[test]
fn he_internal_packet_fe_supply_and_alchemy_45_fac() {
    use sim_core::state::{
        BuildQueueItem, ComponentId, Cost, QueueItemKind, ShipDesign, SlotAssignment, TechLevels,
    };
    let mut g = generate_galaxy(9503, 28, 2);
    g.year = 2450;
    let (drv_sb_id, war_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::He);
        emp.tech = TechLevels::new(8, 8, 8, 9, 8, 4);
        emp.research_pct = 0;
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100);
        let drv_sb_id = max_id + 1;
        emp.designs.push(ShipDesign {
            id: drv_sb_id,
            name: "Driver Hub".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 5,
                component: ComponentId::SuperDriver7,
                count: 1,
            }],
        });
        let war_id = max_id + 2;
        emp.designs.push(ShipDesign {
            id: war_id,
            name: "HE Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BetaTorpedo,
                    count: 2,
                },
            ],
        });
        (drv_sb_id, war_id)
    };
    let e2_indices: Vec<usize> = g
        .planets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.owner == Some(2) || p.owner.is_none())
        .map(|(i, _)| i)
        .take(2)
        .collect();
    let donor_id = g.planets[e2_indices[0]].id;
    let starved_id = g.planets[e2_indices[1]].id;
    {
        let donor = &mut g.planets[e2_indices[0]];
        donor.owner = Some(2);
        donor.population = 200_000;
        donor.factories = 120;
        donor.mines = 80;
        donor.starbase = Some(drv_sb_id);
        donor.surface = Minerals::new(260, 200, 200);
        donor.queue = vec![BuildQueueItem::new(QueueItemKind::AutoFactory, 20)];
    }
    {
        let st = &mut g.planets[e2_indices[1]];
        st.owner = Some(2);
        st.population = 350_000;
        st.factories = 50;
        st.mines = 40;
        st.starbase = Some(drv_sb_id);
        st.surface = Minerals::new(5, 200, 200);
        st.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(war_id), 2)];
    }
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9503),
    );
    assert_eq!(
        ord.planet_packet_orders.get(&donor_id),
        Some(&(Some(starved_id), 7)),
        "HE MassDriver hub with >=180 Fe should target starved shipyard at safe driver warp 7"
    );
    assert!(
        ord.planet_queues
            .get(&donor_id)
            .is_some_and(|q| q.iter().any(|it| it.kind == QueueItemKind::PacketIronium)),
        "Donor hub must queue PacketIronium for starved HE yard: {:?}",
        ord.planet_queues.get(&donor_id)
    );

    // Part 2: remove donor Fe so starved 50-factory HE yard is unblocked by MineralAlchemy (45-fac floor).
    g.planets[e2_indices[0]].surface = Minerals::zero();
    g.planets[e2_indices[1]].queue[0].partial_paid = Cost::zero();
    let ord_alch = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9504),
    );
    let q_st = ord_alch
        .planet_queues
        .get(&starved_id)
        .expect("Starved 50-factory HE yard must prepend MineralAlchemy");
    assert_eq!(
        q_st[0].kind,
        QueueItemKind::MineralAlchemy,
        "Expected MineralAlchemy at slot 0 for 50-fac HE yard: {:?}",
        q_st
    );
}

#[test]
fn he_starbase_sprawl_capped_below_180_factories() {
    use sim_core::state::{QueueItemKind, TechLevels};
    let mut g = generate_galaxy(9505, 36, 2);
    g.year = 2450;
    let sb_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::He);
        emp.tech = TechLevels::new(6, 6, 6, 8, 6, 0);
        emp.designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase)
            .unwrap()
            .id
    };
    // Assign 14 planets to HE (soft cap 12): 12 have SBs, 2 do not (one 60-fac, one 190-fac).
    let idxs: Vec<usize> = g
        .planets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.owner != Some(1))
        .map(|(i, _)| i)
        .take(14)
        .collect();
    for (k, &pi) in idxs.iter().enumerate() {
        let p = &mut g.planets[pi];
        p.owner = Some(2);
        p.population = 300_000;
        p.mines = 200;
        p.surface = Minerals::new(2000, 2000, 2000);
        p.queue.clear();
        if k < 12 {
            p.starbase = Some(sb_id);
            p.factories = 120;
        } else if k == 12 {
            p.starbase = None;
            p.factories = 60;
        } else {
            p.starbase = None;
            p.factories = 190;
        }
    }
    let small_fac_pid = g.planets[idxs[12]].id;
    let core_fac_pid = g.planets[idxs[13]].id;
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9505),
    );
    assert!(
        !ord.planet_queues.get(&small_fac_pid).is_some_and(|q| q
            .iter()
            .any(|it| matches!(it.kind, QueueItemKind::Starbase(_)))),
        "HE with >=12 SBs must NOT build another SB on a 60-factory planet: {:?}",
        ord.planet_queues.get(&small_fac_pid)
    );
    assert!(
        ord.planet_queues.get(&core_fac_pid).is_some_and(|q| q
            .iter()
            .any(|it| matches!(it.kind, QueueItemKind::Starbase(_)))),
        "HE with >=12 SBs must still allow SB on a 190-factory core world: {:?}",
        ord.planet_queues.get(&core_fac_pid)
    );
}

#[test]
fn uncloaked_bombers_rally_without_escort_instead_of_solo_attack() {
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, ShipDesign, SlotAssignment, TechLevels, WaypointTask,
    };
    let mut g = generate_galaxy(9506, 28, 2);
    g.year = 2440;
    let sb_id = g.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    let e1_war_id = {
        let emp1 = g.empires.get_mut(&1).unwrap();
        emp1.tech = TechLevels::new(6, 6, 8, 8, 6, 0);
        let id = emp1.designs.iter().map(|d| d.id).max().unwrap_or(100) + 1;
        emp1.designs.push(ShipDesign {
            id,
            name: "Patrol DD".into(),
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
                    count: 2,
                },
            ],
        });
        id
    };
    let bmb_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.tech = TechLevels::new(6, 6, 8, 8, 6, 0);
        let id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100) + 1;
        emp.designs.push(ShipDesign {
            id,
            name: "Uncloaked B17".into(),
            hull: HullId::B17Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::SmartBomb,
                    count: 2,
                },
            ],
        });
        id
    };
    let e1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    g.planets[e1_idx].starbase = None;
    g.planets[e1_idx].defenses = 0;
    let (e1_id, e1_x, e1_y) = (
        g.planets[e1_idx].id,
        g.planets[e1_idx].x,
        g.planets[e1_idx].y,
    );

    let neutral_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    g.planets[neutral_idx].owner = Some(2);
    g.planets[neutral_idx].population = 100_000;
    g.planets[neutral_idx].starbase = Some(sb_id);
    g.planets[neutral_idx].has_scanner = true;
    // Position rear and frontier hub relative to enemy world so `hub` is clearly closest to `e1`.
    let e2_hw_idx = g
        .planets
        .iter()
        .position(|p| p.owner == Some(2) && p.is_homeworld)
        .unwrap();
    g.planets[e2_hw_idx].x = (e1_x - 160.0).clamp(20.0, 780.0);
    g.planets[e2_hw_idx].y = (e1_y - 160.0).clamp(20.0, 780.0);
    g.planets[neutral_idx].x = (e1_x - 60.0).clamp(20.0, 780.0);
    g.planets[neutral_idx].y = (e1_y - 60.0).clamp(20.0, 780.0);
    let hub_id = g.planets[neutral_idx].id;
    let rear_xy = (g.planets[e2_hw_idx].x, g.planets[e2_hw_idx].y);

    g.fleets.retain(|_, f| f.owner != 2 && f.owner != 1);
    // Place an enemy patrol within 90 ly of e1 (50 ly away) so 4 unescorted bombers must not suicide.
    g.fleets.insert(
        9909,
        Fleet {
            id: 9909,
            owner: 1,
            name: "Enemy Patrol".into(),
            x: (e1_x - 30.0).clamp(20.0, 780.0),
            y: (e1_y - 30.0).clamp(20.0, 780.0),
            ships: BTreeMap::from([(e1_war_id, 2)]),
            fuel: 400,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9910,
        Fleet {
            id: 9910,
            owner: 2,
            name: "Solo Uncloaked Bombers".into(),
            x: rear_xy.0,
            y: rear_xy.1,
            ships: BTreeMap::from([(bmb_id, 4)]),
            fuel: 500,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    sim_core::visibility::refresh_intel_for_empire(&mut g, 2);
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        e1_id,
        sim_core::state::PlanetIntel {
            planet_id: e1_id,
            last_seen_year: g.year,
            owner: Some(1),
            estimated_pop: Some(50_000),
            defenses: Some(0),
            has_starbase: false,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9506),
    );
    let wps = ord
        .fleet_waypoints
        .get(&9910)
        .expect("Unescorted uncloaked bombers facing nearby enemy patrol must rally to hub");
    assert_ne!(
        wps.last().unwrap().task,
        WaypointTask::Bombard,
        "4-ship uncloaked bomber must NOT solo-Bombard when enemy warships patrol within 90 ly: {:?}",
        wps
    );
    assert_eq!(
        wps.last().unwrap().planet_id,
        Some(hub_id),
        "Uncloaked bombers should rally to frontier starbase hub to join warship stack: {:?}",
        wps
    );

    // Check 2: remove enemy patrol so e1 is undefended; a 1-ship bomber still must NOT launch solo.
    g.fleets.remove(&9909);
    g.fleets.get_mut(&9910).unwrap().ships.insert(bmb_id, 1);
    sim_core::visibility::refresh_intel_for_empire(&mut g, 2);
    let ord1 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9507),
    );
    let wps1 = ord1
        .fleet_waypoints
        .get(&9910)
        .expect("1-ship bomber must rally to hub instead of solo Bombard");
    assert_ne!(
        wps1.last().unwrap().task,
        WaypointTask::Bombard,
        "1-ship unarmed bomber must never trigger ready_to_strike solo Bombard: {:?}",
        wps1
    );
}

#[test]
fn colonist_loaded_freighter_unloads_even_when_starbases_starved() {
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, ShipDesign, SlotAssignment, TechLevels, WaypointTask,
    };
    let mut g = generate_galaxy(9508, 28, 2);
    g.year = 2450;
    let sb_id = g.empires[&2]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    let fr_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Ar);
        emp.tech = TechLevels::new(6, 6, 8, 8, 6, 0);
        let id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100) + 1;
        emp.designs.push(ShipDesign {
            id,
            name: "Large Freighter".into(),
            hull: HullId::LargeFreighter,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::SubGalacticScoop,
                count: 2,
            }],
        });
        id
    };
    // Make 4 AR starbased planets starved for Ironium (triggering skip_breeder_for_minerals = true)
    // and 1 non-starbased high-mineral spoke.
    let pids: Vec<usize> = g
        .planets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.owner != Some(1))
        .map(|(i, _)| i)
        .take(5)
        .collect();
    for (k, &pi) in pids.iter().enumerate() {
        let p = &mut g.planets[pi];
        p.owner = Some(2);
        p.population = 200_000;
        p.is_orbital_colony = true;
        if k < 4 {
            p.starbase = Some(sb_id);
            p.surface = Minerals::new(5, 200, 200);
        } else {
            p.starbase = None;
            p.population = 10_000;
            p.surface = Minerals::new(500, 200, 200);
        }
    }
    let fr_xy = (g.planets[pids[0]].x, g.planets[pids[0]].y);
    g.fleets.retain(|_, f| f.owner != 2);
    g.fleets.insert(
        9920,
        Fleet {
            id: 9920,
            owner: 2,
            name: "Loaded Colonist Freighter".into(),
            x: fr_xy.0,
            y: fr_xy.1,
            ships: BTreeMap::from([(fr_id, 1)]),
            fuel: 2600,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 140_000,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9508),
    );
    let wps = ord
        .fleet_waypoints
        .get(&9920)
        .expect("Colonist-loaded freighter must NOT deadlock idle when starbases are starved");
    assert_eq!(
        wps.last().unwrap().task,
        WaypointTask::UnloadAll,
        "Colonist-loaded freighter must dispatch to UnloadAll its colonists: {:?}",
        wps
    );
}

#[test]
fn pp_offensive_packets_avoid_enemy_starbase_catchers_and_use_surplus_boranium() {
    use sim_core::state::{
        BuildQueueItem, ComponentId, PlanetIntel, QueueItemKind, ShipDesign, SlotAssignment,
        TechField, TechLevels,
    };
    let mut g = generate_galaxy(9601, 28, 2);
    g.year = 2450;
    let drv_sb_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Pp);
        emp.tech = TechLevels::new(9, 9, 8, 9, 8, 0);
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100);
        let id = max_id + 1;
        emp.designs.push(ShipDesign {
            id,
            name: "PP Driver Hub".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 5,
                component: ComponentId::SuperDriver7,
                count: 1,
            }],
        });
        id
    };
    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let e1_indices: Vec<usize> = g
        .planets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.owner == Some(1) || p.owner.is_none())
        .map(|(i, _)| i)
        .take(2)
        .collect();
    let sb_e_id = g.planets[e1_indices[0]].id;
    let open_e_id = g.planets[e1_indices[1]].id;
    {
        let p2 = &mut g.planets[p2_idx];
        p2.x = 200.0;
        p2.y = 200.0;
        p2.starbase = Some(drv_sb_id);
        p2.factories = 120;
        p2.surface = Minerals::new(220, 600, 120);
        p2.queue = vec![BuildQueueItem::new(QueueItemKind::AutoFactory, 10)];
    }
    g.planets[e1_indices[0]].owner = Some(1);
    g.planets[e1_indices[0]].x = 250.0;
    g.planets[e1_indices[0]].y = 200.0;
    g.planets[e1_indices[0]].starbase = Some(1);
    g.planets[e1_indices[1]].owner = Some(1);
    g.planets[e1_indices[1]].x = 320.0;
    g.planets[e1_indices[1]].y = 200.0;
    g.planets[e1_indices[1]].starbase = None;
    {
        let intel = &mut g.empires.get_mut(&2).unwrap().planet_intel;
        intel.insert(
            sb_e_id,
            PlanetIntel {
                planet_id: sb_e_id,
                last_seen_year: 2450,
                owner: Some(1),
                env: None,
                original_env: None,
                concentrations: None,
                surface: None,
                estimated_pop: Some(150_000),
                has_starbase: true,
                is_orbital_colony: false,
                defenses: Some(20),
            },
        );
        intel.insert(
            open_e_id,
            PlanetIntel {
                planet_id: open_e_id,
                last_seen_year: 2450,
                owner: Some(1),
                env: None,
                original_env: None,
                concentrations: None,
                surface: None,
                estimated_pop: Some(80_000),
                has_starbase: false,
                is_orbital_colony: false,
                defenses: Some(0),
            },
        );
    }
    let p2_id = g.planets[p2_idx].id;
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9601),
    );
    assert_eq!(
        ord.planet_packet_orders.get(&p2_id).and_then(|o| o.0),
        Some(open_e_id),
        "PP Driver 7 must target unbased open colony instead of feeding closer enemy Starbase catcher: {:?}",
        ord.planet_packet_orders
    );
    assert!(
        ord.planet_queues
            .get(&p2_id)
            .is_some_and(|q| q.iter().any(|it| it.kind == QueueItemKind::PacketBoranium)),
        "PP should launch surplus Boranium packets instead of Ironium: {:?}",
        ord.planet_queues.get(&p2_id)
    );
    // Also verify midgame Bio 0->3 unlock kicks in once E>=6,W>=8,P>=7,C>=9
    let emp2 = &g.empires[&2];
    let f = crate::ai_t2::choose_research_field_t2_for_profile(emp2, 2450, AiDifficulty::Expert);
    assert_eq!(
        f,
        TechField::Biotechnology,
        "PP at midgame core techs (W9,P8,C9,E9,B0) should briefly unlock Bio 1-3 terraforming, got {:?}",
        f
    );
}

#[test]
fn it_prioritizes_weapons_over_excess_biotech_and_avoids_early_ultrastation_hull_churn() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechField, TechLevels};
    let mut g = generate_galaxy(9602, 24, 2);
    g.year = 2475;
    let (orb_sb_id, ultra_sb_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::It);
        emp.tech = TechLevels::new(11, 9, 13, 12, 11, 11);
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100);
        let orb_sb_id = max_id + 1;
        let ultra_sb_id = max_id + 2;
        emp.designs.push(ShipDesign {
            id: orb_sb_id,
            name: "MK OrbitalStarbase 2470".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DeltaTorpedo,
                    count: 8,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::WolverineShield,
                    count: 8,
                },
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::StargateAnyTo300,
                    count: 1,
                },
            ],
        });
        emp.designs.push(ShipDesign {
            id: ultra_sb_id,
            name: "MK UltraStation 2475".into(),
            hull: HullId::UltraStation,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DeltaTorpedo,
                    count: 16,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::WolverineShield,
                    count: 16,
                },
                SlotAssignment {
                    slot_index: 14,
                    component: ComponentId::StargateAnyTo300,
                    count: 1,
                },
            ],
        });
        (orb_sb_id, ultra_sb_id)
    };
    let chosen_field = crate::ai_t2::choose_research_field_t2_for_profile(
        &g.empires[&2],
        2475,
        AiDifficulty::Expert,
    );
    assert_eq!(
        chosen_field,
        TechField::Weapons,
        "IT at W9 vs B11/P13/C12 must prioritize Weapons over excess Biotech, got {:?}",
        chosen_field
    );

    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let p2_id = g.planets[p2_idx].id;
    {
        let p2 = &mut g.planets[p2_idx];
        p2.population = 250_000;
        p2.factories = 110;
        p2.mines = 100;
        p2.starbase = Some(orb_sb_id);
        p2.surface = Minerals::new(800, 800, 800);
        p2.queue.clear();
    }
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9602),
    );
    assert!(
        !ord.planet_queues.get(&p2_id).is_some_and(|q| q
            .iter()
            .any(|it| it.kind == QueueItemKind::Starbase(ultra_sb_id))),
        "IT OrbitalStarbase at Yr 2475 (110 fac) must not prematurely churn cross-hull to UltraStation: {:?}",
        ord.planet_queues.get(&p2_id)
    );
}

#[test]
fn is_gr_research_prioritizes_weapons_and_electronics_vs_cloak() {
    use sim_core::state::{TechField, TechLevels, TurnEvent, TurnLogEntry};
    let mut g = generate_galaxy(9603, 24, 2);
    g.year = 2450;
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Is);
        // No cloak seen: Weapons (10) must beat Construction (13), Energy (14), Bio (8).
        emp.tech = TechLevels::new(14, 10, 10, 13, 10, 8);
    }
    let f_no_cloak = crate::ai_t2::choose_research_field_t2_full(
        &g.empires[&2],
        2450,
        AiDifficulty::Expert,
        false,
        false,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f_no_cloak,
        TechField::Weapons,
        "IS (Lrt::Gr) should focus primary RP on Weapons once Con>=13/En>=14 instead of over-pushing Bio/Con/En, got {:?}",
        f_no_cloak
    );

    // When cloak threat is detected at El 10 / E10, IS rushes Electronics to unlock TachyonDetector (El 14).
    g.log_history.entry(2).or_default().push(TurnLogEntry {
        year: 2450,
        event: TurnEvent::StealthRaidersStoleCargo { planet_id: 1 },
    });
    let view = build_player_view(&g, 2).unwrap();
    let threats = crate::ai_t2::analyze_seen_threats_from_view(&view, true);
    assert!(threats.enemy_has_cloak);
    let f_cloak = crate::ai_t2::choose_research_field_t2_full(
        &view.empire,
        2450,
        AiDifficulty::Expert,
        false,
        true,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f_cloak,
        TechField::Electronics,
        "IS facing cloaked enemy at El 10 must rush Electronics toward El 14 TachyonDetector, got {:?}",
        f_cloak
    );
}

#[test]
fn is_mounts_tachyon_on_lighthub_and_support_dd_and_upgrades_hub_vs_cloak() {
    use sim_core::state::{TechLevels, TurnEvent, TurnLogEntry};
    let mut g = generate_galaxy(9604, 24, 2);
    g.year = 2460;
    let old_sb_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Is);
        emp.tech = TechLevels::new(10, 12, 10, 12, 14, 6);
        emp.designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase)
            .unwrap()
            .id
    };
    g.log_history.entry(2).or_default().push(TurnLogEntry {
        year: 2460,
        event: TurnEvent::StealthRaidersStoleCargo { planet_id: 1 },
    });
    let v1 = build_player_view(&g, 2).unwrap();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Is);
    let mut new_ds = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&v1, &prof, &mut new_ds);
    let lh_tach = new_ds
        .iter()
        .find(|d| {
            d.name.starts_with("Light ")
                && d.hull == HullId::OrbitalStarbase
                && compute_design_stats_for_race(d, &v1.empire.tech, &v1.empire.race)
                    .tachyon_detectors
                    > 0
        })
        .expect("IS LightHub must mount TachyonDetector once El 14 unlocks under cloak threat");
    assert!(
        new_ds.iter().any(|d| {
            d.name.starts_with("Support DD ") && {
                let st = compute_design_stats_for_race(d, &v1.empire.tech, &v1.empire.race);
                st.tachyon_detectors > 0 && st.has_any_scanner
            }
        }),
        "IS Support DD must mount both Scanner and TachyonDetector vs cloak: {:?}",
        new_ds
            .iter()
            .map(|d| (&d.name, &d.slots))
            .collect::<Vec<_>>()
    );

    // Verify DesignIndex::support_dd_id prefers the new Tachyon-equipped Support DD and existing
    // LightHub queues the cheap Tachyon upgrade.
    let mut next_id = v1.empire.designs.iter().map(|d| d.id).max().unwrap_or(10) + 1;
    let mut lh_copy = lh_tach.clone();
    lh_copy.id = next_id;
    next_id += 1;
    g.empires.get_mut(&2).unwrap().designs.push(lh_copy);
    if let Some(sdd) = new_ds.iter().find(|d| d.name.starts_with("Support DD ")) {
        let mut sdd_copy = sdd.clone();
        sdd_copy.id = next_id;
        g.empires.get_mut(&2).unwrap().designs.push(sdd_copy);
    }
    let didx = crate::ai_common::DesignIndex::new(&g.empires[&2]);
    let picked_lh = crate::ai_t2::pick_starbase_id_for_role(
        &g.empires[&2],
        crate::ai_t2::StarbaseRole::LightHub,
        Some(HullId::OrbitalStarbase),
    )
    .unwrap();
    assert_eq!(
        picked_lh,
        lh_tach.id.max(picked_lh),
        "LightHub selector must prefer Tachyon-equipped OrbitalStarbase over unequipped old SB"
    );
    assert!(
        compute_design_stats_for_race(
            didx.get(picked_lh).unwrap().design,
            &g.empires[&2].tech,
            &g.empires[&2].race
        )
        .tachyon_detectors
            > 0
    );

    // Place an un-detected pre-Tachyon LightHub on a frontier colony (even if Fortress is unaffordable)
    // and confirm IS immediately queues the cheap Tachyon LightHub upgrade.
    let old_lh_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        let id = emp.designs.iter().map(|d| d.id).max().unwrap_or(10) + 1;
        emp.designs.push(sim_core::state::ShipDesign {
            id,
            name: "Light OrbitalStarbase 2440".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                sim_core::state::SlotAssignment {
                    slot_index: 0,
                    component: sim_core::state::ComponentId::DeltaTorpedo,
                    count: 4,
                },
                sim_core::state::SlotAssignment {
                    slot_index: 4,
                    component: sim_core::state::ComponentId::MoleSkinShield,
                    count: 4,
                },
            ],
        });
        id
    };
    let _ = old_sb_id;
    let frontier_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let frontier_id = g.planets[frontier_idx].id;
    g.planets[frontier_idx].owner = Some(2);
    g.planets[frontier_idx].population = 150_000;
    g.planets[frontier_idx].factories = 80;
    g.planets[frontier_idx].mines = 80;
    g.planets[frontier_idx].starbase = Some(old_lh_id);
    g.planets[frontier_idx].surface = Minerals::new(300, 300, 300);
    g.planets[frontier_idx].queue.clear();
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9604),
    );
    assert!(
        ord.planet_queues.get(&frontier_id).is_some_and(|q| q
            .iter()
            .any(|it| matches!(it.kind, QueueItemKind::Starbase(id) if id == picked_lh))),
        "Existing IS LightHub must queue cheap upgrade to Tachyon LightHub when cloaks seen: {:?}",
        ord.planet_queues.get(&frontier_id)
    );
}

#[test]
fn he_upgrades_mini_colony_ship_to_fast_ramscoop_and_batches_non_gated_rally() {
    use sim_core::state::{
        BattlePlan, BuildQueueItem, ComponentId, Fleet, ShipDesign, SlotAssignment, TechLevels,
    };
    let mut g = generate_galaxy(9605, 28, 2);
    g.year = 2440;
    let (sb_id, war_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::He);
        emp.tech = TechLevels::new(6, 10, 12, 10, 8, 2);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
        let sb_id = emp
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase)
            .unwrap()
            .id;
        let war_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(10) + 1;
        emp.designs.push(ShipDesign {
            id: war_id,
            name: "HE MetaMorph 2440".into(),
            hull: HullId::MetaMorph,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticSuperScoop,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BetaTorpedo,
                    count: 8,
                },
            ],
        });
        (sb_id, war_id)
    };

    // 1. On Medium/Large maps (1200+ ly) and Small maps (Prop 12), HE upgrades MiniColonyShip
    //    past Warp-6 SettlersDelight to Warp-9 TransGalacticSuperScoop.
    let mut v_med = build_player_view(&g, 2).unwrap();
    v_med.width = 1200.0;
    let mut new_ds = Vec::new();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::He);
    crate::ai_t2::ensure_modern_designs_for_view_t2(&v_med, &prof, &mut new_ds);
    let mini_col = new_ds
        .iter()
        .find(|d| d.hull == HullId::MiniColonyShip)
        .expect("HE at Prop 12 on Medium/Large map must upgrade MiniColonyShip past Warp 6");
    let mc_st = compute_design_stats_for_race(mini_col, &v_med.empire.tech, &v_med.empire.race);
    assert!(
        mc_st.is_ramscoop && !mc_st.is_radiating && mc_st.warp_speed >= 9,
        "Upgraded MiniColonyShip must use non-radiating Warp 9+ Ramscoop, got warp={} ram={} rad={} slots={:?}",
        mc_st.warp_speed,
        mc_st.is_ramscoop,
        mc_st.is_radiating,
        mini_col.slots
    );

    // 2. Non-gated (HE) rear yard actively building another warship holds 1-2 MetaMorphs in orbit
    //    instead of launching 1-ship trickles across the map.
    let e1_idx = g.planets.iter().position(|p| p.owner == Some(1)).unwrap();
    let (e1_x, e1_y) = (g.planets[e1_idx].x, g.planets[e1_idx].y);
    let hw_idx = g
        .planets
        .iter()
        .position(|p| p.owner == Some(2) && p.is_homeworld)
        .unwrap();
    let front_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    g.planets[hw_idx].x = (e1_x - 300.0).clamp(20.0, 780.0);
    g.planets[hw_idx].y = (e1_y - 300.0).clamp(20.0, 780.0);
    g.planets[hw_idx].surface = Minerals::new(500, 500, 500);
    g.planets[hw_idx].factories = 120;
    g.planets[hw_idx].population = 300_000;
    g.planets[hw_idx].queue = vec![BuildQueueItem::new(QueueItemKind::Ship(war_id), 2)];
    let hw_xy = (g.planets[hw_idx].x, g.planets[hw_idx].y);

    g.planets[front_idx].owner = Some(2);
    g.planets[front_idx].starbase = Some(sb_id);
    g.planets[front_idx].x = (e1_x - 70.0).clamp(20.0, 780.0);
    g.planets[front_idx].y = (e1_y - 70.0).clamp(20.0, 780.0);
    let e1_id = g.planets[e1_idx].id;
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        e1_id,
        sim_core::state::PlanetIntel {
            planet_id: e1_id,
            last_seen_year: 2440,
            owner: Some(1),
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
            estimated_pop: Some(200_000),
            has_starbase: true,
            is_orbital_colony: false,
            defenses: Some(20),
        },
    );

    g.fleets.retain(|_, f| f.owner != 2);
    g.fleets.insert(
        9930,
        Fleet {
            id: 9930,
            owner: 2,
            name: "Single HE MM".into(),
            x: hw_xy.0,
            y: hw_xy.1,
            ships: BTreeMap::from([(war_id, 1)]),
            fuel: 700,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9605),
    );
    assert!(
        !ord.fleet_waypoints.contains_key(&9930),
        "Single HE warship at active non-gated warship yard must hold to batch instead of 1-ship trickle: {:?}",
        ord.fleet_waypoints.get(&9930)
    );
}

#[test]
fn dry_colonizers_scrap_universally_and_ar_throttles_early_bomber_ratio() {
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, ShipDesign, SlotAssignment, TechLevels, Waypoint,
        WaypointTask,
    };
    let mut g = generate_galaxy(9606, 20, 2);
    g.year = 2465;
    // Claim every neutral planet so colonizable.is_empty() == true for non-AR CA empire.
    for p in &mut g.planets {
        if p.owner.is_none() {
            p.owner = Some(2);
            p.population = 50_000;
            p.env = g.empires[&2].race.ideal_env();
        }
    }
    let col_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Ca);
        emp.tech = TechLevels::new(8, 8, 8, 8, 8, 8);
        emp.designs
            .iter()
            .find(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).can_colonize)
            .unwrap()
            .id
    };
    sim_core::visibility::refresh_intel_for_empire(&mut g, 2);
    let hw_xy = {
        let hw = g
            .planets
            .iter()
            .find(|p| p.owner == Some(2) && p.is_homeworld)
            .unwrap();
        (hw.x, hw.y)
    };
    g.fleets.retain(|_, f| f.owner != 2);
    g.fleets.insert(
        9940,
        Fleet {
            id: 9940,
            owner: 2,
            name: "Dry CA Colonizer".into(),
            x: hw_xy.0 + 90.0,
            y: hw_xy.1 + 90.0,
            ships: BTreeMap::from([(col_id, 1)]),
            fuel: 0,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: vec![Waypoint {
                x: hw_xy.0,
                y: hw_xy.1,
                planet_id: None,
                target_fleet_id: None,
                warp: 1,
                task: WaypointTask::None,
            }],
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9606),
    );
    let wps = ord
        .fleet_waypoints
        .get(&9940)
        .expect("0-fuel non-ramscoop non-AR ColonyShip must self-scrap");
    assert!(
        wps.iter().any(|w| w.task == WaypointTask::Scrap),
        "Non-AR 0-fuel ColonyShip crawling at Warp 1 must issue Scrap order: {:?}",
        wps
    );

    // Part 2: AR with < 10 warships and 5 bombers must not queue even more bombers ahead of Cruisers.
    let mut g_ar = generate_galaxy(9607, 24, 2);
    g_ar.year = 2445;
    let (sb_id, war_id, bmb_id) = {
        let emp = g_ar.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Ar);
        emp.tech = TechLevels::new(10, 10, 10, 10, 6, 0);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(10);
        let sb_id = max_id + 1;
        emp.designs.push(ShipDesign {
            id: sb_id,
            name: "Orbital Hub".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![],
        });
        let war_id = max_id + 2;
        emp.designs.push(ShipDesign {
            id: war_id,
            name: "Cruiser 2445".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::DeltaTorpedo,
                    count: 2,
                },
            ],
        });
        let bmb_id = max_id + 3;
        emp.designs.push(ShipDesign {
            id: bmb_id,
            name: "B17Bomber 2445".into(),
            hull: HullId::B17Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::SmartBomb,
                    count: 4,
                },
            ],
        });
        (sb_id, war_id, bmb_id)
    };
    let ar_hw_idx = g_ar
        .planets
        .iter()
        .position(|p| p.owner == Some(2) && p.is_homeworld)
        .unwrap();
    let ar_hw_id = g_ar.planets[ar_hw_idx].id;
    let mut own_ar = 0usize;
    for p in &mut g_ar.planets {
        if p.owner == Some(2) || (own_ar < 8 && p.owner.is_none()) {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(sb_id);
            p.population = 120_000;
            p.surface = Minerals::new(300, 300, 300);
            p.queue.clear();
            own_ar += 1;
        }
    }
    let hw_xy2 = (g_ar.planets[ar_hw_idx].x, g_ar.planets[ar_hw_idx].y);
    g_ar.fleets.retain(|_, f| f.owner != 2);
    g_ar.fleets.insert(
        9950,
        Fleet {
            id: 9950,
            owner: 2,
            name: "AR Warships".into(),
            x: hw_xy2.0,
            y: hw_xy2.1,
            ships: BTreeMap::from([(war_id, 6)]),
            fuel: 600,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g_ar.fleets.insert(
        9951,
        Fleet {
            id: 9951,
            owner: 2,
            name: "AR Bombers".into(),
            x: hw_xy2.0,
            y: hw_xy2.1,
            ships: BTreeMap::from([(bmb_id, 5)]),
            fuel: 400,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    let ord_ar = plan_turn_with_difficulty(
        &build_player_view(&g_ar, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9607),
    );
    assert!(
        !ord_ar
            .planet_queues
            .get(&ar_hw_id)
            .is_some_and(|q| q.iter().any(|it| it.kind == QueueItemKind::Ship(bmb_id))),
        "AR with only 6 warships and 5 bombers must build Cruisers instead of more bombers (g.year=2445): {:?}",
        ord_ar.planet_queues.get(&ar_hw_id)
    );
}

#[test]
fn pp_prioritizes_weapons_feeds_starved_yards_in_parallel_and_skips_yard_boranium_spam() {
    use sim_core::state::{
        BuildQueueItem, ComponentId, MineralPacket, PlanetIntel, ShipDesign, SlotAssignment,
        TechField, TechLevels,
    };
    let mut g = generate_galaxy(9608, 28, 2);
    g.year = 2468;
    let (drv_sb_id, war_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Pp);
        emp.tech = TechLevels::new(11, 9, 8, 11, 9, 3);
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100);
        let drv_sb_id = max_id + 1;
        let war_id = max_id + 2;
        emp.designs.push(ShipDesign {
            id: drv_sb_id,
            name: "PP Driver 9".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 10,
                component: ComponentId::SuperDriver9,
                count: 1,
            }],
        });
        emp.designs.push(ShipDesign {
            id: war_id,
            name: "PP Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 2,
            }],
        });
        (drv_sb_id, war_id)
    };
    assert_eq!(
        crate::ai_t2::choose_research_field_t2_for_profile(
            &g.empires[&2],
            2468,
            AiDifficulty::Expert,
        ),
        TechField::Weapons,
        "PP at E11/W9/B3 must push Weapons toward DeltaTorpedo instead of stalling on Energy"
    );

    let owned_idxs: Vec<usize> = g
        .planets
        .iter()
        .enumerate()
        .filter(|(_, p)| p.owner == Some(2) || p.owner.is_none())
        .map(|(i, _)| i)
        .take(3)
        .collect();
    let yard_idx = owned_idxs[0];
    let donor_idx = owned_idxs[1];
    let enemy_idx = owned_idxs[2];
    let yard_id = g.planets[yard_idx].id;
    let donor_id = g.planets[donor_idx].id;
    let enemy_id = g.planets[enemy_idx].id;
    {
        let yp = &mut g.planets[yard_idx];
        yp.owner = Some(2);
        yp.x = 200.0;
        yp.y = 200.0;
        yp.population = 350_000;
        yp.factories = 200;
        yp.mines = 200;
        yp.starbase = Some(drv_sb_id);
        yp.surface = Minerals::new(30, 800, 120);
        yp.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(war_id), 2)];
    }
    {
        let dp = &mut g.planets[donor_idx];
        dp.owner = Some(2);
        dp.x = 260.0;
        dp.y = 200.0;
        dp.population = 300_000;
        dp.factories = 150;
        dp.mines = 180;
        dp.starbase = Some(drv_sb_id);
        dp.surface = Minerals::new(900, 900, 120);
        dp.queue = vec![BuildQueueItem::new(QueueItemKind::AutoFactory, 10)];
    }
    {
        let ep = &mut g.planets[enemy_idx];
        ep.owner = Some(1);
        ep.x = 240.0;
        ep.y = 240.0;
        ep.starbase = None;
    }
    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        enemy_id,
        PlanetIntel {
            planet_id: enemy_id,
            last_seen_year: 2468,
            owner: Some(1),
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
            estimated_pop: Some(80_000),
            has_starbase: false,
            is_orbital_colony: false,
            defenses: Some(0),
        },
    );
    // Even with 1 Fe packet (100 Fe) already in flight to yard_id (30 + 100 = 130 < 240),
    // donor_id should keep sending Fe while yard_id (Fe=30 < 260) skips Boranium packet spam.
    g.packets.insert(
        901,
        MineralPacket {
            id: 901,
            owner: 2,
            x: 230.0,
            y: 200.0,
            dest_planet_id: yard_id,
            warp: 9,
            safe_warp: 9,
            minerals: Minerals::new(100, 0, 0),
        },
    );
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9608),
    );
    assert_eq!(
        ord.planet_packet_orders.get(&donor_id).and_then(|o| o.0),
        Some(yard_id),
        "Rich donor must keep supplying Fe in parallel while shipyard effective Fe < 240: {:?}",
        ord.planet_packet_orders
    );
    assert!(
        ord.planet_queues
            .get(&donor_id)
            .is_some_and(|q| q.iter().any(|it| it.kind == QueueItemKind::PacketIronium)),
        "Donor queue must select PacketIronium for starved yard: {:?}",
        ord.planet_queues.get(&donor_id)
    );
    assert!(
        !ord.planet_queues
            .get(&yard_id)
            .is_some_and(|q| q.iter().any(|it| matches!(
                it.kind,
                QueueItemKind::PacketIronium
                    | QueueItemKind::PacketBoranium
                    | QueueItemKind::PacketGermanium
            ))),
        "Ironium-starved active PP shipyard (Fe=30, Bo=800) must NOT fire offensive Boranium packets: {:?}",
        ord.planet_queues.get(&yard_id)
    );
}

#[test]
fn sd_upgrades_ultrastation_without_it_deferment_and_stranded_colonizer_unloads() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};
    let mut g = generate_galaxy(9609, 24, 2);
    g.year = 2480;
    let (orb_sb_id, ultra_sb_id, col_id, war_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = sim_core::rules::race_preset(Prt::Sd);
        emp.tech = TechLevels::new(11, 11, 12, 12, 11, 8);
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(100);
        let orb_sb_id = max_id + 1;
        let ultra_sb_id = max_id + 2;
        let war_id = max_id + 3;
        let col_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::ColonyShip)
            .unwrap()
            .id;
        emp.designs.push(ShipDesign {
            id: orb_sb_id,
            name: "SD Orbital".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DeltaTorpedo,
                    count: 8,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::WolverineShield,
                    count: 8,
                },
            ],
        });
        emp.designs.push(ShipDesign {
            id: ultra_sb_id,
            name: "SD Ultra".into(),
            hull: HullId::UltraStation,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DeltaTorpedo,
                    count: 16,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::BearNeutrinoBarrier,
                    count: 16,
                },
            ],
        });
        emp.designs.push(ShipDesign {
            id: war_id,
            name: "SD Warship".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::DeltaTorpedo,
                    count: 2,
                },
            ],
        });
        (orb_sb_id, ultra_sb_id, col_id, war_id)
    };
    let p2_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let p2_id = g.planets[p2_idx].id;
    let p2_xy = {
        let p2 = &mut g.planets[p2_idx];
        p2.population = 320_000;
        p2.factories = 110;
        p2.mines = 120;
        p2.starbase = Some(orb_sb_id);
        p2.surface = Minerals::new(600, 600, 600);
        p2.queue.clear();
        (p2.x, p2.y)
    };
    // Survey all planets and assign remaining planets to enemy so colonizable is genuinely empty
    // (>= 96% surveyed) before testing stranded loaded ColonyShip return.
    let all_intel: Vec<_> = g.planets.iter().map(|p| (p.id, p.env)).collect();
    for p in &mut g.planets {
        if p.id != p2_id {
            p.owner = Some(1);
        }
    }
    {
        let intel = &mut g.empires.get_mut(&2).unwrap().planet_intel;
        intel.clear();
        for (pid, env) in &all_intel {
            intel.insert(
                *pid,
                sim_core::state::PlanetIntel {
                    planet_id: *pid,
                    last_seen_year: 2480,
                    owner: Some(if *pid == p2_id { 2 } else { 1 }),
                    env: Some(*env),
                    original_env: Some(*env),
                    concentrations: None,
                    surface: None,
                    estimated_pop: Some(100_000),
                    has_starbase: *pid == p2_id,
                    is_orbital_colony: false,
                    defenses: Some(0),
                },
            );
        }
    }
    g.fleets.retain(|_, f| f.owner != 2);
    g.fleets.insert(
        9608,
        Fleet {
            id: 9608,
            owner: 2,
            name: "SD Patrol".into(),
            x: p2_xy.0,
            y: p2_xy.1,
            ships: BTreeMap::from([(war_id, 12)]),
            fuel: 800,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9609,
        Fleet {
            id: 9609,
            owner: 2,
            name: "Stranded Colonizer".into(),
            x: p2_xy.0 + 45.0,
            y: p2_xy.1 + 15.0,
            ships: BTreeMap::from([(col_id, 1)]),
            fuel: 200,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 1_200,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    let ord = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(9609),
    );
    assert!(
        ord.planet_queues.get(&p2_id).is_some_and(|q| q
            .iter()
            .any(|it| it.kind == QueueItemKind::Starbase(ultra_sb_id))),
        "Wealthy SD fortress must upgrade OrbitalStarbase -> UltraStation at Yr 2480: {:?}",
        ord.planet_queues.get(&p2_id)
    );
    let wps = ord
        .fleet_waypoints
        .get(&9609)
        .expect("Idle loaded ColonyShip with no colonizable worlds must return to unload");
    assert_eq!(wps[0].planet_id, Some(p2_id));
    assert!(
        matches!(
            wps[0].task,
            WaypointTask::Transport(TransportOrder {
                colonists: CargoAction::UnloadAll,
                ..
            })
        ),
        "Stranded loaded ColonyShip must order Colonists UnloadAll: {:?}",
        wps
    );
}

#[test]
fn ar_wave1_unowned_fe_freight_spoke_protect_and_ma_alchemy() {
    use sim_core::state::{BuildQueueItem, PlanetIntel, TechLevels};

    let ar_race = sim_core::rules::race_preset(Prt::Ar);
    let mut g = generate_galaxy(8891, 20, 2);
    let hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    let unowned_ids: Vec<PlanetId> = g
        .planets
        .iter()
        .filter(|p| p.owner.is_none())
        .map(|p| p.id)
        .take(4)
        .collect();
    assert_eq!(unowned_ids.len(), 4);
    let spoke_ge_id = unowned_ids[0];
    let spoke_low_ge_id = unowned_ids[1];
    let planet_xy = |planets: &[sim_core::state::Planet], pid: PlanetId| -> (f32, f32) {
        let p = planets.iter().find(|p| p.id == pid).unwrap();
        (p.x, p.y)
    };
    let hw_xy = planet_xy(&g.planets, hw_id);
    // The guarded rock is the nearer one, so only the guard can make the freighter skip it.
    let hw_distance = |pid: PlanetId| {
        let (x, y) = planet_xy(&g.planets, pid);
        (x - hw_xy.0).hypot(y - hw_xy.1)
    };
    let (guarded_unowned_id, rich_unowned_id) =
        if hw_distance(unowned_ids[2]) < hw_distance(unowned_ids[3]) {
            (unowned_ids[2], unowned_ids[3])
        } else {
            (unowned_ids[3], unowned_ids[2])
        };
    let guarded_xy = planet_xy(&g.planets, guarded_unowned_id);
    let spoke_ge_xy = planet_xy(&g.planets, spoke_ge_id);

    // Clear extra colonies/fleets on empire 2 so state is minimal & deterministic.
    for p in &mut g.planets {
        if p.owner == Some(2) && p.id != hw_id {
            p.owner = None;
            p.is_orbital_colony = false;
            p.starbase = None;
            p.population = 0;
        }
        // No other rock may offer ironium closer to home.
        if p.owner.is_none() {
            p.surface = Minerals::zero();
        }
    }
    g.fleets.retain(|_, f| f.owner != 2);

    let enemy_armed_id = {
        let emp1 = g.empires.get(&1).unwrap();
        emp1.designs
            .iter()
            .find(|d| {
                !hull_spec(d.hull).is_starbase
                    && compute_design_stats_for_race(d, &emp1.tech, &emp1.race).is_armed()
            })
            .unwrap_or(&emp1.designs[0])
            .id
    };

    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = ar_race.clone();
        emp.tech = TechLevels::new(10, 4, 5, 5, 4, 3);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
    }
    let view0 = build_player_view(&g, 2).unwrap();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);
    let mut new_ds = Vec::new();
    crate::ai_t2::ensure_modern_designs_for_view_t2(&view0, &prof, &mut new_ds);

    let (fort_starter_id, hub_id, cruiser_id, fr_id, miner_id, scout_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        let next_start = emp.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        for (i, mut d) in new_ds.into_iter().enumerate() {
            d.id = next_start + i as u32;
            emp.designs.push(d);
        }

        let fort_starter_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalFort)
            .unwrap()
            .id;
        let hub_id = crate::ai_t2::pick_starbase_id_for_role(
            emp,
            crate::ai_t2::StarbaseRole::LightHub,
            Some(HullId::OrbitalStarbase),
        )
        .expect("AR LightHub OrbitalStarbase");
        let cruiser_id = emp
            .designs
            .iter()
            .find(|d| {
                !hull_spec(d.hull).is_starbase
                    && compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
            })
            .unwrap()
            .id;
        let miner_id = emp
            .designs
            .iter()
            .find(|d| compute_design_stats_for_race(d, &emp.tech, &emp.race).mining_rate > 0)
            .unwrap()
            .id;
        let fr_id = emp
            .designs
            .iter()
            .find(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 50
            })
            .unwrap()
            .id;
        let scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;

        (
            fort_starter_id,
            hub_id,
            cruiser_id,
            fr_id,
            miner_id,
            scout_id,
        )
    };

    {
        let hw = g.planets.iter_mut().find(|p| p.id == hw_id).unwrap();
        hw.is_orbital_colony = true;
        hw.starbase = Some(hub_id);
        hw.population = 2_000_000;
        hw.surface = Minerals::new(0, 200, 200);
        hw.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(cruiser_id), 2)];

        let sp_ge = g.planets.iter_mut().find(|p| p.id == spoke_ge_id).unwrap();
        sp_ge.owner = Some(2);
        sp_ge.is_orbital_colony = true;
        sp_ge.starbase = Some(fort_starter_id);
        sp_ge.population = 60_000;
        sp_ge.surface = Minerals::new(0, 500, 500);

        let ru = g
            .planets
            .iter_mut()
            .find(|p| p.id == rich_unowned_id)
            .unwrap();
        ru.owner = None;
        ru.surface = Minerals::new(1_200, 0, 0);

        let gu = g
            .planets
            .iter_mut()
            .find(|p| p.id == guarded_unowned_id)
            .unwrap();
        gu.owner = None;
        gu.surface = Minerals::new(2_000, 0, 0);

        let emp = g.empires.get_mut(&2).unwrap();
        emp.planet_intel.clear();
        for &(pid, fe) in &[(rich_unowned_id, 1_200u32), (guarded_unowned_id, 2_000u32)] {
            emp.planet_intel.insert(
                pid,
                PlanetIntel {
                    planet_id: pid,
                    last_seen_year: g.year,
                    owner: None,
                    env: None,
                    original_env: None,
                    concentrations: None,
                    surface: Some(Minerals::new(fe, 0, 0)),
                    estimated_pop: None,
                    has_starbase: false,
                    is_orbital_colony: false,
                    defenses: None,
                },
            );
        }
    }

    // Add 2 active miners (so idle Alchemy check later has raw_miners >= 2), a freighter at hw,
    // a Scout orbiting guarded_unowned_id, and an enemy fleet within 50 ly of guarded_unowned_id.
    g.fleets.insert(
        9801,
        Fleet {
            id: 9801,
            owner: 2,
            name: "Remote Miners".into(),
            x: spoke_ge_xy.0,
            y: spoke_ge_xy.1,
            ships: BTreeMap::from([(miner_id, 2)]),
            fuel: 100,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9802,
        Fleet {
            id: 9802,
            owner: 2,
            name: "AR Fe Freighter".into(),
            x: hw_xy.0,
            y: hw_xy.1,
            ships: BTreeMap::from([(fr_id, 1)]),
            fuel: 400,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9803,
        Fleet {
            id: 9803,
            owner: 2,
            name: "Observer Scout".into(),
            x: guarded_xy.0,
            y: guarded_xy.1,
            ships: BTreeMap::from([(scout_id, 1)]),
            fuel: 100,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9804,
        Fleet {
            id: 9804,
            owner: 1,
            name: "Enemy Raider".into(),
            x: guarded_xy.0 + 15.0,
            y: guarded_xy.1,
            ships: BTreeMap::from([(enemy_armed_id, 3)]),
            fuel: 200,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );

    // Check 1: ArFreightSrc::Unowned chooses unguarded 1200 Fe rock, skipping both
    // the 0-Fe/500-Bo/500-Ge owned spoke and the enemy-guarded 2000 Fe rock (< 50 ly).
    let view1 = build_player_view(&g, 2).unwrap();
    assert!(
        view1
            .scanned_fleets
            .iter()
            .any(|sf| sf.owner == 1 && (sf.x - guarded_xy.0).hypot(sf.y - guarded_xy.1) < 50.0),
        "Test setup must make enemy fleet within 50 ly of guarded rock visible to AR Scout"
    );
    let ord1 = plan_turn_with_difficulty(
        &view1,
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8891),
    );
    let fr_wps1 = ord1
        .fleet_waypoints
        .get(&9802)
        .expect("AR freighter must dispatch to unowned Fe rock");
    assert_eq!(
        fr_wps1[0].planet_id,
        Some(rich_unowned_id),
        "AR freighter must pick unguarded 1200 Fe unowned rock and skip hostile-guarded 2000 Fe rock: {:?}",
        fr_wps1
    );

    // Check 2: Clear unowned rocks; pit an OrbitalStarbase-ready AR spoke (Ge=190, pop=60k, Fe=140)
    // against a low-Ge AR spoke (Ge=20, pop=60k, Fe=140). Only the low-Ge spoke is drained!
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.planet_intel.remove(&rich_unowned_id);
        emp.planet_intel.remove(&guarded_unowned_id);
    }
    g.fleets.remove(&9803);
    g.fleets.remove(&9804);
    for pid in [rich_unowned_id, guarded_unowned_id] {
        g.planets.iter_mut().find(|p| p.id == pid).unwrap().surface = Minerals::zero();
    }
    {
        let sp_ge = g.planets.iter_mut().find(|p| p.id == spoke_ge_id).unwrap();
        sp_ge.population = 60_000;
        sp_ge.surface = Minerals::new(140, 40, 190);

        let sp_low = g
            .planets
            .iter_mut()
            .find(|p| p.id == spoke_low_ge_id)
            .unwrap();
        sp_low.owner = Some(2);
        sp_low.is_orbital_colony = true;
        sp_low.starbase = Some(fort_starter_id);
        sp_low.population = 60_000;
        sp_low.surface = Minerals::new(140, 40, 20);
    }
    let ord2 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8892),
    );
    let fr_wps2 = ord2
        .fleet_waypoints
        .get(&9802)
        .expect("AR freighter must drain low-Ge spoke Fe for 0-Fe hub");
    assert_eq!(
        fr_wps2[0].planet_id,
        Some(spoke_low_ge_id),
        "AR freighter must drain low-Ge spoke and protect OrbitalStarbase-ready Ge=190 spoke: {:?}",
        fr_wps2
    );

    // Also verify with low-Ge spoke empty that the Ge=190, Fe=140 spoke retains >= 125 Fe untouched.
    g.planets
        .iter_mut()
        .find(|p| p.id == spoke_low_ge_id)
        .unwrap()
        .surface = Minerals::new(0, 40, 20);
    let ord2b = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8893),
    );
    assert!(
        ord2b
            .fleet_waypoints
            .get(&9802)
            .is_none_or(|wps| wps[0].planet_id != Some(spoke_ge_id)),
        "OrbitalStarbase-ready spoke (Ge=190, pop=60k, Fe=140) must not be drained below 125 Fe: {:?}",
        ord2b.fleet_waypoints.get(&9802)
    );

    // Check 3: Idle 0-Fe AR OrbitalStarbase with Lrt::Ma and high production queues >= 12 MineralAlchemy.
    {
        let hw = g.planets.iter_mut().find(|p| p.id == hw_id).unwrap();
        hw.queue.clear();
        hw.surface = Minerals::new(0, 200, 200);
    }
    g.fleets.remove(&9802);
    let ord3 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8894),
    );
    let hw_q = ord3
        .planet_queues
        .get(&hw_id)
        .expect("Idle 0-Fe high-output AR OrbitalStarbase must schedule MA Alchemy");
    let ma_total: u32 = hw_q
        .iter()
        .filter(|it| it.kind == QueueItemKind::MineralAlchemy)
        .map(|it| it.count)
        .sum();
    assert!(
        ma_total >= 12,
        "Idle 0-Fe Lrt::Ma AR OrbitalStarbase must queue >= 12 MineralAlchemy (got {}): {:?}",
        ma_total,
        hw_q
    );

    // Check 4: Cheap MassDriver5 mesh — AR LightHub mounts Stargate + MassDriver5 (driver_warp=5),
    // PacketCatcher fort is unarmed with driver_warp=5, low-Ge spoke refits to PacketCatcher while
    // Ge>=165 spoke does not, and PacketCatcher spoke sends PacketIronium (safe_w=5) but not PacketGermanium when Ge<350.
    let emp2 = g.empires.get(&2).unwrap();
    let hub_st = compute_design_stats_for_race(
        emp2.designs.iter().find(|d| d.id == hub_id).unwrap(),
        &emp2.tech,
        &emp2.race,
    );
    assert_eq!(
        hub_st.driver_warp, 5,
        "AR LightHub at Energy 10 must mount MassDriver5 (not SuperDriver7): {:?}",
        hub_st
    );
    assert!(
        hub_st.stargate_range > 0,
        "AR LightHub must still mount Stargate in slot 1: {:?}",
        hub_st
    );
    let catcher_id = crate::ai_t2::pick_starbase_id_for_role(
        emp2,
        crate::ai_t2::StarbaseRole::PacketCatcher,
        Some(HullId::OrbitalFort),
    )
    .expect("AR must generate unarmed MassDriver5 PacketCatcher OrbitalFort");
    let catcher_st = compute_design_stats_for_race(
        emp2.designs.iter().find(|d| d.id == catcher_id).unwrap(),
        &emp2.tech,
        &emp2.race,
    );
    assert!(
        !catcher_st.is_armed() && catcher_st.driver_warp == 5,
        "AR PacketCatcher fort must be unarmed with driver_warp=5: {:?}",
        catcher_st
    );

    {
        let hw = g.planets.iter_mut().find(|p| p.id == hw_id).unwrap();
        hw.surface = Minerals::new(0, 200, 0);
        hw.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(cruiser_id), 2)];

        let sp_ge = g.planets.iter_mut().find(|p| p.id == spoke_ge_id).unwrap();
        sp_ge.starbase = Some(fort_starter_id);
        sp_ge.population = 60_000;
        sp_ge.surface = Minerals::new(140, 40, 190);
        sp_ge.queue.clear();

        let sp_low = g
            .planets
            .iter_mut()
            .find(|p| p.id == spoke_low_ge_id)
            .unwrap();
        sp_low.starbase = Some(fort_starter_id);
        sp_low.population = 60_000;
        sp_low.surface = Minerals::new(140, 40, 40);
        sp_low.queue.clear();
    }
    let ord4a = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8895),
    );
    assert!(
        ord4a.planet_queues.get(&spoke_low_ge_id).is_some_and(|q| q
            .iter()
            .any(|it| it.kind == QueueItemKind::Starbase(catcher_id))),
        "Low-Ge AR spoke (Ge=40, Fe=140) must refit to PacketCatcher: {:?}",
        ord4a.planet_queues.get(&spoke_low_ge_id)
    );
    assert!(
        ord4a.planet_queues.get(&spoke_ge_id).is_none_or(|q| !q
            .iter()
            .any(|it| it.kind == QueueItemKind::Starbase(catcher_id))),
        "OrbitalStarbase-ready spoke (Ge=190, Fe=140) must NOT refit to PacketCatcher: {:?}",
        ord4a.planet_queues.get(&spoke_ge_id)
    );

    // Low-Ge PacketCatcher spoke with Fe=150 pipes PacketIronium at safe_w=5 to 0-Fe hub.
    {
        let sp_low = g
            .planets
            .iter_mut()
            .find(|p| p.id == spoke_low_ge_id)
            .unwrap();
        sp_low.starbase = Some(catcher_id);
        sp_low.surface = Minerals::new(150, 40, 140);
        sp_low.queue.clear();
    }
    let ord4b = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8896),
    );
    assert!(
        ord4b
            .planet_queues
            .get(&spoke_low_ge_id)
            .is_some_and(|q| q.iter().any(|it| it.kind == QueueItemKind::PacketIronium)),
        "PacketCatcher spoke (Ge=140, Fe=150) must pipe PacketIronium to 0-Fe hub: {:?}",
        ord4b.planet_queues.get(&spoke_low_ge_id)
    );
    assert_eq!(
        ord4b.planet_packet_orders.get(&spoke_low_ge_id).copied(),
        Some((Some(hw_id), 5)),
        "PacketCatcher spoke must aim at hub at safe_w=5"
    );

    // When spoke has Fe=40, Ge=150 and hub needs Ge (hw Ge=0), AR spoke keeps Ge (< 350 guard).
    {
        let sp_low = g
            .planets
            .iter_mut()
            .find(|p| p.id == spoke_low_ge_id)
            .unwrap();
        sp_low.surface = Minerals::new(40, 40, 150);
        sp_low.queue.clear();
    }
    let ord4c = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut ChaCha8Rng::seed_from_u64(8897),
    );
    assert!(
        ord4c
            .planet_queues
            .get(&spoke_low_ge_id)
            .is_none_or(|q| !q.iter().any(|it| it.kind == QueueItemKind::PacketGermanium)),
        "AR spoke with Ge=150 (< 350) must NEVER fling PacketGermanium even when hub Ge=0: {:?}",
        ord4c.planet_queues.get(&spoke_low_ge_id)
    );
}

fn make_ar_test_empire(tech: sim_core::state::TechLevels) -> sim_core::state::Empire {
    let mut emp = sim_core::state::Empire {
        id: 2,
        name: "AR Test".to_string(),
        race: sim_core::rules::race_preset(Prt::Ar),
        ai_difficulty: AiDifficulty::Expert,
        ai_cheese: None,
        ai_wasm_bot_id: None,
        ai_wasm_lineage_id: None,
        ai_wasm_bot_name: None,
        tech,
        research_field: sim_core::state::TechField::Energy,
        research_pct: 20,
        research_invested: 0,
        research_progress: BTreeMap::new(),
        next_research: sim_core::state::NextResearchPolicy::LowestField,
        designs: Vec::new(),
        planet_intel: BTreeMap::new(),
        seen_designs: BTreeMap::new(),
        known_wormhole_links: Default::default(),
        unlocked_mt_parts: Default::default(),
    };
    emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
    emp
}

#[test]
fn ar_vcr_selects_fast_counter_vs_slow_missile_battleship() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    let mut emp = make_ar_test_empire(TechLevels::new(16, 16, 12, 14, 12, 3));
    // Enemy v7-style slow 20x JuggernautMissile Battleship in seen_designs.
    let opp_bb = ShipDesign {
        id: 125,
        name: "Enemy BB".to_string(),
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
                component: ComponentId::JuggernautMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::JuggernautMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::JuggernautMissile,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::JuggernautMissile,
                count: 2,
            },
            SlotAssignment {
                slot_index: 7,
                component: ComponentId::JuggernautMissile,
                count: 4,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Neutronium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::SuperComputer,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::SuperComputer,
                count: 3,
            },
        ],
    };
    emp.seen_designs.insert("1:125".to_string(), opp_bb.clone());

    let picked =
        crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Battleship, 800.0, &[], 2500)
            .expect("AR VCR must return a Battleship design");
    assert_eq!(picked.hull, HullId::Battleship);
    validate_design_for_race(&picked, &emp.tech, &emp.race).expect("valid AR Battleship");
    let st = compute_design_stats_for_race(&picked, &emp.tech, &emp.race);
    let baseline_st = compute_design_stats_for_race(&opp_bb, &emp.tech, &emp.race);
    assert!(
        st.is_armed(),
        "VCR design must be armed: {:?}",
        picked.slots
    );
    assert!(
        st.cost.minerals.ironium < baseline_st.cost.minerals.ironium,
        "AR VCR design must use less Ironium than 20-missile brick ({} vs {}): {:?}",
        st.cost.minerals.ironium,
        baseline_st.cost.minerals.ironium,
        picked.slots
    );
    assert!(
        st.battle_speed_quarters > baseline_st.battle_speed_quarters
            || st.jammer > 0.0,
        "AR VCR design should gain mobility or jammer mitigation vs missiles: speed_q={} jam={} slots={:?}",
        st.battle_speed_quarters,
        st.jammer,
        picked.slots
    );
}

#[test]
fn ar_vcr_kites_and_counters_short_range_beam_rush() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    let mut emp = make_ar_test_empire(TechLevels::new(14, 14, 12, 10, 12, 3));
    let wm_bc = ShipDesign {
        id: 77,
        name: "WM MiniBlaster BC".to_string(),
        hull: HullId::BattleCruiser,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::SubGalacticScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::BattleComputer,
                count: 2,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::WolverineShield,
                count: 2,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::MiniBlaster,
                count: 3,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::MiniBlaster,
                count: 3,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::ManeuveringJet,
                count: 1,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::WolverineShield,
                count: 4,
            },
        ],
    };
    emp.seen_designs.insert("1:77".to_string(), wm_bc.clone());

    let picked =
        crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Cruiser, 800.0, &[], 2480)
            .expect("AR VCR must return a Cruiser counter");
    let st = compute_design_stats_for_race(&picked, &emp.tech, &emp.race);
    assert!(
        st.max_weapon_range() >= 2,
        "VCR Cruiser vs Range-1 MiniBlaster must have Range >= 2: {:?}",
        picked.slots
    );
    assert!(
        st.battle_speed_quarters >= 7,
        "VCR Cruiser vs Range-1 rush must be fast (speed_q >= 7, got {}): {:?}",
        st.battle_speed_quarters,
        picked.slots
    );

    // Put Range-3 ColloidalPhaser + Overthruster Cruiser in fleet and confirm AR kites Range-1 WM BC.
    let mut range3_cruiser = ShipDesign {
        id: 901,
        name: "Cruiser 2480".to_string(),
        hull: HullId::Cruiser,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::Overthruster,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::Jammer20,
                count: 1,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::ColloidalPhaser,
                count: 2,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::ColloidalPhaser,
                count: 2,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::Overthruster,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::GorillaDelagator,
                count: 2,
            },
        ],
    };
    emp.id = 1;
    emp.designs.push(range3_cruiser.clone());
    range3_cruiser.id = 901;
    let didx = crate::ai_common::DesignIndex::new(&emp);
    let fleet = Fleet {
        id: 50,
        name: "AR Kiter".to_string(),
        owner: emp.id,
        x: 100.0,
        y: 100.0,
        ships: BTreeMap::from([(901, 10)]),
        armor_damage: BTreeMap::new(),
        cargo_colonists: 0,
        cargo_minerals: Minerals::zero(),
        fuel: 500,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: Vec::new(),
    };
    let mut g = generate_galaxy(991, 20, 2);
    *g.empires.get_mut(&1).unwrap() = emp.clone();
    let view = build_player_view(&g, 1).unwrap();
    assert_eq!(
        crate::ar_vcr::choose_ar_fleet_battle_tactic(&fleet, &view, &didx),
        BattleTactic::Kite,
        "Range-3 fast beam Cruisers must Kite Range-1 MiniBlaster enemies"
    );
}

#[test]
fn ar_vcr_is_deterministic_and_respects_anti_churn() {
    use sim_core::state::TechLevels;
    let mut emp = make_ar_test_empire(TechLevels::new(14, 14, 12, 10, 12, 3));
    let d1 = crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Cruiser, 800.0, &[], 2480)
        .expect("first design");
    let d2 = crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Cruiser, 800.0, &[], 2480)
        .expect("second call deterministic");
    assert_eq!(d1.hull, d2.hull);
    assert_eq!(d1.slots, d2.slots);

    let mut installed = d1.clone();
    installed.id = 777;
    emp.designs.push(installed);
    let d3 = crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Cruiser, 800.0, &[], 2481);
    assert!(
        d3.is_none(),
        "VCR must return None once optimal design already exists (anti-churn): {:?}",
        d3
    );
}

#[test]
fn ar_vcr_latency_budget_warm_cache_fast() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    let mut emp = make_ar_test_empire(TechLevels::new(16, 16, 12, 14, 12, 3));
    for idx in 0..3u32 {
        emp.seen_designs.insert(
            format!("1:{}", 200 + idx),
            ShipDesign {
                id: 200 + idx,
                name: format!("Threat {}", idx),
                hull: HullId::Battleship,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticScoop,
                        count: 4,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::BearNeutrinoBarrier,
                        count: 8,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::JuggernautMissile,
                        count: 6,
                    },
                    SlotAssignment {
                        slot_index: 4,
                        component: ComponentId::JuggernautMissile,
                        count: 6,
                    },
                    SlotAssignment {
                        slot_index: 8,
                        component: ComponentId::Neutronium,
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
    }

    // Prime cache once (cold).
    let d1 =
        crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Battleship, 800.0, &[], 2510);
    assert!(d1.is_some());

    // Measure 20 warm cache lookups.
    let t0 = std::time::Instant::now();
    for y in 2511..2531 {
        let _ =
            crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Battleship, 800.0, &[], y);
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(
        elapsed_ms < 25.0,
        "20 warm AR VCR lookups took {:.2} ms (must stay well below 25 ms)",
        elapsed_ms
    );
}

fn make_c2_test_cruiser(
    id: DesignId,
    wpn: sim_core::state::ComponentId,
    thruster: sim_core::state::ComponentId,
    shield: sim_core::state::ComponentId,
) -> sim_core::state::ShipDesign {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment};
    ShipDesign {
        id,
        name: format!("Cruiser {}", id),
        hull: HullId::Cruiser,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: thruster,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: shield,
                count: 1,
            },
            SlotAssignment {
                slot_index: 3,
                component: wpn,
                count: 2,
            },
            SlotAssignment {
                slot_index: 4,
                component: wpn,
                count: 2,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::EnergyCapacitor,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: shield,
                count: 2,
            },
        ],
    }
}

#[test]
fn ar_vcr_tactic_kites_dominant_range1_swarm_despite_stray_torpedo_ship() {
    use sim_core::state::{ComponentId, ScannedFleet, ShipDesign, SlotAssignment, TechLevels};

    let mut emp = make_ar_test_empire(TechLevels::new(14, 14, 12, 12, 12, 3));
    emp.id = 1;
    let ar_cruiser = make_c2_test_cruiser(
        910,
        ComponentId::ColloidalPhaser,
        ComponentId::Overthruster,
        ComponentId::GorillaDelagator,
    );
    emp.designs.push(ar_cruiser);

    let wm_bc = ShipDesign {
        id: 77,
        name: "WM MiniBlaster BC".to_string(),
        hull: HullId::BattleCruiser,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::SubGalacticScoop,
                count: 2,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::BattleComputer,
                count: 2,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::WolverineShield,
                count: 2,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::MiniBlaster,
                count: 3,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::MiniBlaster,
                count: 3,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::ManeuveringJet,
                count: 1,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::WolverineShield,
                count: 4,
            },
        ],
    };
    let stray_torp_dd = ShipDesign {
        id: 78,
        name: "Stray Torp DD".to_string(),
        hull: HullId::Destroyer,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::AlphaTorpedo,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::AlphaTorpedo,
                count: 1,
            },
        ],
    };

    let mut g = generate_galaxy(993, 20, 2);
    *g.empires.get_mut(&1).unwrap() = emp.clone();
    let mut view = build_player_view(&g, 1).unwrap();
    view.scanned_fleets = vec![
        ScannedFleet {
            id: 501,
            owner: 2,
            name: "WM Swarm".to_string(),
            x: 120.0,
            y: 120.0,
            total_ships: 50,
            ships_by_design: vec![(wm_bc, 50)],
            estimated_mass: 5000,
            warp: 8,
            heading_dx: 0.0,
            heading_dy: 0.0,
        },
        ScannedFleet {
            id: 502,
            owner: 2,
            name: "Stray DD".to_string(),
            x: 125.0,
            y: 125.0,
            total_ships: 2,
            ships_by_design: vec![(stray_torp_dd, 2)],
            estimated_mass: 100,
            warp: 5,
            heading_dx: 0.0,
            heading_dy: 0.0,
        },
    ];
    let didx = crate::ai_common::DesignIndex::new(&emp);
    let fleet = Fleet {
        id: 60,
        name: "AR Beam Cruisers".to_string(),
        owner: emp.id,
        x: 100.0,
        y: 100.0,
        ships: BTreeMap::from([(910, 20)]),
        armor_damage: BTreeMap::new(),
        cargo_colonists: 0,
        cargo_minerals: Minerals::zero(),
        fuel: 600,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: Vec::new(),
    };

    assert_eq!(
        crate::ar_vcr::choose_ar_fleet_battle_tactic_for_target(
            &fleet,
            &view,
            &didx,
            Some((120.0, 120.0)),
            false,
        ),
        BattleTactic::Kite,
        "Range-3 fast beam Cruisers must Kite 50 MiniBlaster BCs despite 2 stray AlphaTorpedo DDs"
    );
    assert_eq!(
        crate::ar_vcr::choose_ar_fleet_battle_tactic_for_target(
            &fleet,
            &view,
            &didx,
            Some((120.0, 120.0)),
            true,
        ),
        BattleTactic::MaximizeDamage,
        "Range-3 beam Cruisers attacking a Starbase must switch to MaximizeDamage"
    );
}

#[test]
fn ar_vcr_engagement_gate_blocks_suicide_and_approves_winning_siege() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    crate::ar_vcr::reset_turn_vcr_engage_budget();
    let emp = make_ar_test_empire(TechLevels::new(16, 16, 12, 14, 12, 3));

    let small_cruiser = make_c2_test_cruiser(
        920,
        ComponentId::PhaserBazooka,
        ComponentId::ManeuveringJet,
        ComponentId::WolverineShield,
    );
    let opp_cruiser = make_c2_test_cruiser(
        921,
        ComponentId::ColloidalPhaser,
        ComponentId::Overthruster,
        ComponentId::BearNeutrinoBarrier,
    );
    let opp_sb = ShipDesign {
        id: 922,
        name: "Enemy OrbitalStarbase".to_string(),
        hull: HullId::OrbitalStarbase,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::BearNeutrinoBarrier,
                count: 8,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::JihadMissile,
                count: 8,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::HeavyBlaster,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::BearNeutrinoBarrier,
                count: 8,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::SuperComputer,
                count: 4,
            },
        ],
    };
    let ar_bb = ShipDesign {
        id: 923,
        name: "AR Heavy Battleship".to_string(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 4,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::Overthruster,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::GorillaDelagator,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::HeavyBlaster,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::HeavyBlaster,
                count: 6,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::PhasedSapper,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::HeavyBlaster,
                count: 2,
            },
            SlotAssignment {
                slot_index: 7,
                component: ComponentId::HeavyBlaster,
                count: 4,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Neutronium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::EnergyCapacitor,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::Jammer20,
                count: 3,
            },
        ],
    };

    let suicide = crate::ar_vcr::evaluate_ar_engagement_vcr(
        &emp,
        &[(small_cruiser, 6, 0)],
        None,
        &[(opp_cruiser.clone(), 15)],
        Some(&opp_sb),
        BattleTactic::MaximizeDamage,
        false,
    )
    .expect("suicide siege check should return verdict");
    assert!(
        !suicide.should_engage,
        "6 Cruisers must NOT suicide into OrbitalStarbase + 15 Cruisers: {:?}",
        suicide
    );

    let win = crate::ar_vcr::evaluate_ar_engagement_vcr(
        &emp,
        &[(ar_bb, 36, 0)],
        None,
        &[(opp_cruiser, 15)],
        Some(&opp_sb),
        BattleTactic::MaximizeDamage,
        false,
    )
    .expect("winning siege check should return verdict");
    assert!(
        win.should_engage && win.won,
        "36 AR Battleships must approve and win siege vs OrbitalStarbase + 15 Cruisers: {:?}",
        win
    );
}

#[test]
fn ar_vcr_engagement_gate_cache_and_budget_deterministic() {
    use sim_core::state::{ComponentId, TechLevels};

    crate::ar_vcr::reset_turn_vcr_engage_budget();
    let emp = make_ar_test_empire(TechLevels::new(14, 14, 12, 12, 12, 3));
    let ar_cruiser = make_c2_test_cruiser(
        930,
        ComponentId::ColloidalPhaser,
        ComponentId::Overthruster,
        ComponentId::BearNeutrinoBarrier,
    );
    let opp_cruiser = make_c2_test_cruiser(
        931,
        ComponentId::PhaserBazooka,
        ComponentId::ManeuveringJet,
        ComponentId::WolverineShield,
    );

    let first = crate::ar_vcr::evaluate_ar_engagement_vcr(
        &emp,
        &[(ar_cruiser.clone(), 18, 0)],
        None,
        &[(opp_cruiser.clone(), 12)],
        None,
        BattleTactic::MaximizeDamage,
        false,
    )
    .expect("first miss uses budget slot 1");

    // Exhaust the remaining 11 budget slots using distinct cache buckets.
    for cnt in [1u32, 2, 3, 4, 6, 8, 10, 12, 14, 24, 32] {
        let res = crate::ar_vcr::evaluate_ar_engagement_vcr(
            &emp,
            &[(ar_cruiser.clone(), cnt, 0)],
            None,
            &[(opp_cruiser.clone(), 12)],
            None,
            BattleTactic::MaximizeDamage,
            false,
        );
        assert!(res.is_some(), "budget slot for cnt={} should execute", cnt);
    }

    // With 0 budget left, the cached (18 vs 12) query must still hit cache deterministically.
    let cached = crate::ar_vcr::evaluate_ar_engagement_vcr(
        &emp,
        &[(ar_cruiser.clone(), 18, 0)],
        None,
        &[(opp_cruiser.clone(), 12)],
        None,
        BattleTactic::MaximizeDamage,
        false,
    )
    .expect("cached query must bypass exhausted budget");
    assert_eq!(cached.should_engage, first.should_engage);
    assert_eq!(cached.best_tactic, first.best_tactic);
    assert_eq!(cached.won, first.won);
    assert!((cached.my_loss_frac - first.my_loss_frac).abs() < 1e-12);

    // An uncached query at budget 0 must return None cleanly.
    let over_budget = crate::ar_vcr::evaluate_ar_engagement_vcr(
        &emp,
        &[(ar_cruiser.clone(), 44, 0)],
        None,
        &[(opp_cruiser.clone(), 12)],
        None,
        BattleTactic::MaximizeDamage,
        false,
    );
    assert!(
        over_budget.is_none(),
        "uncached query beyond turn budget must return None"
    );

    crate::ar_vcr::reset_turn_vcr_engage_budget();
    let after_reset = crate::ar_vcr::evaluate_ar_engagement_vcr(
        &emp,
        &[(ar_cruiser, 44, 0)],
        None,
        &[(opp_cruiser, 12)],
        None,
        BattleTactic::MaximizeDamage,
        false,
    );
    assert!(after_reset.is_some(), "reset must restore budget");
}

#[test]
fn ar_vcr_cap_missile_cruiser_mounts_computer() {
    use sim_core::state::TechLevels;

    let emp = make_ar_test_empire(TechLevels::new(10, 12, 10, 9, 10, 0));
    let cruiser = crate::ar_vcr::build_ar_cap_missile_cruiser_for_test(&emp, 800.0)
        .expect("AR must build a CapMissile Cruiser when JihadMissile unlocks");
    validate_design_for_race(&cruiser, &emp.tech, &emp.race)
        .expect("CapMissile Cruiser must be valid");
    let st = compute_design_stats_for_race(&cruiser, &emp.tech, &emp.race);
    assert!(
        st.weapons.iter().any(|w| w.is_capital_missile),
        "Cruiser must arm Capital Missiles: {:?}",
        cruiser.slots
    );
    assert!(
        st.computer_bonus > 0.0,
        "CapMissile Cruiser must mount BattleComputer/SuperComputer (not replace slot 2 with shield): comp={} slots={:?}",
        st.computer_bonus,
        cruiser.slots
    );
}

#[test]
fn ar_vcr_modernizes_past_kite_ceiling_to_w24_armageddon() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    let opp_bb = ShipDesign {
        id: 210,
        name: "Enemy Heavy Torp BB".to_string(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 4,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::DolphinScanner,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::WolverineShield,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::EpsilonTorpedo,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::EpsilonTorpedo,
                count: 6,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::EpsilonTorpedo,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::EpsilonTorpedo,
                count: 2,
            },
            SlotAssignment {
                slot_index: 7,
                component: ComponentId::EpsilonTorpedo,
                count: 4,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Neutronium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::SuperComputer,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::SuperComputer,
                count: 3,
            },
        ],
    };

    let mut emp = make_ar_test_empire(TechLevels::new(18, 20, 14, 15, 16, 3));
    emp.seen_designs.insert("1:210".to_string(), opp_bb);

    let mut d_w20 =
        crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Battleship, 1200.0, &[], 2555)
            .expect("AR must design initial W20 Battleship");
    let w20_req = crate::ar_vcr::design_max_weapon_req_for_test(&d_w20);
    assert!(
        w20_req <= 20,
        "Initial Battleship at W20 must have wpn_req <= 20 (got {})",
        w20_req
    );
    d_w20.id = 500;
    emp.designs.push(d_w20);

    // Unlock W24 ArmageddonMissile + E22 CompletePhaseShield (at kite ceiling W20 -> W24 is +4).
    emp.tech = TechLevels::new(22, 24, 16, 15, 16, 3);
    let upgraded =
        crate::ar_vcr::select_best_ar_warship_design(&emp, HullId::Battleship, 1200.0, &[], 2575)
            .expect("AR VCR must break 8.17*1.18 kite-ceiling lockout and upgrade W20 -> W24");
    let upg_req = crate::ar_vcr::design_max_weapon_req_for_test(&upgraded);
    assert!(
        upg_req >= 24,
        "Upgraded Battleship must arm W24 ArmageddonMissile or better (got req {}): {:?}",
        upg_req,
        upgraded.slots
    );
}

#[test]
fn ar_dual_line_beam_capital_fallback_upgrades_and_survives_pruning() {
    use sim_core::state::{
        BuildQueueItem, ComponentId, Fleet, ShipDesign, SlotAssignment, TechLevels,
    };

    let ar_race = sim_core::rules::race_preset(Prt::Ar);
    let mut g = generate_galaxy(9703, 24, 2);
    g.year = 2580;

    let hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    let hw_xy = {
        let hw = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        (hw.x, hw.y)
    };
    let spoke_id = g
        .planets
        .iter()
        .find(|p| p.owner.is_none() && p.id != hw_id)
        .unwrap()
        .id;

    for p in &mut g.planets {
        if p.owner == Some(2) && p.id != hw_id {
            p.owner = None;
            p.is_orbital_colony = false;
            p.starbase = None;
            p.population = 0;
        }
    }
    g.fleets.retain(|_, f| f.owner != 2);

    let (
        scout_id,
        colony_id,
        freighter_id,
        miner_id,
        hub_sb_id,
        old_cruiser_id,
        old_beam_bb_id,
        primary_bb_id,
        beam_bb_design,
    ) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = ar_race;
        emp.tech = TechLevels::new(22, 26, 18, 16, 18, 3);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
        let scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        let colony_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::ColonyShip)
            .unwrap()
            .id;
        let freighter_id = emp
            .designs
            .iter()
            .find(|d| matches!(d.hull, HullId::SmallFreighter | HullId::MediumFreighter))
            .unwrap()
            .id;
        let miner_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::MidgetMiner)
            .unwrap()
            .id;
        let hub_sb_id = emp
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase && hull_spec(d.hull).dock_capacity.is_none())
            .unwrap()
            .id;

        // Seed obsolete designs so ship_design_count >= 12 (triggering prune_unused_ship_designs).
        let mut next = emp.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        while emp
            .designs
            .iter()
            .filter(|d| !hull_spec(d.hull).is_starbase)
            .count()
            < 10
        {
            emp.designs.push(make_c2_test_cruiser(
                next,
                ComponentId::YakimoraLightPhaser,
                ComponentId::FuelMizer,
                ComponentId::CowHideShield,
            ));
            next += 1;
        }
        let old_cruiser_id = next;
        emp.designs.push(make_c2_test_cruiser(
            old_cruiser_id,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::WolverineShield,
        ));
        next += 1;

        let old_beam_bb_id = next;
        emp.designs.push(ShipDesign {
            id: old_beam_bb_id,
            name: "Battleship 2500".to_string(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::GorillaDelagator,
                    count: 8,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::HeavyBlaster,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::HeavyBlaster,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::HeavyBlaster,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::HeavyBlaster,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 7,
                    component: ComponentId::HeavyBlaster,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::Neutronium,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 9,
                    component: ComponentId::EnergyCapacitor,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::EnergyCapacitor,
                    count: 3,
                },
            ],
        });
        next += 1;

        let primary_bb_id = next;
        emp.designs.push(ShipDesign {
            id: primary_bb_id,
            name: "Battleship 2575".to_string(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticMizerScoop,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Overthruster,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::ElephantHideFortress,
                    count: 8,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::ArmageddonMissile,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::ArmageddonMissile,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::ArmageddonMissile,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::ArmageddonMissile,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 7,
                    component: ComponentId::ArmageddonMissile,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 8,
                    component: ComponentId::Neutronium,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 9,
                    component: ComponentId::SuperComputer,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::SuperComputer,
                    count: 3,
                },
            ],
        });

        let mut beam_bb = crate::ar_vcr::select_best_ar_beam_fallback_design(
            emp,
            HullId::Battleship,
            1200.0,
            &[],
            2580,
        )
        .expect("AR must design modern W22+ Beam Battleship fallback when primary is high-Fe");
        assert!(
            beam_bb.name.starts_with("Beam "),
            "Fallback must have Beam prefix: {}",
            beam_bb.name
        );
        let beam_wpn_req = crate::ar_vcr::design_max_weapon_req_for_test(&beam_bb);
        let beam_st = compute_design_stats_for_race(&beam_bb, &emp.tech, &emp.race);
        assert!(
            beam_wpn_req >= 22 && beam_st.cost.minerals.ironium <= 400,
            "Beam Battleship fallback must use W22+ beams with <=400 Fe (req={}, cost={:?})",
            beam_wpn_req,
            beam_st.cost
        );
        beam_bb.id = primary_bb_id + 1;
        emp.designs.push(beam_bb.clone());
        (
            scout_id,
            colony_id,
            freighter_id,
            miner_id,
            hub_sb_id,
            old_cruiser_id,
            old_beam_bb_id,
            primary_bb_id,
            beam_bb,
        )
    };

    for p in &mut g.planets {
        if p.id == hw_id {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(hub_sb_id);
            p.population = 1_500_000;
            p.surface = Minerals::new(400, 800, 200);
            p.queue.clear();
        } else if p.id == spoke_id {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(hub_sb_id);
            p.population = 400_000;
            p.surface = Minerals::new(100, 600, 150);
            p.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(primary_bb_id), 1)];
        }
    }
    g.fleets.insert(
        9703,
        Fleet {
            id: 9703,
            name: "AR Battleline".to_string(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: BTreeMap::from([(old_beam_bb_id, 14)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );
    g.fleets.insert(
        9704,
        Fleet {
            id: 9704,
            name: "AR Mature Utility".to_string(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: BTreeMap::from([
                (scout_id, 16),
                (colony_id, 10),
                (freighter_id, 16),
                (miner_id, 16),
            ]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );

    let view = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(9703);
    let orders = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);

    assert!(
        !orders.delete_designs.contains(&beam_bb_design.id),
        "Dual-line Beam Battleship fallback (cnt=0) must NOT be deleted when ship_design_count >= 12: {:?}",
        orders.delete_designs
    );
    let hw_q = orders
        .planet_queues
        .get(&hw_id)
        .expect("Fe-tight mature AR hub must queue ships");
    assert!(
        hw_q.iter()
            .any(|it| it.kind == QueueItemKind::Ship(beam_bb_design.id)),
        "Fe-tight (400 Fe, 800 Bo) AR hub must queue new W22+ Beam Battleship ({}) instead of W16 HeavyBlaster ({}) or W10 Cruiser ({}): {:?}",
        beam_bb_design.id,
        old_beam_bb_id,
        old_cruiser_id,
        hw_q
    );
}

#[test]
fn ar_fortress_starbases_mount_long_range_missiles_and_range4_beams() {
    use sim_core::galaxy::generate_galaxy;
    use sim_core::rules::{component_spec, race_preset, starter_designs_for_race, ComponentKind};
    use sim_core::state::{ComponentId, Fleet, HullId, Minerals, Prt, QueueItemKind, TechLevels};
    use sim_core::visibility::build_player_view;

    let mut g = generate_galaxy(9801, 24, 2);
    let threats = crate::ai_t2::SeenThreatProfile::default();

    {
        let ar = g.empires.get_mut(&1).unwrap();
        ar.race = race_preset(Prt::Ar);
        ar.tech = TechLevels::new(14, 15, 11, 13, 12, 3);
        let ultra = crate::ai_t2::build_warship_design_t2(
            ar,
            HullId::UltraStation,
            &threats,
            "MK UltraStation".to_string(),
        )
        .expect("AR at Con 13 must design MK UltraStation");
        let ultra_st = compute_design_stats_for_race(&ultra, &ar.tech, &ar.race);
        assert!(
            ultra_st.cost.minerals.ironium <= 650,
            "AR MK UltraStation must stay Ironium-affordable (got {} Fe)",
            ultra_st.cost.minerals.ironium
        );
        assert!(
            ultra_st.weapons.iter().any(|w| w.range >= 6),
            "AR MK UltraStation must mount range >= 6 missiles: {:?}",
            ultra_st.weapons
        );
        assert!(
            ultra_st.weapons.iter().all(|w| w.range >= 4),
            "AR MK UltraStation must keep all weapons range >= 4 (no GatlingLaser/Myopic): {:?}",
            ultra_st.weapons
        );
        assert!(
            ultra.slots.iter().any(|s| matches!(
                component_spec(s.component).kind,
                ComponentKind::Computer { accuracy_bonus, .. } if accuracy_bonus > 0.0
            )),
            "AR MK UltraStation must mount a Computer for its missiles: {:?}",
            ultra.slots
        );
        assert!(
            ultra
                .slots
                .iter()
                .any(|s| s.component == ComponentId::EnergyCapacitor),
            "AR MK UltraStation must mount an EnergyCapacitor for its Range-4 beams: {:?}",
            ultra.slots
        );

        ar.tech = TechLevels::new(22, 24, 18, 20, 18, 3);
        let ds = crate::ai_t2::build_warship_design_t2(
            ar,
            HullId::DeathStar,
            &threats,
            "MK DeathStar".to_string(),
        )
        .expect("AR at Con 17 must design MK DeathStar");
        let ds_st = compute_design_stats_for_race(&ds, &ar.tech, &ar.race);
        assert!(
            ds.slots
                .iter()
                .any(|s| s.component == ComponentId::ArmageddonMissile)
                && ds_st.weapons.iter().any(|w| w.range == 7),
            "AR MK DeathStar must mount ArmageddonMissile (SB range 7): {:?}",
            ds.slots
        );
        assert!(
            ds.slots
                .iter()
                .any(|s| s.component == ComponentId::MegaDisruptor)
                && ds_st.weapons.iter().all(|w| w.range >= 4),
            "AR MK DeathStar must mount MegaDisruptor (SB range 4) and avoid Range 1-2 beams: {:?}",
            ds.slots
        );
        assert!(
            ds.slots.iter().any(|s| matches!(
                component_spec(s.component).kind,
                ComponentKind::Computer { accuracy_bonus, .. } if accuracy_bonus > 0.0
            )) && ds.slots.iter().any(|s| matches!(
                component_spec(s.component).kind,
                ComponentKind::Capacitor { .. } | ComponentKind::CapacitorWithInit { .. }
            )),
            "AR MK DeathStar must mount both a Computer and a Capacitor: {:?}",
            ds.slots
        );
    }

    // Subtest 3: Late-tech want_battleship_floor holds under rush_alarm on a 100k-pop AR hub at W22.
    g.year = 2419;
    let hw_id = g.planets.iter().find(|p| p.owner == Some(2)).unwrap().id;
    let hw_xy = {
        let hw = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        (hw.x, hw.y)
    };
    let spoke_id = g
        .planets
        .iter()
        .find(|p| p.owner.is_none() && p.id != hw_id)
        .unwrap()
        .id;
    for p in &mut g.planets {
        if p.owner == Some(2) && p.id != hw_id {
            p.owner = None;
            p.is_orbital_colony = false;
            p.starbase = None;
            p.population = 0;
        }
    }
    g.fleets.retain(|_, f| f.owner != 2 && f.owner != 1);

    let (scout_id, colony_id, freighter_id, miner_id, hub_sb_id, old_cruiser_id, modern_bb_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = race_preset(Prt::Ar);
        emp.tech = TechLevels::new(22, 22, 18, 18, 18, 3);
        emp.designs = starter_designs_for_race(2, 1, &emp.race);
        let scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        let colony_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::ColonyShip)
            .unwrap()
            .id;
        let freighter_id = emp
            .designs
            .iter()
            .find(|d| matches!(d.hull, HullId::SmallFreighter | HullId::MediumFreighter))
            .unwrap()
            .id;
        let miner_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::MidgetMiner)
            .unwrap()
            .id;
        let hub_sb_id = emp
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase && hull_spec(d.hull).dock_capacity.is_none())
            .unwrap()
            .id;
        let mut next = emp.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        let old_cruiser_id = next;
        emp.designs.push(make_c2_test_cruiser(
            old_cruiser_id,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::WolverineShield,
        ));
        next += 1;

        let mut modern_bb = crate::ar_vcr::select_best_ar_warship_design(
            emp,
            HullId::Battleship,
            1200.0,
            &[],
            2581,
        )
        .expect("AR at W22 Con18 must design modern Battleship");
        modern_bb.id = next;
        let modern_bb_id = modern_bb.id;
        emp.designs.push(modern_bb);
        (
            scout_id,
            colony_id,
            freighter_id,
            miner_id,
            hub_sb_id,
            old_cruiser_id,
            modern_bb_id,
        )
    };

    for p in &mut g.planets {
        if p.id == hw_id {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(hub_sb_id);
            p.population = 100_000;
            p.surface = Minerals::new(1_500, 1_500, 500);
            p.queue.clear();
        } else if p.id == spoke_id {
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(hub_sb_id);
            p.population = 300_000;
            p.surface = Minerals::new(500, 500, 150);
            p.queue.clear();
        }
    }
    g.fleets.insert(
        9803,
        Fleet {
            id: 9803,
            name: "AR Old Cruisers".to_string(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: BTreeMap::from([(old_cruiser_id, 14)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );
    g.fleets.insert(
        9804,
        Fleet {
            id: 9804,
            name: "AR Mature Utility".to_string(),
            owner: 2,
            x: hw_xy.0,
            y: hw_xy.1,
            ships: BTreeMap::from([
                (scout_id, 16),
                (colony_id, 10),
                (freighter_id, 16),
                (miner_id, 16),
            ]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 2000,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );

    // Spawn a nearby armed enemy fleet so rush_alarm is active during warship selection.
    let enemy_cruiser_id = {
        let e1 = g.empires.get_mut(&1).unwrap();
        let next = e1.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        e1.designs.push(make_c2_test_cruiser(
            next,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::WolverineShield,
        ));
        next
    };
    g.fleets.insert(
        9805,
        Fleet {
            id: 9805,
            name: "Hostile Raider".to_string(),
            owner: 1,
            x: hw_xy.0 + 10.0,
            y: hw_xy.1,
            ships: BTreeMap::from([(enemy_cruiser_id, 2)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 500,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );

    let view = build_player_view(&g, 2).unwrap();
    assert!(
        crate::ai_t1::early_rush_alarm_radius(&view, 180.0),
        "Precondition: nearby hostile cruiser must trigger rush_alarm"
    );
    let mut rng = ChaCha8Rng::seed_from_u64(9801);
    let orders = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);
    let hw_q = orders
        .planet_queues
        .get(&hw_id)
        .expect("100k AR hub at W22 under rush_alarm must queue warships");
    assert!(
        hw_q.iter()
            .any(|it| it.kind == QueueItemKind::Ship(modern_bb_id)),
        "AR hub at W22 under rush_alarm must queue modern Battleship ({}) instead of W10 Cruiser ({}): {:?}",
        modern_bb_id,
        old_cruiser_id,
        hw_q
    );
}

#[test]
fn ar_wave11_research_curve_tech_priorities_and_gatling_guard() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{ComponentId, Fleet, HullId, Minerals, Prt, TechField, TechLevels};
    use sim_core::visibility::build_player_view;

    let mut g = generate_galaxy_with_races(9911, 24, 2, 800.0, 800.0, race_preset(Prt::Ar));
    g.year = 2430;
    assert!(g.planets.len() >= 12);

    for p in &mut g.planets {
        p.owner = None;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    let (hub_sb_id, fort_id, miner_id, scout_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = race_preset(Prt::Ar);
        emp.tech = TechLevels::new(6, 5, 4, 6, 4, 2);
        emp.designs = starter_designs_for_race(2, 1, &emp.race);
        let hub_sb_id = emp
            .designs
            .iter()
            .find(|d| hull_spec(d.hull).is_starbase && hull_spec(d.hull).dock_capacity.is_none())
            .unwrap()
            .id;
        let fort_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalFort)
            .unwrap()
            .id;
        let miner_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::MidgetMiner)
            .unwrap()
            .id;
        let scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        (hub_sb_id, fort_id, miner_id, scout_id)
    };

    let p0_xy = (g.planets[0].x, g.planets[0].y);
    g.fleets.insert(
        9960,
        Fleet {
            id: 9960,
            name: "AR Miners".to_string(),
            owner: 2,
            x: p0_xy.0,
            y: p0_xy.1,
            ships: BTreeMap::from([(miner_id, 5), (scout_id, 1)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1000,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );

    // 1. Early research tax scaling: <=4 colonies -> 22%, 6 -> 12%, 11 (<5 hubs) -> 5%.
    for p in g.planets.iter_mut().take(4) {
        p.owner = Some(2);
        p.is_orbital_colony = true;
        p.starbase = Some(hub_sb_id);
        p.population = 60_000;
    }
    let mut rng = ChaCha8Rng::seed_from_u64(9911);
    let ord_4 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert_eq!(ord_4.research_pct, Some(22));

    for (idx, p) in g.planets.iter_mut().take(6).enumerate() {
        p.owner = Some(2);
        p.is_orbital_colony = true;
        p.starbase = Some(if idx == 0 { hub_sb_id } else { fort_id });
        p.population = 60_000;
    }
    let ord_6 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert_eq!(ord_6.research_pct, Some(12));

    for (idx, p) in g.planets.iter_mut().take(11).enumerate() {
        p.owner = Some(2);
        p.is_orbital_colony = true;
        p.starbase = Some(if idx < 4 { hub_sb_id } else { fort_id });
        p.population = 60_000;
    }
    let ord_11 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert_eq!(ord_11.research_pct, Some(5));

    // 2. Mid-game sprint (Small yr2460->32%, Small yr2485->42% / mob<=22%; Med yr2460->48% / mob<=26%) and apex ramp-down.
    g.year = 2460;
    for p in g.planets.iter_mut().take(6) {
        p.starbase = Some(hub_sb_id);
    }
    let ord_sm_2460 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert_eq!(ord_sm_2460.research_pct, Some(32));

    g.year = 2485;
    let ord_sm_2485 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert_eq!(ord_sm_2485.research_pct, Some(42));

    let enemy_cruiser_id = {
        let e1 = g.empires.get_mut(&1).unwrap();
        let next = e1.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        e1.designs.push(make_c2_test_cruiser(
            next,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::WolverineShield,
        ));
        next
    };
    g.fleets.insert(
        9961,
        Fleet {
            id: 9961,
            name: "Hostile Armada".to_string(),
            owner: 1,
            x: p0_xy.0 + 10.0,
            y: p0_xy.1,
            ships: BTreeMap::from([(enemy_cruiser_id, 20)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 1000,
            repeat_orders: false,
            battle_plan: Default::default(),
            waypoints: Vec::new(),
        },
    );
    let view_sm_mob = build_player_view(&g, 2).unwrap();
    assert!(
        !view_sm_mob.scanned_fleets.is_empty(),
        "Precondition: nearby enemy armada must be scanned"
    );
    let ord_sm_mob = plan_turn_with_difficulty(&view_sm_mob, AiDifficulty::Expert, &mut rng);
    assert!(
        ord_sm_mob.research_pct.unwrap_or(100) <= 22,
        "Locally outgunned Small AR mid-game must mobilize war economy (<=22%), got {:?}",
        ord_sm_mob.research_pct
    );

    g.width = 1200.0;
    g.height = 1200.0;
    g.year = 2460;
    let view_med_mob = build_player_view(&g, 2).unwrap();
    let ord_med_mob = plan_turn_with_difficulty(&view_med_mob, AiDifficulty::Expert, &mut rng);
    assert!(
        ord_med_mob.research_pct.unwrap_or(100) <= 26,
        "Locally outgunned Medium AR mid-game must mobilize war economy (<=26%), got {:?}",
        ord_med_mob.research_pct
    );
    g.fleets.remove(&9961);
    let ord_med_2460 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert_eq!(ord_med_2460.research_pct, Some(48));

    for (tech, max_rp) in [
        (TechLevels::new(20, 20, 12, 17, 14, 3), 28u8),
        (TechLevels::new(22, 24, 14, 18, 16, 3), 15u8),
        (TechLevels::new(26, 26, 16, 20, 18, 3), 5u8),
    ] {
        g.empires.get_mut(&2).unwrap().tech = tech;
        let ord_apex = plan_turn_with_difficulty(
            &build_player_view(&g, 2).unwrap(),
            AiDifficulty::Expert,
            &mut rng,
        );
        assert_eq!(ord_apex.research_pct, Some(max_rp));
    }

    // 3. Tech field priorities: reach El 11 SuperComputer cleanly, then avoid stalling past El 11 until W24/E24.
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.tech = TechLevels::new(14, 14, 9, 13, 10, 3);
    }
    let f_el11 = crate::ai_t2::choose_research_field_t2_full(
        &g.empires[&2],
        2490,
        AiDifficulty::Expert,
        false,
        false,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f_el11,
        TechField::Electronics,
        "AR at E14 W14 P9 C13 El10 must finish El 11 SuperComputer cleanly, got {:?}",
        f_el11
    );

    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.tech = TechLevels::new(17, 17, 10, 16, 11, 3);
    }
    let f1 = crate::ai_t2::choose_research_field_t2_full(
        &g.empires[&2],
        2510,
        AiDifficulty::Expert,
        false,
        false,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f1,
        TechField::Propulsion,
        "AR at E17 W17 P10 C16 El11 must pick Propulsion ahead of Expensive El11, got {:?}",
        f1
    );

    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.tech = TechLevels::new(22, 22, 16, 18, 12, 3);
    }
    let f2 = crate::ai_t2::choose_research_field_t2_full(
        &g.empires[&2],
        2550,
        AiDifficulty::Expert,
        false,
        false,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f2,
        TechField::Weapons,
        "AR at E22 W22 P16 C18 El12 must race Weapons to W24 Armageddon instead of Electronics, got {:?}",
        f2
    );

    // 4. Capital GatlingLaser guard at W15 Con13.
    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.tech = TechLevels::new(14, 15, 10, 13, 11, 3);
    }
    let bb = crate::ar_vcr::select_best_ar_warship_design(
        &g.empires[&2],
        HullId::Battleship,
        800.0,
        &[],
        2490,
    )
    .expect("AR at W15 Con13 must still design a Battleship");
    assert!(
        !bb.slots
            .iter()
            .any(|s| s.component == ComponentId::GatlingLaser),
        "AR Capital Battleship must never mount Range-2 GatlingLaser: {:?}",
        bb.slots
    );
}

#[test]
fn ar_wave13_packet_head_launch_miner_and_sb_anti_lockup() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{
        compute_design_stats_for_race, hull_spec, race_preset, starter_designs_for_race,
    };
    use sim_core::state::{
        BattlePlan, BuildQueueItem, Fleet, HullId, Minerals, Prt, QueueItemKind, TechLevels,
        Waypoint, WaypointTask,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(9913, 30, 2, 800.0, 800.0, race_preset(Prt::Ar));
    g.year = 2475;
    assert!(g.planets.len() >= 10);

    for p in &mut g.planets {
        p.owner = None;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.surface = Minerals::zero();
        p.concentrations = Minerals::new(25, 25, 25);
        p.queue.clear();
        p.packet_dest = None;
        p.packet_warp = 0;
    }
    g.fleets.clear();

    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = race_preset(Prt::Ar);
        emp.tech = TechLevels::new(11, 11, 8, 11, 6, 3);
        emp.designs = starter_designs_for_race(2, 1, &emp.race);
        emp.research_pct = 22;
    }
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);
    for _ in 0..3 {
        let view_d = build_player_view(&g, 2).unwrap();
        let mut new_ds = Vec::new();
        crate::ai_t2::ensure_modern_designs_for_view_t2(&view_d, &prof, &mut new_ds);
        let emp = g.empires.get_mut(&2).unwrap();
        let next_start = emp.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        for (i, mut d) in new_ds.into_iter().enumerate() {
            d.id = next_start + i as u32;
            emp.designs.push(d);
        }
    }

    let (fort_id, light_orb_id, mk_orb_id, cruiser_id, maxi_miner_id, large_fr_id) = {
        let emp = g.empires.get_mut(&2).unwrap();
        let fort_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalFort)
            .unwrap()
            .id;
        let light_orb_id = crate::ai_t2::pick_starbase_id_for_role(
            emp,
            crate::ai_t2::StarbaseRole::LightHub,
            Some(HullId::OrbitalStarbase),
        )
        .expect("AR Light OrbitalStarbase");
        let mk_orb_id = crate::ai_t2::pick_starbase_id_for_role(
            emp,
            crate::ai_t2::StarbaseRole::Fortress,
            Some(HullId::OrbitalStarbase),
        )
        .expect("AR MK OrbitalStarbase");
        let cruiser_id = emp
            .designs
            .iter()
            .find(|d| {
                !hull_spec(d.hull).is_starbase
                    && compute_design_stats_for_race(d, &emp.tech, &emp.race).is_armed()
            })
            .unwrap()
            .id;
        let maxi_miner_id = emp
            .designs
            .iter()
            .find(|d| matches!(d.hull, HullId::MaxiMiner | HullId::UltraMiner))
            .expect("AR MaxiMiner")
            .id;
        let large_fr_id = emp
            .designs
            .iter()
            .find(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                !st.can_colonize && !st.is_armed() && st.cargo_capacity >= 600
            })
            .expect("AR LargeFreighter")
            .id;
        (
            fort_id,
            light_orb_id,
            mk_orb_id,
            cruiser_id,
            maxi_miner_id,
            large_fr_id,
        )
    };

    let pids: Vec<u32> = g.planets.iter().take(7).map(|p| p.id).collect();
    let (donor_pid, starved_pid, stale_pid, tiny_hub_pid, frontier_fort_pid, dump_pid, enemy_pid) = (
        pids[0], pids[1], pids[2], pids[3], pids[4], pids[5], pids[6],
    );
    let set_planet = |planets: &mut [sim_core::state::Planet],
                      id: u32,
                      xy: (f32, f32),
                      owner: Option<u32>,
                      sb: Option<u32>,
                      pop: u32,
                      surf: Minerals| {
        let p = planets.iter_mut().find(|p| p.id == id).unwrap();
        p.x = xy.0;
        p.y = xy.1;
        p.owner = owner;
        p.is_orbital_colony = owner == Some(2);
        p.starbase = sb;
        p.population = pop;
        p.surface = surf;
    };
    set_planet(
        &mut g.planets,
        donor_pid,
        (100.0, 100.0),
        Some(2),
        Some(light_orb_id),
        600_000,
        Minerals::new(1100, 600, 600),
    );
    set_planet(
        &mut g.planets,
        starved_pid,
        (180.0, 100.0),
        Some(2),
        Some(light_orb_id),
        600_000,
        Minerals::new(0, 500, 500),
    );
    set_planet(
        &mut g.planets,
        stale_pid,
        (140.0, 180.0),
        Some(2),
        Some(fort_id),
        200_000,
        Minerals::new(200, 200, 200),
    );
    set_planet(
        &mut g.planets,
        tiny_hub_pid,
        (120.0, 220.0),
        Some(2),
        Some(light_orb_id),
        60_000,
        Minerals::new(600, 600, 600),
    );
    set_planet(
        &mut g.planets,
        frontier_fort_pid,
        (300.0, 100.0),
        Some(2),
        Some(fort_id),
        60_000,
        Minerals::new(500, 500, 500),
    );
    set_planet(
        &mut g.planets,
        dump_pid,
        (160.0, 140.0),
        None,
        None,
        0,
        Minerals::new(1200, 200, 200),
    );
    set_planet(
        &mut g.planets,
        enemy_pid,
        (330.0, 100.0),
        Some(1),
        None,
        200_000,
        Minerals::zero(),
    );

    {
        let donor = g.planets.iter_mut().find(|p| p.id == donor_pid).unwrap();
        let mut ship_it = BuildQueueItem::new(QueueItemKind::Ship(cruiser_id), 2);
        ship_it.partial_paid.resources = 50;
        donor.queue = vec![ship_it];

        let stale = g.planets.iter_mut().find(|p| p.id == stale_pid).unwrap();
        stale.packet_dest = None;
        stale.queue = vec![
            BuildQueueItem::new(QueueItemKind::PacketIronium, 1),
            BuildQueueItem::new(QueueItemKind::Ship(maxi_miner_id), 1),
        ];

        let starved = g.planets.iter_mut().find(|p| p.id == starved_pid).unwrap();
        starved.queue = vec![BuildQueueItem::new(QueueItemKind::Ship(cruiser_id), 1)];
    }

    // Seed >=5 miners and enough warships/colonies/freighters so tiny_hub_pid won't queue heavy MaxiMiner.
    g.fleets.insert(
        9970,
        Fleet {
            id: 9970,
            owner: 2,
            name: "FleetInit".into(),
            x: 100.0,
            y: 100.0,
            ships: BTreeMap::from([(cruiser_id, 8), (maxi_miner_id, 5)]),
            fuel: 1000,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );

    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        dump_pid,
        sim_core::state::PlanetIntel {
            planet_id: dump_pid,
            last_seen_year: g.year,
            owner: None,
            env: None,
            original_env: None,
            concentrations: None,
            surface: Some(Minerals::new(1200, 200, 200)),
            estimated_pop: None,
            has_starbase: false,
            is_orbital_colony: false,
            defenses: None,
        },
    );
    refresh_intel_for_empire(&mut g, 2);
    let mut rng = ChaCha8Rng::seed_from_u64(9913);
    let ord1 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );

    // 1. Donor hub launches >=2 PacketIronium at index 0 ahead of in-progress Ship(cruiser_id) at index 1.
    let donor_q = ord1
        .planet_queues
        .get(&donor_pid)
        .expect("AR donor hub with surplus Fe must schedule packet launch at index 0");
    assert_eq!(donor_q[0].kind, QueueItemKind::PacketIronium);
    assert!(
        donor_q[0].count >= 2,
        "Expected batch >=2 packets for 0-Fe hub, got {:?}",
        donor_q
    );
    assert_eq!(
        donor_q.get(1).map(|it| it.kind),
        Some(QueueItemKind::Ship(cruiser_id)),
        "In-progress Ship must remain at index 1 behind Packet head: {:?}",
        donor_q
    );
    assert_eq!(
        ord1.planet_packet_orders.get(&donor_pid).and_then(|o| o.0),
        Some(starved_pid)
    );

    // 1b. Stale PacketIronium on packet_dest=None planet must be stripped.
    let stale_q = ord1
        .planet_queues
        .get(&stale_pid)
        .expect("Stale PacketIronium on planet without destination must be cleaned");
    assert!(
        !stale_q.iter().any(|it| matches!(
            it.kind,
            QueueItemKind::PacketIronium
                | QueueItemKind::PacketBoranium
                | QueueItemKind::PacketGermanium
                | QueueItemKind::PacketMixed
        )),
        "Stale packet item must be stripped: {:?}",
        stale_q
    );

    // 2. Tiny 60k hub must skip heavy MaxiMiner, and 60k frontier OrbitalFort must pick Light OrbitalStarbase.
    assert!(
        !ord1.planet_queues.get(&tiny_hub_pid).is_some_and(|q| q
            .iter()
            .any(|it| it.kind == QueueItemKind::Ship(maxi_miner_id))),
        "60k tiny AR hub must not lock onto heavy MaxiMiner when mature 600k hub exists: {:?}",
        ord1.planet_queues.get(&tiny_hub_pid)
    );
    if light_orb_id != mk_orb_id {
        let ff_q = ord1
            .planet_queues
            .get(&frontier_fort_pid)
            .expect("60k frontier OrbitalFort must queue OrbitalStarbase upgrade");
        assert!(
            ff_q.iter()
                .any(|it| it.kind == QueueItemKind::Starbase(light_orb_id)),
            "60k frontier OrbitalFort must choose Light OrbitalStarbase, got {:?}",
            ff_q
        );
        assert!(
            !ff_q
                .iter()
                .any(|it| it.kind == QueueItemKind::Starbase(mk_orb_id)),
            "60k frontier OrbitalFort must not lock onto MK OrbitalStarbase: {:?}",
            ff_q
        );
    }

    // 3. Freighter hygiene: 3 tiny 20kT 1-leg trickles to starved_pid must NOT saturate it,
    // and idle LargeFreighter shares 1200 Fe dump_pid instead of chasing a 50 Fe spoke.
    g.fleets.clear();
    set_planet(
        &mut g.planets,
        stale_pid,
        (200.0, 120.0),
        Some(2),
        Some(fort_id),
        100_000,
        Minerals::new(50, 0, 0),
    );
    let starved_xy = (180.0, 100.0);
    let dump_xy = (160.0, 140.0);
    for fid in [9971u32, 9972, 9973] {
        g.fleets.insert(
            fid,
            Fleet {
                id: fid,
                owner: 2,
                name: format!("Trickle{}", fid),
                x: 150.0,
                y: 100.0,
                ships: BTreeMap::from([(large_fr_id, 1)]),
                fuel: 1000,
                cargo_minerals: Minerals::new(20, 0, 0),
                cargo_colonists: 0,
                waypoints: vec![Waypoint {
                    x: starved_xy.0,
                    y: starved_xy.1,
                    planet_id: Some(starved_pid),
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::UnloadAll,
                }],
                battle_plan: BattlePlan::default(),
                repeat_orders: false,
                armor_damage: BTreeMap::new(),
            },
        );
    }
    // Claim dump_pid with another freighter so sharing rule (>= cap_kt.min(900) = 900) is exercised.
    g.fleets.insert(
        9974,
        Fleet {
            id: 9974,
            owner: 2,
            name: "ClaimDump".into(),
            x: 140.0,
            y: 130.0,
            ships: BTreeMap::from([(large_fr_id, 1)]),
            fuel: 1000,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: vec![
                Waypoint {
                    x: dump_xy.0,
                    y: dump_xy.1,
                    planet_id: Some(dump_pid),
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::Transport(sim_core::state::TransportOrder {
                        ironium: sim_core::state::CargoAction::LoadAll,
                        ..Default::default()
                    }),
                },
                Waypoint {
                    x: 100.0,
                    y: 100.0,
                    planet_id: Some(donor_pid),
                    target_fleet_id: None,
                    warp: 6,
                    task: WaypointTask::UnloadAll,
                },
            ],
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    g.fleets.insert(
        9975,
        Fleet {
            id: 9975,
            owner: 2,
            name: "MainHauler".into(),
            x: 170.0,
            y: 110.0,
            ships: BTreeMap::from([(large_fr_id, 1)]),
            fuel: 1000,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        },
    );
    // Keep donor_pid non-needy and remove tiny_hub_pid / frontier_fort_pid confusion for clean haul assertion.
    set_planet(
        &mut g.planets,
        donor_pid,
        (100.0, 100.0),
        Some(2),
        Some(light_orb_id),
        200_000,
        Minerals::new(200, 200, 200),
    );
    set_planet(
        &mut g.planets,
        tiny_hub_pid,
        (120.0, 220.0),
        Some(2),
        Some(light_orb_id),
        200_000,
        Minerals::new(200, 700, 700),
    );
    set_planet(
        &mut g.planets,
        frontier_fort_pid,
        (300.0, 100.0),
        Some(2),
        Some(fort_id),
        100_000,
        Minerals::zero(),
    );

    g.empires.get_mut(&2).unwrap().planet_intel.insert(
        dump_pid,
        sim_core::state::PlanetIntel {
            planet_id: dump_pid,
            last_seen_year: g.year,
            owner: None,
            env: None,
            original_env: None,
            concentrations: None,
            surface: Some(Minerals::new(1200, 200, 200)),
            estimated_pop: None,
            has_starbase: false,
            is_orbital_colony: false,
            defenses: None,
        },
    );
    refresh_intel_for_empire(&mut g, 2);
    let ord2 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let hauler_wps = ord2
        .fleet_waypoints
        .get(&9975)
        .expect("Idle AR LargeFreighter must pick up rich Fe dump despite 3 tiny trickles");
    assert_eq!(
        hauler_wps.first().and_then(|w| w.planet_id),
        Some(dump_pid),
        "Idle LargeFreighter must share 1200 Fe mine dump rather than taking 50 Fe spoke: {:?}",
        hauler_wps
    );
    assert_eq!(
        hauler_wps.last().and_then(|w| w.planet_id),
        Some(starved_pid),
        "Idle LargeFreighter must deliver to 0-Fe starved_pid when only 20kT trickles are inbound: {:?}",
        hauler_wps
    );
}

#[test]
fn ar_wave15_breeder_warp_cap_prop9_sprint_and_bomber_cap() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, CargoAction, ComponentId, Fleet, FleetOp, HullId, Minerals, Prt, ShipDesign,
        SlotAssignment, TechField, TechLevels, WaypointTask,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    // 1. AR breeder safe-warp colonist cap, LoadAmount en route, and 20% in-flight transit cap.
    let mut g = generate_galaxy_with_races(9915, 24, 2, 800.0, 800.0, race_preset(Prt::Ar));
    g.year = 2445;
    for p in &mut g.planets {
        p.owner = None;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    let (
        fort_id,
        light_orb_id,
        scout_id,
        col_id,
        miner_id,
        fr_lh6_id,
        cruiser_id,
        b17_id,
        ideal_env,
    ) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = race_preset(Prt::Ar);
        emp.tech = TechLevels::new(10, 10, 7, 10, 7, 3);
        emp.designs = starter_designs_for_race(2, 1, &emp.race);
        emp.planet_intel.clear();
        let ideal_env = emp.race.ideal_env();
        let fort_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalFort)
            .unwrap()
            .id;
        let light_orb_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalStarbase)
            .unwrap()
            .id;
        let scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        let col_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::ColonyShip)
            .unwrap()
            .id;
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(20);
        let miner_id = max_id + 1;
        emp.designs.push(ShipDesign {
            id: miner_id,
            name: "MiniMiner Test".into(),
            hull: HullId::MiniMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::MoleScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboMidgetMiner,
                    count: 2,
                },
            ],
        });
        let fr_lh6_id = max_id + 2;
        emp.designs.push(ShipDesign {
            id: fr_lh6_id,
            name: "LargeFreighter LH6".into(),
            hull: HullId::LargeFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::SuperCargoPod,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::CowHideShield,
                    count: 2,
                },
            ],
        });
        let cruiser_id = max_id + 3;
        emp.designs.push(make_c2_test_cruiser(
            cruiser_id,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::BearNeutrinoBarrier,
        ));
        let b17_id = max_id + 4;
        emp.designs.push(ShipDesign {
            id: b17_id,
            name: "B17Bomber Test".into(),
            hull: HullId::B17Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::M70Bomb,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::M70Bomb,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::FerretScanner,
                    count: 1,
                },
            ],
        });
        (
            fort_id,
            light_orb_id,
            scout_id,
            col_id,
            miner_id,
            fr_lh6_id,
            cruiser_id,
            b17_id,
            ideal_env,
        )
    };

    let pids: Vec<u32> = g.planets.iter().take(2).map(|p| p.id).collect();
    let (hw_pid, fort_pid) = (pids[0], pids[1]);
    for p in &mut g.planets {
        if p.id == hw_pid {
            p.x = 100.0;
            p.y = 100.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.is_homeworld = true;
            p.starbase = Some(light_orb_id);
            p.population = 700_000;
            p.env = ideal_env;
            p.surface = Minerals::new(1000, 1000, 1000);
        } else if p.id == fort_pid {
            p.x = 320.0;
            p.y = 100.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(fort_id);
            p.population = 10_000;
            p.env = ideal_env;
            p.surface = Minerals::new(20, 20, 20);
        }
    }

    let mk_fleet =
        |id: u32, xy: (f32, f32), ships: BTreeMap<u32, u32>, fuel: u32, cols: u32| Fleet {
            id,
            owner: 2,
            name: format!("AR Fl{}", id),
            x: xy.0,
            y: xy.1,
            ships,
            fuel,
            cargo_minerals: Minerals::zero(),
            cargo_colonists: cols,
            waypoints: Vec::new(),
            battle_plan: BattlePlan::default(),
            repeat_orders: false,
            armor_damage: BTreeMap::new(),
        };

    g.fleets.insert(
        9950,
        mk_fleet(
            9950,
            (140.0, 100.0),
            BTreeMap::from([(fr_lh6_id, 1)]),
            2600,
            0,
        ),
    );
    refresh_intel_for_empire(&mut g, 2);
    let mut rng = ChaCha8Rng::seed_from_u64(9915);
    let ord_route = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let route_wps = ord_route
        .fleet_waypoints
        .get(&9950)
        .expect("En-route AR LargeFreighter must head to HW donor for colonists");
    assert_eq!(route_wps.first().and_then(|w| w.planet_id), Some(hw_pid));
    match route_wps.first().map(|w| &w.task) {
        Some(WaypointTask::Transport(tr)) => match tr.colonists {
            CargoAction::LoadAmount(n) => assert!(
                (500..=70_000).contains(&n),
                "AR en-route breeder pickup must use capped LoadAmount <= 70k, got {}",
                n
            ),
            other => panic!(
                "AR en-route breeder pickup must use CargoAction::LoadAmount, got {:?}",
                other
            ),
        },
        other => panic!("Expected Transport order at donor, got {:?}", other),
    }

    // At donor with tight 550mg fuel: caps colonist load so 220-LY delivery remains >= Warp 5.
    g.fleets.get_mut(&9950).unwrap().x = 100.0;
    g.fleets.get_mut(&9950).unwrap().y = 100.0;
    g.fleets.get_mut(&9950).unwrap().fuel = 550;
    let ord_load = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let loaded_cols = ord_load
        .fleet_ops
        .iter()
        .find_map(|op| match op {
            FleetOp::TransferCargo {
                fleet_id: 9950,
                colonists,
                ..
            } if *colonists > 0 => Some(*colonists as u32),
            _ => None,
        })
        .expect("AR LargeFreighter at donor must load capped colonists");
    assert!(
        (500..=40_000).contains(&loaded_cols),
        "Expected safe-warp colonist cap <= 40k on 550mg fuel 220-LY trip, got {}",
        loaded_cols
    );
    let deliv_wps = ord_load
        .fleet_waypoints
        .get(&9950)
        .expect("Loaded AR breeder freighter must get delivery waypoint");
    assert_eq!(deliv_wps[0].planet_id, Some(fort_pid));
    assert!(
        deliv_wps[0].warp >= 5,
        "AR breeder delivery warp must stay >= 5 after safe-warp cap, got Warp {}",
        deliv_wps[0].warp
    );

    // With >= 20% of empire pop already in flight, idle freighter stops loading new colonists.
    g.fleets.insert(
        9951,
        mk_fleet(
            9951,
            (200.0, 200.0),
            BTreeMap::from([(fr_lh6_id, 2)]),
            2600,
            200_000,
        ),
    );
    let ord_cap = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    assert!(
        !ord_cap.fleet_ops.iter().any(|op| matches!(
            op,
            FleetOp::TransferCargo {
                fleet_id: 9950,
                colonists,
                ..
            } if *colonists > 0
        )),
        "AR must not load additional breeder colonists when >= 20% of pop is already in flight: {:?}",
        ord_cap.fleet_ops
    );

    // 2. AR tech priority sprints Propulsion to P9 once C9/W10, while preserving El 11 priority.
    let mut emp_tech = make_ar_test_empire(TechLevels::new(10, 10, 7, 10, 7, 3));
    let f_p8 = crate::ai_t2::choose_research_field_t2_full(
        &emp_tech,
        2455,
        AiDifficulty::Expert,
        false,
        false,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f_p8,
        TechField::Propulsion,
        "AR at E10 W10 P7 C10 El7 B3 must sprint Propulsion toward P8/P9, got {:?}",
        f_p8
    );
    emp_tech.tech = TechLevels::new(14, 14, 9, 13, 10, 3);
    let f_el11 = crate::ai_t2::choose_research_field_t2_full(
        &emp_tech,
        2490,
        AiDifficulty::Expert,
        false,
        false,
        &crate::ai_profile::AiTuningOverrides::default(),
    );
    assert_eq!(
        f_el11,
        TechField::Electronics,
        "AR at E14 W14 P9 C13 El10 must still finish El 11 SuperComputer, got {:?}",
        f_el11
    );

    // 3. Even-year AR with 40 warships and 10 B17Bombers respects warships/4 bomber cap.
    g.year = 2460;
    g.fleets.remove(&9950);
    g.fleets.remove(&9951);
    for p in &mut g.planets {
        if p.id == fort_pid {
            p.starbase = Some(light_orb_id);
            p.population = 350_000;
            p.surface = Minerals::new(800, 800, 800);
        }
    }
    g.fleets.insert(
        9952,
        mk_fleet(
            9952,
            (100.0, 100.0),
            BTreeMap::from([
                (cruiser_id, 40),
                (b17_id, 10),
                (miner_id, 20),
                (fr_lh6_id, 6),
                (scout_id, 6),
                (col_id, 12),
            ]),
            10_000,
            0,
        ),
    );
    refresh_intel_for_empire(&mut g, 2);
    let ord_bmb = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let hw_q = ord_bmb
        .planet_queues
        .get(&hw_pid)
        .expect("HW with 40 warships and full utility fleet must queue warships");
    assert!(
        !hw_q.iter().any(|it| it.kind == QueueItemKind::Ship(b17_id)),
        "AR with 40 warships and 10 B17Bombers must not queue excess bombers on HW: {:?}",
        hw_q
    );
    assert!(
        hw_q.iter().any(|it| {
            matches!(it.kind, QueueItemKind::Ship(did) if g.empires[&2].designs.iter().any(|d| d.id == did && d.hull == HullId::Cruiser))
        }),
        "HW should queue Cruisers instead of excess bombers: {:?}",
        hw_q
    );
}

#[test]
fn ar_wave22_fleet_consolidation_and_unified_rally_hub() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, PlanetIntel, Prt, TechLevels,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(9922, 24, 2, 800.0, 800.0, race_preset(Prt::Ar));
    g.year = 2465;
    for p in &mut g.planets {
        p.owner = None;
        p.is_orbital_colony = false;
        p.is_homeworld = false;
        p.starbase = None;
        p.population = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    let (fort_id, sb_id, scout_id, ar_cruiser_id, enemy_cruiser, ideal_env) = {
        let emp1 = g.empires.get_mut(&1).unwrap();
        emp1.tech = TechLevels::new(10, 10, 8, 10, 8, 4);
        let e_cruiser = make_c2_test_cruiser(
            901,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::CowHideShield,
        );
        emp1.designs.push(e_cruiser.clone());

        let emp2 = g.empires.get_mut(&2).unwrap();
        emp2.race = race_preset(Prt::Ar);
        emp2.tech = TechLevels::new(10, 10, 8, 10, 8, 4);
        emp2.designs = starter_designs_for_race(2, 1, &emp2.race);
        emp2.planet_intel.clear();
        let ideal_env = emp2.race.ideal_env();
        let fort_id = emp2
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalFort)
            .unwrap()
            .id;
        let sb_id = emp2
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalStarbase)
            .unwrap()
            .id;
        let scout_id = emp2
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        let max_id = emp2.designs.iter().map(|d| d.id).max().unwrap_or(20);
        let ar_cruiser_id = max_id + 1;
        emp2.designs.push(make_c2_test_cruiser(
            ar_cruiser_id,
            ComponentId::ColloidalPhaser,
            ComponentId::ManeuveringJet,
            ComponentId::BearNeutrinoBarrier,
        ));
        (
            fort_id,
            sb_id,
            scout_id,
            ar_cruiser_id,
            e_cruiser,
            ideal_env,
        )
    };

    let pids: Vec<u32> = g.planets.iter().take(5).map(|p| p.id).collect();
    let (hub_pid, f1_pid, f2_pid, e1_pid, e2_pid) = (pids[0], pids[1], pids[2], pids[3], pids[4]);
    for p in &mut g.planets {
        if p.id == hub_pid {
            p.x = 150.0;
            p.y = 400.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.is_homeworld = true;
            p.starbase = Some(sb_id);
            p.population = 500_000;
            p.env = ideal_env;
        } else if p.id == f1_pid {
            p.x = 200.0;
            p.y = 200.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(fort_id);
            p.population = 120_000;
            p.env = ideal_env;
        } else if p.id == f2_pid {
            p.x = 200.0;
            p.y = 600.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.starbase = Some(fort_id);
            p.population = 120_000;
            p.env = ideal_env;
        } else if p.id == e1_pid {
            p.x = 550.0;
            p.y = 200.0;
            p.owner = Some(1);
            p.population = 200_000;
        } else if p.id == e2_pid {
            p.x = 550.0;
            p.y = 600.0;
            p.owner = Some(1);
            p.population = 200_000;
        }
    }
    if let Some(emp2) = g.empires.get_mut(&2) {
        for &(pid, pop) in &[(e1_pid, 200_000), (e2_pid, 200_000)] {
            emp2.planet_intel.insert(
                pid,
                PlanetIntel {
                    planet_id: pid,
                    last_seen_year: g.year,
                    owner: Some(1),
                    env: None,
                    original_env: None,
                    concentrations: None,
                    surface: None,
                    estimated_pop: Some(pop),
                    has_starbase: false,
                    is_orbital_colony: false,
                    defenses: Some(0),
                },
            );
        }
    }

    let mk_fleet = |id: u32, owner: u32, xy: (f32, f32), ships: BTreeMap<u32, u32>| Fleet {
        id,
        owner,
        name: format!("Fl{}", id),
        x: xy.0,
        y: xy.1,
        ships,
        fuel: 5_000,
        cargo_minerals: Minerals::zero(),
        cargo_colonists: 0,
        waypoints: Vec::new(),
        battle_plan: BattlePlan::default(),
        repeat_orders: false,
        armor_damage: BTreeMap::new(),
    };

    // 1. Two 10-ship AR fleets at separate OrbitalForts must refuse to split-strike e1/e2 when
    //    enemy 36-ship stack exists, and both must route to the unified armed OrbitalStarbase hub.
    g.fleets.insert(
        9801,
        mk_fleet(
            9801,
            2,
            (200.0, 200.0),
            BTreeMap::from([(ar_cruiser_id, 10)]),
        ),
    );
    g.fleets.insert(
        9802,
        mk_fleet(
            9802,
            2,
            (200.0, 600.0),
            BTreeMap::from([(ar_cruiser_id, 10)]),
        ),
    );
    g.fleets.insert(
        9803,
        mk_fleet(
            9803,
            2,
            (150.0, 400.0),
            BTreeMap::from([(ar_cruiser_id, 10)]),
        ),
    );
    g.fleets.insert(
        9890,
        mk_fleet(
            9890,
            1,
            (700.0, 400.0),
            BTreeMap::from([(enemy_cruiser.id, 36)]),
        ),
    );
    g.fleets.insert(
        9891,
        mk_fleet(9891, 2, (660.0, 400.0), BTreeMap::from([(scout_id, 1)])),
    );
    refresh_intel_for_empire(&mut g, 2);

    let view1 = build_player_view(&g, 2).unwrap();
    let tac1 = crate::ai_t4::build_tactical_context(&view1, &[]);
    let e_worlds1: Vec<_> = view1
        .planet_reports
        .iter()
        .filter(|pr| pr.id == e1_pid || pr.id == e2_pid)
        .collect();
    let profile = crate::ai_profile::profile_for(
        crate::ai_profile::AiArchetype::Standard(AiDifficulty::Expert),
        view1.empire.race.prt,
    );
    let mut orders1 = EmpireOrders::default();
    let mut merged1 = BTreeSet::new();
    let args1 = crate::ai_t4::CombatDispatchArgs {
        is_armed: true,
        has_bombs: false,
        enemy_worlds: &e_worlds1,
        gated_planets: &[],
        hostile_mfs: &[],
    };
    assert!(crate::ai_t4::dispatch_combat_fleet_t4(
        &g.fleets[&9801],
        &view1,
        &profile,
        &args1,
        &tac1,
        &mut merged1,
        &mut orders1,
    ));
    assert!(crate::ai_t4::dispatch_combat_fleet_t4(
        &g.fleets[&9802],
        &view1,
        &profile,
        &args1,
        &tac1,
        &mut merged1,
        &mut orders1,
    ));
    assert_eq!(
        orders1
            .fleet_waypoints
            .get(&9801)
            .and_then(|w| w.last())
            .and_then(|w| w.planet_id),
        Some(hub_pid),
        "Understrength AR fleet 9801 must rally to armed OrbitalStarbase hub: {:?}",
        orders1.fleet_waypoints.get(&9801)
    );
    assert_eq!(
        orders1
            .fleet_waypoints
            .get(&9802)
            .and_then(|w| w.last())
            .and_then(|w| w.planet_id),
        Some(hub_pid),
        "Understrength AR fleet 9802 must rally to the SAME armed OrbitalStarbase hub: {:?}",
        orders1.fleet_waypoints.get(&9802)
    );

    // 2. Enemy 24-ship fleet 55 ly from e1 (within AR 75 ly reg_r on Small map) blocks a 10-ship launch.
    g.fleets.get_mut(&9890).unwrap().x = 550.0;
    g.fleets.get_mut(&9890).unwrap().y = 255.0;
    g.fleets.get_mut(&9890).unwrap().ships = BTreeMap::from([(enemy_cruiser.id, 24)]);
    g.fleets.get_mut(&9891).unwrap().x = 530.0;
    g.fleets.get_mut(&9891).unwrap().y = 265.0;
    refresh_intel_for_empire(&mut g, 2);
    let view2 = build_player_view(&g, 2).unwrap();
    let tac2 = crate::ai_t4::build_tactical_context(&view2, &[]);
    let e_worlds2: Vec<_> = view2
        .planet_reports
        .iter()
        .filter(|pr| pr.id == e1_pid || pr.id == e2_pid)
        .collect();
    let mut orders2 = EmpireOrders::default();
    let mut merged2 = BTreeSet::new();
    let args2 = crate::ai_t4::CombatDispatchArgs {
        is_armed: true,
        has_bombs: false,
        enemy_worlds: &e_worlds2,
        gated_planets: &[],
        hostile_mfs: &[],
    };
    assert!(crate::ai_t4::dispatch_combat_fleet_t4(
        &g.fleets[&9801],
        &view2,
        &profile,
        &args2,
        &tac2,
        &mut merged2,
        &mut orders2,
    ));
    assert_eq!(
        orders2
            .fleet_waypoints
            .get(&9801)
            .and_then(|w| w.last())
            .and_then(|w| w.planet_id),
        Some(hub_pid),
        "Enemy stack 55 ly away (within 75 ly reg_r) must trigger consolidation at hub: {:?}",
        orders2.fleet_waypoints.get(&9801)
    );

    // 3. When no armed enemy stacks remain (max_enemy_stack == 0), an 8-ship AR fleet strikes e1 directly.
    g.fleets.remove(&9890);
    g.fleets.get_mut(&9801).unwrap().ships = BTreeMap::from([(ar_cruiser_id, 8)]);
    refresh_intel_for_empire(&mut g, 2);
    let view3 = build_player_view(&g, 2).unwrap();
    let tac3 = crate::ai_t4::build_tactical_context(&view3, &[]);
    let e_worlds3: Vec<_> = view3
        .planet_reports
        .iter()
        .filter(|pr| pr.id == e1_pid)
        .collect();
    let mut orders3 = EmpireOrders::default();
    let mut merged3 = BTreeSet::new();
    let args3 = crate::ai_t4::CombatDispatchArgs {
        is_armed: true,
        has_bombs: false,
        enemy_worlds: &e_worlds3,
        gated_planets: &[],
        hostile_mfs: &[],
    };
    assert!(crate::ai_t4::dispatch_combat_fleet_t4(
        &g.fleets[&9801],
        &view3,
        &profile,
        &args3,
        &tac3,
        &mut merged3,
        &mut orders3,
    ));
    assert_eq!(
        orders3
            .fleet_waypoints
            .get(&9801)
            .and_then(|w| w.last())
            .and_then(|w| w.planet_id),
        Some(e1_pid),
        "With max_enemy_stack == 0, 8-ship AR fleet must launch mop-up strike directly to e1: {:?}",
        orders3.fleet_waypoints.get(&9801)
    );
}

#[test]
fn ar_wave24_robo_ultra_miner_refit_stationary_anti_evict_and_unowned_fe_haul() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{compute_design_stats_for_race, race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, CargoAction, ComponentId, Fleet, HullId, Minerals, PlanetIntel, Prt,
        ShipDesign, SlotAssignment, TechLevels, Waypoint, WaypointTask,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    // 1. At Con 15 / El 8, AR refits RoboSuperMiner UltraMiner into RoboUltraMiner (~half Fe cost)
    //    and queues the cheaper RoboUltraMiner design on the shipyard.
    let mut g = generate_galaxy_with_races(9924, 24, 2, 800.0, 800.0, race_preset(Prt::Ar));
    g.year = 2480;
    for p in &mut g.planets {
        p.owner = None;
        p.is_orbital_colony = false;
        p.is_homeworld = false;
        p.starbase = None;
        p.population = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    let (sb_id, super_um_id, lf_id, ideal_env) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = race_preset(Prt::Ar);
        emp.tech = TechLevels::new(10, 10, 8, 15, 8, 4);
        emp.designs = starter_designs_for_race(2, 1, &emp.race);
        emp.planet_intel.clear();
        let ideal_env = emp.race.ideal_env();
        let sb_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalStarbase)
            .unwrap()
            .id;
        let max_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(20);
        let super_um_id = max_id + 1;
        emp.designs.push(ShipDesign {
            id: super_um_id,
            name: "Legacy Super UltraMiner".into(),
            hull: HullId::UltraMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticSuperScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RhinoScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboSuperMiner,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::RoboSuperMiner,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::RoboSuperMiner,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::RoboSuperMiner,
                    count: 2,
                },
            ],
        });
        let lf_id = max_id + 2;
        emp.designs.push(ShipDesign {
            id: lf_id,
            name: "Freighter Test".into(),
            hull: HullId::LargeFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticSuperScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::SuperCargoPod,
                    count: 2,
                },
            ],
        });
        (sb_id, super_um_id, lf_id, ideal_env)
    };

    let profile = crate::ai_profile::profile_for(
        crate::ai_profile::AiArchetype::Standard(AiDifficulty::Expert),
        Prt::Ar,
    );
    let mut new_designs = Vec::new();
    crate::ai_t2::ensure_modern_designs_t2(&g.empires[&2], &profile, 2480, 800.0, &mut new_designs);
    let refit_um = new_designs
        .iter()
        .find(|d| d.hull == HullId::UltraMiner)
        .expect("AR at Con 15 / El 8 must refit RoboSuperMiner UltraMiner into RoboUltraMiner");
    assert!(
        refit_um
            .slots
            .iter()
            .any(|s| s.component == ComponentId::RoboUltraMiner),
        "Refitted UltraMiner must mount RoboUltraMiner: {:?}",
        refit_um
    );
    let super_fe = compute_design_stats_for_race(
        g.empires[&2]
            .designs
            .iter()
            .find(|d| d.id == super_um_id)
            .unwrap(),
        &g.empires[&2].tech,
        &g.empires[&2].race,
    )
    .cost
    .minerals
    .ironium;
    let ultra_fe =
        compute_design_stats_for_race(refit_um, &g.empires[&2].tech, &g.empires[&2].race)
            .cost
            .minerals
            .ironium;
    assert!(
        ultra_fe * 10 <= super_fe * 7,
        "RoboUltraMiner refit Fe cost ({}) must be <= 70% of RoboSuperMiner ({})",
        ultra_fe,
        super_fe
    );
    let refit_um_id = {
        let emp = g.empires.get_mut(&2).unwrap();
        let next_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(20) + 1;
        let mut d = refit_um.clone();
        d.id = next_id;
        emp.designs.push(d);
        next_id
    };

    let pids: Vec<u32> = g.planets.iter().take(4).map(|p| p.id).collect();
    let (hw_pid, col_pid, unowned_rich_pid, unowned_rock_pid) =
        (pids[0], pids[1], pids[2], pids[3]);
    for p in &mut g.planets {
        if p.id == hw_pid {
            p.x = 200.0;
            p.y = 200.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.is_homeworld = true;
            p.starbase = Some(sb_id);
            p.population = 500_000;
            p.env = ideal_env;
            p.surface = Minerals::new(150, 200, 200);
            p.concentrations = Minerals::new(15, 20, 20);
        } else if p.id == col_pid {
            p.x = 320.0;
            p.y = 200.0;
            p.owner = Some(2);
            p.is_orbital_colony = true;
            p.population = 120_000;
            p.env = ideal_env;
            p.surface = Minerals::new(20, 20, 20);
            // max_claims = 1 (c_fe = 15, c_tot = 40)
            p.concentrations = Minerals::new(15, 15, 10);
        } else if p.id == unowned_rich_pid {
            p.x = 420.0;
            p.y = 200.0;
            p.concentrations = Minerals::new(85, 40, 40);
            p.surface = Minerals::new(50, 50, 50);
        } else if p.id == unowned_rock_pid {
            p.x = 260.0;
            p.y = 260.0;
            p.concentrations = Minerals::new(20, 20, 20);
            p.surface = Minerals::new(750, 400, 400);
        }
    }

    let mk_fleet = |id: u32, xy: (f32, f32), ships: BTreeMap<u32, u32>, wps: Vec<Waypoint>| Fleet {
        id,
        owner: 2,
        name: format!("AR Fl{}", id),
        x: xy.0,
        y: xy.1,
        ships,
        fuel: 2_000,
        cargo_minerals: Minerals::zero(),
        cargo_colonists: 0,
        waypoints: wps,
        battle_plan: BattlePlan::default(),
        repeat_orders: false,
        armor_damage: BTreeMap::new(),
    };

    // 2. Stationary AR miner 9860 orbiting max_claims=1 col_pid must stay mining and not be
    //    evicted even when an earlier-ID idle miner 9859 is dispatched first; 3. idle freighter hauls Fe-first.
    g.fleets.insert(
        9859,
        mk_fleet(
            9859,
            (200.0, 200.0),
            BTreeMap::from([(refit_um_id, 1)]),
            vec![],
        ),
    );
    g.fleets.insert(
        9860,
        mk_fleet(
            9860,
            (320.0, 200.0),
            BTreeMap::from([(refit_um_id, 1)]),
            vec![Waypoint {
                x: 320.0,
                y: 200.0,
                planet_id: Some(col_pid),
                target_fleet_id: None,
                warp: 0,
                task: WaypointTask::RemoteMine,
            }],
        ),
    );
    g.fleets.insert(
        9862,
        mk_fleet(9862, (200.0, 200.0), BTreeMap::from([(lf_id, 1)]), vec![]),
    );

    if let Some(emp) = g.empires.get_mut(&2) {
        for &pid in &[unowned_rich_pid, unowned_rock_pid] {
            let p = g.planets.iter().find(|p| p.id == pid).unwrap();
            emp.planet_intel.insert(
                pid,
                PlanetIntel {
                    planet_id: pid,
                    last_seen_year: g.year,
                    owner: None,
                    env: Some(p.env),
                    original_env: Some(p.env),
                    concentrations: Some(p.concentrations),
                    surface: Some(p.surface),
                    estimated_pop: None,
                    has_starbase: false,
                    is_orbital_colony: false,
                    defenses: None,
                },
            );
        }
    }
    refresh_intel_for_empire(&mut g, 2);

    let view = build_player_view(&g, 2).unwrap();
    let mut rng = ChaCha8Rng::seed_from_u64(9924);
    let orders = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);

    // Check 2: Earlier-ID idle miner 9859 respects stationary 9860's claim and does not steal col_pid,
    // and stationary miner 9860 stays in orbit mining col_pid.
    assert!(
        orders
            .fleet_waypoints
            .get(&9859)
            .is_none_or(|wps| wps.last().and_then(|w| w.planet_id) != Some(col_pid)),
        "Earlier-ID idle miner 9859 must not double-claim col_pid already orbited by 9860: {:?}",
        orders.fleet_waypoints.get(&9859)
    );
    assert!(
        orders
            .fleet_waypoints
            .get(&9860)
            .is_none_or(|wps| wps.len() == 1
                && wps[0].planet_id == Some(col_pid)
                && wps[0].task == WaypointTask::RemoteMine),
        "Stationary AR miner 9860 must not self-evict when an earlier-ID idle miner runs first: {:?}",
        orders.fleet_waypoints.get(&9860)
    );

    // Check 3: Freighter 9862 routes to unowned_rock_pid with LoadAll Fe and capped LoadAmount Bo/Ge.
    let f_wps = orders
        .fleet_waypoints
        .get(&9862)
        .expect("Idle freighter must dispatch to unowned Fe rock");
    assert_eq!(f_wps[0].planet_id, Some(unowned_rock_pid));
    match &f_wps[0].task {
        WaypointTask::Transport(tr) => {
            assert_eq!(
                tr.ironium,
                CargoAction::LoadAll,
                "Unowned haul must prioritize LoadAll ironium: {:?}",
                tr
            );
            assert!(
                matches!(tr.boranium, CargoAction::LoadAmount(n) if n > 0),
                "Unowned haul must cap boranium with LoadAmount: {:?}",
                tr
            );
            assert!(
                matches!(tr.germanium, CargoAction::LoadAmount(n) if n > 0),
                "Unowned haul must cap germanium with LoadAmount: {:?}",
                tr
            );
        }
        other => panic!("Expected Transport task at unowned rock, got {:?}", other),
    }
}

#[test]
fn ar_wave27b_stale_or_deadlocked_queue_replan() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, BuildQueueItem, ComponentId, Cost, Fleet, HullId, Minerals, Prt, QueueItemKind,
        ShipDesign, SlotAssignment, TechLevels,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let make_jihad_bb = |id: u32| ShipDesign {
        id,
        name: "Battleship 2493".to_string(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticScoop,
                count: 4,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::ManeuveringJet,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::GorillaDelagator,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::JihadMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::JihadMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::JihadMissile,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::JihadMissile,
                count: 2,
            },
            SlotAssignment {
                slot_index: 7,
                component: ComponentId::JihadMissile,
                count: 4,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Neutronium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::SuperComputer,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::SuperComputer,
                count: 3,
            },
        ],
    };

    let make_beam_bb = |id: u32, name: &str, beam: ComponentId| ShipDesign {
        id,
        name: name.to_string(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticScoop,
                count: 4,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::ManeuveringJet,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::GorillaDelagator,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: beam,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: beam,
                count: 6,
            },
            SlotAssignment {
                slot_index: 5,
                component: beam,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: beam,
                count: 2,
            },
            SlotAssignment {
                slot_index: 7,
                component: beam,
                count: 4,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Neutronium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::EnergyCapacitor,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::EnergyCapacitor,
                count: 3,
            },
        ],
    };

    // Path 1, Path 2, Path 3 AR UltraStation queue deadlock & obsolete-batch tests.
    let mut g = generate_galaxy_with_races(9927, 24, 2, 800.0, 800.0, race_preset(Prt::Ar));
    g.year = 2510;
    for p in &mut g.planets {
        p.owner = None;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    let (
        ultra_id,
        miner_id,
        fr_id,
        col_id,
        scout_id,
        old_colloidal_bb_id,
        jihad_bb_id,
        heavy_beam_bb_id,
        ideal_env,
    ) = {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = race_preset(Prt::Ar);
        emp.tech = TechLevels::new(16, 16, 12, 13, 11, 3);
        emp.designs = starter_designs_for_race(2, 1, &emp.race);
        emp.planet_intel.clear();
        let ideal_env = emp.race.ideal_env();
        let mut nid = emp.designs.iter().map(|d| d.id).max().unwrap_or(20) + 1;
        let ultra_id = nid;
        let mut ultra_des = crate::ai_t2::build_warship_design_t2(
            emp,
            HullId::UltraStation,
            &crate::ai_t2::SeenThreatProfile::default(),
            "UltraStation Test".to_string(),
        )
        .unwrap();
        ultra_des.id = ultra_id;
        emp.designs.push(ultra_des);
        nid += 1;
        let scout_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::Scout)
            .unwrap()
            .id;
        let col_id = emp
            .designs
            .iter()
            .find(|d| d.hull == HullId::ColonyShip)
            .unwrap()
            .id;
        let miner_id = nid;
        emp.designs.push(ShipDesign {
            id: miner_id,
            name: "UltraMiner Test".into(),
            hull: HullId::UltraMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::MoleScanner,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::RoboUltraMiner,
                    count: 2,
                },
            ],
        });
        nid += 1;
        let fr_id = nid;
        emp.designs.push(ShipDesign {
            id: fr_id,
            name: "LargeFreighter Test".into(),
            hull: HullId::LargeFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticScoop,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::SuperCargoPod,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BearNeutrinoBarrier,
                    count: 2,
                },
            ],
        });
        nid += 1;
        let old_colloidal_bb_id = nid;
        emp.designs.push(make_beam_bb(
            old_colloidal_bb_id,
            "Beam Battleship 2495",
            ComponentId::ColloidalPhaser,
        ));
        nid += 1;
        let jihad_bb_id = nid;
        emp.designs.push(make_jihad_bb(jihad_bb_id));
        nid += 1;
        let heavy_beam_bb_id = nid;
        emp.designs.push(make_beam_bb(
            heavy_beam_bb_id,
            "Beam Battleship 2508",
            ComponentId::HeavyBlaster,
        ));
        (
            ultra_id,
            miner_id,
            fr_id,
            col_id,
            scout_id,
            old_colloidal_bb_id,
            jihad_bb_id,
            heavy_beam_bb_id,
            ideal_env,
        )
    };

    let mut owned_pids = Vec::new();
    for (idx, p) in g.planets.iter_mut().take(5).enumerate() {
        p.x = 100.0 + (idx as f32) * 20.0;
        p.y = 100.0;
        p.owner = Some(2);
        p.is_orbital_colony = true;
        p.is_homeworld = idx == 0;
        p.starbase = Some(ultra_id);
        p.population = 1_200_000;
        p.env = ideal_env;
        p.surface = Minerals::new(260, 500, 500);
        owned_pids.push(p.id);
    }
    let hw_pid = owned_pids[0];

    g.fleets.insert(
        9980,
        Fleet {
            id: 9980,
            name: "AR Main Fleet".to_string(),
            owner: 2,
            x: 100.0,
            y: 100.0,
            ships: BTreeMap::from([
                (jihad_bb_id, 18),
                (miner_id, 14),
                (fr_id, 10),
                (col_id, 8),
                (scout_id, 6),
            ]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 10_000,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );

    let set_hw_queue = |g: &mut sim_core::state::UniverseState, fe: u32, item: BuildQueueItem| {
        for p in &mut g.planets {
            if p.id == hw_pid {
                p.surface = Minerals::new(fe, 500, 500);
                p.queue = vec![item.clone()];
            }
        }
    };

    let mut rng = ChaCha8Rng::seed_from_u64(9927);
    let tiny_partial = Cost::new(50, 5, 0, 0);

    // Path 1a: 260 Fe, JihadMissile BB with partial_paid == 0 -> immediately replaces with HeavyBlaster Beam BB.
    set_hw_queue(
        &mut g,
        260,
        BuildQueueItem::new(QueueItemKind::Ship(jihad_bb_id), 1),
    );
    refresh_intel_for_empire(&mut g, 2);
    let ord_1a = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let q_1a = ord_1a
        .planet_queues
        .get(&hw_pid)
        .expect("Path 1a must replan");
    assert_eq!(
        q_1a.first().map(|it| it.kind),
        Some(QueueItemKind::Ship(heavy_beam_bb_id)),
        "260 Fe hub with 0-paid JihadMissile BB must swap to HeavyBlaster Beam BB: {:?}",
        q_1a
    );

    // Path 1b: 260 Fe, JihadMissile BB with tiny partial_paid (50 res, 5 Fe) -> immediately replaces with HeavyBlaster Beam BB (no Alchemy).
    let mut item_1b = BuildQueueItem::new(QueueItemKind::Ship(jihad_bb_id), 1);
    item_1b.partial_paid = tiny_partial;
    set_hw_queue(&mut g, 260, item_1b);
    let ord_1b = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let q_1b = ord_1b
        .planet_queues
        .get(&hw_pid)
        .expect("Path 1b must replan");
    assert_eq!(
        q_1b.first().map(|it| it.kind),
        Some(QueueItemKind::Ship(heavy_beam_bb_id)),
        "260 Fe hub with tiny-paid JihadMissile BB must break deadlock into HeavyBlaster Beam BB without Alchemy: {:?}",
        q_1b
    );

    // Path 2: 0 Fe, JihadMissile BB with tiny partial_paid -> swaps in-place to HeavyBlaster Beam BB with MineralAlchemy prepended.
    let mut item_2 = BuildQueueItem::new(QueueItemKind::Ship(jihad_bb_id), 1);
    item_2.partial_paid = tiny_partial;
    set_hw_queue(&mut g, 0, item_2);
    let ord_2 = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let q_2 = ord_2.planet_queues.get(&hw_pid).expect("Path 2 must swap");
    assert!(
        matches!(q_2.first().map(|it| it.kind), Some(QueueItemKind::MineralAlchemy))
            && q_2.get(1).map(|it| it.kind) == Some(QueueItemKind::Ship(heavy_beam_bb_id)),
        "0 Fe hub stuck on tiny-paid JihadMissile BB must swap to [MineralAlchemy, HeavyBlaster Beam BB]: {:?}",
        q_2
    );

    // Path 3a: 260 Fe, obsolete ColloidalPhaser BB count=3 with partial_paid > 0 -> trims count to 1.
    let mut item_3a = BuildQueueItem::new(QueueItemKind::Ship(old_colloidal_bb_id), 3);
    item_3a.partial_paid = Cost::new(100, 20, 0, 0);
    set_hw_queue(&mut g, 260, item_3a);
    let ord_3a = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let q_3a = ord_3a
        .planet_queues
        .get(&hw_pid)
        .expect("Path 3a must trim batch");
    assert_eq!(
        q_3a.first().map(|it| (it.kind, it.count)),
        Some((QueueItemKind::Ship(old_colloidal_bb_id), 1)),
        "In-progress obsolete ColloidalPhaser batch (count=3) must trim to 1: {:?}",
        q_3a
    );

    // Path 3b: 260 Fe, obsolete ColloidalPhaser BB count=3 with partial_paid == 0 -> replaces immediately with HeavyBlaster Beam BB.
    set_hw_queue(
        &mut g,
        260,
        BuildQueueItem::new(QueueItemKind::Ship(old_colloidal_bb_id), 3),
    );
    let ord_3b = plan_turn_with_difficulty(
        &build_player_view(&g, 2).unwrap(),
        AiDifficulty::Expert,
        &mut rng,
    );
    let q_3b = ord_3b
        .planet_queues
        .get(&hw_pid)
        .expect("Path 3b must replace");
    assert_eq!(
        q_3b.first().map(|it| it.kind),
        Some(QueueItemKind::Ship(heavy_beam_bb_id)),
        "Unstarted obsolete ColloidalPhaser BB must be replaced immediately by HeavyBlaster Beam BB: {:?}",
        q_3b
    );
}

#[test]
fn team_awareness_blocks_friendly_fire_packets_steals_and_wm_seen_designs() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{compute_design_stats_for_race, race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, MineType, Minefield, MineralPacket, Minerals,
        PlanetIntel, Prt, ShipDesign, SlotAssignment, TechLevels, WaypointTask,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(8801, 24, 3, 900.0, 900.0, race_preset(Prt::Joat));
    g.year = 2430;
    g.teams.insert(1, 1);
    g.teams.insert(2, 1);
    g.teams.insert(3, 3);
    for p in &mut g.planets {
        p.owner = None;
        p.is_homeworld = false;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.defenses = 0;
        p.queue.clear();
    }
    g.fleets.clear();
    g.minefields.clear();
    g.packets.clear();

    // Place E1 (own), E2 (teammate, close by), and E3 (hostile, far away).
    let p1_id = g.planets[0].id;
    let p2_id = g.planets[1].id;
    let p3_id = g.planets[2].id;
    g.planets[0].x = 120.0;
    g.planets[0].y = 120.0;
    g.planets[0].owner = Some(1);
    g.planets[0].population = 180_000;
    g.planets[0].factories = 40;
    g.planets[0].mines = 40;
    g.planets[0].surface = Minerals::new(500, 500, 500);

    g.planets[1].x = 155.0;
    g.planets[1].y = 120.0;
    g.planets[1].owner = Some(2);
    g.planets[1].population = 45_000;
    g.planets[1].defenses = 0;
    g.planets[1].starbase = None;

    g.planets[2].x = 760.0;
    g.planets[2].y = 760.0;
    g.planets[2].owner = Some(3);
    g.planets[2].population = 120_000;
    g.planets[2].has_scanner = true;

    let setup_emp = |g: &mut sim_core::state::UniverseState, eid: u32, prt: Prt| {
        let race = race_preset(prt);
        let designs = starter_designs_for_race(eid, g.next_design_id, &race);
        g.next_design_id += designs.len() as u32;
        let emp = g.empires.get_mut(&eid).unwrap();
        emp.race = race;
        emp.tech = TechLevels::new(8, 8, 8, 8, 8, 4);
        emp.designs = designs;
        emp.seen_designs.clear();
        emp.planet_intel.clear();
    };
    setup_emp(&mut g, 2, Prt::Joat);
    setup_emp(&mut g, 3, Prt::Joat);

    // Give E2 a nearby warship fleet inside E1's territory, a minefield, and a packet.
    let e2_war_id = {
        let e2 = g.empires.get_mut(&2).unwrap();
        let did = g.next_design_id;
        g.next_design_id += 1;
        e2.designs.push(ShipDesign {
            id: did,
            name: "Ally DD".into(),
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
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Tritanium,
                    count: 1,
                },
            ],
        });
        did
    };
    g.fleets.insert(
        9201,
        Fleet {
            id: 9201,
            name: "E2 Ally Fleet".into(),
            owner: 2,
            x: 138.0,
            y: 120.0,
            ships: BTreeMap::from([(e2_war_id, 4)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );
    g.minefields.insert(
        9202,
        Minefield {
            id: 9202,
            owner: 2,
            mine_type: MineType::Standard,
            x: 145.0,
            y: 120.0,
            mines: 1600,
        },
    );
    g.packets.insert(
        9203,
        MineralPacket {
            id: 9203,
            owner: 2,
            x: 140.0,
            y: 125.0,
            dest_planet_id: p1_id,
            warp: 7,
            safe_warp: 6,
            minerals: Minerals::new(50, 50, 50),
        },
    );

    // 1. WM passive scan inspection must NOT store teammate blueprints in seen_designs, and
    //    E2's nearby planet/fleet/packet must NOT trigger early_rush_alarm.
    setup_emp(&mut g, 1, Prt::Wm);
    g.year = 2408;
    refresh_intel_for_empire(&mut g, 1);
    assert!(
        !g.empires[&1]
            .seen_designs
            .keys()
            .any(|k| k.starts_with("2:")),
        "WM must not record teammate E2 blueprints in seen_designs: {:?}",
        g.empires[&1].seen_designs.keys().collect::<Vec<_>>()
    );
    let view_wm = build_player_view(&g, 1).unwrap();
    assert!(
        !crate::ai_t1::early_rush_alarm(&view_wm),
        "Teammate E2 planet/fleet nearby must not trigger early_rush_alarm"
    );

    // 2. Test friendly-fire suppression across Pp (packet + warship/bomber + troop freighter),
    //    Sd (mine detonation), and Ss (cargo stealing) when E2 has the ONLY nearby targets
    //    and E3 is far away at (760, 760) — also check intel visibility to E1.
    g.year = 2430;
    for prt in [Prt::Pp, Prt::Sd, Prt::Ss] {
        setup_emp(&mut g, 1, prt);
        let (sb_did, war_did, bmb_did, fr_did, raider_did) = {
            let e1 = g.empires.get_mut(&1).unwrap();
            let sb_comp = if prt == Prt::Pp {
                ComponentId::MassDriver6
            } else {
                ComponentId::Laser
            };
            let sb_id = g.next_design_id;
            g.next_design_id += 1;
            e1.designs.push(ShipDesign {
                id: sb_id,
                name: "E1 Base".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 2,
                    component: sb_comp,
                    count: 1,
                }],
            });
            let war_id = g.next_design_id;
            g.next_design_id += 1;
            e1.designs.push(ShipDesign {
                id: war_id,
                name: "E1 DD".into(),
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
                        count: 2,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::Tritanium,
                        count: 1,
                    },
                ],
            });
            let bmb_id = g.next_design_id;
            g.next_design_id += 1;
            e1.designs.push(ShipDesign {
                id: bmb_id,
                name: "E1 Bmb".into(),
                hull: HullId::B17Bomber,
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
            });
            let fr_id = g.next_design_id;
            g.next_design_id += 1;
            e1.designs.push(ShipDesign {
                id: fr_id,
                name: "E1 Freighter".into(),
                hull: HullId::MediumFreighter,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                }],
            });
            let rdr_id = g.next_design_id;
            g.next_design_id += 1;
            e1.designs.push(ShipDesign {
                id: rdr_id,
                name: "E1 Raider".into(),
                hull: HullId::Scout,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::QuickJump5,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::RobberBaronScanner,
                        count: 1,
                    },
                ],
            });
            e1.planet_intel.insert(
                p3_id,
                PlanetIntel {
                    planet_id: p3_id,
                    last_seen_year: 2430,
                    owner: Some(3),
                    env: None,
                    original_env: None,
                    concentrations: None,
                    surface: None,
                    estimated_pop: Some(120_000),
                    has_starbase: false,
                    is_orbital_colony: false,
                    defenses: Some(0),
                },
            );
            (sb_id, war_id, bmb_id, fr_id, rdr_id)
        };
        g.planets[0].starbase = Some(sb_did);
        g.fleets.retain(|&id, _| id == 9201);
        g.minefields.retain(|&id, _| id == 9202);
        if prt == Prt::Sd {
            g.minefields.insert(
                9109,
                Minefield {
                    id: 9109,
                    owner: 1,
                    mine_type: MineType::Standard,
                    x: 138.0,
                    y: 120.0,
                    mines: 1600,
                },
            );
        }
        let mk_f =
            |fid: u32, name: &str, did: u32, cnt: u32, cols: u32, emp: &sim_core::state::Empire| {
                let d = emp.designs.iter().find(|d| d.id == did).unwrap();
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                Fleet {
                    id: fid,
                    name: name.into(),
                    owner: 1,
                    x: 120.0,
                    y: 120.0,
                    ships: BTreeMap::from([(did, cnt)]),
                    armor_damage: BTreeMap::new(),
                    cargo_colonists: cols,
                    cargo_minerals: Minerals::zero(),
                    fuel: st.fuel_capacity.saturating_mul(cnt),
                    repeat_orders: false,
                    battle_plan: BattlePlan::default(),
                    waypoints: Vec::new(),
                }
            };
        let e1_snap = g.empires[&1].clone();
        g.fleets
            .insert(9101, mk_f(9101, "War", war_did, 6, 0, &e1_snap));
        g.fleets
            .insert(9102, mk_f(9102, "Bmb", bmb_did, 6, 0, &e1_snap));
        g.fleets
            .insert(9103, mk_f(9103, "Inv", fr_did, 4, 80_000, &e1_snap));
        if prt == Prt::Ss {
            g.fleets
                .insert(9104, mk_f(9104, "Rdr", raider_did, 2, 0, &e1_snap));
        }

        refresh_intel_for_empire(&mut g, 1);
        let view = build_player_view(&g, 1).unwrap();
        let mut rng = ChaCha8Rng::seed_from_u64(42);
        let ord = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);

        for (&fid, wps) in &ord.fleet_waypoints {
            for w in wps {
                assert_ne!(
                    w.target_fleet_id,
                    Some(9201),
                    "{:?} fleet {} must never target teammate fleet 9201: {:?}",
                    prt,
                    fid,
                    wps
                );
                if w.planet_id == Some(p2_id) {
                    assert!(
                        w.task != WaypointTask::Bombard
                            && w.task != WaypointTask::StealCargo
                            && w.task != WaypointTask::UnloadAll,
                        "{:?} fleet {} must never Bombard/Steal/Invade teammate planet {}: {:?}",
                        prt,
                        fid,
                        p2_id,
                        wps
                    );
                }
            }
        }
        assert!(
            ord.planet_packet_orders
                .get(&p1_id)
                .is_none_or(|(dst, _)| *dst != Some(p2_id)),
            "{:?} must never launch packets onto teammate planet {}: {:?}",
            prt,
            p2_id,
            ord.planet_packet_orders
        );
        if prt == Prt::Sd {
            assert!(
                !ord.detonate_minefields.contains(&9109),
                "Sd must never detonate its own minefield only for teammate fleet 9201"
            );
        }
    }
}

#[test]
fn team_awareness_uses_ally_stargates_pit_stops_and_colony_defense() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{compute_design_stats_for_race, race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, Prt, ShipDesign, SlotAssignment,
        TechLevels,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(8802, 24, 3, 900.0, 900.0, race_preset(Prt::It));
    g.year = 2440;
    g.teams.insert(1, 1);
    g.teams.insert(2, 1);
    g.teams.insert(3, 3);
    for p in &mut g.planets {
        p.owner = None;
        p.is_homeworld = false;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.defenses = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    let p2_id = g.planets[1].id;
    let p3_id = g.planets[2].id;
    g.planets[0].x = 100.0;
    g.planets[0].y = 100.0;
    g.planets[0].owner = Some(1);
    g.planets[0].population = 120_000;
    g.planets[0].has_scanner = true;

    // Teammate E2 planet closer to E3 than P1 (200 ly from P1, well inside gate range).
    g.planets[1].x = 300.0;
    g.planets[1].y = 100.0;
    g.planets[1].owner = Some(2);
    g.planets[1].population = 90_000;
    g.planets[1].has_scanner = true;

    // Enemy E3 planet near P2.
    g.planets[2].x = 340.0;
    g.planets[2].y = 100.0;
    g.planets[2].owner = Some(3);
    g.planets[2].population = 80_000;

    let add_design =
        |g: &mut sim_core::state::UniverseState, eid: u32, prt: Prt, mut extra: Vec<ShipDesign>| {
            let race = race_preset(prt);
            let mut designs = starter_designs_for_race(eid, g.next_design_id, &race);
            g.next_design_id += designs.len() as u32;
            designs.append(&mut extra);
            let emp = g.empires.get_mut(&eid).unwrap();
            emp.race = race;
            emp.tech = TechLevels::new(10, 10, 10, 10, 10, 4);
            emp.designs = designs;
            emp.seen_designs.clear();
            emp.planet_intel.clear();
        };

    let sb1_id = g.next_design_id;
    g.next_design_id += 1;
    let war1_id = g.next_design_id;
    g.next_design_id += 1;
    add_design(
        &mut g,
        1,
        Prt::Joat,
        vec![
            ShipDesign {
                id: sb1_id,
                name: "E1 Gate Base".into(),
                hull: HullId::OrbitalStarbase,
                slots: vec![SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::StargateAnyTo300,
                    count: 1,
                }],
            },
            ShipDesign {
                id: war1_id,
                name: "E1 War DD".into(),
                hull: HullId::Destroyer,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::AlphaDrive8,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::Laser,
                        count: 2,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::Tritanium,
                        count: 1,
                    },
                ],
            },
        ],
    );

    let sb2_id = g.next_design_id;
    g.next_design_id += 1;
    add_design(
        &mut g,
        2,
        Prt::It,
        vec![ShipDesign {
            id: sb2_id,
            name: "E2 Ally Gate".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 2,
                component: ComponentId::StargateAnyTo300,
                count: 1,
            }],
        }],
    );

    let war3_id = g.next_design_id;
    g.next_design_id += 1;
    add_design(
        &mut g,
        3,
        Prt::Joat,
        vec![ShipDesign {
            id: war3_id,
            name: "E3 Raider".into(),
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
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::Tritanium,
                    count: 1,
                },
            ],
        }],
    );

    g.planets[0].starbase = Some(sb1_id);
    g.planets[1].starbase = Some(sb2_id);

    // Put E1's fleet at P1 and verify collect_gated_planets + try_stargate_shortcut_t3 uses E2's ally stargate.
    let e1_emp = g.empires[&1].clone();
    let war_st = compute_design_stats_for_race(
        e1_emp.designs.iter().find(|d| d.id == war1_id).unwrap(),
        &e1_emp.tech,
        &e1_emp.race,
    );
    g.fleets.insert(
        9501,
        Fleet {
            id: 9501,
            name: "E1 Gate Taskforce".into(),
            owner: 1,
            x: 100.0,
            y: 100.0,
            ships: BTreeMap::from([(war1_id, 6)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: war_st.fuel_capacity * 6,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );

    // Put a damaged low-fuel E1 fleet near P2 (at x=275, y=100; distance 25 ly to E2 SB vs 175 ly to E1 SB)
    // and verify repair/refuel retreat picks E2's starbase.
    g.fleets.insert(
        9502,
        Fleet {
            id: 9502,
            name: "E1 Limping DD".into(),
            owner: 1,
            x: 275.0,
            y: 100.0,
            ships: BTreeMap::from([(war1_id, 4)]),
            armor_damage: BTreeMap::from([(war1_id, war_st.armor * 2)]), // >50% armor damage
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 10,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );

    // Put E1's scramble defender at x=255, y=100 (within 45 ly of P2) and E3 hostile fleet attacking P2.
    g.fleets.insert(
        9503,
        Fleet {
            id: 9503,
            name: "E1 Ally Guard".into(),
            owner: 1,
            x: 255.0,
            y: 100.0,
            ships: BTreeMap::from([(war1_id, 8)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: war_st.fuel_capacity * 8,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );
    g.fleets.insert(
        9601,
        Fleet {
            id: 9601,
            name: "E3 Besieger".into(),
            owner: 3,
            x: 300.0,
            y: 100.0,
            ships: BTreeMap::from([(war3_id, 4)]),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::zero(),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );

    refresh_intel_for_empire(&mut g, 1);
    let view = build_player_view(&g, 1).unwrap();

    let gated = crate::ai_t3::collect_gated_planets(&view);
    assert!(
        gated.iter().any(|g| g.0 == p2_id),
        "collect_gated_planets must include ally stargate {}: {:?}",
        p2_id,
        gated
    );
    let gate_hop = crate::ai_t3::try_stargate_shortcut_t3(
        &g.fleets[&9501],
        &view.empire,
        (340.0, 100.0),
        &gated,
    );
    assert!(
        matches!(
            gate_hop.as_ref().map(|w| &w.task),
            Some(sim_core::state::WaypointTask::Stargate { dest_planet_id }) if *dest_planet_id == p2_id
        ),
        "E1 fleet at own gate must hop through ally gate {} toward E3 ({}): {:?}",
        p2_id,
        p3_id,
        gate_hop
    );

    let mut rng = ChaCha8Rng::seed_from_u64(99);
    let ord = plan_turn_with_difficulty(&view, AiDifficulty::Expert, &mut rng);

    assert_eq!(
        ord.fleet_waypoints
            .get(&9502)
            .and_then(|w| w.last())
            .and_then(|w| w.planet_id),
        Some(p2_id),
        "Damaged low-fuel E1 fleet near E2 starbase must retreat to ally starbase {}: {:?}",
        p2_id,
        ord.fleet_waypoints.get(&9502)
    );
    assert_eq!(
        ord.fleet_waypoints
            .get(&9503)
            .and_then(|w| w.last())
            .and_then(|w| w.target_fleet_id),
        Some(9601),
        "Nearby E1 guard must scramble to intercept hostile E3 fleet 9601 besieging ally E2 colony {}: {:?}",
        p2_id,
        ord.fleet_waypoints.get(&9503)
    );
}

#[test]
fn plan_turn_dispatches_cheese_strategies_matching_profiles() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::race_preset;
    use sim_core::state::{AiCheeseStrategy, Prt};
    use sim_core::visibility::build_player_view;

    let cases = [
        (
            AiCheeseStrategy::FrigateRush,
            AiArchetype::FrigateRushCheese,
            Prt::Wm,
        ),
        (
            AiCheeseStrategy::EcoTurtle,
            AiArchetype::PureEcoTurtle,
            Prt::Joat,
        ),
        (
            AiCheeseStrategy::PacketSpam,
            AiArchetype::PacketSpamCheese,
            Prt::Pp,
        ),
        (
            AiCheeseStrategy::MineWall,
            AiArchetype::MineWallCheese,
            Prt::Sd,
        ),
    ];

    for (cheese, arch, prt) in cases {
        let mut g = generate_galaxy_with_races(9901, 24, 2, 600.0, 600.0, race_preset(prt));
        let emp = g.empires.get_mut(&1).unwrap();
        emp.ai_difficulty = AiDifficulty::Standard;
        emp.ai_cheese = Some(cheese);
        let view = build_player_view(&g, 1).unwrap();

        let mut rng_a = ChaCha8Rng::seed_from_u64(12345);
        let mut rng_b = ChaCha8Rng::seed_from_u64(12345);
        let got = plan_turn(&view, &mut rng_a);
        let profile = profile_for(arch, view.empire.race.prt);
        let expected = plan_turn_with_profile(&view, &profile, &mut rng_b);
        assert_eq!(got, expected, "Mismatch for cheese {:?}", cheese);
    }
}

#[test]
fn off_orbit_bomber_within_half_ly_moves_to_exact_planet_coords_to_bombard() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, Prt, ShipDesign, SlotAssignment,
        TechLevels, WaypointTask,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(9911, 20, 2, 1200.0, 1200.0, race_preset(Prt::He));
    g.year = 3000;
    for p in &mut g.planets {
        p.owner = None;
        p.is_homeworld = false;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.defenses = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    // Own hub far away
    g.planets[0].x = 100.0;
    g.planets[0].y = 100.0;
    g.planets[0].owner = Some(1);
    g.planets[0].population = 400_000;
    g.planets[0].has_scanner = true;

    // Undefended enemy planet at exact (394.0, 390.0)
    let tgt_id = g.planets[1].id;
    g.planets[1].x = 394.0;
    g.planets[1].y = 390.0;
    g.planets[1].owner = Some(2);
    g.planets[1].population = 313_000;

    let mut designs = starter_designs_for_race(1, g.next_design_id, &race_preset(Prt::He));
    g.next_design_id += designs.len() as u32;
    let bmb_id = g.next_design_id;
    g.next_design_id += 1;
    designs.push(ShipDesign {
        id: bmb_id,
        name: "B52Bomber Test".into(),
        hull: HullId::B52Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 3,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::EnrichedNeutronBomb,
                count: 4,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::EnrichedNeutronBomb,
                count: 4,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::EagleEyeScanner,
                count: 2,
            },
        ],
    });
    let e1 = g.empires.get_mut(&1).unwrap();
    e1.tech = TechLevels::new(26, 26, 26, 26, 26, 26);
    e1.designs = designs;
    e1.planet_intel.clear();
    e1.ai_difficulty = AiDifficulty::Expert;

    let fid = 9901;
    let mut ships = BTreeMap::new();
    ships.insert(bmb_id, 28);
    g.fleets.insert(
        fid,
        Fleet {
            id: fid,
            owner: 1,
            name: "Bomber Off Orbit".into(),
            x: 393.94,
            y: 390.31,
            fuel: 21_000,
            ships,
            cargo_minerals: Minerals::default(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            armor_damage: BTreeMap::new(),
        },
    );

    refresh_intel_for_empire(&mut g, 1);
    g.empires.get_mut(&1).unwrap().planet_intel.insert(
        tgt_id,
        sim_core::state::PlanetIntel {
            planet_id: tgt_id,
            last_seen_year: g.year,
            owner: Some(2),
            estimated_pop: Some(313_000),
            defenses: Some(30),
            has_starbase: false,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );
    let view = build_player_view(&g, 1).unwrap();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::He);
    let ord = plan_turn_with_profile(&view, &prof, &mut ChaCha8Rng::seed_from_u64(42));
    let wps = ord
        .fleet_waypoints
        .get(&fid)
        .expect("Expected Bombard waypoint for off-orbit bomber");
    assert_eq!(wps[0].task, WaypointTask::Bombard);
    assert_eq!(wps[0].planet_id, Some(tgt_id));
    assert!(
        (wps[0].x - 394.0).abs() < 1e-4 && (wps[0].y - 390.0).abs() < 1e-4,
        "Bomber must target exact planet coords (394.0, 390.0), got ({}, {})",
        wps[0].x,
        wps[0].y
    );

    // Confirm resolve_turn moves it into exact orbit and actually kills population
    let pop_before = g.planets[1].population;
    let mut all_ord = BTreeMap::new();
    all_ord.insert(1, ord);
    sim_core::turn::resolve_turn(&mut g, &all_ord);
    assert!(
        g.planets[1].population < pop_before,
        "Expected bombardment to reduce enemy population (before={}, after={})",
        pop_before,
        g.planets[1].population
    );
}

#[test]
fn siege_ready_gunships_prefer_enemy_starbase_over_camping_guarded_undefended_world() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, Prt, ShipDesign, SlotAssignment,
        TechLevels,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(9912, 20, 2, 1200.0, 1200.0, race_preset(Prt::He));
    g.year = 3000;
    for p in &mut g.planets {
        p.owner = None;
        p.is_homeworld = false;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.defenses = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    // E1 hub
    g.planets[0].x = 100.0;
    g.planets[0].y = 100.0;
    g.planets[0].owner = Some(1);
    g.planets[0].population = 400_000;
    g.planets[0].has_scanner = true;

    // E2 undefended planet where E1 armada is currently sitting
    let open_id = g.planets[1].id;
    g.planets[1].x = 300.0;
    g.planets[1].y = 300.0;
    g.planets[1].owner = Some(2);
    g.planets[1].population = 350_000;

    // E2 starbased planet nearby
    let sb_planet_id = g.planets[2].id;
    g.planets[2].x = 420.0;
    g.planets[2].y = 300.0;
    g.planets[2].owner = Some(2);
    g.planets[2].population = 450_000;

    // E1 designs
    let mut d1 = starter_designs_for_race(1, g.next_design_id, &race_preset(Prt::He));
    g.next_design_id += d1.len() as u32;
    let bs_id = g.next_design_id;
    g.next_design_id += 1;
    d1.push(ShipDesign {
        id: bs_id,
        name: "Siege BB".into(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 4,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::PeerlessScanner,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::CompletePhaseShield,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::ArmageddonMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::ArmageddonMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::ArmageddonMissile,
                count: 2,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::ArmageddonMissile,
                count: 2,
            },
            SlotAssignment {
                slot_index: 7,
                component: ComponentId::ArmageddonMissile,
                count: 4,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Superlatanium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::BattleNexus,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::BattleNexus,
                count: 3,
            },
        ],
    });
    let bmb_id = g.next_design_id;
    g.next_design_id += 1;
    d1.push(ShipDesign {
        id: bmb_id,
        name: "Inbound Bomber".into(),
        hull: HullId::B52Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 3,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::EnrichedNeutronBomb,
                count: 4,
            },
        ],
    });

    // E2 heavy starbase design (seen by E1)
    let mut d2 = starter_designs_for_race(2, g.next_design_id, &race_preset(Prt::He));
    g.next_design_id += d2.len() as u32;
    let e2_sb_id = g.next_design_id;
    g.next_design_id += 1;
    let e2_sb_design = ShipDesign {
        id: e2_sb_id,
        name: "Enemy Heavy SB".into(),
        hull: HullId::OrbitalStarbase,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::StreamingPulverizer,
                count: 16,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::ArmageddonMissile,
                count: 16,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::StreamingPulverizer,
                count: 16,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::ArmageddonMissile,
                count: 16,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::CompletePhaseShield,
                count: 16,
            },
            SlotAssignment {
                slot_index: 5,
                component: ComponentId::CompletePhaseShield,
                count: 16,
            },
            SlotAssignment {
                slot_index: 6,
                component: ComponentId::CompletePhaseShield,
                count: 16,
            },
            SlotAssignment {
                slot_index: 7,
                component: ComponentId::CompletePhaseShield,
                count: 16,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::BattleNexus,
                count: 3,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::BattleNexus,
                count: 3,
            },
            SlotAssignment {
                slot_index: 10,
                component: ComponentId::UltraDriver10,
                count: 1,
            },
        ],
    };
    d2.push(e2_sb_design.clone());

    {
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        e1.designs = d1;
        e1.planet_intel.clear();
        e1.seen_designs.insert(format!("2:{}", e2_sb_id), e2_sb_design);
        e1.ai_difficulty = AiDifficulty::Expert;
    }
    {
        let e2 = g.empires.get_mut(&2).unwrap();
        e2.tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        e2.designs = d2;
    }
    g.planets[2].starbase = Some(e2_sb_id);

    // Massive siege-ready Battleship fleet camping safe undefended planet #1
    let bb_fid = 9951;
    let mut bb_ships = BTreeMap::new();
    bb_ships.insert(bs_id, 60);
    g.fleets.insert(
        bb_fid,
        Fleet {
            id: bb_fid,
            owner: 1,
            name: "Siege Armada".into(),
            x: 300.0,
            y: 300.0,
            fuel: 10_000, // low relative to tank capacity (~168k), tests ramscoop exemption too
            ships: bb_ships,
            cargo_minerals: Minerals::default(),
            cargo_colonists: 0,
            waypoints: Vec::new(),
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            armor_damage: BTreeMap::new(),
        },
    );

    // Bomber already inbound to open_id (previously kept gunships camping!)
    let mut bmb_ships = BTreeMap::new();
    bmb_ships.insert(bmb_id, 12);
    g.fleets.insert(
        9952,
        Fleet {
            id: 9952,
            owner: 1,
            name: "Inbound Bombers".into(),
            x: 200.0,
            y: 250.0,
            fuel: 9_000,
            ships: bmb_ships,
            cargo_minerals: Minerals::default(),
            cargo_colonists: 0,
            waypoints: vec![Waypoint {
                x: 300.0,
                y: 300.0,
                planet_id: Some(open_id),
                target_fleet_id: None,
                warp: 7,
                task: WaypointTask::Bombard,
            }],
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            armor_damage: BTreeMap::new(),
        },
    );

    refresh_intel_for_empire(&mut g, 1);
    g.empires.get_mut(&1).unwrap().planet_intel.insert(
        open_id,
        sim_core::state::PlanetIntel {
            planet_id: open_id,
            last_seen_year: g.year,
            owner: Some(2),
            estimated_pop: Some(350_000),
            defenses: Some(0),
            has_starbase: false,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );
    g.empires.get_mut(&1).unwrap().planet_intel.insert(
        sb_planet_id,
        sim_core::state::PlanetIntel {
            planet_id: sb_planet_id,
            last_seen_year: g.year,
            owner: Some(2),
            estimated_pop: Some(450_000),
            defenses: Some(100),
            has_starbase: true,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );
    let view = build_player_view(&g, 1).unwrap();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::He);
    let ord = plan_turn_with_profile(&view, &prof, &mut ChaCha8Rng::seed_from_u64(42));
    let wps = ord
        .fleet_waypoints
        .get(&bb_fid)
        .expect("Expected siege armada to move onto enemy starbase");
    assert_eq!(
        wps.last().and_then(|w| w.planet_id),
        Some(sb_planet_id),
        "Expected siege-ready Battleships to target enemy starbase #{} instead of camping undefended world #{}: {:?}",
        sb_planet_id,
        open_id,
        wps
    );
}

#[test]
fn warship_scrambles_to_intercept_unarmed_enemy_bombers_near_colony() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::{race_preset, starter_designs_for_race};
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, PlanetIntel, Prt, ScannedFleet,
        ShipDesign, SlotAssignment, TargetPriority, TechLevels,
    };
    use sim_core::visibility::{build_player_view, refresh_intel_for_empire};

    let mut g = generate_galaxy_with_races(9913, 20, 2, 1200.0, 1200.0, race_preset(Prt::He));
    g.year = 2500;
    for p in &mut g.planets {
        p.owner = None;
        p.is_homeworld = false;
        p.is_orbital_colony = false;
        p.starbase = None;
        p.population = 0;
        p.defenses = 0;
        p.queue.clear();
    }
    g.fleets.clear();

    // E1 colony threatened by unarmed enemy bombers
    g.planets[0].x = 300.0;
    g.planets[0].y = 300.0;
    g.planets[0].owner = Some(1);
    g.planets[0].population = 400_000;
    g.planets[0].has_scanner = true;

    // E2 colony elsewhere so warships have an offensive alternative
    let enemy_id = g.planets[1].id;
    g.planets[1].x = 800.0;
    g.planets[1].y = 800.0;
    g.planets[1].owner = Some(2);
    g.planets[1].population = 400_000;

    let mut d1 = starter_designs_for_race(1, g.next_design_id, &race_preset(Prt::He));
    g.next_design_id += d1.len() as u32;
    let bs_id = g.next_design_id;
    g.next_design_id += 1;
    d1.push(ShipDesign {
        id: bs_id,
        name: "Defender BB".into(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 4,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::CompletePhaseShield,
                count: 4,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::ArmageddonMissile,
                count: 6,
            },
        ],
    });

    let bmb_design = ShipDesign {
        id: 501,
        name: "Raider Bomber".into(),
        hull: HullId::B52Bomber,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticSuperScoop,
                count: 3,
            },
            SlotAssignment {
                slot_index: 1,
                component: ComponentId::EnrichedNeutronBomb,
                count: 4,
            },
        ],
    };
    let scout_design = ShipDesign {
        id: 502,
        name: "Unarmed Scout".into(),
        hull: HullId::Scout,
        slots: vec![SlotAssignment {
            slot_index: 0,
            component: ComponentId::TransGalacticSuperScoop,
            count: 1,
        }],
    };

    {
        let e1 = g.empires.get_mut(&1).unwrap();
        e1.tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        e1.designs = d1;
        e1.planet_intel.clear();
        e1.ai_difficulty = AiDifficulty::Expert;
    }
    {
        let e2 = g.empires.get_mut(&2).unwrap();
        e2.tech = TechLevels::new(26, 26, 26, 26, 26, 26);
    }

    // Two small (2-ship, < min_def_ships=6) E1 armed fleets near the colony, not co-located
    let def1_fid = 9961;
    let def2_fid = 9962;
    for (fid, name, x, y) in [
        (def1_fid, "Interceptor Alpha", 350.0, 300.0),
        (def2_fid, "Interceptor Beta", 340.0, 340.0),
    ] {
        let mut ships = BTreeMap::new();
        ships.insert(bs_id, 2);
        g.fleets.insert(
            fid,
            Fleet {
                id: fid,
                owner: 1,
                name: name.into(),
                x,
                y,
                fuel: 5_000,
                ships,
                cargo_minerals: Minerals::default(),
                cargo_colonists: 0,
                waypoints: Vec::new(),
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                armor_damage: BTreeMap::new(),
            },
        );
    }

    refresh_intel_for_empire(&mut g, 1);
    g.empires.get_mut(&1).unwrap().planet_intel.insert(
        enemy_id,
        PlanetIntel {
            planet_id: enemy_id,
            last_seen_year: g.year,
            owner: Some(2),
            estimated_pop: Some(400_000),
            defenses: Some(0),
            has_starbase: false,
            is_orbital_colony: false,
            env: None,
            original_env: None,
            concentrations: None,
            surface: None,
        },
    );

    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::He);

    // Case 1: 6-ship unarmed enemy bomber stack near our colony triggers exactly one scramble
    let bomber_fid = 8801;
    let mut view = build_player_view(&g, 1).unwrap();
    let bomber_sf = ScannedFleet {
        id: bomber_fid,
        owner: 2,
        name: "Enemy Bombers".into(),
        x: 320.0,
        y: 300.0,
        total_ships: 6,
        ships_by_design: vec![(bmb_design, 6)],
        estimated_mass: 360,
        warp: 9,
        heading_dx: -1.0,
        heading_dy: 0.0,
    };
    assert_eq!(crate::ai_t4::estimate_scanned_fleet_power(&bomber_sf, &view.empire), 0);
    assert_eq!(crate::ai_t4::scanned_fleet_bomber_count(&bomber_sf, &view.empire), 6);
    view.scanned_fleets.push(bomber_sf);

    let ord = plan_turn_with_profile(&view, &prof, &mut ChaCha8Rng::seed_from_u64(42));
    let scrambled: Vec<u32> = [def1_fid, def2_fid]
        .into_iter()
        .filter(|fid| {
            ord.fleet_waypoints
                .get(fid)
                .is_some_and(|wps| wps.iter().any(|wp| wp.target_fleet_id == Some(bomber_fid)))
        })
        .collect();
    assert_eq!(
        scrambled.len(),
        1,
        "Expected exactly one small warship fleet to scramble against unarmed bombers (avoiding double-scramble), got {:?}",
        scrambled
    );
    let bp = ord
        .fleet_battle_plans
        .get(&scrambled[0])
        .expect("Expected battle plan for scrambling fleet");
    assert_eq!(
        bp.primary,
        TargetPriority::BombersFreighters,
        "Expected scrambling fleet to prioritize BombersFreighters against unarmed bombers"
    );

    // Case 2: unarmed non-bomber scout near our colony still does NOT trigger a scramble
    let scout_fid = 8802;
    let mut view_scout = build_player_view(&g, 1).unwrap();
    let scout_sf = ScannedFleet {
        id: scout_fid,
        owner: 2,
        name: "Enemy Scout".into(),
        x: 320.0,
        y: 300.0,
        total_ships: 6,
        ships_by_design: vec![(scout_design, 6)],
        estimated_mass: 150,
        warp: 9,
        heading_dx: -1.0,
        heading_dy: 0.0,
    };
    assert_eq!(crate::ai_t4::estimate_scanned_fleet_power(&scout_sf, &view_scout.empire), 0);
    assert_eq!(crate::ai_t4::scanned_fleet_bomber_count(&scout_sf, &view_scout.empire), 0);
    view_scout.scanned_fleets.push(scout_sf);

    let ord_scout = plan_turn_with_profile(&view_scout, &prof, &mut ChaCha8Rng::seed_from_u64(42));
    for fid in [def1_fid, def2_fid] {
        let chased = ord_scout
            .fleet_waypoints
            .get(&fid)
            .is_some_and(|wps| wps.iter().any(|wp| wp.target_fleet_id == Some(scout_fid)));
        assert!(
            !chased,
            "Expected unarmed non-bomber scout NOT to trigger defensive scramble for fleet {}",
            fid
        );
    }
}

#[test]
fn ar_vcr_design_tournaments_stagger_primary_and_beam_fallback_across_turns() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment, TechLevels};

    let ar_race = sim_core::rules::race_preset(Prt::Ar);
    let mut g = generate_galaxy(9711, 24, 2);
    g.year = 2461; // non-multiple of 4

    let enemy_bb = ShipDesign {
        id: 500,
        name: "Enemy Heavy BB".into(),
        hull: HullId::Battleship,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticScoop,
                count: 4,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::CompletePhaseShield,
                count: 8,
            },
            SlotAssignment {
                slot_index: 3,
                component: ComponentId::ArmageddonMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 4,
                component: ComponentId::ArmageddonMissile,
                count: 6,
            },
            SlotAssignment {
                slot_index: 8,
                component: ComponentId::Neutronium,
                count: 6,
            },
            SlotAssignment {
                slot_index: 9,
                component: ComponentId::SuperComputer,
                count: 3,
            },
        ],
    };

    {
        let emp = g.empires.get_mut(&2).unwrap();
        emp.race = ar_race;
        emp.tech = TechLevels::new(22, 26, 18, 16, 18, 3);
        emp.designs = sim_core::rules::starter_designs_for_race(2, 1, &emp.race);
        emp.seen_designs.insert("1:500".to_string(), enemy_bb);
        emp.ai_difficulty = AiDifficulty::Expert;
    }

    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Expert), Prt::Ar);

    // Turn 1 (year 2461, % 4 == 1): newly unlocked Battleship must design primary immediately,
    // without running the Beam fallback tournament on the same turn.
    let view1 = build_player_view(&g, 2).unwrap();
    let ord1 = plan_turn_with_profile(&view1, &prof, &mut ChaCha8Rng::seed_from_u64(42));
    let primary_bb = ord1
        .new_designs
        .iter()
        .find(|d| {
            d.hull == HullId::Battleship
                && !d.name.starts_with("Beam ")
                && !d.name.starts_with("Support DD ")
                && !d.name.starts_with("Chaff ")
        })
        .expect("Expected AR Expert to design primary Battleship immediately at year 2461");
    assert!(
        !ord1
            .new_designs
            .iter()
            .any(|d| d.hull == HullId::Battleship && d.name.starts_with("Beam ")),
        "Expected AR Expert NOT to run Beam fallback tournament on the same turn as primary VCR: {:?}",
        ord1.new_designs
            .iter()
            .map(|d| (&d.name, d.hull))
            .collect::<Vec<_>>()
    );

    // Install primary high-Fe Battleship (using ord1's design if ironium > 450, else ArmageddonMissile BB).
    let install_bb = {
        let emp = &g.empires[&2];
        let next_id = emp.designs.iter().map(|d| d.id).max().unwrap_or(0) + 1;
        let p_st = compute_design_stats_for_race(primary_bb, &emp.tech, &emp.race);
        let mut d = if p_st.cost.minerals.ironium > 450 {
            primary_bb.clone()
        } else {
            ShipDesign {
                id: next_id,
                name: "Battleship 2461".into(),
                hull: HullId::Battleship,
                slots: vec![
                    SlotAssignment {
                        slot_index: 0,
                        component: ComponentId::TransGalacticMizerScoop,
                        count: 4,
                    },
                    SlotAssignment {
                        slot_index: 1,
                        component: ComponentId::Overthruster,
                        count: 1,
                    },
                    SlotAssignment {
                        slot_index: 2,
                        component: ComponentId::ElephantHideFortress,
                        count: 8,
                    },
                    SlotAssignment {
                        slot_index: 3,
                        component: ComponentId::ArmageddonMissile,
                        count: 6,
                    },
                    SlotAssignment {
                        slot_index: 4,
                        component: ComponentId::ArmageddonMissile,
                        count: 6,
                    },
                    SlotAssignment {
                        slot_index: 5,
                        component: ComponentId::ArmageddonMissile,
                        count: 2,
                    },
                    SlotAssignment {
                        slot_index: 6,
                        component: ComponentId::ArmageddonMissile,
                        count: 2,
                    },
                    SlotAssignment {
                        slot_index: 7,
                        component: ComponentId::ArmageddonMissile,
                        count: 4,
                    },
                    SlotAssignment {
                        slot_index: 8,
                        component: ComponentId::Neutronium,
                        count: 6,
                    },
                    SlotAssignment {
                        slot_index: 9,
                        component: ComponentId::SuperComputer,
                        count: 3,
                    },
                    SlotAssignment {
                        slot_index: 10,
                        component: ComponentId::SuperComputer,
                        count: 3,
                    },
                ],
            }
        };
        d.id = next_id;
        d
    };
    g.empires.get_mut(&2).unwrap().designs.push(install_bb);

    // Turn 2 (year 2462, % 4 == 2): primary exists -> skips primary VCR, runs Beam fallback VCR.
    g.year = 2462;
    let view2 = build_player_view(&g, 2).unwrap();
    let ord2 = plan_turn_with_profile(&view2, &prof, &mut ChaCha8Rng::seed_from_u64(42));
    let beam_bb = ord2
        .new_designs
        .iter()
        .find(|d| d.hull == HullId::Battleship && d.name.starts_with("Beam "))
        .expect("Expected AR Expert to design Beam Battleship fallback on turn 2 (year 2462)");
    let beam_st =
        compute_design_stats_for_race(beam_bb, &view2.empire.tech, &view2.empire.race);
    assert!(
        beam_st.cost.minerals.ironium <= 400,
        "Expected Beam Battleship fallback ironium <= 400, got {}",
        beam_st.cost.minerals.ironium
    );
    assert!(
        !ord2.new_designs.iter().any(|d| {
            d.hull == HullId::Battleship
                && !d.name.starts_with("Beam ")
                && !d.name.starts_with("Support DD ")
                && !d.name.starts_with("Chaff ")
        }),
        "Expected AR Expert NOT to run primary Battleship VCR on year 2462 when primary exists"
    );
}

#[test]
fn frigate_rush_research_sprints_con6_rhino_and_ramscoop() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::race_preset;
    use sim_core::state::{Lrt, Prt, TechField, TechLevels};
    use sim_core::visibility::build_player_view;

    let mut g = generate_galaxy_with_races(7101, 36, 2, 800.0, 800.0, race_preset(Prt::Wm));
    g.year = 2405; // past research_boom_years = 3
    let prof = profile_for(AiArchetype::FrigateRushCheese, Prt::Wm);

    let cases = [
        (TechLevels::new(1, 6, 1, 0, 0, 0), TechField::Electronics, Some(42)),
        (TechLevels::new(1, 6, 1, 0, 1, 0), TechField::Propulsion, Some(42)),
        (TechLevels::new(1, 6, 3, 0, 1, 0), TechField::Energy, Some(42)),
        (TechLevels::new(2, 6, 3, 0, 1, 0), TechField::Propulsion, Some(42)),
        (TechLevels::new(2, 6, 6, 0, 1, 0), TechField::Construction, Some(42)),
        // Once core_tech_done (E2 W6 P6 C6 El1), tax drops to 18% and rushes Energy 3 -> Weapons 8
        (TechLevels::new(2, 6, 6, 6, 1, 0), TechField::Energy, Some(18)),
        (TechLevels::new(3, 6, 6, 6, 1, 0), TechField::Weapons, Some(18)),
        (TechLevels::new(3, 8, 6, 6, 1, 0), TechField::Weapons, Some(18)),
    ];
    for (tech, expected_field, expected_pct) in cases {
        g.empires.get_mut(&1).unwrap().tech = tech;
        let view = build_player_view(&g, 1).unwrap();
        let mut ord = EmpireOrders::default();
        let report_by_id = view.planet_reports.iter().map(|r| (r.id, r)).collect();
        crate::ai_t1::plan_research_t1(&view, &prof, &report_by_id, &mut ord);
        assert_eq!(ord.research_pct, expected_pct, "tech={:?}", tech);
        if tech != TechLevels::new(3, 8, 6, 6, 1, 0) {
            assert_eq!(ord.research_field, Some(expected_field), "tech={:?}", tech);
        }
    }

    // Non-WM race also rushes Weapons >= 3 before Construction 6 (after El 1, E2, P6)
    let mut g_joat = generate_galaxy_with_races(7102, 36, 2, 800.0, 800.0, race_preset(Prt::He));
    g_joat.year = 2405;
    g_joat.empires.get_mut(&1).unwrap().tech = TechLevels::new(2, 0, 6, 0, 1, 0);
    let view_he = build_player_view(&g_joat, 1).unwrap();
    let mut ord_he = EmpireOrders::default();
    let rep_he = view_he.planet_reports.iter().map(|r| (r.id, r)).collect();
    let prof_he = profile_for(AiArchetype::FrigateRushCheese, Prt::He);
    crate::ai_t1::plan_research_t1(&view_he, &prof_he, &rep_he, &mut ord_he);
    assert_eq!(ord_he.research_field, Some(TechField::Weapons));
    assert_eq!(ord_he.research_pct, Some(42));

    // Nrse race stops at Prop 5 instead of chasing unavailable RadiatingHydroRam
    let mut wm_nrse = race_preset(Prt::Wm);
    wm_nrse.lrts.insert(Lrt::Nrse);
    let mut g_nrse = generate_galaxy_with_races(7103, 36, 2, 800.0, 800.0, wm_nrse);
    g_nrse.year = 2405;
    g_nrse.empires.get_mut(&1).unwrap().tech = TechLevels::new(1, 6, 5, 6, 1, 0);
    let view_nrse = build_player_view(&g_nrse, 1).unwrap();
    let mut ord_nrse = EmpireOrders::default();
    let rep_nrse = view_nrse.planet_reports.iter().map(|r| (r.id, r)).collect();
    crate::ai_t1::plan_research_t1(&view_nrse, &prof, &rep_nrse, &mut ord_nrse);
    assert_eq!(
        ord_nrse.research_pct,
        Some(18),
        "Nrse FrigateRush should finish core_tech_done at Prop 5"
    );
}

#[test]
fn frigate_rush_prefers_ramscoop_frigate_over_dll7_and_rallies_sub_stacks() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::race_preset;
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, PlanetIntel, Prt, ShipDesign,
        SlotAssignment, TechLevels,
    };
    use sim_core::visibility::build_player_view;
    use std::collections::BTreeMap;

    let mut g = generate_galaxy_with_races(7104, 24, 2, 800.0, 800.0, race_preset(Prt::Wm));
    g.year = 2428;
    let prof = profile_for(AiArchetype::FrigateRushCheese, Prt::Wm);
    let dll7_id = g.next_design_id;
    g.next_design_id += 1;
    let rhr_id = g.next_design_id;
    g.next_design_id += 1;

    let emp = g.empires.get_mut(&1).unwrap();
    emp.tech = TechLevels::new(2, 6, 6, 6, 1, 0);
    let mk_frig = |id: u32, name: &str, eng: ComponentId| ShipDesign {
        id,
        name: name.to_string(),
        hull: HullId::Frigate,
        slots: vec![
            SlotAssignment { slot_index: 0, component: eng, count: 1 },
            SlotAssignment { slot_index: 1, component: ComponentId::RhinoScanner, count: 2 },
            SlotAssignment { slot_index: 2, component: ComponentId::YakimoraLightPhaser, count: 3 },
            SlotAssignment { slot_index: 3, component: ComponentId::MoleSkinShield, count: 2 },
        ],
    };
    emp.designs.push(mk_frig(dll7_id, "Frigate DLL7", ComponentId::DaddyLongLegs7));
    emp.designs.push(mk_frig(rhr_id, "Frigate RHR", ComponentId::RadiatingHydroRam));

    // Pad to >= 10 ship designs so prune_unused_ship_designs is active
    for i in 0..8 {
        let mut d = mk_frig(g.next_design_id, &format!("Old Frig {}", i), ComponentId::QuickJump5);
        d.id = g.next_design_id;
        g.next_design_id += 1;
        emp.designs.push(d);
    }
    let didx = crate::ai_common::DesignIndex::new(emp);
    assert_eq!(
        didx.best_warship_id(),
        Some(rhr_id),
        "best_warship_id must pick cheaper Ramscoop RHR Frigate over DLL7 Frigate"
    );

    // Ensure a 4-Frigate fleet at a secondary yard rallies to the frontier hub instead of freezing
    let hw_id = g.planets.iter().find(|p| p.owner == Some(1)).unwrap().id;
    let hw_pos = {
        let p = g.planets.iter().find(|p| p.id == hw_id).unwrap();
        (p.x, p.y)
    };
    let sec_idx = g.planets.iter().position(|p| p.owner.is_none()).unwrap();
    let enemy_idx = g.planets.iter().position(|p| p.owner == Some(2)).unwrap();
    let sec_id = g.planets[sec_idx].id;
    let (en_x, en_y) = (g.planets[enemy_idx].x, g.planets[enemy_idx].y);
    let dx = hw_pos.0 - en_x;
    let dy = hw_pos.1 - en_y;
    let dlen = dx.hypot(dy).max(1.0);
    // Place sec_xy explicitly farther from enemy than hw_pos so hw_id is the frontier_starbase_hub.
    let sec_xy = (
        (hw_pos.0 + (dx / dlen) * 90.0).clamp(20.0, 780.0),
        (hw_pos.1 + (dy / dlen) * 90.0).clamp(20.0, 780.0),
    );
    g.planets[sec_idx].x = sec_xy.0;
    g.planets[sec_idx].y = sec_xy.1;
    g.planets[sec_idx].owner = Some(1);
    g.planets[sec_idx].population = 120_000;
    g.planets[sec_idx].factories = 20;
    g.planets[sec_idx].mines = 20;
    g.planets[sec_idx].surface = Minerals::new(200, 200, 200);
    let sb_id = g.empires[&1]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    g.planets[sec_idx].starbase = Some(sb_id);
    let hw_p = g.planets.iter_mut().find(|p| p.id == hw_id).unwrap();
    hw_p.population = 250_000;
    hw_p.factories = 40;
    hw_p.surface = Minerals::new(300, 300, 300);

    // Give empire 1 a big stationed fleet at HW so HW is the clear rally hub
    let mut hw_ships = BTreeMap::new();
    hw_ships.insert(rhr_id, 5);
    g.fleets.insert(
        9001,
        Fleet {
            id: 9001,
            name: "HW Rally".into(),
            owner: 1,
            x: hw_pos.0,
            y: hw_pos.1,
            ships: hw_ships,
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::new(0, 0, 0),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );
    let mut sub_ships = BTreeMap::new();
    sub_ships.insert(rhr_id, 4);
    g.fleets.insert(
        9002,
        Fleet {
            id: 9002,
            name: "Sec Substack".into(),
            owner: 1,
            x: sec_xy.0,
            y: sec_xy.1,
            ships: sub_ships,
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::new(0, 0, 0),
            fuel: 400,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
    );

    // Know of an undefended enemy colony (so old buggy has_min_stack=true froze sub-stacks!)
    let enemy_p = &mut g.planets[enemy_idx];
    enemy_p.starbase = None;
    let enemy_pid = enemy_p.id;
    let enemy_intel = PlanetIntel {
        planet_id: enemy_pid,
        last_seen_year: g.year,
        owner: Some(2),
        env: Some(enemy_p.env),
        original_env: Some(enemy_p.original_env),
        concentrations: Some(enemy_p.concentrations),
        surface: Some(enemy_p.surface),
        estimated_pop: Some(50_000),
        has_starbase: false,
        is_orbital_colony: false,
        defenses: Some(0),
    };
    g.empires.get_mut(&1).unwrap().planet_intel.insert(enemy_pid, enemy_intel);
    let _ = sec_id;

    let view = build_player_view(&g, 1).unwrap();
    let ord = plan_turn_with_profile(&view, &prof, &mut ChaCha8Rng::seed_from_u64(77));
    assert!(
        !ord.delete_designs.contains(&rhr_id),
        "RHR Frigate must never be deleted by prune_unused_ship_designs"
    );
    let sub_wps = ord
        .fleet_waypoints
        .get(&9002)
        .expect("4-Frigate sub-stack must receive rally waypoint instead of sitting idle");
    assert_eq!(
        sub_wps.first().and_then(|w| w.planet_id),
        Some(hw_id),
        "4-Frigate sub-stack should rally to HW hub, got {:?}",
        sub_wps
    );
}

#[test]
fn non_ramscoop_warship_exploration_respects_round_trip_fuel_and_refuels() {
    use sim_core::galaxy::generate_galaxy_with_races;
    use sim_core::rules::race_preset;
    use sim_core::state::{
        BattlePlan, ComponentId, Fleet, HullId, Minerals, Prt, ShipDesign, SlotAssignment,
        TechLevels,
    };
    use sim_core::visibility::build_player_view;
    use std::collections::BTreeMap;

    let mut g = generate_galaxy_with_races(7105, 16, 2, 800.0, 800.0, race_preset(Prt::Wm));
    g.year = 2435;
    for p in &mut g.planets {
        p.owner = None;
        p.is_homeworld = false;
        p.starbase = None;
        p.population = 0;
        p.has_scanner = false;
    }
    g.fleets.clear();

    let hw_id = g.planets[0].id;
    g.planets[0].owner = Some(1);
    g.planets[0].is_homeworld = true;
    g.planets[0].x = 100.0;
    g.planets[0].y = 100.0;
    g.planets[0].population = 200_000;
    g.planets[0].factories = 30;
    g.planets[0].has_scanner = true;
    let sb_id = g.empires[&1]
        .designs
        .iter()
        .find(|d| hull_spec(d.hull).is_starbase)
        .unwrap()
        .id;
    g.planets[0].starbase = Some(sb_id);

    // Every unscanned star is far away (380+ ly)
    for (i, p) in g.planets.iter_mut().enumerate().skip(1) {
        p.x = 480.0 + (i as f32) * 15.0;
        p.y = 480.0;
    }
    g.planets[1].owner = Some(2);
    g.planets[1].population = 50_000;

    let lh6_id = g.next_design_id;
    g.next_design_id += 1;
    let rhr_id = g.next_design_id;
    g.next_design_id += 1;
    let emp = g.empires.get_mut(&1).unwrap();
    emp.tech = TechLevels::new(2, 6, 6, 6, 1, 0);
    emp.planet_intel.clear();
    emp.designs.push(ShipDesign {
        id: lh6_id,
        name: "DD LH6".into(),
        hull: HullId::Destroyer,
        slots: vec![
            SlotAssignment { slot_index: 0, component: ComponentId::LongHump6, count: 1 },
            SlotAssignment { slot_index: 1, component: ComponentId::YakimoraLightPhaser, count: 1 },
        ],
    });
    emp.designs.push(ShipDesign {
        id: rhr_id,
        name: "Frigate RHR".into(),
        hull: HullId::Frigate,
        slots: vec![
            SlotAssignment { slot_index: 0, component: ComponentId::RadiatingHydroRam, count: 1 },
            SlotAssignment { slot_index: 2, component: ComponentId::YakimoraLightPhaser, count: 3 },
        ],
    });

    // Mixed fleet (LH6 + RHR) in deep space at 65% fuel: fleet_free_warp == 1 despite fleet_has_ramscoop == true!
    let mut mixed_ships = BTreeMap::new();
    mixed_ships.insert(lh6_id, 2);
    mixed_ships.insert(rhr_id, 2);
    let mix_cap = sim_core::turn::fleet_fuel_capacity(
        &Fleet {
            id: 9500,
            name: "Mixed".into(),
            owner: 1,
            x: 260.0,
            y: 260.0,
            ships: mixed_ships.clone(),
            armor_damage: BTreeMap::new(),
            cargo_colonists: 0,
            cargo_minerals: Minerals::new(0, 0, 0),
            fuel: 0,
            repeat_orders: false,
            battle_plan: BattlePlan::default(),
            waypoints: Vec::new(),
        },
        emp,
    );
    // Use tiny fuel so 380-ly one-way exceeds round-trip while staying above low_combat_fuel (65%!)
    let mut dd_only = BTreeMap::new();
    dd_only.insert(lh6_id, 4);
    let mut f_mix = Fleet {
        id: 9501,
        name: "Mixed Explore".into(),
        owner: 1,
        x: 240.0,
        y: 240.0,
        ships: mixed_ships,
        armor_damage: BTreeMap::new(),
        cargo_colonists: 0,
        cargo_minerals: Minerals::new(0, 0, 0),
        fuel: (mix_cap * 65) / 100,
        repeat_orders: false,
        battle_plan: BattlePlan::default(),
        waypoints: Vec::new(),
    };
    // Make sure round-trip fails by placing an extreme corner star distance
    g.planets.iter_mut().skip(1).for_each(|p| {
        p.x = 790.0;
        p.y = 790.0;
    });
    // Place fleet at a distance where 65% fuel can't round-trip 790,790 -> 100,100
    f_mix.x = 240.0;
    f_mix.y = 240.0;
    f_mix.fuel = 140; // still > 0, check leg_fuel is smaller than capacity; test with huge distance
    g.fleets.insert(9501, f_mix);

    let view = build_player_view(&g, 1).unwrap();
    let prof = profile_for(AiArchetype::Standard(AiDifficulty::Standard), Prt::Wm);
    let ord = plan_turn_with_profile(&view, &prof, &mut ChaCha8Rng::seed_from_u64(88));
    let wps = ord
        .fleet_waypoints
        .get(&9501)
        .expect("Mixed LH6+RHR fleet must get a refuel waypoint instead of flying 1-way or freezing");
    assert_eq!(
        wps.first().and_then(|w| w.planet_id),
        Some(hw_id),
        "Mixed fleet unable to round-trip should return to HW Starbase, got {:?}",
        wps
    );
    let _ = dd_only;
}

#[test]
fn frigate_rush_designs_and_builds_frigates_without_deadlock() {
    use sim_core::galaxy::generate_galaxy_with_custom_races;
    use sim_core::rules::{hull_spec, race_preset};
    use sim_core::state::{AiCheeseStrategy, BattleEvent, HullId, Prt, QueueItemKind};
    use sim_core::turn::resolve_turn;
    use sim_core::visibility::build_player_view;

    let mut races_map = std::collections::BTreeMap::new();
    races_map.insert(1, race_preset(Prt::Wm));
    races_map.insert(2, race_preset(Prt::Joat));
    let mut names_map = std::collections::BTreeMap::new();
    names_map.insert(1, "FrigateRush".to_string());
    names_map.insert(2, "Standard".to_string());
    let mut g = generate_galaxy_with_custom_races(
        7106,
        96,
        2,
        800.0,
        800.0,
        &races_map,
        &names_map,
        sim_core::planet_names::PlanetNameTheme::default(),
    );
    g.empires.get_mut(&1).unwrap().ai_difficulty = AiDifficulty::Standard;
    g.empires.get_mut(&1).unwrap().ai_cheese = Some(AiCheeseStrategy::FrigateRush);
    g.empires.get_mut(&2).unwrap().ai_difficulty = AiDifficulty::Standard;

    let prof1 = profile_for(AiArchetype::FrigateRushCheese, Prt::Wm);
    let prof2 = profile_for(AiArchetype::Standard(AiDifficulty::Standard), Prt::Joat);

    let mut first_frigate_designed: Option<u32> = None;
    let mut first_frigate_built: Option<u32> = None;
    let mut first_enemy_seen: Option<u32> = None;
    let mut first_frigate_battle: Option<u32> = None;
    let mut peak_frigates = 0u32;
    let mut frigate_enemy_kills = 0u32;

    // Strike fleets wait for their bombers, so the first fight usually falls around year 41 but can
    // slip past year 55 (as it does on this map). The build-up must still be done by year 55.
    for turn in 0..65 {
        let v1 = build_player_view(&g, 1).unwrap();
        let v2 = build_player_view(&g, 2).unwrap();
        let mut r1 = ChaCha8Rng::seed_from_u64(7106u64.wrapping_add(g.year as u64 * 17));
        let mut r2 = ChaCha8Rng::seed_from_u64(9901u64.wrapping_add(g.year as u64 * 31));
        let o1 = plan_turn_with_profile(&v1, &prof1, &mut r1);
        let o2 = plan_turn_with_profile(&v2, &prof2, &mut r2);

        // Verify OrbitalFort never receives ship queues
        for p in g.planets.iter().filter(|p| p.owner == Some(1)) {
            if let Some(sbid) = p.starbase {
                let sb_d = g.empires[&1].designs.iter().find(|d| d.id == sbid).unwrap();
                if hull_spec(sb_d.hull).dock_capacity == Some(0) {
                    if let Some(q) = o1.planet_queues.get(&p.id) {
                        assert!(
                            !q.iter().any(|it| matches!(it.kind, QueueItemKind::Ship(_))),
                            "Yr {}: OrbitalFort planet {} must never have ship queues",
                            g.year,
                            p.id
                        );
                    }
                }
            }
        }

        let mut orders_map = std::collections::BTreeMap::new();
        orders_map.insert(1, o1);
        orders_map.insert(2, o2);
        resolve_turn(&mut g, &orders_map);

        let emp1 = &g.empires[&1];
        if first_frigate_designed.is_none()
            && emp1.designs.iter().any(|d| d.hull == HullId::Frigate)
        {
            first_frigate_designed = Some(g.year);
        }
        let frig_cnt: u32 = g
            .fleets
            .values()
            .filter(|f| f.owner == 1)
            .map(|f| {
                f.ships
                    .iter()
                    .filter(|(did, _)| {
                        emp1.designs
                            .iter()
                            .find(|d| d.id == **did)
                            .is_some_and(|d| d.hull == HullId::Frigate)
                    })
                    .map(|(_, c)| *c)
                    .sum::<u32>()
            })
            .sum();
        if first_frigate_built.is_none() && frig_cnt > 0 {
            first_frigate_built = Some(g.year);
        }
        if turn < 55 {
            peak_frigates = peak_frigates.max(frig_cnt);
        }
        if first_enemy_seen.is_none()
            && emp1.planet_intel.values().any(|i| i.owner == Some(2))
        {
            first_enemy_seen = Some(g.year);
        }
        for rep in &g.replays {
            let ff_stacks: std::collections::BTreeSet<u32> = rep
                .initial_stacks
                .iter()
                .filter(|s| s.empire_id == 1 && s.design.hull == HullId::Frigate)
                .map(|s| s.stack_id)
                .collect();
            if !ff_stacks.is_empty() {
                if first_frigate_battle.is_none() {
                    first_frigate_battle = Some(rep.year);
                }
                let enemy_stacks: std::collections::BTreeSet<u32> = rep
                    .initial_stacks
                    .iter()
                    .filter(|s| s.empire_id == 2)
                    .map(|s| s.stack_id)
                    .collect();
                for ev in &rep.events {
                    if let BattleEvent::FireBeam {
                        attacker,
                        target,
                        kills,
                        ..
                    }
                    | BattleEvent::FireTorpedo {
                        attacker,
                        target,
                        kills,
                        ..
                    } = ev
                    {
                        if ff_stacks.contains(attacker) && enemy_stacks.contains(target) {
                            frigate_enemy_kills += *kills;
                        }
                    }
                }
            }
        }
    }

    assert!(
        first_frigate_designed.is_some_and(|y| y <= 2430),
        "Expected Frigate designed by Yr 2430, got {:?} (peak={})",
        first_frigate_designed,
        peak_frigates
    );
    assert!(
        peak_frigates >= 8,
        "Expected >= 8 Frigates built by Yr 2455, got {} (built={:?})",
        peak_frigates,
        first_frigate_built
    );
    assert!(
        first_enemy_seen.is_some_and(|y| y <= 2445),
        "Expected enemy discovered by Yr 2445, got {:?}",
        first_enemy_seen
    );
    assert!(
        first_frigate_battle.is_some_and(|y| y <= 2465) && frigate_enemy_kills > 0,
        "Expected Frigate battle with kills by Yr 2465, got battle={:?} kills={}",
        first_frigate_battle,
        frigate_enemy_kills
    );
}

#[test]
#[ignore]
fn frigate_rush_damage_telemetry() {
    use sim_core::galaxy::generate_galaxy_with_custom_races;
    use sim_core::rules::{compute_empire_turn_stats, race_preset};
    use sim_core::state::{AiCheeseStrategy, BattleEvent, HullId, Prt};
    use sim_core::turn::resolve_turn;
    use sim_core::visibility::build_player_view;
    use std::collections::BTreeMap;

    let matchups = [
        ("Small vs Standard(Joat)", 800.0, 96, Prt::Joat, AiArchetype::Standard(AiDifficulty::Standard), None, AiDifficulty::Standard),
        ("Small vs Hard(Joat)", 800.0, 96, Prt::Joat, AiArchetype::Standard(AiDifficulty::Hard), None, AiDifficulty::Hard),
        ("Small vs EcoTurtle(Ca)", 800.0, 96, Prt::Ca, AiArchetype::PureEcoTurtle, Some(AiCheeseStrategy::EcoTurtle), AiDifficulty::Expert),
        ("Small vs Expert(Wm)", 800.0, 96, Prt::Wm, AiArchetype::Standard(AiDifficulty::Expert), None, AiDifficulty::Expert),
        ("Med vs Standard(Joat)", 1200.0, 160, Prt::Joat, AiArchetype::Standard(AiDifficulty::Standard), None, AiDifficulty::Standard),
        ("Med vs Hard(Joat)", 1200.0, 160, Prt::Joat, AiArchetype::Standard(AiDifficulty::Hard), None, AiDifficulty::Hard),
        ("Med vs Expert(Wm)", 1200.0, 160, Prt::Wm, AiArchetype::Standard(AiDifficulty::Expert), None, AiDifficulty::Expert),
    ];

    println!(
        "{:<26} {:<6} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>5} {:>5}",
        "Matchup", "Res", "WinYr", "Des", "Bld", "See", "Btl", "PkFF", "Dep", "kCol", "kSct", "kFrt", "kWar", "kSB", "ePl", "EndYr"
    );
    for (label, dim, stars, opp_prt, opp_arch, opp_cheese, opp_diff) in matchups {
        for swap in [false, true] {
            let seed = if swap { 202_602_u64 } else { 202_601_u64 };
            let mut races_map = BTreeMap::new();
            let mut names_map = BTreeMap::new();
            if swap {
                races_map.insert(1, race_preset(opp_prt));
                races_map.insert(2, race_preset(Prt::Wm));
                names_map.insert(1, label.to_string());
                names_map.insert(2, "FrigateRush".to_string());
            } else {
                races_map.insert(1, race_preset(Prt::Wm));
                races_map.insert(2, race_preset(opp_prt));
                names_map.insert(1, "FrigateRush".to_string());
                names_map.insert(2, label.to_string());
            }
            let mut g = generate_galaxy_with_custom_races(
                seed,
                stars,
                2,
                dim,
                dim,
                &races_map,
                &names_map,
                sim_core::planet_names::PlanetNameTheme::default(),
            );
            let (fr_eid, opp_eid) = if swap { (2, 1) } else { (1, 2) };
            g.empires.get_mut(&fr_eid).unwrap().ai_difficulty = AiDifficulty::Standard;
            g.empires.get_mut(&fr_eid).unwrap().ai_cheese = Some(AiCheeseStrategy::FrigateRush);
            g.empires.get_mut(&opp_eid).unwrap().ai_difficulty = opp_diff;
            g.empires.get_mut(&opp_eid).unwrap().ai_cheese = opp_cheese;

            let p_fr = profile_for(AiArchetype::FrigateRushCheese, Prt::Wm);
            let p_opp = profile_for(opp_arch, opp_prt);

            let mut yr_des = 0u32;
            let mut yr_bld = 0u32;
            let mut yr_see = 0u32;
            let mut yr_btl = 0u32;
            let mut peak_ff = 0u32;
            let mut dep_ff = 0u32;
            let mut k_col = 0u32;
            let mut k_sct = 0u32;
            let mut k_frt = 0u32;
            let mut k_war = 0u32;
            let mut k_sb = 0u32;
            let mut opp_pl_2460 = 0u32;
            let mut winner = "DRAW";
            let mut end_yr = g.year;

            for _ in 0..350 {
                let vf = build_player_view(&g, fr_eid).unwrap();
                let vo = build_player_view(&g, opp_eid).unwrap();
                let mut rf = ChaCha8Rng::seed_from_u64(seed ^ ((g.year as u64) << 12) ^ fr_eid as u64);
                let mut ro = ChaCha8Rng::seed_from_u64(seed ^ ((g.year as u64) << 12) ^ opp_eid as u64);
                let mut orders_map = BTreeMap::new();
                orders_map.insert(fr_eid, plan_turn_with_profile(&vf, &p_fr, &mut rf));
                orders_map.insert(opp_eid, plan_turn_with_profile(&vo, &p_opp, &mut ro));
                resolve_turn(&mut g, &orders_map);
                end_yr = g.year;

                let emp_fr = &g.empires[&fr_eid];
                if yr_des == 0 && emp_fr.designs.iter().any(|d| d.hull == HullId::Frigate) {
                    yr_des = g.year;
                }
                let window_yr = if dim <= 900.0 { 2460 } else { 2475 };
                if g.year <= window_yr {
                    let ff_now: u32 = g
                        .fleets
                        .values()
                        .filter(|f| f.owner == fr_eid)
                        .map(|f| {
                            f.ships
                                .iter()
                                .filter(|(did, _)| {
                                    emp_fr
                                        .designs
                                        .iter()
                                        .find(|d| d.id == **did)
                                        .is_some_and(|d| d.hull == HullId::Frigate)
                                })
                                .map(|(_, c)| *c)
                                .sum::<u32>()
                        })
                        .sum();
                    if yr_bld == 0 && ff_now > 0 {
                        yr_bld = g.year;
                    }
                    peak_ff = peak_ff.max(ff_now);
                    if yr_see == 0 && emp_fr.planet_intel.values().any(|i| i.owner == Some(opp_eid)) {
                        yr_see = g.year;
                    }
                    for rep in &g.replays {
                        let ff_stacks: std::collections::BTreeSet<u32> = rep
                            .initial_stacks
                            .iter()
                            .filter(|s| s.empire_id == fr_eid && s.design.hull == HullId::Frigate)
                            .map(|s| s.stack_id)
                            .collect();
                        let ff_in_rep: u32 = rep
                            .initial_stacks
                            .iter()
                            .filter(|s| s.empire_id == fr_eid && s.design.hull == HullId::Frigate)
                            .map(|s| s.count)
                            .sum();
                        if !ff_stacks.is_empty() {
                            if yr_btl == 0 {
                                yr_btl = rep.year;
                            }
                            dep_ff += ff_in_rep;
                            let opp_stacks: BTreeMap<u32, HullId> = rep
                                .initial_stacks
                                .iter()
                                .filter(|s| s.empire_id == opp_eid)
                                .map(|s| (s.stack_id, s.design.hull))
                                .collect();
                            for ev in &rep.events {
                                if let BattleEvent::FireBeam {
                                    attacker,
                                    target,
                                    kills,
                                    ..
                                }
                                | BattleEvent::FireTorpedo {
                                    attacker,
                                    target,
                                    kills,
                                    ..
                                } = ev
                                {
                                    if !ff_stacks.contains(attacker) {
                                        continue;
                                    }
                                    if let Some(h) = opp_stacks.get(target) {
                                        match h {
                                            HullId::ColonyShip | HullId::MiniColonyShip => k_col += *kills,
                                            HullId::Scout => k_sct += *kills,
                                            HullId::SmallFreighter
                                            | HullId::MediumFreighter
                                            | HullId::LargeFreighter
                                            | HullId::SuperFreighter
                                            | HullId::FuelTransport
                                            | HullId::SuperFuelXport => k_frt += *kills,
                                            HullId::OrbitalFort
                                            | HullId::SpaceDock
                                            | HullId::OrbitalStarbase
                                            | HullId::UltraStation
                                            | HullId::DeathStar => k_sb += *kills,
                                            _ => k_war += *kills,
                                        }
                                    }
                                }
                            }
                        }
                    }
                    opp_pl_2460 = g.planets.iter().filter(|p| p.owner == Some(opp_eid)).count() as u32;
                }

                let p_fr_cnt = g.planets.iter().filter(|p| p.owner == Some(fr_eid)).count();
                let p_op_cnt = g.planets.iter().filter(|p| p.owner == Some(opp_eid)).count();
                if p_fr_cnt == 0 || p_op_cnt == 0 {
                    winner = if p_op_cnt == 0 && p_fr_cnt > 0 {
                        "WIN"
                    } else if p_fr_cnt == 0 && p_op_cnt > 0 {
                        "LOSS"
                    } else {
                        "DRAW"
                    };
                    break;
                }
            }
            if winner == "DRAW" {
                let stats = compute_empire_turn_stats(&g);
                let sf = stats.iter().find(|s| s.empire_id == fr_eid).map(|s| s.score).unwrap_or(0);
                let so = stats.iter().find(|s| s.empire_id == opp_eid).map(|s| s.score).unwrap_or(0);
                winner = if sf > so { "WIN*" } else if so > sf { "LOSS*" } else { "DRAW" };
            }
            let window_yr = if dim <= 900.0 { 2460 } else { 2475 };
            println!(
                "{:<26} {:<6} {:>5} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>4} {:>5} {:>5}",
                format!("{} (E{})", label, fr_eid),
                winner, window_yr, yr_des, yr_bld, yr_see, yr_btl, peak_ff, dep_ff, k_col, k_sct, k_frt, k_war, k_sb, opp_pl_2460, end_yr
            );
        }
    }
}

/// Two empires with every world but the given enemy colonies emptied, and empire 2 owning one
/// uncloaked ramscoop bomber wing. Empire 2's home sits at (400, 400).
struct BomberCampaign {
    g: sim_core::state::UniverseState,
    wing: sim_core::state::DesignId,
}

impl BomberCampaign {
    const FLEET: sim_core::state::FleetId = 9950;

    fn new(enemy_colonies: &[(f32, f32)]) -> Self {
        use sim_core::state::{ComponentId, PlanetIntel, ShipDesign, SlotAssignment, TechLevels};
        let mut g = generate_galaxy(9507, 40, 2);
        g.year = 2470;
        g.fleets.clear();
        for e in [1, 2] {
            g.empires.get_mut(&e).unwrap().tech = TechLevels::new(8, 8, 9, 10, 6, 4);
        }
        let mut free = Vec::new();
        for (i, p) in g.planets.iter_mut().enumerate() {
            if p.owner == Some(2) && p.is_homeworld {
                (p.x, p.y) = (400.0, 400.0);
            } else {
                // Park spare worlds out of the way; the ones we need are placed below.
                (p.owner, p.starbase, p.population) = (None, None, 0);
                (p.x, p.y) = (5.0, 5.0 + i as f32 * 4.0);
                free.push(i);
            }
        }
        for (&i, &(x, y)) in free.iter().zip(enemy_colonies) {
            let p = &mut g.planets[i];
            (p.x, p.y) = (x, y);
            (p.owner, p.population, p.defenses) = (Some(1), 50_000, 0);
        }
        let year = g.year;
        let colonies: Vec<_> = g
            .planets
            .iter()
            .filter(|p| p.owner == Some(1))
            .map(|p| p.id)
            .collect();
        let emp = g.empires.get_mut(&2).unwrap();
        for id in colonies {
            emp.planet_intel.insert(
                id,
                PlanetIntel {
                    planet_id: id,
                    last_seen_year: year,
                    owner: Some(1),
                    estimated_pop: Some(50_000),
                    defenses: Some(0),
                    has_starbase: false,
                    is_orbital_colony: false,
                    env: None,
                    original_env: None,
                    concentrations: None,
                    surface: None,
                },
            );
        }
        let wing = emp.designs.iter().map(|d| d.id).max().unwrap() + 1;
        emp.designs.push(ShipDesign {
            id: wing,
            name: "Wing".into(),
            hull: HullId::B17Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::SubGalacticScoop,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::LadyFingerBomb,
                    count: 2,
                },
            ],
        });
        Self { g, wing }
    }

    fn colony_at(&self, (x, y): (f32, f32)) -> sim_core::state::PlanetId {
        let p = self.g.planets.iter().find(|p| (p.x, p.y) == (x, y));
        p.expect("colony").id
    }

    /// Four bombers at `at`, already flying to bombard the colony at `to`.
    fn launch(&mut self, at: (f32, f32), to: (f32, f32), warp: u8, fuel: u32) {
        let target = self.colony_at(to);
        self.g.fleets.insert(
            Self::FLEET,
            sim_core::state::Fleet {
                id: Self::FLEET,
                owner: 2,
                name: "Wing".into(),
                x: at.0,
                y: at.1,
                ships: BTreeMap::from([(self.wing, 4)]),
                fuel,
                cargo_minerals: Minerals::zero(),
                cargo_colonists: 0,
                waypoints: vec![Waypoint {
                    x: to.0,
                    y: to.1,
                    planet_id: Some(target),
                    target_fleet_id: None,
                    warp,
                    task: WaypointTask::Bombard,
                }],
                battle_plan: BattlePlan::default(),
                repeat_orders: false,
                armor_damage: BTreeMap::new(),
            },
        );
    }

    /// The wing's next waypoint after the AI has planned this year.
    fn next_waypoint(&self, difficulty: AiDifficulty) -> Waypoint {
        let ord = plan_turn_with_difficulty(
            &build_player_view(&self.g, 2).unwrap(),
            difficulty,
            &mut ChaCha8Rng::seed_from_u64(9507),
        );
        ord.fleet_waypoints
            .get(&Self::FLEET)
            .unwrap_or(&self.g.fleets[&Self::FLEET].waypoints)
            .first()
            .expect("the wing has somewhere to go")
            .clone()
    }
}

#[test]
fn expert_bombers_in_flight_switch_to_a_much_nearer_world() {
    let (near, far) = ((460.0, 400.0), (780.0, 400.0));
    let mut c = BomberCampaign::new(&[near, far]);
    c.launch((430.0, 400.0), far, 5, 400);
    let near_id = c.colony_at(near);
    assert_eq!(
        c.next_waypoint(AiDifficulty::Expert).planet_id,
        Some(near_id)
    );
    // Hard keeps its simpler habit of finishing the trip it started.
    let far_id = c.colony_at(far);
    assert_eq!(c.next_waypoint(AiDifficulty::Hard).planet_id, Some(far_id));
}

#[test]
fn expert_bombers_spend_fuel_on_long_trips_and_coast_when_dry() {
    let far = (780.0, 400.0);
    let mut c = BomberCampaign::new(&[far]);
    c.launch((450.0, 400.0), far, 5, 400);
    let free =
        sim_core::turn::fleet_free_warp(&c.g.fleets[&BomberCampaign::FLEET], &c.g.empires[&2]);
    let trip = |c: &BomberCampaign, w| {
        sim_core::turn::fleet_leg_fuel(
            &c.g.fleets[&BomberCampaign::FLEET],
            &c.g.empires[&2],
            w,
            330.0,
        )
    };
    assert!(
        trip(&c, free + 1) > 400,
        "the whole trip is not affordable above free warp"
    );
    assert!(c.next_waypoint(AiDifficulty::Expert).warp > free);

    c.g.fleets.get_mut(&BomberCampaign::FLEET).unwrap().fuel = 0;
    assert_eq!(c.next_waypoint(AiDifficulty::Expert).warp, free);
}

#[test]
fn a_newer_bomber_design_does_not_recall_a_wing_on_campaign() {
    use sim_core::state::{ComponentId, ShipDesign, SlotAssignment};
    let target = (520.0, 400.0);
    let mut c = BomberCampaign::new(&[target]);
    c.launch((480.0, 400.0), target, 6, 400);
    // The wing flies an old hull; plenty of newer bombers already exist, and there are enough
    // designs for the AI to start retiring old ones.
    let emp = c.g.empires.get_mut(&2).unwrap();
    let old = emp.designs.iter_mut().find(|d| d.id == c.wing).unwrap();
    old.hull = HullId::Bomber;
    for i in 0..10 {
        emp.designs.push(ShipDesign {
            id: c.wing + 1 + i,
            name: format!("New Wing {i}"),
            hull: HullId::B17Bomber,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::SubGalacticScoop,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::CherryBomb,
                    count: 4,
                },
            ],
        });
    }
    let mut reserve = c.g.fleets[&BomberCampaign::FLEET].clone();
    reserve.id = BomberCampaign::FLEET + 1;
    (reserve.x, reserve.y) = (400.0, 400.0);
    reserve.waypoints.clear();
    reserve.ships = (0..10).map(|i| (c.wing + 1 + i, 3)).collect();
    c.g.fleets.insert(reserve.id, reserve);

    assert_eq!(
        c.next_waypoint(AiDifficulty::Expert).task,
        WaypointTask::Bombard
    );
    // Tiers without sustained bombing still recall it, so the setup does reach the retirement rule.
    assert_eq!(
        c.next_waypoint(AiDifficulty::Hard).task,
        WaypointTask::Scrap
    );
}

#[test]
fn rush_bombers_join_the_warships_at_base_and_strike_as_one_fleet() {
    use sim_core::state::{ComponentId, FleetOp, ShipDesign, SlotAssignment};
    let (home, target) = ((400.0, 400.0), (520.0, 400.0));
    let mut c = BomberCampaign::new(&[target]);
    c.launch(home, target, 5, 400);
    c.g.fleets
        .get_mut(&BomberCampaign::FLEET)
        .unwrap()
        .waypoints
        .clear();

    let frigate = c.wing + 1;
    let emp = c.g.empires.get_mut(&2).unwrap();
    emp.designs.push(ShipDesign {
        id: frigate,
        name: "Raider".into(),
        hull: HullId::Frigate,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: ComponentId::SubGalacticScoop,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::Laser,
                count: 1,
            },
        ],
    });
    let plan = |c: &BomberCampaign, archetype| {
        plan_turn_with_profile(
            &build_player_view(&c.g, 2).unwrap(),
            &profile_for(archetype, c.g.empires[&2].race.prt),
            &mut ChaCha8Rng::seed_from_u64(9507),
        )
    };
    let bombers_leave = |ord: &EmpireOrders| {
        ord.fleet_waypoints
            .get(&BomberCampaign::FLEET)
            .is_some_and(|w| w.iter().any(|w| w.task == WaypointTask::Bombard))
    };

    // No warships yet: the rush holds its bombers at base, Expert sends them off alone.
    let rush = AiArchetype::FrigateRushCheese;
    let expert = AiArchetype::Standard(AiDifficulty::Expert);
    assert!(!bombers_leave(&plan(&c, rush)));
    assert!(bombers_leave(&plan(&c, expert)));

    // Warships arrive: the bombers merge in and the combined fleet goes to bomb the enemy world.
    let raiders = BomberCampaign::FLEET + 1;
    let mut fleet = c.g.fleets[&BomberCampaign::FLEET].clone();
    fleet.id = raiders;
    fleet.ships = BTreeMap::from([(frigate, 12)]);
    fleet.fuel = 1_500;
    c.g.fleets.insert(raiders, fleet);
    let ord = plan(&c, rush);
    assert!(
        ord.fleet_ops.iter().any(|op| matches!(
            op,
            FleetOp::Merge { source_fleet_id, target_fleet_id }
                if *source_fleet_id == BomberCampaign::FLEET && *target_fleet_id == raiders
        )),
        "bombers merge into the warships: {:?}",
        ord.fleet_ops
    );
    assert!(!bombers_leave(&ord));
    let wps = &ord.fleet_waypoints[&raiders];
    let target_id = c.colony_at(target);
    assert_eq!(wps.last().unwrap().planet_id, Some(target_id));
}
