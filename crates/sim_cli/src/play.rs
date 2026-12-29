use crate::arena::{assign_prt_to_empire, colony_gross_res};
use crate::battle_lab::print_replay_summary;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use sim_ai::ai::{plan_turn_with_profile, profile_for, AiArchetype};
use sim_ai::ai_t1::fleet_ideal_warp;
use sim_ai::ai_t2::{
    analyze_seen_threats, best_engine_for_map, component_unlocked_any, hull_unlocked,
};
use sim_core::galaxy::{generate_galaxy_full, planet_count_for, UniverseDensity, UniverseSize};
use sim_core::planet_names::PlanetNameTheme;
use sim_core::rules::{
    add_design_to_empire_strict, component_spec, compute_design_stats_for_race, hull_spec,
    planet_max_pop, race_preset, validate_design_strict_for_race, ComponentKind,
};
use sim_core::state::{
    BattlePlan, BattleReplay, BattleTactic, BuildQueueItem, ComponentId, DesignId, Empire,
    EmpireId, EmpireOrders, Fleet, FleetId, HullId, Minefield, PlanetId, PlayerView, Prt,
    QueueItemKind, ShipDesign, SlotAssignment, SlotType, TargetPriority, TechField, UniverseState,
    Waypoint, WaypointTask,
};
use sim_core::turn::resolve_turn;
use sim_core::visibility::build_player_view;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GovernorConfig {
    pub auto_economy: bool,
    pub auto_expand: bool,
    pub auto_logistics: bool,
    pub auto_combat: bool,
    pub profile: String,
    pub research_field_override: Option<TechField>,
    pub research_pct_override: Option<u8>,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self {
            auto_economy: true,
            auto_expand: true,
            auto_logistics: true,
            auto_combat: true,
            profile: "hard".to_string(),
            research_field_override: None,
            research_pct_override: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubDirective {
    pub design_id: DesignId,
    pub batch: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ActiveOp {
    Rally {
        hub_id: PlanetId,
        min_ships: u32,
    },
    Siege {
        target_id: PlanetId,
        from_hub_id: PlanetId,
        sync_warp: bool,
        tactic: BattleTactic,
    },
    Invade {
        target_id: PlanetId,
        min_troops: u32,
    },
    Defend {
        planet_id: PlanetId,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaySession {
    pub universe: UniverseState,
    pub player_emp: EmpireId,
    pub opponents: BTreeMap<EmpireId, String>,
    pub captured_replays: Vec<BattleReplay>,
    pub governor: GovernorConfig,
    pub hubs: BTreeMap<PlanetId, HubDirective>,
    pub ops: Vec<ActiveOp>,
    #[serde(default)]
    pub scrap_pending: bool,
    pub last_checkpoint_year: u32,
    pub last_checkpoint_cols: usize,
    pub last_checkpoint_pop: u32,
    pub last_checkpoint_tech: u32,
    pub digest: Vec<String>,
}

pub fn load_session(path: &str) -> PlaySession {
    let raw = std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("Failed to read session '{}': {}", path, e);
        std::process::exit(2);
    });
    serde_json::from_str(&raw).unwrap_or_else(|e| {
        eprintln!("Invalid session JSON '{}': {}", path, e);
        std::process::exit(2);
    })
}

pub fn save_session(path: &str, session: &PlaySession) {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let json = serde_json::to_string(session).expect("serialize play session");
    std::fs::write(path, json).unwrap_or_else(|e| {
        eprintln!("Failed to write session '{}': {}", path, e);
        std::process::exit(2);
    });
}

pub fn parse_prt(raw: &str) -> Result<Prt, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "he" => Ok(Prt::He),
        "ss" => Ok(Prt::Ss),
        "wm" => Ok(Prt::Wm),
        "ca" => Ok(Prt::Ca),
        "is" => Ok(Prt::Is),
        "sd" => Ok(Prt::Sd),
        "pp" => Ok(Prt::Pp),
        "it" => Ok(Prt::It),
        "ar" => Ok(Prt::Ar),
        "joat" => Ok(Prt::Joat),
        other => Err(format!(
            "Unknown PRT '{}'. Expected: he|ss|wm|ca|is|sd|pp|it|ar|joat",
            other
        )),
    }
}

fn parse_hull(raw: &str) -> Option<HullId> {
    let norm = raw.trim().to_ascii_lowercase().replace(['-', '_', ' '], "");
    HullId::ALL.iter().copied().find(|h| {
        hull_spec(*h)
            .name
            .to_ascii_lowercase()
            .replace(['-', '_', ' '], "")
            == norm
    })
}

fn parse_tech_field(raw: &str) -> Option<TechField> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "en" | "energy" => Some(TechField::Energy),
        "wp" | "weap" | "weapons" => Some(TechField::Weapons),
        "pr" | "prop" | "propulsion" => Some(TechField::Propulsion),
        "co" | "con" | "construction" => Some(TechField::Construction),
        "el" | "elec" | "electronics" => Some(TechField::Electronics),
        "bi" | "bio" | "biotechnology" => Some(TechField::Biotechnology),
        _ => None,
    }
}

fn resolve_planet_arg(view: &PlayerView, raw: &str) -> Option<PlanetId> {
    if let Ok(pid) = raw.trim().parse::<PlanetId>() {
        if view.planet_reports.iter().any(|p| p.id == pid) {
            return Some(pid);
        }
    }
    let needle = raw.trim().to_ascii_lowercase();
    view.planet_reports
        .iter()
        .find(|p| p.name.to_ascii_lowercase() == needle)
        .or_else(|| {
            view.planet_reports
                .iter()
                .find(|p| p.name.to_ascii_lowercase().starts_with(&needle))
        })
        .map(|p| p.id)
}

fn parse_str_flag<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn parse_u64_flag(args: &[String], key: &str) -> Option<u64> {
    parse_str_flag(args, key).and_then(|s| s.parse::<u64>().ok())
}

fn dist2(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = ax - bx;
    let dy = ay - by;
    (dx * dx + dy * dy).sqrt()
}

pub fn run_play(args: &[String]) {
    let sub = args.first().map(String::as_str).unwrap_or("help");
    let sub_args = if args.len() > 1 { &args[1..] } else { &[] };
    match sub {
        "new" => cmd_new(sub_args),
        "fork" => cmd_fork(sub_args),
        "status" => {
            let path = parse_str_flag(sub_args, "--session").unwrap_or_else(|| usage_exit());
            let s = load_session(path);
            print_briefing(&s, None);
        }
        "audit-gov" => {
            let path = parse_str_flag(sub_args, "--session").unwrap_or_else(|| usage_exit());
            let s = load_session(path);
            print_governor_audit(&s);
        }
        "cmd" => cmd_dsl(sub_args),
        "step" => cmd_step(args),
        _ => usage_exit(),
    }
}

fn usage_exit() -> ! {
    eprintln!("Usage: sim_cli play <new|fork|status|audit-gov|cmd|step> --session <path> ...");
    std::process::exit(2);
}

fn cmd_new(args: &[String]) {
    let session_path = parse_str_flag(args, "--session").unwrap_or_else(|| usage_exit());
    let seed = parse_u64_flag(args, "--seed").unwrap_or(101);
    let size = parse_str_flag(args, "--size")
        .and_then(UniverseSize::from_str_opt)
        .unwrap_or(UniverseSize::Small);
    let density = parse_str_flag(args, "--density")
        .and_then(UniverseDensity::from_str_opt)
        .unwrap_or(UniverseDensity::Normal);
    let num_empires = parse_u64_flag(args, "--empires").unwrap_or(2).clamp(2, 16) as usize;
    let prt = parse_str_flag(args, "--prt")
        .map(|s| parse_prt(s).unwrap_or_else(|e| panic!("{}", e)))
        .unwrap_or(Prt::Joat);
    let opp = parse_str_flag(args, "--opp").unwrap_or("hard").to_string();
    let _ = AiArchetype::parse(&opp).unwrap_or_else(|e| panic!("{}", e));
    let opp_prt_opt =
        parse_str_flag(args, "--opp-prt").map(|s| parse_prt(s).unwrap_or_else(|e| panic!("{}", e)));

    let (w, h) = size.dimensions();
    let num_planets = planet_count_for(size, density);
    let mut u = generate_galaxy_full(
        seed,
        num_planets,
        num_empires,
        w,
        h,
        Some(race_preset(prt)),
        PlanetNameTheme::Astronomical,
    );
    assign_prt_to_empire(&mut u, 1, prt);

    let mut opponents = BTreeMap::new();
    for eid in 2..=(num_empires as EmpireId) {
        if let Some(op) = opp_prt_opt {
            assign_prt_to_empire(&mut u, eid, op);
        } else {
            let p = match opp.as_str() {
                "packet-cheese" => Prt::Pp,
                "mine-cheese" => Prt::Sd,
                _ => Prt::ALL[(eid as usize * 3 + seed as usize) % Prt::ALL.len()],
            };
            assign_prt_to_empire(&mut u, eid, p);
        }
        opponents.insert(eid, opp.clone());
    }

    let cols = u.planets.iter().filter(|p| p.owner == Some(1)).count();
    let pop: u32 = u
        .planets
        .iter()
        .filter(|p| p.owner == Some(1))
        .map(|p| p.population)
        .sum();
    let tech = u.empires.get(&1).map(|e| e.tech.total()).unwrap_or(0);
    let session = PlaySession {
        universe: u,
        player_emp: 1,
        opponents,
        captured_replays: Vec::new(),
        governor: GovernorConfig::default(),
        hubs: BTreeMap::new(),
        ops: Vec::new(),
        scrap_pending: false,
        last_checkpoint_year: 2400,
        last_checkpoint_cols: cols,
        last_checkpoint_pop: pop,
        last_checkpoint_tech: tech,
        digest: Vec::new(),
    };
    save_session(session_path, &session);
    print_briefing(&session, Some("NEW SESSION"));
}

fn cmd_fork(args: &[String]) {
    let from_path = parse_str_flag(args, "--from").unwrap_or_else(|| usage_exit());
    let session_path = parse_str_flag(args, "--session").unwrap_or_else(|| usage_exit());
    let as_emp = parse_u64_flag(args, "--as-empire").unwrap_or(1) as EmpireId;
    let opp = parse_str_flag(args, "--opp").unwrap_or("hard").to_string();
    let _ = AiArchetype::parse(&opp).unwrap_or_else(|e| panic!("{}", e));

    let raw = std::fs::read_to_string(from_path).unwrap_or_else(|e| {
        eprintln!("Failed to read fork '{}': {}", from_path, e);
        std::process::exit(2);
    });
    let universe: UniverseState = serde_json::from_str(&raw).unwrap_or_else(|e| {
        eprintln!("Invalid UniverseState fork '{}': {}", from_path, e);
        std::process::exit(2);
    });

    let mut opponents = BTreeMap::new();
    for &eid in universe.empires.keys() {
        if eid != as_emp {
            opponents.insert(eid, opp.clone());
        }
    }
    let cols = universe
        .planets
        .iter()
        .filter(|p| p.owner == Some(as_emp))
        .count();
    let pop: u32 = universe
        .planets
        .iter()
        .filter(|p| p.owner == Some(as_emp))
        .map(|p| p.population)
        .sum();
    let tech = universe
        .empires
        .get(&as_emp)
        .map(|e| e.tech.total())
        .unwrap_or(0);
    let session = PlaySession {
        last_checkpoint_year: universe.year,
        last_checkpoint_cols: cols,
        last_checkpoint_pop: pop,
        last_checkpoint_tech: tech,
        universe,
        player_emp: as_emp,
        opponents,
        captured_replays: Vec::new(),
        governor: GovernorConfig::default(),
        hubs: BTreeMap::new(),
        ops: Vec::new(),
        scrap_pending: false,
        digest: Vec::new(),
    };
    save_session(session_path, &session);
    print_briefing(&session, Some("FORKED MID-GAME SESSION"));
}

fn cmd_dsl(args: &[String]) {
    let session_path = parse_str_flag(args, "--session").unwrap_or_else(|| usage_exit());
    let mut session = load_session(session_path);
    let sub = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != session_path)
        .map(String::as_str)
        .unwrap_or("help");

    let view = build_player_view(&session.universe, session.player_emp).unwrap_or_else(|| {
        eprintln!("Player empire {} has been eliminated!", session.player_emp);
        std::process::exit(2);
    });

    match sub {
        "gov" => {
            if let Some(v) = parse_str_flag(args, "--economy") {
                session.governor.auto_economy = v == "on";
            }
            if let Some(v) = parse_str_flag(args, "--expand") {
                session.governor.auto_expand = v == "on";
            }
            if let Some(v) = parse_str_flag(args, "--logistics") {
                session.governor.auto_logistics = v == "on";
            }
            if let Some(v) = parse_str_flag(args, "--combat") {
                session.governor.auto_combat = v == "on";
            }
            if let Some(v) = parse_str_flag(args, "--profile") {
                let _ = AiArchetype::parse(v).unwrap_or_else(|e| panic!("{}", e));
                session.governor.profile = v.to_string();
            }
            println!(
                "Governor updated: eco={} exp={} log={} cbt={} profile={}",
                session.governor.auto_economy,
                session.governor.auto_expand,
                session.governor.auto_logistics,
                session.governor.auto_combat,
                session.governor.profile
            );
        }
        "research" => {
            if let Some(f) = parse_str_flag(args, "--field") {
                session.governor.research_field_override = if f == "auto" {
                    None
                } else {
                    Some(parse_tech_field(f).unwrap_or_else(|| {
                        eprintln!("Invalid research field '{}'", f);
                        std::process::exit(2);
                    }))
                };
            }
            if let Some(p) = parse_u64_flag(args, "--pct") {
                session.governor.research_pct_override = Some((p as u8).min(100));
            }
            println!(
                "Research directive: field={:?} pct={:?}",
                session.governor.research_field_override, session.governor.research_pct_override
            );
        }
        "design" => {
            let role = parse_str_flag(args, "--role").unwrap_or("brawler");
            let hull_opt = parse_str_flag(args, "--hull").and_then(parse_hull);
            let engine_pref = parse_str_flag(args, "--engine").unwrap_or("auto");
            let name_opt = parse_str_flag(args, "--name").map(str::to_string);
            let design = synthesize_dsl_design(
                &view.empire,
                view.width,
                role,
                hull_opt,
                engine_pref,
                name_opt,
            )
            .unwrap_or_else(|e| {
                eprintln!("Design failed: {}", e);
                std::process::exit(2);
            });
            match add_design_to_empire_strict(&mut session.universe, session.player_emp, design) {
                Ok(added) => {
                    let st =
                        compute_design_stats_for_race(&added, &view.empire.tech, &view.empire.race);
                    println!(
                        "Registered design #{}: '{}' ({:?}) | Cost {}r/{}i/{}b/{}g | Arm {} Shd {} W{} | Bombs {}/{} | Gate {}/{}",
                        added.id,
                        added.name,
                        added.hull,
                        st.cost.resources,
                        st.cost.minerals.ironium,
                        st.cost.minerals.boranium,
                        st.cost.minerals.germanium,
                        st.armor,
                        st.shields,
                        st.warp_speed,
                        st.bomb_power,
                        st.bomb_smart_pop,
                        st.stargate_mass,
                        st.stargate_range
                    );
                }
                Err(e) => {
                    eprintln!("add_design_to_empire failed: {}", e);
                    std::process::exit(2);
                }
            }
        }
        "hub" => {
            let p_str = parse_str_flag(args, "--planet").unwrap_or_else(|| usage_exit());
            let pid = resolve_planet_arg(&view, p_str).unwrap_or_else(|| {
                eprintln!("Unknown planet '{}'", p_str);
                std::process::exit(2);
            });
            if args.iter().any(|a| a == "--clear") {
                session.hubs.remove(&pid);
                println!("Cleared hub directive on planet #{}", pid);
            } else {
                let d_arg = parse_str_flag(args, "--design").unwrap_or_else(|| usage_exit());
                let did = resolve_design_arg(&view.empire, d_arg).unwrap_or_else(|| {
                    eprintln!("Design '{}' not found in empire", d_arg);
                    std::process::exit(2);
                });
                let batch = parse_u64_flag(args, "--batch").unwrap_or(4).max(1) as u32;
                session.hubs.insert(
                    pid,
                    HubDirective {
                        design_id: did,
                        batch,
                    },
                );
                println!("Hub #{pid} -> build design #{did} x{batch}");
            }
        }
        "op-rally" => {
            let h_str = parse_str_flag(args, "--hub").unwrap_or_else(|| usage_exit());
            let hub_id = resolve_planet_arg(&view, h_str).unwrap_or_else(|| {
                eprintln!("Unknown hub planet '{}'", h_str);
                std::process::exit(2);
            });
            let min_ships = parse_u64_flag(args, "--min-ships").unwrap_or(6) as u32;
            session.ops.push(ActiveOp::Rally { hub_id, min_ships });
            println!("Added Op: Rally @ #{} (min_ships={})", hub_id, min_ships);
        }
        "op-siege" => {
            let t_str = parse_str_flag(args, "--target").unwrap_or_else(|| usage_exit());
            let target_id = resolve_planet_arg(&view, t_str).unwrap_or_else(|| {
                eprintln!("Unknown target planet '{}'", t_str);
                std::process::exit(2);
            });
            let from_hub_id = parse_str_flag(args, "--from")
                .and_then(|s| resolve_planet_arg(&view, s))
                .or_else(|| {
                    view.owned_planets
                        .iter()
                        .filter(|p| p.starbase.is_some())
                        .max_by_key(|p| p.factories)
                        .map(|p| p.id)
                })
                .unwrap_or_else(|| {
                    eprintln!("No owned hub found for siege");
                    std::process::exit(2);
                });
            let sync_warp = parse_str_flag(args, "--sync-warp").unwrap_or("on") != "off";
            let tactic = match parse_str_flag(args, "--tactic").unwrap_or("brawl") {
                "kite" => BattleTactic::Kite,
                _ => BattleTactic::MaximizeDamage,
            };
            session.ops.push(ActiveOp::Siege {
                target_id,
                from_hub_id,
                sync_warp,
                tactic,
            });
            println!(
                "Added Op: Siege #{} from hub #{} (sync_warp={}, tactic={:?})",
                target_id, from_hub_id, sync_warp, tactic
            );
        }
        "op-invade" => {
            let t_str = parse_str_flag(args, "--target").unwrap_or_else(|| usage_exit());
            let target_id = resolve_planet_arg(&view, t_str).unwrap_or_else(|| {
                eprintln!("Unknown target planet '{}'", t_str);
                std::process::exit(2);
            });
            let min_troops = parse_u64_flag(args, "--troops").unwrap_or(4_000) as u32;
            session.ops.push(ActiveOp::Invade {
                target_id,
                min_troops,
            });
            println!(
                "Added Op: Invade #{} (min_troops={})",
                target_id, min_troops
            );
        }
        "op-defend" => {
            let p_str = parse_str_flag(args, "--planet").unwrap_or_else(|| usage_exit());
            let planet_id = resolve_planet_arg(&view, p_str).unwrap_or_else(|| {
                eprintln!("Unknown planet '{}'", p_str);
                std::process::exit(2);
            });
            session.ops.push(ActiveOp::Defend { planet_id });
            println!("Added Op: Defend #{}", planet_id);
        }
        "op-clear" => {
            session.ops.clear();
            println!("Cleared all active ops.");
        }
        "scrap-obsolete" => {
            let count = count_obsolete_scouts_and_hulls(&view);
            session.scrap_pending = true;
            println!(
                "Queued scrap-obsolete sweep ({} obsolete/excess ships will route to nearest Starbase on next step).",
                count
            );
            session
                .digest
                .push("Queued manual scrap-obsolete sweep".to_string());
        }
        other => {
            eprintln!("Unknown cmd subcommand '{}'", other);
            std::process::exit(2);
        }
    }
    save_session(session_path, &session);
}

fn resolve_design_arg(emp: &Empire, raw: &str) -> Option<DesignId> {
    if let Ok(did) = raw.trim().parse::<DesignId>() {
        if emp.designs.iter().any(|d| d.id == did) {
            return Some(did);
        }
    }
    let needle = raw.trim().to_ascii_lowercase();
    emp.designs
        .iter()
        .find(|d| d.name.to_ascii_lowercase() == needle)
        .or_else(|| {
            emp.designs
                .iter()
                .rev()
                .find(|d| d.name.to_ascii_lowercase().contains(&needle))
        })
        .map(|d| d.id)
}

fn pick_component(
    emp: &Empire,
    allowed_types: &[SlotType],
    scorer: impl Fn(ComponentId, &sim_core::rules::ComponentSpec) -> Option<i32>,
) -> Option<ComponentId> {
    let mut best: Option<(i32, ComponentId)> = None;
    for &cid in &ComponentId::ALL {
        if !component_unlocked_any(emp, cid, allowed_types) {
            continue;
        }
        let spec = component_spec(cid);
        if let Some(sc) = scorer(cid, &spec) {
            if best.is_none_or(|b| sc > b.0) {
                best = Some((sc, cid));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn synthesize_dsl_design(
    emp: &Empire,
    map_width: f32,
    role: &str,
    hull_opt: Option<HullId>,
    engine_pref: &str,
    name_opt: Option<String>,
) -> Result<ShipDesign, String> {
    let role_lc = role.trim().to_ascii_lowercase();
    let default_hulls: &[HullId] = match role_lc.as_str() {
        "chaff" => &[HullId::Frigate, HullId::Scout],
        "sapper" | "sweeper" => &[HullId::Destroyer, HullId::Cruiser, HullId::Frigate],
        "bomber" => &[
            HullId::B52Bomber,
            HullId::StealthBomber,
            HullId::B17Bomber,
            HullId::Bomber,
        ],
        "freighter" => &[
            HullId::SuperFreighter,
            HullId::LargeFreighter,
            HullId::MediumFreighter,
            HullId::SmallFreighter,
        ],
        "tanker" => &[HullId::SuperFuelXport, HullId::FuelTransport],
        "starbase" => &[
            HullId::DeathStar,
            HullId::UltraStation,
            HullId::OrbitalStarbase,
            HullId::SpaceDock,
        ],
        _ => &[
            HullId::Dreadnought,
            HullId::Battleship,
            HullId::BattleCruiser,
            HullId::Cruiser,
            HullId::Destroyer,
            HullId::Frigate,
        ],
    };
    let hull = if let Some(h) = hull_opt {
        if !hull_unlocked(emp, h) {
            return Err(format!("Hull {:?} is not unlocked yet", h));
        }
        h
    } else {
        default_hulls
            .iter()
            .copied()
            .find(|&h| hull_unlocked(emp, h))
            .ok_or_else(|| format!("No unlocked hull available for role '{}'", role))?
    };

    let engine = pick_component(emp, &[SlotType::Engine], |cid, spec| {
        if cid == ComponentId::SettlersDelight && hull != HullId::MiniColonyShip {
            return None;
        }
        if let ComponentKind::Engine {
            ideal_warp,
            free_warp,
            is_ramscoop,
            ..
        } = spec.kind
        {
            let mut sc = ideal_warp as i32 * 22 + free_warp as i32 * 10;
            if engine_pref == "ramscoop" && is_ramscoop {
                sc += 80;
            } else if engine_pref == "fast" {
                sc += ideal_warp as i32 * 12;
            } else if is_ramscoop && map_width >= 1200.0 {
                sc += 35;
            }
            if cid == ComponentId::FuelMizer && engine_pref == "ramscoop" {
                sc += 30;
            }
            Some(sc)
        } else {
            None
        }
    })
    .unwrap_or_else(|| best_engine_for_map(emp, true, map_width));

    let hs = hull_spec(hull);
    let hull_takes_weapons = hs.slots.iter().any(|s| s.slot_type == SlotType::Weapon);
    let threats = analyze_seen_threats(emp, true);
    let mut slots = Vec::new();

    for (idx, def) in hs.slots.iter().enumerate() {
        let comp = match def.slot_type {
            SlotType::Engine => Some(engine),
            SlotType::Bomb => {
                let comp = pick_component(emp, def.allowed_types, |_, spec| {
                    if let ComponentKind::Bomb {
                        bomb_power,
                        inst_power,
                        is_smart,
                        retro_terraform: _,
                    } = spec.kind
                    {
                        if bomb_power == 0 && inst_power == 0 {
                            None
                        } else {
                            Some(
                                bomb_power as i32 * 4
                                    + inst_power as i32
                                    + if is_smart { 80 } else { 0 },
                            )
                        }
                    } else {
                        None
                    }
                });
                if role_lc == "bomber" && comp.is_none() {
                    return Err("No bomb component unlocked yet (research Weapons 5+)".into());
                }
                comp
            }
            SlotType::Weapon => pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                ComponentKind::Beam {
                    range,
                    damage,
                    initiative,
                    is_gatling,
                    is_sapper,
                } => {
                    let mut s = damage as i32 * 2 + range as i32 * 12 + initiative as i32 * 3;
                    if is_sapper && role_lc != "sapper" {
                        return None;
                    }
                    match role_lc.as_str() {
                        "sapper" => {
                            if is_sapper {
                                s += 200;
                            }
                        }
                        "sweeper" => {
                            if is_gatling {
                                s += 200;
                            }
                        }
                        "brawler" => s += 60,
                        "kiter" => s -= 80,
                        _ => {}
                    }
                    Some(s)
                }
                ComponentKind::Torpedo {
                    range,
                    damage,
                    accuracy,
                    is_capital_missile,
                    ..
                } => {
                    let mut s = ((damage as f32 * accuracy) as i32) * 2
                        + range as i32 * 15
                        + if is_capital_missile { 45 } else { 0 };
                    match role_lc.as_str() {
                        "kiter" => s += 120,
                        "brawler" | "sapper" | "sweeper" => s -= 90,
                        _ => {}
                    }
                    Some(s)
                }
                _ => None,
            }),
            SlotType::Shield | SlotType::Armor => {
                pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                    ComponentKind::Sharmor { shields, armor } => {
                        Some(shields as i32 * 12 + armor as i32 * 10)
                    }
                    ComponentKind::Shield { shields } => Some(shields as i32 * 11),
                    ComponentKind::Armor { armor } => Some(armor as i32 * 10),
                    ComponentKind::ArmorWithCloak { armor, cloak_pts } => {
                        Some(armor as i32 * 10 + cloak_pts as i32 / 2)
                    }
                    ComponentKind::ShieldWithCloak { shields, cloak_pts } => {
                        Some(shields as i32 * 11 + cloak_pts as i32 / 2)
                    }
                    _ => None,
                })
            }
            SlotType::Scanner | SlotType::Electrical | SlotType::General => {
                if role_lc == "tanker" {
                    pick_component(emp, def.allowed_types, |cid, _| {
                        (cid == ComponentId::SuperFuelTank || cid == ComponentId::FuelTank)
                            .then_some(100)
                    })
                } else if role_lc == "freighter"
                    && def.allowed_types.contains(&SlotType::Mechanical)
                {
                    pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                        ComponentKind::Cargo { capacity } => Some(capacity as i32),
                        _ => None,
                    })
                } else {
                    pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                        ComponentKind::Computer {
                            accuracy_bonus,
                            initiative_bonus,
                        } => Some(
                            ((accuracy_bonus * 100.0) as i32) * 3 + initiative_bonus as i32 * 8,
                        ),
                        ComponentKind::Capacitor { beam_mult_bonus }
                        | ComponentKind::CapacitorWithInit {
                            beam_mult_bonus, ..
                        } => Some(
                            (beam_mult_bonus * 100.0) as i32
                                * if role_lc == "brawler" { 5 } else { 2 },
                        ),
                        ComponentKind::Jammer { jammer_pct } => {
                            Some((jammer_pct * 100.0) as i32 * 3)
                        }
                        ComponentKind::Deflector { damage_reduction } => {
                            Some((damage_reduction * 100.0) as i32 * 3)
                        }
                        ComponentKind::TachyonDetector if threats.enemy_has_cloak => Some(120),
                        ComponentKind::Cloak {
                            cloak_pts,
                            unarmed_only,
                        } if emp.race.prt == Prt::Ss
                            && !(unarmed_only && hull_takes_weapons)
                            && def.allowed_types.contains(&SlotType::Electrical) =>
                        {
                            Some(cloak_pts as i32)
                        }
                        ComponentKind::Scanner {
                            normal_range,
                            pen_range,
                        } if def.slot_type == SlotType::Scanner => {
                            Some(normal_range as i32 / 3 + pen_range as i32 * 2)
                        }
                        _ => None,
                    })
                }
            }
            SlotType::Mechanical => {
                if role_lc == "freighter" {
                    pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                        ComponentKind::Cargo { capacity } => Some(capacity as i32),
                        _ => None,
                    })
                } else if role_lc == "tanker" {
                    pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                        ComponentKind::FuelGenerator {
                            capacity,
                            fuel_gen_per_year,
                        } => Some(capacity as i32 + fuel_gen_per_year as i32 * 20),
                        ComponentKind::FuelTank { capacity } => Some(capacity as i32),
                        _ => None,
                    })
                } else {
                    pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                        ComponentKind::Thruster {
                            speed_quarters_bonus,
                        } => Some(speed_quarters_bonus as i32 * 20),
                        ComponentKind::Deflector { damage_reduction } => {
                            Some((damage_reduction * 100.0) as i32 * 2)
                        }
                        _ => None,
                    })
                }
            }
            SlotType::Orbital => {
                pick_component(emp, def.allowed_types, |_, spec| match spec.kind {
                    ComponentKind::Stargate {
                        max_mass,
                        max_range,
                    } => Some((max_mass.min(1000) as i32) + (max_range.min(3000) as i32) / 5),
                    ComponentKind::MassDriver { warp_rating } => {
                        Some(warp_rating as i32 * if emp.race.prt == Prt::Pp { 35 } else { 15 })
                    }
                    _ => None,
                })
            }
            SlotType::MineLayer | SlotType::Mining => None,
        };
        if let Some(cid) = comp {
            slots.push(SlotAssignment {
                slot_index: idx,
                component: cid,
                count: def.max_count,
            });
        }
    }

    let name = name_opt.unwrap_or_else(|| format!("Cmd {} {}", role, hs.name));
    let design = ShipDesign {
        id: 0,
        name,
        hull,
        slots,
    };
    validate_design_strict_for_race(&design, &emp.tech, &emp.race)?;
    Ok(design)
}

fn cmd_step(args: &[String]) {
    let turns = args
        .get(1)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or_else(|| usage_exit());
    let session_path = parse_str_flag(args, "--session").unwrap_or_else(|| usage_exit());
    let pilot_ai = parse_str_flag(args, "--pilot-ai")
        .map(|s| AiArchetype::parse(s).unwrap_or_else(|e| panic!("{}", e)));
    let until_raw = parse_str_flag(args, "--until").unwrap_or("");
    let triggers: BTreeSet<&str> = until_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let save_fork_path = parse_str_flag(args, "--save-fork");

    let mut session = load_session(session_path);
    let mut rng_map: BTreeMap<EmpireId, ChaCha8Rng> = BTreeMap::new();
    for &eid in session.universe.empires.keys() {
        rng_map.insert(
            eid,
            ChaCha8Rng::seed_from_u64(
                session.universe.seed ^ ((eid as u64) << 16) ^ (session.universe.year as u64),
            ),
        );
    }

    let start_view = build_player_view(&session.universe, session.player_emp);
    let had_contact = start_view.as_ref().is_some_and(|v| {
        v.planet_reports.iter().any(|p| {
            p.intel
                .as_ref()
                .and_then(|i| i.owner)
                .is_some_and(|o| o != session.player_emp)
        }) || v
            .scanned_fleets
            .iter()
            .any(|f| f.owner != session.player_emp)
    });
    let start_tech = start_view
        .as_ref()
        .map(|v| v.empire.tech.total())
        .unwrap_or(0);
    let start_replays = session.captured_replays.len();

    let mut fired_trigger: Option<String> = None;
    let mut steps_done = 0usize;

    for _ in 0..turns {
        steps_done += 1;
        let mut all_orders = BTreeMap::new();
        let emp_ids: Vec<EmpireId> = session.universe.empires.keys().copied().collect();
        for eid in emp_ids {
            let Some(view) = build_player_view(&session.universe, eid) else {
                continue;
            };
            let rng = rng_map.get_mut(&eid).expect("rng");
            let ord = if eid == session.player_emp {
                build_hybrid_player_orders(&view, &session, pilot_ai, rng)
            } else {
                let arch_str = session
                    .opponents
                    .get(&eid)
                    .map(String::as_str)
                    .unwrap_or("hard");
                let arch = AiArchetype::parse(arch_str)
                    .unwrap_or(AiArchetype::Standard(sim_core::state::AiDifficulty::Hard));
                let prof = profile_for(arch, view.empire.race.prt);
                plan_turn_with_profile(&view, &prof, rng)
            };
            all_orders.insert(eid, ord);
        }

        let replays = resolve_turn(&mut session.universe, &all_orders);
        for rep in replays {
            if rep.participants.contains(&session.player_emp) {
                session.captured_replays.push(rep);
            }
        }

        // Check early-halt triggers strictly on PlayerView
        if let Some(view) = build_player_view(&session.universe, session.player_emp) {
            let battle_now = session.captured_replays.len() > start_replays;
            let contact_now = !had_contact
                && (view.planet_reports.iter().any(|p| {
                    p.intel
                        .as_ref()
                        .and_then(|i| i.owner)
                        .is_some_and(|o| o != session.player_emp)
                }) || view
                    .scanned_fleets
                    .iter()
                    .any(|f| f.owner != session.player_emp));
            let inbound_now = any_enemy_within(&view, 160.0);
            let tech_now = view.empire.tech.total() > start_tech;
            let stall_now = count_starved_shipyards(&view) > 0;
            let op_ready_now = check_any_op_ready(&view, &session.ops);

            if triggers.contains("battle") && battle_now {
                fired_trigger = Some("TRIGGER: battle".into());
                break;
            }
            if triggers.contains("contact") && contact_now {
                fired_trigger = Some("TRIGGER: first contact".into());
                break;
            }
            if triggers.contains("inbound") && inbound_now {
                fired_trigger = Some("TRIGGER: enemy inbound <=160ly".into());
                break;
            }
            if triggers.contains("tech") && tech_now {
                fired_trigger = Some("TRIGGER: tech breakthrough".into());
                break;
            }
            if triggers.contains("stall") && stall_now {
                fired_trigger = Some("TRIGGER: shipyard mineral stall".into());
                break;
            }
            if triggers.contains("op_ready") && op_ready_now {
                fired_trigger = Some("TRIGGER: op_ready".into());
                break;
            }
        } else {
            fired_trigger = Some("TRIGGER: player eliminated".into());
            break;
        }

        let alive_count = session
            .universe
            .planets
            .iter()
            .filter_map(|p| p.owner)
            .collect::<BTreeSet<_>>()
            .len();
        if alive_count <= 1 {
            fired_trigger = Some("TRIGGER: galaxy decided".into());
            break;
        }
    }

    if let Some(fk) = save_fork_path {
        if let Some(parent) = std::path::Path::new(fk).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        std::fs::write(fk, serde_json::to_string(&session.universe).unwrap())
            .expect("save fork json");
    }

    let hdr = match fired_trigger {
        Some(t) => format!("STEPPED {} TURN(S) -> {}", steps_done, t),
        None => format!("STEPPED {} TURN(S)", steps_done),
    };
    print_briefing(&session, Some(&hdr));

    if let Some(view) = build_player_view(&session.universe, session.player_emp) {
        session.last_checkpoint_year = view.year;
        session.last_checkpoint_cols = view.owned_planets.len();
        session.last_checkpoint_pop = view.owned_planets.iter().map(|p| p.population).sum();
        session.last_checkpoint_tech = view.empire.tech.total();
    }
    session.scrap_pending = false;
    session.digest.clear();
    save_session(session_path, &session);
}

fn build_hybrid_player_orders(
    view: &PlayerView,
    session: &PlaySession,
    override_arch: Option<AiArchetype>,
    rng: &mut ChaCha8Rng,
) -> EmpireOrders {
    let arch = override_arch.unwrap_or_else(|| {
        AiArchetype::parse(&session.governor.profile)
            .unwrap_or(AiArchetype::Standard(sim_core::state::AiDifficulty::Hard))
    });
    let prof = profile_for(arch, view.empire.race.prt);
    let mut orders = plan_turn_with_profile(view, &prof, rng);

    if !session.governor.auto_economy {
        orders.planet_queues.clear();
        orders.new_designs.clear();
    }
    if !session.governor.auto_logistics {
        orders.planet_packet_orders.clear();
        orders.planet_routes.clear();
    }
    if !session.governor.auto_combat {
        let combat_ids: BTreeSet<FleetId> = view
            .owned_fleets
            .iter()
            .filter(|f| fleet_is_combat_or_bomber(f, &view.empire))
            .map(|f| f.id)
            .collect();
        orders
            .fleet_waypoints
            .retain(|fid, _| !combat_ids.contains(fid));
    }
    if !session.governor.auto_expand {
        let civil_ids: BTreeSet<FleetId> = view
            .owned_fleets
            .iter()
            .filter(|f| !fleet_is_combat_or_bomber(f, &view.empire))
            .map(|f| f.id)
            .collect();
        orders
            .fleet_waypoints
            .retain(|fid, _| !civil_ids.contains(fid));
    }

    if let Some(f) = session.governor.research_field_override {
        orders.research_field = Some(f);
    }
    if let Some(p) = session.governor.research_pct_override {
        orders.research_pct = Some(p);
    }

    // Protect DSL hub-assigned designs & high-count active designs from premature AI pruning.
    let hub_design_ids: BTreeSet<u32> = session.hubs.values().map(|h| h.design_id).collect();
    let ship_cnt = view
        .empire
        .designs
        .iter()
        .filter(|d| !sim_core::rules::hull_spec(d.hull).is_starbase)
        .count();
    if ship_cnt < 15 {
        orders.delete_designs.clear();
    } else {
        orders
            .delete_designs
            .retain(|did| !hub_design_ids.contains(did));
    }
    for (&pid, hub) in &session.hubs {
        if let Some(p) = view.owned_planets.iter().find(|p| p.id == pid) {
            if p.starbase.is_some() && view.empire.designs.iter().any(|d| d.id == hub.design_id) {
                let already_front = p.queue.first().is_some_and(
                    |it| matches!(it.kind, QueueItemKind::Ship(did) if did == hub.design_id),
                );
                if already_front {
                    orders.planet_queues.remove(&pid);
                } else {
                    orders.planet_queues.insert(
                        pid,
                        vec![
                            BuildQueueItem::new(QueueItemKind::Ship(hub.design_id), hub.batch),
                            BuildQueueItem::new(QueueItemKind::AutoFactory, 40),
                            BuildQueueItem::new(QueueItemKind::AutoMine, 40),
                        ],
                    );
                }
            }
        }
    }

    // Execute Commander DSL ActiveOps on PlayerView
    let op_target_ids: BTreeSet<PlanetId> = session
        .ops
        .iter()
        .filter_map(|op| match op {
            ActiveOp::Siege { target_id, .. } | ActiveOp::Invade { target_id, .. } => {
                Some(*target_id)
            }
            ActiveOp::Defend { planet_id } => Some(*planet_id),
            ActiveOp::Rally { .. } => None,
        })
        .collect();
    let hostile_mfs: Vec<&Minefield> = view
        .visible_minefields
        .iter()
        .filter(|mf| mf.owner != view.empire.id && mf.mines > 0)
        .collect();
    for op in &session.ops {
        match op {
            ActiveOp::Rally { hub_id, .. } => {
                if let Some(hub) = view.owned_planets.iter().find(|p| p.id == *hub_id) {
                    for f in &view.owned_fleets {
                        let on_active_op = f
                            .waypoints
                            .last()
                            .and_then(|w| w.planet_id)
                            .is_some_and(|pid| op_target_ids.contains(&pid));
                        if fleet_is_combat_or_bomber(f, &view.empire)
                            && !on_active_op
                            && dist2(f.x, f.y, hub.x, hub.y) >= 2.0
                        {
                            let w = sim_ai::ai_t1::safe_fuel_warp_t1(
                                f,
                                &view.empire,
                                &hostile_mfs,
                                (hub.x, hub.y),
                                fleet_ideal_warp(f, &view.empire),
                            );
                            orders.fleet_waypoints.insert(
                                f.id,
                                vec![Waypoint {
                                    x: hub.x,
                                    y: hub.y,
                                    planet_id: Some(hub.id),
                                    target_fleet_id: None,
                                    warp: w,
                                    task: WaypointTask::None,
                                }],
                            );
                        }
                    }
                }
            }
            ActiveOp::Siege {
                target_id,
                from_hub_id,
                sync_warp,
                tactic,
            } => {
                let rally_min = session
                    .ops
                    .iter()
                    .find_map(|o| match o {
                        ActiveOp::Rally { hub_id, min_ships } if hub_id == from_hub_id => {
                            Some(*min_ships)
                        }
                        _ => None,
                    })
                    .unwrap_or(1);
                if let (Some(hub), Some(tgt)) = (
                    view.owned_planets.iter().find(|p| p.id == *from_hub_id),
                    view.planet_reports.iter().find(|p| p.id == *target_id),
                ) {
                    let staged: Vec<&Fleet> = view
                        .owned_fleets
                        .iter()
                        .filter(|f| {
                            fleet_is_combat_or_bomber(f, &view.empire)
                                && dist2(f.x, f.y, hub.x, hub.y) < 3.0
                        })
                        .collect();
                    let staged_ships: u32 = staged.iter().map(|f| f.total_ships()).sum();
                    if staged_ships < rally_min {
                        continue;
                    }
                    let min_warp = if *sync_warp && !staged.is_empty() {
                        staged
                            .iter()
                            .filter(|f| {
                                sim_core::turn::fleet_has_ramscoop(f, &view.empire)
                                    || f.fuel * 4
                                        >= sim_core::turn::fleet_fuel_capacity(f, &view.empire)
                            })
                            .map(|f| {
                                sim_ai::ai_t1::safe_fuel_warp_t1(
                                    f,
                                    &view.empire,
                                    &hostile_mfs,
                                    (tgt.x, tgt.y),
                                    fleet_ideal_warp(f, &view.empire),
                                )
                            })
                            .min()
                            .unwrap_or(5)
                            .max(4)
                    } else {
                        9
                    };
                    for f in staged {
                        let has_bombs = fleet_has_bombs(f, &view.empire);
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![Waypoint {
                                x: tgt.x,
                                y: tgt.y,
                                planet_id: Some(tgt.id),
                                target_fleet_id: None,
                                warp: if *sync_warp {
                                    min_warp
                                } else {
                                    fleet_ideal_warp(f, &view.empire)
                                },
                                task: if has_bombs {
                                    WaypointTask::Bombard
                                } else {
                                    WaypointTask::None
                                },
                            }],
                        );
                        orders.fleet_battle_plans.insert(
                            f.id,
                            BattlePlan {
                                primary: TargetPriority::ArmedShips,
                                secondary: TargetPriority::Any,
                                tactic: *tactic,
                                disengage_round: 6,
                                allow_mine_sweep: true,
                            },
                        );
                    }
                }
            }
            ActiveOp::Invade {
                target_id,
                min_troops,
            } => {
                if let Some(tgt) = view.planet_reports.iter().find(|p| p.id == *target_id) {
                    for f in &view.owned_fleets {
                        if f.cargo_colonists >= *min_troops {
                            let w = sim_ai::ai_t1::safe_fuel_warp_t1(
                                f,
                                &view.empire,
                                &hostile_mfs,
                                (tgt.x, tgt.y),
                                fleet_ideal_warp(f, &view.empire).min(8),
                            );
                            orders.fleet_waypoints.insert(
                                f.id,
                                vec![Waypoint {
                                    x: tgt.x,
                                    y: tgt.y,
                                    planet_id: Some(tgt.id),
                                    target_fleet_id: None,
                                    warp: w,
                                    task: WaypointTask::UnloadAll,
                                }],
                            );
                            break;
                        }
                    }
                }
            }
            ActiveOp::Defend { planet_id } => {
                if let Some(p) = view.owned_planets.iter().find(|p| p.id == *planet_id) {
                    for f in &view.owned_fleets {
                        if fleet_is_combat_or_bomber(f, &view.empire)
                            && !fleet_has_bombs(f, &view.empire)
                            && dist2(f.x, f.y, p.x, p.y) >= 2.0
                        {
                            let w = fleet_ideal_warp(f, &view.empire);
                            orders.fleet_waypoints.insert(
                                f.id,
                                vec![Waypoint {
                                    x: p.x,
                                    y: p.y,
                                    planet_id: Some(p.id),
                                    target_fleet_id: None,
                                    warp: w,
                                    task: WaypointTask::None,
                                }],
                            );
                        }
                    }
                }
            }
        }
    }

    if session.scrap_pending {
        let surveyed_pct = view
            .planet_reports
            .iter()
            .filter(|p| p.intel.as_ref().and_then(|i| i.env).is_some())
            .count() as f32
            / view.planet_reports.len().max(1) as f32;
        let sb_planets: Vec<&sim_core::state::Planet> = view
            .owned_planets
            .iter()
            .filter(|p| p.starbase.is_some())
            .collect();
        if !sb_planets.is_empty() {
            let mut kept_scouts = 0u32;
            for f in &view.owned_fleets {
                let mut is_scout = true;
                let mut is_obsolete_ws = false;
                for (&did, &cnt) in &f.ships {
                    if cnt == 0 {
                        continue;
                    }
                    if let Some(d) = view.empire.designs.iter().find(|d| d.id == did) {
                        let st =
                            compute_design_stats_for_race(d, &view.empire.tech, &view.empire.race);
                        if !(d.hull == HullId::Scout && !st.is_armed()) {
                            is_scout = false;
                        }
                        if st.is_armed() && st.warp_speed <= 5 && view.empire.tech.propulsion >= 6 {
                            is_obsolete_ws = true;
                        }
                    }
                }
                let scrap_scout = is_scout && surveyed_pct >= 0.75 && {
                    if kept_scouts < 2 {
                        kept_scouts += f.total_ships();
                        false
                    } else {
                        true
                    }
                };
                if scrap_scout || is_obsolete_ws {
                    if let Some(sb) = sb_planets
                        .iter()
                        .min_by_key(|p| dist2(f.x, f.y, p.x, p.y) as i32)
                    {
                        orders.fleet_waypoints.insert(
                            f.id,
                            vec![Waypoint {
                                x: sb.x,
                                y: sb.y,
                                planet_id: Some(sb.id),
                                target_fleet_id: None,
                                warp: fleet_ideal_warp(f, &view.empire),
                                task: WaypointTask::Scrap,
                            }],
                        );
                    }
                }
            }
        }
    }

    orders
}

fn fleet_is_combat_or_bomber(f: &Fleet, emp: &Empire) -> bool {
    f.ships.iter().any(|(&did, &c)| {
        c > 0
            && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                !hull_spec(d.hull).is_starbase
                    && (st.is_armed() || st.bomb_power > 0 || st.bomb_smart_pop > 0)
            })
    })
}

fn fleet_has_bombs(f: &Fleet, emp: &Empire) -> bool {
    f.ships.iter().any(|(&did, &c)| {
        c > 0
            && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                st.bomb_power > 0 || st.bomb_smart_pop > 0
            })
    })
}

fn any_enemy_within(view: &PlayerView, radius: f32) -> bool {
    view.owned_planets.iter().any(|p| {
        view.scanned_fleets
            .iter()
            .any(|sf| sf.owner != view.empire.id && dist2(p.x, p.y, sf.x, sf.y) <= radius)
    })
}

fn count_starved_shipyards(view: &PlayerView) -> usize {
    view.owned_planets
        .iter()
        .filter(|p| {
            p.starbase.is_some()
                && (p.surface.ironium < 30 || p.surface.boranium < 25 || p.surface.germanium < 25)
        })
        .count()
}

fn check_any_op_ready(view: &PlayerView, ops: &[ActiveOp]) -> bool {
    ops.iter().any(|op| match op {
        ActiveOp::Rally { hub_id, min_ships } => view
            .owned_planets
            .iter()
            .find(|p| p.id == *hub_id)
            .is_some_and(|hub| {
                let here: u32 = view
                    .owned_fleets
                    .iter()
                    .filter(|f| {
                        fleet_is_combat_or_bomber(f, &view.empire)
                            && dist2(f.x, f.y, hub.x, hub.y) < 3.0
                    })
                    .map(|f| f.total_ships())
                    .sum();
                here >= *min_ships
            }),
        _ => false,
    })
}

fn count_obsolete_scouts_and_hulls(view: &PlayerView) -> u32 {
    let emp = &view.empire;
    let surveyed_pct = view
        .planet_reports
        .iter()
        .filter(|p| p.intel.as_ref().and_then(|i| i.env).is_some())
        .count() as f32
        / view.planet_reports.len().max(1) as f32;
    let mut excess = 0u32;
    let mut scouts = 0u32;
    for f in &view.owned_fleets {
        for (&did, &cnt) in &f.ships {
            if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                if d.hull == HullId::Scout && !st.is_armed() {
                    scouts += cnt;
                } else if st.is_armed() && st.warp_speed <= 5 && emp.tech.propulsion >= 6 {
                    excess += cnt;
                }
            }
        }
    }
    if surveyed_pct >= 0.75 {
        excess += scouts.saturating_sub(2);
    }
    excess
}

fn print_briefing(session: &PlaySession, banner: Option<&str>) {
    let Some(view) = build_player_view(&session.universe, session.player_emp) else {
        println!("=== EMPIRE {} ELIMINATED ===", session.player_emp);
        return;
    };
    let emp = &view.empire;
    let pop: u32 = view.owned_planets.iter().map(|p| p.population).sum();
    let res = colony_gross_res(&session.universe, session.player_emp);
    let surf_i: u32 = view.owned_planets.iter().map(|p| p.surface.ironium).sum();
    let surf_b: u32 = view.owned_planets.iter().map(|p| p.surface.boranium).sum();
    let surf_g: u32 = view.owned_planets.iter().map(|p| p.surface.germanium).sum();
    let total_ships: u32 = view.owned_fleets.iter().map(|f| f.total_ships()).sum();
    let surveyed = view
        .planet_reports
        .iter()
        .filter(|p| p.intel.as_ref().and_then(|i| i.env).is_some())
        .count();

    if let Some(b) = banner {
        println!("=== {} ===", b);
    }
    println!(
        "COMMANDER BRIEFING | Yr {} | Emp {} ({:?}) | Map {:.0}x{:.0} ({} planets, {} surveyed)",
        view.year,
        emp.id,
        emp.race.prt,
        view.width,
        view.height,
        view.planet_reports.len(),
        surveyed
    );
    println!(
        "  Vital Signs: {} Cols ({:+} vs chk) | Pop {} ({:+}) | Gross {} res/yr | Fleets {} ({} ships)",
        view.owned_planets.len(),
        view.owned_planets.len() as i64 - session.last_checkpoint_cols as i64,
        pop,
        pop as i64 - session.last_checkpoint_pop as i64,
        res,
        view.owned_fleets.len(),
        total_ships
    );
    println!(
        "  Tech (Sum {}, {:+}): E{} W{} P{} C{} El{} B{} | Research {:?} @ {}% | Surface Fe:{} Bo:{} Ge:{} kT",
        emp.tech.total(),
        emp.tech.total() as i32 - session.last_checkpoint_tech as i32,
        emp.tech.energy,
        emp.tech.weapons,
        emp.tech.propulsion,
        emp.tech.construction,
        emp.tech.electronics,
        emp.tech.biotechnology,
        emp.research_field,
        emp.research_pct,
        surf_i,
        surf_b,
        surf_g
    );

    // Bottleneck Alerts
    let starved_sb = count_starved_shipyards(&view);
    let stranded_spokes: usize = view
        .owned_planets
        .iter()
        .filter(|p| {
            p.starbase.is_none()
                && (p.surface.ironium >= 250
                    || p.surface.boranium >= 250
                    || p.surface.germanium >= 250)
        })
        .count();
    let uncol_hab = view
        .planet_reports
        .iter()
        .filter(|p| {
            p.intel.as_ref().is_some_and(|i| i.owner.is_none()) && p.hab_now.unwrap_or(-100) >= 35
        })
        .count();
    let low_fuel = view
        .owned_fleets
        .iter()
        .filter(|f| f.total_ships() > 0 && f.fuel < 80)
        .count();
    println!(
        "  Alerts: StarvedShipyards={} | StrandedSpokes(>250kT)={} | UncolonizedHab>=35%={} | LowFuelFleets={}",
        starved_sb, stranded_spokes, uncol_hab, low_fuel
    );

    // 5-Zone Sector Summary centered on empire centroid
    let (cx, cy) = if view.owned_planets.is_empty() {
        (view.width * 0.5, view.height * 0.5)
    } else {
        let sx: f32 = view.owned_planets.iter().map(|p| p.x).sum();
        let sy: f32 = view.owned_planets.iter().map(|p| p.y).sum();
        let n = view.owned_planets.len() as f32;
        (sx / n, sy / n)
    };
    let core_r = (view.width * 0.16).max(110.0);
    let mut zones: [(&str, usize, usize, usize, u32, u32); 5] = [
        ("Core", 0, 0, 0, 0, 0),
        ("NW  ", 0, 0, 0, 0, 0),
        ("NE  ", 0, 0, 0, 0, 0),
        ("SW  ", 0, 0, 0, 0, 0),
        ("SE  ", 0, 0, 0, 0, 0),
    ];
    let zone_idx = |x: f32, y: f32| -> usize {
        if dist2(x, y, cx, cy) <= core_r {
            0
        } else if x < cx && y < cy {
            1
        } else if x >= cx && y < cy {
            2
        } else if x < cx {
            3
        } else {
            4
        }
    };
    for pr in &view.planet_reports {
        let z = zone_idx(pr.x, pr.y);
        match pr.intel.as_ref().and_then(|i| i.owner) {
            Some(o) if o == emp.id => zones[z].1 += 1,
            Some(_) => zones[z].2 += 1,
            None if pr.hab_now.unwrap_or(-100) >= 35 => zones[z].3 += 1,
            _ => {}
        }
    }
    for f in &view.owned_fleets {
        let z = zone_idx(f.x, f.y);
        zones[z].4 += sim_ai::ai_t4::estimate_owned_fleet_power(f, emp);
    }
    for sf in &view.scanned_fleets {
        if sf.owner != emp.id {
            let z = zone_idx(sf.x, sf.y);
            zones[z].5 += sim_ai::ai_t4::estimate_scanned_fleet_power(sf, emp);
        }
    }
    println!("  Sectors (vs centroid {:.0},{:.0}):", cx, cy);
    for (nm, own, ene, hab, fp, ep) in zones {
        println!(
            "    {}: Own {:>2} | Enemy {:>2} | Hab>=35 {:>2} | FriendlyPwr {:>5} vs EnemyPwr {:>5}",
            nm, own, ene, hab, fp, ep
        );
    }

    // Role-Grouped Fleet Roster
    let (mut ws_f, mut ws_s, mut bm_s, mut sc_s, mut co_s, mut fr_s, mut ml_s) =
        (0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
    for f in &view.owned_fleets {
        let mut is_ws = false;
        for (&did, &cnt) in &f.ships {
            if let Some(d) = emp.designs.iter().find(|d| d.id == did) {
                let st = compute_design_stats_for_race(d, &emp.tech, &emp.race);
                if st.bomb_power > 0 || st.bomb_smart_pop > 0 {
                    bm_s += cnt;
                } else if !st.mine_layers.is_empty() || st.mining_rate > 0 {
                    ml_s += cnt;
                } else if st.is_armed() {
                    is_ws = true;
                    ws_s += cnt;
                } else if st.can_colonize {
                    co_s += cnt;
                } else if st.cargo_capacity > 0 {
                    fr_s += cnt;
                } else {
                    sc_s += cnt;
                }
            }
        }
        if is_ws {
            ws_f += 1;
        }
    }
    println!(
        "  Fleet Roster: Warships {} ({} stacks) | Bombers {} | Scouts {} | Colonizers {} | Freighters {} | Mine/Miner {}",
        ws_s, ws_f, bm_s, sc_s, co_s, fr_s, ml_s
    );
    println!(
        "  Gov: eco={} exp={} log={} cbt={} prof={} | Hubs={} Ops={}",
        session.governor.auto_economy,
        session.governor.auto_expand,
        session.governor.auto_logistics,
        session.governor.auto_combat,
        session.governor.profile,
        session.hubs.len(),
        session.ops.len()
    );

    if !view.recent_replays.is_empty() {
        println!("  Recent Turn Battles ({}):", view.recent_replays.len());
        let base_idx = session
            .captured_replays
            .len()
            .saturating_sub(view.recent_replays.len());
        for (i, rep) in view.recent_replays.iter().enumerate() {
            print_replay_summary(base_idx + i, rep);
        }
    }
    if !view.turn_log.is_empty() {
        println!("  Turn Log Highlights:");
        for entry in view.turn_log.iter().take(6) {
            println!("    - {}", entry.message);
        }
    }
}

fn print_governor_audit(session: &PlaySession) {
    let Some(view) = build_player_view(&session.universe, session.player_emp) else {
        println!("Empire eliminated; cannot audit.");
        return;
    };
    let emp = &view.empire;
    let mut fac_built = 0u64;
    let mut fac_op_max = 0u64;
    let mut mine_built = 0u64;
    let mut mine_op_max = 0u64;
    let mut spoke_stranded = 0usize;
    let mut spoke_kt = 0u32;
    let mut sb_starved = 0usize;
    let mut mature_no_sb = 0usize;
    let mut mature_low_def = 0usize;
    let mut donor_over_50 = 0usize;

    for p in &view.owned_planets {
        let f_op = ((p.population as u64 * emp.race.factory_operable as u64) / 10_000).max(1);
        let m_op = ((p.population as u64 * emp.race.mine_operable as u64) / 10_000).max(1);
        fac_built += p.factories as u64;
        fac_op_max += f_op;
        mine_built += p.mines as u64;
        mine_op_max += m_op;

        if p.starbase.is_none() {
            let mx = p
                .surface
                .ironium
                .max(p.surface.boranium)
                .max(p.surface.germanium);
            if mx > 200 {
                spoke_stranded += 1;
                spoke_kt += p.surface.total();
            }
            if p.factories >= 20 {
                mature_no_sb += 1;
            }
        } else if p.surface.ironium < 40 || p.surface.boranium < 40 || p.surface.germanium < 40 {
            sb_starved += 1;
        }
        if p.factories >= 20 && p.defenses < 15 && emp.race.prt != Prt::Ar {
            mature_low_def += 1;
        }
        let max_p = planet_max_pop(p, emp);
        if max_p > 0 && p.population * 100 >= max_p * 50 {
            donor_over_50 += 1;
        }
    }

    let uncol_35 = view
        .planet_reports
        .iter()
        .filter(|p| {
            p.intel.as_ref().is_some_and(|i| i.owner.is_none()) && p.hab_now.unwrap_or(-100) >= 35
        })
        .count();
    let mut active_cols = 0u32;
    let mut active_fr_troop = 0u32;
    let mut combat_fleets = 0u32;
    let mut one_ship_combat = 0u32;
    for f in &view.owned_fleets {
        if f.total_ships() == 0 {
            continue;
        }
        if f.cargo_colonists > 0 && !fleet_has_colonizer(f, emp) {
            active_fr_troop += 1;
        }
        if fleet_has_colonizer(f, emp) {
            active_cols += f.total_ships();
        }
        let armed = fleet_is_combat_or_bomber(f, emp);
        if armed {
            combat_fleets += 1;
            if f.total_ships() == 1 {
                one_ship_combat += 1;
            }
        }
    }

    let obsolete = count_obsolete_scouts_and_hulls(&view);
    let cols_cnt = view.owned_planets.len().max(1);
    let fac_util = 100.0 * (fac_built.min(fac_op_max) as f64) / fac_op_max.max(1) as f64;
    let mine_util = 100.0 * (mine_built.min(mine_op_max) as f64) / mine_op_max.max(1) as f64;
    let one_ship_pct = 100.0 * one_ship_combat as f64 / combat_fleets.max(1) as f64;

    println!(
        "=== GOVERNOR EFFECTIVENESS AUDIT (Yr {} | {:?}) ===",
        view.year, emp.race.prt
    );
    println!(
        "  1. Infra Utilization  : Fac {}/{} ({:.1}% op cap) | Mines {}/{} ({:.1}% op cap)",
        fac_built, fac_op_max, fac_util, mine_built, mine_op_max, mine_util
    );
    println!(
        "  2. Mineral Logistics  : Stranded Spokes(>200kT)={} ({} kT) | Starved Shipyards(<40kT)={}",
        spoke_stranded, spoke_kt, sb_starved
    );
    println!(
        "  3. Expansion/Breeding : Uncolonized Hab>=35%={} (Colonizers={}) | Donors>=50%cap={} (Troop/Breeder Frt={})",
        uncol_35, active_cols, donor_over_50, active_fr_troop
    );
    println!(
        "  4. Fleet Hygiene      : Fleets/Col={:.2} ({}/{}) | 1-ship Combat={:.1}% ({}/{}) | Obsolete/Excess={}",
        view.owned_fleets.len() as f64 / cols_cnt as f64,
        view.owned_fleets.len(),
        cols_cnt,
        one_ship_pct,
        one_ship_combat,
        combat_fleets,
        obsolete
    );
    println!(
        "  5. Colony Hardening   : Mature(>=20f) No-Starbase={} | Low-Defense(<15)={}",
        mature_no_sb, mature_low_def
    );
    println!(
        "  6. Research/Eco Tax   : Field={:?} Tax={}% TechSum={} GrossRes={}",
        emp.research_field,
        emp.research_pct,
        emp.tech.total(),
        colony_gross_res(&session.universe, session.player_emp)
    );
}

fn fleet_has_colonizer(f: &Fleet, emp: &Empire) -> bool {
    f.ships.iter().any(|(&did, &c)| {
        c > 0
            && emp.designs.iter().find(|d| d.id == did).is_some_and(|d| {
                compute_design_stats_for_race(d, &emp.tech, &emp.race).can_colonize
            })
    })
}
