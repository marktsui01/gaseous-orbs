use rand::seq::SliceRandom;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha8Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanetNameTheme {
    #[default]
    Astronomical,
    SciFiSurvey,
    Whimsical,
}

impl PlanetNameTheme {
    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "astronomical" => Some(Self::Astronomical),
            "sci_fi_survey" | "scifisurvey" | "survey" => Some(Self::SciFiSurvey),
            "whimsical" => Some(Self::Whimsical),
            _ => None,
        }
    }
}

const CLASSIC_STARS: &[&str] = &[
    "Sol",
    "Alpha Centauri",
    "Barnard",
    "Sirius",
    "Vega",
    "Altair",
    "Rigel",
    "Procyon",
    "Deneb",
    "Polaris",
    "Arcturus",
    "Aldebaran",
    "Spica",
    "Antares",
    "Castor",
    "Pollux",
    "Capella",
    "Canopus",
    "Fomalhaut",
    "Achernar",
    "Bellatrix",
    "Betelgeuse",
    "Mintaka",
    "Alnilam",
    "Alnitak",
    "Saiph",
    "Regulus",
    "Algol",
    "Mira",
    "Mizar",
    "Alcor",
    "Thuban",
    "Ras Alhague",
    "Zuben",
    "Markab",
    "Scheat",
    "Alpheratz",
    "Mirfak",
    "Acrux",
    "Hadar",
    "Mimosa",
    "Atria",
    "Shaula",
    "Sargas",
    "Nunki",
    "Kaus",
    "Sadr",
    "Gienah",
    "Hamal",
    "Sheratan",
    "Diphda",
    "Menkar",
    "Almach",
    "Algieba",
    "Alphard",
    "Alphecca",
    "Alcorab",
    "Ankaa",
    "Arneb",
    "Ascella",
    "Aspidiske",
    "Atik",
    "Avior",
    "Azha",
    "Baten Kaitos",
    "Beid",
    "Benetnasch",
    "Biham",
    "Botein",
    "Caph",
    "Cebalrai",
    "Celaeno",
    "Chara",
    "Chertan",
    "Cor Caroli",
    "Cursa",
    "Dabih",
    "Denebola",
    "Diadem",
    "Dubhe",
    "Edasich",
    "Elnath",
    "Eltanin",
    "Enif",
    "Errai",
    "Etamin",
    "Furud",
    "Gacrux",
    "Giausar",
    "Gomeisa",
    "Grafias",
    "Grumium",
    "Haedus",
    "Hassaleh",
    "Homam",
    "Izar",
    "Jabbah",
    "Kaffaljidhma",
    "Keid",
    "Kitalpha",
    "Kochab",
    "Kornephoros",
    "Kurhah",
    "Lesath",
    "Maia",
    "Marfik",
    "Matar",
    "Mebsuta",
    "Megrez",
    "Mekbuda",
    "Menkalinan",
    "Menkib",
    "Merak",
    "Merope",
    "Mesarthim",
    "Miaplacidus",
    "Miram",
    "Mirzam",
    "Muliphein",
    "Nashira",
    "Nekkar",
    "Nihal",
    "Nusakan",
    "Peacock",
    "Phact",
    "Phecda",
    "Pherkad",
    "Pleione",
    "Porrima",
    "Praecipua",
    "Propus",
    "Rasalas",
    "Rastaban",
    "Rotanev",
    "Ruchbah",
    "Sabik",
    "Sadachbia",
    "Sadalbari",
    "Sadalmelik",
    "Sadalsuud",
    "Seginus",
    "Situla",
    "Skat",
    "Sualocin",
    "Suhail",
    "Sulafat",
    "Syrma",
    "Talitha",
    "Tania",
    "Tarazed",
    "Taygeta",
    "Tegmine",
    "Tejat",
    "Terebellum",
    "Thabit",
    "Theemin",
    "Tureis",
    "Unukalhai",
    "Vindemiatrix",
    "Wasat",
    "Wezen",
    "Yed Prior",
    "Yildun",
    "Zaniah",
    "Zaurak",
    "Zavijava",
    "Zosma",
];

const BAYER_LETTERS: &[&str] = &[
    "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa",
    "Lambda", "Mu", "Nu", "Xi", "Omicron", "Pi", "Rho", "Sigma", "Tau", "Upsilon", "Phi", "Chi",
    "Psi", "Omega",
];

const CONSTELLATION_GENITIVES: &[&str] = &[
    "Andromedae",
    "Aquarii",
    "Aquilae",
    "Arietis",
    "Aurigae",
    "Bootis",
    "Caeli",
    "Camelopardalis",
    "Cancri",
    "Canum",
    "Capricorni",
    "Carinae",
    "Cassiopeiae",
    "Centauri",
    "Cephei",
    "Ceti",
    "Columbae",
    "Coronae",
    "Corvi",
    "Crateris",
    "Crucis",
    "Cygni",
    "Delphini",
    "Draconis",
    "Eridani",
    "Fornacis",
    "Geminorum",
    "Gruis",
    "Herculis",
    "Hydrae",
    "Hydri",
    "Indi",
    "Lacertae",
    "Leonis",
    "Leporis",
    "Librae",
    "Lupi",
    "Lyncis",
    "Lyrae",
    "Monocerotis",
    "Normae",
    "Ophiuchi",
    "Orionis",
    "Pavonis",
    "Pegasi",
    "Persei",
    "Phoenicis",
    "Pictoris",
    "Piscium",
    "Puppis",
    "Scorpii",
    "Serpentis",
    "Tauri",
    "Trianguli",
    "Tucanae",
    "Ursae",
    "Velorum",
    "Virginis",
    "Vulpeculae",
];

const SURVEY_ROOTS: &[&str] = &[
    "Kepler",
    "Gliese",
    "Trappist",
    "Ross",
    "Wolf",
    "Lalande",
    "Luyten",
    "Groombridge",
    "Kapteyn",
    "Lacaille",
    "Struve",
    "Kruger",
    "Barnard",
    "Epsilon",
    "Tau",
    "Delta",
    "Sigma",
    "Omicron",
    "Upsilon",
    "Pi",
    "Zeta",
    "Eta",
    "HD",
    "HIP",
    "TYC",
    "Vega",
    "Altair",
    "Cygnus",
    "Carina",
    "Vela",
    "Centauri",
    "Pavo",
    "Draco",
    "Lyra",
    "Perseus",
    "Helios",
    "Kronos",
    "Hyperion",
    "Aegis",
    "Horizon",
    "Vanguard",
    "Zenith",
    "Aether",
];

const SURVEY_TAGS: &[&str] = &[
    "Prime", "Major", "Minor", "Outpost", "Station", "Reach", "Haven", "Nexus", "Beacon",
    "Frontier", "Relay", "Bastion", "Gate", "Rim", "Deep", "Verge", "Orbit", "Cradle", "Hold",
    "Spire", "Watch", "Mark", "Cross", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "Alpha",
    "Beta", "Gamma", "Delta",
];

const WHIMSICAL_SINGLETONS: &[&str] = &[
    "Fluffy",
    "Bork",
    "Kalamazoo",
    "Bazinga",
    "Puddles",
    "Grommet",
    "Snorkel",
    "Taco Prime",
    "Wombat",
    "Kazoo",
    "Marmalade",
    "Pickle",
    "Noodle",
    "Gizmo",
    "Turnip",
    "Spatula",
    "Bumble",
    "Zinger",
    "Pluto II",
    "Cheese Wheel",
    "Rutabaga",
    "Sprocket",
    "Waffle",
    "Kumquat",
    "Nugget",
    "Biscuit",
    "Doodle",
    "Flibberty",
    "Clam Chowder",
    "Gargoyle",
    "Bonkers",
    "Pumpernickel",
    "Barnacle",
    "Chuckle",
    "Zigzag",
    "Moosejaw",
    "Toaster",
    "Sausage",
    "Popsicle",
    "Squeegee",
    "Fizzle",
    "Kerplunk",
    "Hobgoblin",
    "Rhubarb",
    "Skedaddle",
    "Twiddle",
    "Muffin",
    "Pancake",
    "Cheddar",
    "Turnstile",
    "Banjos",
    "Omelette",
    "Walrus",
    "Flapjack",
    "Ketchup",
    "Mustard",
    "Yonder",
    "Bamboozle",
    "Nutmeg",
    "Pretzel",
    "Jellybean",
    "Croissant",
    "Bagel",
    "Tiddlywink",
    "Hiccup",
    "Snickerdoodle",
    "Noodleberg",
    "Doohickey",
    "Whatchamacallit",
    "Thingamajig",
    "Boondoggle",
    "Fiddlesticks",
    "Lollygag",
    "Podunk",
    "Timbuktu",
    "Shangri-La",
    "Nowhere",
    "Overthere",
    "Wrong Way",
    "Left Turn",
    "Spare Tire",
    "Lost Sock",
    "Dust Bunny",
    "Coffee Break",
    "Snack Bar",
    "Monday",
    "Friday",
    "Weekend",
    "Payday",
    "Lunchbox",
    "Teapot",
    "Spoonerism",
    "Quibble",
    "Wobble",
    "Plop",
    "Fizz",
    "Sparkplug",
    "Tumbleweed",
    "Pigeon",
    "Platypus",
    "Manatee",
    "Narwhal",
    "Penguin",
    "Flamingo",
    "Iguana",
    "Aardvark",
    "Badger",
    "Marmot",
    "Capibara",
    "Octopus",
];

const WHIMSICAL_ADJS: &[&str] = &[
    "Upper", "Lower", "New", "Old", "Little", "Grand", "Bouncy", "Soggy", "Sparkly", "Rusty",
    "Cranky", "Sleepy", "Cosmic", "Cheesy", "Dizzy", "Toasty", "Fuzzy", "Spicy", "Wobbly", "Zesty",
    "Chilly", "Squishy", "Crispy", "Giddy", "Snazzy", "Breezy", "Grumpy", "Lumpy", "Quirky",
    "Zippy", "Nifty", "Snug", "Cozy", "Dusty", "Damp", "Mossy", "Peppy", "Bumpy", "Fizzy", "Wonky",
];

const WHIMSICAL_NOUNS: &[&str] = &[
    "Nebula", "Crater", "Pebble", "Moon", "Boulder", "Comet", "Lump", "Rock", "Cottage", "Harbor",
    "Fjord", "Meadow", "Swamp", "Beacon", "Trench", "Oasis", "Mesa", "Puddle", "Dock", "Lagoon",
    "Canyon", "Hollow", "Peak", "Bay", "Cove", "Marsh", "Atoll", "Glacier", "Dune", "Foothill",
];

fn build_theme_pool(theme: PlanetNameTheme) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut pool = Vec::with_capacity(1400);
    let mut push = |s: String| {
        if seen.insert(s.clone()) {
            pool.push(s);
        }
    };

    match theme {
        PlanetNameTheme::Astronomical => {
            for &star in CLASSIC_STARS {
                push(star.to_string());
            }
            for &letter in BAYER_LETTERS {
                for &constell in CONSTELLATION_GENITIVES {
                    push(format!("{letter} {constell}"));
                }
            }
        }
        PlanetNameTheme::SciFiSurvey => {
            for &root in SURVEY_ROOTS {
                for &tag in SURVEY_TAGS {
                    push(format!("{root} {tag}"));
                }
            }
        }
        PlanetNameTheme::Whimsical => {
            for &s in WHIMSICAL_SINGLETONS {
                push(s.to_string());
            }
            for &adj in WHIMSICAL_ADJS {
                for &noun in WHIMSICAL_NOUNS {
                    push(format!("{adj} {noun}"));
                }
            }
        }
    }
    pool
}

/// Generates `count` guaranteed-unique curated planet names for the requested theme.
pub fn generate_planet_names(theme: PlanetNameTheme, count: usize, seed: u64) -> Vec<String> {
    let mut pool = build_theme_pool(theme);
    let mut rng = ChaCha8Rng::seed_from_u64(seed ^ 0x9E37_79B9_7F4A_7C15);

    if theme == PlanetNameTheme::Astronomical && pool.len() > 1 {
        // Keep classic "Sol" first when using Astronomical theme for deterministic starter scenarios.
        pool[1..].shuffle(&mut rng);
    } else {
        pool.shuffle(&mut rng);
    }

    if count <= pool.len() {
        pool.truncate(count);
        pool
    } else {
        let mut out = pool;
        let mut extra = 1usize;
        while out.len() < count {
            out.push(format!("Survey-{extra}"));
            extra += 1;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_three_themes_provide_at_least_1000_unique_names() {
        for theme in [
            PlanetNameTheme::Astronomical,
            PlanetNameTheme::SciFiSurvey,
            PlanetNameTheme::Whimsical,
        ] {
            let names = generate_planet_names(theme, 1000, 42);
            assert_eq!(names.len(), 1000);
            let uniq: HashSet<&str> = names.iter().map(String::as_str).collect();
            assert_eq!(uniq.len(), 1000, "theme {:?} had duplicate names", theme);
            assert!(
                !names.iter().any(|n| n.starts_with("Survey-")),
                "theme {:?} ran out of curated names before 1000",
                theme
            );
        }
    }
}
