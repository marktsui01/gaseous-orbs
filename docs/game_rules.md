# Gaseous Orbs! — Bot Author's Game Rules, Stock PRTs & Catalog Reference

> Companion to [arena_api.md](arena_api.md) (HTTP API & WASM ABI) and [bot_protocol_schema.md](bot_protocol_schema.md) (exact `PlayerView` & `EmpireOrders` JSON schemas).
>
> For full mathematical details and edge cases, refer to [crates/sim_core/src/rules.rs](../crates/sim_core/src/rules.rs), [crates/sim_core/src/turn.rs](../crates/sim_core/src/turn.rs), and [crates/sim_core/src/combat.rs](../crates/sim_core/src/combat.rs).

---

## Contents
1. [Annual Turn Resolution Pipeline](#1-annual-turn-resolution-pipeline)
2. [Victory Conditions & Scoring Formula](#2-victory-conditions--scoring-formula)
3. [Core Economy, Habitability, Tech & Combat Rules](#3-core-economy-habitability-tech--combat-rules)
4. [Stock PRT Presets (Arena Races)](#4-stock-prt-presets-arena-races)
5. [Lesser Racial Traits (LRTs) Reference](#5-lesser-racial-traits-lrts-reference)
6. [`GET /api/catalog` Structure & Sample](#6-get-apicatalog-structure--sample)

---

## 1. Annual Turn Resolution Pipeline

Every year (`year = 2400 + turn_index`), all empires submit `EmpireOrders` simultaneously and `sim_core::turn::resolve_turn` executes **9 strict sequential phases**. Phase boundaries matter tactically:

| Step | Phase | Bot-Critical Semantics |
| :---: | :--- | :--- |
| **1** | **Apply Orders & Waypoint-0 Pre-Move Tasks** | Applies research settings, `new_designs`, `planet_routes`, `planet_packet_orders`, `planet_queues`, `delete_designs`, `fleet_waypoints`, `fleet_battle_plans`, `fleet_repeat_orders`, `fleet_ops` (`Merge`/`Split`/`TransferCargo`/`TransferFuel`/`TransferSalvage`), and `fleet_renames`. Then executes **Waypoint 0** orbital `Scrap`, `LoadMinerals`, `UnloadAll`, `CargoTransfer`, and `Transport` **before** packets impact or fleets move (enabling pre-packet evacuation; hostile ground-invasion colonist drops are deferred to Step 5). |
| **2** | **In-Flight Mineral Packets** | Packets launched on prior turns fly `warp²` ly/yr, suffer overdrive decay, and are caught by destination Mass Drivers or strike planets kinetically **before** fleets depart. |
| **3** | **Simultaneous Fleet Movement** | **Pre-pass:** returning patrol fleets re-check their anchor zone. **Pass 1:** non-intercept fleets fly `warp²` ly/yr (consuming fuel along per-engine curves; ramscoops generate fuel below `free_warp`), execute 1-turn `Stargate` and `Wormhole` jumps, refuel at owned Starbases, and roll minefield collisions. **Pass 2:** stationary `Patrol` fleets scramble onto nearby enemies, then `target_fleet_id` intercepts move toward visible targets. Mystery Trader trades resolve right after movement. |
| **4** | **Space Combat (`10×10` Board)** | Any `0.5`-ly cell (`round(x * 2), round(y * 2)`) containing mutually hostile forces with at least one **armed mobile fleet** runs deterministic `10×10` tactical combat (Starbases do not ambush unarmed scouts/freighters alone). Destroys ships, drops `1/3` mineral salvage onto the orbited planet or into deep space, and clears intercepts whose targets died. |
| **4b** | **Stationary Remote Mining** | Stationary fleets with `WaypointTask::RemoteMine` extract minerals onto the surface of unowned planets (or AR's own planets). Runs after combat so destroyed miners do not mine. |
| **5** | **Colonization, Bombardment, Arrival Scrap & Ground Invasion** | Runs in 3 sub-passes: (a) arrival `Scrap`, `Colonize`, orbital `Bombard`, and `StealCargo`; (b) stationary `Ca` `OrbitalAdjuster` terraforming/de-terraforming; (c) **ground invasion** (`UnloadAll`/`CargoTransfer`/`Transport` colonist drops onto undefended enemy worlds — requires no enemy Starbase and no armed enemy orbiters). Bombing softens defenses before troops land. |
| **6** | **Planet Economy, Research & Same-Turn Packets** | Per planet: **Mining** → **Population Growth / Crowding / Hostile Die-Off** → **Gross Resources & `research_pct` cut** → **Manual Queue** (top-down, persisting `partial_paid`) → **`Auto*` Queue items** → **Unspent resources spill into Research**. Globally: spawn built ships, apply Research & Tech level-ups (`Gr` split, `Ss` tech spying, `Ca` instant terraforming), then newly launched packets fly **`0.5 × warp²` ly** so point-blank packets can hit the same turn. |
| **7** | **Waypoint-1 Arrival Transport, Routes & Repeat Loops** | Executes post-movement `Transport` tasks at arrival waypoints, chains planet `route_target` auto-routes, and rotates `repeat_orders` loops. |
| **8** | **Minefield & Salvage Lifecycle** | Stationary mine laying (plus moving mine laying for `Sd`) → `Sd` `detonate_minefields` → annual mine decay → beam-weapon mine sweeping → deep-space salvage decay (`max(10%, 10 kT)` per mineral/yr). |
| **9** | **Hull Repair, Living Galaxy, Intel Refresh & Year Advance** | Repairs fleet armor (`100%/yr` at owned Starbase; `10%/yr` at Starbase-less owned planet, `20%/yr` for `Is`), updates wormholes/Mystery Traders, refreshes `PlanetIntel` and fog-of-war, increments `year += 1`, and appends `log_history` (ring buffer of last `120` events). |

---

## 2. Victory Conditions & Scoring Formula

### Arena Match End Conditions (`crates/arena_core/src/scoring.rs`)
A 1v1 Arena game ends when any of the following triggers:
1. **Elimination:** Only one empire owns any planets (that empire wins), or neither owns any planets (draw).
2. **Early Resource Dominance:** One empire holds `>= 10×` the opponent's `annual_resources` (with strictly positive resources) for **10 consecutive turns**.
3. **Turn Cap:** `year >= 2400 + max_turns` (default `500` turns, i.e. year `2900`). Higher `score` wins; equal `score` is a draw.
4. **5 Consecutive Faults:** Automatic forfeit loss (`forfeited = true`).

### Empire Score Formula (`compute_empire_turn_stats` in `crates/sim_core/src/rules.rs`)
Because timeouts and `1–1` mirrored-pair margin bonuses (`>= +0.25` normalized margin awards `0.75` instead of `0.50`) depend directly on `score`, knowing the exact formula matters:

```text
score = res_pts + planet_pts + tech_pts + ship_pts
```

| Term | Formula |
| :--- | :--- |
| `res_pts` | `floor(annual_resources / 30)` |
| `planet_pts` | `owned_planets * 3 + starbases * 3` |
| `tech_pts` | Sum across all 6 fields for each attained level `k = 1..=level`: `1` pt (`k = 1..=9`), `2` pts (`10..=13`), `3` pts (`14..=16`), `4` pts (`17..=23`), `6` pts (`24..=26`) |
| `ship_pts` | `floor(min(unarmed_ships, owned_planets) / 2) + min(escort_ships, owned_planets * 2) * 2 + capital_ships * 6` |

- **Ship score classes:** Unarmed (`weapons.is_empty()`), Escort (armed & `mass < 150 kT`), Capital (armed & `mass >= 150 kT`).
- **Normalized margin:** `(bot_score - opp_score) / (bot_score + opp_score + 1)`.

---

## 3. Core Economy, Habitability, Tech & Combat Rules

### 3.1 Planets, Habitability & Population Growth
- **3-Axis Environment:** `Environment { grav, temp, rad }`, each in `0..=100` ticks.
- **Habitability (`-45..=100`):**
  - If any non-immune axis is outside `[min, max]`, `hab = -min(45, sum_axes(min(15, dist_outside)))`.
  - If all axes are inside `[min, max]`, let `d = |v - center| / half_width` (`0..=1`, `0` if immune):
    `hab = clamp(round(sqrt(mean(100 * (1 - d))²) * prod_{d > 0.5}(1 - (d - 0.5))), 1, 100)`.
  - `PlayerView.planet_reports` pre-computes `hab_now`, `hab_after_terraform`, `terraformed_env`, and `max_pop` for every surveyed planet.
- **Max Population (`planet_max_pop`):**
  - **Standard races:** `25,000` if `hab <= 0`, else `(hab / 100) * 1,000,000`, multiplied by `0.5×` (`He`), `1.2×` (`Joat`), and `1.1×` (`Lrt::Obrm`).
  - **`Ar` (Alternate Reality) orbital colonies:** determined by Starbase hull (`OrbitalFort: 250k`, `SpaceDock: 500k`, `OrbitalStarbase: 1M`, `UltraStation: 2M`, `DeathStar: 3M`), `×1.1` if `Obrm`.
- **Annual Growth:**
  - `hab <= 0`: colony suffers die-off of `max(100, ceil(pop * |hab| / 1000))` per year until wiped out.
  - `hab > 0`: effective `base_rate = (growth_rate * (2 if He else 1) / 100) * (hab / 100)`.
    - `pop / max_pop <= 0.25`: full rate (`pop * base_rate`).
    - `0.25 < pop / max_pop <= 1.0`: quadratic crowding `pop * base_rate * (16/9) * (1 - pop / max_pop)²`.
    - `pop / max_pop > 1.0`: overcrowding die-off `ceil((pop - max_pop) * 0.04)`.

### 3.2 Resources, Mining & Production
- **Gross Resources (`planet_gross_resources`):**
  - **Standard races:** `max(1, pop / colonists_per_res) + floor(operated_factories * factory_output / 10)`, where `operated_factories = min(factories, max(1, pop * factory_operable / 10_000))`.
  - **`Ar` orbital colonies:** `max(1, ceil((max(hab, 25) / 10) * sqrt(prod_pop * max(tech.energy, 1) / max(colonists_per_res, 100))))`, where population above `max_pop` counts at half efficiency (capped at `2 × max_pop`).
- **Mining & Depletion:**
  - **Standard races:** `operated_mines = min(mines, max(1, pop * mine_operable / 10_000))`, extracting `floor(operated_mines * mine_output * eff_conc / 1000)` kT/yr per mineral.
  - **`Ar` orbital colonies:** innate mining rate `floor(sqrt(pop / 100))` mines at `mine_output = 10` (plus `Ar` can remote-mine its own worlds).
  - **Concentration floor & depletion:** Homeworlds have an effective concentration floor of **`30%`** (colonies: **`1%`**). Every `max(1, 12_500 / conc)` mine-years drops concentration by `1%`.
- **Shipbuilding & Starbases:**
  - Ships require an orbital Starbase whose `dock_capacity` covers the ship's mass (`None` = unlimited; `OrbitalFort` has `Some(0)` so it cannot build ships; `SpaceDock` has `Some(200)`).
  - **Manual vs `Auto*` queue:** Manual items execute top-down and retain `partial_paid` across turns; if a manual item stalls (missing resources, minerals, or Starbase dock), manual building pauses for the turn and any `Auto*` items below it still attempt to build with remaining resources/minerals. Unspent planetary resources automatically spill over into the empire's Research pool.
  - **Standard structure costs** (before racial modifiers): Mine `5R`, Factory `10R + 4G` (`3G` if `factory_less_germ`), Defense `15R + 5I + 5B + 5G` (`9R + 3I + 3B + 3G` for `Is`; cap `100` defenses), Planet Scanner `50R + 10I + 10B + 70G`, Terraform `100R` (`70R` with `Tt`), Mineral Alchemy `100R` (`25R` with `Ma`; produces `+1 kT` each of I/B/G).
  - **Design slot limits:** Up to **24 Ship designs** and **10 Starbase designs** per empire.

### 3.3 Research & Miniaturization
- **6 Tech Fields (`0..=26`):** `Energy`, `Weapons`, `Propulsion`, `Construction`, `Electronics`, `Biotechnology`.
- **Level Cost:** `CLASSIC_TECH_BASE_COSTS[next_level - 1] + 10 * sum(all_current_levels)` (`50, 80, 130, 210, 340, 550, 890, 1440, 2330, 3770, 6100, 9870, 13850, ..., 84700`), scaled by `TechCostMod`: `Cheap = ceil(0.5×)`, `Normal = 1.0×`, `Expensive = floor(1.75×)`.
- **Miniaturization:** For every excess tech level above a component/hull's required tech (using the *minimum* margin across all non-zero required fields), cost drops by **`4%/level`** up to **`75%`** (with `Lrt::Bet`: `2×` cost at `0` excess, then `-5%/level` up to **`80%`**).

### 3.4 Movement, Fuel, Cargo & Scrapping
- **Speed:** A fleet moves up to `warp²` ly/yr (`warp` clamped to `1..=10`). Cargo uses `minerals.total() + ceil(cargo_colonists / 100)` kT (`100 colonists = 1 kT`).
- **Fuel:** Per ship stack, `ceil((dry_mass + cargo_share) * fuel_eff[warp - 1] * dist / 20_000)` mg (`×0.85` with `Lrt::Ife`). Fleets out of fuel drop to `free_warp` (usually `1`, higher on ramscoops). Ramscoop engines travelling below `free_warp` generate `10 * (free_warp - warp) * engines` mg/yr.
- **Scrapping (`WaypointTask::Scrap`):**
  - At own Starbase: `75%` hull minerals (`90%` minerals + `70%` resources with `Lrt::Ur`).
  - At own planet without Starbase or in deep space: `33%` hull minerals (`45%` with `Lrt::Ur`). Cargo minerals are always recovered `100%`.

### 3.5 Tactical Combat, Defenses, Ground Invasion & Minefields
- **`10×10` Battle Board (`combat.rs`):** Up to **16 rounds × 4 movement quarter-phases**. Same `(empire_id, design_id)` ships merge into one `TokenStack`. Weapons fire in descending Initiative order:
  - **Beams:** `100%` hit, up to `10%` range falloff; hit shields first, then armor. Sappers hit shields only; Gatlings hit every enemy in range.
  - **Torpedoes / Missiles:** Hit probability uses `net = computer_bonus - enemy_jammer` (`base + (1 - base) * min(net, 1)` if `net >= 0`, else `base * max(1 + net, 0)`), clamped to `[0.01, 1.00]` (misses splash `1/8` damage to shields). Hits split `50%` shield / `50%` armor; once shields drop, Capital Missiles deal `2×` armor damage.
  - **Disengaging:** Stacks using `BattleTactic::Disengage` (or unarmed stacks) escape after `7` moves on the board.
- **Planetary Defenses & Ground Invasion:**
  - Defense coverage `cov = clamp(1 - (1 - step)^min(defenses, 100), 0, 0.98)` where `step` scales with Energy tech (`0.0099` at E<5 or `Wm`, `0.0199` at E5, `0.0239` at E10, `0.0299` at E16, `0.0379` at E23).
  - Ground combat: `atk_power = troops * 1.1 * (1.65 if Wm else 1.0)` vs `def_power = defenders * (1 + 1.5 * cov) * (2.0 if Is else 1.0)`. `Ar` cannot ground-invade (`ArSurfaceTroopsPerished`), and `Ar` orbital colonies cannot be ground-invaded or bombed (destroy their Starbase instead).
- **Cloaking & Detection (`visibility.rs`):**
  - A fleet's cloak is the mass-weighted average of its ships' cloak points (cargo counts as uncloaked mass, except for `Ss`). Scanners see it at `range * (1 - cloak)`. Mineral packets are never cloaked.
  - `TransportCloak` does nothing on a design that mounts weapons.
  - A fleet scans with its best scanning design, and detects with the design that mounts the most Tachyon Detectors (`n`). Extra ships of a kind add nothing. Detectors multiply enemy cloak by `max(0.95^sqrt(n), 0.81)`.
  - An `Sd` minefield sees each fleet inside it (not in orbit) with a yearly chance of `100% - cloak`.
- **Minefields (`radius = sqrt(mines)`):**

  | Mine Type | Safe Warp | Hit Chance / ly / warp over | Damage / ship (Normal / Ramscoop) | Min Fleet Damage (Normal / Ramscoop) |
  | :--- | :---: | :---: | :---: | :---: |
  | `Standard` | 4 | `0.3%` | `100` / `125` | `500` / `600` |
  | `Heavy` | 6 | `1.0%` | `500` / `600` | `2,000` / `2,500` |
  | `SpeedTrap` | 5 | `3.5%` | `0` / `0` (stops fleet) | `0` / `0` |

---

## 4. Stock PRT Presets (Arena Races)

All Arena matches use the 10 stock PRT presets defined in `sim_core::rules::race_preset` (`crates/sim_core/src/rules.rs`) and spawned by `sim_core::galaxy::generate_galaxy_with_custom_races` (`crates/sim_core/src/galaxy.rs`).

Every empire starts in **year `2400`** with:
- A Homeworld at `100%` ideal environment, mineral concentrations `(85, 85, 85)`, surface `(350 I, 280 B, 260 G)`, `10` mines, `10` factories, a planetary scanner, and an `OrbitalStarbase` (except `Ar`, which has `0` mines/factories/scanner and an orbital colony).
- **Comparable surroundings** (`crates/sim_core/src/fair_start.rs`): the generator aims to keep the best outer seat's nearby worlds within about `1.25x` of the worst's, by moving some homes to another star (homes end up at most `20%` closer together) and swapping environments between unowned worlds. It never looks at the players' races, so a narrow or off-centre habitat range still finds fewer habitable worlds. With 5+ players, seats near the middle of the map are not moved and keep most of their extra worlds, because they can be attacked from every side.
- `1` Scout + `1` Colony Ship carrying `2,500` colonists (plus PRT/LRT extras noted below).
- Base population `25,000` (`17,500` with `Lsp`); `It` and `Pp` split starting population `80% / 40%` across **2 starting planets** on maps with `>= 36` stars (all Arena maps).

| PRT | Name | Starting Tech `(E,W,P,C,El,B)` | Stock LRTs | Hab Range (G/T/R) | Growth / Econ Overrides | Extra Starting Assets (Arena Maps) | Signature PRT Mechanics |
| :---: | :--- | :---: | :--- | :---: | :--- | :--- | :--- |
| **`He`** | Hyper-Expansionist | `0,0,1,0,0,0` | `Ife`, `Obrm`, `Lsp` | `14..86` | `17%` (**×2** = `34%` eff), fac cost `9`, `12` fac/10k, mine out `11` | `17,500` pop; `Mini-Colony` (`SettlersDelight` ramscoop) | **2× pop growth**, **0.5× max pop**, `MiniColonyShip` + `MetaMorph` hulls + `SettlersDelight` engine. Cannot use Stargates. |
| **`Ss`** | Super-Stealth | `0,0,1,0,5,0` | `Ife`, `Rs`, `Ce`, `Obrm` | `15..85` | `16%`, fac cost `9`, `11` fac/10k; Cheap `El`, Exp `B` | `FuelMizer` scout | **+300 innate cloak pts** (~`75%` cloak) on all ships & Starbases, cargo doesn't reduce cloak, **`StealCargo`** raids (`PickPocket`/`RobberBaron` scanners), **+50% tech-spying RP** from other living empires, `Rogue`/`StealthBomber` hulls, safe mine warp `+1`. |
| **`Wm`** | War Monger | `1,6,1,0,0,0` | `Rs`, `Obrm` | `15..85` | `16%`, fac out `11`, `12` fac/10k; Cheap `W`, Exp `B` | — | **Weapons cost 75%**, **+0.5 battle speed** (`+2` quarters), **1.65× ground attack**, `BattleCruiser`/`Dreadnought` hulls & `Blunderbuss`/`AntiMatterPulverizer`. Defenses capped at tier-1 step (`0.0099`). |
| **`Ca`** | Claim Adjuster | `1,1,1,2,0,6` | `Tt`, `Obrm` | `18..82` | `16%`, fac cost `9`; Cheap `B`, Exp `W` | — | **Instant free terraforming** on colonization, capture, and tech-cap increase; `OrbitalAdjuster` passive terraforming / hostile de-terraforming; abandoned/lost planets revert to `original_env`. |
| **`Is`** | Inner Strength | `0,0,0,0,0,0` | `Rs`, `Gr`, `Ce`, `Obrm` | `15..85` | `16%`, fac out `11`, fac cost `9`, mine out `12` | — | **2× ground defense**, **2× planetary repair** (`20%/yr`), cheaper defenses (`9R/3I/3B/3G`), freighters grow colonists in transit (`0.5×` rate), `SpeedTrap` mines, `SuperFuelXport` hull. Weapons cost `125%`, no Smart bombs. |
| **`Sd`** | Space Demolition | `0,0,2,0,0,2` | `Rs`, `Isb`, `Obrm` | `15..85` | `15%`, fac out `11`; Cheap `P`, Exp `B` | Extra `Mini-Mine Layer` fleet | **Lay mines while moving**, **remote mine detonation** (`detonate_minefields`), safe mine warp `+2`, `MiniMineLayer`/`SuperMineLayer` hulls & `Heavy`/`SpeedTrap` dispensers. |
| **`Pp`** | Packet Physics | `4,0,0,0,0,0` | `Isb`, `Obrm` | `15..85` | `16%`, `11` fac/10k, mine out `12`; Cheap `E`, Exp `B` | **2nd planet** (`10k` pop, `OrbitalFort` + `MassDriver5`) + 2nd Scout; HW SB has `MassDriver5` | **0% mineral overhead** on packets (vs 10%), **half overdrive packet decay**, **packets penetrate-scan `warp²` ly** in flight, `MassDriver` / `UltraDriver` access. |
| **`It`** | Interstellar Traveler | `0,0,6,5,0,0` | `Ife`, `Isb`, `Obrm`, `Ce` | `15..85` | `16%`, fac cost `9`, mine out `11`; Cheap `P`, Exp `W` | **2nd planet** (`10k` pop, `OrbitalFort` + `Stargate100To250`) + 2nd Scout; HW SB has `Stargate100To250`; `FuelMizer` scout | **Stargates cost 75%**, can gate cargo/colonists safely, exclusive Stargates (`AnyTo300`, `AnyTo800`, `100ToAny`, `AnyToAny`). Packets always suffer `>= 10%` decay. |
| **`Ar`** | Alternate Reality | `1,0,0,0,3,3` | `Arm`, `Isb`, `Ma`, `Ce`, `Lsp` | `13..87` | `17%`, `970` col/res; Cheap `E`, Exp `El,B` (starts at 3) | `17,500` pop; **2 `Midget Miner` ships**; `Orbital Seeder` colony ship; `0` surface mines/fac/scanner | **Lives on Starbases** (`is_orbital_colony: true`, immune to bombing & ground invasion; colony collapses if Starbase dies). Energy-based resource formula, innate `sqrt(pop/100)` mining & `sqrt(pop/10)` scanner, can remote-mine own worlds, `DeathStar` hull, `20%` Starbase discount. Cannot build surface mines/factories/defenses/scanners; colonists lose `3%/yr` in transit. |
| **`Joat`** | Jack of All Trades ("Humanoid") | `3,3,3,3,3,3` | *(none)* | `15..85` | `15%`, default econ (`1000` col/res, `10/10/10` fac, `10/5/10` mine) | `Medium Freighter` design unlocked | **Starts at Tech 3 in all 6 fields**, **+20% max pop**, **intrinsic penetrating scanner** on `Scout`/`Frigate`/`Destroyer` (`40 × El` normal, `20 × El` pen). |

---

## 5. Lesser Racial Traits (LRTs) Reference

| LRT | Name | Gameplay Effect |
| :---: | :--- | :--- |
| `Ife` | Improved Fuel Efficiency | `-15%` fuel burn (`×0.85`), `+1` starting Propulsion tech, unlocks `FuelMizer` & `GalaxyScoop`. |
| `Tt` | Total Terraforming | Terraform cost `70R` (vs `100R`), unlocks Bio-only Total Terraforming up to `±30` ticks on all 3 axes. |
| `Arm` | Advanced Remote Mining | Starts with `2` `MidgetMiner` ships; unlocks `MidgetMiner`/`Miner`/`MaxiMiner`/`UltraMiner` and higher Robo-Miners. |
| `Isb` | Improved Starbases | `-20%` Starbase cost, `+40` innate Starbase cloak pts, unlocks `SpaceDock` & `UltraStation`. |
| `Gr` | Generalized Research | Active research field gets `50%` of RP; the other 5 fields each receive `15%` (total `125%` RP efficiency). |
| `Ur` | Ultimate Recycling | Scrapping at own Starbase recovers `90%` minerals + `70%` resources (`45%` minerals elsewhere). |
| `Ma` | Mineral Alchemy | `MineralAlchemy` costs `25R` (vs `100R`). |
| `Rs` | Regenerating Shields | `+40%` ship shields, regenerates `+10%` shields per battle round; component armor halved (`50%`). |
| `Nrse` | No Ram Scoop Engines | Forbids ramscoop engines; unlocks `Interspace10`. |
| `Ce` | Cheap Engines | Engines cost `50%`, but `10%` stall chance per turn when flying faster than Warp `6`. |
| `Obrm` | Only Basic Remote Mining | `+10%` max population; forbids non-basic mining hulls/components. |
| `Nas` | No Advanced Scanners | `2×` normal scanner range on planets/Starbases; forbids penetrating scanners (`pen_range = 0`). |
| `Lsp` | Low Starting Population | Starts with `17,500` base population (instead of `25,000`). |
| `Bet` | Bleeding Edge Technology | Newly unlocked parts (`0` excess tech) cost `2×`, but miniaturize at `5%/level` up to `80%` (vs `4%` / `75%`). |

---

## 6. `GET /api/catalog` Structure & Sample

`GET /api/catalog` (public, no authentication required) returns all static hulls, components, trait gates, stock race presets, and base build costs.

### Top-Level Fields (`CatalogResponse`)
- `hulls`: `[HullSpec]` (`36` hulls, including `5` Starbase hulls)
- `components`: `[ComponentSpec]` (`158` components, including `5` Mystery Trader exclusives — non-researchable, unlocked via Mystery Trader trade only; disabled in standard Arena)
- `hull_traits`: `{ "<HullId>": TraitReq }`
- `component_traits`: `{ "<ComponentId>": TraitReq }`
- `race_presets`: `[RaceConfig]` (all `10` stock PRT presets)
- `mine_cost`, `factory_cost`, `defense_cost`, `planet_scanner_cost`, `terraform_cost`, `alchemy_cost`: `Cost`
- `packet_costs`: `{ "PacketIronium" | "PacketBoranium" | "PacketGermanium" | "PacketMixed": Cost }`
- `tech_fields`: `["Energy", "Weapons", "Propulsion", "Construction", "Electronics", "Biotechnology"]`
- `mystery_trader_components`: `["LangstonShell", "EnigmaPulsar", "AntiMatterTorpedo", "AlienMiner", "MegaPolyShell"]`

### Representative Excerpt
```json
{
  "hulls": [
    {
      "id": "Scout",
      "name": "Scout",
      "req_construction": 0,
      "base_mass": 8,
      "base_armor": 20,
      "base_initiative": 1,
      "cargo_capacity": 0,
      "fuel_capacity": 50,
      "fuel_gen_per_year": 0,
      "cost": { "resources": 10, "minerals": { "ironium": 4, "boranium": 2, "germanium": 4 } },
      "is_starbase": false,
      "dock_capacity": null,
      "slots": [
        { "slot_type": "Engine", "allowed_types": ["Engine"], "max_count": 1, "required": true },
        { "slot_type": "Scanner", "allowed_types": ["Scanner"], "max_count": 1, "required": false },
        { "slot_type": "General", "allowed_types": ["General"], "max_count": 1, "required": false }
      ]
    },
    {
      "id": "OrbitalStarbase",
      "name": "Orbital Starbase",
      "req_construction": 0,
      "base_mass": 0,
      "base_armor": 500,
      "base_initiative": 14,
      "cargo_capacity": 0,
      "fuel_capacity": 0,
      "fuel_gen_per_year": 0,
      "cost": { "resources": 600, "minerals": { "ironium": 120, "boranium": 80, "germanium": 250 } },
      "is_starbase": true,
      "dock_capacity": null,
      "slots": ["... 12 HullSlotDef entries ..."]
    }
  ],
  "components": [
    {
      "id": "QuickJump5",
      "name": "Quick Jump 5",
      "req_tech": { "energy": 0, "weapons": 0, "propulsion": 0, "construction": 0, "electronics": 0, "biotechnology": 0 },
      "mass": 4,
      "cost": { "resources": 3, "minerals": { "ironium": 3, "boranium": 0, "germanium": 1 } },
      "allowed_slots": ["Engine"],
      "kind": {
        "Engine": {
          "ideal_warp": 5,
          "free_warp": 1,
          "is_ramscoop": false,
          "is_radiating": false,
          "fuel_eff": [0, 25, 100, 100, 100, 180, 500, 800, 900, 1080]
        }
      }
    },
    {
      "id": "Laser",
      "name": "Laser",
      "req_tech": { "energy": 0, "weapons": 0, "propulsion": 0, "construction": 0, "electronics": 0, "biotechnology": 0 },
      "mass": 1,
      "cost": { "resources": 5, "minerals": { "ironium": 0, "boranium": 6, "germanium": 0 } },
      "allowed_slots": ["Weapon", "General"],
      "kind": {
        "Beam": { "range": 1, "damage": 10, "initiative": 9, "is_gatling": false, "is_sapper": false }
      }
    }
  ],
  "hull_traits": {
    "MiniColonyShip": { "req_prt": "He", "or_prt": null, "forbidden_prts": [], "req_lrt": null, "forbidden_lrt": null }
  },
  "component_traits": {
    "FuelMizer": { "req_prt": null, "or_prt": null, "forbidden_prts": [], "req_lrt": "Ife", "forbidden_lrt": null }
  },
  "mine_cost": { "resources": 5, "minerals": { "ironium": 0, "boranium": 0, "germanium": 0 } },
  "factory_cost": { "resources": 10, "minerals": { "ironium": 0, "boranium": 0, "germanium": 4 } },
  "defense_cost": { "resources": 15, "minerals": { "ironium": 5, "boranium": 5, "germanium": 5 } },
  "planet_scanner_cost": { "resources": 50, "minerals": { "ironium": 10, "boranium": 10, "germanium": 70 } },
  "terraform_cost": { "resources": 100, "minerals": { "ironium": 0, "boranium": 0, "germanium": 0 } },
  "alchemy_cost": { "resources": 100, "minerals": { "ironium": 0, "boranium": 0, "germanium": 0 } },
  "packet_costs": {
    "PacketIronium": { "resources": 10, "minerals": { "ironium": 110, "boranium": 0, "germanium": 0 } },
    "PacketBoranium": { "resources": 10, "minerals": { "ironium": 0, "boranium": 110, "germanium": 0 } },
    "PacketGermanium": { "resources": 10, "minerals": { "ironium": 0, "boranium": 0, "germanium": 110 } },
    "PacketMixed": { "resources": 10, "minerals": { "ironium": 44, "boranium": 44, "germanium": 44 } }
  },
  "tech_fields": ["Energy", "Weapons", "Propulsion", "Construction", "Electronics", "Biotechnology"],
  "mystery_trader_components": ["LangstonShell", "EnigmaPulsar", "AntiMatterTorpedo", "AlienMiner", "MegaPolyShell"]
}
```
