# Gaseous Orbs! — Design Specification & Incremental Roadmap

## 1. Vision & Core Pillars
A modern, solo-first (and async-multiplayer-ready) 4X space strategy game inspired by **Stars! (1995)**, built with a **100% deterministic Rust simulation core (`sim_core`)**, an **Axum/SQLite fog-of-war server (`server`)**, a **headless simulation CLI (`sim_cli`)**, and a **zero-build single-screen Web UI (`web/`)**.

### Core Pillars (Ranked by Priority)
1. **Slot-Based Custom Hulls & Deterministic 10×10 Battles:** Every ship class is a custom blueprint built on typed hull slots (Engines, Beams, Torpedoes/Missiles, Shields, Armor, Computers, Jammers, Thrusters, Bombs, Scanners, Mine Layers, Stargates, Mass Drivers). Battles resolve deterministically during the turn tick according to pre-set **Battle Plans** and produce a step-by-step **tactical battle replay ("VCR")**.
2. **Stealth, Scanners & Minefields:** Information warfare via normal and penetrating scanner coverage, ship cloaking percentages, standard/heavy/speed-trap minefields, beam mine-sweeping, and fixed-zone or planet-anchored patrol fleets.
3. **Physicalized 3-Mineral Logistics & Mass Drivers:** **Ironium, Boranium, and Germanium** exist physically on specific worlds and fleets, moved by freighters or launched across space as **mineral packets** (which double as kinetic bombardments when uncaught).
4. **Asymmetric Race Math:** 1,650-point Advantage Point custom race design across **10 Primary Racial Traits (`Prt`)**, **14 Lesser Racial Traits (`Lrt`)**, 3-axis planetary habitability (*Gravity, Temperature, Radiation*) + terraforming, and per-field research cost modifiers.
5. **Tactile Economy First, Automation Earned at Scale:** Core resource bottlenecks (especially Germanium for Factories) remain tangible via manual colony queues, complemented by standing `AutoMine` / `AutoFactory` / `AutoDefense` / `AutoTerraform` items and copyable queue templates for 960-planet Huge sectors.

---

## 2. Incremental Roadmap (Playable Chunks)

| Chunk | Status | Focus | Key Deliverables |
| --- | --- | --- | --- |
| **Chunk 1** | **Shipped** | **Core Loop, 4-Resource Economy, Custom Hulls & VCR Battles** | Seeded galaxy generator, manual colonies (`Resources` + `Ironium/Boranium/Germanium`), 6-field tech tree + miniaturization, slot-based Hull Designer, `10×10` Battle Board + VCR Viewer, non-cheating AI |
| **Chunk 2** | **Shipped** | **Stealth, Fog-of-War & Minefields** | Normal & penetrating scanners (offscreen union contours), ship cloaking %, standard/heavy/speed-trap minefields, beam sweeping, patrol zones & consecutive-turn intercepts |
| **Chunk 3** | **Shipped** | **Fuel Curves, Freighters & Mass-Driver Packets** | Per-engine warp fuel curves & ramscoops, waypoint cargo transport modes, fleet auto-routes, Starbase Mass Drivers & packet impact/catch physics |
| **Chunk 4A–4C** | **Shipped** | **3-Axis Habitability, All 10 PRTs & 14 LRTs, Race Wizard** | `Environment { grav, temp, rad }`, classic 26-level Research Point (`RP`) curve, dual-field & Total Terraforming, Stargates, Remote Mining, Alternate Reality (`Prt::Ar`) orbital colonies, 1,650-pt Custom Race Wizard + `.race` JSON import/export |
| **Chunk 4.5** | **Shipped** | **Classic *Stars!* Huge-Universe Scale & Turn-DAG History** | `400..2000` ly × `Sparse..Packed` (up to `~960` planets), `Auto*` queue items + copy/paste templates, Fleet Mass / Population overlays & Layer toggles, spatial hash grid, Git-style non-destructive turn-history directed acyclic graph (**Turn-DAG**) timeline, replay & branching |
| **Chunk 4.6** | **Shipped** | **Complete 153-Component & 35-Hull Classic Catalog** | All **153** Classic *Stars! 2.6* components (`95` core + `58` classic additions) and **35** hulls (`24` Ship + `10` Starbase design slots per empire), tiered AI (`Passive..Expert` + `Legacy` + 4 sparring bots) |
| **Chunk 5A** | *Partial (Wormholes & Mystery Trader shipped)* | **Living Galaxy (Wormholes, Mystery Trader & Random Events)** | Traversable shifting Wormhole pairs and traveling Mystery Trader mineral-for-tech/part exchanges (both toggleable at game creation, off by default, ignored by AI); ancient artifacts & comet/environmental events remain *Planned* |
| **Chunk 5B** | *Planned* | **Diplomacy & Dynamic Alliances** | First-contact discovery, dynamic `Enemy / Neutral / Friend / Ally` postures, mineral/fleet/tech transfers |
| **Chunk 5C** | **Shipped** | **Multiuser Auth, Async Multiplayer Lobbies & Fixed Teams** | Token-based `users` accounts, invite-code lobbies, multi-seat `game_seats` & simultaneous turn-ready barrier (with host Force Turn), fixed human teams (shared scanner vision, co-defense & team victory), and multiplayer authority locks on `/export` & Turn-DAG `checkout` |
| **Turn Briefing** | *Planned* | **One Decision at a Time** | One button that hands the player the next open decision in plain words with an optional suggestion, then ends the turn or skips ahead through quiet years. Changes how the game plays, so it is deferred: see [docs/turn_briefing.md](docs/turn_briefing.md) |

---

## 3. System Architecture (`Rust + Zero-Build Web UI`)

```text
gaseous-orbs/
├── Cargo.toml                  # Cargo workspace manifest
├── DESIGN.md                   # Gameplay rules, turn pipeline, math & Chunk 5 specs
├── README.md                   # Quickstart, architecture & acknowledgments
├── crates/
│   ├── sim_core/               # Pure deterministic Rust library (zero I/O, zero HTTP/DOM)
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── state.rs        # UniverseState, Planet, Fleet, Empire, ShipDesign, PlayerView
│   │       ├── galaxy.rs       # Seeded galaxy generator (400..2000 ly x 4 densities)
│   │       ├── fair_start.rs   # Evens out starting positions (race-blind home moves + world-type swaps)
│   │       ├── planet_names.rs # 3 selectable ~1,000-name planet naming themes
│   │       ├── rules.rs        # 158 components, 36 hulls, 10 PRTs, 14 LRTs, hab & RP math
│   │       ├── turn.rs         # 9-step annual simultaneous turn resolver
│   │       ├── combat.rs       # 10x10 tactical battle board & BattleReplay recorder
│   │       ├── visibility.rs   # Fog-of-war projection: UniverseState -> PlayerView
│   │       ├── spatial.rs      # Spatial grid acceleration for scanners, mines & AI
│   │       ├── scenarios.rs    # Deterministic milestone scenario builders (m1..m3+)
│   │       └── ai_legacy.rs    # FROZEN historical baseline AI (never edit)
│   ├── sim_ai/                 # Multi-tier non-cheating AI commander crate (strictly PlayerView)
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── ai.rs           # Top-level non-cheating AI planner & fleet role classifier
│   │       ├── ai_common.rs    # Shared fleet/design indexing & economy helpers
│   │       ├── ai_profile.rs   # AiDifficulty (Passive..Expert), AiArchetype & tuning overrides
│   │       ├── ai_t1.rs        # Research tax, colonization, fleet inventory & fuel-safe routing
│   │       ├── ai_yards.rs     # What each planet builds this turn
│   │       ├── ai_freight.rs   # Colonist ferrying & mineral hauling
│   │       ├── ai_t2.rs        # Research field selector & dynamic counter-designing
│   │       ├── ai_t3.rs        # PRT signature mechanics (stargates, packets, mines, AR)
│   │       ├── ai_t4.rs        # Threat intel, scrambles, hub merging & strike dispatch
│   │       └── ar_vcr.rs       # Alternate Reality tactical combat & orbital valuation helpers
│   ├── server/                 # Axum HTTP API + SQLite Turn-DAG persistence + static web/
│   │   └── src/
│   │       ├── main.rs         # Env config (STARS_ADDR, STARS_DB_PATH, STARS_WEB_DIR)
│   │       ├── auth.rs         # Bearer token generation, SHA-256 hashing & username validation
│   │       ├── db.rs           # SQLite schema (users, games, game_seats, turn_history DAG)
│   │       └── api.rs          # REST routes, multiplayer lobby/turn barrier & fog-of-war masking
│   └── sim_cli/                # Headless CLI (arena, matrix, play, battle-lab, scenarios, sweep, ai_worker)
├── scripts/                    # UI/E2E test suite (ui_{unit,browser,mobile}_test.mjs, e2e_playtest.mjs)
│                               # + AI evaluation & tournament harnesses
└── web/                        # Zero-build vanilla ES modules served live from disk
    ├── index.html
    ├── styles.css
    └── src/                    # api.js, main.js, starmap.js, map_touch.js (phone map labels, fleet
                                # markers and tap targets), planet_panel.js, designer.js,
                                # race_wizard.js, reports.js, tech_tree.js, vcr_viewer.js, victory_modal.js
        └── battle3d/           # 3D battle viewer: launch.js (opens it over the game), viewer.js (clock, HUD),
                                # timeline.js (replay -> seekable choreography, no rendering), director.js
                                # (camera), scene.js, hulls.js (ship models), ships.js, fx.js, board.js
                                # (numbered grid, weapon reach), tactical.js (map, stack details, log),
                                # audio.js, app.js (/battle3d.html, sample battles without a game)
```

---

## 4. Authoritative 9-Step Annual Turn Pipeline (`crates/sim_core/src/turn.rs`)

All empires submit `EmpireOrders` for the year; `sim_core::turn::resolve_turn` executes a strict **9-step causal sequence** (every phase boundary below is load-bearing — check this table before inserting new mechanics):

1. **Order Application & Waypoint-0 Pre-Move Tasks (`apply_orders` -> `turn_mine_contacts.clear()` -> `resolve_waypoint0_tasks`):**
   - Validates and applies `EmpireOrders` (`FleetOp::Merge`/`Split`/`TransferCargo`/`TransferFuel`, design creation/deletion, build queues, battle plans, research tax).
   - Clears `turn_mine_contacts` **after** `apply_orders` so enemy fleets revealed by mine-sweeping last turn remain valid fleet-intercept (`Waypoint.target_fleet_id`) targets when orders apply.
   - Executes immediate orbital `Scrap`, `LoadMinerals`, `UnloadAll`, `CargoTransfer`, and `Transport` tasks before packets or fleets move (enabling pre-packet evacuation while explicitly deferring hostile ground-invasion drops until Step 5).
2. **In-Flight Mineral Packet Movement & Impact (`move_and_resolve_packets(prior_packets, false)`):**
   - Existing packets travel `warp²` ly/yr, suffer overdrive decay, and are safely caught by destination Mass Drivers or strike the colony kinetically **before** fleets depart.
3. **Two-Pass Simultaneous Fleet Movement (`move_fleets`, with Pre-Pass-1 Returning-Patrol Scan):**
   - **Pre-Pass-1 Returning-Patrol Scan:** Returning patrol fleets check their patrol waypoint's radius ("anchor zone") first so they chain directly into consecutive-turn intercepts without wasting a year returning home.
   - **Pass 1 (Standard Waypoints, Stargates & Mine Hits):** Moves non-intercepting fleets by `warp²` ly/yr along fuel/ramscoop curves, executes 1-turn `WaypointTask::Stargate` jumps (including mass/distance overload damage), and resolves `resolve_mine_hits_along_segment` (recording detections in `turn_mine_contacts`).
   - **Pass 2 (Patrol Scrambles, Loop Rotation & Fleet Intercepts):** Checks stationary patrol scrambles first (rotating multi-point patrol loops only if no intruder triggered a scramble), then moves fleet-intercepting stacks (`target_fleet_id.is_some()`) onto visible target vectors.
4. **Space Combat & Target Cleanup (`resolve_all_combats`):**
   - Groups fleets/starbases sharing a `0.5-ly` grid cell (`coord_key(x, y) = ((x * 2.0).round(), (y * 2.0).round())`). Wherever mutually hostile forces meet and at least one **armed mobile fleet** is present (Starbases never ambush unarmed scouts/freighters alone), runs the `10×10` tactical battle solver, deposits `1/3` mineral salvage onto an orbited planet (or deep space), and clears friendly `target_fleet_id` intercepts whose target was destroyed (`clear_intercepts_for_destroyed_targets`).
5. **Colonization, Orbital Bombardment, Remote Mining & Ground Invasion (`resolve_colonization_and_bombardment`):**
   - Executes three sequential sub-passes: (a) per-fleet arrival tasks (`Scrap`, `Colonize` via `ColonyModule` or `Prt::Ar` `OrbitalConstructionModule`, orbital `Bombard` [conventional, LBU structure-focused bombs, Smart population bombs, and `RetroBomb` de-terraforming bombs], `RemoteMine`, and `StealCargo` raids); (b) stationary `Prt::Ca` (Claim Adjuster) `OrbitalAdjuster` passive terraforming or hostile de-terraforming; and (c) **`resolve_ground_invasion`** (after bombing softens defenders, before Step 6 production).
6. **Planetary Economy, Production, Research & Point-Blank Packets (`resolve_planet_economies_and_research`):**
   - *Per planet:* **Mining** (`30%` minimum concentration floor on Homeworlds) -> **Piecewise Population Growth / Crowding / Hostile Die-Off** (full rate `<= 25%` capacity, quadratic crowding `25%..100%`, overcrowding loss `> 100%`; `Prt::Ar` orbitals are immune to surface die-off) -> **Resource Generation & `research_pct` Tax Cut** -> **Manual Top-Down Build Queue** (persisting `BuildQueueItem.partial_paid: Cost { resources, minerals }`, `MineralAlchemy`, `Terraform`, and newly built mineral packets) -> **Standing `Auto*` Queue Rules** -> **Unspent Resource Spillover into Empire Research Pool**.
   - *Globally:* **Spawn Newly Built Ships** -> **Research Allocation & Tech Level-Ups** (including `Lrt::Gr` Generalized Research `50%` active + `5×15%` side-field split) -> **`Prt::Ss` (Super-Stealth) Tech-Spying RP Bonus** (`+50%` of other living empires' average RP spent per field) -> **`Prt::Ca` Instant Terraforming on Tech-Cap Expansion**.
   - Newly launched packets immediately execute `move_and_resolve_packets(universe, &launched_packets, true)` (`launch_half = true`, flying `0.5 * warp²` ly) so close-range packet strikes can impact the same year.
7. **Waypoint-1 Arrival Transport & Auto-Routes (`resolve_waypoint1_transport_and_routes`):**
   - Executes post-movement `Transport` cargo tasks, chains planet `route_target` freighters, and rotates `repeat_orders` waypoint loops.
8. **Minefield Lifecycle (`resolve_mine_laying` -> `resolve_mine_detonation` -> `resolve_mine_decay` -> `resolve_mine_sweeping`):**
   - Stationary mine-laying (plus `Prt::Sd` Space Demolition mine-laying while moving) -> `Prt::Sd` remote mine detonation -> annual decay -> beam weapon mine-sweeping.
9. **Orbital Hull Repair, Fog-of-War Refresh & Year Advance (`repair_fleets_in_orbit` -> `refresh_all_intel` -> `year += 1`):**
   - Repairs damaged armor in orbit (`100%` at owned Starbase; `10%/yr` at Starbase-less owned colony, `20%/yr` for `Prt::Is` Inner Strength), stamps `PlanetIntel` (`last_seen_year`) and first-time survey logs, increments `universe.year`, and appends `log_history` (ring-buffered to `MAX_LOG_HISTORY = 120` per empire).

---

## 5. Core Gameplay Math & Rules Summary (Verified Against Classic *Stars! Strategy Guide* [SSG])

### 5.1 Colonies & the 4-Resource Economy
Every buildable item costs `Cost { resources, minerals: { ironium, boranium, germanium } }`:
- **Colonist Output:** Default `1 Resource` per `1,000` colonists/yr (`RaceConfig.colonists_per_res`; `Prt::Ar` orbital colonies produce `round(population * sqrt(max(tech.energy, 1)) / max(colonists_per_res, 100))`, minimum `1`).
- **Factories:** Base `{ resources: 10, germanium: 4 }` (configurable to `5..=25` Resources via `RaceConfig.factory_cost` and `3 kT` Germanium when `RaceConfig.factory_less_germ` is enabled in the Race Wizard), base `10` operable per `10,000` colonists producing `+10` Resources/yr (`Prt::Ar` cannot build surface factories or mines).
- **Mines:** Base `{ resources: 5 }`, base `10` operable per `10,000` colonists extracting `10 kT/yr` at `100%` concentration (depleting reserves toward `min 1%`, or `30%` effective floor on Homeworlds).
- **3-Axis Habitability & Terraforming:** `Environment { grav, temp, rad }` (`0..=100` ticks) evaluated via classic root-mean-square ideal-band math (`-45%..+100%`); directional dual-field terraforming (`±3%..±15%`, or `±30%` with `Lrt::Tt` Total Terraforming).

### 5.2 Six-Field Tech Tree & Miniaturization
- **Fields (`Level 0..=26`):** `Energy`, `Weapons`, `Propulsion`, `Construction`, `Electronics`, `Biotechnology`.
- **Research Cost Curve:** Classic 26-level *Stars!* exponential RP table (`50, 80, 130 ... 84,700` + `10 * total_tech_levels`), scaled by per-field `TechCostMod` (`0.5×` Cheap / `1.0×` Normal / `1.75×` Expensive; optional `RaceConfig.expensive_starts_at_3` starts Expensive fields at Level `3` [`4` for `Prt::Joat`], and `Lrt::Gr` Generalized Research yields `50%` active + `5×15%` side-field RP).
- **Component Miniaturization:** Cost (`resources` and `minerals`, min `1` if non-zero) drops by **4% per excess tech level** (using the *minimum* `empire_tech[field] - req[field]` margin across all non-zero required fields, capped at **75%**). With `Lrt::Bet` (Bleeding Edge Technology), newly unlocked parts (`0` excess levels) cost **2×**, then drop **5% per excess level** up to **80%**.

### 5.3 Custom Hulls, 153 Components & 10×10 Tactical Combat
- **Design Slots & Catalog:** Each empire has **24 Ship Design slots** + **10 Starbase Design slots**, drawing from **36 hulls** and **158 components** gated by tech levels and racial `Prt`/`Lrt` traits (`crates/sim_core/src/rules.rs`).
- **10×10 Battle Board (`crates/sim_core/src/combat.rs`):**
  - Identical `(empire_id, design_id)` mobile ships merge into a `TokenStack` with pooled shields (regenerated between separate battles, plus `+10%/round` mid-battle with `Lrt::Rs` Regenerating Shields) and continuous armor (ships die as `total_armor` crosses per-ship multiples).
  - Battle speed (`0.5..=2.5` in `0.25` steps; `0.0` for Starbases) drives **16 rounds × 4 movement quarter-phases** using Battle Plan tactics (`MaximizeDamage`, `Kite`, `MinimizeSelfDamage`, `Disengage` — fleeing or unarmed stacks escape after completing `7` movement steps on the board).
  - Weapons fire in descending Initiative order (ties broken via seeded `ChaCha8Rng`): beams hit shields first (`100%` hit rate, up to `10%` range falloff, sappers drain shields only, gatlings sweep all in-range enemies); torpedoes/missiles roll diminishing-returns accuracy from `(base_accuracy, computer_bonus - jammer)` (clamped `5%..99%`; misses deal `1/8` splash damage to shields) and split `50%` shield / `50%` armor per hit (`1` ship kill max per missile; once shields drop, standard torpedoes deal `100%` to armor while Capital Missiles deal `2×` damage).

### 5.4 Non-Cheating Tiered AI
`crates/sim_ai` (`ai.rs`, `ai_t1..t4.rs`, `ai_yards.rs`, `ai_freight.rs`, `barges.rs`) consumes strictly `PlayerView` across `Passive`, `Easy`, `Standard`, `Hard`, and `Expert` (plus frozen `sim_core::ai_legacy` and 4 single-strategy sparring bots).

All four playing levels share the same logic, so a lower level never makes mistakes a higher one has been taught to avoid. `Skill::of` in `ai_profile.rs` holds everything that separates them:

| Level | Ship designs | Ferries colonists from worlds at | Actions: busy / quiet / quiet while expanding |
|---|---|---|---|
| Easy | Basic, rarely updated | 85% full | 20 / 4 / 9 |
| Standard | Up to date, with a cheap battleship when ironium is short | 60% | 46 / 8 / 20 |
| Hard | Also answers enemy designs it has seen | 50% | 56 / 10 / 24 |
| Expert | As Hard | 46% | 90 / 15 / 40 |

Expert also flies barges (`barges.rs`): large freighters that loop from worlds with minerals to spare to its five busiest shipyards. A loop is one order, so it costs few actions. `Skill::barges` turns this on, and `AiTuningOverrides::barges` can set it at any level. `Ar` never flies them, because it has no factories.

An action is one order that changes something. Every fifth year is busy. `rhythm.rs` keeps the most pressing orders and drops the rest, which the AI plans again the next year. The caps make most of the difference in strength. Every level also builds a cheap fort over colonies within 150 ly of an enemy (`forts.rs`) and sends fleets through chains of stargates (`gates.rs`). The sparring bots have no cap, forts or chained gates.

---

## 6. Chunk 5 Sub-Specifications & Phase-Insertion Contracts

Every Chunk 5 feature MUST preserve `#[serde(default)]` backward deserialization across saved `turn_history` DAG snapshots and place empire UI inside `#modal-reports` rather than widening `.hud-bar` past `1280px`.

### 6.1 Chunk 5A — Living Galaxy (Wormholes, Mystery Trader & Random Events)
- **Toggles & AI Policy:** Wormholes (`enable_wormholes`) and Mystery Trader (`enable_mystery_trader`) are each independently toggleable at game creation and **off by default** to keep standard/AI-tuning games deterministic. AI empires ignore both features.
- **Wormholes (Shipped):** Paired endpoints `(A, B)` with stability states (*Rock Solid -> Volatile*); fleets with `WaypointTask::Wormhole` jump upon arriving at the target endpoint (`dist < 0.5` ly to `wp0`, endpoint within `2.0` ly) in **Step 3 Pass 1** via a dedicated RNG stream (`0x5748_4A4D`); endpoint drift (respecting `20` ly planet / `25` ly wormhole spacing), instability progression, and spontaneous creation/collapse run in **Step 9** via a domain-salted `ChaCha8Rng` (`0x574F_524D`), updating or clearing any fleet `Wormhole` waypoints and notifying the whole team on collapse. **Fog-of-War Rule:** Scanning Endpoint A reveals A's position and stability, **never** Endpoint B's coordinates until traversed (or B is independently scanned and linked).
- **Mystery Trader (Shipped):** Broadcasts course globally across space (hiding which other empires have traded via `MysteryTraderView.you_traded`); moves in **Step 3**; absorbs qualifying mineral-laden fleets (`>= min_minerals` within `2.5` ly) explicitly ordered with `WaypointTask::InterceptTrader` prior to Step 4 combat to award unique tech leaps or Mystery Trader exclusive components (`LangstonShell`, `EnigmaPulsar`, `AntiMatterTorpedo`, `AlienMiner`, `MegaPolyShell`).
- **Random Events (Planned):** Ancient artifacts and comet/environmental events.
- **Random Events & Ancient Artifacts:** Planet artifacts discoverable only upon colonization, orbit, or penetrating scan (`pen_scanner_range` / `ScannerSource.pen_range`); environmental/comet events gated by game creation option and resolved via isolated `ChaCha8Rng` sub-streams.

### 6.2 Chunk 5B — Diplomacy, Alliances & Shared-Intel Lifecycle
- **Postures:** Asymmetric per-empire relation map `BTreeMap<EmpireId, DiplomaticPosture>` (`Enemy` [default], `Neutral`, `Friend`, `Ally`), updated in **Step 1 (`apply_orders`)** before movement/patrols/combat.
- **Phase Interactions:**
  - *Step 3 (Patrols & Stargates):* Patrols only auto-intercept `Enemy` fleets (or `Neutral` if Battle Plan targets all); mutual `Ally` status permits friendly Stargate use if classic option enabled.
  - *Step 4 & 5 (Combat, Bombing & Invasions):* Combat triggers only when mutually hostile (`Enemy` or attacked); `Ally` stacks co-defend; orbital bombing/invasion blocked against `Friend`/`Ally`.
  - *Step 8 & 9 (Minefields, Repair & Intel):* Mutual `Ally` fleets traverse each other's minefields safely, receive Starbase repair/refuel (`repair_fleets_in_orbit`), and share scanner vision during `refresh_all_intel` (stamping timestamped `PlanetIntel` snapshots that persist if the alliance ends, while live scanner sharing halts immediately on downgrade).
- **Fog-of-War Directory Rule:** Diplomacy UI projects a sanitized `ContactEmpireView` **only for empires after first contact** (scanner contact, battle, or shared border) — never exposing another empire's raw `Empire`, hidden hab/economy sliders, or current tech levels.

### 6.3 Chunk 5C — Multiuser Auth, Async Multi-Human Play & Fixed Teams (Shipped)
- **SQLite Schema Extension (`crates/server/src/db.rs`):** Preserve `games.human_empire_id` (default `1`) for instant solo compatibility while adding:
  - `game_seats (game_id INTEGER, empire_id INTEGER, is_human INTEGER, seat_token_hash TEXT, submitted_turn_id INTEGER, staged_orders_json TEXT, PRIMARY KEY (game_id, empire_id))`
- **Turn Submission Barrier (`POST /api/games/:id/turn`):**
  - Marks the authenticated caller's seat `submitted_turn_id = current_turn_id` and saves their `staged_orders_json`.
  - When `human_seat_count == 1` (solo), resolves AI + `resolve_turn()` immediately in one click (existing behavior).
  - When `human_seat_count > 1`, returns `"waiting_for_players"` status until all `is_human = 1` seats have submitted for `current_turn_id`, then resolves all human + AI `EmpireOrders` atomically into a new `turn_history` child node.
- **Multiplayer Authority Locks (`crates/server/src/api.rs`):** When `human_seat_count > 1`, require per-seat bearer token on `GET /api/games/:id` and order/fleet/design mutations, disable raw `GET /api/games/:id/export` (which contains unfiltered `UniverseState`), and restrict Turn-DAG `POST /api/games/:id/checkout` rewinds to finished games or host-admin recovery.
