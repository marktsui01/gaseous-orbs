# Gaseous Orbs! — Bot Turn Protocol Schema & Order Cheat Sheet (v1)

> Companion to [arena_api.md](arena_api.md) (HTTP API & WASM ABI) and [game_rules.md](game_rules.md) (turn pipeline, scoring, stock PRTs & `/api/catalog`).
>
> - **Machine-readable JSON Schema (Draft 2020-12):** [bot_protocol.schema.json](bot_protocol.schema.json) (`#/$defs/BotTurnRequest` & `#/$defs/BotTurnResponse`)
> - **Checked-in example payloads (CI-verified):**
>   - [examples/bot_turn_request.json](examples/bot_turn_request.json)
>   - [examples/bot_turn_response.json](examples/bot_turn_response.json)
> - **Canonical Rust definitions:** [crates/arena_core/src/protocol.rs](../crates/arena_core/src/protocol.rs) and [crates/sim_core/src/state.rs](../crates/sim_core/src/state.rs)

---

## Serialization Conventions (Important for Non-Rust Bots)

1. **Stringified integer map keys:** Every Rust `BTreeMap<PlanetId, ...>`, `BTreeMap<FleetId, ...>`, `BTreeMap<DesignId, ...>`, `BTreeMap<EmpireId, ...>` serializes as a JSON object with **stringified integer keys**, e.g. `{"7": [...]}`.
2. **Externally-tagged Rust enums (Serde default):**
   - Unit variants serialize as bare strings: `"AutoFactory"`, `"Colonize"`, `"SameField"`.
   - Tuple variants serialize as single-key objects: `{"Ship": 3}`, `{"LoadAmount": 50}`, `{"Field": "Construction"}`.
   - Struct variants serialize as single-key objects wrapping a field object: `{"LayMines": {"pct": 100}}`, `{"Stargate": {"dest_planet_id": 2}}`.
3. **NDJSON framing for stdio & WASM bots:** Emit **one compact single-line JSON object terminated by `\n`** on `stdout` (pretty-printed multi-line JSON is only for readability in docs).
4. **Replacement vs. preservation semantics in `EmpireOrders`:**
   - All fields of `EmpireOrders` are optional (`#[serde(default)]`); `{}` is a valid no-op turn.
   - Omitting a planet/fleet ID from a map (`planet_queues`, `fleet_waypoints`, `fleet_battle_plans`, `fleet_repeat_orders`, `planet_routes`, `planet_packet_orders`) **preserves** that entity's previous setting.
   - Including an entity ID **replaces** its setting (`[]` clears a queue or waypoint list; `null` clears `planet_routes[id]` or `planet_packet_orders[id][0]`).
5. **Units:** Coordinates and distances are light-years (`f32`); minerals and ship mass are kilotons (`kT`); fuel is milligrams (`mg`); **colonists are raw headcount** (`100 colonists = 1 kT` of cargo).

---

## 1. Input: `BotTurnRequest` & `PlayerView`

See [examples/bot_turn_request.json](examples/bot_turn_request.json) for a full turn payload.

### 1.1 `BotTurnRequest`
| Field | Type | Notes |
| :--- | :--- | :--- |
| `protocol_version` | `u32` | Always `1`. |
| `match_id` | `string` | `arn_<series_id>_<game_index>`, stable for the game. |
| `game_index`, `total_games` | `usize` | 0-based game index and total games in the series. |
| `turn_index`, `year` | `u32` | `year = 2400 + turn_index`. |
| `time_budget_ms` | `u32` | `200` (advisory) for remote bots; `3000` (hard wall-clock failsafe) for WASM bots. |
| `fuel_budget` | `u64` (optional) | Present on WASM bots (`1000000000`); absent on remote bots. |
| `bot_state` | `string \| null` | Exact string returned last turn (`<= 65,536` UTF-8 bytes), or `null` on turn 0. |
| `view` | `PlayerView` | Fog-of-war filtered snapshot for your empire (`view.empire.id`). |

### 1.2 `PlayerView`
| Field | Type | Notes |
| :--- | :--- | :--- |
| `year` | `u32` | Current game year (`2400..`). |
| `width`, `height` | `f32` | Map dimensions in light-years. |
| `empire` | `Empire` | Your empire's race, tech, research progress, designs, and cached intel. |
| `teams` | `{ "<EmpireId>": TeamId }` | Team membership map (in 1v1 Arena, empires `1` and `2` are on separate teams). |
| `ally_stargates` | `{ "<PlanetId>": [max_mass, max_range] }` | Allied Stargates usable by your fleets. |
| `owned_planets` | `[Planet]` | Full authoritative state of every planet you own. |
| `planet_reports` | `[PlanetReportView]` | All planets in the galaxy (coordinates + name always known; `intel` is `null` if never scanned). |
| `owned_fleets` | `[Fleet]` | Full authoritative state of every fleet you own. |
| `scanned_fleets` | `[ScannedFleet]` | Currently visible enemy/allied fleets within scanner coverage. |
| `visible_minefields` | `[Minefield]` | Your minefields + enemy minefields within scanner range (`radius = sqrt(mines)`). |
| `visible_packets` | `[MineralPacket]` | Visible in-flight mineral packets. |
| `visible_salvage` | `[Salvage]` | Visible deep-space mineral salvage piles. |
| `enable_wormholes`, `visible_wormholes` | `bool`, `[WormholeEndpointView]` | Disabled (`false` / `[]`) in standard Arena games. |
| `enable_mystery_trader`, `mystery_traders` | `bool`, `[MysteryTraderView]` | Disabled (`false` / `[]`) in standard Arena games. |
| `recent_replays` | `[BattleReplay]` | `10×10` tactical battle logs from the previous turn's combats involving you. |
| `turn_log` | `[RenderedTurnLogEntry]` | Structured events from the most recent turn resolution. |
| `log_history` | `[RenderedTurnLogEntry]` | Rolling history of up to `120` recent events. |

### 1.3 Key `PlayerView` Nested Objects

- **`Empire`:** `id`, `name`, `race` (`RaceConfig`), `ai_difficulty`, `ai_cheese` (optional), `tech` (`TechLevels`: `{ energy, weapons, propulsion, construction, electronics, biotechnology }`), `research_field` (`TechField`), `research_pct` (`0..=100`), `research_invested` (`u32`), `research_progress` (`{ "<TechField>": u32 }`), `next_research` (`NextResearchPolicy`), `designs` (`[ShipDesign]`), `planet_intel` (`{ "<PlanetId>": PlanetIntel }`), `seen_designs` (`{ "<owner>:<id>": ShipDesign }`), `known_wormhole_links` (`[u32]`), `unlocked_mt_parts` (`[ComponentId]`).
- **`Planet` (`owned_planets`):** `id`, `name`, `x`, `y`, `concentrations` (`Minerals`), `surface` (`Minerals`), `env` (`Environment { grav, temp, rad }`), `original_env` (`Environment`), `is_homeworld` (`bool`), `is_orbital_colony` (`bool`), `owner` (`EmpireId | null`), `population` (`u32`), `mines` (`u32`), `factories` (`u32`), `defenses` (`u32`), `has_scanner` (`bool`), `mining_depletion_accum` (`Minerals`), `starbase` (`DesignId | null`), `route_target` (`PlanetId | null`), `packet_dest` (`PlanetId | null`), `packet_warp` (`u8`), `queue` (`[BuildQueueItem]`).
- **`PlanetReportView` (`planet_reports`):** `id`, `name`, `x`, `y`, `intel` (`PlanetIntel | null`), `in_scanner_range` (`bool`), `hab_now` (`i32 | null`, `-45..=100`), `hab_after_terraform` (`i32 | null`), `terraformed_env` (`Environment | null`), `max_pop` (`u32 | null`).
  - **`PlanetIntel`:** `planet_id`, `last_seen_year`, `owner` (`EmpireId | null`), `env`, `original_env`, `concentrations`, `surface`, `estimated_pop`, `has_starbase` (`bool`), `is_orbital_colony` (`bool`), `defenses` (`u32 | null`).
- **`Fleet` (`owned_fleets`):** `id`, `name`, `owner`, `x`, `y`, `ships` (`{ "<DesignId>": count }`), `armor_damage` (`{ "<DesignId>": total_dmg }`), `cargo_colonists` (`u32`), `cargo_minerals` (`Minerals`), `fuel` (`u32`), `repeat_orders` (`bool`), `battle_plan` (`BattlePlan`), `waypoints` (`[Waypoint]`).
- **`ScannedFleet` (`scanned_fleets`):** `id`, `owner`, `name`, `x`, `y`, `total_ships`, `ships_by_design` (`[[ShipDesign, count], ...]`), `estimated_mass`, `warp`, `heading_dx`, `heading_dy`.
- **`RenderedTurnLogEntry`:** `year`, `event` (`TurnEvent`, externally tagged single-key object — e.g. `{"PlanetSurveyed": { ... }}`), `category` (`"Info" | "Battle" | "Warning" | "Success"`), `message` (human-readable summary), `target` (optional: `"Tech" | {"Planet": id} | {"Fleet": id} | {"Coords": {"x": ..., "y": ...}}`), `replay_index` (optional index into `recent_replays`).

---

## 2. Output: `BotTurnResponse` & `EmpireOrders` Cheat Sheet

See [examples/bot_turn_response.json](examples/bot_turn_response.json) for a single JSON file exercising every field and enum variant below.

### 2.1 `EmpireOrders` Top-Level Fields
| Field | JSON Type | Behavior |
| :--- | :--- | :--- |
| `research_field` | `TechField \| null` | `"Energy" \| "Weapons" \| "Propulsion" \| "Construction" \| "Electronics" \| "Biotechnology"`. Omit/`null` to keep current. |
| `research_pct` | `u8 \| null` | `0..=100` (clamped). Omit/`null` to keep current. |
| `next_research` | `NextResearchPolicy \| null` | `"SameField"`, `"LowestField"`, or `{"Field": "<TechField>"}`. |
| `planet_queues` | `{ "<PlanetId>": [BuildQueueItem] }` | Replaces queue for each listed planet (max `512` planets, `64` items/planet). `[]` clears queue. Server preserves true `partial_paid` for matching manual items. |
| `fleet_waypoints` | `{ "<FleetId>": [Waypoint] }` | Replaces waypoints for each listed fleet (max `2048` fleets, `64` waypoints/fleet). `[]` halts/clears waypoints. |
| `fleet_battle_plans` | `{ "<FleetId>": BattlePlan }` | Replaces `BattlePlan` for each listed fleet (max `2048` fleets). |
| `fleet_repeat_orders` | `{ "<FleetId>": bool }` | Enables/disables looping through `waypoints` (max `2048` fleets). |
| `fleet_ops` | `[FleetOp]` | Immediate merge, split, cargo/fuel/salvage transfers applied in Step 1 (max `512` ops/turn). |
| `fleet_renames` | `{ "<FleetId>": string }` | Single-line, non-empty, `<= 48` chars (max `2048` fleets; fails validation otherwise). |
| `planet_routes` | `{ "<PlanetId>": PlanetId \| null }` | Sets or clears (`null`) a planet's auto-route destination for fleets with `WaypointTask::Route` (max `512` planets). |
| `planet_packet_orders` | `{ "<PlanetId>": [PlanetId \| null, u8] }` | Sets `[dest_planet_id, req_warp]` for a Mass Driver planet (max `512` planets). `req_warp = 0` uses the driver's safe warp; otherwise clamped to `[min(drv, 5), drv + 3]`. Pass `[null, 0]` to clear. |
| `new_designs` | `[ShipDesign]` | Creates new ship/starbase designs (max `32`/turn; see §2.5). |
| `delete_designs` | `[DesignId]` | Deletes unused designs (max `64`/turn; ignored if still referenced by a fleet, starbase, or queue). |
| `detonate_minefields` | `[MinefieldId]` | **`Sd` (Space Demolition) only:** minefields to remotely detonate during Step 8 (max `256`/turn). |

---

### 2.2 Build Queues (`BuildQueueItem` & `QueueItemKind`)

```json
{ "kind": "AutoFactory", "count": 50 }
{ "kind": { "Ship": 3 }, "count": 2 }
{ "kind": { "Starbase": 4 }, "count": 1 }
```
- `partial_paid` defaults to zero when omitted (for backwards compatibility with Stage 1 servers, sending `{ "resources": 0, "minerals": { "ironium": 0, "boranium": 0, "germanium": 0 } }` is also always accepted; spoofed values are ignored).
- `Starbase` and `Scanner` items are clamped to `count = 1`.
- **`Ar` (Alternate Reality)** cannot queue `Mine`, `Factory`, `Defense`, `Scanner`, `AutoMine`, `AutoFactory`, or `AutoDefense` (stripped automatically).

| `QueueItemKind` JSON | Meaning |
| :--- | :--- |
| `"Mine"`, `"Factory"`, `"Defense"`, `"Scanner"`, `"Terraform"`, `"MineralAlchemy"` | Manual one-shot / counted structures & actions. |
| `"PacketIronium"`, `"PacketBoranium"`, `"PacketGermanium"`, `"PacketMixed"` | Manual mineral packets (requires a Mass Driver Starbase & `packet_dest`). |
| `{"Ship": <DesignId>}` | Build `<count>` ships of `<DesignId>` (requires Starbase with sufficient `dock_capacity`). |
| `{"Starbase": <DesignId>}` | Build/upgrade orbital Starbase to `<DesignId>`. |
| `"AutoMine"`, `"AutoFactory"`, `"AutoDefense"`, `"AutoTerraform"` | Standing auto-build rules (build up to `<count>` per turn using leftover resources/minerals after manual queue). |
| `"AutoPacketIronium"`, `"AutoPacketBoranium"`, `"AutoPacketGermanium"`, `"AutoPacketMixed"` | Standing auto-packet rules. |

---

### 2.3 Waypoints (`Waypoint`, `WaypointTask`, `TransportOrder`, `CargoAction`)

```json
{
  "x": 225.0,
  "y": 230.0,
  "planet_id": 2,
  "target_fleet_id": null,
  "warp": 5,
  "task": "Colonize"
}
```
- `warp` is clamped to `1..=10`.
- Setting `target_fleet_id` to a visible fleet ID orders an **intercept** (Step 3 Pass 2 tracks the target's new position).
- A waypoint at the fleet's current coordinate (`|dx| <= 0.5 && |dy| <= 0.5`) executes **Waypoint-0 tasks** (`Scrap`, `LoadMinerals`, `UnloadAll`, `CargoTransfer`, `Transport` except hostile ground invasions) in Step 1 **before** packets and movement!

| `WaypointTask` JSON | Meaning |
| :--- | :--- |
| `"None"` | Move to coordinate / planet; no special action. |
| `"Hold"` | Stay at waypoint without advancing. |
| `"Colonize"` | Colonize unowned planet in orbit (requires `ColonyModule` or `Ar` `OrbitalConstructionModule`, and `>= 100` colonists). |
| `"Bombard"` | Orbitally bombard enemy planet in Step 5 (requires bombs and no enemy Starbase). |
| `"Scrap"` | Scrap fleet in orbit or deep space for mineral salvage (see [game_rules.md](game_rules.md#34-movement-fuel-cargo--scrapping)). |
| `"UnloadAll"` | Unload all minerals (and colonists onto own planet or hostile ground invasion in Step 5). |
| `"Route"` | Chain automatically to the orbited planet's `route_target`. |
| `"RemoteMine"` | Stationary remote mining in Step 4b (requires Robo-Miner components; unowned worlds, or own worlds for `Ar`). |
| `"StealCargo"` | **`Ss` only:** steal minerals from enemy fleets at the same spot, in orbit or deep space (set `target_fleet_id` to chase one; needs `PickPocketScanner` or `RobberBaronScanner`), and from the enemy planet it orbits (`RobberBaronScanner` only). Fills the hold with Ironium first, then Boranium, then Germanium. Then moves on to the next waypoint, if there is one. |
| `"Wormhole"` | Jump through a wormhole endpoint at this waypoint (when `enable_wormholes` is true). |
| `{"LayMines": {"pct": 100}}` | Lay mines (`pct` clamped `1..=100`; stationary for most PRTs, moving allowed for `Sd`). |
| `{"LoadMinerals": {"ironium": 100, "boranium": 50, "germanium": 25}}` | Load up to specified kT of minerals from orbited own/unowned planet or co-located salvage. |
| `{"CargoTransfer": {"ironium": 100, "boranium": 0, "germanium": 0, "colonists": -2500}}` | Signed transfer at orbited planet: **positive = load onto fleet**, **negative = unload onto planet**. |
| `{"Transport": { "ironium": ..., "boranium": ..., "germanium": ..., "colonists": ..., "fuel": ... }}` | Fine-grained 5-slot `TransportOrder` using `CargoAction` values below. |
| `{"Patrol": {"radius": 150, "warp": 6}}` | Guard an anchor zone (`radius` `50..=500` ly, intercept `warp` `1..=10`); auto-scrambles onto nearby enemies. |
| `{"Stargate": {"dest_planet_id": 2}}` | 1-turn Stargate jump from orbited own/allied Stargate to `dest_planet_id` (not available to `He`). |
| `{"InterceptTrader": {"trader_id": 1}}` | Intercept & trade with a Mystery Trader (when `enable_mystery_trader` is true). |

**`CargoAction` JSON variants** (used for each of `ironium`, `boranium`, `germanium`, `colonists`, `fuel` in `TransportOrder`):
- `"NoAction"`, `"UnloadAll"`, `"LoadAll"`, `"LoadOptimal"`, `"LoadDunnage"`
- `{"UnloadAmount": <u32>}`, `{"LoadAmount": <u32>}`, `{"SetAmountTo": <u32>}` (target amount on fleet), `{"SetWaypointTo": <u32>}` (target amount on planet), `{"FillPct": <0..=100>}`, `{"WaitForPct": <0..=100>}` (holds fleet until fill % is met).

---

### 2.4 Fleet Operations (`FleetOp`) & Battle Plans (`BattlePlan`)

`fleet_ops` execute in order during Step 1 (`apply_orders`), **after** `fleet_waypoints` / `fleet_battle_plans` / `fleet_repeat_orders` and **before** `fleet_renames`:

| `FleetOp` JSON | Notes |
| :--- | :--- |
| `{"Merge": {"source_fleet_id": 5, "target_fleet_id": 4}}` | Both fleets must be yours and at the same `0.5`-ly coordinate. `source_fleet_id` is retired into `target_fleet_id`. |
| `{"Split": {"source_fleet_id": 4, "ships": {"1": 1}, "cargo_colonists": 0, "cargo_minerals": {"ironium": 0, "boranium": 0, "germanium": 0}, "new_name": "Scout 2"}}` | Must move `>= 1` ship and leave `>= 1` ship behind. `cargo_colonists`, `cargo_minerals`, and `new_name` are optional (`<= 48` chars, single line). The new fleet receives a newly allocated `FleetId` visible on the **next** turn. |
| `{"TransferCargo": {"fleet_id": 3, "planet_id": 1, "ironium": 50, "boranium": 0, "germanium": 0, "colonists": -1000}}` | Immediate orbital transfer at the same coordinate. **Positive = load planet → fleet; negative = unload fleet → planet.** |
| `{"TransferFuel": {"source_fleet_id": 3, "target_fleet_id": 1, "amount": 50}}` | Immediate fuel transfer (mg) between two co-located own fleets. |
| `{"TransferSalvage": {"fleet_id": 3, "salvage_id": 3, "ironium": 12, "boranium": 8, "germanium": 4}}` | Immediate mineral transfer with a co-located deep-space salvage pile (`+` loads into fleet, `-` drops into salvage). |

**`BattlePlan`:**
```json
{
  "primary": "ArmedShips",
  "secondary": "CapitalShips",
  "tactic": "Kite",
  "disengage_round": 6,
  "allow_mine_sweep": true
}
```
- `primary` / `secondary` (`TargetPriority`): `"ArmedShips" | "Starbases" | "BombersFreighters" | "CapitalShips" | "Any"`
- `tactic` (`BattleTactic`): `"MaximizeDamage" | "Kite" | "MinimizeSelfDamage" | "Disengage"`
- `disengage_round`: `u8` (round `0..=16` after which the stack attempts to flee; `allow_mine_sweep` defaults to `true`).

---

### 2.5 Ship & Starbase Designs (`new_designs` / `delete_designs`)

```json
{
  "id": 0,
  "name": "Laser Destroyer",
  "hull": "Destroyer",
  "slots": [
    { "slot_index": 0, "component": "LongHump6", "count": 1 },
    { "slot_index": 1, "component": "XRayLaser", "count": 1 },
    { "slot_index": 2, "component": "XRayLaser", "count": 1 },
    { "slot_index": 3, "component": "RhinoScanner", "count": 1 },
    { "slot_index": 4, "component": "Tritanium", "count": 2 }
  ]
}
```
- Pass `"id": 0` to auto-assign the next free `DesignId`, or pass an unused positive `DesignId` if you want to reference it immediately in `planet_queues` on the same turn (if an ID already exists on your empire, or is more than `10,000` above the game's highest assigned ID, the server assigns `next_design_id` instead).
- Design `name` must be non-empty, single-line, and `<= 48` characters.
- Slot indices, allowed slot types, max counts, tech requirements, and PRT/LRT gates are validated against `GET /api/catalog` (`hull_spec` / `component_spec` / `trait_req`).
- Limits: **24** ship designs and **10** starbase designs per empire.
- `delete_designs` only succeeds for designs not currently used by any fleet, starbase, or build queue.
