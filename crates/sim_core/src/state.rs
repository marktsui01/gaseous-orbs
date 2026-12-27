use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type EmpireId = u32;
pub type TeamId = u8;
pub type PlanetId = u32;
pub type FleetId = u32;
pub type DesignId = u32;
pub type MinefieldId = u32;
pub type PacketId = u32;
pub type SalvageId = u32;
pub type WormholeId = u32;
pub type TraderId = u32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Salvage {
    pub id: SalvageId,
    pub x: f32,
    pub y: f32,
    pub minerals: Minerals,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum WormholeStability {
    #[default]
    RockSolid,
    Stable,
    MostlyStable,
    Average,
    SlightlyVolatile,
    Volatile,
}

impl WormholeStability {
    pub fn display_name(self) -> &'static str {
        match self {
            WormholeStability::RockSolid => "Rock Solid",
            WormholeStability::Stable => "Stable",
            WormholeStability::MostlyStable => "Mostly Stable",
            WormholeStability::Average => "Average",
            WormholeStability::SlightlyVolatile => "Slightly Volatile",
            WormholeStability::Volatile => "Volatile",
        }
    }

    pub fn degrade(self) -> Self {
        match self {
            WormholeStability::RockSolid => WormholeStability::Stable,
            WormholeStability::Stable => WormholeStability::MostlyStable,
            WormholeStability::MostlyStable => WormholeStability::Average,
            WormholeStability::Average => WormholeStability::SlightlyVolatile,
            WormholeStability::SlightlyVolatile => WormholeStability::Volatile,
            WormholeStability::Volatile => WormholeStability::Volatile,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wormhole {
    pub id: WormholeId,
    pub ax: f32,
    pub ay: f32,
    pub bx: f32,
    pub by: f32,
    pub stability: WormholeStability,
    #[serde(default)]
    pub age: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WormholeSide {
    A,
    B,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WormholeEndpointView {
    pub wormhole_id: WormholeId,
    pub side: WormholeSide,
    pub x: f32,
    pub y: f32,
    pub stability: WormholeStability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_y: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MysteryTrader {
    pub id: TraderId,
    pub x: f32,
    pub y: f32,
    pub dest_x: f32,
    pub dest_y: f32,
    pub warp: u8,
    pub min_minerals: u32,
    #[serde(default)]
    pub visited_empires: BTreeSet<EmpireId>,
}

/// Fog-of-war safe view of a Mystery Trader: hides which other empires traded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MysteryTraderView {
    pub id: TraderId,
    pub x: f32,
    pub y: f32,
    pub dest_x: f32,
    pub dest_y: f32,
    pub warp: u8,
    pub min_minerals: u32,
    #[serde(default)]
    pub you_traded: bool,
}

fn default_true() -> bool {
    true
}

fn default_one() -> u32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MineType {
    Standard,
    Heavy,
    SpeedTrap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Minefield {
    pub id: MinefieldId,
    pub owner: EmpireId,
    pub x: f32,
    pub y: f32,
    pub mine_type: MineType,
    pub mines: u64,
}

impl Minefield {
    pub fn radius(&self) -> f32 {
        (self.mines as f32).sqrt()
    }
}

/// Physical mineral quantities stored on planets, cargo holds, or spent in construction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Minerals {
    pub ironium: u32,
    pub boranium: u32,
    pub germanium: u32,
}

impl Minerals {
    pub const fn new(ironium: u32, boranium: u32, germanium: u32) -> Self {
        Self {
            ironium,
            boranium,
            germanium,
        }
    }

    pub const fn zero() -> Self {
        Self::new(0, 0, 0)
    }

    pub const fn total(self) -> u32 {
        self.ironium + self.boranium + self.germanium
    }

    pub const fn add(self, other: Self) -> Self {
        Self {
            ironium: self.ironium + other.ironium,
            boranium: self.boranium + other.boranium,
            germanium: self.germanium + other.germanium,
        }
    }

    pub const fn saturating_sub(self, other: Self) -> Self {
        Self {
            ironium: self.ironium.saturating_sub(other.ironium),
            boranium: self.boranium.saturating_sub(other.boranium),
            germanium: self.germanium.saturating_sub(other.germanium),
        }
    }

    pub const fn mul_scalar(self, k: u32) -> Self {
        Self {
            ironium: self.ironium * k,
            boranium: self.boranium * k,
            germanium: self.germanium * k,
        }
    }
}

/// Complete construction cost in annual Resources and physical I/B/G minerals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    pub resources: u32,
    pub minerals: Minerals,
}

impl Cost {
    pub const fn new(resources: u32, ironium: u32, boranium: u32, germanium: u32) -> Self {
        Self {
            resources,
            minerals: Minerals::new(ironium, boranium, germanium),
        }
    }

    pub const fn zero() -> Self {
        Self::new(0, 0, 0, 0)
    }

    pub const fn add(self, other: Self) -> Self {
        Self {
            resources: self.resources + other.resources,
            minerals: self.minerals.add(other.minerals),
        }
    }

    pub const fn mul_scalar(self, k: u32) -> Self {
        Self {
            resources: self.resources * k,
            minerals: self.minerals.mul_scalar(k),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TechField {
    Energy,
    Weapons,
    Propulsion,
    Construction,
    Electronics,
    Biotechnology,
}

impl TechField {
    pub const ALL: [TechField; 6] = [
        TechField::Energy,
        TechField::Weapons,
        TechField::Propulsion,
        TechField::Construction,
        TechField::Electronics,
        TechField::Biotechnology,
    ];
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechLevels {
    pub energy: u8,
    pub weapons: u8,
    pub propulsion: u8,
    pub construction: u8,
    pub electronics: u8,
    pub biotechnology: u8,
}

impl TechLevels {
    pub const fn new(
        energy: u8,
        weapons: u8,
        propulsion: u8,
        construction: u8,
        electronics: u8,
        biotechnology: u8,
    ) -> Self {
        Self {
            energy,
            weapons,
            propulsion,
            construction,
            electronics,
            biotechnology,
        }
    }

    pub const fn get(&self, field: TechField) -> u8 {
        match field {
            TechField::Energy => self.energy,
            TechField::Weapons => self.weapons,
            TechField::Propulsion => self.propulsion,
            TechField::Construction => self.construction,
            TechField::Electronics => self.electronics,
            TechField::Biotechnology => self.biotechnology,
        }
    }

    pub fn set(&mut self, field: TechField, val: u8) {
        let clamped = val.min(26);
        match field {
            TechField::Energy => self.energy = clamped,
            TechField::Weapons => self.weapons = clamped,
            TechField::Propulsion => self.propulsion = clamped,
            TechField::Construction => self.construction = clamped,
            TechField::Electronics => self.electronics = clamped,
            TechField::Biotechnology => self.biotechnology = clamped,
        }
    }

    pub const fn total(&self) -> u32 {
        self.energy as u32
            + self.weapons as u32
            + self.propulsion as u32
            + self.construction as u32
            + self.electronics as u32
            + self.biotechnology as u32
    }

    pub const fn meets(&self, req: &TechLevels) -> bool {
        self.energy >= req.energy
            && self.weapons >= req.weapons
            && self.propulsion >= req.propulsion
            && self.construction >= req.construction
            && self.electronics >= req.electronics
            && self.biotechnology >= req.biotechnology
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HullId {
    Scout,
    ColonyShip,
    MiniColonyShip,
    SmallFreighter,
    MediumFreighter,
    LargeFreighter,
    SuperFreighter,
    FuelTransport,
    Privateer,
    MidgetMiner,
    MiniMiner,
    Miner,
    MaxiMiner,
    UltraMiner,
    Frigate,
    Destroyer,
    Bomber,
    B17Bomber,
    B52Bomber,
    StealthBomber,
    Cruiser,
    BattleCruiser,
    Rogue,
    Galleon,
    MetaMorph,
    Battleship,
    Dreadnought,
    Nubian,
    SuperFuelXport,
    MiniMineLayer,
    SuperMineLayer,
    OrbitalFort,
    SpaceDock,
    OrbitalStarbase,
    UltraStation,
    DeathStar,
}

impl HullId {
    pub const ALL: [HullId; 36] = [
        HullId::Scout,
        HullId::ColonyShip,
        HullId::MiniColonyShip,
        HullId::SmallFreighter,
        HullId::MediumFreighter,
        HullId::LargeFreighter,
        HullId::SuperFreighter,
        HullId::FuelTransport,
        HullId::Privateer,
        HullId::MidgetMiner,
        HullId::MiniMiner,
        HullId::Miner,
        HullId::MaxiMiner,
        HullId::UltraMiner,
        HullId::Frigate,
        HullId::Destroyer,
        HullId::Bomber,
        HullId::B17Bomber,
        HullId::B52Bomber,
        HullId::StealthBomber,
        HullId::Cruiser,
        HullId::BattleCruiser,
        HullId::Rogue,
        HullId::Galleon,
        HullId::MetaMorph,
        HullId::Battleship,
        HullId::Dreadnought,
        HullId::Nubian,
        HullId::SuperFuelXport,
        HullId::MiniMineLayer,
        HullId::SuperMineLayer,
        HullId::OrbitalFort,
        HullId::SpaceDock,
        HullId::OrbitalStarbase,
        HullId::UltraStation,
        HullId::DeathStar,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ComponentId {
    // Engines
    QuickJump5,
    LongHump6,
    DaddyLongLegs7,
    AlphaDrive8,
    TransGalacticDrive,
    TransStar10,
    Interspace10,
    FuelMizer,
    RadiatingHydroRam,
    SubGalacticScoop,
    TransGalacticScoop,
    TransGalacticSuperScoop,
    TransGalacticMizerScoop,
    SettlersDelight,
    GalaxyScoop,
    // Beam weapons
    Laser,
    XRayLaser,
    YakimoraLightPhaser,
    PulsedSapper,
    MiniGun,
    PhaserBazooka,
    Blackjack,
    HeavyBlaster,
    MiniBlaster,
    ColloidalPhaser,
    Blunderbuss,
    PhasedSapper,
    MyopicDisruptor,
    StreamingPulverizer,
    AntiMatterPulverizer,
    Disruptor,
    SyncroSapper,
    MegaDisruptor,
    GatlingLaser,
    GatlingNeutrinoCannon,
    BigMuthaCannon,
    // Torpedoes / Missiles
    AlphaTorpedo,
    BetaTorpedo,
    DeltaTorpedo,
    EpsilonTorpedo,
    RhoTorpedo,
    UpsilonTorpedo,
    OmegaTorpedo,
    JihadMissile,
    JuggernautMissile,
    DoomsdayMissile,
    ArmageddonMissile,
    // Shields & Armor
    MoleSkinShield,
    CowHideShield,
    WolverineShield,
    BearNeutrinoBarrier,
    GorillaDelagator,
    ElephantHideFortress,
    CompletePhaseShield,
    ShadowShield,
    CrobySharmor,
    Tritanium,
    CarbonicArmor,
    Crobmnium,
    Strobnium,
    OrganicArmor,
    Kelarium,
    FieldedKelarium,
    Neutronium,
    DepletedNeutronium,
    Valanium,
    Superlatanium,
    // Electronics & Mechanical
    BattleComputer,
    SuperComputer,
    BattleNexus,
    EnergyCapacitor,
    FluxCapacitor,
    BeamDeflector,
    Jammer10,
    Jammer20,
    Jammer30,
    Jammer50,
    ManeuveringJet,
    Overthruster,
    BatScanner,
    RhinoScanner,
    PossumScanner,
    MoleScanner,
    GazelleScanner,
    EagleEyeScanner,
    FerretScanner,
    DolphinScanner,
    ElephantScanner,
    PeerlessScanner,
    ChameleonScanner,
    PickPocketScanner,
    RobberBaronScanner,
    StealthCloak,
    TransportCloak,
    SuperStealthCloak,
    UltraStealthCloak,
    TachyonDetector,
    MineDispenser40,
    MineDispenser50,
    MineDispenser80,
    MineDispenser130,
    HeavyDispenser50,
    HeavyDispenser110,
    HeavyDispenser200,
    SpeedTrap20,
    SpeedTrap30,
    SpeedTrap50,
    ColonyModule,
    OrbitalConstructionModule,
    CargoPod,
    SuperCargoPod,
    MultiCargoPod,
    FuelTank,
    SuperFuelTank,
    AntiMatterGenerator,
    RoboMidgetMiner,
    RoboMiniMiner,
    RoboMiner,
    RoboMaxiMiner,
    RoboSuperMiner,
    RoboUltraMiner,
    OrbitalAdjuster,
    Stargate100To250,
    StargateAnyTo300,
    Stargate150To600,
    Stargate300To500,
    StargateAnyTo800,
    Stargate100ToAny,
    StargateAnyToAny,
    MassDriver5,
    MassDriver6,
    SuperDriver7,
    SuperDriver8,
    SuperDriver9,
    UltraDriver10,
    UltraDriver11,
    UltraDriver12,
    UltraDriver13,
    LadyFingerBomb,
    BlackCatBomb,
    CherryBomb,
    LbuBomb,
    Lbu32Bomb,
    Lbu74Bomb,
    M70Bomb,
    M80Bomb,
    SmartBomb,
    NeutronBomb,
    EnrichedNeutronBomb,
    PeerlessBomb,
    AnnihilatorBomb,
    RetroBomb,
    HushABoom,
    // Mystery Trader exclusive components
    LangstonShell,
    EnigmaPulsar,
    AntiMatterTorpedo,
    AlienMiner,
    MegaPolyShell,
}

impl ComponentId {
    pub const ALL: [ComponentId; 158] = [
        ComponentId::QuickJump5,
        ComponentId::LongHump6,
        ComponentId::DaddyLongLegs7,
        ComponentId::AlphaDrive8,
        ComponentId::TransGalacticDrive,
        ComponentId::TransStar10,
        ComponentId::Interspace10,
        ComponentId::FuelMizer,
        ComponentId::RadiatingHydroRam,
        ComponentId::SubGalacticScoop,
        ComponentId::TransGalacticScoop,
        ComponentId::TransGalacticSuperScoop,
        ComponentId::TransGalacticMizerScoop,
        ComponentId::SettlersDelight,
        ComponentId::GalaxyScoop,
        ComponentId::Laser,
        ComponentId::XRayLaser,
        ComponentId::YakimoraLightPhaser,
        ComponentId::PulsedSapper,
        ComponentId::MiniGun,
        ComponentId::PhaserBazooka,
        ComponentId::Blackjack,
        ComponentId::HeavyBlaster,
        ComponentId::MiniBlaster,
        ComponentId::ColloidalPhaser,
        ComponentId::Blunderbuss,
        ComponentId::PhasedSapper,
        ComponentId::MyopicDisruptor,
        ComponentId::StreamingPulverizer,
        ComponentId::AntiMatterPulverizer,
        ComponentId::Disruptor,
        ComponentId::SyncroSapper,
        ComponentId::MegaDisruptor,
        ComponentId::GatlingLaser,
        ComponentId::GatlingNeutrinoCannon,
        ComponentId::BigMuthaCannon,
        ComponentId::AlphaTorpedo,
        ComponentId::BetaTorpedo,
        ComponentId::DeltaTorpedo,
        ComponentId::EpsilonTorpedo,
        ComponentId::RhoTorpedo,
        ComponentId::UpsilonTorpedo,
        ComponentId::OmegaTorpedo,
        ComponentId::JihadMissile,
        ComponentId::JuggernautMissile,
        ComponentId::DoomsdayMissile,
        ComponentId::ArmageddonMissile,
        ComponentId::MoleSkinShield,
        ComponentId::CowHideShield,
        ComponentId::WolverineShield,
        ComponentId::BearNeutrinoBarrier,
        ComponentId::GorillaDelagator,
        ComponentId::ElephantHideFortress,
        ComponentId::CompletePhaseShield,
        ComponentId::ShadowShield,
        ComponentId::CrobySharmor,
        ComponentId::Tritanium,
        ComponentId::CarbonicArmor,
        ComponentId::Crobmnium,
        ComponentId::Strobnium,
        ComponentId::OrganicArmor,
        ComponentId::Kelarium,
        ComponentId::FieldedKelarium,
        ComponentId::Neutronium,
        ComponentId::DepletedNeutronium,
        ComponentId::Valanium,
        ComponentId::Superlatanium,
        ComponentId::BattleComputer,
        ComponentId::SuperComputer,
        ComponentId::BattleNexus,
        ComponentId::EnergyCapacitor,
        ComponentId::FluxCapacitor,
        ComponentId::BeamDeflector,
        ComponentId::Jammer10,
        ComponentId::Jammer20,
        ComponentId::Jammer30,
        ComponentId::Jammer50,
        ComponentId::ManeuveringJet,
        ComponentId::Overthruster,
        ComponentId::BatScanner,
        ComponentId::RhinoScanner,
        ComponentId::PossumScanner,
        ComponentId::MoleScanner,
        ComponentId::GazelleScanner,
        ComponentId::EagleEyeScanner,
        ComponentId::FerretScanner,
        ComponentId::DolphinScanner,
        ComponentId::ElephantScanner,
        ComponentId::PeerlessScanner,
        ComponentId::ChameleonScanner,
        ComponentId::PickPocketScanner,
        ComponentId::RobberBaronScanner,
        ComponentId::StealthCloak,
        ComponentId::TransportCloak,
        ComponentId::SuperStealthCloak,
        ComponentId::UltraStealthCloak,
        ComponentId::TachyonDetector,
        ComponentId::MineDispenser40,
        ComponentId::MineDispenser50,
        ComponentId::MineDispenser80,
        ComponentId::MineDispenser130,
        ComponentId::HeavyDispenser50,
        ComponentId::HeavyDispenser110,
        ComponentId::HeavyDispenser200,
        ComponentId::SpeedTrap20,
        ComponentId::SpeedTrap30,
        ComponentId::SpeedTrap50,
        ComponentId::ColonyModule,
        ComponentId::OrbitalConstructionModule,
        ComponentId::CargoPod,
        ComponentId::SuperCargoPod,
        ComponentId::MultiCargoPod,
        ComponentId::FuelTank,
        ComponentId::SuperFuelTank,
        ComponentId::AntiMatterGenerator,
        ComponentId::RoboMidgetMiner,
        ComponentId::RoboMiniMiner,
        ComponentId::RoboMiner,
        ComponentId::RoboMaxiMiner,
        ComponentId::RoboSuperMiner,
        ComponentId::RoboUltraMiner,
        ComponentId::OrbitalAdjuster,
        ComponentId::Stargate100To250,
        ComponentId::StargateAnyTo300,
        ComponentId::Stargate150To600,
        ComponentId::Stargate300To500,
        ComponentId::StargateAnyTo800,
        ComponentId::Stargate100ToAny,
        ComponentId::StargateAnyToAny,
        ComponentId::MassDriver5,
        ComponentId::MassDriver6,
        ComponentId::SuperDriver7,
        ComponentId::SuperDriver8,
        ComponentId::SuperDriver9,
        ComponentId::UltraDriver10,
        ComponentId::UltraDriver11,
        ComponentId::UltraDriver12,
        ComponentId::UltraDriver13,
        ComponentId::LadyFingerBomb,
        ComponentId::BlackCatBomb,
        ComponentId::CherryBomb,
        ComponentId::LbuBomb,
        ComponentId::Lbu32Bomb,
        ComponentId::Lbu74Bomb,
        ComponentId::M70Bomb,
        ComponentId::M80Bomb,
        ComponentId::SmartBomb,
        ComponentId::NeutronBomb,
        ComponentId::EnrichedNeutronBomb,
        ComponentId::PeerlessBomb,
        ComponentId::AnnihilatorBomb,
        ComponentId::RetroBomb,
        ComponentId::HushABoom,
        ComponentId::LangstonShell,
        ComponentId::EnigmaPulsar,
        ComponentId::AntiMatterTorpedo,
        ComponentId::AlienMiner,
        ComponentId::MegaPolyShell,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlotType {
    Engine,
    Scanner,
    Shield,
    Armor,
    Weapon,
    Bomb,
    Mining,
    MineLayer,
    Electrical,
    Mechanical,
    Orbital,
    General,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotAssignment {
    pub slot_index: usize,
    pub component: ComponentId,
    pub count: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShipDesign {
    pub id: DesignId,
    pub name: String,
    pub hull: HullId,
    pub slots: Vec<SlotAssignment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeaponMountStats {
    pub component: ComponentId,
    pub name: String,
    pub count: u32,
    pub is_torpedo: bool,
    pub is_gatling: bool,
    #[serde(default)]
    pub is_sapper: bool,
    #[serde(default)]
    pub is_capital_missile: bool,
    pub range: u8,
    pub damage_per_shot: u32,
    pub base_accuracy: f32,
    pub initiative: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputedShipStats {
    pub mass: u32,
    pub cost: Cost,
    pub armor: u32,
    pub shields: u32,
    pub warp_speed: u8,
    /// Battle speed in quarters (`2..=10` representing `0.5..=2.5` squares/round; `0` for Starbases).
    pub battle_speed_quarters: u8,
    pub base_initiative: u8,
    pub weapons: Vec<WeaponMountStats>,
    pub computer_bonus: f32,
    pub capacitor_mult: f32,
    pub beam_deflector_mult: f32,
    pub jammer: f32,
    pub scanner_range: f32,
    #[serde(default)]
    pub pen_scanner_range: f32,
    #[serde(default)]
    pub has_any_scanner: bool,
    #[serde(default)]
    pub cloak_pts: u32,
    #[serde(default)]
    pub tachyon_detectors: u32,
    #[serde(default)]
    pub mine_layers: Vec<(MineType, u32)>,
    #[serde(default)]
    pub engine_count: u32,
    pub bomb_power: u32,
    #[serde(default)]
    pub bomb_installations: u32,
    #[serde(default)]
    pub bomb_smart_pop: u32,
    #[serde(default)]
    pub bomb_retro: u32,
    pub cargo_capacity: u32,
    #[serde(default)]
    pub fuel_capacity: u32,
    #[serde(default)]
    pub fuel_gen_per_year: u32,
    #[serde(default)]
    pub free_warp: u8,
    #[serde(default)]
    pub is_ramscoop: bool,
    #[serde(default)]
    pub is_radiating: bool,
    #[serde(default)]
    pub fuel_eff: [u16; 10],
    #[serde(default)]
    pub driver_warp: u8,
    #[serde(default)]
    pub mining_rate: u32,
    #[serde(default)]
    pub terraform_rate: u32,
    #[serde(default)]
    pub stargate_mass: u32,
    #[serde(default)]
    pub stargate_range: u32,
    #[serde(default)]
    pub steal_cargo: bool,
    #[serde(default)]
    pub steal_planet: bool,
    #[serde(default)]
    pub mine_detonate_immune: bool,
    #[serde(default)]
    pub has_orbital_construction: bool,
    pub can_colonize: bool,
    pub is_starbase: bool,
}

impl ComputedShipStats {
    pub fn battle_speed(&self) -> f32 {
        self.battle_speed_quarters as f32 * 0.25
    }

    pub fn max_weapon_range(&self) -> u8 {
        self.weapons.iter().map(|w| w.range).max().unwrap_or(0)
    }

    pub fn is_armed(&self) -> bool {
        !self.weapons.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BattleTactic {
    MaximizeDamage,
    Kite,
    MinimizeSelfDamage,
    Disengage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetPriority {
    ArmedShips,
    Starbases,
    BombersFreighters,
    CapitalShips,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattlePlan {
    pub primary: TargetPriority,
    pub secondary: TargetPriority,
    pub tactic: BattleTactic,
    pub disengage_round: u8,
    #[serde(default = "default_true")]
    pub allow_mine_sweep: bool,
}

impl Default for BattlePlan {
    fn default() -> Self {
        Self {
            primary: TargetPriority::ArmedShips,
            secondary: TargetPriority::Any,
            tactic: BattleTactic::MaximizeDamage,
            disengage_round: 4,
            allow_mine_sweep: true,
        }
    }
}

/// 3-axis planetary environment in classic Stars! 0..=100 ticks:
/// - grav: 0..=100 (0.12g .. 8.00g; 50 = 1.00g)
/// - temp: 0..=100 (-200 C .. +200 C; 50 = 0 C)
/// - rad:  0..=100 (0 mR .. 100 mR; 50 = 50 mR)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub grav: i16,
    pub temp: i16,
    pub rad: i16,
}

impl Default for Environment {
    fn default() -> Self {
        Self::new(50, 50, 50)
    }
}

impl Environment {
    pub const fn new(grav: i16, temp: i16, rad: i16) -> Self {
        Self { grav, temp, rad }
    }

    pub fn get(self, axis: usize) -> i16 {
        match axis {
            0 => self.grav,
            1 => self.temp,
            _ => self.rad,
        }
    }

    pub fn set(&mut self, axis: usize, val: i16) {
        let clamped = val.clamp(0, 100);
        match axis {
            0 => self.grav = clamped,
            1 => self.temp = clamped,
            _ => self.rad = clamped,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HabRange {
    pub min: i16,
    pub max: i16,
    pub immune: bool,
}

impl HabRange {
    pub const fn new(min: i16, max: i16) -> Self {
        Self {
            min,
            max,
            immune: false,
        }
    }

    pub const fn immune() -> Self {
        Self {
            min: 0,
            max: 100,
            immune: true,
        }
    }

    pub const fn center(self) -> i16 {
        if self.immune {
            50
        } else {
            (self.min + self.max) / 2
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Prt {
    He,
    Ss,
    Wm,
    Ca,
    Is,
    Sd,
    Pp,
    It,
    Ar,
    Joat,
}

impl Prt {
    pub const ALL: [Prt; 10] = [
        Prt::He,
        Prt::Ss,
        Prt::Wm,
        Prt::Ca,
        Prt::Is,
        Prt::Sd,
        Prt::Pp,
        Prt::It,
        Prt::Ar,
        Prt::Joat,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Lrt {
    Ife,
    Tt,
    Arm,
    Isb,
    Gr,
    Ur,
    Ma,
    Nrse,
    Ce,
    Obrm,
    Nas,
    Lsp,
    Bet,
    Rs,
}

impl Lrt {
    pub const ALL: [Lrt; 14] = [
        Lrt::Ife,
        Lrt::Tt,
        Lrt::Arm,
        Lrt::Isb,
        Lrt::Gr,
        Lrt::Ur,
        Lrt::Ma,
        Lrt::Nrse,
        Lrt::Ce,
        Lrt::Obrm,
        Lrt::Nas,
        Lrt::Lsp,
        Lrt::Bet,
        Lrt::Rs,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TechCostMod {
    Cheap,
    #[default]
    Normal,
    Expensive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LeftoverSpend {
    #[default]
    SurfaceMinerals,
    Mines,
    Factories,
    Defenses,
    MineralConcentration,
}

fn default_race_name() -> String {
    "Humanoid".to_string()
}
fn default_growth_rate() -> u8 {
    15
}
fn default_col_res() -> u32 {
    1000
}
fn default_ten() -> u32 {
    10
}
fn default_five() -> u32 {
    5
}
fn default_tech_costs() -> BTreeMap<TechField, TechCostMod> {
    TechField::ALL
        .into_iter()
        .map(|f| (f, TechCostMod::Normal))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RaceConfig {
    #[serde(default = "default_race_name")]
    pub name: String,
    pub prt: Prt,
    #[serde(default)]
    pub lrts: BTreeSet<Lrt>,
    pub grav: HabRange,
    pub temp: HabRange,
    pub rad: HabRange,
    /// Base maximum annual population growth % (1..=20; doubled to 2..=40 for HE).
    #[serde(default = "default_growth_rate")]
    pub growth_rate: u8,
    /// Colonists required to produce 1 annual Resource (default 1000).
    #[serde(default = "default_col_res")]
    pub colonists_per_res: u32,
    /// Resources produced per 10 operated factories (default 10).
    #[serde(default = "default_ten")]
    pub factory_output: u32,
    /// Resources to build 1 factory (default 10).
    #[serde(default = "default_ten")]
    pub factory_cost: u32,
    /// Factories operable per 10,000 colonists (default 10).
    #[serde(default = "default_ten")]
    pub factory_operable: u32,
    /// If true, factories cost 3 kT Germanium instead of 4 kT.
    #[serde(default)]
    pub factory_less_germ: bool,
    /// Max kT extracted per 10 operated mines at 100% concentration (default 10).
    #[serde(default = "default_ten")]
    pub mine_output: u32,
    /// Resources to build 1 mine (default 5).
    #[serde(default = "default_five")]
    pub mine_cost: u32,
    /// Mines operable per 10,000 colonists (default 10).
    #[serde(default = "default_ten")]
    pub mine_operable: u32,
    #[serde(default = "default_tech_costs")]
    pub tech_costs: BTreeMap<TechField, TechCostMod>,
    #[serde(default)]
    pub expensive_starts_at_3: bool,
    #[serde(default)]
    pub leftover_spend: LeftoverSpend,
}

impl Default for RaceConfig {
    fn default() -> Self {
        let mut tech_costs = BTreeMap::new();
        for f in TechField::ALL {
            tech_costs.insert(f, TechCostMod::Normal);
        }
        Self {
            name: "Humanoid".to_string(),
            prt: Prt::Joat,
            lrts: BTreeSet::new(),
            grav: HabRange::new(15, 85),
            temp: HabRange::new(15, 85),
            rad: HabRange::new(15, 85),
            growth_rate: 15,
            colonists_per_res: 1000,
            factory_output: 10,
            factory_cost: 10,
            factory_operable: 10,
            factory_less_germ: false,
            mine_output: 10,
            mine_cost: 5,
            mine_operable: 10,
            tech_costs,
            expensive_starts_at_3: false,
            leftover_spend: LeftoverSpend::SurfaceMinerals,
        }
    }
}

impl RaceConfig {
    pub fn has_lrt(&self, lrt: Lrt) -> bool {
        self.lrts.contains(&lrt)
    }

    pub fn hab_range(&self, axis: usize) -> HabRange {
        match axis {
            0 => self.grav,
            1 => self.temp,
            _ => self.rad,
        }
    }

    pub fn ideal_env(&self) -> Environment {
        Environment::new(self.grav.center(), self.temp.center(), self.rad.center())
    }

    pub fn tech_cost_mod(&self, field: TechField) -> TechCostMod {
        self.tech_costs
            .get(&field)
            .copied()
            .unwrap_or(TechCostMod::Normal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueItemKind {
    Mine,
    Factory,
    Defense,
    Scanner,
    Terraform,
    MineralAlchemy,
    PacketIronium,
    PacketBoranium,
    PacketGermanium,
    PacketMixed,
    Ship(DesignId),
    Starbase(DesignId),
    AutoMine,
    AutoFactory,
    AutoDefense,
    AutoTerraform,
    AutoPacketIronium,
    AutoPacketBoranium,
    AutoPacketGermanium,
    AutoPacketMixed,
}

impl QueueItemKind {
    pub const fn is_auto(self) -> bool {
        matches!(
            self,
            Self::AutoMine
                | Self::AutoFactory
                | Self::AutoDefense
                | Self::AutoTerraform
                | Self::AutoPacketIronium
                | Self::AutoPacketBoranium
                | Self::AutoPacketGermanium
                | Self::AutoPacketMixed
        )
    }

    pub const fn is_packet(self) -> bool {
        matches!(
            self,
            Self::PacketIronium
                | Self::PacketBoranium
                | Self::PacketGermanium
                | Self::PacketMixed
                | Self::AutoPacketIronium
                | Self::AutoPacketBoranium
                | Self::AutoPacketGermanium
                | Self::AutoPacketMixed
        )
    }

    pub const fn auto_base_kind(self) -> Option<Self> {
        match self {
            Self::AutoMine => Some(Self::Mine),
            Self::AutoFactory => Some(Self::Factory),
            Self::AutoDefense => Some(Self::Defense),
            Self::AutoTerraform => Some(Self::Terraform),
            Self::AutoPacketIronium => Some(Self::PacketIronium),
            Self::AutoPacketBoranium => Some(Self::PacketBoranium),
            Self::AutoPacketGermanium => Some(Self::PacketGermanium),
            Self::AutoPacketMixed => Some(Self::PacketMixed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildQueueItem {
    pub kind: QueueItemKind,
    pub count: u32,
    #[serde(default)]
    pub partial_paid: Cost,
}

impl BuildQueueItem {
    pub const fn new(kind: QueueItemKind, count: u32) -> Self {
        Self {
            kind,
            count,
            partial_paid: Cost::zero(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Planet {
    pub id: PlanetId,
    pub name: String,
    pub x: f32,
    pub y: f32,
    /// Underground concentrations (`1..=120`).
    pub concentrations: Minerals,
    pub surface: Minerals,
    /// Current (possibly terraformed) 3-axis environment (`0..=100` per axis).
    #[serde(default)]
    pub env: Environment,
    /// Birth 3-axis environment before any terraforming.
    #[serde(default)]
    pub original_env: Environment,
    /// Homeworlds mine with a classic 30% minimum effective mineral concentration floor.
    #[serde(default)]
    pub is_homeworld: bool,
    /// True when inhabited by an Alternate Reality (AR) empire living on its orbital starbase.
    #[serde(default)]
    pub is_orbital_colony: bool,
    pub owner: Option<EmpireId>,
    pub population: u32,
    pub mines: u32,
    pub factories: u32,
    #[serde(default)]
    pub defenses: u32,
    #[serde(default)]
    pub has_scanner: bool,
    /// Accumulated mine-years toward the next `-1%` concentration drop (`12,500 / conc`,
    /// floor `30%` on Homeworlds, `1%` on colonies).
    #[serde(default)]
    pub mining_depletion_accum: Minerals,
    pub starbase: Option<DesignId>,
    #[serde(default)]
    pub route_target: Option<PlanetId>,
    #[serde(default)]
    pub packet_dest: Option<PlanetId>,
    #[serde(default)]
    pub packet_warp: u8,
    pub queue: Vec<BuildQueueItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CargoAction {
    #[default]
    NoAction,
    UnloadAll,
    LoadAll,
    UnloadAmount(u32),
    LoadAmount(u32),
    SetAmountTo(u32),
    SetWaypointTo(u32),
    FillPct(u8),
    WaitForPct(u8),
    LoadOptimal,
    LoadDunnage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TransportOrder {
    pub ironium: CargoAction,
    pub boranium: CargoAction,
    pub germanium: CargoAction,
    pub colonists: CargoAction,
    pub fuel: CargoAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaypointTask {
    None,
    Hold,
    Colonize,
    Bombard,
    Scrap,
    LayMines {
        pct: u8,
    },
    LoadMinerals(Minerals),
    UnloadAll,
    CargoTransfer {
        ironium: i32,
        boranium: i32,
        germanium: i32,
        colonists: i32,
    },
    Transport(TransportOrder),
    Patrol {
        radius: u32,
        warp: u8,
    },
    Route,
    RemoteMine,
    Stargate {
        dest_planet_id: PlanetId,
    },
    StealCargo,
    Wormhole,
    InterceptTrader {
        trader_id: TraderId,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waypoint {
    pub x: f32,
    pub y: f32,
    pub planet_id: Option<PlanetId>,
    #[serde(default)]
    pub target_fleet_id: Option<FleetId>,
    pub warp: u8,
    pub task: WaypointTask,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FleetOp {
    Merge {
        source_fleet_id: FleetId,
        target_fleet_id: FleetId,
    },
    Split {
        source_fleet_id: FleetId,
        ships: BTreeMap<DesignId, u32>,
        #[serde(default)]
        cargo_colonists: u32,
        #[serde(default)]
        cargo_minerals: Minerals,
        #[serde(default)]
        new_name: Option<String>,
    },
    TransferCargo {
        fleet_id: FleetId,
        planet_id: PlanetId,
        ironium: i32,
        boranium: i32,
        germanium: i32,
        colonists: i32,
    },
    TransferFuel {
        source_fleet_id: FleetId,
        target_fleet_id: FleetId,
        amount: u32,
    },
    TransferSalvage {
        fleet_id: FleetId,
        salvage_id: SalvageId,
        ironium: i32,
        boranium: i32,
        germanium: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MineralPacket {
    pub id: PacketId,
    pub owner: EmpireId,
    pub x: f32,
    pub y: f32,
    pub dest_planet_id: PlanetId,
    pub warp: u8,
    pub safe_warp: u8,
    pub minerals: Minerals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum NextResearchPolicy {
    #[default]
    SameField,
    LowestField,
    Field(TechField),
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct FleetMotion {
    pub dx: f32,
    pub dy: f32,
    pub warp: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fleet {
    pub id: FleetId,
    pub name: String,
    pub owner: EmpireId,
    pub x: f32,
    pub y: f32,
    pub ships: BTreeMap<DesignId, u32>,
    /// Accumulated hull damage carried per design across battles (repaired at starbases/owned worlds).
    pub armor_damage: BTreeMap<DesignId, u32>,
    pub cargo_colonists: u32,
    pub cargo_minerals: Minerals,
    #[serde(default)]
    pub fuel: u32,
    #[serde(default)]
    pub repeat_orders: bool,
    pub battle_plan: BattlePlan,
    pub waypoints: Vec<Waypoint>,
}

impl Fleet {
    pub fn total_ships(&self) -> u32 {
        self.ships.values().sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanetIntel {
    pub planet_id: PlanetId,
    pub last_seen_year: u32,
    pub owner: Option<EmpireId>,
    #[serde(default)]
    pub env: Option<Environment>,
    #[serde(default)]
    pub original_env: Option<Environment>,
    pub concentrations: Option<Minerals>,
    pub surface: Option<Minerals>,
    pub estimated_pop: Option<u32>,
    pub has_starbase: bool,
    #[serde(default)]
    pub is_orbital_colony: bool,
    #[serde(default)]
    pub defenses: Option<u32>,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum AiDifficulty {
    Passive,
    Easy,
    #[default]
    Standard,
    Hard,
    Expert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AiCheeseStrategy {
    FrigateRush,
    EcoTurtle,
    PacketSpam,
    MineWall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empire {
    pub id: EmpireId,
    pub name: String,
    #[serde(default)]
    pub race: RaceConfig,
    #[serde(default)]
    pub ai_difficulty: AiDifficulty,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_cheese: Option<AiCheeseStrategy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_wasm_bot_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_wasm_lineage_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_wasm_bot_name: Option<String>,
    pub tech: TechLevels,
    pub research_field: TechField,
    pub research_pct: u8,
    pub research_invested: u32,
    #[serde(default)]
    pub research_progress: BTreeMap<TechField, u32>,
    #[serde(default)]
    pub next_research: NextResearchPolicy,
    pub designs: Vec<ShipDesign>,
    pub planet_intel: BTreeMap<PlanetId, PlanetIntel>,
    pub seen_designs: BTreeMap<String, ShipDesign>,
    #[serde(default)]
    pub known_wormhole_links: BTreeSet<WormholeId>,
    #[serde(default)]
    pub unlocked_mt_parts: BTreeSet<ComponentId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TurnEventCategory {
    Info,
    Battle,
    Warning,
    Success,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TurnEventTarget {
    Tech,
    Planet(PlanetId),
    Fleet(FleetId),
    Coords { x: f32, y: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BattleSummaryKind {
    BothDisengaged,
    SelfDisengaged,
    EnemyDisengaged,
    NoShots,
    Resolved {
        winner_empire: Option<EmpireId>,
        my_ships_lost: u32,
        my_kt_lost: u32,
        enemy_ships_lost: u32,
        enemy_kt_lost: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColonizeFailureReason {
    NotInOrbit,
    OccupiedByEmpire(EmpireId),
    AlreadyOwned,
    InsufficientColonists,
    ArRequiresOrbitalModule,
    NoColonyShip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BombardFailureReason {
    NotInOrbit,
    OwnPlanet,
    TeammatePlanet,
    StarbaseBlocks,
    OrbitalColonyImmune,
    NoBombs,
    Uninhabited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteMineFailureReason {
    NotInOrbit,
    Colonized,
    NoRoboMiners,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MineLayFailureReason {
    NoMinelayers,
    EmpireLimitReached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StargateFailureReason {
    HeBarred,
    TeammateColonistsBarred,
    MissingGate,
    RangeExceeded {
        dest_planet_id: PlanetId,
        dist: u32,
        safe_range: u32,
    },
    CrushedByOverload {
        dest_planet_id: PlanetId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CargoOrderKind {
    Load,
    Unload,
    Transfer,
    Transport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CargoOrderFailure {
    NotInOrbit { kind: CargoOrderKind },
    ForeignLoadBlocked,
    TeammateColonistDropBlocked,
    ArSurfaceColonists,
    OrbitalColonyInvasionBlocked,
    StarbaseBlocksInvasion,
    ArmedOrbitersBlockInvasion,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TurnEvent {
    PlanetSurveyed {
        planet_id: PlanetId,
        hab: i32,
        hab_after_terra: i32,
        concentrations: Minerals,
        owner: Option<EmpireId>,
    },
    MinefieldHitOwnFleet {
        fleet_id: FleetId,
        mine_type: MineType,
        x: f32,
        y: f32,
        ships_lost: u32,
    },
    MinefieldStruckEnemy {
        mine_type: MineType,
        x: f32,
        y: f32,
        ships_lost: u32,
    },
    PacketCaught {
        planet_id: PlanetId,
        minerals: Minerals,
    },
    PacketStruckOwnPlanet {
        planet_id: PlanetId,
        warp: u8,
        pop_lost: u32,
        defenses_lost: u32,
        salvaged: Minerals,
    },
    PacketStruckEnemyPlanet {
        planet_id: PlanetId,
        pop_lost: u32,
        defenses_lost: u32,
        wiped: bool,
    },
    PatrolScrambled {
        fleet_id: FleetId,
        target_fleet_id: FleetId,
        dist: u32,
    },
    InterceptLostTarget {
        fleet_id: FleetId,
        target_fleet_id: FleetId,
    },
    StargateJumped {
        fleet_id: FleetId,
        dest_planet_id: PlanetId,
        dist: u32,
        ship_losses: u32,
    },
    StargateFailed {
        fleet_id: FleetId,
        origin_planet_id: Option<PlanetId>,
        reason: StargateFailureReason,
    },
    CheapEngineStalled {
        fleet_id: FleetId,
    },
    OutOfFuel {
        fleet_id: FleetId,
        free_warp: u8,
    },
    RadiationKilledColonists {
        fleet_id: FleetId,
        deaths: u32,
    },
    OrbitalColonyCollapsed {
        planet_id: PlanetId,
    },
    BattleSummary {
        planet_id: Option<PlanetId>,
        x: f32,
        y: f32,
        replay_index: usize,
        summary: BattleSummaryKind,
    },
    FleetScrappedAtPlanet {
        fleet_id: FleetId,
        planet_id: PlanetId,
        recycled: Minerals,
        bonus_resources: u32,
    },
    FleetScrappedInSpace {
        fleet_id: FleetId,
        x: f32,
        y: f32,
        salvaged: Minerals,
    },
    ArSurfaceTroopsPerished {
        fleet_id: Option<FleetId>,
        planet_id: PlanetId,
        troops: u32,
    },
    TeammateColonistDropBlocked {
        fleet_id: FleetId,
        planet_id: PlanetId,
        kept_colonists: Option<u32>,
    },
    InvasionBlocked {
        fleet_id: FleetId,
        planet_id: PlanetId,
        by_starbase: bool,
    },
    ForeignCargoLoadBlocked {
        fleet_id: FleetId,
        planet_id: PlanetId,
    },
    UninhabitedColonistLoadBlocked {
        fleet_id: FleetId,
        planet_id: PlanetId,
    },
    CargoOrderFailed {
        fleet_id: FleetId,
        planet_id: Option<PlanetId>,
        failure: CargoOrderFailure,
    },
    RemoteMineFailed {
        fleet_id: FleetId,
        planet_id: Option<PlanetId>,
        reason: RemoteMineFailureReason,
    },
    RemoteMineArrived {
        fleet_id: FleetId,
        planet_id: PlanetId,
    },
    RemoteMined {
        fleet_id: Option<FleetId>,
        fleet_count: u32,
        planet_id: PlanetId,
        extracted: Minerals,
    },
    ColonizeFailed {
        fleet_id: FleetId,
        planet_id: Option<PlanetId>,
        reason: ColonizeFailureReason,
    },
    Colonized {
        planet_id: PlanetId,
        is_orbital: bool,
        colonists: u32,
        recycled: Minerals,
    },
    BombardFailed {
        fleet_id: FleetId,
        planet_id: Option<PlanetId>,
        reason: BombardFailureReason,
    },
    BombardedEnemy {
        planet_id: PlanetId,
        pop_lost: u32,
        mines_lost: u32,
        factories_lost: u32,
        defenses_lost: u32,
        defense_cov_pct: u8,
    },
    PlanetBombarded {
        planet_id: PlanetId,
        pop_lost: u32,
        mines_lost: u32,
        factories_lost: u32,
        defenses_lost: u32,
    },
    StealCargoMissingScanner {
        fleet_id: FleetId,
    },
    StoleCargo {
        fleet_id: FleetId,
        planet_id: PlanetId,
        stolen: Minerals,
    },
    StealthRaidersStoleCargo {
        planet_id: PlanetId,
    },
    GroundInvasionCaptured {
        planet_id: PlanetId,
        troops_sent: u32,
        defenders_before: u32,
        defense_cov_pct: u8,
        survivors: u32,
        remaining_defenses: u32,
    },
    PlanetFellToInvasion {
        planet_id: PlanetId,
        attacker_empire: EmpireId,
        troops_sent: u32,
        defenders_before: u32,
        defense_cov_pct: u8,
        enemy_survivors: u32,
    },
    GroundInvasionRepelled {
        planet_id: PlanetId,
        troops_sent: u32,
        defenders_killed: u32,
        defenders_before: u32,
        defense_cov_pct: u8,
        defenders_remaining: u32,
    },
    PlanetRepelledInvasion {
        planet_id: PlanetId,
        attacker_empire: EmpireId,
        troops_sent: u32,
        defense_cov_pct: u8,
        defenders_survived: u32,
        defenders_before: u32,
    },
    ColonyPerishedHostileEnv {
        planet_id: PlanetId,
        hab: i32,
    },
    ScannerCompleted {
        planet_id: PlanetId,
    },
    StarbaseCompleted {
        planet_id: PlanetId,
        design_id: DesignId,
        is_upgrade: bool,
    },
    ResearchComplete {
        field: TechField,
        level: u8,
    },
    MineLayFailed {
        fleet_id: FleetId,
        reason: MineLayFailureReason,
    },
    MinefieldDetonationHitOwnFleet {
        fleet_id: FleetId,
        ships_lost: u32,
    },
    MinefieldDetonated {
        x: f32,
        y: f32,
        fleets_struck: u32,
    },
    MinefieldSweptByUs {
        mine_type: MineType,
        x: f32,
        y: f32,
        swept: u64,
        remaining: u64,
    },
    MinefieldSweptByEnemy {
        mine_type: MineType,
        x: f32,
        y: f32,
        swept: u64,
        remaining: u64,
    },
    SalvageLoaded {
        fleet_id: FleetId,
        x: f32,
        y: f32,
        minerals: Minerals,
    },
    WormholeJump {
        fleet_id: FleetId,
        from_x: f32,
        from_y: f32,
        to_x: f32,
        to_y: f32,
    },
    WormholeCollapsed {
        x: f32,
        y: f32,
    },
    MysteryTraderArrived {
        trader_id: TraderId,
        x: f32,
        y: f32,
        dest_x: f32,
        dest_y: f32,
        warp: u8,
        min_minerals: u32,
    },
    MysteryTraderTrade {
        fleet_name: String,
        minerals_given: u32,
        unlocked_part: Option<ComponentId>,
        tech_boosts: Vec<(TechField, u8)>,
    },
    MysteryTraderDeparted {
        trader_id: TraderId,
    },
    WasmBotNotice {
        empire_name: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnLogEntry {
    pub year: u32,
    pub event: TurnEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderedTurnLogEntry {
    pub year: u32,
    pub event: TurnEvent,
    pub category: TurnEventCategory,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TurnEventTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniverseState {
    pub year: u32,
    pub seed: u64,
    pub width: f32,
    pub height: f32,
    pub planets: Vec<Planet>,
    pub fleets: BTreeMap<FleetId, Fleet>,
    pub empires: BTreeMap<EmpireId, Empire>,
    pub teams: BTreeMap<EmpireId, TeamId>,
    pub next_fleet_id: FleetId,
    pub next_design_id: DesignId,
    #[serde(default)]
    pub minefields: BTreeMap<MinefieldId, Minefield>,
    #[serde(default = "default_one")]
    pub next_minefield_id: MinefieldId,
    #[serde(default)]
    pub packets: BTreeMap<PacketId, MineralPacket>,
    #[serde(default = "default_one")]
    pub next_packet_id: PacketId,
    #[serde(default)]
    pub salvage: BTreeMap<SalvageId, Salvage>,
    #[serde(default = "default_one")]
    pub next_salvage_id: SalvageId,
    #[serde(default)]
    pub enable_wormholes: bool,
    #[serde(default)]
    pub wormholes: BTreeMap<WormholeId, Wormhole>,
    #[serde(default = "default_one")]
    pub next_wormhole_id: WormholeId,
    #[serde(default)]
    pub enable_mystery_trader: bool,
    #[serde(default)]
    pub mystery_traders: BTreeMap<TraderId, MysteryTrader>,
    #[serde(default = "default_one")]
    pub next_trader_id: TraderId,
    pub replays: Vec<BattleReplay>,
    pub turn_logs: BTreeMap<EmpireId, Vec<TurnEvent>>,
    #[serde(default)]
    pub log_history: BTreeMap<EmpireId, Vec<TurnLogEntry>>,
    #[serde(default)]
    pub retired_fleets: BTreeMap<FleetId, String>,
    #[serde(default)]
    pub turn_mine_contacts: BTreeMap<EmpireId, BTreeSet<FleetId>>,
    #[serde(default)]
    pub fleet_motion: BTreeMap<FleetId, FleetMotion>,
    #[serde(default = "default_true")]
    pub public_scores: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wasm_bot_states: BTreeMap<EmpireId, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmpireTurnStats {
    pub empire_id: EmpireId,
    pub planets: u32,
    pub starbases: u32,
    pub population: u64,
    pub annual_resources: u32,
    pub annual_mining_kt: u32,
    pub tech_levels: u32,
    pub unarmed_ships: u32,
    pub escort_ships: u32,
    pub capital_ships: u32,
    pub fleet_kt: u32,
    pub score: u32,
}

pub const MAX_PLANET_QUEUE_ITEMS: usize = 64;
pub const MAX_FLEET_WAYPOINTS: usize = 64;
pub const MAX_ORDER_FLEET_OPS: usize = 512;
pub const MAX_ORDER_NEW_DESIGNS: usize = 32;
pub const MAX_ORDER_DELETE_DESIGNS: usize = 64;
pub const MAX_ORDER_PLANET_ENTRIES: usize = 512;
pub const MAX_ORDER_FLEET_ENTRIES: usize = 2048;
pub const MAX_ORDER_DETONATE_MINEFIELDS: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EmpireOrders {
    pub research_field: Option<TechField>,
    pub research_pct: Option<u8>,
    #[serde(default)]
    pub next_research: Option<NextResearchPolicy>,
    #[serde(default)]
    pub planet_queues: BTreeMap<PlanetId, Vec<BuildQueueItem>>,
    #[serde(default)]
    pub fleet_waypoints: BTreeMap<FleetId, Vec<Waypoint>>,
    #[serde(default)]
    pub fleet_battle_plans: BTreeMap<FleetId, BattlePlan>,
    #[serde(default)]
    pub fleet_repeat_orders: BTreeMap<FleetId, bool>,
    #[serde(default)]
    pub fleet_ops: Vec<FleetOp>,
    #[serde(default)]
    pub fleet_renames: BTreeMap<FleetId, String>,
    #[serde(default)]
    pub planet_routes: BTreeMap<PlanetId, Option<PlanetId>>,
    #[serde(default)]
    pub planet_packet_orders: BTreeMap<PlanetId, (Option<PlanetId>, u8)>,
    #[serde(default)]
    pub new_designs: Vec<ShipDesign>,
    #[serde(default)]
    pub delete_designs: Vec<DesignId>,
    #[serde(default)]
    pub detonate_minefields: BTreeSet<MinefieldId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanetReportView {
    pub id: PlanetId,
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub intel: Option<PlanetIntel>,
    pub in_scanner_range: bool,
    pub hab_now: Option<i32>,
    pub hab_after_terraform: Option<i32>,
    pub terraformed_env: Option<Environment>,
    #[serde(default)]
    pub max_pop: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScannedFleet {
    pub id: FleetId,
    pub owner: EmpireId,
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub total_ships: u32,
    pub ships_by_design: Vec<(ShipDesign, u32)>,
    pub estimated_mass: u32,
    #[serde(default)]
    pub warp: u8,
    #[serde(default)]
    pub heading_dx: f32,
    #[serde(default)]
    pub heading_dy: f32,
}

/// Fog-of-war filtered snapshot seen by human clients and Commander AI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerView {
    pub year: u32,
    pub width: f32,
    pub height: f32,
    pub empire: Empire,
    pub teams: BTreeMap<EmpireId, TeamId>,
    pub ally_stargates: BTreeMap<PlanetId, (u32, u32)>,
    pub owned_planets: Vec<Planet>,
    pub planet_reports: Vec<PlanetReportView>,
    pub owned_fleets: Vec<Fleet>,
    pub scanned_fleets: Vec<ScannedFleet>,
    #[serde(default)]
    pub visible_minefields: Vec<Minefield>,
    #[serde(default)]
    pub visible_packets: Vec<MineralPacket>,
    #[serde(default)]
    pub visible_salvage: Vec<Salvage>,
    #[serde(default)]
    pub enable_wormholes: bool,
    #[serde(default)]
    pub visible_wormholes: Vec<WormholeEndpointView>,
    #[serde(default)]
    pub enable_mystery_trader: bool,
    #[serde(default)]
    pub mystery_traders: Vec<MysteryTraderView>,
    pub recent_replays: Vec<BattleReplay>,
    pub turn_log: Vec<RenderedTurnLogEntry>,
    #[serde(default)]
    pub log_history: Vec<RenderedTurnLogEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StackSnapshot {
    pub stack_id: u32,
    pub empire_id: EmpireId,
    pub design: ShipDesign,
    pub count: u32,
    pub start_x: u8,
    pub start_y: u8,
    pub max_shields: u32,
    pub max_armor: u32,
    pub battle_speed: f32,
    #[serde(default)]
    pub shields_per_ship: u32,
    #[serde(default)]
    pub has_shield_regen: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BattleEvent {
    RoundStart {
        round: u8,
    },
    Move {
        stack_id: u32,
        to_x: u8,
        to_y: u8,
    },
    FireBeam {
        attacker: u32,
        target: u32,
        weapon_name: String,
        shield_dmg: u32,
        armor_dmg: u32,
        kills: u32,
    },
    FireTorpedo {
        attacker: u32,
        target: u32,
        weapon_name: String,
        shots: u32,
        hits: u32,
        shield_dmg: u32,
        armor_dmg: u32,
        kills: u32,
    },
    Disengage {
        stack_id: u32,
    },
    BattleEnd {
        winner_empire: Option<EmpireId>,
        salvage: Minerals,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BattleReplay {
    pub year: u32,
    pub location_x: f32,
    pub location_y: f32,
    pub planet_name: Option<String>,
    pub participants: Vec<EmpireId>,
    pub initial_stacks: Vec<StackSnapshot>,
    pub events: Vec<BattleEvent>,
    pub winner_empire: Option<EmpireId>,
    pub salvage: Minerals,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m1_pre_4a_json_deserializes_with_defaults() {
        let planet_json = r#"{
            "id": 1,
            "name": "Alpha",
            "x": 10.0,
            "y": 20.0,
            "concentrations": { "ironium": 50, "boranium": 50, "germanium": 50 },
            "surface": { "ironium": 100, "boranium": 100, "germanium": 100 },
            "owner": 1,
            "population": 25000,
            "mines": 10,
            "factories": 10,
            "queue": []
        }"#;
        let planet: Planet = serde_json::from_str(planet_json).expect("legacy Planet");
        assert_eq!(planet.env, Environment::default());
        assert_eq!(planet.original_env, Environment::default());
        assert!(!planet.is_homeworld);

        let intel_json = r#"{
            "planet_id": 1,
            "last_seen_year": 2400,
            "owner": null,
            "concentrations": null,
            "surface": null,
            "estimated_pop": null,
            "has_starbase": false
        }"#;
        let intel: PlanetIntel = serde_json::from_str(intel_json).expect("legacy PlanetIntel");
        assert!(intel.env.is_none());
        assert!(intel.original_env.is_none());

        let empire_json = r#"{
            "id": 1,
            "name": "Humanoid",
            "tech": { "energy": 3, "weapons": 3, "propulsion": 3, "construction": 3, "electronics": 3, "biotechnology": 3 },
            "research_field": "Weapons",
            "research_pct": 25,
            "research_invested": 0,
            "designs": [],
            "planet_intel": {},
            "seen_designs": {}
        }"#;
        let empire: Empire = serde_json::from_str(empire_json).expect("legacy Empire");
        assert_eq!(empire.race.prt, Prt::Joat);

        let stack_json = r#"{
            "stack_id": 1,
            "empire_id": 1,
            "design": { "id": 1, "name": "Scout", "hull": "Scout", "slots": [] },
            "count": 2,
            "start_x": 1,
            "start_y": 2,
            "max_shields": 20,
            "max_armor": 40,
            "battle_speed": 1.25
        }"#;
        let snap: StackSnapshot = serde_json::from_str(stack_json).expect("legacy StackSnapshot");
        assert_eq!(snap.shields_per_ship, 0);
        assert!(!snap.has_shield_regen);
    }

    #[test]
    fn empire_orders_and_build_queue_item_default_missing_fields() {
        let orders: EmpireOrders = serde_json::from_str("{}").expect("empty EmpireOrders");
        assert_eq!(orders, EmpireOrders::default());

        let item: BuildQueueItem =
            serde_json::from_str(r#"{"kind":"AutoFactory","count":5}"#).expect("minimal BuildQueueItem");
        assert_eq!(item.kind, QueueItemKind::AutoFactory);
        assert_eq!(item.count, 5);
        assert_eq!(item.partial_paid, Cost::zero());
    }
}
