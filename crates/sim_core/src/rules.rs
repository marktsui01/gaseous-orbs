use crate::state::{
    ComponentId, ComputedShipStats, Cost, DesignId, Empire, EmpireId, Environment, HullId, Lrt,
    MineType, Minerals, Planet, Prt, QueueItemKind, RaceConfig, ShipDesign, SlotAssignment,
    SlotType, TeamId, TechCostMod, TechField, TechLevels, UniverseState, WeaponMountStats,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize)]
pub struct HullSlotDef {
    pub slot_type: SlotType,
    pub allowed_types: &'static [SlotType],
    pub max_count: u8,
    pub required: bool,
}

impl HullSlotDef {
    pub fn accepts(&self, comp: &ComponentSpec) -> bool {
        self.allowed_types
            .iter()
            .any(|t| comp.allowed_slots.contains(t))
    }
}

const ST_ENGINE: &[SlotType] = &[SlotType::Engine];
const ST_SCANNER: &[SlotType] = &[SlotType::Scanner];
const ST_SHIELD: &[SlotType] = &[SlotType::Shield];
const ST_ARMOR: &[SlotType] = &[SlotType::Armor];
const ST_WEAPON: &[SlotType] = &[SlotType::Weapon];
const ST_BOMB: &[SlotType] = &[SlotType::Bomb];
const ST_MINING: &[SlotType] = &[SlotType::Mining];
const ST_MINE_LAYER: &[SlotType] = &[SlotType::MineLayer];
const ST_ELECTRICAL: &[SlotType] = &[SlotType::Electrical];
const ST_MECHANICAL: &[SlotType] = &[SlotType::Mechanical];
const ST_GENERAL: &[SlotType] = &[SlotType::General];
const ST_SHIELD_ARMOR: &[SlotType] = &[SlotType::Shield, SlotType::Armor];
const ST_ELEC_MECH: &[SlotType] = &[SlotType::Electrical, SlotType::Mechanical];
const ST_SEM: &[SlotType] = &[
    SlotType::Scanner,
    SlotType::Electrical,
    SlotType::Mechanical,
];
const ST_SHIELD_EM: &[SlotType] = &[SlotType::Shield, SlotType::Electrical, SlotType::Mechanical];
const ST_SHIELD_WEAP: &[SlotType] = &[SlotType::Shield, SlotType::Weapon];
const ST_MINE_EM: &[SlotType] = &[
    SlotType::MineLayer,
    SlotType::Electrical,
    SlotType::Mechanical,
];
const ST_SCAN_ARM_EM: &[SlotType] = &[
    SlotType::Scanner,
    SlotType::Armor,
    SlotType::Electrical,
    SlotType::Mechanical,
];
const ST_ORB_ELEC: &[SlotType] = &[SlotType::Orbital, SlotType::Electrical];

const fn slot_req_engine(max_count: u8) -> HullSlotDef {
    HullSlotDef {
        slot_type: SlotType::Engine,
        allowed_types: ST_ENGINE,
        max_count,
        required: true,
    }
}

const fn slot(
    slot_type: SlotType,
    allowed_types: &'static [SlotType],
    max_count: u8,
) -> HullSlotDef {
    HullSlotDef {
        slot_type,
        allowed_types,
        max_count,
        required: false,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HullSpec {
    pub id: HullId,
    pub name: &'static str,
    pub req_construction: u8,
    pub base_mass: u32,
    pub base_armor: u32,
    pub base_initiative: u8,
    pub cargo_capacity: u32,
    pub fuel_capacity: u32,
    pub fuel_gen_per_year: u32,
    pub cost: Cost,
    pub is_starbase: bool,
    pub dock_capacity: Option<u32>,
    pub slots: &'static [HullSlotDef],
}

#[derive(Debug, Clone, Serialize)]
pub enum ComponentKind {
    Engine {
        ideal_warp: u8,
        free_warp: u8,
        is_ramscoop: bool,
        is_radiating: bool,
        fuel_eff: [u16; 10],
    },
    Beam {
        range: u8,
        damage: u32,
        initiative: u8,
        is_gatling: bool,
        is_sapper: bool,
    },
    Torpedo {
        range: u8,
        damage: u32,
        accuracy: f32,
        initiative: u8,
        is_capital_missile: bool,
    },
    Shield {
        shields: u32,
    },
    Armor {
        armor: u32,
    },
    Sharmor {
        shields: u32,
        armor: u32,
    },
    ShieldWithCloak {
        shields: u32,
        cloak_pts: u32,
    },
    ArmorWithCloak {
        armor: u32,
        cloak_pts: u32,
    },
    Computer {
        accuracy_bonus: f32,
        initiative_bonus: u8,
    },
    Capacitor {
        beam_mult_bonus: f32,
    },
    CapacitorWithInit {
        beam_mult_bonus: f32,
        initiative_bonus: u8,
    },
    Deflector {
        damage_reduction: f32,
    },
    Jammer {
        jammer_pct: f32,
    },
    Thruster {
        speed_quarters_bonus: u8,
    },
    Scanner {
        normal_range: f32,
        pen_range: f32,
    },
    ScannerWithStealAndCloak {
        normal_range: f32,
        pen_range: f32,
        cloak_pts: u32,
        steal_cargo: bool,
        steal_planet: bool,
    },
    Cloak {
        cloak_pts: u32,
        /// Classic Stars! Transport Cloak: does nothing on a design that mounts weapons.
        unarmed_only: bool,
    },
    TachyonDetector,
    MineLayer {
        mine_type: MineType,
        mines_per_year: u32,
    },
    Cargo {
        capacity: u32,
    },
    FuelTank {
        capacity: u32,
    },
    FuelGenerator {
        capacity: u32,
        fuel_gen_per_year: u32,
    },
    Miner {
        mining_rate: u32,
    },
    OrbitalTerraform {
        terraform_rate: u32,
    },
    Stargate {
        max_mass: u32,
        max_range: u32,
    },
    MassDriver {
        warp_rating: u8,
    },
    ColonyPod,
    OrbitalConstructionPod,
    Bomb {
        bomb_power: u32,
        inst_power: u32,
        is_smart: bool,
        retro_terraform: u32,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentSpec {
    pub id: ComponentId,
    pub name: &'static str,
    pub req_tech: TechLevels,
    pub mass: u32,
    pub cost: Cost,
    pub allowed_slots: &'static [SlotType],
    pub kind: ComponentKind,
}

const SLOTS_SCOUT: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Scanner, ST_SCANNER, 1),
    slot(SlotType::General, ST_GENERAL, 1),
];

const SLOTS_COLONY: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Mechanical, ST_MECHANICAL, 1),
];

const SLOTS_SMALL_FREIGHTER: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Scanner, ST_SEM, 1),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 1),
];

const SLOTS_FREIGHTER: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Scanner, ST_SEM, 1),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 1),
];

const SLOTS_PRIVATEER: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 2),
    slot(SlotType::Scanner, ST_SEM, 1),
    slot(SlotType::General, ST_GENERAL, 1),
    slot(SlotType::General, ST_GENERAL, 1),
];

const SLOTS_FRIGATE: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Scanner, ST_SCANNER, 2),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 2),
];

const SLOTS_DESTROYER: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Weapon, ST_WEAPON, 1),
    slot(SlotType::Weapon, ST_WEAPON, 1),
    slot(SlotType::General, ST_GENERAL, 1),
    slot(SlotType::Armor, ST_ARMOR, 2),
    slot(SlotType::Mechanical, ST_MECHANICAL, 1),
    slot(SlotType::Electrical, ST_ELECTRICAL, 1),
];

const SLOTS_BOMBER: &[HullSlotDef] = &[slot_req_engine(1), slot(SlotType::Bomb, ST_BOMB, 2)];

const SLOTS_CRUISER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Shield, ST_SHIELD_EM, 1),
    slot(SlotType::Shield, ST_SHIELD_EM, 1),
    slot(SlotType::Weapon, ST_WEAPON, 2),
    slot(SlotType::Weapon, ST_WEAPON, 2),
    slot(SlotType::General, ST_GENERAL, 2),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 2),
];

const SLOTS_BATTLESHIP: &[HullSlotDef] = &[
    slot_req_engine(4),
    slot(SlotType::Scanner, ST_SEM, 1),
    slot(SlotType::Shield, ST_SHIELD, 8),
    slot(SlotType::Weapon, ST_WEAPON, 6),
    slot(SlotType::Weapon, ST_WEAPON, 6),
    slot(SlotType::Weapon, ST_WEAPON, 2),
    slot(SlotType::Weapon, ST_WEAPON, 2),
    slot(SlotType::Weapon, ST_WEAPON, 4),
    slot(SlotType::Armor, ST_ARMOR, 6),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
];

const SLOTS_SUPER_FUEL_XPORT: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Shield, ST_SHIELD, 2),
    slot(SlotType::Scanner, ST_SCANNER, 1),
];

const SLOTS_STARBASE: &[HullSlotDef] = &[
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Shield, ST_SHIELD, 16),
    slot(SlotType::Shield, ST_SHIELD, 16),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 16),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 16),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
];

const SLOTS_LARGE_FREIGHTER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Scanner, ST_SEM, 2),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 2),
];

const SLOTS_SUPER_FREIGHTER: &[HullSlotDef] = &[
    slot_req_engine(3),
    slot(SlotType::Scanner, ST_SEM, 3),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 5),
    slot(SlotType::Electrical, ST_ELECTRICAL, 2),
];

const SLOTS_FUEL_TRANSPORT: &[HullSlotDef] =
    &[slot_req_engine(1), slot(SlotType::Shield, ST_SHIELD, 1)];

const SLOTS_B17_BOMBER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Scanner, ST_SEM, 1),
];

const SLOTS_B52_BOMBER: &[HullSlotDef] = &[
    slot_req_engine(3),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Scanner, ST_SEM, 2),
    slot(SlotType::Shield, ST_SHIELD, 2),
];

const SLOTS_BATTLE_CRUISER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Shield, ST_SHIELD_EM, 2),
    slot(SlotType::Shield, ST_SHIELD_EM, 2),
    slot(SlotType::Weapon, ST_WEAPON, 3),
    slot(SlotType::Weapon, ST_WEAPON, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 4),
];

const SLOTS_GALLEON: &[HullSlotDef] = &[
    slot_req_engine(4),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 2),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 2),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::MineLayer, ST_MINE_EM, 2),
    slot(SlotType::Electrical, ST_ELEC_MECH, 2),
    slot(SlotType::Scanner, ST_SCANNER, 2),
];

const SLOTS_NUBIAN: &[HullSlotDef] = &[
    slot_req_engine(3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
    slot(SlotType::General, ST_GENERAL, 3),
];

const SLOTS_ORBITAL_FORT: &[HullSlotDef] = &[
    slot(SlotType::Weapon, ST_WEAPON, 12),
    slot(SlotType::Weapon, ST_WEAPON, 12),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 12),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 12),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
];

const SLOTS_SPACE_DOCK: &[HullSlotDef] = &[
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Shield, ST_SHIELD, 24),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 24),
    slot(SlotType::Electrical, ST_ELECTRICAL, 2),
    slot(SlotType::Electrical, ST_ELECTRICAL, 2),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
];

const SLOTS_ULTRA_STATION: &[HullSlotDef] = &[
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Weapon, ST_WEAPON, 16),
    slot(SlotType::Shield, ST_SHIELD, 20),
    slot(SlotType::Shield, ST_SHIELD, 20),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 20),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 20),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
];

const SLOTS_DEATH_STAR: &[HullSlotDef] = &[
    slot(SlotType::Weapon, ST_WEAPON, 32),
    slot(SlotType::Weapon, ST_WEAPON, 32),
    slot(SlotType::Weapon, ST_WEAPON, 32),
    slot(SlotType::Weapon, ST_WEAPON, 32),
    slot(SlotType::Shield, ST_SHIELD, 30),
    slot(SlotType::Shield, ST_SHIELD, 30),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 20),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 20),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
    slot(SlotType::Orbital, ST_ORB_ELEC, 1),
];

const SLOTS_MINI_COLONY: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Mechanical, ST_MECHANICAL, 1),
];

const SLOTS_MIDGET_MINER: &[HullSlotDef] =
    &[slot_req_engine(1), slot(SlotType::Mining, ST_MINING, 2)];

const SLOTS_MINI_MINER: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::Scanner, ST_SEM, 1),
    slot(SlotType::Mining, ST_MINING, 1),
    slot(SlotType::Mining, ST_MINING, 1),
];

const SLOTS_MINER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Scanner, ST_SCAN_ARM_EM, 2),
    slot(SlotType::Mining, ST_MINING, 2),
    slot(SlotType::Mining, ST_MINING, 1),
    slot(SlotType::Mining, ST_MINING, 2),
    slot(SlotType::Mining, ST_MINING, 1),
];

const SLOTS_MAXI_MINER: &[HullSlotDef] = &[
    slot_req_engine(3),
    slot(SlotType::Scanner, ST_SCAN_ARM_EM, 2),
    slot(SlotType::Mining, ST_MINING, 4),
    slot(SlotType::Mining, ST_MINING, 1),
    slot(SlotType::Mining, ST_MINING, 4),
    slot(SlotType::Mining, ST_MINING, 1),
];

const SLOTS_ULTRA_MINER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Scanner, ST_SCAN_ARM_EM, 3),
    slot(SlotType::Mining, ST_MINING, 4),
    slot(SlotType::Mining, ST_MINING, 2),
    slot(SlotType::Mining, ST_MINING, 4),
    slot(SlotType::Mining, ST_MINING, 2),
];

const SLOTS_META_MORPH: &[HullSlotDef] = &[
    slot_req_engine(3),
    slot(SlotType::General, ST_GENERAL, 8),
    slot(SlotType::General, ST_GENERAL, 2),
    slot(SlotType::General, ST_GENERAL, 2),
    slot(SlotType::General, ST_GENERAL, 1),
    slot(SlotType::General, ST_GENERAL, 2),
    slot(SlotType::General, ST_GENERAL, 2),
];

const SLOTS_ROGUE: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 3),
    slot(SlotType::MineLayer, ST_MINE_EM, 2),
    slot(SlotType::Scanner, ST_SCANNER, 1),
    slot(SlotType::General, ST_GENERAL, 2),
    slot(SlotType::General, ST_GENERAL, 2),
    slot(SlotType::MineLayer, ST_MINE_EM, 2),
    slot(SlotType::Electrical, ST_ELECTRICAL, 1),
    slot(SlotType::Electrical, ST_ELECTRICAL, 1),
];

const SLOTS_STEALTH_BOMBER: &[HullSlotDef] = &[
    slot_req_engine(2),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Bomb, ST_BOMB, 4),
    slot(SlotType::Scanner, ST_SEM, 1),
    slot(SlotType::Electrical, ST_ELECTRICAL, 3),
];

const SLOTS_DREADNOUGHT: &[HullSlotDef] = &[
    slot_req_engine(5),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 4),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 4),
    slot(SlotType::Weapon, ST_WEAPON, 6),
    slot(SlotType::Weapon, ST_WEAPON, 6),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Electrical, ST_ELECTRICAL, 4),
    slot(SlotType::Weapon, ST_WEAPON, 8),
    slot(SlotType::Weapon, ST_WEAPON, 8),
    slot(SlotType::Armor, ST_ARMOR, 8),
    slot(SlotType::Weapon, ST_SHIELD_WEAP, 5),
    slot(SlotType::Weapon, ST_SHIELD_WEAP, 5),
    slot(SlotType::General, ST_GENERAL, 2),
];

const SLOTS_MINI_MINE_LAYER: &[HullSlotDef] = &[
    slot_req_engine(1),
    slot(SlotType::MineLayer, ST_MINE_LAYER, 2),
    slot(SlotType::MineLayer, ST_MINE_LAYER, 2),
    slot(SlotType::Scanner, ST_SEM, 1),
];

const SLOTS_SUPER_MINE_LAYER: &[HullSlotDef] = &[
    slot_req_engine(3),
    slot(SlotType::MineLayer, ST_MINE_LAYER, 8),
    slot(SlotType::MineLayer, ST_MINE_LAYER, 8),
    slot(SlotType::Shield, ST_SHIELD_ARMOR, 3),
    slot(SlotType::Scanner, ST_SEM, 3),
    slot(SlotType::MineLayer, ST_MINE_EM, 3),
];

pub fn hull_spec(id: HullId) -> HullSpec {
    match id {
        HullId::Scout => HullSpec {
            id,
            name: "Scout",
            req_construction: 0,
            base_mass: 8,
            base_armor: 20,
            base_initiative: 1,
            cargo_capacity: 0,
            fuel_capacity: 50,
            fuel_gen_per_year: 0,
            cost: Cost::new(10, 4, 2, 4),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_SCOUT,
        },
        HullId::ColonyShip => HullSpec {
            id,
            name: "Colony Ship",
            req_construction: 0,
            base_mass: 20,
            base_armor: 20,
            base_initiative: 0,
            cargo_capacity: 25,
            fuel_capacity: 200,
            fuel_gen_per_year: 0,
            cost: Cost::new(20, 10, 0, 15),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_COLONY,
        },
        HullId::SmallFreighter => HullSpec {
            id,
            name: "Small Freighter",
            req_construction: 0,
            base_mass: 25,
            base_armor: 25,
            base_initiative: 0,
            cargo_capacity: 70,
            fuel_capacity: 130,
            fuel_gen_per_year: 0,
            cost: Cost::new(20, 12, 0, 17),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_SMALL_FREIGHTER,
        },
        HullId::MediumFreighter => HullSpec {
            id,
            name: "Medium Freighter",
            req_construction: 3,
            base_mass: 60,
            base_armor: 50,
            base_initiative: 0,
            cargo_capacity: 210,
            fuel_capacity: 450,
            fuel_gen_per_year: 0,
            cost: Cost::new(40, 20, 0, 19),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_FREIGHTER,
        },
        HullId::LargeFreighter => HullSpec {
            id,
            name: "Large Freighter",
            req_construction: 8,
            base_mass: 125,
            base_armor: 150,
            base_initiative: 0,
            cargo_capacity: 1200,
            fuel_capacity: 2600,
            fuel_gen_per_year: 0,
            cost: Cost::new(100, 35, 0, 21),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_LARGE_FREIGHTER,
        },
        HullId::SuperFreighter => HullSpec {
            id,
            name: "Super Freighter",
            req_construction: 13,
            base_mass: 175,
            base_armor: 400,
            base_initiative: 0,
            cargo_capacity: 3000,
            fuel_capacity: 8000,
            fuel_gen_per_year: 0,
            cost: Cost::new(125, 45, 0, 21),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_SUPER_FREIGHTER,
        },
        HullId::FuelTransport => HullSpec {
            id,
            name: "Fuel Transport",
            req_construction: 4,
            base_mass: 12,
            base_armor: 5,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 750,
            fuel_gen_per_year: 200,
            cost: Cost::new(50, 10, 0, 5),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_FUEL_TRANSPORT,
        },
        HullId::Privateer => HullSpec {
            id,
            name: "Privateer",
            req_construction: 4,
            base_mass: 65,
            base_armor: 150,
            base_initiative: 3,
            cargo_capacity: 250,
            fuel_capacity: 650,
            fuel_gen_per_year: 0,
            cost: Cost::new(50, 50, 3, 2),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_PRIVATEER,
        },
        HullId::Frigate => HullSpec {
            id,
            name: "Frigate",
            req_construction: 6,
            base_mass: 8,
            base_armor: 45,
            base_initiative: 4,
            cargo_capacity: 0,
            fuel_capacity: 125,
            fuel_gen_per_year: 0,
            cost: Cost::new(12, 4, 2, 4),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_FRIGATE,
        },
        HullId::Destroyer => HullSpec {
            id,
            name: "Destroyer",
            req_construction: 3,
            base_mass: 30,
            base_armor: 200,
            base_initiative: 3,
            cargo_capacity: 0,
            fuel_capacity: 280,
            fuel_gen_per_year: 0,
            cost: Cost::new(35, 15, 3, 5),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_DESTROYER,
        },
        HullId::Bomber => HullSpec {
            id,
            name: "Bomber",
            req_construction: 1,
            base_mass: 28,
            base_armor: 50,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 120,
            fuel_gen_per_year: 0,
            cost: Cost::new(35, 20, 5, 10),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_BOMBER,
        },
        HullId::B17Bomber => HullSpec {
            id,
            name: "B-17 Bomber",
            req_construction: 6,
            base_mass: 69,
            base_armor: 175,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 400,
            fuel_gen_per_year: 0,
            cost: Cost::new(150, 55, 10, 10),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_B17_BOMBER,
        },
        HullId::B52Bomber => HullSpec {
            id,
            name: "B-52 Bomber",
            req_construction: 15,
            base_mass: 110,
            base_armor: 450,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 750,
            fuel_gen_per_year: 0,
            cost: Cost::new(280, 90, 15, 10),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_B52_BOMBER,
        },
        HullId::Cruiser => HullSpec {
            id,
            name: "Cruiser",
            req_construction: 9,
            base_mass: 90,
            base_armor: 700,
            base_initiative: 5,
            cargo_capacity: 0,
            fuel_capacity: 600,
            fuel_gen_per_year: 0,
            cost: Cost::new(85, 40, 5, 8),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_CRUISER,
        },
        HullId::BattleCruiser => HullSpec {
            id,
            name: "Battle Cruiser",
            req_construction: 10,
            base_mass: 120,
            base_armor: 1000,
            base_initiative: 5,
            cargo_capacity: 0,
            fuel_capacity: 1400,
            fuel_gen_per_year: 0,
            cost: Cost::new(120, 55, 8, 12),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_BATTLE_CRUISER,
        },
        HullId::Galleon => HullSpec {
            id,
            name: "Galleon",
            req_construction: 11,
            base_mass: 125,
            base_armor: 900,
            base_initiative: 4,
            cargo_capacity: 1000,
            fuel_capacity: 2500,
            fuel_gen_per_year: 0,
            cost: Cost::new(105, 70, 5, 5),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_GALLEON,
        },
        HullId::Battleship => HullSpec {
            id,
            name: "Battleship",
            req_construction: 13,
            base_mass: 222,
            base_armor: 2000,
            base_initiative: 10,
            cargo_capacity: 0,
            fuel_capacity: 2800,
            fuel_gen_per_year: 0,
            cost: Cost::new(225, 120, 25, 20),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_BATTLESHIP,
        },
        HullId::Nubian => HullSpec {
            id,
            name: "Nubian",
            req_construction: 26,
            base_mass: 100,
            base_armor: 5000,
            base_initiative: 2,
            cargo_capacity: 0,
            fuel_capacity: 5000,
            fuel_gen_per_year: 0,
            cost: Cost::new(150, 75, 12, 12),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_NUBIAN,
        },
        HullId::SuperFuelXport => HullSpec {
            id,
            name: "Super Fuel Xport",
            req_construction: 7,
            base_mass: 111,
            base_armor: 12,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 2250,
            fuel_gen_per_year: 200,
            cost: Cost::new(70, 20, 0, 8),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_SUPER_FUEL_XPORT,
        },
        HullId::OrbitalFort => HullSpec {
            id,
            name: "Orbital Fort",
            req_construction: 0,
            base_mass: 0,
            base_armor: 100,
            base_initiative: 10,
            cargo_capacity: 0,
            fuel_capacity: 0,
            fuel_gen_per_year: 0,
            cost: Cost::new(40, 12, 0, 17),
            is_starbase: true,
            dock_capacity: Some(0),
            slots: SLOTS_ORBITAL_FORT,
        },
        HullId::SpaceDock => HullSpec {
            id,
            name: "Space Dock",
            req_construction: 4,
            base_mass: 0,
            base_armor: 250,
            base_initiative: 12,
            cargo_capacity: 0,
            fuel_capacity: 0,
            fuel_gen_per_year: 0,
            cost: Cost::new(100, 20, 5, 25),
            is_starbase: true,
            dock_capacity: Some(200),
            slots: SLOTS_SPACE_DOCK,
        },
        HullId::OrbitalStarbase => HullSpec {
            id,
            name: "Orbital Starbase",
            req_construction: 0,
            base_mass: 0,
            base_armor: 500,
            base_initiative: 14,
            cargo_capacity: 0,
            fuel_capacity: 0,
            fuel_gen_per_year: 0,
            cost: Cost::new(600, 120, 80, 250),
            is_starbase: true,
            dock_capacity: None,
            slots: SLOTS_STARBASE,
        },
        HullId::UltraStation => HullSpec {
            id,
            name: "Ultra Station",
            req_construction: 12,
            base_mass: 0,
            base_armor: 1000,
            base_initiative: 16,
            cargo_capacity: 0,
            fuel_capacity: 0,
            fuel_gen_per_year: 0,
            cost: Cost::new(600, 120, 80, 300),
            is_starbase: true,
            dock_capacity: None,
            slots: SLOTS_ULTRA_STATION,
        },
        HullId::DeathStar => HullSpec {
            id,
            name: "Death Star",
            req_construction: 17,
            base_mass: 0,
            base_armor: 1500,
            base_initiative: 18,
            cargo_capacity: 0,
            fuel_capacity: 0,
            fuel_gen_per_year: 0,
            cost: Cost::new(750, 120, 80, 350),
            is_starbase: true,
            dock_capacity: None,
            slots: SLOTS_DEATH_STAR,
        },
        HullId::MiniColonyShip => HullSpec {
            id,
            name: "Mini-Colony Ship",
            req_construction: 0,
            base_mass: 8,
            base_armor: 10,
            base_initiative: 0,
            cargo_capacity: 10,
            fuel_capacity: 150,
            fuel_gen_per_year: 0,
            cost: Cost::new(3, 2, 0, 2),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_MINI_COLONY,
        },
        HullId::MidgetMiner => HullSpec {
            id,
            name: "Midget Miner",
            req_construction: 0,
            base_mass: 10,
            base_armor: 100,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 210,
            fuel_gen_per_year: 0,
            cost: Cost::new(20, 10, 0, 3),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_MIDGET_MINER,
        },
        HullId::MiniMiner => HullSpec {
            id,
            name: "Mini-Miner",
            req_construction: 2,
            base_mass: 80,
            base_armor: 130,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 210,
            fuel_gen_per_year: 0,
            cost: Cost::new(50, 25, 0, 6),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_MINI_MINER,
        },
        HullId::Miner => HullSpec {
            id,
            name: "Miner",
            req_construction: 6,
            base_mass: 110,
            base_armor: 475,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 500,
            fuel_gen_per_year: 0,
            cost: Cost::new(110, 32, 0, 6),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_MINER,
        },
        HullId::MaxiMiner => HullSpec {
            id,
            name: "Maxi-Miner",
            req_construction: 11,
            base_mass: 110,
            base_armor: 1400,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 850,
            fuel_gen_per_year: 0,
            cost: Cost::new(140, 32, 0, 6),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_MAXI_MINER,
        },
        HullId::UltraMiner => HullSpec {
            id,
            name: "Ultra-Miner",
            req_construction: 14,
            base_mass: 100,
            base_armor: 1500,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 1300,
            fuel_gen_per_year: 0,
            cost: Cost::new(130, 30, 0, 6),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_ULTRA_MINER,
        },
        HullId::MetaMorph => HullSpec {
            id,
            name: "Meta Morph",
            req_construction: 10,
            base_mass: 85,
            base_armor: 500,
            base_initiative: 2,
            cargo_capacity: 300,
            fuel_capacity: 700,
            fuel_gen_per_year: 0,
            cost: Cost::new(120, 50, 12, 12),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_META_MORPH,
        },
        HullId::Rogue => HullSpec {
            id,
            name: "Rogue",
            req_construction: 8,
            base_mass: 75,
            base_armor: 450,
            base_initiative: 4,
            cargo_capacity: 500,
            fuel_capacity: 2250,
            fuel_gen_per_year: 0,
            cost: Cost::new(60, 80, 5, 5),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_ROGUE,
        },
        HullId::StealthBomber => HullSpec {
            id,
            name: "Stealth Bomber",
            req_construction: 8,
            base_mass: 70,
            base_armor: 225,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 750,
            fuel_gen_per_year: 0,
            cost: Cost::new(175, 55, 10, 15),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_STEALTH_BOMBER,
        },
        HullId::Dreadnought => HullSpec {
            id,
            name: "Dreadnought",
            req_construction: 16,
            base_mass: 250,
            base_armor: 4500,
            base_initiative: 10,
            cargo_capacity: 0,
            fuel_capacity: 4500,
            fuel_gen_per_year: 0,
            cost: Cost::new(275, 140, 30, 25),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_DREADNOUGHT,
        },
        HullId::MiniMineLayer => HullSpec {
            id,
            name: "Mini Mine Layer",
            req_construction: 0,
            base_mass: 10,
            base_armor: 60,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 400,
            fuel_gen_per_year: 0,
            cost: Cost::new(20, 8, 2, 5),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_MINI_MINE_LAYER,
        },
        HullId::SuperMineLayer => HullSpec {
            id,
            name: "Super Mine Layer",
            req_construction: 15,
            base_mass: 30,
            base_armor: 1200,
            base_initiative: 0,
            cargo_capacity: 0,
            fuel_capacity: 2200,
            fuel_gen_per_year: 0,
            cost: Cost::new(30, 20, 3, 9),
            is_starbase: false,
            dock_capacity: None,
            slots: SLOTS_SUPER_MINE_LAYER,
        },
    }
}

pub fn component_spec(id: ComponentId) -> ComponentSpec {
    use SlotType::*;
    match id {
        ComponentId::QuickJump5 => ComponentSpec {
            id,
            name: "Quick Jump 5",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 4,
            cost: Cost::new(3, 3, 0, 1),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 5,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 25, 100, 100, 100, 180, 500, 800, 900, 1080],
            },
        },
        ComponentId::LongHump6 => ComponentSpec {
            id,
            name: "Long Hump 6",
            req_tech: TechLevels::new(0, 0, 3, 0, 0, 0),
            mass: 9,
            cost: Cost::new(6, 5, 0, 1),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 6,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 20, 60, 100, 100, 105, 450, 750, 900, 1080],
            },
        },
        ComponentId::DaddyLongLegs7 => ComponentSpec {
            id,
            name: "Daddy Long Legs 7",
            req_tech: TechLevels::new(0, 0, 5, 0, 0, 0),
            mass: 13,
            cost: Cost::new(12, 11, 0, 3),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 7,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 20, 60, 70, 100, 100, 110, 600, 750, 900],
            },
        },
        ComponentId::AlphaDrive8 => ComponentSpec {
            id,
            name: "Alpha Drive 8",
            req_tech: TechLevels::new(0, 0, 7, 0, 0, 0),
            mass: 17,
            cost: Cost::new(28, 16, 0, 3),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 8,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 15, 50, 60, 70, 100, 100, 115, 700, 840],
            },
        },
        ComponentId::TransGalacticDrive => ComponentSpec {
            id,
            name: "Trans-Galactic Drive",
            req_tech: TechLevels::new(0, 0, 9, 0, 0, 0),
            mass: 25,
            cost: Cost::new(50, 20, 20, 9),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 9,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 15, 35, 45, 55, 70, 80, 90, 100, 120],
            },
        },
        ComponentId::TransStar10 => ComponentSpec {
            id,
            name: "Trans-Star 10",
            req_tech: TechLevels::new(0, 0, 23, 0, 0, 0),
            mass: 5,
            cost: Cost::new(10, 3, 0, 3),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 10,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 5, 15, 20, 25, 30, 35, 40, 45, 50],
            },
        },
        ComponentId::RadiatingHydroRam => ComponentSpec {
            id,
            name: "Radiating Hydro-Ram Scoop",
            req_tech: TechLevels::new(2, 0, 6, 0, 0, 0),
            mass: 10,
            cost: Cost::new(8, 3, 2, 9),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 6,
                free_warp: 6,
                is_ramscoop: true,
                is_radiating: true,
                fuel_eff: [0, 0, 0, 0, 0, 0, 165, 375, 600, 720],
            },
        },
        ComponentId::SubGalacticScoop => ComponentSpec {
            id,
            name: "Sub-Galactic Fuel Scoop",
            req_tech: TechLevels::new(2, 0, 8, 0, 0, 0),
            mass: 20,
            cost: Cost::new(12, 4, 4, 7),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 7,
                free_warp: 5,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 85, 105, 210, 380, 456],
            },
        },
        ComponentId::TransGalacticScoop => ComponentSpec {
            id,
            name: "Trans-Galactic Fuel Scoop",
            req_tech: TechLevels::new(3, 0, 9, 0, 0, 0),
            mass: 19,
            cost: Cost::new(18, 5, 4, 12),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 8,
                free_warp: 6,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 0, 88, 100, 145, 174],
            },
        },
        ComponentId::TransGalacticSuperScoop => ComponentSpec {
            id,
            name: "Trans-Galactic Super Scoop",
            req_tech: TechLevels::new(4, 0, 12, 0, 0, 0),
            mass: 18,
            cost: Cost::new(24, 6, 4, 16),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 9,
                free_warp: 7,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 0, 0, 65, 90, 108],
            },
        },
        ComponentId::TransGalacticMizerScoop => ComponentSpec {
            id,
            name: "Trans-Galactic Mizer Scoop",
            req_tech: TechLevels::new(4, 0, 16, 0, 0, 0),
            mass: 11,
            cost: Cost::new(20, 5, 2, 13),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 10,
                free_warp: 8,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 0, 0, 0, 70, 84],
            },
        },
        ComponentId::Laser => ComponentSpec {
            id,
            name: "Laser",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(5, 0, 6, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 1,
                damage: 10,
                initiative: 9,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::XRayLaser => ComponentSpec {
            id,
            name: "X-Ray Laser",
            req_tech: TechLevels::new(0, 3, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(6, 0, 6, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 1,
                damage: 16,
                initiative: 9,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::PulsedSapper => ComponentSpec {
            id,
            name: "Pulsed Sapper",
            req_tech: TechLevels::new(5, 9, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(12, 0, 0, 4),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 3,
                damage: 82,
                initiative: 14,
                is_gatling: false,
                is_sapper: true,
            },
        },
        ComponentId::PhaserBazooka => ComponentSpec {
            id,
            name: "Phaser Bazooka",
            req_tech: TechLevels::new(0, 8, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(11, 0, 8, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 26,
                initiative: 7,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::HeavyBlaster => ComponentSpec {
            id,
            name: "Heavy Blaster",
            req_tech: TechLevels::new(0, 16, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(25, 0, 20, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 3,
                damage: 66,
                initiative: 5,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::GatlingLaser => ComponentSpec {
            id,
            name: "Gatling Laser",
            req_tech: TechLevels::new(0, 11, 0, 0, 0, 0),
            mass: 3,
            cost: Cost::new(13, 0, 20, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 31,
                initiative: 12,
                is_gatling: true,
                is_sapper: false,
            },
        },
        ComponentId::AlphaTorpedo => ComponentSpec {
            id,
            name: "Alpha Torpedo",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 25,
            cost: Cost::new(5, 9, 3, 3),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 4,
                damage: 5,
                accuracy: 0.35,
                initiative: 0,
                is_capital_missile: false,
            },
        },
        ComponentId::BetaTorpedo => ComponentSpec {
            id,
            name: "Beta Torpedo",
            req_tech: TechLevels::new(0, 5, 1, 0, 0, 0),
            mass: 25,
            cost: Cost::new(6, 18, 6, 4),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 4,
                damage: 12,
                accuracy: 0.45,
                initiative: 1,
                is_capital_missile: false,
            },
        },
        ComponentId::DeltaTorpedo => ComponentSpec {
            id,
            name: "Delta Torpedo",
            req_tech: TechLevels::new(0, 10, 2, 0, 0, 0),
            mass: 25,
            cost: Cost::new(8, 22, 8, 5),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 4,
                damage: 26,
                accuracy: 0.60,
                initiative: 1,
                is_capital_missile: false,
            },
        },
        ComponentId::JihadMissile => ComponentSpec {
            id,
            name: "Jihad Missile",
            req_tech: TechLevels::new(0, 12, 6, 0, 0, 0),
            mass: 35,
            cost: Cost::new(13, 37, 13, 9),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 5,
                damage: 85,
                accuracy: 0.20,
                initiative: 0,
                is_capital_missile: true,
            },
        },
        ComponentId::MoleSkinShield => ComponentSpec {
            id,
            name: "Mole-skin Shield",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(4, 1, 0, 1),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 25 },
        },
        ComponentId::CowHideShield => ComponentSpec {
            id,
            name: "Cow-hide Shield",
            req_tech: TechLevels::new(3, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(5, 2, 0, 2),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 40 },
        },
        ComponentId::WolverineShield => ComponentSpec {
            id,
            name: "Wolverine Diffuse Shield",
            req_tech: TechLevels::new(6, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(6, 3, 0, 3),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 60 },
        },
        ComponentId::Tritanium => ComponentSpec {
            id,
            name: "Tritanium",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 60,
            cost: Cost::new(10, 5, 0, 0),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 50 },
        },
        ComponentId::Crobmnium => ComponentSpec {
            id,
            name: "Crobmnium",
            req_tech: TechLevels::new(0, 0, 0, 3, 0, 0),
            mass: 56,
            cost: Cost::new(13, 6, 0, 0),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 75 },
        },
        ComponentId::OrganicArmor => ComponentSpec {
            id,
            name: "Organic Armor",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 7),
            mass: 15,
            cost: Cost::new(20, 0, 0, 6),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 175 },
        },
        ComponentId::BattleComputer => ComponentSpec {
            id,
            name: "Battle Computer",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(6, 0, 0, 15),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Computer {
                accuracy_bonus: 0.20,
                initiative_bonus: 1,
            },
        },
        ComponentId::SuperComputer => ComponentSpec {
            id,
            name: "Super Computer",
            req_tech: TechLevels::new(5, 0, 0, 0, 11, 0),
            mass: 1,
            cost: Cost::new(14, 0, 0, 25),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Computer {
                accuracy_bonus: 0.30,
                initiative_bonus: 2,
            },
        },
        ComponentId::EnergyCapacitor => ComponentSpec {
            id,
            name: "Energy Capacitor",
            req_tech: TechLevels::new(7, 0, 0, 0, 4, 0),
            mass: 1,
            cost: Cost::new(5, 0, 0, 8),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Capacitor {
                beam_mult_bonus: 0.10,
            },
        },
        ComponentId::BeamDeflector => ComponentSpec {
            id,
            name: "Beam Deflector",
            req_tech: TechLevels::new(6, 6, 0, 6, 6, 0),
            mass: 1,
            cost: Cost::new(8, 0, 0, 10),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::Deflector {
                damage_reduction: 0.10,
            },
        },
        ComponentId::Jammer10 => ComponentSpec {
            id,
            name: "Jammer 10",
            req_tech: TechLevels::new(2, 0, 0, 0, 6, 0),
            mass: 1,
            cost: Cost::new(6, 0, 0, 2),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Jammer { jammer_pct: 0.10 },
        },
        ComponentId::Jammer20 => ComponentSpec {
            id,
            name: "Jammer 20",
            req_tech: TechLevels::new(4, 0, 0, 0, 10, 0),
            mass: 1,
            cost: Cost::new(20, 1, 0, 5),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Jammer { jammer_pct: 0.20 },
        },
        ComponentId::ManeuveringJet => ComponentSpec {
            id,
            name: "Maneuvering Jet",
            req_tech: TechLevels::new(2, 0, 3, 0, 0, 0),
            mass: 5,
            cost: Cost::new(10, 5, 0, 5),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::Thruster {
                speed_quarters_bonus: 1,
            },
        },
        ComponentId::Overthruster => ComponentSpec {
            id,
            name: "Overthruster",
            req_tech: TechLevels::new(5, 0, 12, 0, 0, 0),
            mass: 5,
            cost: Cost::new(20, 10, 0, 8),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::Thruster {
                speed_quarters_bonus: 2,
            },
        },
        ComponentId::BatScanner => ComponentSpec {
            id,
            name: "Bat Scanner",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(1, 1, 0, 1),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 0.0,
                pen_range: 0.0,
            },
        },
        ComponentId::RhinoScanner => ComponentSpec {
            id,
            name: "Rhino Scanner",
            req_tech: TechLevels::new(0, 0, 0, 0, 1, 0),
            mass: 5,
            cost: Cost::new(3, 3, 0, 2),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 50.0,
                pen_range: 0.0,
            },
        },
        ComponentId::MoleScanner => ComponentSpec {
            id,
            name: "Mole Scanner",
            req_tech: TechLevels::new(0, 0, 0, 0, 4, 0),
            mass: 2,
            cost: Cost::new(9, 2, 0, 2),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 100.0,
                pen_range: 0.0,
            },
        },
        ComponentId::FerretScanner => ComponentSpec {
            id,
            name: "Ferret Scanner",
            req_tech: TechLevels::new(3, 0, 0, 0, 7, 2),
            mass: 2,
            cost: Cost::new(36, 2, 0, 8),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 185.0,
                pen_range: 50.0,
            },
        },
        ComponentId::DolphinScanner => ComponentSpec {
            id,
            name: "Dolphin Scanner",
            req_tech: TechLevels::new(5, 0, 0, 0, 10, 4),
            mass: 4,
            cost: Cost::new(40, 5, 5, 10),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 220.0,
                pen_range: 100.0,
            },
        },
        ComponentId::ElephantScanner => ComponentSpec {
            id,
            name: "Elephant Scanner",
            req_tech: TechLevels::new(6, 0, 0, 0, 16, 7),
            mass: 6,
            cost: Cost::new(70, 8, 5, 14),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 300.0,
                pen_range: 200.0,
            },
        },
        ComponentId::StealthCloak => ComponentSpec {
            id,
            name: "Stealth Cloak",
            req_tech: TechLevels::new(2, 0, 0, 0, 5, 0),
            mass: 2,
            cost: Cost::new(5, 2, 0, 2),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Cloak {
                cloak_pts: 70,
                unarmed_only: false,
            },
        },
        ComponentId::SuperStealthCloak => ComponentSpec {
            id,
            name: "Super-Stealth Cloak",
            req_tech: TechLevels::new(4, 0, 0, 0, 10, 0),
            mass: 3,
            cost: Cost::new(15, 8, 0, 8),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Cloak {
                cloak_pts: 140,
                unarmed_only: false,
            },
        },
        ComponentId::TachyonDetector => ComponentSpec {
            id,
            name: "Tachyon Detector",
            req_tech: TechLevels::new(8, 0, 0, 0, 14, 0),
            mass: 1,
            cost: Cost::new(70, 1, 5, 0),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::TachyonDetector,
        },
        ComponentId::MineDispenser40 => ComponentSpec {
            id,
            name: "Mine Dispenser 40",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 25,
            cost: Cost::new(45, 2, 10, 8),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Standard,
                mines_per_year: 40,
            },
        },
        ComponentId::MineDispenser50 => ComponentSpec {
            id,
            name: "Mine Dispenser 50",
            req_tech: TechLevels::new(2, 0, 0, 0, 0, 4),
            mass: 30,
            cost: Cost::new(55, 2, 12, 10),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Standard,
                mines_per_year: 50,
            },
        },
        ComponentId::MineDispenser130 => ComponentSpec {
            id,
            name: "Mine Dispenser 130",
            req_tech: TechLevels::new(6, 0, 0, 0, 0, 12),
            mass: 30,
            cost: Cost::new(80, 2, 18, 10),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Standard,
                mines_per_year: 130,
            },
        },
        ComponentId::HeavyDispenser50 => ComponentSpec {
            id,
            name: "Heavy Dispenser 50",
            req_tech: TechLevels::new(5, 0, 0, 0, 0, 3),
            mass: 10,
            cost: Cost::new(50, 2, 20, 5),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Heavy,
                mines_per_year: 50,
            },
        },
        ComponentId::SpeedTrap20 => ComponentSpec {
            id,
            name: "Speed Trap 20",
            req_tech: TechLevels::new(0, 0, 2, 0, 0, 2),
            mass: 100,
            cost: Cost::new(60, 30, 0, 12),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::SpeedTrap,
                mines_per_year: 20,
            },
        },
        ComponentId::ColonyModule => ComponentSpec {
            id,
            name: "Colony Module",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 32,
            cost: Cost::new(10, 12, 10, 10),
            allowed_slots: &[Mechanical],
            kind: ComponentKind::ColonyPod,
        },
        ComponentId::CargoPod => ComponentSpec {
            id,
            name: "Cargo Pod",
            req_tech: TechLevels::new(0, 0, 0, 3, 0, 0),
            mass: 5,
            cost: Cost::new(10, 5, 0, 2),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::Cargo { capacity: 50 },
        },
        ComponentId::FuelTank => ComponentSpec {
            id,
            name: "Fuel Tank",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 3,
            cost: Cost::new(4, 6, 0, 0),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::FuelTank { capacity: 250 },
        },
        ComponentId::SuperFuelTank => ComponentSpec {
            id,
            name: "Super Fuel Tank",
            req_tech: TechLevels::new(6, 0, 4, 14, 0, 0),
            mass: 8,
            cost: Cost::new(8, 8, 0, 0),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::FuelTank { capacity: 500 },
        },
        ComponentId::MassDriver5 => ComponentSpec {
            id,
            name: "Mass Driver 5",
            req_tech: TechLevels::new(4, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(70, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 5 },
        },
        ComponentId::MassDriver6 => ComponentSpec {
            id,
            name: "Mass Driver 6",
            req_tech: TechLevels::new(7, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(144, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 6 },
        },
        ComponentId::SuperDriver7 => ComponentSpec {
            id,
            name: "Super Driver 7",
            req_tech: TechLevels::new(9, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(512, 100, 100, 100),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 7 },
        },
        ComponentId::SuperDriver8 => ComponentSpec {
            id,
            name: "Super Driver 8",
            req_tech: TechLevels::new(11, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(256, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 8 },
        },
        ComponentId::SuperDriver9 => ComponentSpec {
            id,
            name: "Super Driver 9",
            req_tech: TechLevels::new(13, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(324, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 9 },
        },
        ComponentId::UltraDriver10 => ComponentSpec {
            id,
            name: "Ultra Driver 10",
            req_tech: TechLevels::new(15, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(968, 100, 100, 100),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 10 },
        },
        ComponentId::UltraDriver11 => ComponentSpec {
            id,
            name: "Ultra Driver 11",
            req_tech: TechLevels::new(17, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(484, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 11 },
        },
        ComponentId::UltraDriver12 => ComponentSpec {
            id,
            name: "Ultra Driver 12",
            req_tech: TechLevels::new(20, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(576, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 12 },
        },
        ComponentId::CherryBomb => ComponentSpec {
            id,
            name: "Cherry Bomb",
            req_tech: TechLevels::new(0, 14, 0, 0, 0, 0),
            mass: 52,
            cost: Cost::new(11, 1, 25, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 250,
                inst_power: 100,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::LbuBomb => ComponentSpec {
            id,
            name: "LBU-17 Bomb",
            req_tech: TechLevels::new(0, 5, 0, 0, 8, 0),
            mass: 30,
            cost: Cost::new(7, 1, 15, 15),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 20,
                inst_power: 160,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::SmartBomb => ComponentSpec {
            id,
            name: "Smart Bomb",
            req_tech: TechLevels::new(0, 5, 0, 0, 0, 7),
            mass: 50,
            cost: Cost::new(27, 1, 22, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 130,
                inst_power: 0,
                is_smart: true,
                retro_terraform: 0,
            },
        },
        ComponentId::RetroBomb => ComponentSpec {
            id,
            name: "Retro Bomb",
            req_tech: TechLevels::new(0, 10, 0, 0, 0, 12),
            mass: 45,
            cost: Cost::new(50, 15, 15, 10),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 0,
                inst_power: 0,
                is_smart: false,
                retro_terraform: 1,
            },
        },
        ComponentId::HushABoom => ComponentSpec {
            id,
            name: "Hush-a-Boom",
            req_tech: TechLevels::new(0, 12, 0, 0, 12, 12),
            mass: 5,
            cost: Cost::new(5, 1, 5, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 300,
                inst_power: 20,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::FuelMizer => ComponentSpec {
            id,
            name: "Fuel Mizer",
            req_tech: TechLevels::new(0, 0, 2, 0, 0, 0),
            mass: 6,
            cost: Cost::new(11, 8, 0, 0),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 6,
                free_warp: 4,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 35, 120, 175, 235, 360, 420],
            },
        },
        ComponentId::Interspace10 => ComponentSpec {
            id,
            name: "Interspace-10",
            req_tech: TechLevels::new(0, 0, 11, 0, 0, 0),
            mass: 25,
            cost: Cost::new(60, 18, 25, 10),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 10,
                free_warp: 1,
                is_ramscoop: false,
                is_radiating: false,
                fuel_eff: [0, 10, 30, 40, 50, 60, 70, 80, 90, 100],
            },
        },
        ComponentId::Blunderbuss => ComponentSpec {
            id,
            name: "Blunderbuss",
            req_tech: TechLevels::new(0, 19, 0, 0, 0, 0),
            mass: 10,
            cost: Cost::new(13, 0, 30, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 0,
                damage: 592,
                initiative: 11,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::GatlingNeutrinoCannon => ComponentSpec {
            id,
            name: "Gatling Neutrino Cannon",
            req_tech: TechLevels::new(0, 17, 0, 0, 0, 0),
            mass: 3,
            cost: Cost::new(17, 0, 28, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 80,
                initiative: 13,
                is_gatling: true,
                is_sapper: false,
            },
        },
        ComponentId::ShadowShield => ComponentSpec {
            id,
            name: "Shadow Shield",
            req_tech: TechLevels::new(7, 0, 0, 0, 3, 0),
            mass: 2,
            cost: Cost::new(7, 3, 0, 3),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::ShieldWithCloak {
                shields: 75,
                cloak_pts: 70,
            },
        },
        ComponentId::CrobySharmor => ComponentSpec {
            id,
            name: "Croby Sharmor",
            req_tech: TechLevels::new(7, 0, 0, 4, 0, 0),
            mass: 10,
            cost: Cost::new(15, 7, 0, 4),
            allowed_slots: &[Shield, Armor, General],
            kind: ComponentKind::Sharmor {
                shields: 60,
                armor: 65,
            },
        },
        ComponentId::DepletedNeutronium => ComponentSpec {
            id,
            name: "Depleted Neutronium",
            req_tech: TechLevels::new(0, 0, 0, 10, 3, 0),
            mass: 50,
            cost: Cost::new(28, 10, 0, 2),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::ArmorWithCloak {
                armor: 200,
                cloak_pts: 50,
            },
        },
        ComponentId::FluxCapacitor => ComponentSpec {
            id,
            name: "Flux Capacitor",
            req_tech: TechLevels::new(14, 0, 0, 0, 8, 0),
            mass: 1,
            cost: Cost::new(5, 0, 0, 8),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Capacitor {
                beam_mult_bonus: 0.20,
            },
        },
        ComponentId::ChameleonScanner => ComponentSpec {
            id,
            name: "Chameleon Scanner",
            req_tech: TechLevels::new(3, 0, 0, 0, 6, 0),
            mass: 6,
            cost: Cost::new(25, 4, 6, 4),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::ScannerWithStealAndCloak {
                normal_range: 160.0,
                pen_range: 45.0,
                cloak_pts: 40,
                steal_cargo: false,
                steal_planet: false,
            },
        },
        ComponentId::PickPocketScanner => ComponentSpec {
            id,
            name: "PickPocket Scanner",
            req_tech: TechLevels::new(4, 0, 0, 0, 4, 4),
            mass: 15,
            cost: Cost::new(35, 8, 10, 6),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::ScannerWithStealAndCloak {
                normal_range: 80.0,
                pen_range: 0.0,
                cloak_pts: 0,
                steal_cargo: true,
                steal_planet: false,
            },
        },
        ComponentId::RobberBaronScanner => ComponentSpec {
            id,
            name: "Robber Baron Scanner",
            req_tech: TechLevels::new(10, 0, 0, 0, 15, 10),
            mass: 20,
            cost: Cost::new(90, 10, 10, 10),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::ScannerWithStealAndCloak {
                normal_range: 220.0,
                pen_range: 120.0,
                cloak_pts: 0,
                steal_cargo: true,
                steal_planet: true,
            },
        },
        ComponentId::TransportCloak => ComponentSpec {
            id,
            name: "Transport Cloak",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(3, 2, 0, 2),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Cloak {
                cloak_pts: 300,
                unarmed_only: true,
            },
        },
        ComponentId::UltraStealthCloak => ComponentSpec {
            id,
            name: "Ultra-Stealth Cloak",
            req_tech: TechLevels::new(10, 0, 0, 0, 12, 0),
            mass: 5,
            cost: Cost::new(25, 10, 0, 10),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Cloak {
                cloak_pts: 540,
                unarmed_only: false,
            },
        },
        ComponentId::HeavyDispenser110 => ComponentSpec {
            id,
            name: "Heavy Dispenser 110",
            req_tech: TechLevels::new(9, 0, 0, 0, 0, 5),
            mass: 15,
            cost: Cost::new(70, 2, 30, 5),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Heavy,
                mines_per_year: 110,
            },
        },
        ComponentId::SpeedTrap50 => ComponentSpec {
            id,
            name: "Speed Trap 50",
            req_tech: TechLevels::new(0, 0, 5, 0, 0, 11),
            mass: 140,
            cost: Cost::new(80, 40, 0, 15),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::SpeedTrap,
                mines_per_year: 50,
            },
        },
        ComponentId::OrbitalConstructionModule => ComponentSpec {
            id,
            name: "Orbital Construction Module",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 50,
            cost: Cost::new(20, 20, 15, 15),
            allowed_slots: &[Mechanical],
            kind: ComponentKind::OrbitalConstructionPod,
        },
        ComponentId::RoboMidgetMiner => ComponentSpec {
            id,
            name: "Robo-Midget Miner",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 80,
            cost: Cost::new(50, 14, 0, 4),
            allowed_slots: &[Mining],
            kind: ComponentKind::Miner { mining_rate: 5 },
        },
        ComponentId::RoboMiniMiner => ComponentSpec {
            id,
            name: "Robo-Mini Miner",
            req_tech: TechLevels::new(0, 0, 0, 2, 1, 0),
            mass: 240,
            cost: Cost::new(100, 30, 0, 7),
            allowed_slots: &[Mining],
            kind: ComponentKind::Miner { mining_rate: 4 },
        },
        ComponentId::RoboMiner => ComponentSpec {
            id,
            name: "Robo-Miner",
            req_tech: TechLevels::new(0, 0, 0, 4, 2, 0),
            mass: 240,
            cost: Cost::new(100, 30, 0, 7),
            allowed_slots: &[Mining],
            kind: ComponentKind::Miner { mining_rate: 12 },
        },
        ComponentId::RoboMaxiMiner => ComponentSpec {
            id,
            name: "Robo-Maxi Miner",
            req_tech: TechLevels::new(0, 0, 0, 7, 4, 0),
            mass: 240,
            cost: Cost::new(100, 30, 0, 7),
            allowed_slots: &[Mining],
            kind: ComponentKind::Miner { mining_rate: 18 },
        },
        ComponentId::RoboSuperMiner => ComponentSpec {
            id,
            name: "Robo-Super Miner",
            req_tech: TechLevels::new(0, 0, 0, 12, 6, 0),
            mass: 240,
            cost: Cost::new(100, 30, 0, 7),
            allowed_slots: &[Mining],
            kind: ComponentKind::Miner { mining_rate: 27 },
        },
        ComponentId::RoboUltraMiner => ComponentSpec {
            id,
            name: "Robo-Ultra Miner",
            req_tech: TechLevels::new(0, 0, 0, 15, 8, 0),
            mass: 80,
            cost: Cost::new(50, 14, 0, 4),
            allowed_slots: &[Mining],
            kind: ComponentKind::Miner { mining_rate: 25 },
        },
        ComponentId::OrbitalAdjuster => ComponentSpec {
            id,
            name: "Orbital Adjuster",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 6),
            mass: 80,
            cost: Cost::new(50, 25, 25, 25),
            allowed_slots: &[Mining],
            kind: ComponentKind::OrbitalTerraform { terraform_rate: 2 },
        },
        ComponentId::Stargate100To250 => ComponentSpec {
            id,
            name: "Stargate 100/250",
            req_tech: TechLevels::new(0, 0, 5, 5, 0, 0),
            mass: 0,
            cost: Cost::new(200, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: 100,
                max_range: 250,
            },
        },
        ComponentId::StargateAnyTo300 => ComponentSpec {
            id,
            name: "Stargate Any/300",
            req_tech: TechLevels::new(0, 0, 6, 10, 0, 0),
            mass: 0,
            cost: Cost::new(250, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: u32::MAX,
                max_range: 300,
            },
        },
        ComponentId::Stargate150To600 => ComponentSpec {
            id,
            name: "Stargate 150/600",
            req_tech: TechLevels::new(0, 0, 11, 7, 0, 0),
            mass: 0,
            cost: Cost::new(500, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: 150,
                max_range: 600,
            },
        },
        ComponentId::Stargate300To500 => ComponentSpec {
            id,
            name: "Stargate 300/500",
            req_tech: TechLevels::new(0, 0, 9, 13, 0, 0),
            mass: 0,
            cost: Cost::new(600, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: 300,
                max_range: 500,
            },
        },
        ComponentId::StargateAnyTo800 => ComponentSpec {
            id,
            name: "Stargate Any/800",
            req_tech: TechLevels::new(0, 0, 12, 18, 0, 0),
            mass: 0,
            cost: Cost::new(700, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: u32::MAX,
                max_range: 800,
            },
        },
        ComponentId::StargateAnyToAny => ComponentSpec {
            id,
            name: "Stargate Any/Any",
            req_tech: TechLevels::new(0, 0, 19, 24, 0, 0),
            mass: 0,
            cost: Cost::new(800, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: u32::MAX,
                max_range: u32::MAX,
            },
        },
        ComponentId::UltraDriver13 => ComponentSpec {
            id,
            name: "Ultra Driver 13",
            req_tech: TechLevels::new(24, 0, 0, 0, 0, 0),
            mass: 0,
            cost: Cost::new(676, 24, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::MassDriver { warp_rating: 13 },
        },
        ComponentId::SettlersDelight => ComponentSpec {
            id,
            name: "Settler's Delight",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(2, 1, 0, 1),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 6,
                free_warp: 6,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 0, 140, 275, 480, 576],
            },
        },
        ComponentId::GalaxyScoop => ComponentSpec {
            id,
            name: "Galaxy Scoop",
            req_tech: TechLevels::new(5, 0, 20, 0, 0, 0),
            mass: 8,
            cost: Cost::new(12, 4, 2, 9),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 10,
                free_warp: 9,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 0, 0, 0, 0, 60],
            },
        },
        ComponentId::YakimoraLightPhaser => ComponentSpec {
            id,
            name: "Yakimora Light Phaser",
            req_tech: TechLevels::new(0, 6, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(7, 0, 8, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 1,
                damage: 26,
                initiative: 9,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::MiniGun => ComponentSpec {
            id,
            name: "Mini Gun",
            req_tech: TechLevels::new(0, 5, 0, 0, 0, 0),
            mass: 3,
            cost: Cost::new(10, 0, 16, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 13,
                initiative: 12,
                is_gatling: true,
                is_sapper: false,
            },
        },
        ComponentId::Blackjack => ComponentSpec {
            id,
            name: "Blackjack",
            req_tech: TechLevels::new(0, 7, 0, 0, 0, 0),
            mass: 10,
            cost: Cost::new(7, 0, 16, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 0,
                damage: 90,
                initiative: 10,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::MiniBlaster => ComponentSpec {
            id,
            name: "Mini Blaster",
            req_tech: TechLevels::new(0, 12, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(9, 0, 10, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 1,
                damage: 66,
                initiative: 9,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::ColloidalPhaser => ComponentSpec {
            id,
            name: "Colloidal Phaser",
            req_tech: TechLevels::new(0, 10, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(18, 0, 14, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 3,
                damage: 26,
                initiative: 5,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::PhasedSapper => ComponentSpec {
            id,
            name: "Phased Sapper",
            req_tech: TechLevels::new(8, 15, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(16, 0, 0, 6),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 3,
                damage: 211,
                initiative: 14,
                is_gatling: false,
                is_sapper: true,
            },
        },
        ComponentId::MyopicDisruptor => ComponentSpec {
            id,
            name: "Myopic Disruptor",
            req_tech: TechLevels::new(0, 18, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(12, 0, 14, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 1,
                damage: 169,
                initiative: 9,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::StreamingPulverizer => ComponentSpec {
            id,
            name: "Streaming Pulverizer",
            req_tech: TechLevels::new(0, 24, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(16, 0, 20, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 1,
                damage: 433,
                initiative: 9,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::AntiMatterPulverizer => ComponentSpec {
            id,
            name: "Anti-Matter Pulverizer",
            req_tech: TechLevels::new(0, 26, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(27, 0, 22, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 433,
                initiative: 8,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::Disruptor => ComponentSpec {
            id,
            name: "Disruptor",
            req_tech: TechLevels::new(0, 20, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(20, 0, 16, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 169,
                initiative: 8,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::SyncroSapper => ComponentSpec {
            id,
            name: "Syncro Sapper",
            req_tech: TechLevels::new(11, 21, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(21, 0, 0, 8),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 3,
                damage: 541,
                initiative: 14,
                is_gatling: false,
                is_sapper: true,
            },
        },
        ComponentId::MegaDisruptor => ComponentSpec {
            id,
            name: "Mega Disruptor",
            req_tech: TechLevels::new(0, 22, 0, 0, 0, 0),
            mass: 2,
            cost: Cost::new(33, 0, 30, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 3,
                damage: 169,
                initiative: 6,
                is_gatling: false,
                is_sapper: false,
            },
        },
        ComponentId::BigMuthaCannon => ComponentSpec {
            id,
            name: "Big Mutha Cannon",
            req_tech: TechLevels::new(0, 23, 0, 0, 0, 0),
            mass: 3,
            cost: Cost::new(23, 0, 36, 0),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Beam {
                range: 2,
                damage: 204,
                initiative: 13,
                is_gatling: true,
                is_sapper: false,
            },
        },
        ComponentId::EpsilonTorpedo => ComponentSpec {
            id,
            name: "Epsilon Torpedo",
            req_tech: TechLevels::new(0, 14, 3, 0, 0, 0),
            mass: 25,
            cost: Cost::new(10, 30, 10, 6),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 5,
                damage: 48,
                accuracy: 0.65,
                initiative: 2,
                is_capital_missile: false,
            },
        },
        ComponentId::RhoTorpedo => ComponentSpec {
            id,
            name: "Rho Torpedo",
            req_tech: TechLevels::new(0, 18, 4, 0, 0, 0),
            mass: 25,
            cost: Cost::new(12, 34, 12, 8),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 5,
                damage: 90,
                accuracy: 0.75,
                initiative: 2,
                is_capital_missile: false,
            },
        },
        ComponentId::UpsilonTorpedo => ComponentSpec {
            id,
            name: "Upsilon Torpedo",
            req_tech: TechLevels::new(0, 22, 5, 0, 0, 0),
            mass: 25,
            cost: Cost::new(15, 40, 14, 9),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 5,
                damage: 169,
                accuracy: 0.75,
                initiative: 3,
                is_capital_missile: false,
            },
        },
        ComponentId::OmegaTorpedo => ComponentSpec {
            id,
            name: "Omega Torpedo",
            req_tech: TechLevels::new(0, 26, 6, 0, 0, 0),
            mass: 25,
            cost: Cost::new(18, 52, 18, 12),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 5,
                damage: 316,
                accuracy: 0.80,
                initiative: 4,
                is_capital_missile: false,
            },
        },
        ComponentId::JuggernautMissile => ComponentSpec {
            id,
            name: "Juggernaut Missile",
            req_tech: TechLevels::new(0, 16, 8, 0, 0, 0),
            mass: 35,
            cost: Cost::new(16, 48, 16, 11),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 5,
                damage: 150,
                accuracy: 0.20,
                initiative: 1,
                is_capital_missile: true,
            },
        },
        ComponentId::DoomsdayMissile => ComponentSpec {
            id,
            name: "Doomsday Missile",
            req_tech: TechLevels::new(0, 20, 10, 0, 0, 0),
            mass: 35,
            cost: Cost::new(20, 60, 20, 13),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 6,
                damage: 280,
                accuracy: 0.25,
                initiative: 2,
                is_capital_missile: true,
            },
        },
        ComponentId::ArmageddonMissile => ComponentSpec {
            id,
            name: "Armageddon Missile",
            req_tech: TechLevels::new(0, 24, 10, 0, 0, 0),
            mass: 35,
            cost: Cost::new(24, 67, 23, 16),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 6,
                damage: 525,
                accuracy: 0.30,
                initiative: 3,
                is_capital_missile: true,
            },
        },
        ComponentId::BearNeutrinoBarrier => ComponentSpec {
            id,
            name: "Bear Neutrino Barrier",
            req_tech: TechLevels::new(10, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(8, 4, 0, 4),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 100 },
        },
        ComponentId::GorillaDelagator => ComponentSpec {
            id,
            name: "Gorilla Delagator",
            req_tech: TechLevels::new(14, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(11, 5, 0, 6),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 175 },
        },
        ComponentId::ElephantHideFortress => ComponentSpec {
            id,
            name: "Elephant Hide Fortress",
            req_tech: TechLevels::new(18, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(15, 8, 0, 10),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 300 },
        },
        ComponentId::CompletePhaseShield => ComponentSpec {
            id,
            name: "Complete Phase Shield",
            req_tech: TechLevels::new(22, 0, 0, 0, 0, 0),
            mass: 1,
            cost: Cost::new(20, 12, 0, 15),
            allowed_slots: &[Shield, General],
            kind: ComponentKind::Shield { shields: 500 },
        },
        ComponentId::CarbonicArmor => ComponentSpec {
            id,
            name: "Carbonic Armor",
            req_tech: TechLevels::new(0, 0, 0, 0, 0, 4),
            mass: 25,
            cost: Cost::new(15, 0, 0, 5),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 100 },
        },
        ComponentId::Strobnium => ComponentSpec {
            id,
            name: "Strobnium",
            req_tech: TechLevels::new(0, 0, 0, 6, 0, 0),
            mass: 54,
            cost: Cost::new(18, 8, 0, 0),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 120 },
        },
        ComponentId::Kelarium => ComponentSpec {
            id,
            name: "Kelarium",
            req_tech: TechLevels::new(0, 0, 0, 9, 0, 0),
            mass: 50,
            cost: Cost::new(25, 9, 1, 0),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 180 },
        },
        ComponentId::FieldedKelarium => ComponentSpec {
            id,
            name: "Fielded Kelarium",
            req_tech: TechLevels::new(4, 0, 0, 10, 0, 0),
            mass: 50,
            cost: Cost::new(28, 10, 0, 2),
            allowed_slots: &[Shield, Armor, General],
            kind: ComponentKind::Sharmor {
                shields: 50,
                armor: 175,
            },
        },
        ComponentId::Neutronium => ComponentSpec {
            id,
            name: "Neutronium",
            req_tech: TechLevels::new(0, 0, 0, 12, 0, 0),
            mass: 45,
            cost: Cost::new(30, 11, 2, 1),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 275 },
        },
        ComponentId::Valanium => ComponentSpec {
            id,
            name: "Valanium",
            req_tech: TechLevels::new(0, 0, 0, 16, 0, 0),
            mass: 40,
            cost: Cost::new(50, 15, 0, 0),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 500 },
        },
        ComponentId::Superlatanium => ComponentSpec {
            id,
            name: "Superlatanium",
            req_tech: TechLevels::new(0, 0, 0, 24, 0, 0),
            mass: 30,
            cost: Cost::new(100, 25, 0, 0),
            allowed_slots: &[Armor, General],
            kind: ComponentKind::Armor { armor: 1500 },
        },
        ComponentId::BattleNexus => ComponentSpec {
            id,
            name: "Battle Nexus",
            req_tech: TechLevels::new(10, 0, 0, 0, 19, 0),
            mass: 1,
            cost: Cost::new(15, 0, 0, 30),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Computer {
                accuracy_bonus: 0.50,
                initiative_bonus: 3,
            },
        },
        ComponentId::Jammer30 => ComponentSpec {
            id,
            name: "Jammer 30",
            req_tech: TechLevels::new(8, 0, 0, 0, 16, 0),
            mass: 1,
            cost: Cost::new(20, 1, 0, 6),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Jammer { jammer_pct: 0.30 },
        },
        ComponentId::Jammer50 => ComponentSpec {
            id,
            name: "Jammer 50",
            req_tech: TechLevels::new(16, 0, 0, 0, 22, 0),
            mass: 1,
            cost: Cost::new(20, 2, 0, 7),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::Jammer { jammer_pct: 0.50 },
        },
        ComponentId::SuperCargoPod => ComponentSpec {
            id,
            name: "Super Cargo Pod",
            req_tech: TechLevels::new(3, 0, 0, 9, 0, 0),
            mass: 7,
            cost: Cost::new(15, 8, 0, 2),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::Cargo { capacity: 100 },
        },
        ComponentId::MultiCargoPod => ComponentSpec {
            id,
            name: "Multi-Cargo Pod",
            req_tech: TechLevels::new(5, 0, 0, 11, 5, 0),
            mass: 9,
            cost: Cost::new(25, 12, 0, 3),
            allowed_slots: &[Mechanical, General],
            kind: ComponentKind::Cargo { capacity: 250 },
        },
        ComponentId::AntiMatterGenerator => ComponentSpec {
            id,
            name: "Anti-Matter Generator",
            req_tech: TechLevels::new(0, 12, 0, 0, 0, 7),
            mass: 10,
            cost: Cost::new(10, 8, 3, 3),
            allowed_slots: &[Electrical, General],
            kind: ComponentKind::FuelGenerator {
                capacity: 200,
                fuel_gen_per_year: 50,
            },
        },
        ComponentId::PossumScanner => ComponentSpec {
            id,
            name: "Possum Scanner",
            req_tech: TechLevels::new(0, 0, 0, 0, 5, 0),
            mass: 3,
            cost: Cost::new(18, 3, 0, 3),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 150.0,
                pen_range: 0.0,
            },
        },
        ComponentId::GazelleScanner => ComponentSpec {
            id,
            name: "Gazelle Scanner",
            req_tech: TechLevels::new(4, 0, 0, 0, 8, 0),
            mass: 5,
            cost: Cost::new(24, 4, 0, 5),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 225.0,
                pen_range: 0.0,
            },
        },
        ComponentId::EagleEyeScanner => ComponentSpec {
            id,
            name: "Eagle Eye Scanner",
            req_tech: TechLevels::new(6, 0, 0, 0, 14, 0),
            mass: 3,
            cost: Cost::new(64, 3, 2, 21),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 335.0,
                pen_range: 0.0,
            },
        },
        ComponentId::PeerlessScanner => ComponentSpec {
            id,
            name: "Peerless Scanner",
            req_tech: TechLevels::new(7, 0, 0, 0, 24, 0),
            mass: 4,
            cost: Cost::new(90, 3, 2, 30),
            allowed_slots: &[Scanner, General],
            kind: ComponentKind::Scanner {
                normal_range: 500.0,
                pen_range: 0.0,
            },
        },
        ComponentId::LadyFingerBomb => ComponentSpec {
            id,
            name: "Lady Finger Bomb",
            req_tech: TechLevels::new(0, 2, 0, 0, 0, 0),
            mass: 40,
            cost: Cost::new(5, 1, 20, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 60,
                inst_power: 20,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::BlackCatBomb => ComponentSpec {
            id,
            name: "Black Cat Bomb",
            req_tech: TechLevels::new(0, 5, 0, 0, 0, 0),
            mass: 45,
            cost: Cost::new(7, 1, 22, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 90,
                inst_power: 40,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::M70Bomb => ComponentSpec {
            id,
            name: "M-70 Bomb",
            req_tech: TechLevels::new(0, 8, 0, 0, 0, 0),
            mass: 50,
            cost: Cost::new(9, 1, 24, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 120,
                inst_power: 60,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::M80Bomb => ComponentSpec {
            id,
            name: "M-80 Bomb",
            req_tech: TechLevels::new(0, 11, 0, 0, 0, 0),
            mass: 55,
            cost: Cost::new(12, 1, 25, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 170,
                inst_power: 70,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::NeutronBomb => ComponentSpec {
            id,
            name: "Neutron Bomb",
            req_tech: TechLevels::new(0, 10, 0, 0, 0, 10),
            mass: 57,
            cost: Cost::new(30, 1, 30, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 220,
                inst_power: 0,
                is_smart: true,
                retro_terraform: 0,
            },
        },
        ComponentId::EnrichedNeutronBomb => ComponentSpec {
            id,
            name: "Enriched Neutron Bomb",
            req_tech: TechLevels::new(0, 15, 0, 0, 0, 12),
            mass: 64,
            cost: Cost::new(25, 1, 36, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 350,
                inst_power: 0,
                is_smart: true,
                retro_terraform: 0,
            },
        },
        ComponentId::PeerlessBomb => ComponentSpec {
            id,
            name: "Peerless Bomb",
            req_tech: TechLevels::new(0, 22, 0, 0, 0, 15),
            mass: 55,
            cost: Cost::new(32, 1, 33, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 500,
                inst_power: 0,
                is_smart: true,
                retro_terraform: 0,
            },
        },
        ComponentId::AnnihilatorBomb => ComponentSpec {
            id,
            name: "Annihilator Bomb",
            req_tech: TechLevels::new(0, 26, 0, 0, 0, 17),
            mass: 50,
            cost: Cost::new(28, 1, 30, 0),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 700,
                inst_power: 0,
                is_smart: true,
                retro_terraform: 0,
            },
        },
        ComponentId::Lbu32Bomb => ComponentSpec {
            id,
            name: "LBU-32 Bomb",
            req_tech: TechLevels::new(0, 10, 0, 0, 10, 0),
            mass: 35,
            cost: Cost::new(10, 1, 24, 15),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 30,
                inst_power: 280,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::Lbu74Bomb => ComponentSpec {
            id,
            name: "LBU-74 Bomb",
            req_tech: TechLevels::new(0, 15, 0, 0, 12, 0),
            mass: 45,
            cost: Cost::new(14, 1, 33, 12),
            allowed_slots: &[Bomb, General],
            kind: ComponentKind::Bomb {
                bomb_power: 40,
                inst_power: 450,
                is_smart: false,
                retro_terraform: 0,
            },
        },
        ComponentId::MineDispenser80 => ComponentSpec {
            id,
            name: "Mine Dispenser 80",
            req_tech: TechLevels::new(3, 0, 0, 0, 0, 7),
            mass: 30,
            cost: Cost::new(65, 2, 14, 10),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Standard,
                mines_per_year: 80,
            },
        },
        ComponentId::HeavyDispenser200 => ComponentSpec {
            id,
            name: "Heavy Dispenser 200",
            req_tech: TechLevels::new(14, 0, 0, 0, 0, 7),
            mass: 20,
            cost: Cost::new(90, 2, 45, 5),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::Heavy,
                mines_per_year: 200,
            },
        },
        ComponentId::SpeedTrap30 => ComponentSpec {
            id,
            name: "Speed Trap 30",
            req_tech: TechLevels::new(0, 0, 3, 0, 0, 6),
            mass: 135,
            cost: Cost::new(72, 32, 0, 14),
            allowed_slots: &[MineLayer, General],
            kind: ComponentKind::MineLayer {
                mine_type: MineType::SpeedTrap,
                mines_per_year: 30,
            },
        },
        ComponentId::Stargate100ToAny => ComponentSpec {
            id,
            name: "Stargate 100/Any",
            req_tech: TechLevels::new(0, 0, 16, 12, 0, 0),
            mass: 0,
            cost: Cost::new(700, 50, 20, 20),
            allowed_slots: &[Orbital],
            kind: ComponentKind::Stargate {
                max_mass: 100,
                max_range: u32::MAX,
            },
        },
        // --- Mystery Trader exclusive components ---
        ComponentId::LangstonShell => ComponentSpec {
            id,
            name: "Langston Shell",
            req_tech: TechLevels::new(12, 0, 9, 0, 9, 0),
            mass: 10,
            cost: Cost::new(20, 10, 2, 6),
            allowed_slots: &[Shield, Armor, General],
            kind: ComponentKind::Sharmor {
                shields: 125,
                armor: 65,
            },
        },
        ComponentId::EnigmaPulsar => ComponentSpec {
            id,
            name: "Enigma Pulsar",
            req_tech: TechLevels::new(7, 0, 13, 5, 9, 0),
            mass: 20,
            cost: Cost::new(40, 12, 15, 11),
            allowed_slots: &[Engine],
            kind: ComponentKind::Engine {
                ideal_warp: 10,
                free_warp: 6,
                is_ramscoop: true,
                is_radiating: false,
                fuel_eff: [0, 0, 0, 0, 0, 0, 35, 65, 110, 180],
            },
        },
        ComponentId::AntiMatterTorpedo => ComponentSpec {
            id,
            name: "Anti-Matter Torpedo",
            req_tech: TechLevels::new(0, 11, 0, 0, 0, 12),
            mass: 8,
            cost: Cost::new(50, 3, 8, 1),
            allowed_slots: &[Weapon, General],
            kind: ComponentKind::Torpedo {
                range: 6,
                damage: 60,
                accuracy: 0.85,
                initiative: 0,
                is_capital_missile: false,
            },
        },
        ComponentId::AlienMiner => ComponentSpec {
            id,
            name: "Alien Miner",
            req_tech: TechLevels::new(0, 0, 0, 10, 0, 10),
            mass: 20,
            cost: Cost::new(20, 8, 0, 2),
            allowed_slots: &[Mining, Mechanical, General],
            kind: ComponentKind::Miner { mining_rate: 10 },
        },
        ComponentId::MegaPolyShell => ComponentSpec {
            id,
            name: "Mega Poly Shell",
            req_tech: TechLevels::new(14, 0, 0, 14, 14, 6),
            mass: 20,
            cost: Cost::new(65, 18, 6, 6),
            allowed_slots: &[Shield, Armor, General],
            kind: ComponentKind::Sharmor {
                shields: 400,
                armor: 400,
            },
        },
    }
}

pub const MYSTERY_TRADER_COMPONENTS: [ComponentId; 5] = [
    ComponentId::LangstonShell,
    ComponentId::EnigmaPulsar,
    ComponentId::AntiMatterTorpedo,
    ComponentId::AlienMiner,
    ComponentId::MegaPolyShell,
];

pub fn is_mystery_trader_component(id: ComponentId) -> bool {
    MYSTERY_TRADER_COMPONENTS.contains(&id)
}

pub const MINE_COST: Cost = Cost::new(5, 0, 0, 0);
pub const FACTORY_COST: Cost = Cost::new(10, 0, 0, 4);
pub const DEFENSE_COST: Cost = Cost::new(15, 5, 5, 5);
pub const PLANET_SCANNER_COST: Cost = Cost::new(50, 10, 10, 70);

/// Returns `(construction_cost, packet_payload_minerals)` for standard Chunk 3 mineral packets (10% mineral overhead).
pub fn packet_cost(kind: QueueItemKind) -> Option<(Cost, Minerals)> {
    match kind {
        QueueItemKind::PacketIronium | QueueItemKind::AutoPacketIronium => {
            Some((Cost::new(10, 110, 0, 0), Minerals::new(100, 0, 0)))
        }
        QueueItemKind::PacketBoranium | QueueItemKind::AutoPacketBoranium => {
            Some((Cost::new(10, 0, 110, 0), Minerals::new(0, 100, 0)))
        }
        QueueItemKind::PacketGermanium | QueueItemKind::AutoPacketGermanium => {
            Some((Cost::new(10, 0, 0, 110), Minerals::new(0, 0, 100)))
        }
        QueueItemKind::PacketMixed | QueueItemKind::AutoPacketMixed => {
            Some((Cost::new(10, 44, 44, 44), Minerals::new(40, 40, 40)))
        }
        _ => None,
    }
}

pub fn estimate_ship_fuel(mass_kt: u32, fuel_eff_pct: u16, dist: f32) -> u32 {
    if fuel_eff_pct == 0 || dist <= 0.0 || mass_kt == 0 {
        return 0;
    }
    ((mass_kt as f64 * fuel_eff_pct as f64 * dist as f64) / 20_000.0).ceil() as u32
}

pub fn planet_scanner_ranges(tech: &TechLevels) -> (f32, f32) {
    planet_scanner_ranges_for_race(tech, &RaceConfig::default())
}

pub fn planet_scanner_ranges_for_race(tech: &TechLevels, race: &RaceConfig) -> (f32, f32) {
    if race.prt == Prt::Ss
        && !race.has_lrt(Lrt::Nas)
        && tech.electronics >= 23
        && tech.energy >= 7
        && tech.biotechnology >= 9
    {
        (620.0, 310.0)
    } else if tech.electronics >= 16 && tech.energy >= 5 && tech.biotechnology >= 7 {
        (500.0, 250.0)
    } else if tech.electronics >= 13 && tech.energy >= 4 && tech.biotechnology >= 6 {
        (400.0, 200.0)
    } else if tech.electronics >= 10 && tech.energy >= 3 && tech.biotechnology >= 3 {
        (320.0, 160.0)
    } else if tech.electronics >= 8 {
        (280.0, 0.0)
    } else if tech.electronics >= 6 {
        (220.0, 0.0)
    } else if tech.electronics >= 3 {
        (150.0, 0.0)
    } else if tech.electronics >= 1 {
        (90.0, 0.0)
    } else {
        (50.0, 0.0)
    }
}

/// Cloak percentage left after a scanner's Tachyon Detectors (classic Stars!): each detector on the
/// detecting design takes 5%, with diminishing returns, but never more than 19% of the cloak.
pub fn cloak_pct_after_tachyons(cloak_pct: f32, detectors: u32) -> f32 {
    cloak_pct * 0.95_f32.powf((detectors as f32).sqrt()).max(0.81)
}

pub fn cloak_pct_from_points(pts: f32) -> f32 {
    if pts <= 0.0 {
        0.0
    } else if pts <= 100.0 {
        pts / 2.0
    } else if pts <= 300.0 {
        50.0 + (pts - 100.0) / 8.0
    } else if pts <= 612.0 {
        75.0 + (pts - 300.0) / 24.0
    } else if pts <= 1124.0 {
        88.0 + (pts - 612.0) / 64.0
    } else {
        (96.0 + (pts - 1124.0) / 128.0).min(98.0)
    }
}

/// Returns `(safe_warp, hit_chance_per_ly_per_warp_over, dmg_norm, dmg_ram, min_norm, min_ram)`.
pub fn mine_type_stats(mt: MineType) -> (u8, f32, u32, u32, u32, u32) {
    match mt {
        MineType::Standard => (4, 0.003, 100, 125, 500, 600),
        MineType::Heavy => (6, 0.010, 500, 600, 2000, 2500),
        MineType::SpeedTrap => (5, 0.035, 0, 0, 0, 0),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TraitReq {
    pub req_prt: Option<Prt>,
    pub or_prt: Option<Prt>,
    pub forbidden_prts: &'static [Prt],
    pub req_lrt: Option<Lrt>,
    pub forbidden_lrt: Option<Lrt>,
}

pub fn trait_req_satisfied(tr: &TraitReq, race: &RaceConfig) -> Result<(), String> {
    if tr.forbidden_prts.contains(&race.prt) {
        return Err(format!(
            "Not available to {:?} Primary Racial Trait",
            race.prt
        ));
    }
    if let Some(forb_l) = tr.forbidden_lrt {
        if race.has_lrt(forb_l) {
            return Err(format!("Forbidden by {:?} Lesser Racial Trait", forb_l));
        }
    }
    if tr.or_prt == Some(race.prt) {
        return Ok(());
    }
    if let Some(req_p) = tr.req_prt {
        if race.prt != req_p {
            return Err(format!("Requires {:?} Primary Racial Trait", req_p));
        }
    }
    if let Some(req_l) = tr.req_lrt {
        if !race.has_lrt(req_l) {
            return match tr.or_prt {
                Some(alt_p) => Err(format!(
                    "Requires {:?} Lesser Racial Trait or {:?} Primary Racial Trait",
                    req_l, alt_p
                )),
                None => Err(format!("Requires {:?} Lesser Racial Trait", req_l)),
            };
        }
    }
    Ok(())
}

pub fn hull_trait_req(id: HullId) -> TraitReq {
    match id {
        HullId::SuperFreighter | HullId::FuelTransport => TraitReq {
            req_prt: Some(Prt::Is),
            ..TraitReq::default()
        },
        HullId::MiniColonyShip | HullId::MetaMorph => TraitReq {
            req_prt: Some(Prt::He),
            ..TraitReq::default()
        },
        HullId::Rogue | HullId::StealthBomber => TraitReq {
            req_prt: Some(Prt::Ss),
            ..TraitReq::default()
        },
        HullId::BattleCruiser | HullId::Dreadnought => TraitReq {
            req_prt: Some(Prt::Wm),
            ..TraitReq::default()
        },
        HullId::MidgetMiner | HullId::Miner | HullId::UltraMiner => TraitReq {
            req_lrt: Some(Lrt::Arm),
            forbidden_lrt: Some(Lrt::Obrm),
            ..TraitReq::default()
        },
        HullId::MaxiMiner => TraitReq {
            forbidden_lrt: Some(Lrt::Obrm),
            ..TraitReq::default()
        },
        HullId::MiniMineLayer | HullId::SuperMineLayer => TraitReq {
            req_prt: Some(Prt::Sd),
            ..TraitReq::default()
        },
        HullId::SpaceDock => TraitReq {
            req_lrt: Some(Lrt::Isb),
            ..TraitReq::default()
        },
        HullId::UltraStation => TraitReq {
            req_lrt: Some(Lrt::Isb),
            ..TraitReq::default()
        },
        HullId::DeathStar => TraitReq {
            req_prt: Some(Prt::Ar),
            ..TraitReq::default()
        },
        _ => TraitReq::default(),
    }
}

pub fn component_trait_req(id: ComponentId) -> TraitReq {
    match id {
        ComponentId::SettlersDelight => TraitReq {
            req_prt: Some(Prt::He),
            ..TraitReq::default()
        },
        ComponentId::FuelMizer => TraitReq {
            req_lrt: Some(Lrt::Ife),
            ..TraitReq::default()
        },
        ComponentId::GalaxyScoop => TraitReq {
            req_lrt: Some(Lrt::Ife),
            forbidden_lrt: Some(Lrt::Nrse),
            ..TraitReq::default()
        },
        ComponentId::Interspace10 => TraitReq {
            req_lrt: Some(Lrt::Nrse),
            ..TraitReq::default()
        },
        ComponentId::RadiatingHydroRam
        | ComponentId::SubGalacticScoop
        | ComponentId::TransGalacticScoop
        | ComponentId::TransGalacticSuperScoop
        | ComponentId::TransGalacticMizerScoop => TraitReq {
            forbidden_lrt: Some(Lrt::Nrse),
            ..TraitReq::default()
        },
        ComponentId::Blunderbuss | ComponentId::GatlingNeutrinoCannon => TraitReq {
            req_prt: Some(Prt::Wm),
            ..TraitReq::default()
        },
        ComponentId::SmartBomb
        | ComponentId::NeutronBomb
        | ComponentId::EnrichedNeutronBomb
        | ComponentId::PeerlessBomb
        | ComponentId::AnnihilatorBomb => TraitReq {
            forbidden_prts: &[Prt::Is],
            ..TraitReq::default()
        },
        ComponentId::ShadowShield
        | ComponentId::DepletedNeutronium
        | ComponentId::PickPocketScanner
        | ComponentId::RobberBaronScanner
        | ComponentId::TransportCloak
        | ComponentId::UltraStealthCloak
        | ComponentId::ChameleonScanner
        | ComponentId::HushABoom => TraitReq {
            req_prt: Some(Prt::Ss),
            ..TraitReq::default()
        },
        ComponentId::CrobySharmor
        | ComponentId::FieldedKelarium
        | ComponentId::MiniGun
        | ComponentId::Jammer10
        | ComponentId::Jammer50
        | ComponentId::TachyonDetector => TraitReq {
            req_prt: Some(Prt::Is),
            ..TraitReq::default()
        },
        ComponentId::AntiMatterGenerator => TraitReq {
            req_prt: Some(Prt::It),
            ..TraitReq::default()
        },
        ComponentId::FluxCapacitor => TraitReq {
            req_prt: Some(Prt::He),
            ..TraitReq::default()
        },
        ComponentId::FerretScanner | ComponentId::DolphinScanner | ComponentId::ElephantScanner => {
            TraitReq {
                forbidden_lrt: Some(Lrt::Nas),
                ..TraitReq::default()
            }
        }
        ComponentId::MineDispenser40
        | ComponentId::MineDispenser80
        | ComponentId::MineDispenser130
        | ComponentId::HeavyDispenser50
        | ComponentId::HeavyDispenser110
        | ComponentId::HeavyDispenser200
        | ComponentId::SpeedTrap30
        | ComponentId::SpeedTrap50 => TraitReq {
            req_prt: Some(Prt::Sd),
            ..TraitReq::default()
        },
        ComponentId::SpeedTrap20 => TraitReq {
            req_prt: Some(Prt::Sd),
            or_prt: Some(Prt::Is),
            ..TraitReq::default()
        },
        ComponentId::ColonyModule => TraitReq {
            forbidden_prts: &[Prt::Ar],
            ..TraitReq::default()
        },
        ComponentId::OrbitalConstructionModule => TraitReq {
            req_prt: Some(Prt::Ar),
            ..TraitReq::default()
        },
        ComponentId::RoboMidgetMiner | ComponentId::RoboUltraMiner => TraitReq {
            req_lrt: Some(Lrt::Arm),
            forbidden_lrt: Some(Lrt::Obrm),
            ..TraitReq::default()
        },
        ComponentId::RoboMiner | ComponentId::RoboMaxiMiner | ComponentId::RoboSuperMiner => {
            TraitReq {
                forbidden_lrt: Some(Lrt::Obrm),
                ..TraitReq::default()
            }
        }
        ComponentId::OrbitalAdjuster | ComponentId::RetroBomb => TraitReq {
            req_prt: Some(Prt::Ca),
            ..TraitReq::default()
        },
        ComponentId::Stargate100To250
        | ComponentId::Stargate150To600
        | ComponentId::Stargate300To500 => TraitReq {
            forbidden_prts: &[Prt::He],
            ..TraitReq::default()
        },
        ComponentId::StargateAnyTo300
        | ComponentId::StargateAnyTo800
        | ComponentId::Stargate100ToAny
        | ComponentId::StargateAnyToAny => TraitReq {
            req_prt: Some(Prt::It),
            ..TraitReq::default()
        },
        ComponentId::MassDriver6
        | ComponentId::SuperDriver8
        | ComponentId::SuperDriver9
        | ComponentId::UltraDriver11
        | ComponentId::UltraDriver12
        | ComponentId::UltraDriver13 => TraitReq {
            req_prt: Some(Prt::Pp),
            ..TraitReq::default()
        },
        _ => TraitReq::default(),
    }
}

pub fn defense_coverage(defenses: u32) -> f32 {
    defense_coverage_for_race(
        defenses,
        &TechLevels::new(5, 0, 0, 0, 0, 0),
        &RaceConfig::default(),
    )
}

pub fn defense_coverage_for_race(defenses: u32, tech: &TechLevels, race: &RaceConfig) -> f32 {
    if defenses == 0 {
        return 0.0;
    }
    let step = if race.prt == Prt::Wm {
        0.0099_f32
    } else if tech.energy >= 23 {
        0.0379_f32
    } else if tech.energy >= 16 {
        0.0299_f32
    } else if tech.energy >= 10 {
        0.0239_f32
    } else if tech.energy >= 5 {
        0.0199_f32
    } else {
        0.0099_f32
    };
    (1.0 - (1.0 - step).powi(defenses.min(100) as i32)).clamp(0.0, 0.98)
}

pub fn defense_cost_for_race(race: &RaceConfig) -> Cost {
    if race.prt == Prt::Is {
        Cost::new(9, 3, 3, 3)
    } else {
        DEFENSE_COST
    }
}

pub fn factory_cost_for_race(race: &RaceConfig) -> Cost {
    let germ = if race.factory_less_germ { 3 } else { 4 };
    Cost::new(race.factory_cost, 0, 0, germ)
}

pub fn mine_cost_for_race(race: &RaceConfig) -> Cost {
    Cost::new(race.mine_cost, 0, 0, 0)
}

pub fn terraform_cost_for_race(race: &RaceConfig) -> Cost {
    let res = if race.has_lrt(Lrt::Tt) { 70 } else { 100 };
    Cost::new(res, 0, 0, 0)
}

pub fn alchemy_cost_for_race(race: &RaceConfig) -> Cost {
    let res = if race.has_lrt(Lrt::Ma) { 25 } else { 100 };
    Cost::new(res, 0, 0, 0)
}

pub fn packet_cost_for_race(kind: QueueItemKind, race: &RaceConfig) -> Option<(Cost, Minerals)> {
    let (res, m_req, payload) = match kind {
        QueueItemKind::PacketIronium | QueueItemKind::AutoPacketIronium => {
            let m = if race.prt == Prt::Pp { 100 } else { 110 };
            (10, Minerals::new(m, 0, 0), Minerals::new(100, 0, 0))
        }
        QueueItemKind::PacketBoranium | QueueItemKind::AutoPacketBoranium => {
            let m = if race.prt == Prt::Pp { 100 } else { 110 };
            (10, Minerals::new(0, m, 0), Minerals::new(0, 100, 0))
        }
        QueueItemKind::PacketGermanium | QueueItemKind::AutoPacketGermanium => {
            let m = if race.prt == Prt::Pp { 100 } else { 110 };
            (10, Minerals::new(0, 0, m), Minerals::new(0, 0, 100))
        }
        QueueItemKind::PacketMixed | QueueItemKind::AutoPacketMixed => {
            let m = if race.prt == Prt::Pp { 40 } else { 44 };
            (10, Minerals::new(m, m, m), Minerals::new(40, 40, 40))
        }
        _ => return None,
    };
    Some((
        Cost {
            resources: res,
            minerals: m_req,
        },
        payload,
    ))
}

fn component_unit_cost_for_race(
    comp: &ComponentSpec,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Cost {
    component_unit_cost_for_race_base(comp, comp.cost, tech, race)
}

fn component_unit_cost_for_race_base(
    comp: &ComponentSpec,
    base_cost: Cost,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Cost {
    let mut unit_cost = race_miniaturized_cost(base_cost, &comp.req_tech, tech, race);
    match comp.kind {
        ComponentKind::Engine { .. } if race.has_lrt(Lrt::Ce) => {
            unit_cost = scale_cost_pct(unit_cost, 50);
        }
        ComponentKind::Beam { .. } | ComponentKind::Torpedo { .. } => {
            if race.prt == Prt::Wm {
                unit_cost = scale_cost_pct(unit_cost, 75);
            } else if race.prt == Prt::Is {
                unit_cost = scale_cost_pct(unit_cost, 125);
            }
        }
        ComponentKind::Stargate { .. } if race.prt == Prt::It => {
            unit_cost = scale_cost_pct(unit_cost, 75);
        }
        _ => {}
    }
    unit_cost
}

fn raw_sb_hull_cost(hull_id: HullId, tech: &TechLevels, race: &RaceConfig) -> Cost {
    let h = hull_spec(hull_id);
    // Starbase HullSpec::cost stores Classic halved Tech Browser values; compute in raw un-halved space first.
    race_miniaturized_cost(
        h.cost.mul_scalar(2),
        &TechLevels::new(0, 0, 0, h.req_construction, 0, 0),
        tech,
        race,
    )
}

fn raw_sb_part_unit_cost(comp: &ComponentSpec, tech: &TechLevels, race: &RaceConfig) -> Cost {
    // Stargates & Mass Drivers in ComponentSpec::cost already store halved Tech Browser values; undo that before SB halving.
    let base = match comp.kind {
        ComponentKind::Stargate { .. } | ComponentKind::MassDriver { .. } => {
            comp.cost.mul_scalar(2)
        }
        _ => comp.cost,
    };
    component_unit_cost_for_race_base(comp, base, tech, race)
}

fn finalize_sb_cost(raw: Cost, race: &RaceConfig) -> Cost {
    let has_discount = race.has_lrt(Lrt::Isb) || race.prt == Prt::Ar;
    let finalize = |v: u32| -> u32 {
        if v == 0 {
            return 0;
        }
        let d = if has_discount {
            v.saturating_sub(v / 5).max(1)
        } else {
            v
        };
        d.div_ceil(2).max(1)
    };
    Cost {
        resources: finalize(raw.resources),
        minerals: Minerals::new(
            finalize(raw.minerals.ironium),
            finalize(raw.minerals.boranium),
            finalize(raw.minerals.germanium),
        ),
    }
}

fn sb_part_upgrade_group(kind: &ComponentKind) -> u8 {
    match kind {
        ComponentKind::Beam { .. } => 1,
        ComponentKind::Torpedo { .. } => 2,
        ComponentKind::Shield { .. } | ComponentKind::ShieldWithCloak { .. } => 3,
        ComponentKind::Armor { .. }
        | ComponentKind::ArmorWithCloak { .. }
        | ComponentKind::Sharmor { .. } => 4,
        ComponentKind::Computer { .. }
        | ComponentKind::Capacitor { .. }
        | ComponentKind::CapacitorWithInit { .. }
        | ComponentKind::Jammer { .. }
        | ComponentKind::Cloak { .. }
        | ComponentKind::TachyonDetector => 5,
        ComponentKind::Stargate { .. } | ComponentKind::MassDriver { .. } => 6,
        ComponentKind::Scanner { .. } | ComponentKind::ScannerWithStealAndCloak { .. } => 7,
        _ => 8,
    }
}

pub fn starbase_upgrade_cost(
    old_design: Option<&ShipDesign>,
    new_design: &ShipDesign,
    tech: &TechLevels,
) -> Cost {
    starbase_upgrade_cost_for_race(old_design, new_design, tech, &RaceConfig::default())
}

pub fn starbase_upgrade_cost_for_race(
    old_design: Option<&ShipDesign>,
    new_design: &ShipDesign,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Cost {
    let Some(old) = old_design else {
        return compute_design_stats_for_race(new_design, tech, race).cost;
    };
    let normalize_slots = |d: &ShipDesign| -> Vec<(usize, ComponentId, u8)> {
        let mut v: Vec<(usize, ComponentId, u8)> = d
            .slots
            .iter()
            .filter(|s| s.count > 0)
            .map(|s| (s.slot_index, s.component, s.count))
            .collect();
        v.sort_by_key(|x| x.0);
        v
    };
    if old.id == new_design.id
        || (old.hull == new_design.hull && normalize_slots(old) == normalize_slots(new_design))
    {
        return Cost::zero();
    }

    let raw_old_hull = raw_sb_hull_cost(old.hull, tech, race);
    let raw_new_hull = raw_sb_hull_cost(new_design.hull, tech, race);

    let old_hull_spec = hull_spec(old.hull);
    let new_hull_spec = hull_spec(new_design.hull);
    let mut old_by_slot: Vec<Option<(ComponentId, Cost)>> = vec![None; old_hull_spec.slots.len()];
    for s in &old.slots {
        if s.count > 0 && s.slot_index < old_by_slot.len() {
            let comp = component_spec(s.component);
            let sc = raw_sb_part_unit_cost(&comp, tech, race).mul_scalar(s.count as u32);
            old_by_slot[s.slot_index] = Some((s.component, sc));
        }
    }
    let mut new_by_slot: Vec<Option<(ComponentId, Cost)>> = vec![None; new_hull_spec.slots.len()];
    let mut raw_new_parts = Cost::zero();
    for s in &new_design.slots {
        if s.count > 0 && s.slot_index < new_by_slot.len() {
            let comp = component_spec(s.component);
            let sc = raw_sb_part_unit_cost(&comp, tech, race).mul_scalar(s.count as u32);
            raw_new_parts = raw_new_parts.add(sc);
            new_by_slot[s.slot_index] = Some((s.component, sc));
        }
    }

    if old.hull != new_design.hull {
        // Cross-hull upgrade: 50% of entire old starbase credited, floored at 50% of new starbase.
        let mut raw_old_total = raw_old_hull;
        for entry in old_by_slot.into_iter().flatten() {
            raw_old_total = raw_old_total.add(entry.1);
        }
        let raw_new_total = raw_new_hull.add(raw_new_parts);
        let diff_field = |n: u32, o: u32| -> u32 { (n / 2).max(n.saturating_sub(o / 2)) };
        let raw_net = Cost {
            resources: diff_field(raw_new_total.resources, raw_old_total.resources),
            minerals: Minerals::new(
                diff_field(
                    raw_new_total.minerals.ironium,
                    raw_old_total.minerals.ironium,
                ),
                diff_field(
                    raw_new_total.minerals.boranium,
                    raw_old_total.minerals.boranium,
                ),
                diff_field(
                    raw_new_total.minerals.germanium,
                    raw_old_total.minerals.germanium,
                ),
            ),
        };
        return finalize_sb_cost(raw_net, race);
    }

    // Same-hull upgrade: retains hull free and credits matching slots.
    let mut raw_cred = Cost::zero();
    for idx in 0..old_by_slot.len().min(new_by_slot.len()) {
        let (Some((ocid, o_raw)), Some((ncid, n_raw))) = (old_by_slot[idx], new_by_slot[idx])
        else {
            continue;
        };
        let slot_cred = if ocid == ncid {
            Cost {
                resources: o_raw.resources.min(n_raw.resources),
                minerals: Minerals::new(
                    o_raw.minerals.ironium.min(n_raw.minerals.ironium),
                    o_raw.minerals.boranium.min(n_raw.minerals.boranium),
                    o_raw.minerals.germanium.min(n_raw.minerals.germanium),
                ),
            }
        } else {
            let pct = if sb_part_upgrade_group(&component_spec(ocid).kind)
                == sb_part_upgrade_group(&component_spec(ncid).kind)
            {
                80
            } else {
                70
            };
            let cfield = |ov: u32, nv: u32| -> u32 { ((ov * pct) / 100).min((nv * pct) / 100) };
            Cost {
                resources: cfield(o_raw.resources, n_raw.resources),
                minerals: Minerals::new(
                    cfield(o_raw.minerals.ironium, n_raw.minerals.ironium),
                    cfield(o_raw.minerals.boranium, n_raw.minerals.boranium),
                    cfield(o_raw.minerals.germanium, n_raw.minerals.germanium),
                ),
            }
        };
        raw_cred = raw_cred.add(slot_cred);
    }
    let raw_net = Cost {
        resources: raw_new_parts.resources.saturating_sub(raw_cred.resources),
        minerals: Minerals::new(
            raw_new_parts
                .minerals
                .ironium
                .saturating_sub(raw_cred.minerals.ironium),
            raw_new_parts
                .minerals
                .boranium
                .saturating_sub(raw_cred.minerals.boranium),
            raw_new_parts
                .minerals
                .germanium
                .saturating_sub(raw_cred.minerals.germanium),
        ),
    };
    finalize_sb_cost(raw_net, race)
}

static ALL_HULL_SPECS: OnceLock<Vec<HullSpec>> = OnceLock::new();
static ALL_COMPONENT_SPECS: OnceLock<Vec<ComponentSpec>> = OnceLock::new();

pub fn all_hull_specs() -> &'static [HullSpec] {
    ALL_HULL_SPECS
        .get_or_init(|| HullId::ALL.iter().copied().map(hull_spec).collect())
        .as_slice()
}

pub fn all_component_specs() -> &'static [ComponentSpec] {
    ALL_COMPONENT_SPECS
        .get_or_init(|| {
            ComponentId::ALL
                .iter()
                .copied()
                .map(component_spec)
                .collect()
        })
        .as_slice()
}

pub fn design_ids_in_use(universe: &UniverseState, empire_id: EmpireId) -> BTreeSet<DesignId> {
    let mut in_use = BTreeSet::new();
    for f in universe.fleets.values().filter(|f| f.owner == empire_id) {
        for (&did, &cnt) in &f.ships {
            if cnt > 0 {
                in_use.insert(did);
            }
        }
    }
    for p in universe
        .planets
        .iter()
        .filter(|p| p.owner == Some(empire_id))
    {
        if let Some(sb) = p.starbase {
            in_use.insert(sb);
        }
        for q in &p.queue {
            if q.count > 0 {
                if let QueueItemKind::Ship(did) | QueueItemKind::Starbase(did) = q.kind {
                    in_use.insert(did);
                }
            }
        }
    }
    in_use
}

pub const MAX_SHIP_DESIGN_SLOTS: usize = 24;
pub const MAX_STARBASE_DESIGN_SLOTS: usize = 10;

/// How far past `next_design_id` a caller-chosen design id may reach. The counter is shared by
/// every empire, so without a bound one order using a huge id would exhaust it for all of them.
pub const MAX_DESIGN_ID_GAP: DesignId = 10_000;

/// Adds a design, keeping a caller-chosen id only if it is free and within `MAX_DESIGN_ID_GAP`;
/// otherwise the next id is assigned.
pub fn add_design_to_empire(
    universe: &mut UniverseState,
    empire_id: EmpireId,
    mut design: ShipDesign,
) -> Result<ShipDesign, String> {
    let emp = universe
        .empires
        .get(&empire_id)
        .ok_or_else(|| format!("Empire {} not found", empire_id))?;
    validate_design_for_empire(&design, emp)?;

    let is_sb = hull_spec(design.hull).is_starbase;
    let sb_count = emp
        .designs
        .iter()
        .filter(|d| hull_spec(d.hull).is_starbase)
        .count();
    let ship_count = emp.designs.len() - sb_count;
    if is_sb && sb_count >= MAX_STARBASE_DESIGN_SLOTS {
        return Err(format!(
            "Maximum {} Starbase design slots allowed",
            MAX_STARBASE_DESIGN_SLOTS
        ));
    }
    if !is_sb && ship_count >= MAX_SHIP_DESIGN_SLOTS {
        return Err(format!(
            "Maximum {} Ship design slots allowed",
            MAX_SHIP_DESIGN_SLOTS
        ));
    }

    let id_unusable = design.id == 0
        || design.id > universe.next_design_id.saturating_add(MAX_DESIGN_ID_GAP)
        || emp.designs.iter().any(|d| d.id == design.id);
    let assigned_id = if id_unusable {
        let id = universe.next_design_id;
        universe.next_design_id = universe
            .next_design_id
            .checked_add(1)
            .ok_or_else(|| "Design ID space exhausted".to_string())?;
        id
    } else {
        if design.id >= universe.next_design_id {
            universe.next_design_id = design.id.saturating_add(1);
        }
        design.id
    };
    design.id = assigned_id;
    design.name = design.name.trim().to_string();

    let emp_mut = universe
        .empires
        .get_mut(&empire_id)
        .ok_or_else(|| format!("Empire {} not found", empire_id))?;
    emp_mut.designs.push(design.clone());
    Ok(design)
}

pub fn add_design_to_empire_strict(
    universe: &mut UniverseState,
    empire_id: EmpireId,
    design: ShipDesign,
) -> Result<ShipDesign, String> {
    let emp = universe
        .empires
        .get(&empire_id)
        .ok_or_else(|| format!("Empire {} not found", empire_id))?;
    validate_design_strict_for_empire(&design, emp)?;
    add_design_to_empire(universe, empire_id, design)
}

pub fn delete_design_from_empire(
    universe: &mut UniverseState,
    empire_id: EmpireId,
    design_id: DesignId,
) -> Result<(), String> {
    let emp_exists = universe
        .empires
        .get(&empire_id)
        .ok_or_else(|| format!("Empire {} not found", empire_id))?
        .designs
        .iter()
        .any(|d| d.id == design_id);
    if !emp_exists {
        return Err(format!("Design {} not found", design_id));
    }
    if design_ids_in_use(universe, empire_id).contains(&design_id) {
        return Err("Design is still in use by a fleet, starbase, or build queue".to_string());
    }
    if let Some(emp) = universe.empires.get_mut(&empire_id) {
        emp.designs.retain(|d| d.id != design_id);
    }
    Ok(())
}

pub const TERRAFORM_COST: Cost = Cost::new(100, 0, 0, 0);
pub const ALCHEMY_COST: Cost = Cost::new(100, 0, 0, 0);

pub const CLASSIC_TECH_BASE_COSTS: [u32; 26] = [
    50, 80, 130, 210, 340, 550, 890, 1440, 2330, 3770, 6100, 9870, 13850, 18040, 22440, 27050,
    31870, 36900, 42140, 47590, 53250, 59120, 65200, 71490, 77990, 84700,
];

/// Classic Stars! 26-level exponential tech table plus `10 * total_tech_levels`.
pub fn tech_level_cost(next_level: u8, total_tech_levels: u32) -> u32 {
    if next_level == 0 {
        return 0;
    }
    let idx = (next_level as usize).saturating_sub(1).min(25);
    CLASSIC_TECH_BASE_COSTS[idx] + 10 * total_tech_levels
}

pub fn tech_level_cost_for_race(
    field: TechField,
    next_level: u8,
    total_tech_levels: u32,
    race: &RaceConfig,
) -> u32 {
    let base = tech_level_cost(next_level, total_tech_levels);
    match race.tech_cost_mod(field) {
        TechCostMod::Cheap => base.div_ceil(2),
        TechCostMod::Normal => base,
        TechCostMod::Expensive => (base * 7) / 4,
    }
}

/// Computes classic Stars! 3-axis planetary habitability in `-45..=100` for an empire's race.
pub fn planet_habitability(env: Environment, race: &RaceConfig) -> i32 {
    let mut neg_sum = 0i32;
    for axis in 0..3 {
        let r = race.hab_range(axis);
        if r.immune {
            continue;
        }
        let v = env.get(axis).clamp(0, 100);
        if v < r.min {
            neg_sum += (r.min - v).min(15) as i32;
        } else if v > r.max {
            neg_sum += (v - r.max).min(15) as i32;
        }
    }
    if neg_sum > 0 {
        return -neg_sum.clamp(1, 45);
    }

    let mut sum_sq = 0.0f64;
    let mut mult = 1.0f64;
    for axis in 0..3 {
        let r = race.hab_range(axis);
        if r.immune {
            sum_sq += 100.0 * 100.0;
            continue;
        }
        let min_v = r.min.min(r.max) as f64;
        let max_v = r.max.max(r.min) as f64;
        let center = (min_v + max_v) * 0.5;
        let radius = ((max_v - min_v) * 0.5).max(1.0);
        let d = ((env.get(axis).clamp(0, 100) as f64 - center).abs() / radius).clamp(0.0, 1.0);
        let val = 100.0 * (1.0 - d);
        sum_sq += val * val;
        if d > 0.5 {
            mult *= (1.0 - (d - 0.5)).clamp(0.5, 1.0);
        }
    }
    let raw = ((sum_sq / 3.0).sqrt() * mult).round() as i32;
    raw.clamp(1, 100)
}

fn dir_terraform_cap(axis_lvl: u8, bio_lvl: u8) -> i16 {
    if axis_lvl >= 16 && bio_lvl >= 4 {
        15
    } else if axis_lvl >= 10 && bio_lvl >= 3 {
        11
    } else if axis_lvl >= 5 && bio_lvl >= 2 {
        7
    } else if axis_lvl >= 1 && bio_lvl >= 1 {
        3
    } else {
        0
    }
}

fn total_terraform_cap(bio_lvl: u8, race: &RaceConfig) -> i16 {
    if !race.has_lrt(Lrt::Tt) {
        return 0;
    }
    if bio_lvl >= 25 {
        30
    } else if bio_lvl >= 21 {
        25
    } else if bio_lvl >= 17 {
        20
    } else if bio_lvl >= 13 {
        15
    } else if bio_lvl >= 9 {
        10
    } else if bio_lvl >= 6 {
        7
    } else if bio_lvl >= 3 {
        5
    } else {
        3
    }
}

/// Maximum reachable `±ticks` terraforming shift per axis `[Grav, Temp, Rad]`.
pub fn max_terraform_caps(tech: &TechLevels, race: &RaceConfig) -> [i16; 3] {
    let tt = total_terraform_cap(tech.biotechnology, race);
    [
        dir_terraform_cap(tech.propulsion, tech.biotechnology).max(tt),
        dir_terraform_cap(tech.energy, tech.biotechnology).max(tt),
        dir_terraform_cap(tech.weapons, tech.biotechnology).max(tt),
    ]
}

/// Chooses the single best 1-tick terraforming move within tech limits from `original_env`.
pub fn next_terraform_step(
    env: Environment,
    original_env: Environment,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Option<(usize, i16)> {
    let caps = max_terraform_caps(tech, race);
    let cur_hab = planet_habitability(env, race);
    let mut best: Option<(i32, i32, usize, i16)> = None;

    for (axis, &cap) in caps.iter().enumerate() {
        let r = race.hab_range(axis);
        if r.immune {
            continue;
        }
        let cur = env.get(axis);
        let center = r.center();
        if cur == center {
            continue;
        }
        let orig = original_env.get(axis);
        let lo = (orig - cap).max(0);
        let hi = (orig + cap).min(100);
        let next_val = if cur < center {
            (cur + 1).min(hi)
        } else {
            (cur - 1).max(lo)
        };
        if next_val == cur {
            continue;
        }
        let mut candidate = env;
        candidate.set(axis, next_val);
        let new_hab = planet_habitability(candidate, race);
        let gain = new_hab - cur_hab;
        let is_red_fix = if cur < r.min || cur > r.max { 1 } else { 0 };
        let key = (is_red_fix, gain);
        if gain > 0 && best.map(|(rf, bg, _, _)| key > (rf, bg)).unwrap_or(true) {
            best = Some((is_red_fix, gain, axis, next_val));
        }
    }

    best.map(|(_, _, axis, val)| (axis, val))
}

/// Computes the environment reachable if all legal terraforming steps are applied.
pub fn best_terraformed_env(
    mut env: Environment,
    original_env: Environment,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Environment {
    for _ in 0..100 {
        let Some((axis, val)) = next_terraform_step(env, original_env, tech, race) else {
            break;
        };
        env.set(axis, val);
    }
    env
}

/// Synthesizes a 3-axis Environment approximately yielding `target_hab` (`0..=100`) for `race`.
pub fn env_for_approx_hab(target_hab: i32, race: &RaceConfig) -> Environment {
    let t = target_hab.clamp(0, 100);
    if t >= 98 {
        return race.ideal_env();
    }
    let mut best_env = race.ideal_env();
    let mut best_err = i32::MAX;
    for d_norm in 0..=60 {
        let frac = d_norm as f32 / 35.0;
        let mut cand = race.ideal_env();
        for axis in 0..3 {
            let r = race.hab_range(axis);
            if r.immune {
                continue;
            }
            let rad = ((r.max - r.min) as f32 * 0.5).max(1.0);
            let sign = if axis == 1 { -1.0 } else { 1.0 };
            let val = (r.center() as f32 + sign * rad * frac)
                .round()
                .clamp(0.0, 100.0) as i16;
            cand.set(axis, val);
        }
        let h = planet_habitability(cand, race);
        let err = (h - target_hab).abs();
        if err < best_err {
            best_err = err;
            best_env = cand;
        }
        if err == 0 {
            break;
        }
    }
    best_env
}

/// Applies Stars! miniaturization: 4% discount per tech level exceeding the component's
/// highest required field (capped at 75% max reduction; non-zero costs stay at least 1).
pub fn miniaturized_cost(base: Cost, req: &TechLevels, empire_tech: &TechLevels) -> Cost {
    let mut min_excess: Option<u8> = None;
    let mut any_req = false;
    for field in crate::state::TechField::ALL {
        let r = req.get(field);
        if r > 0 {
            any_req = true;
            let have = empire_tech.get(field);
            if have < r {
                return base;
            }
            let excess = have - r;
            min_excess = Some(match min_excess {
                Some(m) => m.min(excess),
                None => excess,
            });
        }
    }
    let excess = if any_req { min_excess.unwrap_or(0) } else { 0 };
    let discount_pct = (excess as u32 * 4).min(75);
    let scale = |v: u32| -> u32 {
        if v == 0 {
            0
        } else {
            ((v * (100 - discount_pct) + 50) / 100).max(1)
        }
    };
    Cost {
        resources: scale(base.resources),
        minerals: Minerals::new(
            scale(base.minerals.ironium),
            scale(base.minerals.boranium),
            scale(base.minerals.germanium),
        ),
    }
}

pub fn race_miniaturized_cost(
    base: Cost,
    req: &TechLevels,
    empire_tech: &TechLevels,
    race: &RaceConfig,
) -> Cost {
    if !race.has_lrt(Lrt::Bet) {
        return miniaturized_cost(base, req, empire_tech);
    }
    let mut min_excess: Option<u8> = None;
    let mut any_req = false;
    for field in TechField::ALL {
        let r = req.get(field);
        if r > 0 {
            any_req = true;
            let have = empire_tech.get(field);
            if have < r {
                return base;
            }
            let excess = have - r;
            min_excess = Some(match min_excess {
                Some(m) => m.min(excess),
                None => excess,
            });
        }
    }
    if !any_req {
        return base;
    }
    let excess = min_excess.unwrap_or(0);
    if excess == 0 {
        return Cost {
            resources: base.resources * 2,
            minerals: base.minerals.mul_scalar(2),
        };
    }
    let discount_pct = (excess as u32 * 5).min(80);
    let scale = |v: u32| -> u32 {
        if v == 0 {
            0
        } else {
            ((v * (100 - discount_pct) + 50) / 100).max(1)
        }
    };
    Cost {
        resources: scale(base.resources),
        minerals: Minerals::new(
            scale(base.minerals.ironium),
            scale(base.minerals.boranium),
            scale(base.minerals.germanium),
        ),
    }
}

fn scale_cost_pct(c: Cost, pct: u32) -> Cost {
    let scale = |v: u32| -> u32 {
        if v == 0 {
            0
        } else {
            ((v * pct + 50) / 100).max(1)
        }
    };
    Cost {
        resources: scale(c.resources),
        minerals: Minerals::new(
            scale(c.minerals.ironium),
            scale(c.minerals.boranium),
            scale(c.minerals.germanium),
        ),
    }
}

pub fn validate_design(design: &ShipDesign, tech: &TechLevels) -> Result<(), String> {
    validate_design_for_race(design, tech, &RaceConfig::default())
}

pub fn validate_design_for_race(
    design: &ShipDesign,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Result<(), String> {
    let empty = std::collections::BTreeSet::new();
    validate_design_inner(design, tech, race, &empty, false)
}

pub fn validate_design_for_empire(
    design: &ShipDesign,
    emp: &crate::state::Empire,
) -> Result<(), String> {
    validate_design_inner(design, &emp.tech, &emp.race, &emp.unlocked_mt_parts, false)
}

pub fn validate_design_strict(design: &ShipDesign, tech: &TechLevels) -> Result<(), String> {
    validate_design_strict_for_race(design, tech, &RaceConfig::default())
}

pub fn validate_design_strict_for_race(
    design: &ShipDesign,
    tech: &TechLevels,
    race: &RaceConfig,
) -> Result<(), String> {
    let empty = std::collections::BTreeSet::new();
    validate_design_inner(design, tech, race, &empty, true)
}

pub fn validate_design_strict_for_empire(
    design: &ShipDesign,
    emp: &crate::state::Empire,
) -> Result<(), String> {
    validate_design_inner(design, &emp.tech, &emp.race, &emp.unlocked_mt_parts, true)
}

fn validate_design_inner(
    design: &ShipDesign,
    tech: &TechLevels,
    race: &RaceConfig,
    unlocked_mt_parts: &std::collections::BTreeSet<ComponentId>,
    strict_required_slots: bool,
) -> Result<(), String> {
    if design.name.chars().any(|c| c.is_control()) {
        return Err("Design name must not contain newlines or control characters".to_string());
    }
    let trimmed_name = design.name.trim();
    if trimmed_name.is_empty() {
        return Err("Design name must not be empty".to_string());
    }
    if trimmed_name.chars().count() > 48 {
        return Err("Design name must be 1..48 characters".to_string());
    }
    trait_req_satisfied(&hull_trait_req(design.hull), race)
        .map_err(|e| format!("Hull {}: {}", hull_spec(design.hull).name, e))?;
    let hull = hull_spec(design.hull);
    if tech.construction < hull.req_construction {
        return Err(format!(
            "Hull {} requires Construction {}, empire has {}",
            hull.name, hull.req_construction, tech.construction
        ));
    }

    let mut seen_counts = vec![0u8; hull.slots.len()];
    let mut engine_count = 0u8;

    for assign in &design.slots {
        if assign.count == 0 {
            continue;
        }
        let slot_def = hull
            .slots
            .get(assign.slot_index)
            .ok_or_else(|| format!("Invalid slot index {}", assign.slot_index))?;
        if seen_counts[assign.slot_index] > 0 {
            return Err(format!(
                "Duplicate assignment to slot {}",
                assign.slot_index
            ));
        }
        seen_counts[assign.slot_index] = assign.count;
        if assign.count > slot_def.max_count {
            return Err(format!(
                "Slot {} allows at most {}, got {}",
                assign.slot_index, slot_def.max_count, assign.count
            ));
        }
        let comp = component_spec(assign.component);
        if is_mystery_trader_component(assign.component)
            && !unlocked_mt_parts.contains(&assign.component)
        {
            return Err(format!(
                "Component {} is a Mystery Trader exclusive and has not been unlocked",
                comp.name
            ));
        }
        if assign.component == ComponentId::SettlersDelight && design.hull != HullId::MiniColonyShip
        {
            return Err("Settler's Delight can only be mounted on a Mini-Colony Ship".into());
        }
        trait_req_satisfied(&component_trait_req(assign.component), race)
            .map_err(|e| format!("Component {}: {}", comp.name, e))?;
        if !slot_def.accepts(&comp) {
            return Err(format!(
                "Component {} cannot be mounted in {:?}",
                comp.name, slot_def.allowed_types
            ));
        }
        if !is_mystery_trader_component(assign.component) && !tech.meets(&comp.req_tech) {
            return Err(format!(
                "Component {} requires higher tech levels",
                comp.name
            ));
        }
        if slot_def.slot_type == SlotType::Engine {
            engine_count = engine_count.saturating_add(assign.count);
        }
    }

    if strict_required_slots {
        for (idx, slot_def) in hull.slots.iter().enumerate() {
            if slot_def.required && seen_counts[idx] != slot_def.max_count {
                if slot_def.slot_type == SlotType::Engine {
                    return Err(format!(
                        "{} requires exactly {} engine(s) in Engine slot {} (got {})",
                        hull.name,
                        slot_def.max_count,
                        idx + 1,
                        seen_counts[idx]
                    ));
                }
                return Err(format!(
                    "{} requires exactly {} item(s) in slot {} (got {})",
                    hull.name,
                    slot_def.max_count,
                    idx + 1,
                    seen_counts[idx]
                ));
            }
        }
    }

    if !hull.is_starbase && engine_count == 0 {
        return Err(format!("Mobile hull {} requires an engine", hull.name));
    }
    Ok(())
}

pub fn compute_design_stats(design: &ShipDesign, tech: &TechLevels) -> ComputedShipStats {
    compute_design_stats_for_race(design, tech, &RaceConfig::default())
}

pub fn compute_design_stats_for_race(
    design: &ShipDesign,
    tech: &TechLevels,
    race: &RaceConfig,
) -> ComputedShipStats {
    let hull = hull_spec(design.hull);
    let mut mass = hull.base_mass;
    let mut cost = if hull.is_starbase {
        raw_sb_hull_cost(design.hull, tech, race)
    } else {
        race_miniaturized_cost(
            hull.cost,
            &TechLevels::new(0, 0, 0, hull.req_construction, 0, 0),
            tech,
            race,
        )
    };
    let sb_range_bonus = if hull.is_starbase { 1u8 } else { 0u8 };
    let mut armor = hull.base_armor;
    let mut comp_armor_sum = 0u32;
    let mut shields = 0u32;
    let mut warp_speed = 0u8;
    let mut ideal_warp = 4u8;
    let mut engine_count = 0u32;
    let mut weapons = Vec::new();
    let mut computer_bonus = 0.0f32;
    let mut init_bonus = 0u8;
    let mut cap_mult = 1.0f32;
    let mut defl_mult = 1.0f32;
    let mut jammer_open = 1.0f32;
    let mut speed_quarters_bonus = 0u8;
    let mut norm_pow4 = 0.0_f64;
    let mut pen_pow4 = 0.0_f64;
    let mut has_any_scanner = false;
    if race.prt == Prt::Joat
        && matches!(
            design.hull,
            HullId::Scout | HullId::Frigate | HullId::Destroyer
        )
        && tech.electronics > 0
    {
        has_any_scanner = true;
        norm_pow4 += ((tech.electronics as f64) * 40.0).powi(4);
        pen_pow4 += ((tech.electronics as f64) * 20.0).powi(4);
    }
    let mut cloak_pts = 0u32;
    let mut unarmed_cloak_pts = 0u32;
    if race.prt == Prt::Ss {
        cloak_pts += 300;
    }
    if hull.is_starbase && race.has_lrt(Lrt::Isb) {
        cloak_pts += 40;
    }
    let mut tachyon_detectors = 0u32;
    let mut mine_layer_map: std::collections::BTreeMap<MineType, u32> =
        std::collections::BTreeMap::new();
    let mut extra_fuel = 0u32;
    let mut extra_fuel_gen = 0u32;
    let mut free_warp = if hull.is_starbase { 0 } else { 1u8 };
    let mut is_ramscoop = false;
    let mut is_radiating = false;
    let mut fuel_eff = [0u16; 10];
    let mut drivers: std::collections::BTreeMap<u8, u32> = std::collections::BTreeMap::new();
    let mut bomb_power = 0u32;
    let mut bomb_installations = 0u32;
    let mut bomb_smart_pop = 0u32;
    let mut bomb_retro = 0u32;
    let mut extra_cargo = 0u32;
    let mut can_colonize = false;
    let mut mining_rate = 0u32;
    let mut terraform_rate = 0u32;
    let mut stargate_mass = 0u32;
    let mut stargate_range = 0u32;
    let mut steal_cargo = false;
    let mut steal_planet = false;
    let mut has_orbital_construction = false;
    let is_sd_mine_hull = matches!(design.hull, HullId::MiniMineLayer | HullId::SuperMineLayer);

    for assign in &design.slots {
        if assign.count == 0 {
            continue;
        }
        let cnt = assign.count as u32;
        let comp = component_spec(assign.component);
        mass += comp.mass * cnt;
        let slot_cost = if hull.is_starbase {
            raw_sb_part_unit_cost(&comp, tech, race).mul_scalar(cnt)
        } else {
            component_unit_cost_for_race(&comp, tech, race).mul_scalar(cnt)
        };
        cost = cost.add(slot_cost);

        match comp.kind {
            ComponentKind::Engine {
                ideal_warp: iw,
                free_warp: fw,
                is_ramscoop: ram,
                is_radiating: rad,
                fuel_eff: eff,
            } => {
                engine_count += cnt;
                warp_speed = if warp_speed == 0 {
                    iw
                } else {
                    warp_speed.min(iw)
                };
                ideal_warp = warp_speed;
                free_warp = if free_warp == 1 && engine_count == cnt {
                    fw
                } else {
                    free_warp.min(fw)
                };
                if ram {
                    is_ramscoop = true;
                }
                if rad {
                    is_radiating = true;
                }
                for (slot, val) in fuel_eff.iter_mut().enumerate() {
                    *val = (*val).max(eff[slot]);
                }
            }
            ComponentKind::Beam {
                range,
                damage,
                initiative,
                is_gatling,
                is_sapper,
            } => {
                weapons.push(WeaponMountStats {
                    component: comp.id,
                    name: comp.name.to_string(),
                    count: cnt,
                    is_torpedo: false,
                    is_gatling,
                    is_sapper,
                    is_capital_missile: false,
                    range: range.saturating_add(sb_range_bonus),
                    damage_per_shot: damage,
                    base_accuracy: 1.0,
                    initiative,
                });
            }
            ComponentKind::Torpedo {
                range,
                damage,
                accuracy,
                initiative,
                is_capital_missile,
            } => {
                weapons.push(WeaponMountStats {
                    component: comp.id,
                    name: comp.name.to_string(),
                    count: cnt,
                    is_torpedo: true,
                    is_gatling: false,
                    is_sapper: false,
                    is_capital_missile,
                    range: range.saturating_add(sb_range_bonus),
                    damage_per_shot: damage,
                    base_accuracy: accuracy,
                    initiative,
                });
            }
            ComponentKind::Shield { shields: s } => shields += s * cnt,
            ComponentKind::Armor { armor: a } => comp_armor_sum += a * cnt,
            ComponentKind::Sharmor {
                shields: s,
                armor: a,
            } => {
                shields += s * cnt;
                comp_armor_sum += a * cnt;
            }
            ComponentKind::ShieldWithCloak {
                shields: s,
                cloak_pts: cp,
            } => {
                shields += s * cnt;
                cloak_pts += cp * cnt;
            }
            ComponentKind::ArmorWithCloak {
                armor: a,
                cloak_pts: cp,
            } => {
                comp_armor_sum += a * cnt;
                cloak_pts += cp * cnt;
            }
            ComponentKind::Computer {
                accuracy_bonus,
                initiative_bonus,
            } => {
                for _ in 0..cnt {
                    // Multiplicative computer gain toward 100% miss gap
                    computer_bonus = 1.0 - (1.0 - computer_bonus) * (1.0 - accuracy_bonus);
                }
                init_bonus = init_bonus.saturating_add(initiative_bonus.saturating_mul(cnt as u8));
            }
            ComponentKind::Capacitor { beam_mult_bonus } => {
                for _ in 0..cnt {
                    cap_mult *= 1.0 + beam_mult_bonus;
                }
            }
            ComponentKind::CapacitorWithInit {
                beam_mult_bonus,
                initiative_bonus,
            } => {
                for _ in 0..cnt {
                    cap_mult *= 1.0 + beam_mult_bonus;
                }
                init_bonus = init_bonus.saturating_add(initiative_bonus.saturating_mul(cnt as u8));
            }
            ComponentKind::Deflector { damage_reduction } => {
                for _ in 0..cnt {
                    defl_mult *= 1.0 - damage_reduction;
                }
            }
            ComponentKind::Jammer { jammer_pct } => {
                for _ in 0..cnt {
                    jammer_open *= 1.0 - jammer_pct;
                }
            }
            ComponentKind::Thruster {
                speed_quarters_bonus: q,
            } => {
                speed_quarters_bonus =
                    speed_quarters_bonus.saturating_add(q.saturating_mul(cnt as u8));
            }
            ComponentKind::Scanner {
                normal_range,
                pen_range,
            } => {
                has_any_scanner = true;
                for _ in 0..cnt {
                    if normal_range > 0.0 {
                        norm_pow4 += (normal_range as f64).powi(4);
                    }
                    if pen_range > 0.0 {
                        pen_pow4 += (pen_range as f64).powi(4);
                    }
                }
            }
            ComponentKind::ScannerWithStealAndCloak {
                normal_range,
                pen_range,
                cloak_pts: cp,
                steal_cargo: sc,
                steal_planet: sp,
            } => {
                has_any_scanner = true;
                for _ in 0..cnt {
                    if normal_range > 0.0 {
                        norm_pow4 += (normal_range as f64).powi(4);
                    }
                    if pen_range > 0.0 {
                        pen_pow4 += (pen_range as f64).powi(4);
                    }
                }
                cloak_pts += cp * cnt;
                if sc {
                    steal_cargo = true;
                }
                if sp {
                    steal_planet = true;
                }
            }
            ComponentKind::Cloak {
                cloak_pts: cp,
                unarmed_only,
            } => {
                if unarmed_only {
                    unarmed_cloak_pts += cp * cnt;
                } else {
                    cloak_pts += cp * cnt;
                }
            }
            ComponentKind::TachyonDetector => {
                tachyon_detectors += cnt;
            }
            ComponentKind::MineLayer {
                mine_type,
                mines_per_year,
            } => {
                let lay_mult = if is_sd_mine_hull { 2 } else { 1 };
                *mine_layer_map.entry(mine_type).or_insert(0) += mines_per_year * cnt * lay_mult;
            }
            ComponentKind::Cargo { capacity } => {
                extra_cargo += capacity * cnt;
            }
            ComponentKind::FuelTank { capacity } => {
                extra_fuel += capacity * cnt;
            }
            ComponentKind::FuelGenerator {
                capacity,
                fuel_gen_per_year,
            } => {
                extra_fuel += capacity * cnt;
                extra_fuel_gen += fuel_gen_per_year * cnt;
            }
            ComponentKind::Miner { mining_rate: mr } => {
                mining_rate += mr * cnt;
            }
            ComponentKind::OrbitalTerraform { terraform_rate: tr } => {
                terraform_rate += tr * cnt;
            }
            ComponentKind::Stargate {
                max_mass,
                max_range,
            } => {
                stargate_mass = stargate_mass.max(max_mass);
                stargate_range = stargate_range.max(max_range);
            }
            ComponentKind::MassDriver { warp_rating } => {
                *drivers.entry(warp_rating).or_insert(0) += cnt;
            }
            ComponentKind::ColonyPod => can_colonize = true,
            ComponentKind::OrbitalConstructionPod => {
                can_colonize = true;
                has_orbital_construction = true;
            }
            ComponentKind::Bomb {
                bomb_power: bp,
                inst_power,
                is_smart,
                retro_terraform,
            } => {
                if is_smart {
                    bomb_smart_pop += bp * cnt;
                } else {
                    bomb_power += bp * cnt;
                    bomb_installations += inst_power * cnt;
                }
                bomb_retro += retro_terraform * cnt;
            }
        }
    }

    if hull.is_starbase {
        cost = finalize_sb_cost(cost, race);
    }
    if weapons.is_empty() {
        cloak_pts += unarmed_cloak_pts;
    }

    if race.has_lrt(Lrt::Rs) {
        shields = (shields * 140) / 100;
        armor += comp_armor_sum / 2;
    } else {
        armor += comp_armor_sum;
    }

    let battle_speed_quarters = if hull.is_starbase {
        0
    } else {
        // Classic Stars!: Warp 6 = speed 1.00 (4 quarters), Warp 10 = speed 2.00 (8 quarters),
        // i.e. (ideal_warp - 2) quarters + jets - weight penalty + WM +2Q (+0.5), clamped 2..=10Q.
        let base_q = ((ideal_warp as i32) - 2).clamp(2, 8);
        let mass_penalty_q = (mass as i32) / (70 * engine_count.max(1) as i32);
        let wm_bonus = if race.prt == Prt::Wm { 2 } else { 0 };
        let q = base_q + speed_quarters_bonus as i32 + wm_bonus - mass_penalty_q;
        q.clamp(2, 10) as u8
    };

    ComputedShipStats {
        mass,
        cost,
        armor,
        shields,
        warp_speed: if hull.is_starbase {
            0
        } else {
            warp_speed.max(5)
        },
        battle_speed_quarters,
        base_initiative: hull.base_initiative.saturating_add(init_bonus),
        weapons,
        computer_bonus,
        capacitor_mult: cap_mult.min(2.55),
        beam_deflector_mult: defl_mult,
        jammer: {
            let raw_jam = (1.0 - jammer_open).clamp(0.0, 0.95);
            if hull.is_starbase {
                raw_jam * 0.75
            } else {
                raw_jam
            }
        },
        scanner_range: norm_pow4.powf(0.25) as f32,
        pen_scanner_range: pen_pow4.powf(0.25) as f32,
        has_any_scanner,
        cloak_pts,
        tachyon_detectors,
        mine_layers: mine_layer_map.into_iter().collect(),
        engine_count,
        bomb_power,
        bomb_installations,
        bomb_smart_pop,
        bomb_retro,
        cargo_capacity: hull.cargo_capacity + extra_cargo,
        fuel_capacity: hull.fuel_capacity + extra_fuel,
        fuel_gen_per_year: hull.fuel_gen_per_year + extra_fuel_gen,
        free_warp,
        is_ramscoop,
        is_radiating,
        fuel_eff,
        driver_warp: drivers
            .iter()
            .map(|(&r, &c)| if c >= 2 { r + 1 } else { r })
            .max()
            .unwrap_or(0),
        mining_rate,
        terraform_rate,
        stargate_mass,
        stargate_range,
        steal_cargo,
        steal_planet,
        mine_detonate_immune: is_sd_mine_hull,
        has_orbital_construction,
        can_colonize,
        is_starbase: hull.is_starbase,
    }
}

/// Computes dry hull + component combat tonnage (in kT) and `is_starbase` for a `ShipDesign`
/// without requiring an `Empire` snapshot. For starbase hulls (`base_mass == 0`), uses the hull's
/// structural mineral mass (`hull.cost.minerals.total()`) plus fitted module mass so destroyed
/// orbital stations have realistic non-zero combat tonnage.
pub fn design_combat_tonnage_kt(design: &ShipDesign) -> (u32, bool) {
    let hull = hull_spec(design.hull);
    let comp_mass: u32 = design
        .slots
        .iter()
        .filter(|s| s.count > 0)
        .map(|s| component_spec(s.component).mass * (s.count as u32))
        .sum();
    if hull.is_starbase {
        (hull.cost.minerals.total() + comp_mass, true)
    } else {
        (hull.base_mass + comp_mass, false)
    }
}

/// Computes per-empire aggregate score, economy, mining, tech, and fleet tonnage metrics
/// for a `UniverseState` snapshot (used by Classic Stars! / SC2 score & victory graphs).
pub fn compute_empire_turn_stats(
    universe: &crate::state::UniverseState,
) -> Vec<crate::state::EmpireTurnStats> {
    use crate::state::{EmpireTurnStats, WaypointTask};
    use std::collections::BTreeMap;

    let mut planet_by_coord: BTreeMap<(i32, i32), usize> = BTreeMap::new();
    for (idx, p) in universe.planets.iter().enumerate() {
        let key = ((p.x * 2.0).round() as i32, (p.y * 2.0).round() as i32);
        planet_by_coord.entry(key).or_insert(idx);
    }

    let mut out = Vec::with_capacity(universe.empires.len());
    for (&emp_id, emp) in &universe.empires {
        let design_stats: BTreeMap<DesignId, ComputedShipStats> = emp
            .designs
            .iter()
            .map(|d| (d.id, compute_design_stats_for_race(d, &emp.tech, &emp.race)))
            .collect();

        let mut planets = 0u32;
        let mut starbases = 0u32;
        let mut population = 0u64;
        let mut annual_resources = 0u32;
        let mut annual_mining_kt = 0u32;

        for p in &universe.planets {
            if p.owner != Some(emp_id) {
                continue;
            }
            planets += 1;
            if p.starbase.is_some() {
                starbases += 1;
            }
            population += p.population as u64;
            let is_ar_orbital = emp.race.prt == Prt::Ar && p.is_orbital_colony;
            let gross = planet_gross_resources(p, emp);
            annual_resources = annual_resources.saturating_add(gross);

            let eff = |c: u32| if p.is_homeworld { c.max(30) } else { c };
            if is_ar_orbital {
                let innate_mines = ((p.population as f64) / 100.0).sqrt().floor() as u32;
                let mined = (innate_mines * 10 * eff(p.concentrations.ironium)) / 1000
                    + (innate_mines * 10 * eff(p.concentrations.boranium)) / 1000
                    + (innate_mines * 10 * eff(p.concentrations.germanium)) / 1000;
                annual_mining_kt = annual_mining_kt.saturating_add(mined);
            } else {
                let max_mine_ops = ((p.population * emp.race.mine_operable) / 10_000).max(1);
                let op_mines = p.mines.min(max_mine_ops);
                let mine_out = emp.race.mine_output;
                let mined = (op_mines * mine_out * eff(p.concentrations.ironium)) / 1000
                    + (op_mines * mine_out * eff(p.concentrations.boranium)) / 1000
                    + (op_mines * mine_out * eff(p.concentrations.germanium)) / 1000;
                annual_mining_kt = annual_mining_kt.saturating_add(mined);
            }
        }

        let mut unarmed_ships = 0u32;
        let mut escort_ships = 0u32;
        let mut capital_ships = 0u32;
        let mut fleet_kt = 0u32;
        let mut pooled_remote_mine_rates: BTreeMap<usize, u32> = BTreeMap::new();

        for f in universe.fleets.values() {
            if f.owner != emp_id || f.total_ships() == 0 {
                continue;
            }
            let mut fleet_mine_rate = 0u32;
            for (&did, &cnt) in &f.ships {
                if cnt == 0 {
                    continue;
                }
                if let Some(st) = design_stats.get(&did) {
                    fleet_kt = fleet_kt.saturating_add(st.mass.saturating_mul(cnt));
                    fleet_mine_rate =
                        fleet_mine_rate.saturating_add(st.mining_rate.saturating_mul(cnt));
                    if st.weapons.is_empty() {
                        unarmed_ships = unarmed_ships.saturating_add(cnt);
                    } else if st.mass >= 150 {
                        capital_ships = capital_ships.saturating_add(cnt);
                    } else {
                        escort_ships = escort_ships.saturating_add(cnt);
                    }
                }
            }
            if fleet_mine_rate > 0
                && f.waypoints.first().is_some_and(|wp| {
                    wp.task == WaypointTask::RemoteMine
                        && (f.x - wp.x).abs() <= 0.5
                        && (f.y - wp.y).abs() <= 0.5
                })
            {
                let f_key = ((f.x * 2.0).round() as i32, (f.y * 2.0).round() as i32);
                if let Some(&pi) = planet_by_coord.get(&f_key) {
                    let p = &universe.planets[pi];
                    if p.owner.is_none() || (emp.race.prt == Prt::Ar && p.owner == Some(emp_id)) {
                        let entry = pooled_remote_mine_rates.entry(pi).or_insert(0);
                        *entry = entry.saturating_add(fleet_mine_rate);
                    }
                }
            }
        }
        for (pi, total_rate) in pooled_remote_mine_rates {
            let p = &universe.planets[pi];
            let ext = |c: u32| {
                let ec = if p.is_homeworld { c.max(30) } else { c };
                if ec == 0 {
                    0
                } else {
                    (total_rate * ec) / 100
                }
            };
            let rm_kt = ext(p.concentrations.ironium)
                + ext(p.concentrations.boranium)
                + ext(p.concentrations.germanium);
            annual_mining_kt = annual_mining_kt.saturating_add(rm_kt);
        }

        let tech_fields = [
            emp.tech.energy,
            emp.tech.weapons,
            emp.tech.propulsion,
            emp.tech.construction,
            emp.tech.electronics,
            emp.tech.biotechnology,
        ];
        let mut tech_levels = 0u32;
        let mut tech_pts = 0u32;
        for &lvl in &tech_fields {
            let l = lvl as u32;
            tech_levels += l;
            for k in 1..=l {
                tech_pts += match k {
                    1..=9 => 1,
                    10..=13 => 2,
                    14..=16 => 3,
                    17..=23 => 4,
                    _ => 6,
                };
            }
        }
        let res_pts = annual_resources / 30;
        let planet_pts = planets * 3 + starbases * 3;
        let ship_pts = unarmed_ships.min(planets) / 2
            + escort_ships.min(planets.saturating_mul(2)) * 2
            + capital_ships * 6;
        let score = res_pts
            .saturating_add(planet_pts)
            .saturating_add(tech_pts)
            .saturating_add(ship_pts);

        out.push(EmpireTurnStats {
            empire_id: emp_id,
            planets,
            starbases,
            population,
            annual_resources,
            annual_mining_kt,
            tech_levels,
            unarmed_ships,
            escort_ships,
            capital_ships,
            fleet_kt,
            score,
        });
    }
    out
}

pub fn planet_gross_resources(p: &Planet, emp: &Empire) -> u32 {
    if p.population == 0 {
        return 0;
    }
    if emp.race.prt == Prt::Ar && p.is_orbital_colony {
        let hab_eff = planet_habitability(p.env, &emp.race).max(25) as f64;
        let max_pop = planet_max_pop(p, emp) as u64;
        let pop = p.population as u64;
        let prod_pop = if max_pop == 0 {
            pop
        } else if pop > max_pop {
            (max_pop + (pop - max_pop) / 2).min(max_pop * 2)
        } else {
            pop
        } as f64;
        let energy = emp.tech.energy.max(1) as f64;
        let cpr = emp.race.colonists_per_res.max(100) as f64;
        (((hab_eff / 10.0) * (prod_pop * energy / cpr).sqrt()).ceil() as u32).max(1)
    } else {
        let max_fac_ops = ((p.population * emp.race.factory_operable) / 10_000).max(1);
        let op_fac = p.factories.min(max_fac_ops);
        let pop_res = (p.population / emp.race.colonists_per_res.max(100)).max(1);
        pop_res + (op_fac * emp.race.factory_output) / 10
    }
}

pub fn ar_intrinsic_scanner_ranges(p: &Planet, emp: &Empire) -> (f32, f32) {
    if emp.race.prt != Prt::Ar || !p.is_orbital_colony || p.population == 0 {
        return (0.0, 0.0);
    }
    let Some(sb_id) = p.starbase else {
        return (0.0, 0.0);
    };
    let Some(sb_design) = emp.designs.iter().find(|d| d.id == sb_id) else {
        return (0.0, 0.0);
    };
    let base_norm = ((p.population as f64) / 10.0).sqrt().floor();
    if emp.race.has_lrt(Lrt::Nas) {
        ((base_norm * 1412.0 / 1000.0).floor() as f32, 0.0)
    } else {
        let pen = if matches!(sb_design.hull, HullId::UltraStation | HullId::DeathStar) {
            (base_norm / 2.0).floor() as f32
        } else {
            0.0
        };
        (base_norm as f32, pen)
    }
}

pub fn planet_max_pop(p: &Planet, emp: &Empire) -> u32 {
    if emp.race.prt == Prt::Ar && p.is_orbital_colony {
        let base_cap = p
            .starbase
            .and_then(|sb_id| emp.designs.iter().find(|d| d.id == sb_id))
            .map(|d| match d.hull {
                HullId::OrbitalFort => 250_000,
                HullId::SpaceDock => 500_000,
                HullId::OrbitalStarbase => 1_000_000,
                HullId::UltraStation => 2_000_000,
                HullId::DeathStar => 3_000_000,
                _ => 250_000,
            })
            .unwrap_or(0);
        if base_cap == 0 {
            return 0;
        }
        return if emp.race.has_lrt(Lrt::Obrm) {
            (base_cap * 110) / 100
        } else {
            base_cap
        };
    }

    let hab = planet_habitability(p.env, &emp.race);
    let mut max_pop = if hab <= 0 {
        25_000.0
    } else {
        (hab as f32 / 100.0) * 1_000_000.0
    };
    if emp.race.prt == Prt::He {
        max_pop *= 0.5;
    } else if emp.race.prt == Prt::Joat {
        max_pop *= 1.2;
    }
    if emp.race.has_lrt(Lrt::Obrm) {
        max_pop *= 1.1;
    }
    (max_pop as u32).max(1_000)
}

pub fn race_preset(prt: Prt) -> RaceConfig {
    let mut r = RaceConfig {
        prt,
        ..Default::default()
    };
    match prt {
        Prt::He => {
            r.name = "Hyper-Expansionist".to_string();
            r.lrts.extend([Lrt::Ife, Lrt::Obrm, Lrt::Lsp]);
            r.grav = crate::state::HabRange::new(14, 86);
            r.temp = crate::state::HabRange::new(14, 86);
            r.rad = crate::state::HabRange::new(14, 86);
            r.growth_rate = 17;
            r.factory_cost = 9;
            r.factory_operable = 12;
            r.mine_output = 11;
        }
        Prt::Ss => {
            r.name = "Super-Stealth".to_string();
            r.lrts.extend([Lrt::Ife, Lrt::Rs, Lrt::Ce, Lrt::Obrm]);
            r.growth_rate = 16;
            r.factory_cost = 9;
            r.factory_operable = 11;
            r.tech_costs
                .insert(TechField::Electronics, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Biotechnology, TechCostMod::Expensive);
        }
        Prt::Wm => {
            r.name = "War Monger".to_string();
            r.lrts.extend([Lrt::Rs, Lrt::Obrm]);
            r.growth_rate = 16;
            r.factory_output = 11;
            r.factory_operable = 12;
            r.tech_costs.insert(TechField::Weapons, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Biotechnology, TechCostMod::Expensive);
        }
        Prt::Ca => {
            r.name = "Claim Adjuster".to_string();
            r.lrts.extend([Lrt::Tt, Lrt::Obrm]);
            r.grav = crate::state::HabRange::new(18, 82);
            r.temp = crate::state::HabRange::new(18, 82);
            r.rad = crate::state::HabRange::new(18, 82);
            r.growth_rate = 16;
            r.factory_cost = 9;
            r.tech_costs
                .insert(TechField::Biotechnology, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Weapons, TechCostMod::Expensive);
        }
        Prt::Is => {
            r.name = "Inner Strength".to_string();
            r.lrts.extend([Lrt::Rs, Lrt::Gr, Lrt::Ce, Lrt::Obrm]);
            r.growth_rate = 16;
            r.factory_output = 11;
            r.factory_cost = 9;
            r.mine_output = 12;
        }
        Prt::Sd => {
            r.name = "Space Demolition".to_string();
            r.lrts.extend([Lrt::Rs, Lrt::Isb, Lrt::Obrm]);
            r.growth_rate = 15;
            r.factory_output = 11;
            r.tech_costs
                .insert(TechField::Propulsion, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Biotechnology, TechCostMod::Expensive);
        }
        Prt::Pp => {
            r.name = "Packet Physics".to_string();
            r.lrts.extend([Lrt::Isb, Lrt::Obrm]);
            r.growth_rate = 16;
            r.factory_operable = 11;
            r.mine_output = 12;
            r.tech_costs.insert(TechField::Energy, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Biotechnology, TechCostMod::Expensive);
        }
        Prt::It => {
            r.name = "Interstellar Traveler".to_string();
            r.lrts.extend([Lrt::Ife, Lrt::Isb, Lrt::Obrm, Lrt::Ce]);
            r.growth_rate = 16;
            r.factory_cost = 9;
            r.mine_output = 11;
            r.tech_costs
                .insert(TechField::Propulsion, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Weapons, TechCostMod::Expensive);
        }
        Prt::Ar => {
            r.name = "Alternate Reality".to_string();
            r.lrts
                .extend([Lrt::Arm, Lrt::Isb, Lrt::Ma, Lrt::Ce, Lrt::Lsp]);
            r.grav = crate::state::HabRange::new(13, 87);
            r.temp = crate::state::HabRange::new(13, 87);
            r.rad = crate::state::HabRange::new(13, 87);
            r.growth_rate = 17;
            r.colonists_per_res = 970;
            r.tech_costs.insert(TechField::Energy, TechCostMod::Cheap);
            r.tech_costs
                .insert(TechField::Electronics, TechCostMod::Expensive);
            r.tech_costs
                .insert(TechField::Biotechnology, TechCostMod::Expensive);
            r.expensive_starts_at_3 = true;
        }
        Prt::Joat => {
            r.name = "Humanoid".to_string();
            r.growth_rate = 15;
        }
    }
    r
}

pub fn starting_tech_for_race(race: &RaceConfig) -> TechLevels {
    let mut tech = TechLevels::default();
    match race.prt {
        Prt::Joat => {
            tech = TechLevels::new(3, 3, 3, 3, 3, 3);
        }
        Prt::Wm => {
            tech.energy = 1;
            tech.weapons = 6;
            tech.propulsion = 1;
        }
        Prt::It => {
            tech.propulsion = 5;
            tech.construction = 5;
        }
        Prt::Ss => {
            tech.electronics = 5;
        }
        Prt::Pp => {
            tech.energy = 4;
        }
        Prt::Sd => {
            tech.propulsion = 2;
            tech.biotechnology = 2;
        }
        Prt::Ca => {
            tech.energy = 1;
            tech.weapons = 1;
            tech.propulsion = 1;
            tech.construction = 2;
            tech.biotechnology = 6;
        }
        Prt::Ar => {
            tech.energy = 1;
        }
        _ => {}
    }
    if race.has_lrt(Lrt::Ife) {
        tech.propulsion = tech.propulsion.saturating_add(1);
    }
    if race.expensive_starts_at_3 {
        let floor = if race.prt == Prt::Joat { 4 } else { 3 };
        for f in TechField::ALL {
            if race.tech_cost_mod(f) == TechCostMod::Expensive {
                let cur = tech.get(f);
                if cur < floor {
                    tech.set(f, floor);
                }
            }
        }
    }
    tech
}

pub fn starter_designs(_empire_id: EmpireId, first_design_id: DesignId) -> Vec<ShipDesign> {
    starter_designs_for_race(_empire_id, first_design_id, &RaceConfig::default())
}

pub fn starter_designs_for_race(
    _empire_id: EmpireId,
    first_design_id: DesignId,
    race: &RaceConfig,
) -> Vec<ShipDesign> {
    let start_tech = starting_tech_for_race(race);
    let scout_engine = if race.has_lrt(Lrt::Ife) && start_tech.propulsion >= 2 {
        ComponentId::FuelMizer
    } else {
        ComponentId::QuickJump5
    };
    let scout_scanner = if start_tech.electronics >= 1 {
        ComponentId::RhinoScanner
    } else {
        ComponentId::BatScanner
    };
    let scout = ShipDesign {
        id: first_design_id,
        name: "Long Range Scout".to_string(),
        hull: HullId::Scout,
        slots: vec![
            SlotAssignment {
                slot_index: 0,
                component: scout_engine,
                count: 1,
            },
            SlotAssignment {
                slot_index: 1,
                component: scout_scanner,
                count: 1,
            },
            SlotAssignment {
                slot_index: 2,
                component: ComponentId::FuelTank,
                count: 1,
            },
        ],
    };

    let colonizer = if race.prt == Prt::Ar {
        ShipDesign {
            id: first_design_id + 1,
            name: "Orbital Seeder".to_string(),
            hull: HullId::ColonyShip,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::OrbitalConstructionModule,
                    count: 1,
                },
            ],
        }
    } else if race.prt == Prt::He {
        ShipDesign {
            id: first_design_id + 1,
            name: "Mini-Colony".to_string(),
            hull: HullId::MiniColonyShip,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::SettlersDelight,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::ColonyModule,
                    count: 1,
                },
            ],
        }
    } else {
        ShipDesign {
            id: first_design_id + 1,
            name: "Santa Maria".to_string(),
            hull: HullId::ColonyShip,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::ColonyModule,
                    count: 1,
                },
            ],
        }
    };

    let third_ship = if race.prt == Prt::Sd {
        ShipDesign {
            id: first_design_id + 2,
            name: "Mini-Mine Layer".to_string(),
            hull: HullId::MiniMineLayer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::SpeedTrap20,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::BatScanner,
                    count: 1,
                },
            ],
        }
    } else if start_tech.construction >= 3 {
        ShipDesign {
            id: first_design_id + 2,
            name: "Medium Freighter".to_string(),
            hull: HullId::MediumFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BatScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::MoleSkinShield,
                    count: 1,
                },
            ],
        }
    } else {
        ShipDesign {
            id: first_design_id + 2,
            name: "Small Freighter".to_string(),
            hull: HullId::SmallFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BatScanner,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::MoleSkinShield,
                    count: 1,
                },
            ],
        }
    };

    let mut sb_slots = vec![
        SlotAssignment {
            slot_index: 0,
            component: ComponentId::Laser,
            count: 8,
        },
        SlotAssignment {
            slot_index: 1,
            component: ComponentId::Laser,
            count: 8,
        },
        SlotAssignment {
            slot_index: 2,
            component: ComponentId::Laser,
            count: 8,
        },
        SlotAssignment {
            slot_index: 3,
            component: ComponentId::Laser,
            count: 8,
        },
        SlotAssignment {
            slot_index: 4,
            component: ComponentId::MoleSkinShield,
            count: 8,
        },
        SlotAssignment {
            slot_index: 5,
            component: ComponentId::MoleSkinShield,
            count: 8,
        },
        SlotAssignment {
            slot_index: 6,
            component: ComponentId::MoleSkinShield,
            count: 8,
        },
        SlotAssignment {
            slot_index: 7,
            component: ComponentId::MoleSkinShield,
            count: 8,
        },
    ];
    if race.prt == Prt::It {
        sb_slots.push(SlotAssignment {
            slot_index: 10,
            component: ComponentId::Stargate100To250,
            count: 1,
        });
    } else if race.prt == Prt::Pp {
        sb_slots.push(SlotAssignment {
            slot_index: 10,
            component: ComponentId::MassDriver5,
            count: 1,
        });
    }
    let starbase = ShipDesign {
        id: first_design_id + 3,
        name: "Starbase Alpha".to_string(),
        hull: HullId::OrbitalStarbase,
        slots: sb_slots,
    };

    let mut designs = vec![scout, colonizer, third_ship, starbase];
    if race.has_lrt(Lrt::Arm) && !race.has_lrt(Lrt::Obrm) {
        designs.push(ShipDesign {
            id: first_design_id + designs.len() as u32,
            name: "Midget Miner".to_string(),
            hull: HullId::MidgetMiner,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RoboMidgetMiner,
                    count: 2,
                },
            ],
        });
    }
    if race.prt == Prt::It {
        designs.push(ShipDesign {
            id: first_design_id + designs.len() as u32,
            name: "Porthole to Beyond".to_string(),
            hull: HullId::OrbitalFort,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::Laser,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::MoleSkinShield,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::MoleSkinShield,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::Stargate100To250,
                    count: 1,
                },
            ],
        });
    } else if race.prt == Prt::Pp {
        designs.push(ShipDesign {
            id: first_design_id + designs.len() as u32,
            name: "Accelerator Platform".to_string(),
            hull: HullId::OrbitalFort,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::Laser,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Laser,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::CowHideShield,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CowHideShield,
                    count: 6,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::MassDriver5,
                    count: 1,
                },
            ],
        });
    } else if race.prt == Prt::Ar {
        designs.push(ShipDesign {
            id: first_design_id + designs.len() as u32,
            name: "Starter Colony".to_string(),
            hull: HullId::OrbitalFort,
            slots: Vec::new(),
        });
    }
    designs
}

/// Classic Stars! 1,650 Advantage Point breakdown for custom races.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RacePointsBreakdown {
    pub starting_points: i32,
    pub prt_cost: i32,
    pub lrt_cost: i32,
    pub hab_cost: i32,
    pub growth_cost: i32,
    pub economy_cost: i32,
    pub tech_cost: i32,
    pub remaining: i32,
    pub leftover_capped: u32,
    pub is_valid: bool,
}

fn prt_advantage_cost(prt: Prt) -> i32 {
    match prt {
        Prt::He => 450,
        Prt::Ss => 500,
        Prt::Wm => 475,
        Prt::Ca => 455,
        Prt::Is => 460,
        Prt::Sd => 430,
        Prt::Pp => 490,
        Prt::It => 480,
        Prt::Ar => 440,
        Prt::Joat => 510,
    }
}

fn lrt_advantage_cost(lrt: Lrt) -> i32 {
    match lrt {
        Lrt::Ife => 190,
        Lrt::Tt => 310,
        Lrt::Arm => 160,
        Lrt::Isb => 135,
        Lrt::Gr => 175,
        Lrt::Ur => 145,
        Lrt::Ma => 155,
        Lrt::Rs => 115,
        Lrt::Nrse => -155,
        Lrt::Ce => -195,
        Lrt::Obrm => -185,
        Lrt::Nas => -250,
        Lrt::Lsp => -175,
        Lrt::Bet => -190,
    }
}

fn eval_lrt_points(lrts: &std::collections::BTreeSet<Lrt>) -> i32 {
    let mut sum = 0i32;
    let mut good_count = 0i32;
    let mut bad_count = 0i32;
    for &lrt in lrts {
        let c = lrt_advantage_cost(lrt);
        sum += c;
        if c > 0 {
            good_count += 1;
        } else if c < 0 {
            bad_count += 1;
        }
    }
    if good_count > 4 {
        sum += (good_count - 4) * 90;
    }
    if bad_count > 4 {
        sum += (bad_count - 4) * 90;
    }
    sum
}

fn eval_economy_points(race: &RaceConfig) -> (i32, bool) {
    if race.prt == Prt::Ar {
        let valid_cpr = (700..=2500).contains(&race.colonists_per_res);
        let col_cost = if race.colonists_per_res.clamp(700, 2500) < 1000 {
            let cpr = race.colonists_per_res.clamp(700, 2500) as i32;
            200 + ((1000 - cpr) * 22) / 10 + 45
        } else if race.colonists_per_res.clamp(700, 2500) > 1000 {
            let cpr = race.colonists_per_res.clamp(700, 2500) as i32;
            200 - (((cpr - 1000) * 2) / 5).min(240)
        } else {
            200
        };
        return (col_cost, valid_cpr);
    }

    let valid_bounds = (700..=2500).contains(&race.colonists_per_res)
        && (5..=15).contains(&race.factory_output)
        && (5..=25).contains(&race.factory_cost)
        && (5..=25).contains(&race.factory_operable)
        && (5..=25).contains(&race.mine_output)
        && (2..=15).contains(&race.mine_cost)
        && (5..=25).contains(&race.mine_operable);

    let cpr = race.colonists_per_res.clamp(700, 2500) as i32;
    let col_cost = if cpr < 1000 {
        // Steep SSG cost curve below 1,000 colonists per resource.
        200 + ((1000 - cpr) * 22) / 10 + 45
    } else if cpr > 1000 {
        200 - (((cpr - 1000) * 2) / 5).min(240)
    } else {
        200
    };

    let fo = race.factory_output.clamp(5, 15) as i32;
    let f_out_delta = if fo > 12 {
        76 + 115 + (fo - 12) * 45
    } else if fo > 10 {
        (fo - 10) * 38
    } else {
        (fo - 10) * 24
    };

    let fc = race.factory_cost.clamp(5, 25) as i32;
    let f_cost_delta = if fc <= 8 {
        135 + (8 - fc) * 80
    } else if fc == 9 {
        42
    } else {
        -((fc - 10) * 14).min(165)
    };

    let fop = race.factory_operable.clamp(5, 25) as i32;
    let f_op_delta = if fop >= 10 {
        (fop - 10) * 18
    } else {
        (fop - 10) * 16
    };
    let f_germ = if race.factory_less_germ { 95 } else { 0 };
    let factory_total = 160 + f_out_delta + f_cost_delta + f_op_delta + f_germ;

    let mo = race.mine_output.clamp(5, 25) as i32;
    let m_out_delta = if mo >= 10 {
        (mo - 10) * 15
    } else {
        (mo - 10) * 12
    };

    let mc = race.mine_cost.clamp(2, 15) as i32;
    let m_cost_delta = if mc == 2 {
        130
    } else if mc == 3 {
        52
    } else if mc == 4 {
        24
    } else {
        -((mc - 5) * 13).min(115)
    };

    let mop = race.mine_operable.clamp(5, 25) as i32;
    let m_op_delta = if mop >= 10 {
        (mop - 10) * 12
    } else {
        (mop - 10) * 10
    };
    let mine_total = 80 + m_out_delta + m_cost_delta + m_op_delta;

    (col_cost + factory_total + mine_total, valid_bounds)
}

/// Evaluates classic 1,650 Advantage Point balance and SSG breakpoint costs for a race config.
pub fn evaluate_race_points(race: &RaceConfig) -> RacePointsBreakdown {
    const STARTING_POINTS: i32 = 1650;
    let mut bounds_ok = (1..=20).contains(&race.growth_rate);

    let mut hab_frac = 1.0f64;
    let mut immune_axes = 0usize;
    for axis in 0..3 {
        let range = race.hab_range(axis);
        if range.min < 0 || range.max > 100 || range.min > range.max {
            bounds_ok = false;
        }
        if range.immune {
            immune_axes += 1;
        } else {
            let w = (range.max - range.min).clamp(0, 100) as f64 / 100.0;
            hab_frac *= w;
        }
    }

    let immunity_cost = match immune_axes {
        0 => 0,
        1 => 320,
        2 => 740,
        _ => 1350,
    };
    let hab_cost = ((hab_frac / 0.343).powf(1.25) * 360.0).round() as i32 + immunity_cost;

    let g = race.growth_rate.clamp(1, 20) as f64;
    let base_growth = if g <= 15.0 {
        (g / 15.0).powf(1.3) * 300.0
    } else {
        300.0 + (g - 15.0) * 45.0 + if g >= 20.0 { 145.0 } else { 0.0 }
    };
    let hab_growth_mult = 0.45 + 0.55 * (hab_frac / 0.343).min(2.0);
    let growth_cost = (base_growth * hab_growth_mult).round() as i32;

    let prt_cost = prt_advantage_cost(race.prt);
    let lrt_cost = eval_lrt_points(&race.lrts);
    let (economy_cost, econ_ok) = eval_economy_points(race);
    bounds_ok &= econ_ok;

    let mut tech_cost = 0i32;
    for f in TechField::ALL {
        tech_cost += match race.tech_cost_mod(f) {
            crate::state::TechCostMod::Cheap => 150,
            crate::state::TechCostMod::Normal => 0,
            crate::state::TechCostMod::Expensive => -150,
        };
    }
    if race.expensive_starts_at_3 {
        tech_cost += 60;
    }

    let remaining = if bounds_ok {
        STARTING_POINTS - (prt_cost + lrt_cost + hab_cost + growth_cost + economy_cost + tech_cost)
    } else {
        -9999
    };
    let leftover_capped = remaining.clamp(0, 50) as u32;

    RacePointsBreakdown {
        starting_points: STARTING_POINTS,
        prt_cost,
        lrt_cost,
        hab_cost,
        growth_cost,
        economy_cost,
        tech_cost,
        remaining,
        leftover_capped,
        is_valid: bounds_ok && remaining >= 0,
    }
}

pub fn team_of(universe: &UniverseState, empire_id: EmpireId) -> TeamId {
    universe
        .teams
        .get(&empire_id)
        .copied()
        .unwrap_or(empire_id as TeamId)
}

pub fn same_team_map(teams: &BTreeMap<EmpireId, TeamId>, a: EmpireId, b: EmpireId) -> bool {
    a == b
        || teams.get(&a).copied().unwrap_or(a as TeamId)
            == teams.get(&b).copied().unwrap_or(b as TeamId)
}

pub fn same_team(universe: &UniverseState, a: EmpireId, b: EmpireId) -> bool {
    a == b || team_of(universe, a) == team_of(universe, b)
}

pub fn is_hostile(universe: &UniverseState, a: EmpireId, b: EmpireId) -> bool {
    !same_team(universe, a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_cloak_works_only_on_unarmed_designs() {
        let ss = race_preset(Prt::Ss);
        let tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        let part = |slot_index, component| SlotAssignment {
            slot_index,
            component,
            count: 1,
        };
        let cloak = |weapon: Option<ComponentId>, cloak: ComponentId| {
            let mut slots = vec![part(0, ComponentId::QuickJump5), part(6, cloak)];
            slots.extend(weapon.map(|w| part(1, w)));
            let d = ShipDesign {
                id: 0,
                name: "C".into(),
                hull: HullId::Destroyer,
                slots,
            };
            validate_design_for_race(&d, &tech, &ss).unwrap();
            compute_design_stats_for_race(&d, &tech, &ss).cloak_pts
        };
        assert_eq!(cloak(None, ComponentId::TransportCloak), 600);
        assert_eq!(
            cloak(Some(ComponentId::Laser), ComponentId::TransportCloak),
            300
        );
        assert_eq!(
            cloak(Some(ComponentId::Laser), ComponentId::StealthCloak),
            370
        );
    }

    #[test]
    fn tachyon_detectors_take_at_most_19_percent_of_a_cloak() {
        assert_eq!(cloak_pct_after_tachyons(80.0, 0), 80.0);
        assert!((cloak_pct_after_tachyons(80.0, 1) - 76.0).abs() < 0.01);
        assert!((cloak_pct_after_tachyons(80.0, 4) - 72.2).abs() < 0.01);
        assert!((cloak_pct_after_tachyons(80.0, 100) - 64.8).abs() < 0.01);
    }

    #[test]
    fn miniaturization_reduces_cost_up_to_75_percent() {
        let base = Cost::new(100, 40, 20, 12);
        let req = TechLevels::new(0, 2, 0, 0, 0, 0);
        let tech_plus5 = TechLevels::new(0, 7, 0, 0, 0, 0);
        let disc5 = miniaturized_cost(base, &req, &tech_plus5);
        assert_eq!(disc5.resources, 80); // 5 * 4% = 20% off
        assert_eq!(disc5.minerals.ironium, 32);

        let tech_max = TechLevels::new(0, 26, 0, 0, 0, 0);
        let disc_max = miniaturized_cost(base, &req, &tech_max);
        assert_eq!(disc_max.resources, 25); // capped at 75% off
    }

    #[test]
    fn validate_design_rejects_locked_hull_or_missing_engine() {
        let low_tech = TechLevels::default();
        let no_engine = ShipDesign {
            id: 1,
            name: "Broken".into(),
            hull: HullId::Scout,
            slots: vec![],
        };
        assert!(validate_design(&no_engine, &low_tech).is_err());

        let locked_cruiser = ShipDesign {
            id: 2,
            name: "Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        };
        assert!(validate_design(&locked_cruiser, &low_tech).is_err());
    }

    #[test]
    fn battle_speed_clamps_into_stars_quarters_range() {
        let tech = TechLevels::new(10, 10, 10, 10, 10, 10);
        let light_scout = ShipDesign {
            id: 1,
            name: "Zippy".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
            ],
        };
        let stats = compute_design_stats(&light_scout, &tech);
        assert_eq!(stats.battle_speed_quarters, 8); // (9 - 2) + 1 = 8 quarters (2.00)
        assert_eq!(stats.warp_speed, 9);

        for (eng, expected_q) in [
            (ComponentId::QuickJump5, 3),     // W5 = 0.75
            (ComponentId::LongHump6, 4),      // W6 = 1.00
            (ComponentId::DaddyLongLegs7, 5), // W7 = 1.25
        ] {
            let d = ShipDesign {
                id: 2,
                name: "Speed Check".into(),
                hull: HullId::Scout,
                slots: vec![SlotAssignment {
                    slot_index: 0,
                    component: eng,
                    count: 1,
                }],
            };
            assert_eq!(
                compute_design_stats(&d, &tech).battle_speed_quarters,
                expected_q
            );
        }
    }

    #[test]
    fn add_and_delete_design_enforces_in_use_and_slot_limits() {
        let mut g = crate::galaxy::generate_galaxy(55, 16, 2);
        let starter_scout_id = g.empires[&1].designs[0].id;
        // Scout is present in starting fleet -> deletion must fail.
        assert!(delete_design_from_empire(&mut g, 1, starter_scout_id).is_err());

        // Add valid custom scout design -> succeeds and assigns new ID.
        let mut custom = ShipDesign {
            id: 0,
            name: "Probe Mk2".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BatScanner,
                    count: 1,
                },
            ],
        };
        let added = add_design_to_empire(&mut g, 1, custom.clone()).unwrap();
        assert!(added.id >= starter_scout_id);

        // Queue that new design on home planet -> deletion must be blocked while queued.
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        p.queue.push(crate::state::BuildQueueItem::new(
            QueueItemKind::Ship(added.id),
            1,
        ));
        assert!(delete_design_from_empire(&mut g, 1, added.id).is_err());

        // Clear queue -> deletion succeeds.
        let p = g.planets.iter_mut().find(|p| p.owner == Some(1)).unwrap();
        p.queue.clear();
        assert!(delete_design_from_empire(&mut g, 1, added.id).is_ok());

        // Fill up all 24 mobile ship slots -> 25th fails.
        let cur_ships = g.empires[&1]
            .designs
            .iter()
            .filter(|d| !hull_spec(d.hull).is_starbase)
            .count();
        for idx in cur_ships..MAX_SHIP_DESIGN_SLOTS {
            custom.name = format!("Probe #{}", idx);
            assert!(add_design_to_empire(&mut g, 1, custom.clone()).is_ok());
        }
        custom.name = "Overflow".into();
        assert!(add_design_to_empire(&mut g, 1, custom).is_err());
    }

    #[test]
    fn scanner_fourth_root_cloak_curve_and_minelayer_stats() {
        let tech = TechLevels::new(10, 10, 10, 10, 20, 10);
        // Destroyer has 1 Elec (x2) + 1 Mech (x1); Battleship/Cruiser have multiple scanner slots.
        let cruiser = ShipDesign {
            id: 99,
            name: "MultiScan".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::MoleScanner, // 100 norm x 2
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::FerretScanner, // 185 norm / 50 pen
                    count: 1,
                },
            ],
        };
        let st = compute_design_stats(&cruiser, &tech);
        let expected_norm = (2.0 * 100.0_f64.powi(4) + 185.0_f64.powi(4)).powf(0.25) as f32;
        assert!((st.scanner_range - expected_norm).abs() < 0.01);
        assert!((st.pen_scanner_range - 50.0).abs() < 0.01);
        assert!(st.has_any_scanner);

        // BatScanner gives 0/0 range while enabling orbit survey
        let bat_scout = ShipDesign {
            id: 100,
            name: "Bat".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::BatScanner,
                    count: 1,
                },
            ],
        };
        let bat_st = compute_design_stats_for_race(&bat_scout, &tech, &race_preset(Prt::Ca));
        assert_eq!(bat_st.scanner_range, 0.0);
        assert!(bat_st.has_any_scanner);

        // SSG Cloak check: 3 * SuperStealthCloak = 420 pts -> 80%
        assert!((cloak_pct_from_points(420.0) - 80.0).abs() < 0.01);
        assert_eq!(cloak_pct_from_points(2000.0), 98.0);
        assert_eq!(mine_type_stats(MineType::Standard).0, 4);
        assert_eq!(mine_type_stats(MineType::Heavy).0, 6);
        assert_eq!(mine_type_stats(MineType::SpeedTrap).0, 5);
    }

    #[test]
    fn tier1_to_7_hulls_and_starbase_dock_capacities() {
        assert_eq!(all_hull_specs().len(), 36);
        assert_eq!(all_component_specs().len(), 158);
        let nubian = hull_spec(HullId::Nubian);
        let gen_total: u32 = nubian
            .slots
            .iter()
            .filter(|s| s.slot_type == SlotType::General)
            .map(|s| s.max_count as u32)
            .sum();
        assert_eq!(gen_total, 36);
        assert_eq!(hull_spec(HullId::FuelTransport).fuel_gen_per_year, 200);
        assert_eq!(hull_spec(HullId::LargeFreighter).cargo_capacity, 1200);
        assert_eq!(hull_spec(HullId::SuperFreighter).cargo_capacity, 3000);
        assert_eq!(hull_spec(HullId::OrbitalFort).dock_capacity, Some(0));
        assert_eq!(hull_spec(HullId::SpaceDock).dock_capacity, Some(200));
        assert_eq!(hull_spec(HullId::OrbitalStarbase).dock_capacity, None);
        assert_eq!(hull_spec(HullId::UltraStation).dock_capacity, None);
        assert_eq!(hull_spec(HullId::DeathStar).dock_capacity, None);
    }

    #[test]
    fn classic_tech_curve_three_axis_hab_and_dual_field_terraform() {
        let r = RaceConfig::default();
        assert_eq!(tech_level_cost(1, 0), 50);
        assert_eq!(tech_level_cost(2, 5), 80 + 50);
        assert_eq!(tech_level_cost(26, 0), 84700);

        let ideal = r.ideal_env();
        assert_eq!(planet_habitability(ideal, &r), 100);

        let edge_green = Environment::new(15, 50, 50);
        assert!(planet_habitability(edge_green, &r) > 40);

        let hostile_yellow = Environment::new(12, 50, 50); // 3 ticks below min 15
        assert_eq!(planet_habitability(hostile_yellow, &r), -3);

        let low_tech = TechLevels::new(1, 1, 1, 1, 1, 0);
        assert_eq!(max_terraform_caps(&low_tech, &r), [0, 0, 0]);

        let bio1_prop1 = TechLevels::new(1, 1, 1, 1, 1, 1);
        assert_eq!(max_terraform_caps(&bio1_prop1, &r), [3, 3, 3]);
        let after = best_terraformed_env(hostile_yellow, hostile_yellow, &bio1_prop1, &r);
        assert_eq!(after.grav, 15);
        assert!(planet_habitability(after, &r) > 0);
    }

    #[test]
    fn phase_4b_trait_gating_stats_and_defense_scaling() {
        let high_tech = TechLevels::new(23, 23, 23, 23, 23, 23);

        let wm_race = race_preset(Prt::Wm);
        let joat_race = race_preset(Prt::Joat);
        let ar_race = race_preset(Prt::Ar);
        let ss_race = race_preset(Prt::Ss);

        // Energy-scaled planetary defenses vs WM locked SDI
        assert!(defense_coverage_for_race(100, &high_tech, &joat_race) > 0.95);
        assert!(defense_coverage_for_race(100, &high_tech, &wm_race) < 0.65);

        // WM exclusive BattleCruiser rejected for JOAT, accepted for WM
        let bc = ShipDesign {
            id: 900,
            name: "Reaper".into(),
            hull: HullId::BattleCruiser,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 2,
            }],
        };
        assert!(validate_design_for_race(&bc, &high_tech, &joat_race).is_err());
        assert!(validate_design_for_race(&bc, &high_tech, &wm_race).is_ok());

        // AR CAN use OrbitalFort; ColonyModule is forbidden to AR, and SpaceDock requires ISB (not bare AR)
        let fort = ShipDesign {
            id: 901,
            name: "Fort".into(),
            hull: HullId::OrbitalFort,
            slots: vec![],
        };
        assert!(validate_design_for_race(&fort, &high_tech, &ar_race).is_ok());
        let plain_ar = RaceConfig {
            prt: Prt::Ar,
            ..RaceConfig::default()
        };
        let dock = ShipDesign {
            id: 904,
            name: "Dock".into(),
            hull: HullId::SpaceDock,
            slots: vec![],
        };
        assert!(validate_design_for_race(&dock, &high_tech, &plain_ar).is_err());
        let col_ship = ShipDesign {
            id: 905,
            name: "Col".into(),
            hull: HullId::ColonyShip,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::ColonyModule,
                    count: 1,
                },
            ],
        };
        assert!(validate_design_for_race(&col_ship, &high_tech, &plain_ar).is_err());

        // JOAT gets intrinsic scanner on Scout/Frigate/Destroyer
        let joat_scout = ShipDesign {
            id: 902,
            name: "Eye".into(),
            hull: HullId::Scout,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        };
        let joat_st = compute_design_stats_for_race(
            &joat_scout,
            &TechLevels::new(3, 3, 3, 3, 3, 3),
            &joat_race,
        );
        assert!((joat_st.scanner_range - 120.0).abs() < 0.5);
        assert!((joat_st.pen_scanner_range - 60.0).abs() < 0.5);

        // SS gets free 75% ship cloak (300 pts)
        let ss_st = compute_design_stats_for_race(&joat_scout, &high_tech, &ss_race);
        assert!(cloak_pct_from_points(ss_st.cloak_pts as f32) >= 75.0);

        // RS +40% shields and -50% component armor
        let mut rs_race = race_preset(Prt::Joat);
        rs_race.lrts.insert(Lrt::Rs);
        let arm_design = ShipDesign {
            id: 903,
            name: "Tank".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::CowHideShield,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::Tritanium,
                    count: 1,
                },
            ],
        };
        let norm_st = compute_design_stats_for_race(&arm_design, &high_tech, &joat_race);
        let rs_st = compute_design_stats_for_race(&arm_design, &high_tech, &rs_race);
        assert_eq!(norm_st.shields, 40);
        assert_eq!(rs_st.shields, 56);
        assert!(rs_st.armor < norm_st.armor);
    }

    #[test]
    fn phase_4c_advantage_points_ssg_breakpoints_and_presets() {
        use crate::state::{HabRange, TechCostMod};

        // 1. All 10 classic PRT presets validate cleanly within 1,650 AP.
        for prt in Prt::ALL {
            let r = race_preset(prt);
            let pts = evaluate_race_points(&r);
            assert!(
                pts.is_valid && pts.remaining >= 0,
                "preset {:?} invalid: {:?}",
                prt,
                pts
            );
        }

        // 2. Maxed-out OP race is rejected.
        let mut op = race_preset(Prt::Wm);
        op.grav = HabRange::immune();
        op.temp = HabRange::immune();
        op.rad = HabRange::immune();
        op.growth_rate = 20;
        op.colonists_per_res = 700;
        op.factory_output = 15;
        op.factory_cost = 5;
        for f in TechField::ALL {
            op.tech_costs.insert(f, TechCostMod::Cheap);
        }
        let op_pts = evaluate_race_points(&op);
        assert!(!op_pts.is_valid && op_pts.remaining < 0);

        // 3. SSG breakpoints show steep non-linear jumps.
        let mut base = race_preset(Prt::Joat);
        let p_g18 = evaluate_race_points(&{
            base.growth_rate = 18;
            base.clone()
        });
        let p_g19 = evaluate_race_points(&{
            base.growth_rate = 19;
            base.clone()
        });
        let p_g20 = evaluate_race_points(&{
            base.growth_rate = 20;
            base.clone()
        });
        assert!(
            (p_g19.growth_cost - p_g20.growth_cost).abs()
                > (p_g18.growth_cost - p_g19.growth_cost).abs() * 2
        );

        base.growth_rate = 15;
        let fc10 = evaluate_race_points(&base).economy_cost;
        let fc9 = evaluate_race_points(&{
            let mut r = base.clone();
            r.factory_cost = 9;
            r
        })
        .economy_cost;
        let fc8 = evaluate_race_points(&{
            let mut r = base.clone();
            r.factory_cost = 8;
            r
        })
        .economy_cost;
        assert!(fc8 - fc9 > fc9 - fc10);

        let fo12 = evaluate_race_points(&{
            let mut r = base.clone();
            r.factory_output = 12;
            r
        })
        .economy_cost;
        let fo13 = evaluate_race_points(&{
            let mut r = base.clone();
            r.factory_output = 13;
            r
        })
        .economy_cost;
        let fo11 = evaluate_race_points(&{
            let mut r = base.clone();
            r.factory_output = 11;
            r
        })
        .economy_cost;
        assert!(fo13 - fo12 > fo12 - fo11);

        // 4. Expensive starts at 3 costs exactly 60 pts; balanced cheap+expensive cancels.
        let mut tech_bal = base.clone();
        tech_bal
            .tech_costs
            .insert(TechField::Weapons, TechCostMod::Cheap);
        tech_bal
            .tech_costs
            .insert(TechField::Biotechnology, TechCostMod::Expensive);
        assert_eq!(evaluate_race_points(&tech_bal).tech_cost, 0);
        tech_bal.expensive_starts_at_3 = true;
        assert_eq!(evaluate_race_points(&tech_bal).tech_cost, 60);

        // 5. AR ignores factory & mine slider adjustments.
        let ar1 = race_preset(Prt::Ar);
        let mut ar2 = ar1.clone();
        ar2.factory_cost = 5;
        ar2.factory_output = 15;
        ar2.mine_cost = 2;
        assert_eq!(
            evaluate_race_points(&ar1).economy_cost,
            evaluate_race_points(&ar2).economy_cost
        );

        // 6. Audit checks: NAS allows MoleScanner, Immune out-of-bounds rejected, center == 50.
        let mut nas_race = race_preset(Prt::Ss);
        nas_race.lrts.insert(Lrt::Nas);
        assert!(
            trait_req_satisfied(&component_trait_req(ComponentId::MoleScanner), &nas_race).is_ok()
        );
        assert!(
            trait_req_satisfied(&component_trait_req(ComponentId::FerretScanner), &nas_race)
                .is_err()
        );

        let mut bad_imm = race_preset(Prt::Joat);
        bad_imm.grav = HabRange {
            min: -50,
            max: 500,
            immune: true,
        };
        assert!(!evaluate_race_points(&bad_imm).is_valid);
        assert_eq!(bad_imm.grav.center(), 50);

        // 7. Classic trait rules: SpaceDock requires ISB (even for AR); SSG starting tech & ARM miner blueprint
        assert!(trait_req_satisfied(&hull_trait_req(HullId::SpaceDock), &ar1).is_ok()); // ar1 preset has Isb
        assert!(trait_req_satisfied(
            &hull_trait_req(HullId::SpaceDock),
            &RaceConfig {
                prt: Prt::Ar,
                ..RaceConfig::default()
            }
        )
        .is_err());
        assert!(
            trait_req_satisfied(&hull_trait_req(HullId::SpaceDock), &race_preset(Prt::Joat))
                .is_err()
        );

        let wm_tech = starting_tech_for_race(&race_preset(Prt::Wm));
        assert_eq!(
            (wm_tech.energy, wm_tech.weapons, wm_tech.propulsion),
            (1, 6, 1)
        );
        let ca_tech = starting_tech_for_race(&race_preset(Prt::Ca));
        assert!(max_terraform_caps(&ca_tech, &race_preset(Prt::Ca))
            .iter()
            .all(|&c| c > 0));
        let sd_tech = starting_tech_for_race(&race_preset(Prt::Sd));
        assert_eq!((sd_tech.propulsion, sd_tech.biotechnology), (2, 2));
        let mut ar_arm = race_preset(Prt::Ar);
        ar_arm.lrts.insert(Lrt::Arm);
        assert!(starter_designs_for_race(1, 1, &ar_arm)
            .iter()
            .any(|d| d.hull == HullId::MidgetMiner));

        // 8. Expanded 153-part catalog: Settler's Delight hull restriction & Anti-Matter Generator fuel gen
        assert_eq!(all_component_specs().len(), 158);
        let he_race = race_preset(Prt::He);
        let max_tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        let he_starters = starter_designs_for_race(1, 1, &he_race);
        let mini_col = he_starters
            .iter()
            .find(|d| d.hull == HullId::MiniColonyShip)
            .unwrap();
        assert!(validate_design_for_race(mini_col, &TechLevels::default(), &he_race).is_ok());
        assert_eq!(
            compute_design_stats_for_race(mini_col, &TechLevels::default(), &he_race).free_warp,
            6
        );
        let illegal_sd_scout = ShipDesign {
            id: 99,
            name: "Bad SD".into(),
            hull: HullId::Scout,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::SettlersDelight,
                count: 1,
            }],
        };
        assert!(validate_design_for_race(&illegal_sd_scout, &max_tech, &he_race).is_err());

        let amg_tanker = ShipDesign {
            id: 100,
            name: "AMG Scout".into(),
            hull: HullId::Scout,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::AntiMatterGenerator,
                    count: 1,
                },
            ],
        };
        let amg_st = compute_design_stats_for_race(&amg_tanker, &max_tech, &race_preset(Prt::Joat));
        assert_eq!(amg_st.fuel_capacity, 50 + 200);
        assert_eq!(amg_st.fuel_gen_per_year, 50);
    }

    #[test]
    fn strict_engine_counts_and_classic_flexible_hull_slots() {
        let max_tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        let wm_race = race_preset(Prt::Wm);
        let ss_race = race_preset(Prt::Ss);
        let default_race = RaceConfig::default();

        // 1. Strict validation rejects under-filled or missing engines while Legacy validate_design_for_race still permits Cruiser=1
        let cruiser_one_engine = ShipDesign {
            id: 1,
            name: "Under Engine Cruiser".into(),
            hull: HullId::Cruiser,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::QuickJump5,
                count: 1,
            }],
        };
        assert!(validate_design_for_race(&cruiser_one_engine, &max_tech, &default_race).is_ok());
        assert!(
            validate_design_strict_for_race(&cruiser_one_engine, &max_tech, &default_race).is_err()
        );

        let bb_two_engines = ShipDesign {
            id: 2,
            name: "Half Engine BB".into(),
            hull: HullId::Battleship,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticDrive,
                count: 2,
            }],
        };
        assert!(
            validate_design_strict_for_race(&bb_two_engines, &max_tech, &default_race).is_err()
        );

        let dread_four_engines = ShipDesign {
            id: 3,
            name: "Under Engine Dreadnought".into(),
            hull: HullId::Dreadnought,
            slots: vec![SlotAssignment {
                slot_index: 0,
                component: ComponentId::TransGalacticDrive,
                count: 4,
            }],
        };
        assert!(
            validate_design_strict_for_race(&dread_four_engines, &max_tech, &default_race).is_err()
        );

        // 2. Privateer has 5 slots (Engine x1 req, ShieldArmor x2, Scan/Elec/Mech x1, General x1, General x1)
        let priv_spec = hull_spec(HullId::Privateer);
        assert_eq!(priv_spec.slots.len(), 5);
        assert!(priv_spec.slots[0].required);
        assert_eq!(priv_spec.slots[2].max_count, 1);
        assert_eq!(priv_spec.slots[3].max_count, 1);
        assert_eq!(priv_spec.slots[4].max_count, 1);

        let priv_colony_utility = ShipDesign {
            id: 4,
            name: "Priv Colony Mix".into(),
            hull: HullId::Privateer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::ColonyModule,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::CargoPod,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::FuelTank,
                    count: 1,
                },
            ],
        };
        assert!(
            validate_design_strict_for_race(&priv_colony_utility, &max_tech, &default_race).is_ok()
        );

        let priv_raider = ShipDesign {
            id: 5,
            name: "Priv Raider".into(),
            hull: HullId::Privateer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::LongHump6,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::BattleComputer,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::Laser,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::BetaTorpedo,
                    count: 1,
                },
            ],
        };
        assert!(validate_design_strict_for_race(&priv_raider, &max_tech, &default_race).is_ok());

        // 3. Widened multi-category and general-purpose slots validate cleanly
        let bb_thrusters = ShipDesign {
            id: 6,
            name: "Overthruster BB".into(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::Overthruster,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 9,
                    component: ComponentId::SuperComputer,
                    count: 3,
                },
            ],
        };
        assert!(
            validate_design_strict_for_race(&bb_thrusters, &max_tech, &race_preset(Prt::Is))
                .is_ok()
        );

        let ca_jets = ShipDesign {
            id: 7,
            name: "Kite CA".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::ManeuveringJet,
                    count: 2,
                },
            ],
        };
        assert!(validate_design_strict_for_race(&ca_jets, &max_tech, &default_race).is_ok());

        let sf_tanks = ShipDesign {
            id: 8,
            name: "Super Tanked Freighter".into(),
            hull: HullId::SuperFreighter,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 3,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::CargoPod,
                    count: 3,
                },
            ],
        };
        let is_race = race_preset(Prt::Is);
        assert!(validate_design_strict_for_race(&sf_tanks, &max_tech, &is_race).is_ok());

        let ff_scanners = ShipDesign {
            id: 9,
            name: "Scout Frigate".into(),
            hull: HullId::Frigate,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::RhinoScanner,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 2,
                    component: ComponentId::FerretScanner,
                    count: 2,
                },
            ],
        };
        assert!(validate_design_strict_for_race(&ff_scanners, &max_tech, &default_race).is_ok());

        let dd_double_jet = ShipDesign {
            id: 10,
            name: "Jet Destroyer".into(),
            hull: HullId::Destroyer,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::DaddyLongLegs7,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::ManeuveringJet,
                    count: 1,
                },
            ],
        };
        assert!(validate_design_strict_for_race(&dd_double_jet, &max_tech, &default_race).is_ok());

        let rogue_flex = ShipDesign {
            id: 11,
            name: "Utility Rogue".into(),
            hull: HullId::Rogue,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::TransGalacticDrive,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::CargoPod,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::FerretScanner,
                    count: 2,
                },
            ],
        };
        assert!(validate_design_strict_for_race(&rogue_flex, &max_tech, &ss_race).is_ok());

        let sb_elec_orb = ShipDesign {
            id: 12,
            name: "Elec Starbase".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 10,
                    component: ComponentId::Stargate100To250,
                    count: 1,
                },
                SlotAssignment {
                    slot_index: 11,
                    component: ComponentId::EnergyCapacitor,
                    count: 1,
                },
            ],
        };
        assert!(validate_design_strict_for_race(&sb_elec_orb, &max_tech, &wm_race).is_ok());

        let fort_elec = ShipDesign {
            id: 13,
            name: "Gate Fort".into(),
            hull: HullId::OrbitalFort,
            slots: vec![SlotAssignment {
                slot_index: 4,
                component: ComponentId::Stargate100To250,
                count: 1,
            }],
        };
        assert!(validate_design_strict_for_race(&fort_elec, &max_tech, &default_race).is_ok());
    }

    #[test]
    fn starbase_hull_progression_discounts_and_range_bonus() {
        let sum_type = |hull_id: HullId, st: SlotType| -> u32 {
            hull_spec(hull_id)
                .slots
                .iter()
                .filter(|s| s.slot_type == st)
                .map(|s| s.max_count as u32)
                .sum()
        };
        assert_eq!(sum_type(HullId::OrbitalFort, SlotType::Weapon), 24);
        assert_eq!(sum_type(HullId::OrbitalFort, SlotType::Shield), 24);
        assert_eq!(sum_type(HullId::SpaceDock, SlotType::Weapon), 48);
        assert_eq!(sum_type(HullId::SpaceDock, SlotType::Shield), 48);
        assert_eq!(sum_type(HullId::OrbitalStarbase, SlotType::Weapon), 64);
        assert_eq!(sum_type(HullId::OrbitalStarbase, SlotType::Shield), 64);
        assert_eq!(sum_type(HullId::UltraStation, SlotType::Weapon), 96);
        assert_eq!(sum_type(HullId::UltraStation, SlotType::Shield), 80);
        assert_eq!(sum_type(HullId::DeathStar, SlotType::Weapon), 128);
        assert_eq!(sum_type(HullId::DeathStar, SlotType::Shield), 100);

        let sb_spec = hull_spec(HullId::OrbitalStarbase);
        assert_eq!(sb_spec.base_armor, 500);
        assert_eq!(sb_spec.base_initiative, 14);
        assert_eq!(sb_spec.cost, Cost::new(600, 120, 80, 250));

        let tech = TechLevels::new(15, 16, 15, 15, 15, 15);
        let joat = race_preset(Prt::Joat);
        let isb_race = RaceConfig {
            lrts: [Lrt::Isb].into_iter().collect(),
            ..race_preset(Prt::Joat)
        };
        let empty_sb = ShipDesign {
            id: 100,
            name: "Bare SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![],
        };
        let armed_sb = ShipDesign {
            id: 101,
            name: "Armed SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::Blackjack,
                    count: 10,
                },
                SlotAssignment {
                    slot_index: 1,
                    component: ComponentId::JihadMissile,
                    count: 10,
                },
            ],
        };
        let armed_bb = ShipDesign {
            id: 102,
            name: "Armed BB".into(),
            hull: HullId::Battleship,
            slots: vec![
                SlotAssignment {
                    slot_index: 3,
                    component: ComponentId::Blackjack,
                    count: 4,
                },
                SlotAssignment {
                    slot_index: 4,
                    component: ComponentId::JihadMissile,
                    count: 4,
                },
            ],
        };

        let bare_sb_st = compute_design_stats_for_race(&empty_sb, &tech, &joat);
        let armed_sb_st = compute_design_stats_for_race(&armed_sb, &tech, &joat);
        let armed_sb_isb = compute_design_stats_for_race(&armed_sb, &tech, &isb_race);
        let armed_bb_st = compute_design_stats_for_race(&armed_bb, &tech, &joat);
        let bare_bb_st = compute_design_stats_for_race(
            &ShipDesign {
                slots: vec![],
                ..armed_bb
            },
            &tech,
            &joat,
        );

        // Starbase weapons get +1 range (even R0 -> R1 and R5 -> R6)
        assert_eq!(armed_sb_st.weapons[0].range, 1);
        assert_eq!(armed_sb_st.weapons[1].range, 6);
        assert_eq!(armed_bb_st.weapons[0].range, 0);
        assert_eq!(armed_bb_st.weapons[1].range, 5);

        // Starbase parts cost 50% of mobile ship parts (comparing 10 mounts vs 4 mounts scaled)
        let sb_part_res = armed_sb_st.cost.resources - bare_sb_st.cost.resources;
        let bb_part_res = armed_bb_st.cost.resources - bare_bb_st.cost.resources;
        assert!(
            sb_part_res * 4 <= bb_part_res * 10 / 2 + 5,
            "SB parts ({sb_part_res} for 10) should be ~50% of BB parts ({bb_part_res} for 4)"
        );

        // ISB discounts the entire starbase (hull + 50% parts) by another 20%
        assert_eq!(
            armed_sb_isb.cost.resources,
            (armed_sb_st.cost.resources * 80 + 50) / 100
        );
        assert_eq!(
            armed_sb_isb.cost.minerals.ironium,
            (armed_sb_st.cost.minerals.ironium * 80 + 50) / 100
        );

        // OrbitalFort (40R) and ISB SpaceDock (80R) match classic SSG costs, and same-hull orbital
        // upgrades credit 100% of retained hull & weapons instead of re-charging 25% of the starbase.
        let fort_spec = hull_spec(HullId::OrbitalFort);
        assert_eq!(fort_spec.cost, Cost::new(40, 12, 0, 17));
        let empty_sd = ShipDesign {
            id: 103,
            name: "Bare SD".into(),
            hull: HullId::SpaceDock,
            slots: vec![],
        };
        let tech_con4 = TechLevels::new(4, 4, 4, 4, 4, 4);
        assert_eq!(
            compute_design_stats_for_race(&empty_sd, &tech_con4, &isb_race)
                .cost
                .resources,
            80
        );
        assert_eq!(
            compute_design_stats_for_race(&empty_sd, &tech, &isb_race)
                .cost
                .resources,
            45
        );
        let mut armed_sb_with_driver = armed_sb.clone();
        armed_sb_with_driver.id = 104;
        armed_sb_with_driver.slots.push(SlotAssignment {
            slot_index: 10,
            component: ComponentId::MassDriver5,
            count: 1,
        });
        let same_hull_up =
            starbase_upgrade_cost_for_race(Some(&armed_sb), &armed_sb_with_driver, &tech, &joat);
        let driver_only_full = compute_design_stats_for_race(&armed_sb_with_driver, &tech, &joat)
            .cost
            .resources;
        assert!(
            same_hull_up.resources * 5 < driver_only_full,
            "Same-hull orbital add ({}) must be <20% of full starbase ({})",
            same_hull_up.resources,
            driver_only_full
        );
    }

    #[test]
    fn classic_starbase_pricing_upgrades_ar_caps_capacitors_and_cloaks() {
        let max_tech = TechLevels::new(26, 26, 26, 26, 26, 26);
        let base_tech = TechLevels::new(14, 14, 14, 14, 14, 14);
        let joat = race_preset(Prt::Joat);
        let isb_race = RaceConfig {
            lrts: [Lrt::Isb].into_iter().collect(),
            ..race_preset(Prt::Joat)
        };
        let mut ar_isb = race_preset(Prt::Ar);
        ar_isb.lrts.insert(Lrt::Isb);

        // 1. UltraStation & DeathStar halved costs + non-stacking ISB/AR -20%
        assert_eq!(
            hull_spec(HullId::UltraStation).cost,
            Cost::new(600, 120, 80, 300)
        );
        assert_eq!(
            hull_spec(HullId::DeathStar).cost,
            Cost::new(750, 120, 80, 350)
        );
        let bare_ultra = ShipDesign {
            id: 1,
            name: "Bare Ultra".into(),
            hull: HullId::UltraStation,
            slots: vec![],
        };
        let bare_ds = ShipDesign {
            id: 2,
            name: "Bare DS".into(),
            hull: HullId::DeathStar,
            slots: vec![],
        };
        assert_eq!(
            compute_design_stats_for_race(
                &bare_ultra,
                &TechLevels::new(12, 0, 0, 12, 0, 0),
                &isb_race
            )
            .cost,
            Cost::new(480, 96, 64, 240)
        );
        // AR + ISB does NOT double-discount (still -20% non-stacking)
        assert_eq!(
            compute_design_stats_for_race(&bare_ds, &TechLevels::new(17, 0, 0, 17, 0, 0), &ar_isb)
                .cost,
            Cost::new(600, 96, 64, 280)
        );

        // 2. Orbital parts (e.g. Stargate100To250 = 200R Tech Browser) are NOT double-halved on starbase!
        let bare_fort = ShipDesign {
            id: 3,
            name: "Bare Fort".into(),
            hull: HullId::OrbitalFort,
            slots: vec![],
        };
        let gate_fort = ShipDesign {
            id: 4,
            name: "Gate Fort".into(),
            hull: HullId::OrbitalFort,
            slots: vec![SlotAssignment {
                slot_index: 4,
                component: ComponentId::Stargate100To250,
                count: 1,
            }],
        };
        let tech5 = TechLevels::new(5, 5, 5, 5, 5, 5);
        let bare_c = compute_design_stats_for_race(&bare_fort, &tech5, &joat).cost;
        let gate_c = compute_design_stats_for_race(&gate_fort, &tech5, &joat).cost;
        assert_eq!(gate_c.resources - bare_c.resources, 200);

        // 3. Same-hull downgrade/strip or identical upgrade costs 0; cross-hull floors at 50%
        assert_eq!(
            starbase_upgrade_cost_for_race(Some(&gate_fort), &gate_fort, &tech5, &joat),
            Cost::zero()
        );
        assert_eq!(
            starbase_upgrade_cost_for_race(Some(&gate_fort), &bare_fort, &tech5, &joat),
            Cost::zero()
        );
        let cross_up =
            starbase_upgrade_cost_for_race(Some(&bare_ultra), &bare_fort, &max_tech, &joat);
        assert_eq!(cross_up.resources, bare_c.resources / 2);

        // 4. Non-AR SB has 0 ly intrinsic scanner; SS + ISB starbase cloaks stack
        let bare_sb = ShipDesign {
            id: 5,
            name: "Bare SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![],
        };
        let joat_sb_st = compute_design_stats_for_race(&bare_sb, &max_tech, &joat);
        assert_eq!(joat_sb_st.scanner_range, 0.0);
        assert!(!joat_sb_st.has_any_scanner);
        let mut ss_isb = race_preset(Prt::Ss);
        ss_isb.lrts.insert(Lrt::Isb);
        assert_eq!(
            compute_design_stats_for_race(&bare_sb, &max_tech, &ss_isb).cloak_pts,
            340
        );

        // 5. Multiplicative capacitors (Flux = 1.2^3 = 1.728, init_bonus = 0; cap 2.55) & SB jammer 0.75x
        let flux_ship = ShipDesign {
            id: 6,
            name: "Flux Ship".into(),
            hull: HullId::Cruiser,
            slots: vec![
                SlotAssignment {
                    slot_index: 0,
                    component: ComponentId::QuickJump5,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 5,
                    component: ComponentId::FluxCapacitor,
                    count: 2,
                },
                SlotAssignment {
                    slot_index: 6,
                    component: ComponentId::FluxCapacitor,
                    count: 1,
                },
            ],
        };
        let flux_st = compute_design_stats_for_race(&flux_ship, &base_tech, &race_preset(Prt::He));
        assert!((flux_st.capacitor_mult - 1.728).abs() < 0.005);
        assert_eq!(
            flux_st.base_initiative,
            hull_spec(HullId::Cruiser).base_initiative
        );

        let jam_sb = ShipDesign {
            id: 7,
            name: "Jam SB".into(),
            hull: HullId::OrbitalStarbase,
            slots: vec![SlotAssignment {
                slot_index: 8,
                component: ComponentId::Jammer20,
                count: 2,
            }],
        };
        // 2x Jammer20 = 1 - 0.8^2 = 0.36 raw; SB takes 0.75x -> 0.27
        let jam_st = compute_design_stats_for_race(&jam_sb, &max_tech, &joat);
        assert!((jam_st.jammer - 0.27).abs() < 0.005);

        // 6. AR habitat pop caps independent of hab + Energy/hab formula
        let mut ar_emp = Empire {
            id: 1,
            name: "AR".into(),
            race: RaceConfig {
                prt: Prt::Ar,
                colonists_per_res: 1000,
                ..RaceConfig::default()
            },
            ai_difficulty: Default::default(),
            ai_cheese: None,
            ai_wasm_bot_id: None,
            ai_wasm_lineage_id: None,
            ai_wasm_bot_name: None,
            tech: TechLevels::new(1, 0, 0, 17, 0, 0),
            designs: vec![
                bare_fort.clone(),
                bare_sb.clone(),
                bare_ultra.clone(),
                bare_ds.clone(),
            ],
            research_field: TechField::Energy,
            research_pct: 15,
            next_research: crate::state::NextResearchPolicy::SameField,
            research_invested: 0,
            research_progress: Default::default(),
            planet_intel: Default::default(),
            seen_designs: Default::default(),
            known_wormhole_links: Default::default(),
            unlocked_mt_parts: Default::default(),
        };
        let mut p_ar = Planet {
            id: 1,
            name: "Hab10".into(),
            x: 0.0,
            y: 0.0,
            env: Environment::new(15, 50, 50), // marginal hab ~40%
            original_env: Environment::new(15, 50, 50),
            concentrations: Minerals::new(50, 50, 50),
            mining_depletion_accum: Minerals::zero(),
            surface: Minerals::zero(),
            owner: Some(1),
            is_homeworld: false,
            is_orbital_colony: true,
            population: 25_000,
            mines: 0,
            factories: 0,
            defenses: 0,
            has_scanner: false,
            route_target: None,
            packet_dest: None,
            packet_warp: 0,
            starbase: Some(bare_fort.id),
            queue: vec![],
        };
        assert_eq!(planet_max_pop(&p_ar, &ar_emp), 250_000);
        p_ar.starbase = Some(bare_sb.id);
        assert_eq!(planet_max_pop(&p_ar, &ar_emp), 1_000_000);
        p_ar.starbase = Some(bare_ds.id);
        assert_eq!(planet_max_pop(&p_ar, &ar_emp), 3_000_000);
        ar_emp.race.lrts.insert(Lrt::Obrm);
        assert_eq!(planet_max_pop(&p_ar, &ar_emp), 3_300_000);
        // Ideal 100% hab, E=1, 25k pop, 1000 cpr => ceil(10 * sqrt(25)) = 50 res
        p_ar.env = Environment::new(50, 50, 50);
        assert_eq!(planet_gross_resources(&p_ar, &ar_emp), 50);
    }

    #[test]
    fn remote_mining_lrt_gating_obrm_normal_arm_parity() {
        let hulls = [
            HullId::MidgetMiner,
            HullId::MiniMiner,
            HullId::Miner,
            HullId::MaxiMiner,
            HullId::UltraMiner,
        ];
        let robots = [
            ComponentId::RoboMidgetMiner,
            ComponentId::RoboMiniMiner,
            ComponentId::RoboMiner,
            ComponentId::RoboMaxiMiner,
            ComponentId::RoboSuperMiner,
            ComponentId::RoboUltraMiner,
        ];

        // 1. Normal (neither ARM nor OBRM): MiniMiner + MaxiMiner hulls; RoboMini/Miner/Maxi/Super robots
        let mut normal = race_preset(Prt::Joat);
        normal.lrts.clear();
        assert_eq!(
            hulls
                .iter()
                .map(|&h| trait_req_satisfied(&hull_trait_req(h), &normal).is_ok())
                .collect::<Vec<_>>(),
            vec![false, true, false, true, false],
            "Normal hull gating mismatch"
        );
        assert_eq!(
            robots
                .iter()
                .map(|&c| trait_req_satisfied(&component_trait_req(c), &normal).is_ok())
                .collect::<Vec<_>>(),
            vec![false, true, true, true, true, false],
            "Normal robot gating mismatch"
        );

        // 2. ARM: all 5 mining hulls and all 6 mining robots unlocked
        let mut arm = normal.clone();
        arm.lrts.insert(Lrt::Arm);
        assert!(hulls
            .iter()
            .all(|&h| trait_req_satisfied(&hull_trait_req(h), &arm).is_ok()));
        assert!(robots
            .iter()
            .all(|&c| trait_req_satisfied(&component_trait_req(c), &arm).is_ok()));

        // 3. OBRM: only MiniMiner hull and RoboMiniMiner robot unlocked
        let mut obrm = normal.clone();
        obrm.lrts.insert(Lrt::Obrm);
        assert_eq!(
            hulls
                .iter()
                .map(|&h| trait_req_satisfied(&hull_trait_req(h), &obrm).is_ok())
                .collect::<Vec<_>>(),
            vec![false, true, false, false, false],
            "OBRM hull gating mismatch"
        );
        assert_eq!(
            robots
                .iter()
                .map(|&c| trait_req_satisfied(&component_trait_req(c), &obrm).is_ok())
                .collect::<Vec<_>>(),
            vec![false, true, false, false, false, false],
            "OBRM robot gating mismatch"
        );

        // 4. ARM + OBRM: OBRM wins, leaving only MiniMiner and RoboMiniMiner
        let mut both = arm.clone();
        both.lrts.insert(Lrt::Obrm);
        assert_eq!(
            hulls
                .iter()
                .map(|&h| trait_req_satisfied(&hull_trait_req(h), &both).is_ok())
                .collect::<Vec<_>>(),
            vec![false, true, false, false, false],
            "ARM+OBRM hull gating mismatch (OBRM must win)"
        );
        assert_eq!(
            robots
                .iter()
                .map(|&c| trait_req_satisfied(&component_trait_req(c), &both).is_ok())
                .collect::<Vec<_>>(),
            vec![false, true, false, false, false, false],
            "ARM+OBRM robot gating mismatch (OBRM must win)"
        );
    }
}
