# Gaseous Orbs!

A solo-first (and async-multiplayer) 4X space strategy game inspired by **Stars! (1995)**, built with a pure deterministic Rust simulation core (`sim_core`), a multi-tier non-cheating AI (`sim_ai`), an Axum + SQLite API/static server (`server`), and a zero-build single-screen Web UI (`web/`).

## Quickstart

Prerequisites: **Rust** (the exact version pinned in `rust-toolchain.toml`, which `rustup` installs automatically), plus **Node.js 20+** if running the Web UI / E2E test scripts.

### Build & Run the Web UI
```bash
./start.sh        # listens on 0.0.0.0:8081 (trusted LAN)
./start.sh 9000   # custom port on 0.0.0.0:9000
cargo run --bin server  # localhost only (127.0.0.1:3000)
```
Then open `http://127.0.0.1:8081` (or `http://<your-lan-ip>:8081`) in your browser. Note that `./start.sh` binds all network interfaces (`0.0.0.0`) with no built-in TLS, so use `cargo run --bin server` unless running on a trusted local network.

Environment variables (optional):
- `STARS_ADDR` (default `127.0.0.1:3000`)
- `STARS_DB_PATH` (default `./stars.db`)
- `STARS_WEB_DIR` (default `./web`)
- `STARS_MAX_GAMES_PER_USER` (default `50`; saved games one account may host at a time)

### 3D Battle Viewer (prototype)
In a game, open a battle in the `10×10` VCR and press **Watch in 3D** to see it as film: pure Cinematic, Balanced (film with each round's moves shown on the board), or Tactical (the whole board with weapon reach). Click a stack to inspect it. Sound is synthesised in the browser and starts with the first click or key press (`S` turns it off). Fleets of more than about 160 ships are drawn as squads; the counts stay exact. Add `?q=low` to the address on slower devices. `/battle3d.html` plays five sample battles without a game (four from AI games, one staged with frigates and battleships). `scripts/vendor_three.sh` rebuilds the bundled Three.js.

### Run Headless Simulation & Battle Showcase
```bash
cargo run -p sim_cli -- battle
cargo run -p sim_cli -- sweep --turns 30 --seed 42
```

### Run Tests, Lint & Live E2E Playtest
```bash
./scripts/ci_check.sh   # mandatory pre-commit gate (mirrors .github/workflows/ci.yml; defaults to -j 1)
cargo build --bin server
node scripts/e2e_playtest.mjs
node scripts/ui_browser_test.mjs   # needs Chromium or Chrome; set CHROMIUM_BIN to override the path
node scripts/ui_mobile_test.mjs
```
See [CONTRIBUTING.md](./CONTRIBUTING.md) for the full pre-commit workflow, parallelism overrides, and security/migration guidelines.

## Architecture
- `crates/sim_core`: Pure deterministic simulation (galaxy generator, 9-step simultaneous annual turn resolver, manual & `Auto*` 4-resource economy, 6-field tech + miniaturization, 36 hulls + 158 components, 10 PRTs & 14 LRTs, `10×10` tactical VCR combat, fog-of-war `PlayerView`).
- `crates/sim_ai`: Multi-tier non-cheating AI commander (`Passive`..`Expert`, frozen `Legacy` baseline, and sparring archetypes) operating strictly on `PlayerView`.
- `crates/server`: Axum HTTP server + SQLite Turn-DAG save persistence with token-based user accounts, async multiplayer lobbies & turn-ready barriers, fixed human teams with shared vision, and strict `PlayerView` fog-of-war boundaries.
- `crates/sim_cli`: Headless simulation CLI (battle showcase, deterministic sweeps, tournament matrix runner, and `ai_worker` subprocess binary).
- `web/`: Zero-build ES module Web UI (interactive Starmap canvas, Planet & Fleet panels, Custom Race Wizard, Hull & Starbase Designer, Tech Tree, Empire Reports, `10×10` VCR Battle Viewer, and Multiplayer Lobby / Turn-DAG controls).

See [DESIGN.md](./DESIGN.md) for the full roadmap and math specification, and [MIGRATIONS.md](./MIGRATIONS.md) for the SQLite `SCHEMA_VERSION` policy and Fly.io migration runbook.

## Acknowledgments
Inspired by ***Stars!*** (1995), created by **Jeff Johnson** and **Jeff McBride** (Mare Crisium, LLC), with special thanks to the authors of the community-written ***Stars! Strategy Guide*** (1999, Mare Crisium, LLC / `rec.computer.games.stars!`), whose deep breakdowns of classic mechanics, ship design, and empire strategy helped shape both the simulation rules and AI behavior.

All code and assets in this repository are original, except the bundled [Three.js](https://threejs.org) library (`web/vendor/three.min.js`, MIT License). This project contains no original *Stars!* or *Stars! Strategy Guide* code, art, or text, and is not affiliated with or endorsed by Jeff Johnson, Jeff McBride, Mare Crisium, LLC, or Empire Interactive.

## License & Contributions
This project is released under the [MIT License](./LICENSE). Source code is shared as-is; external pull requests and contributions are not being accepted at this time.
