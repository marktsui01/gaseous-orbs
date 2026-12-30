import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const SERVER_BIN = path.join(ROOT, "target", "debug", "server");

async function findFreePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      srv.close((err) => (err ? reject(err) : resolve(addr.port)));
    });
    srv.on("error", reject);
  });
}

async function waitForHealth(baseUrl, child) {
  for (let i = 0; i < 60; i++) {
    if (child.exitCode !== null) {
      throw new Error(`Server exited early with code ${child.exitCode}`);
    }
    try {
      const res = await fetch(`${baseUrl}/api/health`);
      if (res.ok) return await res.json();
    } catch {
      // Retry until ready
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for server /api/health");
}

function startServer(port, dbPath) {
  return spawn(SERVER_BIN, [], {
    cwd: ROOT,
    env: {
      ...process.env,
      STARS_ADDR: `127.0.0.1:${port}`,
      STARS_DB_PATH: dbPath,
      STARS_WEB_DIR: path.join(ROOT, "web"),
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
}

async function stopServer(child) {
  if (!child || child.exitCode !== null) return;
  child.kill("SIGTERM");
  await new Promise((resolve) => {
    const t = setTimeout(() => {
      try {
        child.kill("SIGKILL");
      } catch {
        // ignore
      }
      resolve();
    }, 2000);
    child.once("exit", () => {
      clearTimeout(t);
      resolve();
    });
  });
}

let defaultAuthToken = null;

async function apiJson(baseUrl, method, route, body, token = defaultAuthToken) {
  const headers = {};
  if (token) {
    headers.Authorization = `Bearer ${token}`;
  }
  const opts = { method, headers };
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const res = await fetch(`${baseUrl}${route}`, opts);
  const data = await res.json();
  return { status: res.status, data };
}

function verifyStaticDomBindings() {
  const html = fs.readFileSync(path.join(ROOT, "web", "index.html"), "utf8");
  const mainJs = fs.readFileSync(path.join(ROOT, "web", "src", "main.js"), "utf8");
  const ids = [...mainJs.matchAll(/document\.getElementById\("([^"]+)"\)/g)].map((m) => m[1]);
  for (const id of ids) {
    assert(html.includes(`id="${id}"`), `Missing DOM element id="${id}" in web/index.html`);
  }
  for (const requiredId of ["modal-tech", "tech-modal-body", "modal-reports", "reports-modal-body"]) {
    assert(html.includes(`id="${requiredId}"`), `Missing required modal id="${requiredId}"`);
  }
}

async function main() {
  assert(fs.existsSync(SERVER_BIN), `Missing server binary at ${SERVER_BIN}; run cargo build --bin server`);
  verifyStaticDomBindings();

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "stars-e2e-"));
  const dbPath = path.join(tmpDir, "e2e.db");
  let port = await findFreePort();
  let child = startServer(port, dbPath);

  try {
    let baseUrl = `http://127.0.0.1:${port}`;
    const health = await waitForHealth(baseUrl, child);
    assert.equal(health.ok, true);

    // 1. Static assets serve 200 OK
    for (const asset of [
      "/",
      "/styles.css",
      "/src/main.js",
      "/src/api.js",
      "/src/starmap.js",
      "/src/planet_panel.js",
      "/src/designer.js",
      "/src/vcr_viewer.js",
      "/src/tech_tree.js",
      "/src/reports.js",
      "/src/race_wizard.js",
    ]) {
      const r = await fetch(`${baseUrl}${asset}`);
      assert.equal(r.status, 200, `Expected 200 for ${asset}`);
    }

    // 2. Auth gate + Catalog & New Game
    const unauthGames = await apiJson(baseUrl, "GET", "/api/games", undefined, null);
    assert.equal(unauthGames.status, 401, "Expected 401 for unauthenticated /api/games");

    const reg1 = await apiJson(
      baseUrl,
      "POST",
      "/api/auth/register",
      { username: "tunky_e2e" },
      null
    );
    assert.equal(reg1.status, 201);
    assert(reg1.data.token.startsWith("stars_"));
    defaultAuthToken = reg1.data.token;

    const me1 = await apiJson(baseUrl, "GET", "/api/auth/me");
    assert.equal(me1.status, 200);
    assert.equal(me1.data.user.username, "tunky_e2e");

    const cat = await apiJson(baseUrl, "GET", "/api/catalog");
    assert.equal(cat.status, 200);
    assert.equal(cat.data.hulls.length, 36);
    assert.equal(cat.data.components.length, 158);
    assert(cat.data.defense_cost.resources > 0, "expected defense_cost in catalog");
    assert.equal(cat.data.planet_scanner_cost.resources, 50);
    assert.equal(Object.keys(cat.data.packet_costs).length, 4);

    // 2.1 Milestone Scenarios list & launch into SQLite
    const scenList = await apiJson(baseUrl, "GET", "/api/scenarios");
    assert.equal(scenList.status, 200);
    assert.equal(scenList.data.length, 5);
    const launchedScen = await apiJson(baseUrl, "POST", "/api/games/from-scenario", {
      scenario_id: "m3_fuel_freight_packets",
    });
    assert.equal(launchedScen.status, 201);
    assert(launchedScen.data.view.visible_packets.length >= 1, "expected scenario packet visible");
    const scenTurn = await apiJson(baseUrl, "POST", `/api/games/${launchedScen.data.game_id}/turn`, {});
    assert.equal(scenTurn.status, 200);

    const created = await apiJson(baseUrl, "POST", "/api/games", {
      name: "E2E Frontier",
      seed: 1337,
      num_planets: 28,
      num_empires: 2,
    });
    assert.equal(created.status, 201);
    const gameId = created.data.game_id;
    let state = created.data;
    assert.equal(state.view.year, 2400);

    // Fog-of-war check
    const unscanned = state.view.planet_reports.filter((p) => !p.in_scanner_range);
    assert(unscanned.length > 0, "expected unscanned stars");
    assert(unscanned.every((p) => p.intel === null), "unscanned planet leaked intel");

    // 2.5 Live Fleet Ops: rename, cargo transfer, merge, split
    const home = state.view.owned_planets[0];
    const scout = state.view.owned_fleets.find((f) => f.cargo_colonists === 0);
    const colony = state.view.owned_fleets.find((f) => f.cargo_colonists > 0);
    assert(scout, "expected starting scout fleet");
    assert(colony, "expected starting colony fleet");
    const scoutDid = Object.keys(scout.ships)[0];

    const renamed = await apiJson(baseUrl, "PUT", `/api/games/${gameId}/fleets/${colony.id}/rename`, {
      name: "Voyager E2E",
    });
    assert.equal(renamed.status, 200);
    assert.equal(renamed.data.view.owned_fleets.find((f) => f.id === colony.id).name, "Voyager E2E");

    const unloaded = await apiJson(baseUrl, "POST", `/api/games/${gameId}/fleets/cargo`, {
      fleet_id: colony.id,
      planet_id: home.id,
      ironium: 0,
      boranium: 0,
      germanium: 0,
      colonists: -1000,
    });
    assert.equal(unloaded.status, 200);
    assert.equal(
      unloaded.data.view.owned_fleets.find((f) => f.id === colony.id).cargo_colonists,
      colony.cargo_colonists - 1000
    );

    const reloaded = await apiJson(baseUrl, "POST", `/api/games/${gameId}/fleets/cargo`, {
      fleet_id: colony.id,
      planet_id: home.id,
      ironium: 0,
      boranium: 0,
      germanium: 0,
      colonists: 1000,
    });
    assert.equal(reloaded.status, 200);
    assert.equal(
      reloaded.data.view.owned_fleets.find((f) => f.id === colony.id).cargo_colonists,
      colony.cargo_colonists
    );

    const merged = await apiJson(baseUrl, "POST", `/api/games/${gameId}/fleets/merge`, {
      source_fleet_id: scout.id,
      target_fleet_id: colony.id,
    });
    assert.equal(merged.status, 200);
    assert(!merged.data.view.owned_fleets.some((f) => f.id === scout.id));

    const split = await apiJson(baseUrl, "POST", `/api/games/${gameId}/fleets/split`, {
      source_fleet_id: colony.id,
      ships: { [scoutDid]: 1 },
      cargo_colonists: 0,
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      new_name: "Scout Reborn",
    });
    assert.equal(split.status, 201);
    const activeScoutId = split.data.new_fleet_id;
    state = split.data.state;
    assert(state.view.owned_fleets.some((f) => f.id === activeScoutId && f.name === "Scout Reborn"));

    // 3. Stage manual Mines + Factories + Defenses + Weapons focus + NextResearch + Scout exploration waypoint
    const nearestUnvisited = state.view.planet_reports
      .filter((p) => p.intel === null)
      .sort(
        (a, b) =>
          Math.hypot(a.x - home.x, a.y - home.y) - Math.hypot(b.x - home.x, b.y - home.y)
      )[0];

    const zeroCost = { resources: 0, minerals: { ironium: 0, boranium: 0, germanium: 0 } };
    // 4. Chunk 2+3 Turn 1: Move Colony Ship + Scout together to open space (away from starbase), build Scanner/Infra
    const openX = home.x > 350 ? home.x - 25 : home.x + 25;
    const openY = home.y;
    const colPre = state.view.owned_fleets.find((f) => f.id === colony.id);
    const sctPre = state.view.owned_fleets.find((f) => f.id === activeScoutId);
    const c23Orders = await apiJson(baseUrl, "PUT", `/api/games/${gameId}/orders`, {
      research_field: "Weapons",
      research_pct: 30,
      next_research: "LowestField",
      planet_queues: {
        [String(home.id)]: [
          // Also include spoofed partial_paid to ensure engine discards it
          { kind: "Factory", count: 2, partial_paid: { resources: 99, minerals: { ironium: 99, boranium: 99, germanium: 99 } } },
          { kind: "Mine", count: 2, partial_paid: zeroCost },
          { kind: "Defense", count: 1, partial_paid: zeroCost },
          { kind: "Scanner", count: 1, partial_paid: zeroCost },
        ],
      },
      planet_routes: { [String(home.id)]: nearestUnvisited.id },
      planet_packet_orders: { [String(home.id)]: [nearestUnvisited.id, 7] },
      fleet_waypoints: {
        [String(colPre.id)]: [
          {
            x: openX,
            y: openY,
            planet_id: null,
            target_fleet_id: null,
            warp: 5,
            task: {
              Transport: {
                ironium: { LoadAmount: 5 },
                boranium: "NoAction",
                germanium: "NoAction",
                colonists: "NoAction",
                fuel: "NoAction",
              },
            },
          },
        ],
        [String(sctPre.id)]: [
          {
            x: openX,
            y: openY,
            planet_id: null,
            target_fleet_id: null,
            warp: 5,
            task: { LayMines: { pct: 50 } },
          },
        ],
      },
      fleet_repeat_orders: { [String(sctPre.id)]: true },
      fleet_battle_plans: {
        [String(sctPre.id)]: {
          primary: "ArmedShips",
          secondary: "Any",
          tactic: "MaximizeDamage",
          disengage_round: 4,
          allow_mine_sweep: true,
        },
      },
      fleet_ops: [],
      fleet_renames: {},
      new_designs: [],
      delete_designs: [],
    });
    assert.equal(c23Orders.status, 200);

    const t1Res = await apiJson(baseUrl, "POST", `/api/games/${gameId}/turn`, {});
    assert.equal(t1Res.status, 200);
    state = t1Res.data;
    const colMid = state.view.owned_fleets.find((f) => f.id === colPre.id);
    const sctMid = state.view.owned_fleets.find((f) => f.id === sctPre.id);
    assert(sctMid.waypoints.length >= 1, "repeat_orders should preserve waypoint");
    assert(colMid.fuel < colPre.fuel, "colony ship should burn fuel moving away from starbase");
    const fuelRes = await apiJson(baseUrl, "POST", `/api/games/${gameId}/fleets/fuel`, {
      source_fleet_id: sctMid.id,
      target_fleet_id: colMid.id,
      amount: 5,
    });
    assert.equal(fuelRes.status, 200);
    state = fuelRes.data;
    assert.equal(
      state.view.owned_fleets.find((f) => f.id === colMid.id).fuel,
      colMid.fuel + 5
    );

    // Send Scout to nearest unvisited planet for turns 2..4
    const exploreOrders = await apiJson(baseUrl, "PUT", `/api/games/${gameId}/orders`, {
      research_field: "Weapons",
      research_pct: 30,
      next_research: "LowestField",
      planet_queues: {
        [String(home.id)]: [
          ...(state.view.owned_planets.find((p) => p.id === home.id).queue || []),
          { kind: "PacketIronium", count: 1, partial_paid: zeroCost },
        ],
      },
      planet_routes: { [String(home.id)]: nearestUnvisited.id },
      planet_packet_orders: { [String(home.id)]: [nearestUnvisited.id, 7] },
      fleet_waypoints: {
        [String(activeScoutId)]: [
          {
            x: nearestUnvisited.x,
            y: nearestUnvisited.y,
            planet_id: nearestUnvisited.id,
            target_fleet_id: null,
            warp: 5,
            task: "None",
          },
        ],
      },
      fleet_repeat_orders: { [String(sctPre.id)]: false },
      fleet_battle_plans: {},
      fleet_ops: [],
      fleet_renames: {},
      new_designs: [],
      delete_designs: [],
    });
    assert.equal(exploreOrders.status, 200);

    for (let t = 1; t < 4; t++) {
      const turnRes = await apiJson(baseUrl, "POST", `/api/games/${gameId}/turn`, {});
      assert.equal(turnRes.status, 200);
      state = turnRes.data;
    }
    assert.equal(state.view.year, 2404);
    assert(state.game_status.estimated_research_rp_yr > 0, "expected estimated_research_rp_yr");
    assert(
      (state.view.empire.research_progress?.Weapons || 0) > 0 || state.view.empire.tech.weapons > 0,
      "expected Weapons research progress or level-up"
    );
    const homeAfter = state.view.owned_planets.find((p) => p.id === home.id);
    assert(
      homeAfter.mines > home.mines || homeAfter.factories > home.factories,
      "manual mine/factory construction should progress"
    );
    assert.equal(homeAfter.has_scanner, true, "planetary Scanner should finish within 4 turns");

    // 5. Custom hull designer preview (reject invalid, accept valid) & delete guard
    const invalidRes = await apiJson(baseUrl, "POST", `/api/games/${gameId}/designs/preview`, {
      id: 0,
      name: "Locked Ship",
      hull: "Battleship",
      slots: [{ slot_index: 0, component: "QuickJump5", count: 1 }],
    });
    assert.equal(invalidRes.data.valid, false);

    const customGunship = {
      id: 0,
      name: "Laser Frigate E2E",
      hull: state.view.empire.tech.construction >= 6 ? "Frigate" : "Scout",
      slots:
        state.view.empire.tech.construction >= 6
          ? [
              { slot_index: 0, component: "QuickJump5", count: 1 },
              { slot_index: 2, component: "Laser", count: 2 },
              { slot_index: 3, component: "MoleSkinShield", count: 1 },
            ]
          : [
              { slot_index: 0, component: "QuickJump5", count: 1 },
              { slot_index: 1, component: "BatScanner", count: 1 },
              { slot_index: 2, component: "Laser", count: 1 },
            ],
    };
    const addRes = await apiJson(baseUrl, "POST", `/api/games/${gameId}/designs`, customGunship);
    assert.equal(addRes.status, 201);
    const addedId = addRes.data.design.id;

    const delStarter = await apiJson(
      baseUrl,
      "DELETE",
      `/api/games/${gameId}/designs/${state.view.empire.designs[0].id}`
    );
    assert.equal(delStarter.status, 400);
    const delCustom = await apiJson(baseUrl, "DELETE", `/api/games/${gameId}/designs/${addedId}`);
    assert.equal(delCustom.status, 200);

    // 6. Export save, construct clash battle, verify BattleReplay & frontend VCR frame builder
    const exported = await apiJson(baseUrl, "GET", `/api/games/${gameId}/export`);
    assert.equal(exported.status, 200);
    const clashSave = structuredClone(exported.data);
    // Keep Empire 2 Passive for the synthetic teleported clash so fog-of-war AI does not rally away before combat
    clashSave.universe.empires["2"].ai_difficulty = "Passive";
    // Arm Empire 2's starter scout design (replacing any existing General slot_index: 2 item)
    clashSave.universe.empires["2"].designs[0].slots = clashSave.universe.empires[
      "2"
    ].designs[0].slots.filter((s) => s.slot_index !== 2);
    clashSave.universe.empires["2"].designs[0].slots.push({
      slot_index: 2,
      component: "Laser",
      count: 1,
    });
    for (const fl of Object.values(clashSave.universe.fleets)) {
      if (fl.owner !== 1) {
        fl.x = home.x;
        fl.y = home.y;
        fl.waypoints = [];
      }
    }
    const imp = await apiJson(baseUrl, "POST", "/api/games/import", clashSave);
    assert.equal(imp.status, 201);
    const battleTurn = await apiJson(baseUrl, "POST", `/api/games/${imp.data.game_id}/turn`, {});
    assert.equal(battleTurn.status, 200);
    const replays = battleTurn.data.view.recent_replays;
    assert(replays.length >= 1, "expected at least one VCR BattleReplay");

    const { buildReplayFrames } = await import(
      pathToFileURL(path.join(ROOT, "web", "src", "vcr_viewer.js")).href
    );
    const frames = buildReplayFrames(replays[0]);
    assert(frames.length > 2, "VCR frame reconstruction produced multiple frames");
    for (const f of frames) {
      for (const st of f.stacks.values()) {
        assert(Number.isFinite(st.shields) && st.shields >= 0);
        assert(Number.isFinite(st.armor) && st.armor >= 0);
        assert(Number.isFinite(st.count) && st.count >= 0);
      }
    }

    // 6.5 Multiuser isolation check: user 2 cannot list, inspect, or delete user 1's game
    const reg2 = await apiJson(
      baseUrl,
      "POST",
      "/api/auth/register",
      { username: "bob_e2e" },
      null
    );
    assert.equal(reg2.status, 201);
    const bobTok = reg2.data.token;
    const bobList = await apiJson(baseUrl, "GET", "/api/games", undefined, bobTok);
    assert.equal(bobList.status, 200);
    assert.equal(bobList.data.length, 0);
    const bobGet = await apiJson(baseUrl, "GET", `/api/games/${gameId}`, undefined, bobTok);
    assert.equal(bobGet.status, 404);
    const bobDel = await apiJson(baseUrl, "DELETE", `/api/games/${gameId}`, undefined, bobTok);
    assert.equal(bobDel.status, 404);

    // 7. Restart server against the exact same SQLite file and verify persistence
    await stopServer(child);
    port = await findFreePort();
    child = startServer(port, dbPath);
    baseUrl = `http://127.0.0.1:${port}`;
    await waitForHealth(baseUrl, child);

    const persisted = await apiJson(baseUrl, "GET", `/api/games/${gameId}`);
    assert.equal(persisted.status, 200);
    assert.equal(persisted.data.view.year, 2404);
    assert.equal(persisted.data.name, "E2E Frontier");

    console.log(
      `E2E PASS: game=${gameId}, yr=${persisted.data.view.year}, replays=${replays.length}, vcr_frames=${frames.length}`
    );
  } finally {
    await stopServer(child);
    fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

main().catch((err) => {
  console.error("E2E FAILED:", err);
  process.exit(1);
});
