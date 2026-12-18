use crate::play::load_session;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use sim_ai::ai_t2::component_unlocked;
use sim_core::combat::{resolve_battle_with_races, BattleParticipant};
use sim_core::rules::hull_spec;
use sim_core::state::{
    BattleEvent, BattlePlan, BattleReplay, BattleTactic, ComponentId, EmpireId, HullId, RaceConfig,
    ShipDesign, SlotAssignment, SlotType, TargetPriority,
};
use std::collections::BTreeMap;

#[derive(Debug, Default, Clone)]
pub struct SideBattleAnalytics {
    pub initial_ships: u32,
    pub surviving_ships: u32,
    pub beam_shd_dmg: u32,
    pub beam_arm_dmg: u32,
    pub beam_kills: u32,
    pub torp_shots: u32,
    pub torp_hits: u32,
    pub torp_shd_dmg: u32,
    pub torp_arm_dmg: u32,
    pub torp_kills: u32,
    pub disengaged_stacks: u32,
}

#[derive(Debug, Clone)]
pub struct BattleAnalytics {
    pub rounds: u8,
    pub avg_fire_range: f32,
    pub per_empire: BTreeMap<EmpireId, SideBattleAnalytics>,
    pub stack_survival: Vec<(EmpireId, String, u32, u32, bool)>, // (emp, design_name, init, surv, disengaged)
}

pub fn analyze_replay(replay: &BattleReplay) -> BattleAnalytics {
    let mut per_empire: BTreeMap<EmpireId, SideBattleAnalytics> = BTreeMap::new();
    let mut stack_emp: BTreeMap<u32, EmpireId> = BTreeMap::new();
    let mut stack_pos: BTreeMap<u32, (i32, i32)> = BTreeMap::new();
    let mut stack_cnt: BTreeMap<u32, u32> = BTreeMap::new();
    let mut stack_dis: BTreeMap<u32, bool> = BTreeMap::new();

    for s in &replay.initial_stacks {
        stack_emp.insert(s.stack_id, s.empire_id);
        stack_pos.insert(s.stack_id, (s.start_x as i32, s.start_y as i32));
        stack_cnt.insert(s.stack_id, s.count);
        stack_dis.insert(s.stack_id, false);
        per_empire.entry(s.empire_id).or_default().initial_ships += s.count;
    }

    let mut rounds = 0u8;
    let mut range_sum = 0f32;
    let mut fire_events = 0u32;

    for ev in &replay.events {
        match ev {
            BattleEvent::RoundStart { round } => {
                rounds = rounds.max(*round);
            }
            BattleEvent::Move {
                stack_id,
                to_x,
                to_y,
            } => {
                stack_pos.insert(*stack_id, (*to_x as i32, *to_y as i32));
            }
            BattleEvent::FireBeam {
                attacker,
                target,
                shield_dmg,
                armor_dmg,
                kills,
                ..
            } => {
                if let (Some(&ap), Some(&tp)) = (stack_pos.get(attacker), stack_pos.get(target)) {
                    let cheb = (ap.0 - tp.0).abs().max((ap.1 - tp.1).abs()) as f32;
                    range_sum += cheb;
                    fire_events += 1;
                }
                if let Some(&e) = stack_emp.get(attacker) {
                    let st = per_empire.entry(e).or_default();
                    st.beam_shd_dmg += *shield_dmg;
                    st.beam_arm_dmg += *armor_dmg;
                    st.beam_kills += *kills;
                }
                if let Some(c) = stack_cnt.get_mut(target) {
                    *c = c.saturating_sub(*kills);
                }
            }
            BattleEvent::FireTorpedo {
                attacker,
                target,
                shots,
                hits,
                shield_dmg,
                armor_dmg,
                kills,
                ..
            } => {
                if let (Some(&ap), Some(&tp)) = (stack_pos.get(attacker), stack_pos.get(target)) {
                    let cheb = (ap.0 - tp.0).abs().max((ap.1 - tp.1).abs()) as f32;
                    range_sum += cheb;
                    fire_events += 1;
                }
                if let Some(&e) = stack_emp.get(attacker) {
                    let st = per_empire.entry(e).or_default();
                    st.torp_shots += *shots;
                    st.torp_hits += *hits;
                    st.torp_shd_dmg += *shield_dmg;
                    st.torp_arm_dmg += *armor_dmg;
                    st.torp_kills += *kills;
                }
                if let Some(c) = stack_cnt.get_mut(target) {
                    *c = c.saturating_sub(*kills);
                }
            }
            BattleEvent::Disengage { stack_id } => {
                stack_dis.insert(*stack_id, true);
                if let Some(&e) = stack_emp.get(stack_id) {
                    per_empire.entry(e).or_default().disengaged_stacks += 1;
                }
            }
            BattleEvent::BattleEnd { .. } => {}
        }
    }

    let mut stack_survival = Vec::with_capacity(replay.initial_stacks.len());
    for s in &replay.initial_stacks {
        let surv = stack_cnt.get(&s.stack_id).copied().unwrap_or(0);
        let dis = stack_dis.get(&s.stack_id).copied().unwrap_or(false);
        per_empire.entry(s.empire_id).or_default().surviving_ships += surv;
        stack_survival.push((s.empire_id, s.design.name.clone(), s.count, surv, dis));
    }

    BattleAnalytics {
        rounds,
        avg_fire_range: if fire_events > 0 {
            range_sum / fire_events as f32
        } else {
            0.0
        },
        per_empire,
        stack_survival,
    }
}

pub fn print_replay_summary(idx: usize, replay: &BattleReplay) {
    let a = analyze_replay(replay);
    let loc = replay.planet_name.as_deref().unwrap_or("Deep Space");
    println!(
        "  [Battle #{} Yr {} @ {} ({:.0},{:.0})] Winner={:?} | Rds={} | AvgRange={:.2} | Salvage=({},{},{})",
        idx,
        replay.year,
        loc,
        replay.location_x,
        replay.location_y,
        replay.winner_empire,
        a.rounds,
        a.avg_fire_range,
        replay.salvage.ironium,
        replay.salvage.boranium,
        replay.salvage.germanium
    );
    for (&eid, st) in &a.per_empire {
        let lost = st.initial_ships.saturating_sub(st.surviving_ships);
        let acc = if st.torp_shots > 0 {
            100.0 * st.torp_hits as f32 / st.torp_shots as f32
        } else {
            0.0
        };
        println!(
            "    Emp {}: Ships {}->{} (-{}) | Beam dmg={}shd/{}arm ({}k) | Torp {}/{} ({:.0}%) dmg={}shd/{}arm ({}k) | Dis={}",
            eid,
            st.initial_ships,
            st.surviving_ships,
            lost,
            st.beam_shd_dmg,
            st.beam_arm_dmg,
            st.beam_kills,
            st.torp_hits,
            st.torp_shots,
            acc,
            st.torp_shd_dmg,
            st.torp_arm_dmg,
            st.torp_kills,
            st.disengaged_stacks
        );
    }
    let stacks_line: Vec<String> = a
        .stack_survival
        .iter()
        .map(|(e, nm, i, sv, d)| {
            format!(
                "E{}:{}({}->{}{})",
                e,
                nm,
                i,
                sv,
                if *d { ",fled" } else { "" }
            )
        })
        .collect();
    println!("    Stacks: {}", stacks_line.join(", "));
}

fn parse_tactic(raw: &str) -> BattleTactic {
    match raw.trim().to_ascii_lowercase().as_str() {
        "brawl" | "max" | "maximize" => BattleTactic::MaximizeDamage,
        "kite" => BattleTactic::Kite,
        "min" | "min-dmg" | "minimize" => BattleTactic::MinimizeSelfDamage,
        "disengage" | "flee" => BattleTactic::Disengage,
        _ => BattleTactic::MaximizeDamage,
    }
}

fn parse_prio(raw: &str) -> TargetPriority {
    match raw.trim().to_ascii_lowercase().as_str() {
        "armed" | "ships" => TargetPriority::ArmedShips,
        "starbases" | "sb" => TargetPriority::Starbases,
        "bombers" | "freighters" => TargetPriority::BombersFreighters,
        "capitals" | "cap" => TargetPriority::CapitalShips,
        _ => TargetPriority::Any,
    }
}

pub fn run_battle_lab(args: &[String]) {
    let sub = args.first().map(String::as_str).unwrap_or("inspect");
    let parse_str = |key: &str| -> Option<String> {
        args.windows(2).find(|w| w[0] == key).map(|w| w[1].clone())
    };
    let session_path = parse_str("--session").unwrap_or_else(|| {
        eprintln!("Usage: sim_cli battle-lab [inspect|resim] --session <session.json> [--index K]");
        std::process::exit(2);
    });
    let session = load_session(&session_path);
    if session.captured_replays.is_empty() {
        println!("No captured battles in session '{}'.", session_path);
        return;
    }
    let idx = parse_str("--index")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(session.captured_replays.len() - 1)
        .min(session.captured_replays.len() - 1);
    let replay = &session.captured_replays[idx];

    match sub {
        "inspect" => {
            print_replay_summary(idx, replay);
        }
        "resim" => {
            print_replay_summary(idx, replay);
            let tweak_emp = parse_str("--emp")
                .and_then(|s| s.parse::<EmpireId>().ok())
                .unwrap_or(session.player_emp);
            let seeds = parse_str("--seeds")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(12);
            let tactic_opt = parse_str("--tactic").map(|s| parse_tactic(&s));
            let prio_opt = parse_str("--primary").map(|s| parse_prio(&s));
            let add_chaff = parse_str("--add-chaff")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let add_sapper = parse_str("--add-sapper")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);

            let mut emp_ships: BTreeMap<EmpireId, Vec<(ShipDesign, u32)>> = BTreeMap::new();
            for st in &replay.initial_stacks {
                emp_ships
                    .entry(st.empire_id)
                    .or_default()
                    .push((st.design.clone(), st.count));
            }
            if let Some(emp) = session.universe.empires.get(&tweak_emp) {
                if add_chaff > 0 {
                    let eng = sim_ai::ai_t2::best_engine_for(emp, true);
                    let mut slots = vec![SlotAssignment {
                        slot_index: 0,
                        component: eng,
                        count: 1,
                    }];
                    if component_unlocked(emp, ComponentId::Laser, SlotType::General) {
                        slots.push(SlotAssignment {
                            slot_index: 2,
                            component: ComponentId::Laser,
                            count: 1,
                        });
                    }
                    let chaff_d = ShipDesign {
                        id: 99_001,
                        name: "Lab Chaff FF".to_string(),
                        hull: HullId::Frigate,
                        slots,
                    };
                    emp_ships
                        .entry(tweak_emp)
                        .or_default()
                        .push((chaff_d, add_chaff));
                }
                if add_sapper > 0
                    && hull_spec(HullId::Destroyer).req_construction <= emp.tech.construction
                {
                    let eng = sim_ai::ai_t2::best_engine_for(emp, true);
                    let weap =
                        if component_unlocked(emp, ComponentId::PulsedSapper, SlotType::Weapon) {
                            ComponentId::PulsedSapper
                        } else {
                            ComponentId::XRayLaser
                        };
                    let sap_d = ShipDesign {
                        id: 99_002,
                        name: "Lab Sapper DD".to_string(),
                        hull: HullId::Destroyer,
                        slots: vec![
                            SlotAssignment {
                                slot_index: 0,
                                component: eng,
                                count: 1,
                            },
                            SlotAssignment {
                                slot_index: 1,
                                component: weap,
                                count: 1,
                            },
                            SlotAssignment {
                                slot_index: 2,
                                component: weap,
                                count: 1,
                            },
                        ],
                    };
                    emp_ships
                        .entry(tweak_emp)
                        .or_default()
                        .push((sap_d, add_sapper));
                }
            }

            let mut races: BTreeMap<EmpireId, RaceConfig> = BTreeMap::new();
            let mut participants = Vec::new();
            for (&eid, ships) in &emp_ships {
                let emp = session.universe.empires.get(&eid);
                let tech = emp.map(|e| e.tech).unwrap_or_default();
                if let Some(e) = emp {
                    races.insert(eid, e.race.clone());
                }
                let mut bp = BattlePlan::default();
                if eid == tweak_emp {
                    if let Some(t) = tactic_opt {
                        bp.tactic = t;
                    }
                    if let Some(p) = prio_opt {
                        bp.primary = p;
                    }
                }
                participants.push(BattleParticipant {
                    fleet_id: Some(eid * 100),
                    planet_id: None,
                    empire_id: eid,
                    tech,
                    battle_plan: bp,
                    ships: ships.clone(),
                    armor_damage: BTreeMap::new(),
                });
            }

            let mut wins = 0usize;
            let mut my_lost_sum = 0u64;
            let mut opp_lost_sum = 0u64;
            for s in 0..seeds {
                let mut rng = ChaCha8Rng::seed_from_u64(50_000 + s as u64 * 131);
                let (rep, _) = resolve_battle_with_races(
                    replay.year,
                    replay.location_x,
                    replay.location_y,
                    replay.planet_name.clone(),
                    &participants,
                    &races,
                    &mut rng,
                );
                if rep.winner_empire == Some(tweak_emp) {
                    wins += 1;
                }
                let an = analyze_replay(&rep);
                for (&e, st) in &an.per_empire {
                    let lost = st.initial_ships.saturating_sub(st.surviving_ships) as u64;
                    if e == tweak_emp {
                        my_lost_sum += lost;
                    } else {
                        opp_lost_sum += lost;
                    }
                }
            }
            println!(
                "  [What-If Re-Sim ({} seeds, Emp {} tweak: tactic={:?} prio={:?} +chaff={} +sapper={})]",
                seeds, tweak_emp, tactic_opt, prio_opt, add_chaff, add_sapper
            );
            println!(
                "    Win Rate: {:.1}% ({}/{}) | Avg Emp {} Lost: {:.1} | Avg Enemy Lost: {:.1}",
                100.0 * wins as f64 / seeds.max(1) as f64,
                wins,
                seeds,
                tweak_emp,
                my_lost_sum as f64 / seeds.max(1) as f64,
                opp_lost_sum as f64 / seeds.max(1) as f64
            );
        }
        other => {
            eprintln!(
                "Unknown battle-lab subcommand '{}'; expected inspect or resim",
                other
            );
            std::process::exit(2);
        }
    }
}
