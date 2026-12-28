# Battle VCR & 3D Ship Hangar Prototypes — Design Document

This document captures the design, rendering architecture, audio synthesis, and future production integration plan for the two standalone Battle VCR prototypes checked into this repository before integrating them into `crates/server/static/`:

- **WebGL2 3D prototype:** `prototype/vcr_3d/` (procedural multi-part 3D capital ships, shadow mapping, GGX PBR shading, dynamic battle-relative scaling, 3D Ship Hangar showroom, and procedural stereo WebAudio).
- **2.5D Canvas prototype:** `prototype/vcr_mockup/` (lightweight painted-silhouette Canvas baseline preserved for reference and low-GPU fallback).

Both prototypes are **zero-dependency**, **offline-capable**, and **strict-CSP compatible** (plain `<script defer src="./..."></script>` scripts under `window.Vcr3D` / `window.VcrProto`, with no build step, no external CDN URLs, no `<script type="module">`, and no inline script/event attributes).

---

## 1. Quick Start & Architecture Comparison

Open either prototype directly over `file://` in a modern browser, or serve locally over HTTP:

```bash
# WebGL2 3D VCR & Ship Hangar
cd prototype/vcr_3d && python3 -m http.server 8099
# http://localhost:8099

# 2.5D Canvas baseline
cd prototype/vcr_mockup && python3 -m http.server 8098
# http://localhost:8098
```

| Dimension | `prototype/vcr_3d/` (WebGL2 3D) | `prototype/vcr_mockup/` (2.5D Canvas) |
| --- | --- | --- |
| Renderer | Custom WebGL2 (`#version 300 es`), shadow map, GGX PBR, bloom | 2D HTML5 Canvas with isometric holotable projection |
| Ship Visuals | Procedural multi-part CAD meshes with loadout weapons/engines | Painted procedural 2D hull art (`ship_art.js`) |
| Cameras | 5 modes: `Orbit [1]`, `Chase [2]`, `Focus [3]`, `Hangar [4]`, `Top [5]` | Isometric pan/zoom holotable |
| Scaling | Dynamic per-battle relative scale (`1.0×`–`1.95×`) | Fixed tactical token scale |
| Ship Designer Reuse | Built-in 3D Hangar showroom with live weapon/engine/color swaps | N/A |
| GPU Cost & Fallback | Higher (1024² shadow pass + bloom); best for desktop/modern mobile | Very lightweight; ideal fallback for dense battles or software WebGL |
| Replay Contract | Identical `BattleReplay` JSON (`initial_stacks`, `events`, `salvage`) | Identical `BattleReplay` JSON |

Both prototypes ship with curated real-game replays extracted read-only from a local game database (`real_rusty_beacon`, `real_lambda_tauri`, `real_deep_space_132`) plus handcrafted showcase scenarios (`showcase_siege` and `early_skirmish` in `vcr_3d`), and both support arbitrary replay uploads via the **Load JSON** modal.

---

## 2. Visual Showcase

### 3D Hangar — Distinct Capital Silhouettes & Loadout Styling

![3D Hangar — Imperial dagger-wedge Battleship with beam turrets and Bussard ramscoop drives](./vcr_prototype_assets/vcr_3d_02_hangar_battleship.png)
*`Battleship` (`6,216 tris`, `BEAM`, `RAMSCOOP`, `6 MOUNTS`): elongated matte ceramic-titanium dagger-wedge with equatorial greeble trench, 4-tier stepped superstructure, wide T-shaped bridge tower with twin deflector domes, and compact low-profile triple-barrel beam turrets.*

![3D Hangar — Obsidian split-prow Dreadnought firing torpedo salvo](./vcr_prototype_assets/vcr_3d_03_hangar_dreadnought.png)
*`Dreadnought` (`4,472 tris`, `TORP`, `WARP`, `8 MOUNTS`): obsidian-charcoal split-prow siege leviathan with twin forward-swept cleaver jaws, deep spinal siege canyon, brutalist low-hunkered command bunker with crimson visor slit, serrated flank skirts, and 8 armored 6-tube torpedo launch pods firing staggered missiles.*

![3D Hangar — Arrow-wing BattleCruiser firing EMP sapper arcs](./vcr_prototype_assets/vcr_3d_04_hangar_battlecruiser.png)
*`BattleCruiser` (`3,492 tris`, `SAPPER`, `PULSAR`, `4 MOUNTS`): distinct heavy arrow-wing pocket capital with sunken central dorsal weapons deck, copper-coiled flank reactor booms, pulsar drives, and armored EMP coil emitters firing jagged ionized arcs.*

### Dynamic Relative Scaling & Battle Footage

![Mixed Capital siege at 1.0x relative scale](./vcr_prototype_assets/vcr_3d_08_mixed_scale_contrast.png)
*Mixed Capital siege (`1.0×` scale): `Corsair Scouts ×9` and `Vector Lancers ×12` fly in tight clusters and read as tiny strike craft next to towering `Hyperion ×4` Dreadnoughts and `Aegis Citadel`.*

![Early-game Scout and Frigate skirmish auto-scaled to 1.95x](./vcr_prototype_assets/vcr_3d_07_early_skirmish_scaled.png)
*Early-game skirmish (`1.95×` auto-scale): when only Scouts and Frigates are present, the entire battle scales up so canopies, torpedo pods, PDC rotary turrets, and ramscoop intakes are clearly visible.*

![Real game replay at Rusty Beacon with torpedo and beam loadouts](./vcr_prototype_assets/vcr_3d_05_holo_orbit_rusty_beacon.png)
*Real replay (*Rusty Beacon*, Yr 2499/2500): loadout-driven mounts distinguish pure-torpedo `BoatyMcBoatface` and `Villa Mk2` from beam-armed `Battleship 2489`, over a domain-warped rust planet with Threat Heatmap active.*

![Starbase reactor collapse fireball and sheared titanium debris](./vcr_prototype_assets/vcr_3d_06_starbase_shockwave_3d.png)
*Round 8 Starbase critical collapse: soft radial-falloff multi-layer plasma fireball, ballistic spark streaks, tumbling sheared titanium hull plates with molten cut edges, and faint compression wave rings.*

### Baseline 2.5D Canvas Comparison

![2.5D Canvas holotable prototype baseline](./vcr_prototype_assets/vcr_proto_01_holotable_siege.png)
*Preserved 2.5D Canvas prototype (`prototype/vcr_mockup/`): crisp tactical readability and minimal GPU overhead.*

---

## 3. 3D Hull Architecture & Loadout Styling (`prototype/vcr_3d/ships_3d.js`)

### Material & Scale Philosophy
Early iterations looked like glossy die-cast toys because large armor plates used high metallic values and bright empire tints. The final design adopts an ILM/miniature matte palette:
- **Matte ceramic-titanium plates** (`HULL_PRIMARY`, `HULL_ARMOR`, `HULL_LIGHT`) carry low metallic (`0.20–0.28`), satin-matte roughness (`0.58–0.68`), and minimal base faction tint (`0.04–0.06`).
- **Obsidian Dreadnought armor** (`DREAD_PRIMARY`, `DREAD_ARMOR`, `DREAD_DARK`) uses deep basalt-charcoal values to separate dreadnoughts visually from standard fleet grey hulls.
- **Bare mechanical hardware** (`GUNMETAL`, `COPPER_COIL`, `THERMAL_FIN`, `DARK_FRAME`) retains high metallic sheen (`0.55–0.90`) for specular contrast inside trenches, barrels, and thruster collars.
- **Faction livery** (`HULL_TRIM`, tint `0.88`) is restricted to thin tactical stripes, nose pennants, and identification bands—never whole hulls or station rings.
- **Baked crevice AO (`withAo`)** darkens recessed trenches, under-hull joints, and deep thruster interiors.

Procedural `MeshBuilder` helpers provide scale cues without external textures:
- `addCylinderSmooth` (exact sloped radial vertex normals for machined nozzles, barrels, tanks, and collars)
- `addHorizontalRingSmooth` (up to 36-segment chamfered starbase rings with structural decks)
- `addChamferBox` (45° beveled armor plates that catch crisp orbital rim highlights)
- `addGreebleStrip` (deterministic pipes, junction boxes, ribs, and sensor blisters tucked inside trenches)
- `addTrenchWindowCluster` (pinprick viewport clusters in dark recessed alcoves)
- `addTorpedoTubeBank` (fixed multi-tube launch casemates with deep dark circular bores and `WARHEAD_RED` arming strips)
- `addShieldDome` (pedestal-mounted sensor/deflector globes)
- `addVlsGrid` and `addRadiatorArray` (recessed missile hatches and aft thermal radiator fins)

### Hull Catalog (12 Hangar Models)

| Hull | Class | Verified Tris | Mounts | Distinguishing Geometry |
| --- | --- | ---: | ---: | --- |
| `Scout` | `escort` | 548 | 0 | Needle-dart reconnaissance hull, canopy visor, swept fins (preserved silhouette) |
| `Frigate` | `escort` | 1,288 | 0–1 | Anhedral strike wings, dorsal spine, flank guns or torpedo racks (0 mounts if unarmed) |
| `Destroyer` | `escort` | 2,004 | 2 | Twin-mandible bow prongs with axial railgun or bow torpedo bank, outrigger engine pylons |
| `Cruiser` | `cruiser` | 2,656 | 3 | Lean razor-prow spearhead (`L=3.20`), deep shadowed side trenches, cantilevered twin nacelles, low flush CIC |
| `BattleCruiser` | `cruiser` | 3,452 | 4 | Distinct arrow-wing pocket capital (`L=3.55`), sunken dorsal weapons deck, copper-coiled flank reactor booms, twin shield domes |
| `Battleship` | `capital` | 6,216 | 6 | Grand Imperial dagger-wedge (`L=4.10`, `L/H≈14.6`), equatorial greeble trench, 4-tier superstructure, T-shaped bridge tower, 7 stern drives |
| `Dreadnought` | `capital` | 4,472 | 8 | Obsidian split-prow siege leviathan (`L=4.60`), twin cleaver jaws framing spinal siege canyon (particle accelerator or torpedo silos), brutalist bunker with crimson visor, serrated skirts, dorsal/ventral keel blades, 8 stern drives |
| `B52Bomber` | `bomber` | 1,140 | 0 | Faceted flying wing with underslung torpedo bay pods |
| `SuperFreighter` | `freighter` | 1,020 | 0 | Industrial spine truss with stacked chamfered cargo containers and aft tug drives |
| `ColonyShip` | `freighter` | 2,404 | 0 | Central biodome sphere framed by structural collars |
| `OrbitalStarbase` | `starbase` | 7,576 | 4 | Smooth counter-rotating rings, central citadel spindle, optional Stargate & Mass Driver |
| `UltraStation` | `starbase` | 8,164 | 6 | Larger 36-segment outer ring, 6 docking spokes, upper bastion ring, full Stargate & Mass Driver |

### Loadout-Driven Weapons & Engines
`buildDesignVisualProfile(design, stackId)` parses `design.slots` so ships visually reflect what they actually carry:

- **6 articulated weapon hardpoints** (`buildTurretMesh(kind)`):
  - `beamHeavy` (compact low-profile triple-barrel stealth gunhouse, `s=0.62`)
  - `beamLight` (compact dual-barrel battery, `s=0.46`)
  - `torpHeavy` (armored 2×3 inclined torpedo/missile launch pod with deep dark bores and blast brow, `s=0.68`)
  - `torpLight` (armored 2×2 launch rack, `s=0.50`)
  - `gatling` (6-barrel CIWS/PDC rotary autocannon with rear ammo drum, `s=0.54`)
  - `sapper` (copper-coiled EMP arc emitter with discharge prongs, `s=0.58`)
- **`weaponMode` mapping:** `"torp"` (pure torpedo ships mount **only** torpedo pods and fixed tube banks, zero laser turrets), `"beam"`, `"gatling"`, `"sapper"`, `"hybrid"` (beams/sappers on primary centerline + torpedo pods on secondary flanks), or `"none"` (unarmed hulls like chaff frigates and freighters get `0` mounts).
- **4 propulsion styles** (`addEngineUnit`):
  - `ion` — segmented titanium naval nozzle bells (default / early-mid drives)
  - `ramscoop` — flared Bussard magnetic collector intake with copper induction coils (`*Scoop*`, `*Ram*`)
  - `warp` — rectangular/hex armored thrust-vectoring cowl with Cherenkov violet-blue linear slit (`TransGalacticDrive`, `Interspace10`)
  - `pulsar` — open skeletonized electromagnetic confinement rings around a glowing core (`EnigmaPulsar`, `Overthruster`)
- **Model cache key:** `${hull}:${engineStyle}:${weaponMode}:${hasStargate}:${hasMassDriver}` so identical designs share GPU VAOs/VBOs while loadout variants stay visually distinct.

### Dynamic Per-Battle Relative Scaling
`computeBattleScaleInfo(profilesMap)` inspects `initial_stacks` **once at battle load** (preventing mid-battle scale popping when capitals are destroyed) and picks one multiplier for the engagement:
- **Capital / Starbase present:** `1.0×` — Scouts (`baseScale = 0.115`) read as ~8.4× shorter than Dreadnoughts (`0.38`) and ~6.7× shorter than Battleships (`0.34`).
- **Cruiser / BattleCruiser max:** `1.35×`
- **Destroyer / Bomber / Freighter max:** `1.65×`
- **Scout / Frigate skirmish only:** `1.95×` — enlarges small hulls so canopies, torpedo racks, and engines shine clearly.

`buildFormation3D(profile, initialCount, battleScaleMul)` scales 3D cluster spread proportionally with rendered hull size, and `getFocusDistForStack(stackId)` scales `Focus [3]` camera distance (`1.85` for a tiny Scout in a siege vs. `5.07` for a Dreadnought).

---

## 4. WebGL2 Rendering Pipeline (`prototype/vcr_3d/webgl_scene.js`)

- **Interleaved vertex format:** 13 floats (52 bytes) per vertex: `pos(3) | normal(3) | baseColor(3) | matProps(4: metallic, roughness, emissive, factionTint)`.
- **Context flags:** `{ antialias: true, alpha: false, depth: true, preserveDrawingBuffer: true }`, double-sided safe normals (`gl.disable(gl.CULL_FACE)` with `gl_FrontFacing` normal flip).
- **Multi-pass frame structure:**
  1. **Pass 0 — Directional Shadow Map:** `1024×1024` `DEPTH_COMPONENT24` FBO (with `gl.drawBuffers([gl.NONE])` / `gl.readBuffer(gl.NONE)`) rendering all ships, counter-rotating rings, radar masts, and articulated turrets. Sampled with `3×3` PCF filtering and slope-scaled bias (`shadowExtent`: `4.2` Hangar, `4.5` Focus, `7.8` Chase, `11.8` Orbit/Top).
  2. **Pass 1 — Main Lit Scene:**
     - `2,200` pinpoint blackbody stars (O/B blue-white to M orange-red) over deep-space `#020204`.
     - High-resolution procedural planet sphere with 6-octave domain-warped terrain, finite-difference mountain bump relief, latitude biomes, swirling cyclonic clouds with offset shadows, coastal night-side city lights, sunset terminator scattering, soft Rayleigh atmosphere shell, and ACES filmic tone mapping.
     - Ship hulls shaded with **Cook-Torrance GGX** (`D_GGX`, `G_Smith`, `F_Schlick`), `7×16` staggered brick-bond naval strakes with hairline expansion joints and bevel perturbation, clustered micro-window constellations, smooth scorched crater damage, procedural space/planet environment reflections, up to **8 dynamic combat point lights**, and ACES Narkowicz tone mapping.
     - Subtle hairline tactical HUD grid (center crosshairs, no glowing border), high-energy beam cores with muzzle stars and impact sparks, metallic missiles with vapor trails and ECM flak bursts, and radial-falloff multi-layer explosion fireballs.
  3. **Pass 2–4 — Incandescent Bloom:** Half-resolution depth-buffered `RGBA8` bright pass (zero float-texture extension dependency), 2-pass separable Gaussian blur, and restrained additive composite (`u_strength = 0.28`) so only truly incandescent weapon cores, thruster throats, and detonations bloom.

---

## 5. Playback, Cameras & Interactive 3D Hangar (`prototype/vcr_3d/vcr_3d_app.js`)

- **Dual playback:** `Choreo` mode (concurrent moves, staggered weapon volleys, automatic `Slow-Mo` bullet-time on first blood, capital kills, 4+ kill broadsides, and starbase collapse) and `Step` mode (event-by-event inspection).
- **5 camera modes:** `Orbit [1]`, `Chase [2]` (low over-the-shoulder action angle), `Focus [3]` (tracks selected squadron with scale-aware auto-zoom), `Hangar [4]` (interactive 3D showroom), and `Top [5]` (tactical overhead).
- **Interactive 3D Hangar:** live selector for all 12 hulls, 5 weapon modes (`Beam Turrets`, `Torpedo Tubes`, `Hybrid`, `Gatling CIWS`, `Sapper EMP`), 4 engine styles (`Ion Bells`, `Bussard Ramscoop`, `Warp Array`, `Pulsar Drive`), 6 empire color swatches, dynamic spec pill readout, and loadout-aware **Test Fire** (launches staggered 3D missiles from torpedo pods, jagged EMP arcs from sapper coils, and beams/bursts from gun turrets).
- **Tactical HUD & export:** Momentum Tug-of-War seekable ribbon, Range / Heatmap / Labels / Slow-Mo toggles, Squadron Roster, Tactical Inspector, Combat Log filters (`All` / `Combat` / `Kills`), anti-overlap projected stack labels, **Load JSON** modal, and **Record Clip (.webm)** compositing WebGL2 + 2D HUD + stereo audio track via `MediaRecorder`.

---

## 6. Procedural Stereo WebAudio Synthesizer (`prototype/vcr_3d/audio_engine.js`)

Zero external audio files; lazily initialized on first user gesture and routed through a stereo panner (mapped from grid `X`), a soft-clipping `WaveShaperNode` drive bus, a parallel `14%` wet metallic ship-hull `ConvolverNode` impulse (`0.48s` stereo), and a master `DynamicsCompressorNode` feeding both speakers and the `MediaRecorder` stream.

Pre-computed `1.8s` noise buffers: `whiteBuf` (transients/cracks), leaky-integrated `brownBuf` (turbulence/rocket roar/sub-rumble), and sparse `crackleBuf` (electrical/shrapnel snaps).

| Cue | Sound Design |
| --- | --- |
| `laser(gx, pitchScale)` | Classic *Star Wars* (Ben Burtt guy-wire) blaster bolt: dispersive `2550→255 Hz` sawtooth + tracking resonant bandpass (`Q=4.2`), subtle `2.76×` metallic FM ring, triangle core, and `12ms` strike crack |
| `gatling(gx)` | Rapid 4-bolt X-Wing / quad-turbolaser `"pew-pew-pew-pew"` burst (`52ms` staggered cadence, alternating pitches) |
| `heavyBeam(gx)` | Deeper Imperial capital turbolaser (`1520→135 Hz`, `240ms`) layered over booming sub-bass and brown-noise recoil |
| `sapper(gx)` | `60/120 Hz` saturated transformer hum + erratic `crackleBuf` arc-welder snaps + magnetic collapse thump |
| `torpSalvo(gx, shots)` | Staggered VLS cold-launch pneumatic tube thuds + igniting solid-rocket motor roar (`brownBuf` + `whiteBuf` sweep) |
| `shieldHit(gx)` | Taut `92→36 Hz` kinetic thud + damped electrostatic snap and metallic modes |
| `armorHit(gx)` | Anvil snap + damped steel-plate modal ring (`215/348/560 Hz`) + muffled compartment thud |
| `kill(gx, hullClass)` | Breach snap, staggered secondary cook-offs (capital/starbase), deep sub-bass pressure wave, roaring `brownBuf` fireball (`0.36s`–`1.70s`), and lowpass-filtered stressed-steel groan |
| `warpOut(gx)` | Vacuum intake swell snapping into a sonic-boom crack and gravity-wave thump |
| `regen(gx)` | Subtle lowpassed `78/156 Hz` industrial capacitor flux swell + relay click |

---

## 7. Production Integration Roadmap

When migrating from `prototype/` into `crates/server/static/`:

1. **Reuse `BattleReplay` verbatim:** Both renderers already consume the exact server JSON schema (`initial_stacks`, `events`, `winner_empire`, `salvage`) with no backend changes required.
2. **Progressive renderer choice with automatic fallback:** Probe `canvas.getContext("webgl2")` at runtime; launch the WebGL2 3D VCR when available and fall back cleanly to the 2.5D Canvas engine (`vcr_mockup`) on devices without WebGL2 or where users toggle "2D Tactical Mode" for battery/dense 100+ ship battles.
3. **Embed the 3D Hangar in the Ship Designer:** Mount `Ships3D` + `WebGLScene` in a compact preview panel inside the Ship Designer UI so players watch their hull, turret/torpedo hardpoints, ramscoop/warp/pulsar drives, and empire trim update live as they edit slots.
4. **Ship-design-aware server payloads:** Ensure `BattleReplay.initial_stacks[].design` includes `hull` and `slots` (already present in the real-game presets extracted from `stars.db`) so weapon and engine styling work accurately for every custom design.
5. **Mobile & performance tuning:** Cap `devicePixelRatio` at `1.5` on mobile portrait viewports, optionally drop shadow map resolution to `512×512` (or disable shadows) on low-power GPUs, and collapse the sidebar into a toggleable bottom drawer matching the existing mobile replay audit layout.
6. **CSP compliance check:** Keep all scripts external under `crates/server/static/vcr3d/` with no inline scripts or inline style handlers, and verify with `node scripts/ui_browser_test.mjs` and `node scripts/ui_mobile_test.mjs`.
