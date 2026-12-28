use crate::planet_names::{generate_planet_names, PlanetNameTheme};
use crate::rules::{
    compute_design_stats_for_race, env_for_approx_hab, race_preset, starter_designs,
    starter_designs_for_race, starting_tech_for_race,
};
use crate::spatial::SpatialGrid;
use crate::state::{
    AiDifficulty, BattlePlan, DesignId, Empire, EmpireId, Environment, Fleet, HullId, Lrt,
    Minerals, NextResearchPolicy, Planet, PlanetId, Prt, RaceConfig, TechField, UniverseState,
    Waypoint, WaypointTask, Wormhole, WormholeStability,
};
use rand::seq::SliceRandom;
use rand::Rng;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UniverseDensity {
    Sparse,
    #[default]
    Normal,
    Dense,
    Packed,
}

impl UniverseDensity {
    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sparse" => Some(Self::Sparse),
            "normal" => Some(Self::Normal),
            "dense" => Some(Self::Dense),
            "packed" => Some(Self::Packed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UniverseSize {
    Tiny,
    Small,
    Medium,
    Large,
    Huge,
}

impl UniverseSize {
    pub fn dimensions(self) -> (f32, f32) {
        match self {
            UniverseSize::Tiny => (400.0, 400.0),
            UniverseSize::Small => (800.0, 800.0),
            UniverseSize::Medium => (1200.0, 1200.0),
            UniverseSize::Large => (1600.0, 1600.0),
            UniverseSize::Huge => (2000.0, 2000.0),
        }
    }

    pub fn planet_count(self, density: UniverseDensity) -> usize {
        planet_count_for(self, density)
    }

    pub fn default_planets(self) -> usize {
        planet_count_for(self, UniverseDensity::Normal)
    }

    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tiny" => Some(UniverseSize::Tiny),
            "small" => Some(UniverseSize::Small),
            "medium" => Some(UniverseSize::Medium),
            "large" => Some(UniverseSize::Large),
            "huge" => Some(UniverseSize::Huge),
            _ => None,
        }
    }
}

pub fn planet_count_for(size: UniverseSize, density: UniverseDensity) -> usize {
    match (size, density) {
        (UniverseSize::Tiny, UniverseDensity::Sparse) => 24,
        (UniverseSize::Tiny, UniverseDensity::Normal) => 32,
        (UniverseSize::Tiny, UniverseDensity::Dense) => 48,
        (UniverseSize::Tiny, UniverseDensity::Packed) => 64,
        (UniverseSize::Small, UniverseDensity::Sparse) => 60,
        (UniverseSize::Small, UniverseDensity::Normal) => 96,
        (UniverseSize::Small, UniverseDensity::Dense) => 140,
        (UniverseSize::Small, UniverseDensity::Packed) => 192,
        (UniverseSize::Medium, UniverseDensity::Sparse) => 135,
        (UniverseSize::Medium, UniverseDensity::Normal) => 216,
        (UniverseSize::Medium, UniverseDensity::Dense) => 300,
        (UniverseSize::Medium, UniverseDensity::Packed) => 432,
        (UniverseSize::Large, UniverseDensity::Sparse) => 240,
        (UniverseSize::Large, UniverseDensity::Normal) => 384,
        (UniverseSize::Large, UniverseDensity::Dense) => 540,
        (UniverseSize::Large, UniverseDensity::Packed) => 720,
        (UniverseSize::Huge, UniverseDensity::Sparse) => 380,
        (UniverseSize::Huge, UniverseDensity::Normal) => 600,
        (UniverseSize::Huge, UniverseDensity::Dense) => 800,
        (UniverseSize::Huge, UniverseDensity::Packed) => 960,
    }
}

pub fn apply_leftover_points(planet: &mut Planet, race: &RaceConfig, leftover_pts: u32) {
    let pts = leftover_pts.min(50);
    if pts == 0 {
        return;
    }
    match race.leftover_spend {
        crate::state::LeftoverSpend::SurfaceMinerals => {
            let bonus = pts * 10;
            if planet.surface.ironium <= planet.surface.boranium
                && planet.surface.ironium <= planet.surface.germanium
            {
                planet.surface.ironium = planet.surface.ironium.saturating_add(bonus);
            } else if planet.surface.boranium <= planet.surface.germanium {
                planet.surface.boranium = planet.surface.boranium.saturating_add(bonus);
            } else {
                planet.surface.germanium = planet.surface.germanium.saturating_add(bonus);
            }
        }
        crate::state::LeftoverSpend::Mines => {
            if race.prt != Prt::Ar {
                planet.mines = planet.mines.saturating_add(pts / 2);
            }
        }
        crate::state::LeftoverSpend::Factories => {
            if race.prt != Prt::Ar {
                planet.factories = planet.factories.saturating_add(pts / 5);
            }
        }
        crate::state::LeftoverSpend::Defenses => {
            if race.prt != Prt::Ar {
                planet.defenses = planet.defenses.saturating_add(pts / 10);
            }
        }
        crate::state::LeftoverSpend::MineralConcentration => {
            let bonus = pts / 3;
            if planet.concentrations.ironium <= planet.concentrations.boranium
                && planet.concentrations.ironium <= planet.concentrations.germanium
            {
                planet.concentrations.ironium = (planet.concentrations.ironium + bonus).min(120);
            } else if planet.concentrations.boranium <= planet.concentrations.germanium {
                planet.concentrations.boranium = (planet.concentrations.boranium + bonus).min(120);
            } else {
                planet.concentrations.germanium =
                    (planet.concentrations.germanium + bonus).min(120);
            }
        }
    }
}

pub fn generate_galaxy(seed: u64, num_planets: usize, num_empires: usize) -> UniverseState {
    generate_galaxy_with_size(seed, num_planets, num_empires, 400.0, 400.0)
}

pub fn generate_galaxy_with_size(
    seed: u64,
    num_planets: usize,
    num_empires: usize,
    width: f32,
    height: f32,
) -> UniverseState {
    generate_galaxy_internal(
        seed,
        num_planets,
        num_empires,
        width,
        height,
        &BTreeMap::new(),
        &BTreeMap::new(),
        PlanetNameTheme::Astronomical,
    )
}

pub fn generate_galaxy_with_races(
    seed: u64,
    num_planets: usize,
    num_empires: usize,
    width: f32,
    height: f32,
    player_race: RaceConfig,
) -> UniverseState {
    let mut custom_races = BTreeMap::new();
    custom_races.insert(1, player_race);
    generate_galaxy_internal(
        seed,
        num_planets,
        num_empires,
        width,
        height,
        &custom_races,
        &BTreeMap::new(),
        PlanetNameTheme::Astronomical,
    )
}

pub fn generate_galaxy_full(
    seed: u64,
    num_planets: usize,
    num_empires: usize,
    width: f32,
    height: f32,
    player_race: Option<RaceConfig>,
    name_theme: PlanetNameTheme,
) -> UniverseState {
    let mut custom_races = BTreeMap::new();
    if let Some(r) = player_race {
        custom_races.insert(1, r);
    }
    generate_galaxy_internal(
        seed,
        num_planets,
        num_empires,
        width,
        height,
        &custom_races,
        &BTreeMap::new(),
        name_theme,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn generate_galaxy_with_custom_races(
    seed: u64,
    num_planets: usize,
    num_empires: usize,
    width: f32,
    height: f32,
    custom_races: &BTreeMap<EmpireId, RaceConfig>,
    empire_names: &BTreeMap<EmpireId, String>,
    name_theme: PlanetNameTheme,
) -> UniverseState {
    generate_galaxy_internal(
        seed,
        num_planets,
        num_empires,
        width,
        height,
        custom_races,
        empire_names,
        name_theme,
    )
}

#[allow(clippy::too_many_arguments)]
fn generate_galaxy_internal(
    seed: u64,
    num_planets: usize,
    num_empires: usize,
    width: f32,
    height: f32,
    custom_races: &BTreeMap<EmpireId, RaceConfig>,
    empire_names: &BTreeMap<EmpireId, String>,
    name_theme: PlanetNameTheme,
) -> UniverseState {
    let has_custom_races = !custom_races.is_empty();
    let num_empires = num_empires.max(2);
    let num_planets = num_planets.max(num_empires * 4).max(12);
    let mut rng = ChaCha8Rng::seed_from_u64(seed);
    let width = if width.is_finite() {
        width.clamp(200.0, 2000.0)
    } else {
        400.0
    };
    let height = if height.is_finite() {
        height.clamp(200.0, 2000.0)
    } else {
        400.0
    };
    let (margin, min_dist) =
        if (width - 400.0).abs() < f32::EPSILON && (height - 400.0).abs() < f32::EPSILON {
            (30.0f32, 24.0f32)
        } else {
            let min_side = width.min(height);
            let margin = (min_side * 0.075).clamp(20.0, 45.0);
            let usable_w = (width - 2.0 * margin).max(40.0);
            let usable_h = (height - 2.0 * margin).max(40.0);
            let usable_area = usable_w * usable_h;
            let scaled_min_dist = 24.0 * (min_side / 400.0).sqrt();
            let density_cap = (usable_area / num_planets as f32).sqrt() * 0.55;
            let min_dist = scaled_min_dist.min(density_cap).max(12.0);
            (margin, min_dist)
        };

    let mut coords: Vec<(f32, f32)> = Vec::with_capacity(num_planets);
    let mut coord_grid = SpatialGrid::with_capacity(min_dist.max(16.0), num_planets);
    for _ in 0..num_planets {
        let mut chosen = (
            rng.gen_range(margin..(width - margin)),
            rng.gen_range(margin..(height - margin)),
        );
        for _attempt in 0..40 {
            let cx = rng.gen_range(margin..(width - margin));
            let cy = rng.gen_range(margin..(height - margin));
            if !coord_grid.any_within(cx, cy, min_dist, |_, _, &()| true) {
                chosen = (cx, cy);
                break;
            }
        }
        let rounded = (chosen.0.round(), chosen.1.round());
        coord_grid.insert(rounded.0, rounded.1, ());
        coords.push(rounded);
    }

    let planet_names = generate_planet_names(name_theme, num_planets, seed);
    let mut planets = Vec::with_capacity(num_planets);
    for (i, &(x, y)) in coords.iter().enumerate() {
        let base_name = planet_names[i].clone();
        // Generate diverse planetary environments: ~55% near center/temperate, ~30% varied, ~15% harsh extremes.
        let env = if rng.gen_bool(0.55) {
            Environment::new(
                rng.gen_range(20..=80),
                rng.gen_range(20..=80),
                rng.gen_range(20..=80),
            )
        } else if rng.gen_bool(0.75) {
            Environment::new(
                rng.gen_range(8..=92),
                rng.gen_range(8..=92),
                rng.gen_range(8..=92),
            )
        } else {
            Environment::new(
                rng.gen_range(0..=100),
                rng.gen_range(0..=100),
                rng.gen_range(0..=100),
            )
        };
        planets.push(Planet {
            id: i as PlanetId,
            name: base_name,
            x,
            y,
            concentrations: Minerals::new(
                rng.gen_range(15..=120),
                rng.gen_range(15..=120),
                rng.gen_range(15..=120),
            ),
            surface: Minerals::new(
                rng.gen_range(40..=220),
                rng.gen_range(40..=220),
                rng.gen_range(40..=220),
            ),
            env,
            original_env: env,
            is_homeworld: false,
            owner: None,
            population: 0,
            mines: 0,
            factories: 0,
            defenses: 0,
            has_scanner: false,
            mining_depletion_accum: Minerals::zero(),
            starbase: None,
            is_orbital_colony: false,
            route_target: None,
            packet_dest: None,
            packet_warp: 0,
            queue: Vec::new(),
        });
    }

    // Place empire homeworlds as well separated as possible using farthest-point selection.
    let center_x = width * 0.5;
    let center_y = height * 0.5;
    let first_home = (0..planets.len())
        .max_by(|&a, &b| {
            let da = (planets[a].x - center_x).powi(2) + (planets[a].y - center_y).powi(2);
            let db = (planets[b].x - center_x).powi(2) + (planets[b].y - center_y).powi(2);
            da.total_cmp(&db).then_with(|| b.cmp(&a))
        })
        .unwrap_or(0);
    let mut home_indices = vec![first_home];
    while home_indices.len() < num_empires {
        let mut best_idx = 0usize;
        let mut best_min_d2 = -1.0f32;
        for idx in 0..planets.len() {
            if home_indices.contains(&idx) {
                continue;
            }
            let min_d2 = home_indices
                .iter()
                .map(|&hi| {
                    (planets[idx].x - planets[hi].x).powi(2)
                        + (planets[idx].y - planets[hi].y).powi(2)
                })
                .fold(f32::INFINITY, f32::min);
            if min_d2 > best_min_d2 {
                best_min_d2 = min_d2;
                best_idx = idx;
            }
        }
        home_indices.push(best_idx);
    }
    crate::fair_start::even_out_homes(&planets, &mut home_indices, width, height, seed);
    crate::fair_start::deal_world_types(&mut planets, &home_indices, width, height, seed);

    let mut slot_rng = ChaCha8Rng::seed_from_u64(seed ^ 0x517c_c1b7_2722_0a95);
    home_indices.shuffle(&mut slot_rng);

    let mut empires = BTreeMap::new();
    let mut fleets = BTreeMap::new();
    let mut next_fleet_id = 1u32;
    let mut next_design_id = 1u32;

    const AI_PRT_CYCLE: [Prt; 10] = [
        Prt::Wm,
        Prt::He,
        Prt::Ss,
        Prt::Is,
        Prt::Ca,
        Prt::Sd,
        Prt::Pp,
        Prt::It,
        Prt::Ar,
        Prt::Joat,
    ];

    let mut ai_cycle_idx = 0usize;
    for (e_idx, &home_idx) in home_indices.iter().enumerate() {
        let empire_id = (e_idx + 1) as u32;
        let is_custom_seat = custom_races.contains_key(&empire_id);
        let name = empire_names
            .get(&empire_id)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if empire_id == 1 {
                    "Terran Republic".to_string()
                } else if is_custom_seat {
                    format!("Commander {}", empire_id)
                } else {
                    format!("AI Syndicate {}", empire_id - 1)
                }
            });
        let (race, tech, designs) = if has_custom_races {
            let r = if let Some(custom_r) = custom_races.get(&empire_id) {
                custom_r.clone()
            } else {
                let prt = AI_PRT_CYCLE[ai_cycle_idx % AI_PRT_CYCLE.len()];
                ai_cycle_idx += 1;
                race_preset(prt)
            };
            let t = starting_tech_for_race(&r);
            let d = starter_designs_for_race(empire_id, next_design_id, &r);
            (r, t, d)
        } else {
            let r = RaceConfig::default();
            (
                r.clone(),
                starting_tech_for_race(&r),
                starter_designs(empire_id, next_design_id),
            )
        };
        let scout_id: DesignId = next_design_id;
        let colony_id: DesignId = next_design_id + 1;
        let starbase_id: DesignId = next_design_id + 3;
        next_design_id += designs.len() as u32;

        let ideal_env = race.ideal_env();
        let base_start_pop = if race.has_lrt(Lrt::Lsp) {
            17_500u32
        } else {
            25_000u32
        };
        let is_dual_start =
            has_custom_races && num_planets >= 36 && matches!(race.prt, Prt::It | Prt::Pp);
        let (hw_pop, second_pop) = if is_dual_start {
            ((base_start_pop * 80) / 100, (base_start_pop * 40) / 100)
        } else {
            (base_start_pop, 0)
        };

        let is_ar = race.prt == Prt::Ar;
        let (px, py, pid) = {
            let p = &mut planets[home_idx];
            p.owner = Some(empire_id);
            p.env = ideal_env;
            p.original_env = ideal_env;
            p.is_homeworld = true;
            p.is_orbital_colony = is_ar;
            p.concentrations = Minerals::new(85, 85, 85);
            p.surface = Minerals::new(350, 280, 260);
            p.population = hw_pop;
            p.mines = if is_ar { 0 } else { 10 };
            p.factories = if is_ar { 0 } else { 10 };
            p.has_scanner = !is_ar;
            p.starbase = Some(starbase_id);
            if is_custom_seat {
                let pts = crate::rules::evaluate_race_points(&race).leftover_capped;
                apply_leftover_points(p, &race, pts);
            }
            (p.x, p.y, p.id)
        };

        let sec_sb_id = designs
            .iter()
            .find(|d| d.hull == HullId::OrbitalFort)
            .map(|d| d.id)
            .unwrap_or(starbase_id);
        let mut sec_world = None;
        if second_pop > 0 {
            if let Some(sec_idx) = planets
                .iter()
                .enumerate()
                .filter(|(_, cand)| cand.owner.is_none())
                .min_by(|(_, a), (_, b)| {
                    let da = (a.x - px).powi(2) + (a.y - py).powi(2);
                    let db = (b.x - px).powi(2) + (b.y - py).powi(2);
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(idx, _)| idx)
            {
                let sec_env = env_for_approx_hab(82, &race);
                let sp = &mut planets[sec_idx];
                sp.owner = Some(empire_id);
                sp.env = sec_env;
                sp.original_env = sec_env;
                sp.is_homeworld = false;
                sp.is_orbital_colony = is_ar;
                sp.concentrations = Minerals::new(65, 65, 65);
                sp.surface = Minerals::new(150, 120, 100);
                sp.population = second_pop;
                sp.mines = 10;
                sp.factories = 4;
                sp.defenses = 0;
                sp.has_scanner = true;
                sp.starbase = Some(sec_sb_id);
                sec_world = Some((sp.x, sp.y, sp.id));
            }
        }

        // Starter Scout fleet
        let mut scout_ships = BTreeMap::new();
        scout_ships.insert(scout_id, 1);
        fleets.insert(
            next_fleet_id,
            Fleet {
                id: next_fleet_id,
                name: format!("{} Scout #1", name),
                owner: empire_id,
                x: px,
                y: py,
                ships: scout_ships.clone(),
                armor_damage: BTreeMap::new(),
                cargo_colonists: 0,
                cargo_minerals: Minerals::zero(),
                fuel: compute_design_stats_for_race(&designs[0], &tech, &race).fuel_capacity,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: px,
                    y: py,
                    planet_id: Some(pid),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        next_fleet_id += 1;

        if let Some((sx, sy, spid)) = sec_world {
            fleets.insert(
                next_fleet_id,
                Fleet {
                    id: next_fleet_id,
                    name: format!("{} Scout #2", name),
                    owner: empire_id,
                    x: sx,
                    y: sy,
                    ships: scout_ships,
                    armor_damage: BTreeMap::new(),
                    cargo_colonists: 0,
                    cargo_minerals: Minerals::zero(),
                    fuel: compute_design_stats_for_race(&designs[0], &tech, &race).fuel_capacity,
                    repeat_orders: false,
                    battle_plan: BattlePlan::default(),
                    waypoints: vec![Waypoint {
                        x: sx,
                        y: sy,
                        planet_id: Some(spid),
                        target_fleet_id: None,
                        warp: 5,
                        task: WaypointTask::None,
                    }],
                },
            );
            next_fleet_id += 1;
        }

        // Starter Colony Ship (loaded with 2,500 starter colonists)
        let mut col_ships = BTreeMap::new();
        col_ships.insert(colony_id, 1);
        fleets.insert(
            next_fleet_id,
            Fleet {
                id: next_fleet_id,
                name: format!("{} Mayflower #1", name),
                owner: empire_id,
                x: px,
                y: py,
                ships: col_ships,
                armor_damage: BTreeMap::new(),
                cargo_colonists: 2_500,
                cargo_minerals: Minerals::zero(),
                fuel: compute_design_stats_for_race(&designs[1], &tech, &race).fuel_capacity,
                repeat_orders: false,
                battle_plan: BattlePlan::default(),
                waypoints: vec![Waypoint {
                    x: px,
                    y: py,
                    planet_id: Some(pid),
                    target_fleet_id: None,
                    warp: 5,
                    task: WaypointTask::None,
                }],
            },
        );
        next_fleet_id += 1;

        if has_custom_races && race.prt == Prt::Sd {
            if let Some(ml_design) = designs.iter().find(|d| d.hull == HullId::MiniMineLayer) {
                let mut ml_ships = BTreeMap::new();
                ml_ships.insert(ml_design.id, 1);
                fleets.insert(
                    next_fleet_id,
                    Fleet {
                        id: next_fleet_id,
                        name: format!("{} Minelayer #1", name),
                        owner: empire_id,
                        x: px,
                        y: py,
                        ships: ml_ships,
                        armor_damage: BTreeMap::new(),
                        cargo_colonists: 0,
                        cargo_minerals: Minerals::zero(),
                        fuel: compute_design_stats_for_race(ml_design, &tech, &race).fuel_capacity,
                        repeat_orders: false,
                        battle_plan: BattlePlan::default(),
                        waypoints: vec![Waypoint {
                            x: px,
                            y: py,
                            planet_id: Some(pid),
                            target_fleet_id: None,
                            warp: 5,
                            task: WaypointTask::None,
                        }],
                    },
                );
                next_fleet_id += 1;
            }
        }
        if has_custom_races && race.has_lrt(Lrt::Arm) {
            if let Some(mm_design) = designs.iter().find(|d| d.hull == HullId::MidgetMiner) {
                let mut mm_ships = BTreeMap::new();
                mm_ships.insert(mm_design.id, 2);
                fleets.insert(
                    next_fleet_id,
                    Fleet {
                        id: next_fleet_id,
                        name: format!("{} Miner #1", name),
                        owner: empire_id,
                        x: px,
                        y: py,
                        ships: mm_ships,
                        armor_damage: BTreeMap::new(),
                        cargo_colonists: 0,
                        cargo_minerals: Minerals::zero(),
                        fuel: compute_design_stats_for_race(mm_design, &tech, &race).fuel_capacity,
                        repeat_orders: false,
                        battle_plan: BattlePlan::default(),
                        waypoints: vec![Waypoint {
                            x: px,
                            y: py,
                            planet_id: Some(pid),
                            target_fleet_id: None,
                            warp: 5,
                            task: WaypointTask::None,
                        }],
                    },
                );
                next_fleet_id += 1;
            }
        }

        empires.insert(
            empire_id,
            Empire {
                id: empire_id,
                name,
                race,
                ai_difficulty: AiDifficulty::default(),
                ai_cheese: None,
                ai_wasm_bot_id: None,
                ai_wasm_lineage_id: None,
                ai_wasm_bot_name: None,
                tech,
                research_field: TechField::Weapons,
                research_pct: 25,
                research_invested: 0,
                designs,
                research_progress: BTreeMap::new(),
                next_research: NextResearchPolicy::SameField,
                planet_intel: BTreeMap::new(),
                seen_designs: BTreeMap::new(),
                known_wormhole_links: BTreeSet::new(),
                unlocked_mt_parts: BTreeSet::new(),
            },
        );
    }

    let teams: BTreeMap<EmpireId, crate::state::TeamId> = empires
        .keys()
        .map(|&eid| (eid, eid as crate::state::TeamId))
        .collect();

    let mut universe = UniverseState {
        year: 2400,
        seed,
        width,
        height,
        planets,
        fleets,
        empires,
        teams,
        next_fleet_id,
        next_design_id,
        minefields: BTreeMap::new(),
        next_minefield_id: 1,
        packets: BTreeMap::new(),
        next_packet_id: 1,
        salvage: BTreeMap::new(),
        next_salvage_id: 1,
        enable_wormholes: false,
        wormholes: BTreeMap::new(),
        next_wormhole_id: 1,
        enable_mystery_trader: false,
        mystery_traders: BTreeMap::new(),
        next_trader_id: 1,
        replays: Vec::new(),
        turn_logs: BTreeMap::new(),
        log_history: BTreeMap::new(),
        retired_fleets: BTreeMap::new(),
        turn_mine_contacts: BTreeMap::new(),
        fleet_motion: BTreeMap::new(),
        public_scores: true,
        wasm_bot_states: BTreeMap::new(),
    };
    crate::visibility::refresh_all_intel(&mut universe);
    universe
}

pub fn target_wormhole_count(width: f32, height: f32) -> usize {
    let max_dim = width.max(height);
    if max_dim <= 500.0 {
        1
    } else if max_dim <= 900.0 {
        2
    } else if max_dim <= 1300.0 {
        3
    } else if max_dim <= 1700.0 {
        4
    } else {
        5
    }
}

pub fn pick_wormhole_endpoint(
    universe: &UniverseState,
    rng: &mut ChaCha8Rng,
    other: Option<(f32, f32)>,
) -> (f32, f32) {
    let margin = 35.0f32
        .min(universe.width * 0.15)
        .min(universe.height * 0.15);
    let min_x = margin;
    let max_x = (universe.width - margin).max(min_x + 1.0);
    let min_y = margin;
    let max_y = (universe.height - margin).max(min_y + 1.0);
    let min_pair_sep = (universe.width.min(universe.height) * 0.25).max(80.0);

    for _ in 0..80 {
        let x = rng.gen_range(min_x..=max_x).round();
        let y = rng.gen_range(min_y..=max_y).round();
        if let Some((ox, oy)) = other {
            if (x - ox).hypot(y - oy) < min_pair_sep {
                continue;
            }
        }
        let near_planet = universe
            .planets
            .iter()
            .any(|p| (p.x - x).hypot(p.y - y) < 20.0);
        if near_planet {
            continue;
        }
        let near_wh = universe
            .wormholes
            .values()
            .any(|w| (w.ax - x).hypot(w.ay - y) < 25.0 || (w.bx - x).hypot(w.by - y) < 25.0);
        if near_wh {
            continue;
        }
        return (x, y);
    }
    (
        rng.gen_range(min_x..=max_x).round(),
        rng.gen_range(min_y..=max_y).round(),
    )
}

pub fn spawn_single_wormhole(universe: &mut UniverseState, rng: &mut ChaCha8Rng) {
    let (ax, ay) = pick_wormhole_endpoint(universe, rng, None);
    let (bx, by) = pick_wormhole_endpoint(universe, rng, Some((ax, ay)));
    let roll = rng.gen_range(0u8..10);
    let stability = match roll {
        0..=2 => WormholeStability::RockSolid,
        3..=5 => WormholeStability::Stable,
        6..=7 => WormholeStability::MostlyStable,
        _ => WormholeStability::Average,
    };
    let id = universe.next_wormhole_id;
    universe.next_wormhole_id = universe.next_wormhole_id.saturating_add(1);
    universe.wormholes.insert(
        id,
        Wormhole {
            id,
            ax,
            ay,
            bx,
            by,
            stability,
            age: 0,
        },
    );
}

pub fn seed_initial_wormholes(universe: &mut UniverseState) {
    if !universe.enable_wormholes || !universe.wormholes.is_empty() {
        return;
    }
    let mut rng =
        ChaCha8Rng::seed_from_u64(universe.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x574F_524D);
    let count = target_wormhole_count(universe.width, universe.height);
    for _ in 0..count {
        spawn_single_wormhole(universe, &mut rng);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_seed_generates_identical_galaxy() {
        let g1 = generate_galaxy(42, 24, 2);
        let g2 = generate_galaxy(42, 24, 2);
        assert_eq!(g1, g2);
        assert_eq!(g1.planets.len(), 24);
        assert_eq!(g1.empires.len(), 2);
    }

    #[test]
    fn tiny_and_huge_sizes_generate_within_bounds() {
        let (tw, th) = UniverseSize::Tiny.dimensions();
        let tiny = generate_galaxy_with_size(99, UniverseSize::Tiny.default_planets(), 2, tw, th);
        assert_eq!(tiny.width, 400.0);
        assert_eq!(tiny.height, 400.0);
        assert_eq!(tiny.planets.len(), 32);
        assert!(tiny
            .planets
            .iter()
            .all(|p| p.x > 0.0 && p.x < tiny.width && p.y > 0.0 && p.y < tiny.height));

        let (hw, hh) = UniverseSize::Huge.dimensions();
        let huge1 = generate_galaxy_with_size(77, UniverseSize::Huge.default_planets(), 4, hw, hh);
        let huge2 = generate_galaxy_with_size(77, UniverseSize::Huge.default_planets(), 4, hw, hh);
        assert_eq!(huge1, huge2);
        assert_eq!(huge1.width, 2000.0);
        assert_eq!(huge1.height, 2000.0);
        assert_eq!(huge1.planets.len(), 600);
        assert_eq!(huge1.empires.len(), 4);
        assert!(huge1
            .planets
            .iter()
            .all(|p| p.x > 0.0 && p.x < huge1.width && p.y > 0.0 && p.y < huge1.height));

        let unique_names: std::collections::BTreeSet<&str> =
            huge1.planets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(unique_names.len(), 600);
    }

    #[test]
    fn huge_packed_960_planets_16_empires_perf_and_uniqueness() {
        let t0 = std::time::Instant::now();
        let (hw, hh) = UniverseSize::Huge.dimensions();
        let packed = planet_count_for(UniverseSize::Huge, UniverseDensity::Packed);
        assert_eq!(packed, 960);
        let mut g = generate_galaxy_full(
            808,
            packed,
            16,
            hw,
            hh,
            Some(race_preset(Prt::Joat)),
            PlanetNameTheme::SciFiSurvey,
        );
        assert_eq!(g.planets.len(), 960);
        assert_eq!(g.empires.len(), 16);
        let unique_names: std::collections::BTreeSet<&str> =
            g.planets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(unique_names.len(), 960);

        crate::turn::resolve_turn(&mut g, &std::collections::BTreeMap::new());
        let view = crate::visibility::build_player_view(&g, 1).expect("player 1 view");
        assert_eq!(view.planet_reports.len(), 960);
        let elapsed = t0.elapsed();
        assert!(
            elapsed.as_secs_f32() < 3.0,
            "960-planet 16-empire turn+view took {:?}",
            elapsed
        );
    }

    #[test]
    fn all_ten_prt_starter_galaxies_validate_cleanly() {
        for prt in Prt::ALL {
            let mut r = race_preset(prt);
            if prt == Prt::He {
                r.lrts.insert(Lrt::Arm);
            }
            let g = generate_galaxy_with_races(123, 36, 2, 500.0, 500.0, r.clone());
            let emp1 = &g.empires[&1];
            for d in &emp1.designs {
                crate::rules::validate_design_strict_for_race(d, &emp1.tech, &emp1.race)
                    .unwrap_or_else(|e| {
                        panic!("PRT {:?} starter design {} invalid: {}", prt, d.name, e)
                    });
            }
            let own_planets: Vec<_> = g.planets.iter().filter(|p| p.owner == Some(1)).collect();
            if matches!(prt, Prt::It | Prt::Pp) {
                assert_eq!(
                    own_planets.len(),
                    2,
                    "PRT {:?} must start with 2 colonies on Small+ maps",
                    prt
                );
                let hw = own_planets.iter().find(|p| p.is_homeworld).unwrap();
                let col2 = own_planets.iter().find(|p| !p.is_homeworld).unwrap();
                assert_eq!(hw.population, 20_000);
                assert_eq!(col2.population, 10_000);
                assert_eq!(col2.mines, 10);
                assert_eq!(col2.factories, 4);
                assert_eq!(col2.defenses, 0);
                let sb2_hull = emp1
                    .designs
                    .iter()
                    .find(|d| Some(d.id) == col2.starbase)
                    .map(|d| d.hull);
                assert_eq!(sb2_hull, Some(HullId::OrbitalFort));
            } else {
                assert_eq!(own_planets.len(), 1);
            }
            if prt == Prt::Ar {
                assert!(own_planets[0].is_orbital_colony);
                assert_eq!(own_planets[0].mines, 0);
            }
        }
    }

    #[test]
    fn leftover_points_apply_classic_ssg_bonuses_to_homeworld() {
        use crate::state::LeftoverSpend;

        let mut base_hum = race_preset(Prt::Joat);
        base_hum.leftover_spend = LeftoverSpend::SurfaceMinerals;
        let g_min = generate_galaxy_with_races(55, 24, 2, 400.0, 400.0, base_hum.clone());
        let hw_min = g_min
            .planets
            .iter()
            .find(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        let expected_pts = crate::rules::evaluate_race_points(&base_hum).leftover_capped;
        assert!(expected_pts > 0);
        // Rarest starter mineral is Germanium (260 vs 350/280).
        assert_eq!(hw_min.surface.germanium, 260 + expected_pts * 10);

        let mut fac = race_preset(Prt::Ss);
        let ss_pts = crate::rules::evaluate_race_points(&fac).leftover_capped;
        assert!(ss_pts >= 10);
        fac.leftover_spend = LeftoverSpend::Factories;
        let g_fac = generate_galaxy_with_races(55, 24, 2, 400.0, 400.0, fac.clone());
        let hw_fac = g_fac
            .planets
            .iter()
            .find(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        assert_eq!(hw_fac.factories, 10 + ss_pts / 5);

        let mut mines = race_preset(Prt::Ss);
        mines.leftover_spend = LeftoverSpend::Mines;
        let g_mines = generate_galaxy_with_races(55, 24, 2, 400.0, 400.0, mines);
        let hw_mines = g_mines
            .planets
            .iter()
            .find(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        assert_eq!(hw_mines.mines, 10 + ss_pts / 2);

        let mut defs = race_preset(Prt::Ss);
        defs.leftover_spend = LeftoverSpend::Defenses;
        let g_defs = generate_galaxy_with_races(55, 24, 2, 400.0, 400.0, defs);
        let hw_defs = g_defs
            .planets
            .iter()
            .find(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        assert_eq!(hw_defs.defenses, ss_pts / 10);

        // AR ignores factories leftover spend gracefully.
        let mut ar = race_preset(Prt::Ar);
        ar.leftover_spend = LeftoverSpend::Factories;
        let g_ar = generate_galaxy_with_races(55, 24, 2, 400.0, 400.0, ar);
        let hw_ar = g_ar
            .planets
            .iter()
            .find(|p| p.owner == Some(1) && p.is_homeworld)
            .unwrap();
        assert_eq!(hw_ar.factories, 0);
    }

    #[test]
    fn homeworld_placement_is_symmetric_for_two_empires() {
        let mut sum_dist_e1 = 0.0f64;
        let mut sum_dist_e2 = 0.0f64;
        let mut sum_near_e1 = 0u64;
        let mut sum_near_e2 = 0u64;
        let seeds = 20u64;
        for seed in 1..=seeds {
            let g = generate_galaxy_with_size(seed, 72, 2, 800.0, 800.0);
            let hw1 = g
                .planets
                .iter()
                .find(|p| p.owner == Some(1) && p.is_homeworld)
                .unwrap();
            let hw2 = g
                .planets
                .iter()
                .find(|p| p.owner == Some(2) && p.is_homeworld)
                .unwrap();
            sum_dist_e1 += ((hw1.x - 400.0).hypot(hw1.y - 400.0)) as f64;
            sum_dist_e2 += ((hw2.x - 400.0).hypot(hw2.y - 400.0)) as f64;
            let near1 = g
                .planets
                .iter()
                .filter(|p| p.id != hw1.id && (p.x - hw1.x).hypot(p.y - hw1.y) <= 200.0)
                .count() as u64;
            let near2 = g
                .planets
                .iter()
                .filter(|p| p.id != hw2.id && (p.x - hw2.x).hypot(p.y - hw2.y) <= 200.0)
                .count() as u64;
            sum_near_e1 += near1;
            sum_near_e2 += near2;
        }
        let mean_dist_e1 = sum_dist_e1 / seeds as f64;
        let mean_dist_e2 = sum_dist_e2 / seeds as f64;
        let mean_near_e1 = sum_near_e1 as f64 / seeds as f64;
        let mean_near_e2 = sum_near_e2 as f64 / seeds as f64;
        assert!(
            (mean_dist_e1 - mean_dist_e2).abs() < 25.0,
            "E1 vs E2 center-dist asymmetry: {:.2} vs {:.2}",
            mean_dist_e1,
            mean_dist_e2
        );
        assert!(
            (mean_near_e1 - mean_near_e2).abs() < 2.0,
            "E1 vs E2 nearby-planet asymmetry: {:.2} vs {:.2}",
            mean_near_e1,
            mean_near_e2
        );
    }
}
