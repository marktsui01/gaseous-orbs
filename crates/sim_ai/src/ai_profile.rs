use crate::rhythm::Attention;
use serde::{Deserialize, Serialize};
use sim_core::state::{AiDifficulty, Prt};

/// Optional runtime tuning overrides for zero-recompile Monte Carlo / evolutionary policy exploration.
/// All fields default to `None` (preserving exact baseline behavior when omitted).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiTuningOverrides {
    // --- Universal profile knobs (all 10 PRTs) ---
    pub research_boom_years: Option<u32>,
    pub base_research_pct: Option<u8>,
    pub catchup_research_pct: Option<u8>,
    pub breeder_ferry_threshold_pct: Option<u8>,
    pub colonizer_target_ratio: Option<f32>,
    pub freighter_target_ratio: Option<f32>,
    pub min_warship_stack_size: Option<u32>,
    pub aggression_power_ratio: Option<f32>,
    // --- Additive research field score biases (all 10 PRTs) ---
    pub energy_tech_bias: Option<i32>,
    pub weapons_tech_bias: Option<i32>,
    pub propulsion_tech_bias: Option<i32>,
    pub construction_tech_bias: Option<i32>,
    pub electronics_tech_bias: Option<i32>,
    pub bio_tech_bias: Option<i32>,
    // --- Production pacing knobs ---
    pub bomber_cap_scale_pct: Option<u32>,
    /// Turns the barges on or off at any level.
    pub barges: Option<bool>,
    // --- AR-specific macro & orbital-habitat knobs ---
    pub ar_early_research_pct: Option<u8>,
    pub ar_late_research_pct: Option<u8>,
    pub ar_unlim_sb_target: Option<usize>,
    pub ar_early_freighter_cap: Option<u32>,
    pub ar_miner_scale_pct: Option<u32>,
    pub ar_ma_iron_thresh: Option<u32>,
    pub ar_warship_first_min_sbs: Option<u32>,
    pub ar_warship_first_min_fr: Option<u32>,
    pub ar_warship_first_cap: Option<u32>,
    pub ar_sb_fortress_pop_min: Option<u32>,
    pub ar_habitat_up_pct: Option<u32>,
}

/// Playable / benchmarkable AI commander archetypes (all zero-cheating on `PlayerView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiArchetype {
    /// Modern calibrated difficulty ladder.
    Standard(AiDifficulty),
    /// Frozen Phase 4.5 / pre-tuning T0 baseline kept permanently for A/B regression testing.
    LegacyBaseline,
    /// Pinned cheese bot: 0% tax, rapid early Frigate rush.
    FrigateRushCheese,
    /// Pinned cheese bot: ultra-passive fast factories/mines + Starbase/defense turtle.
    PureEcoTurtle,
    /// Pinned cheese bot: Packet Physics relentless Mass Driver packet barrage.
    PacketSpamCheese,
    /// Pinned cheese bot: Space Demolition heavy Warp-trap minefield denial.
    MineWallCheese,
}

impl AiArchetype {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard(AiDifficulty::Passive) => "passive",
            Self::Standard(AiDifficulty::Easy) => "easy",
            Self::Standard(AiDifficulty::Standard) => "standard",
            Self::Standard(AiDifficulty::Hard) => "hard",
            Self::Standard(AiDifficulty::Expert) => "expert",
            Self::LegacyBaseline => "legacy",
            Self::FrigateRushCheese => "frigate-cheese",
            Self::PureEcoTurtle => "eco-turtle",
            Self::PacketSpamCheese => "packet-cheese",
            Self::MineWallCheese => "mine-cheese",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "passive" => Ok(Self::Standard(AiDifficulty::Passive)),
            "easy" => Ok(Self::Standard(AiDifficulty::Easy)),
            "standard" | "normal" | "med" => Ok(Self::Standard(AiDifficulty::Standard)),
            "hard" => Ok(Self::Standard(AiDifficulty::Hard)),
            "expert" | "insane" => Ok(Self::Standard(AiDifficulty::Expert)),
            "legacy" | "baseline" | "t0" => Ok(Self::LegacyBaseline),
            "frigate-cheese" | "frigate_cheese" | "rush" => Ok(Self::FrigateRushCheese),
            "eco-turtle" | "eco_turtle" | "turtle" => Ok(Self::PureEcoTurtle),
            "packet-cheese" | "packet_cheese" | "packet" => Ok(Self::PacketSpamCheese),
            "mine-cheese" | "mine_cheese" | "mine" => Ok(Self::MineWallCheese),
            other => Err(format!(
                "Unknown AI archetype '{}'. Expected: passive|easy|standard|hard|expert|legacy|frigate-cheese|eco-turtle|packet-cheese|mine-cheese",
                other
            )),
        }
    }

    pub const fn pinned_sparring_pool() -> [Self; 5] {
        [
            Self::LegacyBaseline,
            Self::FrigateRushCheese,
            Self::PureEcoTurtle,
            Self::PacketSpamCheese,
            Self::MineWallCheese,
        ]
    }
}

/// How well a player designs ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DesignSkill {
    /// Sound designs, but slow to replace them when better parts arrive.
    Basic,
    /// Up-to-date designs, with cheaper ships for yards that are short of ironium.
    General,
    /// Also answers the enemy designs it has seen.
    Counter,
}

/// What separates the difficulty levels. Anything that is plain good sense belongs to all of them.
struct Skill {
    designs: DesignSkill,
    /// Worlds fuller than this send colonists to growing ones.
    ferry_threshold_pct: u8,
    barges: bool,
    attention: Attention,
}

impl Skill {
    fn of(level: AiDifficulty) -> Self {
        // Skill, ferry threshold, then actions in a busy year, a quiet one, and a quiet one while
        // expanding. The caps make most of the difference.
        let (designs, ferry_threshold_pct, busy, quiet, expansion) = match level {
            AiDifficulty::Passive | AiDifficulty::Easy => (DesignSkill::Basic, 85, 20, 4, 9),
            AiDifficulty::Standard => (DesignSkill::General, 60, 46, 8, 20),
            AiDifficulty::Hard => (DesignSkill::Counter, 50, 56, 10, 24),
            AiDifficulty::Expert => (DesignSkill::Counter, 46, 90, 15, 40),
        };
        let attention = Attention {
            busy,
            quiet,
            expansion,
        };
        Self {
            designs,
            ferry_threshold_pct,
            barges: level == AiDifficulty::Expert,
            attention,
        }
    }
}

/// Interpretable strategy & operational-cap knobs governing AI decision making.
#[derive(Debug, Clone)]
pub struct AiProfile {
    pub difficulty: AiDifficulty,
    pub archetype: AiArchetype,
    pub is_legacy: bool,
    /// Early years after game start (or 1st colony) spent at 0% research tax booming factories/mines.
    pub research_boom_years: u32,
    pub base_research_pct: u8,
    pub catchup_research_pct: u8,
    pub min_colonize_hab: i32,
    pub max_terraform_reach_hab: i32,
    /// Homeworld/donor colony % capacity above which colonists are ferried to 25-40% breeder worlds (`>100` disables).
    pub breeder_ferry_threshold_pct: u8,
    pub scout_target_ratio: f32,
    pub colonizer_target_ratio: f32,
    pub freighter_target_ratio: f32,
    pub max_active_fleets_scale: f32,
    pub min_warship_stack_size: u32,
    pub max_micro_ops_early: usize,
    pub max_micro_ops_late: usize,
    pub aggression_power_ratio: f32,
    pub in_character_bias: f32,
    pub design_skill: DesignSkill,
    pub enable_siege_escort: bool,
    /// Keep bombers working until the enemy is gone: more of them, sent to nearby worlds, re-targeted
    /// every year, flown at full speed while fuel lasts, and never recalled mid-flight for scrap.
    pub sustained_bombing: bool,
    /// Bombers join a warship stack at base and strike as one fleet, instead of flying separately
    /// and hoping to find a guarded world.
    pub merged_strike_fleets: bool,
    /// Build an ironium-light battleship where the usual one is out of reach.
    pub lean_battleships: bool,
    /// Build a cheap fort over every colony near the enemy.
    pub frontier_forts: bool,
    /// Send fleets through chains of stargates.
    pub gate_routes: bool,
    /// Fly barges that keep the busiest shipyards supplied, on top of the usual freighters.
    pub barges: bool,
    /// How much this player gets done in a year. `None` is no limit.
    pub attention: Option<Attention>,
    /// Optional runtime overrides for zero-recompile parameter exploration (default: all `None`).
    pub tuning: AiTuningOverrides,
}

impl AiProfile {
    pub fn counters_enemy_designs(&self) -> bool {
        self.design_skill >= DesignSkill::Counter
    }

    pub fn apply_overrides(&mut self, ov: AiTuningOverrides) {
        if let Some(v) = ov.research_boom_years {
            self.research_boom_years = v;
        }
        if let Some(v) = ov.base_research_pct {
            self.base_research_pct = v.min(100);
        }
        if let Some(v) = ov.catchup_research_pct {
            self.catchup_research_pct = v.min(100);
        }
        if let Some(v) = ov.breeder_ferry_threshold_pct {
            self.breeder_ferry_threshold_pct = v;
        }
        if let Some(v) = ov.colonizer_target_ratio {
            self.colonizer_target_ratio = v.clamp(0.1, 4.0);
        }
        if let Some(v) = ov.freighter_target_ratio {
            self.freighter_target_ratio = v.clamp(0.1, 4.0);
        }
        if let Some(v) = ov.min_warship_stack_size {
            self.min_warship_stack_size = v.clamp(1, 24);
        }
        if let Some(v) = ov.aggression_power_ratio {
            self.aggression_power_ratio = v.clamp(0.5, 3.0);
        }
        if let Some(v) = ov.barges {
            self.barges = v;
        }
        self.tuning = ov;
    }
}

pub fn profile_for(archetype: AiArchetype, prt: Prt) -> AiProfile {
    let mut base = match archetype {
        AiArchetype::LegacyBaseline => AiProfile {
            difficulty: AiDifficulty::Standard,
            archetype,
            is_legacy: true,
            research_boom_years: 0,
            base_research_pct: 30,
            catchup_research_pct: 30,
            min_colonize_hab: 35,
            max_terraform_reach_hab: 0,
            breeder_ferry_threshold_pct: 120,
            scout_target_ratio: 4.0,
            colonizer_target_ratio: 2.0,
            freighter_target_ratio: 1.0,
            max_active_fleets_scale: 8.0,
            min_warship_stack_size: 1,
            max_micro_ops_early: 64,
            max_micro_ops_late: 256,
            aggression_power_ratio: 1.0,
            in_character_bias: 0.5,
            design_skill: DesignSkill::General,
            enable_siege_escort: false,
            sustained_bombing: false,
            merged_strike_fleets: false,
            lean_battleships: false,
            frontier_forts: false,
            gate_routes: false,
            barges: false,
            attention: None,
            tuning: AiTuningOverrides::default(),
        },
        AiArchetype::Standard(AiDifficulty::Passive) => AiProfile {
            difficulty: AiDifficulty::Passive,
            archetype,
            is_legacy: false,
            research_boom_years: 0,
            base_research_pct: 0,
            catchup_research_pct: 0,
            min_colonize_hab: 100,
            max_terraform_reach_hab: 0,
            breeder_ferry_threshold_pct: 120,
            scout_target_ratio: 0.0,
            colonizer_target_ratio: 0.0,
            freighter_target_ratio: 0.0,
            max_active_fleets_scale: 1.0,
            min_warship_stack_size: 99,
            max_micro_ops_early: 0,
            max_micro_ops_late: 0,
            aggression_power_ratio: 99.0,
            in_character_bias: 0.0,
            design_skill: DesignSkill::General,
            enable_siege_escort: false,
            sustained_bombing: false,
            merged_strike_fleets: false,
            lean_battleships: false,
            frontier_forts: false,
            gate_routes: false,
            barges: false,
            attention: None,
            tuning: AiTuningOverrides::default(),
        },
        // Every level knows how to play. They differ only in the settings from `Skill`.
        AiArchetype::Standard(level) => AiProfile {
            difficulty: level,
            archetype,
            is_legacy: false,
            research_boom_years: 6,
            base_research_pct: 28,
            catchup_research_pct: 60,
            min_colonize_hab: 26,
            max_terraform_reach_hab: 10,
            breeder_ferry_threshold_pct: Skill::of(level).ferry_threshold_pct,
            scout_target_ratio: 1.6,
            colonizer_target_ratio: 1.15,
            freighter_target_ratio: 1.0,
            max_active_fleets_scale: 4.5,
            min_warship_stack_size: 4,
            max_micro_ops_early: 36,
            max_micro_ops_late: 110,
            aggression_power_ratio: 1.18,
            in_character_bias: 0.95,
            design_skill: Skill::of(level).designs,
            enable_siege_escort: true,
            sustained_bombing: true,
            merged_strike_fleets: false,
            lean_battleships: Skill::of(level).designs >= DesignSkill::General,
            frontier_forts: true,
            gate_routes: true,
            barges: Skill::of(level).barges,
            attention: Some(Skill::of(level).attention),
            tuning: AiTuningOverrides::default(),
        },
        AiArchetype::FrigateRushCheese => AiProfile {
            difficulty: AiDifficulty::Standard,
            archetype,
            is_legacy: false,
            research_boom_years: 3,
            base_research_pct: 22,
            catchup_research_pct: 35,
            min_colonize_hab: 35,
            max_terraform_reach_hab: 15,
            breeder_ferry_threshold_pct: 50,
            scout_target_ratio: 1.25,
            colonizer_target_ratio: 1.1,
            freighter_target_ratio: 0.65,
            max_active_fleets_scale: 3.6,
            min_warship_stack_size: 6,
            max_micro_ops_early: 20,
            max_micro_ops_late: 56,
            aggression_power_ratio: 0.95,
            in_character_bias: 0.7,
            design_skill: DesignSkill::General,
            enable_siege_escort: true,
            sustained_bombing: true,
            merged_strike_fleets: true,
            lean_battleships: false,
            frontier_forts: false,
            gate_routes: false,
            barges: false,
            attention: None,
            tuning: AiTuningOverrides::default(),
        },
        AiArchetype::PureEcoTurtle => AiProfile {
            difficulty: AiDifficulty::Standard,
            archetype,
            is_legacy: false,
            research_boom_years: 8,
            base_research_pct: 36,
            catchup_research_pct: 60,
            min_colonize_hab: 35,
            max_terraform_reach_hab: 12,
            breeder_ferry_threshold_pct: 48,
            scout_target_ratio: 1.1,
            colonizer_target_ratio: 1.35,
            freighter_target_ratio: 1.0,
            max_active_fleets_scale: 3.6,
            min_warship_stack_size: 6,
            max_micro_ops_early: 20,
            max_micro_ops_late: 56,
            aggression_power_ratio: 1.55,
            in_character_bias: 0.8,
            design_skill: DesignSkill::General,
            enable_siege_escort: false,
            sustained_bombing: false,
            merged_strike_fleets: false,
            lean_battleships: false,
            frontier_forts: false,
            gate_routes: false,
            barges: false,
            attention: None,
            tuning: AiTuningOverrides::default(),
        },
        AiArchetype::PacketSpamCheese => AiProfile {
            difficulty: AiDifficulty::Standard,
            archetype,
            is_legacy: false,
            research_boom_years: 5,
            base_research_pct: 34,
            catchup_research_pct: 55,
            min_colonize_hab: 30,
            max_terraform_reach_hab: 12,
            breeder_ferry_threshold_pct: 50,
            scout_target_ratio: 1.1,
            colonizer_target_ratio: 1.25,
            freighter_target_ratio: 0.9,
            max_active_fleets_scale: 3.6,
            min_warship_stack_size: 4,
            max_micro_ops_early: 24,
            max_micro_ops_late: 68,
            aggression_power_ratio: 1.15,
            in_character_bias: 1.0,
            design_skill: DesignSkill::General,
            enable_siege_escort: true,
            sustained_bombing: false,
            merged_strike_fleets: false,
            lean_battleships: false,
            frontier_forts: false,
            gate_routes: false,
            barges: false,
            attention: None,
            tuning: AiTuningOverrides::default(),
        },
        AiArchetype::MineWallCheese => AiProfile {
            difficulty: AiDifficulty::Standard,
            archetype,
            is_legacy: false,
            research_boom_years: 6,
            base_research_pct: 28,
            catchup_research_pct: 48,
            min_colonize_hab: 28,
            max_terraform_reach_hab: 12,
            breeder_ferry_threshold_pct: 50,
            scout_target_ratio: 1.1,
            colonizer_target_ratio: 1.25,
            freighter_target_ratio: 0.9,
            max_active_fleets_scale: 3.6,
            min_warship_stack_size: 5,
            max_micro_ops_early: 24,
            max_micro_ops_late: 68,
            aggression_power_ratio: 1.24,
            in_character_bias: 1.0,
            design_skill: DesignSkill::Counter,
            enable_siege_escort: true,
            sustained_bombing: false,
            merged_strike_fleets: false,
            lean_battleships: false,
            frontier_forts: false,
            gate_routes: false,
            barges: false,
            attention: None,
            tuning: AiTuningOverrides::default(),
        },
    };

    // PRT-specific character tuning while respecting difficulty ladder.
    let on_ladder = matches!(archetype, AiArchetype::Standard(_));
    if !base.is_legacy && base.difficulty != AiDifficulty::Passive {
        match prt {
            Prt::He => {
                base.min_colonize_hab = base.min_colonize_hab.min(20);
                base.base_research_pct = 24;
                if on_ladder {
                    base.research_boom_years = 8;
                    base.catchup_research_pct = 58;
                    base.colonizer_target_ratio = 1.45;
                    base.aggression_power_ratio = 1.12;
                    base.min_warship_stack_size = 5;
                } else {
                    if base.archetype != AiArchetype::FrigateRushCheese {
                        base.research_boom_years = base.research_boom_years.max(8);
                    }
                    base.colonizer_target_ratio *= 1.35;
                }
            }
            Prt::Wm => {
                base.aggression_power_ratio = (base.aggression_power_ratio * 0.85).max(0.8);
                if !on_ladder && base.archetype != AiArchetype::FrigateRushCheese {
                    base.min_warship_stack_size = base.min_warship_stack_size.min(3);
                }
            }
            Prt::Is => {
                base.aggression_power_ratio *= 1.15;
                base.freighter_target_ratio *= 1.25;
            }
            Prt::Pp => {
                base.min_colonize_hab = base.min_colonize_hab.min(24);
                if on_ladder {
                    base.catchup_research_pct = 62;
                }
            }
            Prt::Ar => {
                base.research_boom_years = base.research_boom_years.min(2);
                base.base_research_pct = base.base_research_pct.max(35);
                base.colonizer_target_ratio *= 1.45;
                base.freighter_target_ratio = 0.90;
                if on_ladder {
                    base.min_warship_stack_size = 5;
                    base.aggression_power_ratio = 1.40;
                }
            }
            Prt::Ca => {
                base.max_terraform_reach_hab = -5;
            }
            Prt::Joat => {
                if base.archetype != AiArchetype::FrigateRushCheese {
                    base.research_boom_years = base.research_boom_years.max(7);
                }
                base.max_terraform_reach_hab = base.max_terraform_reach_hab.max(12);
                base.colonizer_target_ratio *= 1.08;
                if on_ladder {
                    base.catchup_research_pct = 62;
                }
            }
            _ => {}
        }
    }

    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_expert_flies_barges_unless_told_to() {
        let profile = |level| profile_for(AiArchetype::Standard(level), Prt::He);
        assert!(profile(AiDifficulty::Expert).barges);
        assert!(!profile(AiDifficulty::Standard).barges);
        let mut hard = profile(AiDifficulty::Hard);
        assert!(!hard.barges);
        hard.apply_overrides(AiTuningOverrides {
            barges: Some(true),
            ..Default::default()
        });
        assert!(hard.barges);
    }

    #[test]
    fn each_level_does_more_than_the_one_below() {
        let ladder = [
            AiDifficulty::Easy,
            AiDifficulty::Standard,
            AiDifficulty::Hard,
            AiDifficulty::Expert,
        ]
        .map(Skill::of);
        for pair in ladder.windows(2) {
            let (low, high) = (&pair[0], &pair[1]);
            assert!(low.designs <= high.designs);
            assert!(low.ferry_threshold_pct > high.ferry_threshold_pct);
            assert!(low.barges <= high.barges);
            assert!(low.attention.busy < high.attention.busy);
            assert!(low.attention.quiet < high.attention.quiet);
            assert!(low.attention.expansion < high.attention.expansion);
        }
    }
}
