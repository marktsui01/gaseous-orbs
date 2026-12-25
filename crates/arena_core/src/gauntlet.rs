use crate::scoring::Glicko2Rating;
use serde::{Deserialize, Serialize};
use sim_core::galaxy::UniverseSize;
use sim_core::state::{AiCheeseStrategy, AiDifficulty, Prt};

pub const PROMOTION_THRESHOLD: f64 = 0.65;
pub const DEMOTION_THRESHOLD: f64 = 0.30;

#[derive(Debug, Clone, Copy)]
pub struct HouseAnchorSpec {
    pub name: &'static str,
    pub prt: &'static str,
    pub tier: &'static str,
    pub difficulty: &'static str,
    pub cheese: Option<&'static str>,
    pub rating: f64,
}

pub const HOUSE_ANCHORS: [HouseAnchorSpec; 7] = [
    HouseAnchorSpec {
        name: "House Standard (Joat)",
        prt: "Joat",
        tier: "bronze",
        difficulty: "Standard",
        cheese: None,
        rating: 1200.0,
    },
    HouseAnchorSpec {
        name: "House Hard (Joat)",
        prt: "Joat",
        tier: "silver",
        difficulty: "Hard",
        cheese: None,
        rating: 1500.0,
    },
    HouseAnchorSpec {
        name: "House Expert (Wm)",
        prt: "Wm",
        tier: "gold",
        difficulty: "Expert",
        cheese: None,
        rating: 1800.0,
    },
    HouseAnchorSpec {
        name: "House Cheese: Frigate Rush",
        prt: "Wm",
        tier: "gold",
        difficulty: "Expert",
        cheese: Some("FrigateRush"),
        rating: 1650.0,
    },
    HouseAnchorSpec {
        name: "House Cheese: Eco Turtle",
        prt: "Ca",
        tier: "gold",
        difficulty: "Expert",
        cheese: Some("EcoTurtle"),
        rating: 1600.0,
    },
    HouseAnchorSpec {
        name: "House Cheese: Packet Spam",
        prt: "Pp",
        tier: "gold",
        difficulty: "Expert",
        cheese: Some("PacketSpam"),
        rating: 1650.0,
    },
    HouseAnchorSpec {
        name: "House Cheese: Mine Wall",
        prt: "Sd",
        tier: "gold",
        difficulty: "Expert",
        cheese: Some("MineWall"),
        rating: 1600.0,
    },
];

pub fn house_anchor_by_name(name: &str) -> Option<&'static HouseAnchorSpec> {
    HOUSE_ANCHORS.iter().find(|a| a.name == name)
}

pub fn anchor_rating_for_game(opp_difficulty: Option<&str>, opp_cheese: Option<&str>) -> Glicko2Rating {
    let rating = match opp_cheese {
        Some("FrigateRush") | Some("PacketSpam") => 1650.0,
        Some("EcoTurtle") | Some("MineWall") => 1600.0,
        _ => match opp_difficulty {
            Some("Expert") => 1800.0,
            Some("Hard") => 1500.0,
            _ => 1200.0,
        },
    };
    Glicko2Rating {
        rating,
        rd: 30.0,
        vol: 0.06,
    }
}

pub fn calibration_pair_specs() -> Vec<GauntletPairSpec> {
    vec![
        GauntletPairSpec {
            opp_prt: Prt::Joat,
            opp_difficulty: AiDifficulty::Standard,
            opp_cheese: None,
            opp_label: "Standard (Joat)",
            map_size: UniverseSize::Small,
            num_planets: 96,
        },
        GauntletPairSpec {
            opp_prt: Prt::Joat,
            opp_difficulty: AiDifficulty::Hard,
            opp_cheese: None,
            opp_label: "Hard (Joat)",
            map_size: UniverseSize::Small,
            num_planets: 96,
        },
        GauntletPairSpec {
            opp_prt: Prt::Wm,
            opp_difficulty: AiDifficulty::Expert,
            opp_cheese: None,
            opp_label: "Expert (Wm)",
            map_size: UniverseSize::Small,
            num_planets: 96,
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GauntletTier {
    Bronze,
    #[default]
    Silver,
    Gold,
    Platinum,
}

impl GauntletTier {
    pub const ALL: [GauntletTier; 4] = [Self::Bronze, Self::Silver, Self::Gold, Self::Platinum];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bronze" => Some(Self::Bronze),
            "silver" => Some(Self::Silver),
            "gold" => Some(Self::Gold),
            "platinum" | "plat" => Some(Self::Platinum),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bronze => "bronze",
            Self::Silver => "silver",
            Self::Gold => "gold",
            Self::Platinum => "platinum",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Bronze => "Bronze",
            Self::Silver => "Silver",
            Self::Gold => "Gold",
            Self::Platinum => "Platinum",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Bronze => 0,
            Self::Silver => 1,
            Self::Gold => 2,
            Self::Platinum => 3,
        }
    }

    pub fn promote(self) -> Self {
        match self {
            Self::Bronze => Self::Silver,
            Self::Silver => Self::Gold,
            Self::Gold => Self::Platinum,
            Self::Platinum => Self::Platinum,
        }
    }

    pub fn demote(self) -> Self {
        match self {
            Self::Bronze => Self::Bronze,
            Self::Silver => Self::Bronze,
            Self::Gold => Self::Silver,
            Self::Platinum => Self::Gold,
        }
    }
}

/// Evaluates tier transition after a completed full official series.
/// Returns `(next_tier, promoted_to, demoted_to)`.
pub fn evaluate_tier_change(
    current: GauntletTier,
    series_score: f64,
) -> (GauntletTier, Option<GauntletTier>, Option<GauntletTier>) {
    if series_score >= PROMOTION_THRESHOLD {
        let next = current.promote();
        if next != current {
            return (next, Some(next), None);
        }
    } else if series_score <= DEMOTION_THRESHOLD {
        let next = current.demote();
        if next != current {
            return (next, None, Some(next));
        }
    }
    (current, None, None)
}

#[derive(Debug, Clone, Copy)]
pub struct GauntletPairSpec {
    pub opp_prt: Prt,
    pub opp_difficulty: AiDifficulty,
    pub opp_cheese: Option<AiCheeseStrategy>,
    pub opp_label: &'static str,
    pub map_size: UniverseSize,
    pub num_planets: usize,
}

impl GauntletPairSpec {
    pub fn map_size_str(self) -> &'static str {
        match self.map_size {
            UniverseSize::Tiny => "tiny",
            UniverseSize::Small => "small",
            UniverseSize::Medium => "medium",
            UniverseSize::Large => "large",
            UniverseSize::Huge => "huge",
        }
    }
}

pub fn tier_pair_specs(tier: GauntletTier) -> Vec<GauntletPairSpec> {
    match tier {
        // Bronze: 4 pairs = 8 games vs Standard
        GauntletTier::Bronze => vec![
            GauntletPairSpec {
                opp_prt: Prt::Joat,
                opp_difficulty: AiDifficulty::Standard,
                opp_cheese: None,
                opp_label: "Standard (Joat)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Wm,
                opp_difficulty: AiDifficulty::Standard,
                opp_cheese: None,
                opp_label: "Standard (Wm)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::He,
                opp_difficulty: AiDifficulty::Standard,
                opp_cheese: None,
                opp_label: "Standard (He)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::It,
                opp_difficulty: AiDifficulty::Standard,
                opp_cheese: None,
                opp_label: "Standard (It)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
        ],
        // Silver (default start): 5 pairs = 10 games vs Hard
        GauntletTier::Silver => vec![
            GauntletPairSpec {
                opp_prt: Prt::Joat,
                opp_difficulty: AiDifficulty::Hard,
                opp_cheese: None,
                opp_label: "Hard (Joat)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Wm,
                opp_difficulty: AiDifficulty::Hard,
                opp_cheese: None,
                opp_label: "Hard (Wm)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::He,
                opp_difficulty: AiDifficulty::Hard,
                opp_cheese: None,
                opp_label: "Hard (He)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::It,
                opp_difficulty: AiDifficulty::Hard,
                opp_cheese: None,
                opp_label: "Hard (It)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Ar,
                opp_difficulty: AiDifficulty::Hard,
                opp_cheese: None,
                opp_label: "Hard (Ar)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
        ],
        // Gold: 6 pairs = 12 games vs Expert + 4 Sparring Cheeses
        GauntletTier::Gold => vec![
            GauntletPairSpec {
                opp_prt: Prt::Wm,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Wm)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Ar,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Ar)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Wm,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: Some(AiCheeseStrategy::FrigateRush),
                opp_label: "Frigate Rush (Wm)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Ca,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: Some(AiCheeseStrategy::EcoTurtle),
                opp_label: "Eco Turtle (Ca)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Pp,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: Some(AiCheeseStrategy::PacketSpam),
                opp_label: "Packet Spam (Pp)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Sd,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: Some(AiCheeseStrategy::MineWall),
                opp_label: "Mine Wall (Sd)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
        ],
        // Platinum: 8 pairs = 16 games (4 Small + 4 Medium) vs Expert across 8 PRTs
        GauntletTier::Platinum => vec![
            GauntletPairSpec {
                opp_prt: Prt::Joat,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Joat, Small)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Wm,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Wm, Small)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::He,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (He, Small)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Ss,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Ss, Small)",
                map_size: UniverseSize::Small,
                num_planets: 96,
            },
            GauntletPairSpec {
                opp_prt: Prt::Ca,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Ca, Med)",
                map_size: UniverseSize::Medium,
                num_planets: 160,
            },
            GauntletPairSpec {
                opp_prt: Prt::Pp,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Pp, Med)",
                map_size: UniverseSize::Medium,
                num_planets: 160,
            },
            GauntletPairSpec {
                opp_prt: Prt::It,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (It, Med)",
                map_size: UniverseSize::Medium,
                num_planets: 160,
            },
            GauntletPairSpec {
                opp_prt: Prt::Ar,
                opp_difficulty: AiDifficulty::Expert,
                opp_cheese: None,
                opp_label: "Expert (Ar, Med)",
                map_size: UniverseSize::Medium,
                num_planets: 160,
            },
        ],
    }
}

pub fn parse_stock_prt(raw: &str) -> Option<Prt> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "he" => Some(Prt::He),
        "ss" => Some(Prt::Ss),
        "wm" => Some(Prt::Wm),
        "ca" => Some(Prt::Ca),
        "is" => Some(Prt::Is),
        "sd" => Some(Prt::Sd),
        "pp" => Some(Prt::Pp),
        "it" => Some(Prt::It),
        "ar" => Some(Prt::Ar),
        "joat" => Some(Prt::Joat),
        _ => None,
    }
}

pub fn prt_code(prt: Prt) -> &'static str {
    match prt {
        Prt::He => "He",
        Prt::Ss => "Ss",
        Prt::Wm => "Wm",
        Prt::Ca => "Ca",
        Prt::Is => "Is",
        Prt::Sd => "Sd",
        Prt::Pp => "Pp",
        Prt::It => "It",
        Prt::Ar => "Ar",
        Prt::Joat => "Joat",
    }
}
