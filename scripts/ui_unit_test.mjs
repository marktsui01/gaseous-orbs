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
  for (let i = 0; i < 150; i++) {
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

// The 3D viewer overlaps moves and volleys for show; the outcome must still match the event log.
async function testBattle3dTimeline(catalog) {
  const load = (file) => import(pathToFileURL(path.join(ROOT, "web", "src", "battle3d", file)).href);
  const { boardPos, boardView, buildTimeline, fleetScales, shipPose, stackState } = await load("timeline.js");
  const { buildHull } = await load("hulls.js");
  const { buildCues } = await load("audio.js");
  const battles = JSON.parse(fs.readFileSync(path.join(ROOT, "web", "samples", "battles.json"), "utf8"));
  assert(battles.length > 0);
  for (const battle of battles) {
    const tl = buildTimeline(battle, catalog);
    const label = `${battle.planet_name || "Deep space"} ${battle.year}`;
    const final = tl.frames[tl.frames.length - 1].stacks;
    for (const s of tl.stacks) {
      const got = stackState(s, tl.duration);
      const want = final.get(s.id);
      assert.equal(got.alive, want.count, `${label} #${s.id}: surviving ships`);
      assert.equal(got.armor, want.armor, `${label} #${s.id}: armour`);
      if (got.alive) assert.equal(got.shields, want.shields, `${label} #${s.id}: shields`);
      assert.equal(s.warpOut < Infinity, want.disengaged, `${label} #${s.id}: escape`);
      for (let i = 1; i < s.states.length; i++) {
        assert(s.states[i].t >= s.states[i - 1].t, `${label} #${s.id}: damage out of order`);
      }
    }
    for (const shot of tl.shots) {
      assert(tl.stacks[shot.a].ships[shot.as].deathT >= shot.t0, `${label}: a destroyed ship fired`);
    }
    tl.fires.forEach((f, i) => {
      assert(f.reach !== null, `${label}: no known reach for ${f.weapon}`);
      assert(f.dist <= f.reach, `${label}: ${f.weapon} hits at ${f.dist}, beyond its reach of ${f.reach}`);
      if (!f.torp || f.shots > 72) return;
      const mine = tl.shots.filter((s) => s.fire === i);
      assert.equal(mine.length, f.shots, `${label}: torpedoes shown`);
      assert.equal(mine.filter((s) => s.hit).length, f.hits, `${label}: torpedo hits shown`);
    });

    // Stacks may share a square, but their ships must not fly through each other, in close-ups or on the board.
    const top = boardView(tl);
    const halves = tl.stacks.map((s) => buildHull(s.design, catalog, [1, 1, 1], false, s.scale).half);
    for (const view of [tl, top]) {
      let clashes = 0;
      let samples = 0;
      for (let t = tl.intro; t < tl.endT; t += 0.5) {
        const ships = view.stacks.flatMap((s, i) => (stackState(s, t).onField ? s.ships.flatMap((ship, k) => (ship.deathT > t ? [{ i, ...shipPose(view, s, k, t) }] : [])) : []));
        samples += 1;
        if (ships.some((a, n) => ships.slice(n + 1).some((b) => {
          const [ha, hb] = [a, b].map((p) => halves[p.i].map((v) => v * p.mag));
          return a.i !== b.i && Math.abs(a.y - b.y) < (ha[1] + hb[1]) * 0.8 && Math.hypot(a.x - b.x, a.z - b.z) < (ha[0] + hb[0]) * 0.8;
        }))) clashes += 1;
      }
      assert(clashes <= samples * 0.02, `${label}: ships of different stacks overlap ${view === top ? "on the board " : ""}in ${clashes} of ${samples} moments`);
    }
    // On the board a ship keeps one size all battle, the same as others of its hull, and never outgrows a bigger one.
    const drawnLength = top.stacks.map((s) => {
      const mags = [tl.intro, tl.duration / 2, tl.endT].map((t) => shipPose(top, s, 0, t).mag);
      assert(mags.every((m) => m === mags[0]), `${label} #${s.id}: changes size`);
      return s.length * mags[0];
    });
    tl.stacks.forEach((a, i) => tl.stacks.forEach((b, k) => {
      if (a.length === b.length) assert.equal(drawnLength[i], drawnLength[k], `${label}: ships of one hull differ in size`);
      if (a.length < b.length * 0.9) assert(drawnLength[i] < drawnLength[k], `${label}: a small ship is drawn as big as a larger one`);
    }));
    // Seen from above, a lone stack sits on the square the rules put it in.
    tl.stacks.forEach((s, i) => {
      const at = boardPos(s, tl.intro - 0.1);
      const alone = tl.stacks.every((o) => o === s || Math.max(Math.abs(boardPos(o, tl.intro - 0.1).x - at.x), Math.abs(boardPos(o, tl.intro - 0.1).y - at.y)) >= 1);
      const n = Math.round((tl.intro - 0.1) / 0.05);
      if (alone) assert(Math.hypot(top.stacks[i].pose.x[n] / 20 + 4.5 - at.x, top.stacks[i].pose.z[n] / 20 + 4.5 - at.y) < 0.1, `${label} #${s.id}: drawn off its square`);
    });

    // Every volley and every lost ship can be heard.
    const cues = buildCues(tl);
    assert(cues.every((c, i) => c.t >= 0 && c.t <= tl.duration && (!i || c.t >= cues[i - 1].t)), `${label}: sounds out of order`);
    for (const f of tl.fires) assert(cues.some((c) => c.stack === f.a && Math.abs(c.t - f.launch) < 1e-6), `${label}: a volley makes no sound`);
    tl.stacks.forEach((s, i) => {
      for (const { deathT } of s.ships) {
        if (deathT < Infinity) assert(cues.some((c) => c.kind === "explosion" && c.stack === i && deathT - c.t >= 0 && deathT - c.t < 0.22), `${label} #${s.id}: a ship dies silently`);
      }
    });
  }
  // Huge fleets are drawn as squads, but the counts stay true.
  const grown = structuredClone(battles[battles.length - 1]);
  for (const s of grown.initial_stacks) s.count *= 40;
  for (const ev of grown.events) for (const f of [ev.FireBeam, ev.FireTorpedo]) if (f) f.kills *= 40;
  const crowd = buildTimeline(grown, catalog);
  assert(crowd.squad > 1 && crowd.stacks.reduce((m, s) => m + s.ships.length, 0) <= 160, "a huge battle draws too many ships");
  assert.equal(buildTimeline(battles[battles.length - 1], catalog).squad, 1, "a normal battle draws every ship");
  for (const s of crowd.stacks) {
    assert.equal(stackState(s, 0).alive, s.count, `huge battle #${s.id}: ships at the start`);
    assert.equal(stackState(s, crowd.duration).alive, crowd.frames.at(-1).stacks.get(s.id).count, `huge battle #${s.id}: surviving ships`);
  }

  // Big ships tower over small ones, and small ones grow when they have the field to themselves.
  const { hullForm } = await load("hulls.js");
  const drawn = (...hulls) => {
    const scales = fleetScales(hulls.map((hull) => ({ count: 2, design: { hull } })));
    return hulls.map((hull, i) => Math.max(...hullForm(hull).size) * scales[i]);
  };
  const [battleship, cruiser, frigate] = drawn("Battleship", "Cruiser", "Frigate");
  assert(battleship > cruiser * 2 && cruiser > frigate * 2, "ship classes look alike in a mixed battle");
  assert(drawn("Cruiser")[0] > cruiser * 1.5 && drawn("Frigate")[0] > frigate * 1.5, "small ships stay small on their own");
  assert(drawn("Cruiser", "OrbitalStarbase")[1] > drawn("Cruiser", "OrbitalStarbase")[0], "a ship outgrows a starbase");
  const guns = catalog.components.filter((c) => c.kind.Beam || c.kind.Torpedo).slice(0, 2);
  for (const hull of catalog.hulls) {
    const design = { hull: hull.id, slots: guns.map((c) => ({ component: c.id, count: 4 })) };
    const mesh = buildHull(design, catalog, [1, 0.2, 0.2], true);
    assert(mesh.count >= 300, `${hull.id}: hull has almost no geometry`);
    for (const key of ["pos", "normal", "color", "mat", "part", "mount"]) {
      assert(mesh[key].every(Number.isFinite), `${hull.id}: broken ${key} values`);
    }
    // Shots start at `muzzles`, so each must sit at the end of a barrel that was really modelled.
    const reach = mesh.half[2] * 0.03;
    for (const gun of mesh.guns) {
      for (const tip of gun.muzzles) {
        const at = tip.map((v, a) => v + gun.pivot[a]);
        let near = Infinity;
        for (let i = 0; i < mesh.pos.length; i += 3) near = Math.min(near, Math.hypot(mesh.pos[i] - at[0], mesh.pos[i + 1] - at[1], mesh.pos[i + 2] - at[2]));
        assert(near < reach, `${hull.id}: a ${gun.style} fires from ${near.toFixed(2)} away from its barrel`);
      }
    }
  }
}

async function main() {
  assert(fs.existsSync(SERVER_BIN), `Missing server binary at ${SERVER_BIN}; run cargo build --bin server`);

  const vcrMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "vcr_viewer.js")).href);
  const arenaMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "arena.js")).href);
  const {
    ArenaModalController,
    fmtWinnerBadge,
    formatHeadroomSummary,
    formatRatingDelta,
    MAX_WASM_UPLOAD_BYTES,
    normalizeSeriesForBot,
    resolveRecentSeriesViewBotId,
    validateWasmFileClient,
  } = arenaMod;
  const {
    buildReplayFrames,
    classifyHullVisual,
    computeStackWeaponRanges,
    findRoundJumpFrame,
  } = vcrMod;
  const starmapMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "starmap.js")).href);
  const {
    computeNormalizedBubbleRadius,
    DEFAULT_MAP_LAYERS,
    findMinefieldHits,
    fleetDisplayMass,
    formatCompactMass,
    formatCompactPop,
    formatMinefieldTooltipHtml,
    planetHabVisual,
  } = starmapMod;
  const apiMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "api.js")).href);
  const {
    adjustQueueItemCount,
    appendQueueItem,
    armTwoClickConfirm,
    buildHoldWaypoint,
    buildTimelineNavigation,
    cloakPctFromPoints,
    colonyGrossRes,
    componentStatsSummary,
    computeDesignMergeGroups,
    computeOrbitalCargoPlan,
    computePreTurnAlerts,
    computeProportionalCargoSplit,
    computeScoreChartSeries,
    computeSupersededComponentIds,
    computeTimelineSparklineBars,
    defenseCoveragePct,
    describeFleetMapStatus,
    estimatedResearchRpYr,
    estimateLegFuel,
    estimatePacketLaunchTurns,
    estimatePlanetPopDelta,
    evaluateStargateJump,
    extractEmpireScoreMetric,
    timelineViewingNoteHtml,
    fleetCanColonize,
    fleetCloakPct,
    fleetFreeWarp,
    fleetHasRadiatingEngine,
    fleetMiningRate,
    fleetScannerCombinedRanges,
    formatGravTick,
    formatRadTick,
    isComponentUnlockedForEmpire,
    isMysteryTraderComponent,
    formatScannedFleetMotion,
    formatTempTick,
    hasQueuePartialProgress,
    headingCompassLabel,
    insertWaypointInOrder,
    isFleetGuarding,
    isFleetIdle,
    isHostileEmpire,
    isInvasionSuccessLog,
    isOrderWarningLog,
    isPatrolWaypoint,
    isPlanetIdle,
    isTeammate,
    listStargatePlanets,
    moveWaypoint,
    arenaShareUrl,
    computeHeadToHeadSnapshot,
    filterBotSeriesHistory,
    findBattleNavigation,
    findStepTurnId,
    parseArenaParamsFromSearch,
    parseQueueKind,
    parseSpectateGameIdFromSearch,
    raceQueueUnitCost,
    buildOmniscientFocusedGameState,
    canTogglePublicSpectate,
    spectateShareUrl,
    resolveBattleLocationTarget,
    resolveFleetLocationLabel,
    resolveLogEntryTarget,
    resolveWaypointTarget,
    sanitizeQueueTemplate,
    simulateFleetRouteFuel,
    planetMiningRate,
    planetScannerCombinedRanges,
    planetScannerRanges,
    SAVED_ACCOUNTS_KEY,
    teamOf,
    toggleFleetHoldWaypoints,
    ACTIVE_TOKEN_KEY,
    getActiveAuthToken,
    getAuthHeaders,
    lastGameStorageKey,
    loadSavedAccounts,
    removeSavedAccount,
    setActiveAuthToken,
    starbaseUpgradeCost,
    traitReqStatus,
    upsertSavedAccount,
  } = apiMod;
  const designerMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "designer.js")).href);
  const {
    buildAutoFitDraft,
    componentCategoryGroup,
    componentFitsHullSlot,
    computeDesignCombatSummary,
    computeDesignStatsDelta,
    effectiveTorpedoAccuracy,
    formatSlotTypeLabel,
    isSlotRequired,
    slotAllowedTypes,
    slotCountBadgeText,
  } = designerMod;
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "stars-ui-unit-"));
  const dbPath = path.join(tmpDir, "ui_unit.db");
  const port = await findFreePort();
  const child = startServer(port, dbPath);
  const baseUrl = `http://127.0.0.1:${port}`;

  try {
    await waitForHealth(baseUrl, child);

    // 0. Register a unit test user & verify auth storage helpers
    const regResp = await fetch(`${baseUrl}/api/auth/register`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ username: "unit_tester" }),
    });
    assert.equal(regResp.status, 201);
    const regData = await regResp.json();
    const authToken = regData.token;
    assert(authToken.startsWith("stars_"), `Expected stars_ prefix, got ${authToken}`);
    const authHeaders = {
      "Content-Type": "application/json",
      Authorization: `Bearer ${authToken}`,
    };

    const mkStore = () => {
      const m = new Map();
      return {
        getItem: (k) => (m.has(k) ? m.get(k) : null),
        setItem: (k, v) => m.set(k, String(v)),
        removeItem: (k) => m.delete(k),
      };
    };
    const mockLocal = mkStore();
    const mockSess = mkStore();
    assert.deepEqual(loadSavedAccounts(mockLocal), []);
    upsertSavedAccount({ id: 1, username: "Tunky", token: "stars_t1" }, mockLocal);
    upsertSavedAccount({ id: 2, username: "Bob", token: "stars_b1" }, mockLocal);
    // Re-upserting same id/case updates cleanly and moves to front
    upsertSavedAccount({ id: 1, username: "tunky", token: "stars_t2" }, mockLocal);
    const savedList = loadSavedAccounts(mockLocal);
    assert.equal(savedList.length, 2);
    assert.equal(savedList[0].token, "stars_t2");
    assert.equal(savedList[1].username, "Bob");
    setActiveAuthToken("stars_t2", mockSess);
    assert.equal(getActiveAuthToken(mockSess), "stars_t2");
    assert.deepEqual(getAuthHeaders(null, mockSess), { Authorization: "Bearer stars_t2" });
    setActiveAuthToken(null, mockSess);
    assert.equal(getActiveAuthToken(mockSess), null);
    assert.deepEqual(getAuthHeaders(null, mockSess), {});
    assert.equal(lastGameStorageKey(1), "stars_last_game_id_u1");
    assert.equal(removeSavedAccount("stars_t2", mockLocal).length, 1);
    assert.equal(removeSavedAccount(2, mockLocal).length, 0);
    assert.equal(mockLocal.getItem(SAVED_ACCOUNTS_KEY), null);
    assert.equal(mockSess.getItem(ACTIVE_TOKEN_KEY), null);

    // 1. Validate componentStatsSummary across ALL 153 live catalog components
    const catResp = await fetch(`${baseUrl}/api/catalog`);
    assert.equal(catResp.status, 200);
    const catalog = await catResp.json();
    await testBattle3dTimeline(catalog);
    assert.equal(catalog.hulls.length, 36);
    assert.equal(catalog.components.length, 158);
    assert.equal(catalog.race_presets.length, 10);
    assert(catalog.hull_traits?.BattleCruiser?.req_prt === "Wm");
    assert(catalog.component_traits?.CrobySharmor?.req_prt === "Is");

    for (const comp of catalog.components) {
      const txt = componentStatsSummary(comp);
      assert(typeof txt === "string" && txt.length > 0, `Empty summary for ${comp.id}`);
      assert(!txt.includes("undefined"), `Summary leaked 'undefined' for ${comp.id}: ${txt}`);
      assert(!txt.includes("NaN"), `Summary leaked 'NaN' for ${comp.id}: ${txt}`);
      assert(!txt.includes("[object"), `Summary leaked '[object' for ${comp.id}: ${txt}`);
    }

    // 2. Validate parseQueueKind
    assert.equal(parseQueueKind("Mine").label, "Manual Mine");
    assert.equal(parseQueueKind("Factory").label, "Manual Factory");
    assert.equal(parseQueueKind("Defense").label, "Planetary Defense");
    assert.equal(parseQueueKind("Scanner").label, "Planetary Scanner");
    assert.equal(parseQueueKind("PacketIronium").type, "PacketIronium");
    assert.equal(parseQueueKind("PacketBoranium").type, "PacketBoranium");
    assert.equal(parseQueueKind("PacketGermanium").type, "PacketGermanium");
    const mixParsed = parseQueueKind("PacketMixed");
    assert.equal(mixParsed.type, "PacketMixed");
    assert(mixParsed.label.includes("120kT"), `Expected 120kT in PacketMixed label: ${mixParsed.label}`);
    assert.deepEqual(parseQueueKind({ Ship: 7 }), { type: "Ship", designId: 7 });

    // 2b. Validate Phase 4B trait gating & stats summaries
    assert.equal(traitReqStatus(catalog.hull_traits.BattleCruiser, { prt: "Wm", lrts: [] }).allowed, true);
    assert.equal(traitReqStatus(catalog.hull_traits.BattleCruiser, { prt: "Joat", lrts: [] }).allowed, false);
    assert.equal(traitReqStatus(catalog.hull_traits.SpaceDock, { prt: "Joat", lrts: ["Isb"] }).allowed, true);
    assert.equal(traitReqStatus(catalog.hull_traits.SpaceDock, { prt: "Joat", lrts: [] }).allowed, false);
    assert.deepEqual(parseQueueKind({ Starbase: 4 }), { type: "Starbase", designId: 4 });

    // 3. Validate cloakPctFromPoints breakpoints
    assert.equal(cloakPctFromPoints(0), 0);
    assert.equal(cloakPctFromPoints(100), 50);
    assert.equal(cloakPctFromPoints(300), 75);
    assert.equal(cloakPctFromPoints(612), 88);
    assert.equal(cloakPctFromPoints(1124), 96);
    assert.equal(cloakPctFromPoints(2000), 98);

    // 4. Validate planetScannerRanges tech tiers
    assert.deepEqual(planetScannerRanges({ electronics: 0, energy: 0, biotechnology: 0 }), { normal: 50, pen: 0 });
    assert.deepEqual(planetScannerRanges({ electronics: 1, energy: 0, biotechnology: 0 }), { normal: 90, pen: 0 });
    assert.deepEqual(planetScannerRanges({ electronics: 3, energy: 0, biotechnology: 0 }), { normal: 150, pen: 0 });
    assert.deepEqual(planetScannerRanges({ electronics: 6, energy: 0, biotechnology: 0 }), { normal: 220, pen: 0 });
    assert.deepEqual(planetScannerRanges({ electronics: 8, energy: 0, biotechnology: 0 }), { normal: 280, pen: 0 });
    assert.deepEqual(planetScannerRanges({ electronics: 10, energy: 3, biotechnology: 3 }), { normal: 320, pen: 160 });
    assert.deepEqual(planetScannerRanges({ electronics: 13, energy: 4, biotechnology: 6 }), { normal: 400, pen: 200 });
    assert.deepEqual(planetScannerRanges({ electronics: 16, energy: 5, biotechnology: 7 }), { normal: 500, pen: 250 });
    assert.deepEqual(
      planetScannerRanges({ electronics: 23, energy: 7, biotechnology: 9 }, { prt: "Ss", lrts: [] }),
      { normal: 620, pen: 310 }
    );

    // 5. Validate combined scanner stacking, fleet cloaking, and fuel estimates on live scenario states
    const m2Res = await fetch(`${baseUrl}/api/games/from-scenario`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({ scenario_id: "m2_stealth_and_mines" }),
    });
    assert.equal(m2Res.status, 201);
    const m2 = await m2Res.json();
    const homeM2 = m2.view.owned_planets[0];
    const pScan = planetScannerCombinedRanges(m2, homeM2);
    assert(pScan.normal >= 300 && pScan.pen >= 150, `Unexpected M2 home scanner: ${JSON.stringify(pScan)}`);

    const cloakFleet = m2.view.owned_fleets.find((f) => f.name.includes("Spectre"));
    assert(cloakFleet, "expected Spectre stealth fleet in m2");
    assert(fleetCloakPct(m2, cloakFleet) >= 50, `Expected cloaked % >= 50, got ${fleetCloakPct(m2, cloakFleet)}`);

    const awacs = m2.view.owned_fleets.find((f) => f.name.includes("Dolphin"));
    assert(awacs, "expected Dolphin AWACS in m2");
    const awacsScan = fleetScannerCombinedRanges(m2, awacs);
    assert(awacsScan.normal >= 220 && awacsScan.pen >= 100);

    const m3Res = await fetch(`${baseUrl}/api/games/from-scenario`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({ scenario_id: "m3_fuel_freight_packets" }),
    });
    assert.equal(m3Res.status, 201);
    const m3 = await m3Res.json();
    const cruiser = m3.view.owned_fleets.find((f) => f.name.includes("Cruiser"));
    assert(cruiser, "expected Cruiser in m3");
    const w7Fuel = estimateLegFuel(m3, cruiser, 49, 7);
    const w8Fuel = estimateLegFuel(m3, cruiser, 49, 8);
    assert(w7Fuel > 0 && w8Fuel > w7Fuel, `Expected W8 fuel (${w8Fuel}) > W7 fuel (${w7Fuel}) > 0`);

    // 6. Validate build queue stepper & in-progress protection semantics (L11 & Shift x10)
    const partial = { resources: 45, minerals: { ironium: 10, boranium: 0, germanium: 0 } };
    const zeroPaid = { resources: 0, minerals: { ironium: 0, boranium: 0, germanium: 0 } };
    assert.equal(hasQueuePartialProgress({ partial_paid: partial }), true);
    assert.equal(hasQueuePartialProgress({ partial_paid: zeroPaid }), false);

    // 9 battleships with 1 in progress: -5 -> 4 -> -5 -> 1 (stops!) -> -5 -> removed
    let q9 = [{ kind: { Ship: 3 }, count: 9, partial_paid: partial }];
    q9 = adjustQueueItemCount(q9, 0, -5);
    assert.equal(q9.length, 1);
    assert.equal(q9[0].count, 4);
    assert.equal(q9[0].partial_paid.resources, 45);
    q9 = adjustQueueItemCount(q9, 0, -5);
    assert.equal(q9.length, 1);
    assert.equal(q9[0].count, 1);
    q9 = adjustQueueItemCount(q9, 0, -5);
    assert.equal(q9.length, 0);

    // 6 battleships with 1 in progress: -5 -> 1 -> -5 -> removed
    let q6 = [{ kind: { Ship: 3 }, count: 6, partial_paid: partial }];
    q6 = adjustQueueItemCount(q6, 0, -5);
    assert.equal(q6.length, 1);
    assert.equal(q6[0].count, 1);
    q6 = adjustQueueItemCount(q6, 0, -5);
    assert.equal(q6.length, 0);

    // -1 always steps down by 1 even when in progress
    let qSingle = [{ kind: "Factory", count: 2, partial_paid: partial }];
    qSingle = adjustQueueItemCount(qSingle, 0, -1);
    assert.equal(qSingle[0].count, 1);
    qSingle = adjustQueueItemCount(qSingle, 0, -1);
    assert.equal(qSingle.length, 0);

    // Non-in-progress item with count <= 5 is removed immediately by -5
    let qNoProg = [{ kind: "Mine", count: 3, partial_paid: zeroPaid }];
    assert.equal(adjustQueueItemCount(qNoProg, 0, -5).length, 0);

    // Shift+Click -5 (-50) stops at 1 when in progress, then removes on next click
    let qShift = [{ kind: "Mine", count: 12, partial_paid: partial }];
    qShift = adjustQueueItemCount(qShift, 0, -50);
    assert.equal(qShift.length, 1);
    assert.equal(qShift[0].count, 1);
    qShift = adjustQueueItemCount(qShift, 0, -50);
    assert.equal(qShift.length, 0);

    // +50 works on Mines, while singletons (Scanner / Starbase) stay capped
    let qAdd = [
      { kind: "Mine", count: 2, partial_paid: zeroPaid },
      { kind: "Scanner", count: 1, partial_paid: zeroPaid },
      { kind: { Starbase: 4 }, count: 1, partial_paid: zeroPaid },
    ];
    qAdd = adjustQueueItemCount(qAdd, 0, 50);
    assert.equal(qAdd[0].count, 52);
    assert.equal(adjustQueueItemCount(qAdd, 1, 10)[1].count, 1);
    assert.equal(adjustQueueItemCount(qAdd, 2, 5)[2].count, 1);

    // 7. Validate Group Idle by Design keeps different designs separate (L43)
    const groups = computeDesignMergeGroups([
      { id: 1, ships: { 10: 1 } },
      { id: 2, ships: { 10: 2 } },
      { id: 3, ships: { 20: 1 } },
      { id: 4, ships: { 30: 1 } },
      { id: 5, ships: { 31: 1 } },
    ]);
    assert.equal(groups.length, 1);
    assert.deepEqual(
      groups[0].map((f) => f.id),
      [1, 2]
    );

    // 8. Validate queue interleaving: merge ONLY with last item (Mine, Factory, Mine)
    let qMix = [];
    qMix = appendQueueItem(qMix, "Mine", 1);
    qMix = appendQueueItem(qMix, "Mine", 1);
    assert.equal(qMix.length, 1);
    assert.equal(qMix[0].count, 2);

    qMix = appendQueueItem(qMix, "Factory", 1);
    assert.equal(qMix.length, 2);

    qMix = appendQueueItem(qMix, "Mine", 1);
    assert.equal(qMix.length, 3, "Non-adjacent Mine must append instead of merging into index 0");
    assert.equal(qMix[0].count, 2);
    assert.equal(qMix[1].kind, "Factory");
    assert.equal(qMix[2].kind, "Mine");
    assert.equal(qMix[2].count, 1);

    qMix = appendQueueItem(qMix, "Mine", 5);
    assert.equal(qMix.length, 3);
    assert.equal(qMix[2].count, 6, "Adjacent Mine must merge into the last item");

    let qShips = [];
    qShips = appendQueueItem(qShips, { Ship: 1 }, 1);
    qShips = appendQueueItem(qShips, { Ship: 2 }, 1);
    qShips = appendQueueItem(qShips, { Ship: 1 }, 2);
    assert.equal(qShips.length, 3);
    qShips = appendQueueItem(qShips, { Ship: 1 }, 3);
    assert.equal(qShips.length, 3);
    assert.equal(qShips[2].count, 5);

    // 9. Validate starbaseUpgradeCost, estimatedResearchRpYr, isFleetIdle, fleetFreeWarp
    const sbMockState = {
      design_stats: {
        10: { is_starbase: true, cost: { resources: 400, minerals: { ironium: 120, boranium: 80, germanium: 200 } } },
        11: { is_starbase: true, cost: { resources: 405, minerals: { ironium: 120, boranium: 84, germanium: 200 } } },
        12: { is_starbase: true, cost: { resources: 500, minerals: { ironium: 150, boranium: 100, germanium: 220 } } },
      },
      starbase_upgrade_costs: {
        10: {
          10: { resources: 0, minerals: { ironium: 0, boranium: 0, germanium: 0 } },
          11: { resources: 5, minerals: { ironium: 0, boranium: 4, germanium: 0 } },
          12: { resources: 300, minerals: { ironium: 90, boranium: 60, germanium: 120 } },
        },
      },
    };
    assert.deepEqual(
      starbaseUpgradeCost(sbMockState, null, 11),
      sbMockState.design_stats[11].cost,
      "New starbase with no existing orbital base must show full cost"
    );
    assert.deepEqual(
      starbaseUpgradeCost(sbMockState, 10, 10),
      { resources: 0, minerals: { ironium: 0, boranium: 0, germanium: 0 } },
      "Same starbase design must cost 0"
    );
    assert.deepEqual(
      starbaseUpgradeCost(sbMockState, 10, 11),
      { resources: 5, minerals: { ironium: 0, boranium: 4, germanium: 0 } },
      "Same-hull starbase refit must use exact server starbase_upgrade_costs entry"
    );
    assert.deepEqual(
      starbaseUpgradeCost(sbMockState, 99, 11),
      sbMockState.design_stats[11].cost,
      "Retired/unknown old starbase design must fall back cleanly to full cost"
    );

    // Verify live server populates starbase_upgrade_costs and prices same-hull refit accurately
    const m3Home = m3.view.owned_planets[0];
    const m3OldSbId = m3Home.starbase;
    const m3OldSb = m3.view.empire.designs.find((d) => d.id === m3OldSbId);
    assert(m3OldSb && m3.starbase_upgrade_costs?.[String(m3OldSbId)], "Expected starbase_upgrade_costs on live GameStateResponse");
    const m3SbHull = catalog.hulls.find((h) => h.id === m3OldSb.hull);
    const m3UsedSlots = new Set(m3OldSb.slots.filter((s) => s.count > 0).map((s) => s.slot_index));
    const m3EmptyWeapon = m3SbHull.slots.findIndex(
      (sl, idx) => sl.slot_type === "Weapon" && !m3UsedSlots.has(idx)
    );
    const m3RefitSlots = m3OldSb.slots.filter((s) => s.count > 0).map((s) => ({ ...s }));
    if (m3EmptyWeapon >= 0) {
      m3RefitSlots.push({ slot_index: m3EmptyWeapon, component: "Laser", count: 1 });
    } else {
      const ws = m3RefitSlots.find((s) => m3SbHull.slots[s.slot_index].slot_type === "Weapon");
      ws.count += 1;
    }
    const addSbRes = await fetch(`${baseUrl}/api/games/${m3.game_id}/designs`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({
        id: 0,
        name: "UnitTest SameHull Refit",
        hull: m3OldSb.hull,
        slots: m3RefitSlots,
      }),
    });
    assert.equal(addSbRes.status, 201);
    const addedSbPayload = await addSbRes.json();
    const liveRefitId = addedSbPayload.design.id;
    const liveRefitCost = starbaseUpgradeCost(addedSbPayload.state, m3OldSbId, liveRefitId);
    const liveFullCost = addedSbPayload.stats.cost;
    assert(
      liveRefitCost && liveRefitCost.resources > 0 && liveRefitCost.resources < Math.floor(liveFullCost.resources / 2),
      `Live same-hull refit (${liveRefitCost?.resources}) must be much cheaper than 50% of full starbase (${Math.floor(liveFullCost.resources / 2)})`
    );

    const dummyState = {
      view: {
        empire: { research_pct: 20 },
        owned_planets: [
          { id: 1, population: 20_000, factories: 10, queue: [{ kind: "Mine", count: 1 }] },
          { id: 2, population: 10_000, factories: 10, queue: [] },
        ],
      },
      staged_orders: { research_pct: 50, planet_queues: {} },
    };
    // Planet 1: gross 30 -> 50% = 15; Planet 2: gross 20 (idle -> 100%) = 20 -> total 35
    assert.equal(estimatedResearchRpYr(dummyState), 35);

    assert.equal(
      isFleetIdle({ staged_orders: {} }, { x: 10, y: 10, waypoints: [{ x: 10, y: 10, task: "None" }, { x: 40, y: 40, task: "None" }] }),
      false
    );
    assert.equal(
      isFleetIdle({ staged_orders: {} }, { x: 10, y: 10, waypoints: [{ x: 10, y: 10, task: "None" }] }),
      true
    );
    assert.equal(
      fleetFreeWarp({ design_stats: { 1: { free_warp: 0 } } }, { ships: { 1: 1 } }),
      1
    );

    // 10. Validate computeProportionalCargoSplit across freighters, colony ships, mixed odd cargo, and Scout+Colony
    const splitState = {
      design_stats: {
        1: { cargo_capacity: 0 },   // Scout
        2: { cargo_capacity: 25 },  // Colony Ship
        3: { cargo_capacity: 200 }, // Medium Freighter
      },
    };
    const twoFreighters = {
      ships: { 3: 2 },
      cargo_minerals: { ironium: 380, boranium: 0, germanium: 0 },
      cargo_colonists: 0,
    };
    const resF = computeProportionalCargoSplit(splitState, twoFreighters, { 3: 1 });
    assert.deepEqual(resF.cargo_minerals, { ironium: 190, boranium: 0, germanium: 0 });
    assert.equal(resF.newUsed, 190);
    assert.equal(resF.remUsed, 190);

    const twoColonies = {
      ships: { 2: 2 },
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      cargo_colonists: 5000,
    };
    const resC = computeProportionalCargoSplit(splitState, twoColonies, { 2: 1 });
    assert.equal(resC.cargo_colonists, 2500);
    assert.equal(resC.newUsed, 25);
    assert.equal(resC.remUsed, 25);

    const mixedFull = {
      ships: { 2: 2 },
      cargo_minerals: { ironium: 25, boranium: 0, germanium: 0 },
      cargo_colonists: 2450,
    };
    const resMix = computeProportionalCargoSplit(splitState, mixedFull, { 2: 1 });
    assert(resMix.newUsed <= resMix.newCap && resMix.remUsed <= resMix.remCap);
    assert.equal(resMix.cargo_minerals.ironium <= 25, true);
    assert.equal(resMix.cargo_colonists <= 2450, true);

    const mergedScoutCol = {
      ships: { 1: 1, 2: 1 },
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      cargo_colonists: 2500,
    };
    const splitColOut = computeProportionalCargoSplit(splitState, mergedScoutCol, { 2: 1 });
    assert.equal(splitColOut.cargo_colonists, 2500);
    assert.equal(splitColOut.newUsed, 25);
    assert.equal(splitColOut.remUsed, 0);
    const splitScoutOut = computeProportionalCargoSplit(splitState, mergedScoutCol, { 1: 1 });
    assert.equal(splitScoutOut.cargo_colonists, 0);
    assert.equal(splitScoutOut.newUsed, 0);
    assert.equal(splitScoutOut.remUsed, 25);

    // 11. Validate isPlanetIdle, strict isFleetIdle, and isOrderWarningLog
    assert.equal(isPlanetIdle({ staged_orders: {} }, { id: 1, queue: [] }), true);
    assert.equal(
      isPlanetIdle(
        { staged_orders: { planet_queues: { 1: [{ kind: "Mine", count: 1 }] } } },
        { id: 1, queue: [] }
      ),
      false
    );
    assert.equal(
      isPlanetIdle(
        { staged_orders: { planet_queues: { 1: [] } } },
        { id: 1, queue: [{ kind: "Factory", count: 2 }] }
      ),
      true
    );

    assert.equal(isFleetIdle({ staged_orders: {} }, { x: 10, y: 10, waypoints: [] }), true);
    assert.equal(
      isFleetIdle(
        { staged_orders: {} },
        { x: 10, y: 10, waypoints: [{ x: 10, y: 10, task: "Colonize", target_fleet_id: null }] }
      ),
      false
    );
    assert.equal(
      isFleetIdle(
        { staged_orders: {} },
        { x: 10, y: 10, waypoints: [{ x: 10, y: 10, task: "LayMines", target_fleet_id: null }] }
      ),
      false
    );
    assert.equal(
      isFleetIdle(
        {
          staged_orders: {
            fleet_waypoints: { 9: [{ x: 50, y: 50, task: "None", target_fleet_id: null }] },
          },
        },
        { id: 9, x: 10, y: 10, waypoints: [{ x: 10, y: 10, task: "None" }] }
      ),
      false
    );

    assert.equal(isOrderWarningLog({ category: "Warning", message: "Mayflower #1 cannot colonize Sol." }), true);
    assert.equal(isOrderWarningLog({ category: "Warning", message: "Scout #1 cannot lay mines." }), true);
    assert.equal(isOrderWarningLog({ category: "Warning", message: "Scout #1 ran out of fuel." }), true);
    assert.equal(isOrderWarningLog({ category: "Info", message: "Colonized Vega with 2500 colonists." }), false);
    assert.equal(isOrderWarningLog({ category: "Warning", message: "Ground invasion repelled." }), true);
    assert.equal(isOrderWarningLog({ category: "Warning", message: "Enemy starbase blocks invasion." }), true);
    assert.equal(isInvasionSuccessLog({ category: "Success", message: "Ground invasion captured Antares!" }), true);
    assert.equal(isInvasionSuccessLog({ category: "Warning", message: "Ground invasion repelled!" }), false);

    // 12. Validate planetHabVisual size & contrast scaling
    const h10 = planetHabVisual(10, false);
    const h40 = planetHabVisual(40, false);
    const h75 = planetHabVisual(75, false);
    const h95 = planetHabVisual(95, false);
    assert(h10.radius < h40.radius && h40.radius < h75.radius && h75.radius < h95.radius);
    assert(
      (h95.radius * h95.radius) / (h40.radius * h40.radius) >= 3.0,
      `Expected >=3x area contrast between 95% and 40% worlds: r95=${h95.radius}, r40=${h40.radius}`
    );
    assert.equal(h95.color, "#6ab887");
    assert.equal(h95.rim, "#b4dfc2");
    assert.equal(h10.color, "#d48e59");
    assert.equal(planetHabVisual(95, false, null, "classic").color, "#22c55e");

    const h95Ov = planetHabVisual(95, true);
    assert(h95Ov.radius > h95.radius, "Habitability overlay should scale prime circles even larger");

    // 13. Validate clickable turn log target resolution & disambiguation
    const logTestGs = {
      view: {
        owned_fleets: [
          { id: 101, name: "Scout #1", x: 110, y: 220 },
          { id: 110, name: "Scout #10", x: 330, y: 440 },
        ],
        owned_planets: [{ id: 1, name: "Sol", x: 50, y: 60 }],
        planet_reports: [
          { id: 1, name: "Sol", x: 50, y: 60 },
          { id: 2, name: "Sol Frontier", x: 140, y: 180 },
          { id: 3, name: "Vega", x: 250, y: 300 },
        ],
      },
    };
    assert.deepEqual(
      resolveLogEntryTarget(logTestGs, { target: "Tech", message: "Research complete: Weapons reached level 4!" }),
      { kind: "tech", label: "Tech Tree" }
    );
    assert.deepEqual(
      resolveLogEntryTarget(logTestGs, { target: { Fleet: 110 }, message: "Scout #10 cannot colonize Sol Frontier." }),
      { kind: "fleet", fleetId: 110, x: 330, y: 440, label: "Scout #10" }
    );
    assert.deepEqual(
      resolveLogEntryTarget(logTestGs, { target: { Planet: 3 }, message: "Lost Destroyer #9 cannot colonize Vega." }),
      { kind: "planet", planetId: 3, x: 250, y: 300, label: "Vega" }
    );
    assert.deepEqual(
      resolveLogEntryTarget(logTestGs, { target: { Planet: 2 }, message: "Surveyed Sol Frontier." }),
      { kind: "planet", planetId: 2, x: 140, y: 180, label: "Sol Frontier" }
    );
    assert.deepEqual(
      resolveLogEntryTarget(logTestGs, { target: { Coords: { x: 412, y: 189 } }, message: "Minefield hit!" }),
      { kind: "coords", x: 412, y: 189, label: "(412, 189)" }
    );
    assert.equal(
      resolveLogEntryTarget(logTestGs, { target: null, message: "Colonists arrived cleanly in transport." }),
      null
    );

    // 14. Phase 4A: 3-axis env formatting, yellow/red planetHabVisual, Terraform/Alchemy queue parsing
    assert.equal(formatGravTick(50), "1.00g");
    assert.equal(formatTempTick(50), "0°C");
    assert.equal(formatRadTick(50), "50mR");
    assert.deepEqual(parseQueueKind("Terraform"), { type: "Terraform", label: "Terraform +1%" });
    assert.deepEqual(parseQueueKind("MineralAlchemy"), { type: "MineralAlchemy", label: "Mineral Alchemy" });
    const hYellow = planetHabVisual(-4, false, 18);
    assert.equal(hYellow.color, "#d9ba62");
    const hRed = planetHabVisual(-10, false, -2);
    assert.equal(hRed.color, "#c96e6e");
    assert.equal(catalog.terraform_cost.resources, 100);
    assert.equal(catalog.alchemy_cost.resources, 100);

    // 15. Phase 4C: Race Wizard normalization & /api/race/preview across all 10 presets
    const rwMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "race_wizard.js")).href);
    assert.equal(rwMod.PRT_META.length, 10);
    assert.equal(rwMod.LRT_META.length, 14);
    for (const preset of catalog.race_presets) {
      const resp = await fetch(`${baseUrl}/api/race/preview`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(preset),
      });
      assert.equal(resp.status, 200, `Preview failed for ${preset.prt}`);
      const bd = await resp.json();
      assert.equal(bd.starting_points, 1650);
      assert(bd.is_valid && bd.remaining >= 0, `Preset ${preset.prt} AP invalid: ${JSON.stringify(bd)}`);
    }
    const normCustom = rwMod.normalizeImportedRace(
      {
        name: "Tuned Nomads",
        prt: "It",
        lrts: ["Ife", "BogusLrt", "Bet"],
        grav: { min: 90, max: 20, immune: false },
        temp: { min: 10, max: 90, immune: true },
        growth_rate: 99,
        colonists_per_res: 200,
        leftover_spend: "Factories",
      },
      catalog.race_presets[0]
    );
    assert.deepEqual(normCustom.lrts, ["Ife", "Bet"]);
    assert.equal(normCustom.grav.min, 20);
    assert.equal(normCustom.grav.max, 90);
    assert.equal(normCustom.temp.immune, true);
    assert.equal(normCustom.growth_rate, 20);
    assert.equal(normCustom.colonists_per_res, 700);
    assert.equal(normCustom.leftover_spend, "Factories");

    // 16. Phase 4.5: Auto* queue helpers & template sanitization
    assert.deepEqual(parseQueueKind("AutoMine"), { type: "AutoMine", label: "Auto Mine", isAuto: true });
    assert.deepEqual(parseQueueKind("AutoFactory"), { type: "AutoFactory", label: "Auto Factory", isAuto: true });
    assert.deepEqual(parseQueueKind("AutoDefense"), { type: "AutoDefense", label: "Auto Defense", isAuto: true });
    assert.deepEqual(parseQueueKind("AutoTerraform"), { type: "AutoTerraform", label: "Auto Terraform", isAuto: true });

    const autoTpl = [
      { kind: "Scanner", count: 1 },
      { kind: "AutoMine", count: 10 },
      { kind: "AutoTerraform", count: 5 },
      { kind: { Ship: 1 }, count: 2 },
      { kind: { Ship: 999 }, count: 1 },
    ];
    const normPaste = sanitizeQueueTemplate(autoTpl, new Set([1]), false, true);
    assert.equal(normPaste.length, 3);
    const arPaste = sanitizeQueueTemplate(autoTpl, new Set([1]), true, false);
    assert.equal(arPaste.length, 2);

    // 17. Audit parity checks: Classic AR Energy/hab colonyGrossRes, IS/TT/MA/PP raceQueueUnitCost, WM/Energy defenseCoveragePct, NAS 2x scanner
    const arEmp = { race: { prt: "Ar", colonists_per_res: 1000, lrts: [] }, tech: { energy: 9 } };
    assert.equal(colonyGrossRes({ population: 50_000, factories: 0, is_orbital_colony: true }, arEmp), 213);
    const customEmp = {
      race: { prt: "Is", mine_cost: 4, factory_cost: 8, factory_less_germ: true, lrts: ["Tt", "Ma", "Nas"] },
      tech: { energy: 23, electronics: 10, biotechnology: 3 },
    };
    assert.equal(raceQueueUnitCost("Defense", catalog, customEmp).resources, 9);
    assert.equal(raceQueueUnitCost("Terraform", catalog, customEmp).resources, 70);
    assert.equal(raceQueueUnitCost("MineralAlchemy", catalog, customEmp).resources, 25);
    assert.equal(raceQueueUnitCost("Factory", catalog, customEmp).minerals.germanium, 3);
    assert(defenseCoveragePct(100, { prt: "Wm" }, { energy: 23 }) < 65);
    assert(defenseCoveragePct(100, { prt: "Joat" }, { energy: 23 }) > 95);
    const nasScan = planetScannerCombinedRanges(
      { view: { empire: customEmp }, design_stats: {} },
      { has_scanner: true }
    );
    assert.equal(nasScan.normal, 640); // 320 * 2x NAS
    assert.equal(nasScan.pen, 0); // NAS removes planetary pen scanner

    // 18. Milestone 1A parity: SS cargo-free cloak, IFE -15% fuel, capped Auto* research spillover, AR SpaceDock OR trait
    const ssCargoState = {
      design_stats: { "1": { mass: 100, cloak_pts: 300 } },
      view: { empire: { race: { prt: "Ss", lrts: [] } } },
    };
    const ladenFleet = { ships: { "1": 1 }, cargo_minerals: { ironium: 200, boranium: 0, germanium: 0 }, cargo_colonists: 0 };
    assert.equal(fleetCloakPct(ssCargoState, ladenFleet), 75);
    const joatCargoState = {
      ...ssCargoState,
      view: { empire: { race: { prt: "Joat", lrts: [] } } },
    };
    assert.equal(fleetCloakPct(joatCargoState, ladenFleet), 50);

    const fuelBaseState = {
      design_stats: { "1": { mass: 100, cargo_capacity: 0, fuel_eff: [0, 0, 0, 0, 100, 100, 100, 100, 100, 100] } },
      view: { empire: { race: { prt: "Joat", lrts: [] } } },
    };
    const fuelIfeState = {
      ...fuelBaseState,
      view: { empire: { race: { prt: "Joat", lrts: ["Ife"] } } },
    };
    const fuelFleet = { ships: { "1": 1 }, cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 }, cargo_colonists: 0 };
    assert.equal(estimateLegFuel(fuelBaseState, fuelFleet, 200, 5), 100);
    assert.equal(estimateLegFuel(fuelIfeState, fuelFleet, 200, 5), 85);

    const cappedAutoRpState = {
      staged_orders: { research_pct: 25 },
      view: {
        empire: { research_pct: 25, race: { prt: "Joat", colonists_per_res: 1000, factory_operable: 10, mine_operable: 10, factory_output: 10 } },
        owned_planets: [{ id: 1, population: 10_000, mines: 10, factories: 10, defenses: 100, queue: [{ kind: "AutoMine", count: 5 }] }],
        planet_reports: [{ id: 1, hab_now: 100, hab_after_terraform: 100 }],
      },
    };
    assert.equal(estimatedResearchRpYr(cappedAutoRpState), 20); // All unspent spills into research when AutoMine capped at 10

    const sdTrait = catalog.hull_traits?.SpaceDock;
    assert.equal(traitReqStatus(sdTrait, { prt: "Ar", lrts: [] }).allowed, false);
    assert.equal(traitReqStatus(sdTrait, { prt: "Ar", lrts: ["Isb"] }).allowed, true);
    assert.equal(traitReqStatus(sdTrait, { prt: "Joat", lrts: [] }).allowed, false);
    assert.equal(traitReqStatus(sdTrait, { prt: "Joat", lrts: ["Isb"] }).allowed, true);

    const dirtyTpl = [
      { kind: "AutoMine", count: 5000 },
      { kind: "BogusOrder", count: 3 },
      { kind: "Mine", count: 4 },
      { kind: { Ship: 99999 }, count: 2 },
      { kind: { Ship: 1 }, count: 2.7 },
    ];
    const cleanTpl = sanitizeQueueTemplate(dirtyTpl, new Set([1]), false, false);
    assert.equal(cleanTpl.length, 3);
    assert.equal(cleanTpl[0].kind, "Mine");
    assert.deepEqual(cleanTpl[1].kind, { Ship: 1 });
    assert.equal(cleanTpl[1].count, 2);
    assert.equal(cleanTpl[2].kind, "AutoMine");
    assert.equal(cleanTpl[2].count, 999);

    // 18. Mine-sweep & mine-hit logs flag as warnings and resolve (x, y) jump targets
    const sweepEntry = {
      category: "Warning",
      target: { Coords: { x: 620, y: 640 } },
      message: "Enemy forces swept 224 mines from our Standard minefield (70 left) at (620, 640)!",
    };
    const clearEntry = {
      category: "Warning",
      target: { Coords: { x: 315, y: 480 } },
      message: "Enemy forces swept and cleared our Heavy minefield (-180 mines) at (315, 480)!",
    };
    assert.equal(isOrderWarningLog(sweepEntry), true);
    assert.equal(isOrderWarningLog(clearEntry), true);
    const sweepTarget = resolveLogEntryTarget({ view: { owned_fleets: [], planet_reports: [] } }, sweepEntry);
    assert.deepEqual(sweepTarget, { kind: "coords", x: 620, y: 640, label: "(620, 640)" });

    // 19. Enemy velocity vector heading & warp formatting helpers
    assert.deepEqual(headingCompassLabel(0, -25), { deg: 0, cardinal: "N" });
    assert.deepEqual(headingCompassLabel(25, 0), { deg: 90, cardinal: "E" });
    assert.deepEqual(headingCompassLabel(0, 25), { deg: 180, cardinal: "S" });
    assert.deepEqual(headingCompassLabel(-25, 0), { deg: 270, cardinal: "W" });
    assert.deepEqual(headingCompassLabel(18, -18), { deg: 45, cardinal: "NE" });
    assert.deepEqual(headingCompassLabel(-18, 18), { deg: 225, cardinal: "SW" });
    assert.equal(headingCompassLabel(0, 0), null);

    assert.deepEqual(formatScannedFleetMotion({ warp: 7, heading_dx: 18, heading_dy: -18 }), {
      moving: true,
      warp: 7,
      deg: 45,
      cardinal: "NE",
      reach: 49,
      shortText: "W7 NE",
      detailText: "Warp 7 • Heading 045° (NE) • 49 ly/yr",
    });
    assert.deepEqual(formatScannedFleetMotion({ warp: 0, heading_dx: 0, heading_dy: 0 }), {
      moving: false,
      warp: 0,
      deg: null,
      cardinal: null,
      reach: 0,
      shortText: "Stationary",
      detailText: "Stationary (Warp 0)",
    });

    // 20. Battle notification location resolution (planet match + deep-space coords fallback)
    const battleTestGs = {
      view: {
        planet_reports: [{ id: 7, name: "Kappa Cassiopeiae", x: 185, y: 240 }],
      },
    };
    assert.deepEqual(
      resolveBattleLocationTarget(battleTestGs, { planet_name: "Kappa Cassiopeiae", location_x: 185, location_y: 240 }),
      { kind: "planet", planetId: 7, x: 185, y: 240, label: "Kappa Cassiopeiae" }
    );
    assert.deepEqual(
      resolveBattleLocationTarget(battleTestGs, { planet_name: null, location_x: 312.4, location_y: 518.9 }),
      { kind: "coords", x: 312.4, y: 518.9, label: "(312, 519)" }
    );

    // 85-86. Overlapping minefield hit priority (smallest radius first + tie-breakers) and stacked tooltip
    const largeMf = { id: 10, owner: 1, mine_type: "Standard", x: 400, y: 400, mines: 10000 };
    const smallMf = { id: 11, owner: 1, mine_type: "Heavy", x: 420, y: 410, mines: 400 };
    assert.deepEqual(
      findMinefieldHits([largeMf, smallMf], 425, 412).map((m) => m.id),
      [11, 10]
    );
    assert.deepEqual(
      findMinefieldHits([largeMf, smallMf], 320, 400).map((m) => m.id),
      [10]
    );
    assert.deepEqual(findMinefieldHits([largeMf, smallMf], 250, 250), []);

    const eqA = { id: 21, owner: 2, mine_type: "SpeedTrap", x: 500, y: 500, mines: 900 };
    const eqB = { id: 22, owner: 2, mine_type: "SpeedTrap", x: 520, y: 500, mines: 900 };
    assert.deepEqual(
      findMinefieldHits([eqA, eqB], 516, 500).map((m) => m.id),
      [22, 21]
    );

    const mfTipHtml = formatMinefieldTooltipHtml([smallMf, largeMf], { id: 1, race: { prt: "Sd" } });
    assert(mfTipHtml.startsWith("<strong>Heavy Minefield #11</strong>"), `unexpected primary header: ${mfTipHtml}`);
    assert(mfTipHtml.includes("SD Field Scanner: 20.0 ly"), `missing SD scanner line: ${mfTipHtml}`);
    assert(mfTipHtml.includes("Overlapping (1):"), `missing overlapping count: ${mfTipHtml}`);
    assert(mfTipHtml.includes("Standard #10") && mfTipHtml.includes("r=100.0 ly"), `missing secondary field: ${mfTipHtml}`);

    // 87-91. Starmap normalized bubble helpers, compact mass/pop labels, and layer defaults
    assert.deepEqual(DEFAULT_MAP_LAYERS, {
      minefields: true,
      friendlyFleets: true,
      enemyFleets: true,
      patrolZones: true,
      idleFleets: true,
      shipTypes: true,
    });
    {
      const planetA = { id: 101, name: "Kestrel", x: 100, y: 200 };
      const planetB = { id: 102, name: "Vega", x: 150, y: 200 };
      const idleFl = {
        id: 1,
        name: "Scout Alpha",
        owner: 1,
        x: 100.3,
        y: 200,
        ships: { 10: 1 },
        waypoints: [],
      };
      const nearPlanetFl = {
        id: 2,
        name: "Deep Space",
        owner: 1,
        x: 101.0,
        y: 200,
        ships: { 10: 1 },
        waypoints: [],
      };
      const baseHoldGs = {
        human_empire_id: 1,
        design_stats: { 10: { warp_speed: 6, can_colonize: false } },
        view: {
          empire: { id: 1, designs: [{ id: 10, name: "Scout" }] },
          owned_planets: [],
          planet_reports: [planetA, planetB],
          owned_fleets: [idleFl, nearPlanetFl],
          scanned_fleets: [],
          recent_replays: [],
        },
        staged_orders: { fleet_waypoints: {} },
      };
      assert.equal(isFleetIdle(baseHoldGs, idleFl), true);
      assert.equal(isFleetGuarding(baseHoldGs, idleFl), false);
      assert.deepEqual(describeFleetMapStatus(baseHoldGs, idleFl), {
        kind: "idle",
        label: "Idle — no orders",
      });

      // buildHoldWaypoint snaps to planet within <0.5 ly, stays deep-space at 1.0 ly
      const holdOrbit = buildHoldWaypoint(baseHoldGs, idleFl);
      assert.equal(holdOrbit.planet_id, 101);
      assert.equal(holdOrbit.x, 100);
      assert.equal(holdOrbit.y, 200);
      assert.equal(holdOrbit.warp, 6);
      assert.equal(holdOrbit.task, "Hold");
      const holdSpace = buildHoldWaypoint(baseHoldGs, nearPlanetFl);
      assert.equal(holdSpace.planet_id, null);
      assert.equal(holdSpace.x, 101.0);
      assert.equal(holdSpace.y, 200);
      assert.equal(holdSpace.task, "Hold");

      // toggleFleetHoldWaypoints ON / OFF / forceState / preserve subsequent queued wp
      const guardWps = toggleFleetHoldWaypoints(baseHoldGs, idleFl);
      assert.deepEqual(guardWps, [holdOrbit]);
      const guardGs = {
        ...baseHoldGs,
        staged_orders: { fleet_waypoints: { "1": guardWps } },
      };
      assert.equal(isFleetGuarding(guardGs, idleFl), true);
      assert.equal(isFleetIdle(guardGs, idleFl), false);
      assert.deepEqual(describeFleetMapStatus(guardGs, idleFl), {
        kind: "guard",
        label: "On Guard / Hold",
      });
      // forceState = true is idempotent when already guarding
      assert.deepEqual(toggleFleetHoldWaypoints(guardGs, idleFl, true), [holdOrbit]);
      // Toggle OFF clears to []
      assert.deepEqual(toggleFleetHoldWaypoints(guardGs, idleFl), []);
      // Toggle OFF preserves subsequent queued waypoint
      const queuedWp = { x: 150, y: 200, planet_id: 102, target_fleet_id: null, warp: 6, task: "None" };
      const holdThenMoveGs = {
        ...baseHoldGs,
        staged_orders: { fleet_waypoints: { "1": [holdOrbit, queuedWp] } },
      };
      assert.deepEqual(toggleFleetHoldWaypoints(holdThenMoveGs, idleFl, false), [queuedWp]);

      // insertWaypointInOrder replaces standing Hold cleanly
      const newDest = { x: 150, y: 200, planet_id: 102, target_fleet_id: null, warp: 6, task: "None" };
      assert.deepEqual(insertWaypointInOrder([holdOrbit], newDest, idleFl), [newDest]);
      const intWp = { x: 160, y: 200, planet_id: null, target_fleet_id: 99, warp: 6, task: "None" };
      assert.deepEqual(insertWaypointInOrder([holdOrbit], intWp, idleFl), [intWp]);

      // describeFleetMapStatus covers moving, moving-to-hold, patrol, remote mining
      const movingGs = {
        ...baseHoldGs,
        staged_orders: { fleet_waypoints: { "1": [newDest] } },
      };
      assert.deepEqual(describeFleetMapStatus(movingGs, idleFl), {
        kind: "moving",
        label: "Moving → Vega (W6)",
      });
      const moveHoldGs = {
        ...baseHoldGs,
        staged_orders: { fleet_waypoints: { "1": [{ ...newDest, task: "Hold" }] } },
      };
      assert.deepEqual(describeFleetMapStatus(moveHoldGs, idleFl), {
        kind: "moving",
        label: "Moving → Vega (W6) → Hold",
      });
      const patrolGs = {
        ...baseHoldGs,
        staged_orders: {
          fleet_waypoints: {
            "1": [{ x: 100, y: 200, planet_id: 101, target_fleet_id: null, warp: 6, task: { Patrol: { radius: 120, warp: 6 } } }],
          },
        },
      };
      assert.deepEqual(describeFleetMapStatus(patrolGs, idleFl), {
        kind: "task",
        label: "Patrol (120 ly)",
      });
      const mineGs = {
        ...baseHoldGs,
        staged_orders: {
          fleet_waypoints: {
            "1": [{ x: 100, y: 200, planet_id: 101, target_fleet_id: null, warp: 6, task: "RemoteMine" }],
          },
        },
      };
      assert.deepEqual(describeFleetMapStatus(mineGs, idleFl), {
        kind: "task",
        label: "Remote Mining",
      });

      // computePreTurnAlerts omits fleet from idle alerts once placed on Hold
      const alertsBefore = computePreTurnAlerts({
        ...baseHoldGs,
        view: { ...baseHoldGs.view, owned_fleets: [idleFl] },
      });
      assert(
        alertsBefore.alerts.some((a) => /idle/i.test(a.label) || /idle/i.test(a.detail)),
        "expected idle alert before Hold"
      );
      const alertsAfter = computePreTurnAlerts({
        ...guardGs,
        view: { ...baseHoldGs.view, owned_fleets: [idleFl] },
      });
      assert(
        !alertsAfter.alerts.some((a) => /idle/i.test(a.label) || /idle/i.test(a.detail)),
        `expected no idle alert after Hold, got ${JSON.stringify(alertsAfter.alerts)}`
      );

      // simulateFleetRouteFuel halts at Hold without simulating unreachable subsequent legs
      const fuelHoldFl = { ...idleFl, fuel: 10, repeat_orders: true };
      const farDryLeg = { x: 900, y: 200, planet_id: null, target_fleet_id: null, warp: 9, task: "None" };
      const fuelHoldGs = {
        ...baseHoldGs,
        design_stats: {
          10: {
            warp_speed: 6,
            free_warp: 1,
            fuel_capacity: 100,
            mass: 30,
            fuel_per_100kt_by_warp: [0, 0, 50, 100, 150, 200, 300, 450, 700, 1000, 1400],
          },
        },
        staged_orders: { fleet_waypoints: { "1": [holdOrbit, farDryLeg] } },
      };
      const holdSim = simulateFleetRouteFuel(fuelHoldGs, fuelHoldFl);
      assert.equal(holdSim.legs.length, 1);
      assert.equal(holdSim.totalEtaYr, 0);
      assert.equal(holdSim.totalBurned, 0);
      assert.equal(holdSim.runsDry, false);
      assert.equal(holdSim.runsDryOnRepeat, false);
    }
    assert.equal(computeNormalizedBubbleRadius(0, 1000), 0);
    assert.equal(computeNormalizedBubbleRadius(1000, 1000, { minR: 6, maxR: 28 }), 28);
    const quarterR = computeNormalizedBubbleRadius(250, 1000, { minR: 6, maxR: 28 });
    assert(Math.abs(quarterR - 17) < 0.01, `expected sqrt(0.25)=0.5 midpoint radius 17, got ${quarterR}`);
    assert.equal(formatCompactMass(450), "450 kT");
    assert.equal(formatCompactMass(2350), "2.4k kT");
    assert.equal(formatCompactMass(18400), "18k kT");
    assert.equal(formatCompactPop(42_000), "42k");
    assert.equal(formatCompactPop(1_600_000), "1.6M");
    const mockGs = { design_stats: { 10: { mass: 120 }, 11: { mass: 400 } } };
    const ownedFl = { id: 1, ships: { 10: 5, 11: 2 }, cargo_minerals: { ironium: 30, boranium: 20, germanium: 10 }, cargo_colonists: 500 };
    assert.equal(fleetDisplayMass(mockGs, ownedFl, true), 5 * 120 + 2 * 400 + 60 + 5);
    assert.equal(fleetDisplayMass(mockGs, { id: 2, estimated_mass: 3200 }, false), 3200);

    // 92-95. Timeline DAG navigation, branch preference, fork metadata, and prev/next pointer
    const forkDag = [
      { id: 1, parent_id: null, year: 2400, branch_name: "Main", has_battles: false },
      { id: 2, parent_id: 1, year: 2401, branch_name: "Main", has_battles: false },
      { id: 3, parent_id: 2, year: 2402, branch_name: "Main", has_battles: true },
      { id: 4, parent_id: 3, year: 2403, branch_name: "Main", has_battles: false },
      { id: 5, parent_id: 2, year: 2402, branch_name: "Fork 1", has_battles: true },
      { id: 6, parent_id: 5, year: 2403, branch_name: "Fork 1", has_battles: false },
    ];
    const navOnFork = buildTimelineNavigation(forkDag, 5, "Fork 1");
    assert.equal(navOnFork.prevTurnId, 2);
    assert.equal(navOnFork.nextTurnId, 6);
    assert.deepEqual(
      navOnFork.branchPath.map((n) => n.id),
      [1, 2, 5, 6]
    );
    assert.equal(navOnFork.branches.length, 2);
    assert.equal(navOnFork.branches[1].forkFromYear, 2401);
    assert.equal(navOnFork.branches[1].forkFromBranch, "Main");
    assert.equal(navOnFork.branches[1].battleCount, 1);
    // At branch point (id 2, Yr 2401), preferredBranch selects which child ▶ steps into!
    assert.equal(buildTimelineNavigation(forkDag, 2, "Main").nextTurnId, 3);
    assert.equal(buildTimelineNavigation(forkDag, 2, "Fork 1").nextTurnId, 5);
    assert.equal(buildTimelineNavigation(forkDag, 1, "Main").prevTurnId, null);
    // Branch names are player-controlled and shown to spectators, so markup must stay inert
    assert.equal(
      timelineViewingNoteHtml(2401, "<img src=x onerror=alert(1)>"),
      " • Viewing Yr 2401 (&lt;img src=x onerror=alert(1)&gt;)"
    );
    assert.equal(timelineViewingNoteHtml(2401, null), " • Viewing Yr 2401 (Main)");

    // 96-99. Planet & Remote Mining Rate parity (surface cap, Homeworld 30% floor, AR orbital & unowned RemoteMine)
    const miningGs = {
      human_empire_id: 1,
      design_stats: { 7: { mining_rate: 12 } },
      staged_orders: {},
      view: {
        empire: {
          id: 1,
          race: { prt: "Joat", mine_operable: 10, mine_output: 12 },
        },
        owned_fleets: [],
      },
    };
    // 25,000 pop @ 10/10k => max 25 op mines (out of 40 built); mine_output=12 => floor(25*12*conc/1000)
    const stdColony = {
      id: 1,
      owner: 1,
      x: 100,
      y: 100,
      population: 25_000,
      mines: 40,
      is_homeworld: false,
      is_orbital_colony: false,
      concentrations: { ironium: 80, boranium: 50, germanium: 35 },
    };
    const stdMine = planetMiningRate(miningGs, stdColony);
    assert.deepEqual(
      { i: stdMine.ironium, b: stdMine.boranium, g: stdMine.germanium, tot: stdMine.total },
      { i: 24, b: 15, g: 10, tot: 49 }
    );

    // Homeworld 30% minimum concentration floor when depleted below 30%
    const depletedHw = {
      ...stdColony,
      is_homeworld: true,
      population: 100_000,
      mines: 100,
      concentrations: { ironium: 8, boranium: 15, germanium: 45 },
    };
    const hwMine = planetMiningRate(
      { ...miningGs, view: { ...miningGs.view, empire: { id: 1, race: { prt: "Joat", mine_operable: 10, mine_output: 10 } } } },
      depletedHw
    );
    assert.deepEqual(
      { i: hwMine.ironium, b: hwMine.boranium, g: hwMine.germanium },
      { i: 30, b: 30, g: 45 }
    );

    // AR orbital colony ignores surface mines and sums active stationary RemoteMine Robo-Miner fleets
    const arGs = {
      human_empire_id: 1,
      design_stats: { 7: { mining_rate: 12 } },
      staged_orders: {},
      view: {
        empire: { id: 1, race: { prt: "Ar", mine_operable: 10, mine_output: 10 } },
        owned_fleets: [
          {
            id: 50,
            owner: 1,
            x: 200,
            y: 300,
            ships: { 7: 2 }, // rate = 24
            waypoints: [
              { x: 200, y: 300, warp: 5, task: "None" },
              { x: 200, y: 300, warp: 0, task: "RemoteMine" },
            ],
          },
          {
            id: 51,
            owner: 1,
            x: 200,
            y: 300,
            ships: { 7: 3 },
            // Flying away next turn -> should NOT count as stationary remote mining at (200, 300)
            waypoints: [{ x: 260, y: 300, warp: 6, task: "RemoteMine" }],
          },
        ],
      },
    };
    assert.equal(fleetMiningRate(arGs, arGs.view.owned_fleets[0]), 24);
    const arColony = {
      id: 2,
      owner: 1,
      x: 200,
      y: 300,
      population: 50_000,
      mines: 30,
      is_homeworld: false,
      is_orbital_colony: true,
      concentrations: { ironium: 50, boranium: 3, germanium: 0 },
    };
    const arMine = planetMiningRate(arGs, arColony);
    // AR 50k pop -> floor(sqrt(50000/100)) = 22 innate mines -> floor(22*10*50/1000)=11 I innate mining
    assert.equal(arMine.surface.total, 11);
    assert.equal(arMine.remote.fleetCount, 1);
    assert.deepEqual(
      { i: arMine.ironium, b: arMine.boranium, g: arMine.germanium },
      { i: 23, b: 0, g: 0 } // 11 innate I + floor(24*50/100)=12 remote I; floor(24*3/100)=0 B (no .max(1) floor); 0% => 0 G
    );

    // Unowned PlanetReportView remote mining works for non-AR empires too
    const unownedRep = {
      id: 9,
      name: "Barren Rock",
      x: 200,
      y: 300,
      intel: { owner: null, concentrations: { ironium: 75, boranium: 50, germanium: 25 } },
    };
    const joatRemoteGs = {
      ...arGs,
      view: { ...arGs.view, empire: { id: 1, race: { prt: "Joat", mine_operable: 10, mine_output: 10 } } },
    };
    const unownedMine = planetMiningRate(joatRemoteGs, unownedRep);
    assert.equal(unownedMine.remote.fleetCount, 1);
    assert.deepEqual(
      { i: unownedMine.ironium, b: unownedMine.boranium, g: unownedMine.germanium },
      { i: 18, b: 12, g: 6 }
    );

    // Pooled multi-fleet remote mining sums raw rate before flooring (2x rate=8 at 10% => floor(16*10/100)=1, not 0)
    const pooledGs = {
      ...joatRemoteGs,
      design_stats: { 7: { mining_rate: 8 } },
      view: {
        ...joatRemoteGs.view,
        owned_fleets: [
          {
            id: 60,
            owner: 1,
            x: 200,
            y: 300,
            ships: { 7: 1 },
            waypoints: [{ x: 200, y: 300, warp: 1, task: "RemoteMine" }],
          },
          {
            id: 61,
            owner: 1,
            x: 200,
            y: 300,
            ships: { 7: 1 },
            waypoints: [{ x: 200, y: 300, warp: 1, task: "RemoteMine" }],
          },
        ],
      },
    };
    const pooledMine = planetMiningRate(pooledGs, {
      id: 10,
      name: "Low Conc",
      x: 200,
      y: 300,
      intel: { owner: null, concentrations: { ironium: 10, boranium: 10, germanium: 10 } },
    });
    assert.equal(pooledMine.remote.fleetCount, 2);
    assert.equal(pooledMine.remote.rawRate, 16);
    assert.deepEqual(
      { i: pooledMine.ironium, b: pooledMine.boranium, g: pooledMine.germanium },
      { i: 1, b: 1, g: 1 }
    );

    // 100-102. Timeline attrition sparkline scaling (sqrt perceptual scaling, kT vs ships toggle, 18% floor)
    const sparkPath = [
      { id: 1, year: 2400, battle_count: 0, enemy_kt_lost: 0, friendly_kt_lost: 0, enemy_ships_lost: 0, friendly_ships_lost: 0 },
      { id: 2, year: 2401, battle_count: 1, enemy_kt_lost: 2500, friendly_kt_lost: 100, enemy_ships_lost: 5, friendly_ships_lost: 1 },
      { id: 3, year: 2402, battle_count: 2, enemy_kt_lost: 10000, friendly_kt_lost: 2500, enemy_ships_lost: 20, friendly_ships_lost: 4, battles: [{ enemy_starbase_lost: true }] },
    ];
    const sparkKt = computeTimelineSparklineBars(sparkPath, "kt");
    assert.equal(sparkKt.metric, "kt");
    assert.equal(sparkKt.maxVal, 10000);
    assert.equal(sparkKt.totalBattleTurns, 2);
    assert.equal(sparkKt.totalEnemyVal, 12500);
    assert.equal(sparkKt.totalFriendlyVal, 2600);
    assert.equal(sparkKt.bars[0].upFrac, 0);
    assert.equal(sparkKt.bars[1].upFrac, 0.5); // sqrt(2500 / 10000) = 0.5
    assert.equal(sparkKt.bars[1].downFrac, 0.18); // sqrt(100 / 10000) = 0.10 -> clamped to 0.18 visibility floor
    assert.equal(sparkKt.bars[2].upFrac, 1.0);
    assert.equal(sparkKt.bars[2].starbaseLost, true);

    const sparkShips = computeTimelineSparklineBars(sparkPath, "ships");
    assert.equal(sparkShips.metric, "ships");
    assert.equal(sparkShips.maxVal, 20);
    assert.equal(sparkShips.bars[1].upFrac, 0.5); // sqrt(5 / 20) = 0.5
    assert.equal(sparkShips.bars[2].downFrac, Math.sqrt(4 / 20));

    // 103-105. SC2 / Classic Stars! Score & Power Graph geometry (multi-empire, total_ships, empire filter)
    const chartEmps = [
      { id: 1, name: "Humanoid", is_human: true },
      { id: 2, name: "Warmonger (#2)", is_human: false },
    ];
    const chartPts = [
      {
        turn_id: 10,
        year: 2400,
        empires: [
          { empire_id: 1, fleet_kt: 120, annual_resources: 60, unarmed_ships: 1, escort_ships: 2, capital_ships: 0 },
          { empire_id: 2, fleet_kt: 180, annual_resources: 55, unarmed_ships: 2, escort_ships: 2, capital_ships: 1 },
        ],
      },
      {
        turn_id: 11,
        year: 2401,
        empires: [
          { empire_id: 1, fleet_kt: 760, annual_resources: 140, unarmed_ships: 1, escort_ships: 4, capital_ships: 2 },
          { empire_id: 2, fleet_kt: 40, annual_resources: 20, unarmed_ships: 1, escort_ships: 0, capital_ships: 0 },
        ],
      },
    ];
    assert.equal(extractEmpireScoreMetric(chartPts[1].empires[0], "total_ships"), 7);
    const fleetSeries = computeScoreChartSeries(chartPts, chartEmps, "fleet_kt");
    assert.equal(fleetSeries.lines.length, 2);
    assert.equal(fleetSeries.rawMax, 760);
    assert(fleetSeries.yMax >= 760 && fleetSeries.yMax % 4 === 0);
    assert.equal(fleetSeries.yTicks.length, 5);
    assert.equal(fleetSeries.lines[0].coords[0].xFrac, 0);
    assert.equal(fleetSeries.lines[0].coords[1].xFrac, 1);
    assert.equal(fleetSeries.lines[0].latestValue, 760);
    assert.equal(fleetSeries.lines[1].peakValue, 180);
    const soloSeries = computeScoreChartSeries(chartPts, chartEmps, "annual_resources", new Set([2]));
    assert.equal(soloSeries.lines.length, 1);
    assert.equal(soloSeries.lines[0].empire.id, 1);
    assert.equal(soloSeries.rawMax, 140);

    // 106-109. Batch 2 helpers: resolveFleetLocationLabel, estimatePlanetPopDelta, computeSupersededComponentIds, VCR RS regen + design names
    const locGs = {
      view: {
        planet_reports: [{ id: 1, name: "Sol", x: 100, y: 200 }],
        empire: { race: { prt: "Joat", growth_rate: 15, lrts: [] } },
      },
    };
    assert.equal(resolveFleetLocationLabel(locGs, 100.2, 199.8), "Sol (100, 200)");
    assert.equal(resolveFleetLocationLabel(locGs, 100, 200, { prefixOrbit: true }), "Orbiting Sol (100, 200)");
    assert.equal(resolveFleetLocationLabel(locGs, 250, 300, { prefixOrbit: true }), "Deep Space (250, 300)");
    assert.equal(estimatePlanetPopDelta(locGs, { owner: 1, population: 100_000 }, { hab_now: 100, max_pop: 1_000_000 }), 15_000);
    assert(estimatePlanetPopDelta(locGs, { owner: 1, population: 1_050_000 }, { hab_now: 100, max_pop: 1_000_000 }) < 0);

    const supSet = computeSupersededComponentIds(
      catalog.components,
      { energy: 22, weapons: 22, propulsion: 22, construction: 22, electronics: 22, biotechnology: 22 },
      { prt: "Joat", lrts: [] },
      catalog.component_traits || {}
    );
    assert(supSet.has("MoleScanner"), "MoleScanner should be superseded by Elephant/Peerless Scanner at Tech 22");
    assert(!supSet.has("PeerlessScanner"), "Top Scanner PeerlessScanner must remain active");

    const rsReplay = {
      initial_stacks: [
        {
          stack_id: 1,
          empire_id: 1,
          design: { id: 1, name: "Regen Frigate", hull: "Frigate" },
          count: 2,
          start_x: 1,
          start_y: 4,
          max_shields: 200,
          max_armor: 100,
          battle_speed: 1.5,
          shields_per_ship: 100,
          has_shield_regen: true,
        },
        {
          stack_id: 2,
          empire_id: 2,
          design: { id: 2, name: "Raider", hull: "Scout" },
          count: 1,
          start_x: 8,
          start_y: 4,
          max_shields: 0,
          max_armor: 50,
          battle_speed: 2.0,
        },
      ],
      events: [
        { RoundStart: { round: 1 } },
        { FireBeam: { attacker: 2, target: 1, weapon_name: "Laser", shield_dmg: 100, armor_dmg: 0, kills: 0 } },
        { RoundStart: { round: 2 } },
      ],
    };
    const rsFrames = buildReplayFrames(rsReplay);
    assert.equal(rsFrames[2].stacks.get(1).shields, 100);
    assert(rsFrames[2].text.includes("#2 [Raider] -> #1 [Regen Frigate]"), `Expected design names in VCR log: ${rsFrames[2].text}`);
    assert.equal(rsFrames[3].stacks.get(1).shields, 120, "Expected Lrt::Rs +10% (20) shield regen at Round 2 start");

    // 110-113. Batch 3 helpers: fleetCanColonize, fleetHasRadiatingEngine, simulateFleetRouteFuel, computePreTurnAlerts
    const safetyGs = {
      human_empire_id: 1,
      design_stats: {
        1: {
          mass: 40,
          fuel_capacity: 50,
          fuel_eff: [0, 35, 70, 100, 130, 180, 240, 320, 420, 600],
          free_warp: 1,
          fuel_gen_per_year: 0,
          is_ramscoop: false,
          engine_count: 1,
          can_colonize: false,
          is_radiating: true,
          driver_warp: 0,
        },
        2: {
          mass: 80,
          fuel_capacity: 200,
          fuel_eff: [0, 30, 60, 100, 120, 150, 200, 280, 380, 500],
          free_warp: 1,
          can_colonize: true,
          is_radiating: false,
        },
        3: { driver_warp: 6 },
      },
      staged_orders: {},
      view: {
        empire: { id: 1, race: { prt: "Joat", lrts: [] }, designs: [] },
        owned_planets: [
          { id: 10, name: "Home", x: 0, y: 0, starbase: 3, population: 1_050_000, queue: [{ kind: "PacketIronium", count: 1 }] },
          { id: 11, name: "Outpost", x: 60, y: 0, starbase: null, population: 20_000, queue: [] },
        ],
        planet_reports: [
          { id: 10, name: "Home", x: 0, y: 0, max_pop: 1_000_000 },
          { id: 11, name: "Outpost", x: 60, y: 0, max_pop: 1_000_000 },
        ],
        owned_fleets: [
          {
            id: 1,
            name: "Rad Scout",
            owner: 1,
            x: 0,
            y: 0,
            fuel: 10,
            ships: { 1: 1 },
            cargo_colonists: 500,
            cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
            waypoints: [{ x: 100, y: 0, warp: 9, task: "Colonize", planet_id: 11 }],
          },
          {
            id: 2,
            name: "Mayflower",
            owner: 1,
            x: 60,
            y: 0,
            fuel: 200,
            ships: { 2: 1 },
            cargo_colonists: 0,
            cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
            waypoints: [],
          },
        ],
        recent_replays: [],
      },
    };
    safetyGs.view.owned_planets[0].packet_dest = 11;
    safetyGs.view.owned_planets[0].packet_warp = 6;
    assert.equal(fleetCanColonize(safetyGs, safetyGs.view.owned_fleets[0]), false);
    assert.equal(fleetCanColonize(safetyGs, safetyGs.view.owned_fleets[1]), true);
    assert.equal(fleetHasRadiatingEngine(safetyGs, safetyGs.view.owned_fleets[0]), true);

    const drySim = simulateFleetRouteFuel(safetyGs, safetyGs.view.owned_fleets[0], [
      { x: 120, y: 0, warp: 9 },
    ]);
    assert.equal(drySim.runsDry, true);
    assert.equal(drySim.firstDryLegIdx, 0);

    // Passing through Home Starbase (0, 0) mid-route tops tank back up to 200 mg!
    const refuelSim = simulateFleetRouteFuel(safetyGs, safetyGs.view.owned_fleets[1], [
      { x: 0, y: 0, warp: 5 },
      { x: 20, y: 0, warp: 5 },
    ]);
    assert.equal(refuelSim.legs[0].refueled, true);
    assert.equal(refuelSim.legs[0].fuelAfter, 200);
    assert.equal(refuelSim.runsDry, false);

    const alertDigest = computePreTurnAlerts(safetyGs, catalog);
    assert(alertDigest.dangerCount >= 3, `Expected fuel, radiating, and packet impact danger alerts: ${JSON.stringify(alertDigest)}`);
    assert(alertDigest.alerts.some((a) => a.severity === "danger" && a.detail.includes("Radiating")));
    assert(alertDigest.alerts.some((a) => a.severity === "danger" && a.detail.includes("kinetic impact")));
    assert(alertDigest.alerts.some((a) => a.severity === "warn" && a.detail.includes("Idle colonizer")));

    // W7 driver launching at W5 onto W5 catcher produces 0 kinetic-impact alerts; W7 onto W5 produces danger
    const slowPktGs = structuredClone(safetyGs);
    slowPktGs.design_stats[3] = { driver_warp: 7 };
    slowPktGs.design_stats[4] = { driver_warp: 5 };
    slowPktGs.view.owned_planets[1].starbase = 4;
    slowPktGs.view.owned_planets[0].packet_dest = 11;
    slowPktGs.view.owned_planets[0].packet_warp = 5;
    const slowPktAlerts = computePreTurnAlerts(slowPktGs, catalog);
    assert(
      !slowPktAlerts.alerts.some((a) => a.detail.includes("kinetic impact")),
      `W7 launching at W5 onto W5 catcher should have 0 kinetic-impact alerts: ${JSON.stringify(slowPktAlerts)}`
    );
    slowPktGs.view.owned_planets[0].packet_warp = 7;
    const fastPktAlerts = computePreTurnAlerts(slowPktGs, catalog);
    assert(
      fastPktAlerts.alerts.some((a) => a.severity === "danger" && a.detail.includes("kinetic impact")),
      `W7 launching at W7 onto W5 catcher should emit kinetic-impact danger alert: ${JSON.stringify(fastPktAlerts)}`
    );

    // Standing AutoPacket* helpers: parseQueueKind, raceQueueUnitCost, sanitizeQueueTemplate, estimatedResearchRpYr, computePreTurnAlerts
    const autoMixParsed = parseQueueKind("AutoPacketMixed");
    assert.equal(autoMixParsed.isAuto, true);
    assert.equal(autoMixParsed.isPacket, true);
    assert.equal(parseQueueKind("PacketIronium").isPacket, true);
    assert.equal(raceQueueUnitCost("AutoPacketIronium", catalog, { race: { prt: "Joat", lrts: [] } }).minerals.ironium, 110);
    assert.equal(raceQueueUnitCost("AutoPacketMixed", catalog, { race: { prt: "Pp", lrts: [] } }).minerals.boranium, 40);

    const sanitizedAr = sanitizeQueueTemplate(
      [
        { kind: "AutoFactory", count: 5 },
        { kind: "AutoPacketMixed", count: 4 },
        { kind: "AutoPacketIronium", count: 2 },
      ],
      new Set(),
      true,
      true
    );
    assert.deepEqual(
      sanitizedAr.map((x) => x.kind),
      ["AutoPacketMixed", "AutoPacketIronium"],
      "sanitizeQueueTemplate must preserve AutoPacket* for AR while stripping AutoFactory"
    );

    const autoRpGs = {
      design_stats: { 3: { driver_warp: 7 } },
      staged_orders: { research_pct: 20, planet_packet_orders: { 10: [11, 5] } },
      view: {
        empire: { id: 1, research_pct: 20, race: { prt: "Joat", lrts: [], colonists_per_res: 1000, factory_output: 10, factory_operable: 10, mine_operable: 10 } },
        owned_planets: [
          {
            id: 10,
            name: "Donor",
            population: 100_000,
            factories: 100,
            mines: 0,
            starbase: 3,
            surface: { ironium: 20, boranium: 20, germanium: 20 },
            queue: [{ kind: "AutoPacketMixed", count: 5 }],
          },
        ],
        planet_reports: [{ id: 10, name: "Donor" }],
      },
    };
    assert.equal(estimatedResearchRpYr(autoRpGs), 200, "Without minerals for 1 Mixed packet, AutoPacket* yields full 200 RP");
    autoRpGs.view.owned_planets[0].surface = { ironium: 44, boranium: 44, germanium: 44 };
    assert.equal(estimatedResearchRpYr(autoRpGs), 40, "With minerals for >=1 Mixed packet, AutoPacket* keeps 20% research tax (40 RP)");

    const autoAlertGs = structuredClone(slowPktGs);
    autoAlertGs.view.owned_planets[0].queue = [{ kind: "AutoPacketMixed", count: 5 }];
    autoAlertGs.view.owned_planets[0].packet_dest = 11;
    autoAlertGs.view.owned_planets[0].packet_warp = 7;
    assert(
      computePreTurnAlerts(autoAlertGs, catalog).alerts.some((a) => a.severity === "danger" && a.detail.includes("kinetic impact")),
      "AutoPacketMixed W7->W5 must emit kinetic-impact danger alert"
    );
    autoAlertGs.view.owned_planets[0].packet_warp = 5;
    assert(
      !computePreTurnAlerts(autoAlertGs, catalog).alerts.some((a) => a.detail.includes("kinetic impact")),
      "AutoPacketMixed W5->W5 must clear kinetic-impact danger alert"
    );
    autoAlertGs.view.owned_planets[0].packet_dest = null;
    assert(
      computePreTurnAlerts(autoAlertGs, catalog).alerts.some((a) => a.severity === "warn" && a.detail.includes("no launch destination")),
      "AutoPacketMixed with null packet_dest must warn"
    );

    // 114-118. Round-2 Stargate + ETA/Fuel parity checks
    const gateGs = {
      human_empire_id: 1,
      design_stats: {
        10: { mass: 80, cargo_capacity: 200, fuel_capacity: 200, fuel_eff: [0, 30, 60, 100, 120, 150, 200, 280, 380, 500], free_warp: 1 },
        11: { mass: 500, cargo_capacity: 0, fuel_capacity: 200, fuel_eff: [0, 30, 60, 100, 120, 150, 200, 280, 380, 500], free_warp: 1 },
        20: { driver_warp: 0, stargate_mass: 100, stargate_range: 150 },
        21: { driver_warp: 0, stargate_mass: 200, stargate_range: 300 },
      },
      staged_orders: {},
      view: {
        empire: { id: 1, race: { prt: "It", lrts: [] }, designs: [] },
        owned_planets: [
          { id: 1, name: "Hub A", x: 0, y: 0, starbase: 20, population: 50_000, surface: { ironium: 0, boranium: 0, germanium: 0 }, queue: [] },
          { id: 2, name: "Hub B", x: 100, y: 0, starbase: 21, population: 50_000, surface: { ironium: 0, boranium: 0, germanium: 0 }, queue: [] },
          { id: 3, name: "Far Gate", x: 900, y: 0, starbase: 21, population: 10_000, surface: { ironium: 0, boranium: 0, germanium: 0 }, queue: [] },
        ],
        planet_reports: [
          { id: 1, name: "Hub A", x: 0, y: 0 },
          { id: 2, name: "Hub B", x: 100, y: 0 },
          { id: 3, name: "Far Gate", x: 900, y: 0 },
        ],
        owned_fleets: [
          {
            id: 50,
            name: "Gate Runner",
            owner: 1,
            x: 0,
            y: 0,
            fuel: 10,
            ships: { 10: 1 },
            cargo_colonists: 0,
            cargo_minerals: { ironium: 200, boranium: 0, germanium: 0 },
            waypoints: [],
          },
        ],
        recent_replays: [],
      },
    };
    const gateOk = evaluateStargateJump(gateGs, gateGs.view.owned_fleets[0], 0, 0, 2);
    assert.equal(gateOk.ok, true);
    assert.equal(gateOk.vanishes, false);
    assert.equal(gateOk.maxOverloadPct, 0);
    assert.equal(gateOk.dumpsCargo, false); // It preserves cargo!

    const gateVanish = evaluateStargateJump(gateGs, gateGs.view.owned_fleets[0], 0, 0, 3);
    assert.equal(gateVanish.vanishes, true); // 900 > 5*150

    const gateSim = simulateFleetRouteFuel(gateGs, gateGs.view.owned_fleets[0], [
      { x: 100, y: 0, planet_id: 2, warp: 9, task: { Stargate: { dest_planet_id: 2 } } },
    ]);
    assert.equal(gateSim.runsDry, false);
    assert.equal(gateSim.totalBurned, 0);
    assert.equal(gateSim.legs[0].etaYr, 1);
    assert.equal(gateSim.legs[0].isStargate, true);
    assert.equal(gateSim.endFuel, 200);

    // WP#0 at owned Starbase with partial fuel (40 mg) does NOT phantom-refuel before Leg #1 departs!
    const partialRunner = {
      ...gateGs.view.owned_fleets[0],
      fuel: 40,
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
    };
    const noPhantomRefuel = simulateFleetRouteFuel(gateGs, partialRunner, [
      { x: 0, y: 0, planet_id: 1, warp: 5, task: "None" },
      { x: 0, y: 80, warp: 9, task: "None" },
    ]);
    assert.equal(noPhantomRefuel.legs[0].refueled, false);
    assert.equal(noPhantomRefuel.legs[0].fuelAfter, 40);
    assert.equal(noPhantomRefuel.runsDry, true);
    assert.equal(noPhantomRefuel.firstDryLegIdx, 1);

    // Multi-leg cargo unload at WP#0 reduces Leg #1 burn & 0.05 ly snap parity (49.04 ly @ W7 = 1 yr)
    const heavyRunner = {
      ...gateGs.view.owned_fleets[0],
      fuel: 200,
    };
    const unloadThenFly = simulateFleetRouteFuel(gateGs, heavyRunner, [
      { x: 0, y: 0, planet_id: 1, warp: 5, task: "UnloadAll" },
      { x: 49.04, y: 0, warp: 7, task: "None" },
    ]);
    const rawLoadedFuel = estimateLegFuel(gateGs, heavyRunner, 49.04, 7);
    assert(
      unloadThenFly.legs[1].legFuel < rawLoadedFuel,
      `Expected UnloadAll at WP#0 to cut Leg #1 fuel burn (${unloadThenFly.legs[1].legFuel} < ${rawLoadedFuel})`
    );
    assert.equal(unloadThenFly.legs[1].etaYr, 1, "49.04 ly at W7 must arrive in 1 yr via 0.05 ly snap");

    // Repeat pass-2 dry check: 40 ly @ W9 takes 61 mg/leg; 80 mg survives Pass 1 (19 mg left) and runs dry on Pass 2
    const nonSbGs = structuredClone(gateGs);
    nonSbGs.view.owned_planets[1].starbase = null; // Hub B has no Starbase refuel
    nonSbGs.view.owned_planets[0].starbase = null; // Hub A has no Starbase refuel
    const repFleet = {
      ...partialRunner,
      fuel: 80,
      repeat_orders: true,
    };
    const repSim = simulateFleetRouteFuel(nonSbGs, repFleet, [
      { x: 0, y: 0, planet_id: 1, warp: 9, task: "None" },
      { x: 40, y: 0, warp: 9, task: "None" },
    ]);
    assert.equal(repSim.runsDry, false);
    assert.equal(repSim.runsDryOnRepeat, true);

    // Ship Designer flexible multi-category & required engine slot helpers
    const reqEngSlot = { slot_type: "Engine", allowed_types: ["Engine"], max_count: 4, required: true };
    const semSlot = { slot_type: "Scanner", allowed_types: ["Scanner", "Electrical", "Mechanical"], max_count: 3, required: false };
    const orbElecSlot = { slot_type: "Orbital", allowed_types: ["Orbital", "Electrical"], max_count: 1, required: false };
    assert.equal(isSlotRequired(reqEngSlot), true);
    assert.equal(slotCountBadgeText(reqEngSlot), "Req x4");
    assert.equal(isSlotRequired(semSlot), false);
    assert.equal(slotCountBadgeText(semSlot), "Max x3");
    assert.deepEqual(slotAllowedTypes(semSlot), ["Scanner", "Electrical", "Mechanical"]);
    assert.equal(formatSlotTypeLabel(semSlot), "Scanner / Elec / Mech");
    assert.equal(formatSlotTypeLabel(orbElecSlot), "Orbital / Elec");
    assert.equal(formatSlotTypeLabel({ slot_type: "General", allowed_types: ["General"] }), "General Purpose");
    const battleComp = catalog.components.find((c) => c.id === "BattleComputer");
    const overthruster = catalog.components.find((c) => c.id === "Overthruster");
    const cargoPod = catalog.components.find((c) => c.id === "CargoPod");
    const stargate = catalog.components.find((c) => c.id === "Stargate100To250");
    const capacitor = catalog.components.find((c) => c.id === "EnergyCapacitor");
    assert.equal(componentFitsHullSlot(battleComp, semSlot), true);
    assert.equal(componentFitsHullSlot(overthruster, semSlot), true);
    assert.equal(componentFitsHullSlot(cargoPod, semSlot), true);
    assert.equal(componentFitsHullSlot(stargate, orbElecSlot), true);
    assert.equal(componentFitsHullSlot(capacitor, orbElecSlot), true);

    // VCR Tactical helpers: hull silhouettes, weapon ranges, round jump, enriched frames
    assert.equal(classifyHullVisual("Battleship", catalog), "capital");
    assert.equal(classifyHullVisual("Cruiser", catalog), "cruiser");
    assert.equal(classifyHullVisual("Destroyer", catalog), "escort");
    assert.equal(classifyHullVisual("B52Bomber", catalog), "bomber");
    assert.equal(classifyHullVisual("SuperFreighter", catalog), "utility");
    assert.equal(classifyHullVisual("OrbitalStarbase", catalog), "starbase");

    const vcrTestDesign = {
      hull: "Battleship",
      slots: [
        { slot_index: 1, component: "DeltaTorpedo", count: 4 },
        { slot_index: 2, component: "PhaserBazooka", count: 4 },
      ],
    };
    const vcrRanges = computeStackWeaponRanges(vcrTestDesign, catalog);
    assert.equal(vcrRanges.hasWeapons, true);
    assert(vcrRanges.torpRange >= 4 && vcrRanges.beamRange >= 2);
    assert.equal(vcrRanges.maxRange, Math.max(vcrRanges.torpRange, vcrRanges.beamRange));

    const synthReplay = {
      initial_stacks: [
        {
          stack_id: 1,
          empire_id: 1,
          design: { name: "Alpha BB", ...vcrTestDesign },
          count: 2,
          start_x: 1,
          start_y: 4,
          max_shields: 200,
          max_armor: 400,
          battle_speed: 1.5,
        },
        {
          stack_id: 2,
          empire_id: 2,
          design: { name: "Beta DD", hull: "Destroyer", slots: [] },
          count: 3,
          start_x: 8,
          start_y: 4,
          max_shields: 100,
          max_armor: 150,
          battle_speed: 1.25,
        },
      ],
      events: [
        { RoundStart: { round: 1 } },
        { Move: { stack_id: 1, to_x: 2, to_y: 4 } },
        {
          FireTorpedo: {
            attacker: 1,
            target: 2,
            weapon_name: "Delta Torpedo",
            shots: 4,
            hits: 3,
            shield_dmg: 100,
            armor_dmg: 150,
            kills: 3,
          },
        },
        { RoundStart: { round: 2 } },
        { BattleEnd: { winner_empire: 1, salvage: { ironium: 10, boranium: 5, germanium: 2 } } },
      ],
    };
    const vcrFrames = buildReplayFrames(synthReplay, catalog);
    assert.equal(vcrFrames.length, 6);
    assert.equal(vcrFrames[1].evKind, "round");
    assert.equal(vcrFrames[2].evKind, "move");
    assert.deepEqual(vcrFrames[2].stacks.get(1).trail, [{ x: 1, y: 4 }]);
    assert.equal(vcrFrames[3].hasKills, true);
    assert.equal(vcrFrames[3].stacks.get(1).kills_scored, 3);
    assert.equal(vcrFrames[3].stacks.get(2).destroyed_round, 1);
    assert.equal(findRoundJumpFrame(vcrFrames, 0, 1), 1);
    assert.equal(findRoundJumpFrame(vcrFrames, 1, 1), 4);
    assert.equal(findRoundJumpFrame(vcrFrames, 3, -1), 1);
    assert.equal(findRoundJumpFrame(vcrFrames, 1, -1), 0);

    // Ship Designer Overhaul: category grouping, volley/range/cloak analytics, clone delta, Auto-Fit presets
    const laserComp = catalog.components.find((c) => c.id === "Laser");
    const deltaTorp = catalog.components.find((c) => c.id === "DeltaTorpedo");
    assert.equal(componentCategoryGroup(laserComp), "Beam Weapons");
    assert.equal(componentCategoryGroup(deltaTorp), "Torpedoes & Missiles");
    assert.equal(componentCategoryGroup(overthruster), "Thrusters & Speed");
    assert.equal(componentCategoryGroup(stargate), "Stargates & Drivers");

    const sumStats = {
      mass: 200,
      warp_speed: 9,
      battle_speed_quarters: 7,
      free_warp: 1,
      fuel_capacity: 500,
      cloak_pts: 100,
      computer_bonus: 0.2,
      capacitor_mult: 1.2,
      fuel_eff: [0, 0, 0, 0, 100, 100, 100, 100, 120, 150],
      cost: { resources: 180, minerals: { ironium: 40, boranium: 20, germanium: 10 } },
      shields: 300,
      armor: 400,
      is_starbase: false,
      weapons: [
        { is_torpedo: false, range: 2, damage_per_shot: 50, base_accuracy: 1, count: 2 },
        { is_torpedo: true, range: 5, damage_per_shot: 100, base_accuracy: 0.5, count: 2 },
      ],
    };
    const desSummary = computeDesignCombatSummary(sumStats, { prt: "Joat", lrts: ["Ife"] });
    assert.equal(desSummary.beamAlpha, 120);
    assert.equal(desSummary.torpAlpha, 200);
    assert.equal(desSummary.expectedVolley, 240); // 120 + 200*(0.5 + 0.5*0.2)
    assert.equal(desSummary.maxRange, 5);
    assert.equal(desSummary.cloakPct, 50);
    assert(desSummary.fuelRangeIdealLy > 0 && desSummary.fuelRangeLabel.endsWith("@W9"));

    const baseSumStats = { ...sumStats, shields: 200, battle_speed_quarters: 5 };
    const deltaRes = computeDesignStatsDelta(sumStats, baseSumStats, { prt: "Joat", lrts: [] });
    assert.equal(deltaRes.shields, 100);
    assert.equal(deltaRes.speed, 0.5);
    assert.equal(deltaRes.expectedVolley, 0);

    const hiEmp = {
      tech: { energy: 20, weapons: 20, propulsion: 20, construction: 20, electronics: 20, biotechnology: 10 },
      race: { prt: "Joat", lrts: [] },
    };
    const bbHull = catalog.hulls.find((h) => h.id === "Battleship");
    const bbKite = buildAutoFitDraft(bbHull, "kiter", catalog, hiEmp);
    assert.equal(bbKite.slots[0].count, 4);
    assert(bbKite.slots.filter((s) => s.component).length >= 8);

    const caHull = catalog.hulls.find((h) => h.id === "Cruiser");
    const caBrawl = buildAutoFitDraft(caHull, "brawler", catalog, hiEmp);
    assert.equal(caBrawl.slots[0].count, 2);

    const sbHull = catalog.hulls.find((h) => h.id === "OrbitalStarbase");
    const sbFort = buildAutoFitDraft(sbHull, "fortress", catalog, {
      ...hiEmp,
      race: { prt: "It", lrts: ["Isb"] },
    });
    assert(sbFort.slots.filter((s) => s.component).length >= 10);

    // P0-P2 regression checks: Serde unit/Miner/ScannerWithStealAndCloak categories & torp clamp
    assert.equal(componentCategoryGroup({ kind: "TachyonDetector" }), "Stealth & Anti-Cloak");
    assert.equal(componentCategoryGroup({ kind: "ColonyPod" }), "Cargo & Colonization");
    assert.equal(componentCategoryGroup({ kind: "OrbitalConstructionPod" }), "Cargo & Colonization");
    assert.equal(componentCategoryGroup({ kind: { Miner: { mining_rate: 10 } } }), "Mining & Terraform");
    assert.equal(
      componentCategoryGroup({ kind: { ScannerWithStealAndCloak: { norm: 80, pen: 40, cloak_pts: 50 } } }),
      "Scanners"
    );
    assert.equal(effectiveTorpedoAccuracy(0.5, 2.0), 1.0);
    assert.equal(effectiveTorpedoAccuracy(0.98, 2.0), 1.0);
    assert.equal(effectiveTorpedoAccuracy(0.01, 0), 0.01);

    // P0-P2 regression checks: auto-fit role specialization, radiating engine penalty, R0 SB ban, no dup Stargates
    const compById = new Map(catalog.components.map((c) => [c.id, c]));
    const colHull = catalog.hulls.find((h) => h.id === "ColonyShip");
    if (colHull) {
      const colDraft = buildAutoFitDraft(colHull, "colonizer", catalog, hiEmp);
      assert(
        colDraft.slots.some((sl) => {
          const k = compById.get(sl.component)?.kind;
          return k === "ColonyPod" || k?.Colony;
        }),
        "ColonyShip colonizer auto-fit must fit a colony pod"
      );
    }
    const mineHull = catalog.hulls.find((h) => h.id === "MiniMineLayer");
    if (mineHull) {
      const mlDraft = buildAutoFitDraft(mineHull, "minelayer", catalog, hiEmp);
      assert(
        mlDraft.slots.some((sl) => compById.get(sl.component)?.kind?.MineLayer),
        "MiniMineLayer minelayer auto-fit must fit a mine layer"
      );
    }
    const minerHull = catalog.hulls.find((h) => h.id === "MiniMiner");
    if (minerHull) {
      const mDraft = buildAutoFitDraft(minerHull, "miner", catalog, hiEmp);
      assert(
        mDraft.slots.some((sl) => compById.get(sl.component)?.kind?.Miner),
        "MiniMiner miner auto-fit must fit a remote miner"
      );
    }
    const frHull = catalog.hulls.find((h) => h.id === "SuperFreighter");
    if (frHull) {
      const frDraft = buildAutoFitDraft(frHull, "cargo", catalog, hiEmp);
      assert(
        frDraft.slots.some((sl) => compById.get(sl.component)?.kind?.Cargo),
        "SuperFreighter cargo auto-fit must fit cargo pods"
      );
      const engComp = compById.get(frDraft.slots[0]?.component);
      assert(!engComp?.kind?.Engine?.is_radiating, "Standard Joat freighter must avoid radiating engines");
    }
    assert(
      !sbFort.slots.some((sl) => compById.get(sl.component)?.kind?.Beam?.range === 0),
      "Immobile Starbase fortress must not equip R0 beams"
    );
    const sbStargates = sbFort.slots.filter((sl) => compById.get(sl.component)?.kind?.Stargate);
    assert(sbStargates.length <= 1, `Starbase must not duplicate Stargates, got ${sbStargates.length}`);

    // P0-P2 regression checks: VCR R0 range, 0-hit torp splash dmg, BattleEnd RS regen
    const r0Design = {
      name: "Brawler",
      hull: "Destroyer",
      slots: [{ component: "Blackjack", count: 2 }],
    };
    const r0Ranges = computeStackWeaponRanges(r0Design, catalog);
    assert.equal(r0Ranges.hasWeapons, true);
    assert.equal(r0Ranges.hasBeam, true);
    assert.equal(r0Ranges.rangeLabel, "R0 Beam");
    const mixRanges = computeStackWeaponRanges(
      {
        name: "Mix",
        hull: "Cruiser",
        slots: [
          { component: "DeltaTorpedo", count: 2 },
          { component: "Blackjack", count: 1 },
        ],
      },
      catalog
    );
    assert(mixRanges.rangeLabel.includes("Torp") && mixRanges.rangeLabel.includes("R0 Beam"));

    const mockReplay = {
      year: 2440,
      location_x: 100,
      location_y: 100,
      winner_empire: 1,
      salvage: { ironium: 0, boranium: 0, germanium: 0 },
      initial_stacks: [
        {
          stack_id: 1,
          empire_id: 1,
          design: r0Design,
          count: 1,
          start_x: 1,
          start_y: 5,
          max_shields: 200,
          shields_per_ship: 200,
          has_shield_regen: true,
          max_armor: 100,
          battle_speed: 1.5,
        },
        {
          stack_id: 2,
          empire_id: 2,
          design: { name: "Target", hull: "Scout", slots: [] },
          count: 1,
          start_x: 8,
          start_y: 5,
          max_shields: 100,
          shields_per_ship: 100,
          has_shield_regen: false,
          max_armor: 50,
          battle_speed: 1.0,
        },
      ],
      events: [
        { RoundStart: { round: 1 } },
        {
          FireBeam: {
            attacker: 2,
            target: 1,
            weapon_name: "Laser",
            shield_dmg: 100,
            armor_dmg: 0,
            kills: 0,
          },
        },
        {
          FireTorpedo: {
            attacker: 1,
            target: 2,
            weapon_name: "Alpha Torp",
            shots: 2,
            hits: 0,
            shield_dmg: 25,
            armor_dmg: 0,
            kills: 0,
          },
        },
        { BattleEnd: { winner_empire: 1, salvage: { ironium: 0, boranium: 0, germanium: 0 } } },
      ],
    };
    const mockFrames = buildReplayFrames(mockReplay, catalog);
    const torpMissSplashFrame = mockFrames.find((f) => f.evKind === "torp");
    assert(
      torpMissSplashFrame?.action?.label?.includes("-25shd"),
      `0-hit torp splash should include -25shd, got ${torpMissSplashFrame?.action?.label}`
    );
    const endFrame = mockFrames[mockFrames.length - 1];
    assert.equal(
      endFrame.stacks.get(1).shields,
      120,
      "BattleEnd must apply final-round RS +10% shield regen (100 + 20 = 120)"
    );

    // Classic Starbase hull rebalance + +1 SB weapon range parity
    const sbHullSpec = catalog.hulls.find((h) => h.id === "OrbitalStarbase");
    assert.equal(sbHullSpec.cost.resources, 600);
    assert.equal(sbHullSpec.base_armor, 500);
    const sbRanges = computeStackWeaponRanges(
      {
        name: "Starbase Mix",
        hull: "OrbitalStarbase",
        slots: [
          { component: "DeltaTorpedo", count: 4 },
          { component: "Laser", count: 4 },
        ],
      },
      catalog
    );
    assert.equal(sbRanges.torpRange, 5);
    assert.equal(sbRanges.beamRange, 2);
    assert.equal(sbRanges.rangeLabel, "R5 Torp • R2 Beam");

    // 132-136. Option A Orbital Cargo planner edge cases
    const emptyFleet = {
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      cargo_colonists: 0,
    };
    const richPlanet = {
      surface: { ironium: 320, boranium: 180, germanium: 40 },
      population: 25_000,
    };
    const planInit = computeOrbitalCargoPlan(emptyFleet, richPlanet, 210);
    assert.equal(planInit.hasChanges, false);
    assert.equal(planInit.freeKt, 210);
    assert.equal(planInit.maxKt.germanium, 40);
    assert.equal(planInit.maxKt.colonists, 210);

    // Dragging colonists past remaining capacity stops at room left by other channels without altering them
    const planMixed = computeOrbitalCargoPlan(
      emptyFleet,
      richPlanet,
      210,
      { ironium: 100, boranium: 50, germanium: 20, colonists: 999 },
      "colonists"
    );
    assert.deepEqual(planMixed.targetKt, { ironium: 100, boranium: 50, germanium: 20, colonists: 40 });
    assert.equal(planMixed.freeKt, 0);
    assert.deepEqual(planMixed.deltas, { ironium: 100, boranium: 50, germanium: 20, colonists: 4000 });
    assert.deepEqual(planMixed.afterPlanet, { ironium: 220, boranium: 130, germanium: 20, population: 21000 });

    // 1,000 colony floor clamping with partial final kT (pop = 1,250 -> max 3 kT = +250 col)
    const smallColony = { surface: { ironium: 10, boranium: 0, germanium: 0 }, population: 1250 };
    const planFloor = computeOrbitalCargoPlan(
      emptyFleet,
      smallColony,
      50,
      { ironium: 0, boranium: 0, germanium: 0, colonists: 10 },
      "colonists"
    );
    assert.equal(planFloor.targetKt.colonists, 3);
    assert.equal(planFloor.deltas.colonists, 250);
    assert.equal(planFloor.afterPlanet.population, 1000);

    // Non-100-multiple survivors (350 col = 4 kT) stay untouched when loading minerals, and unload -350 at 0
    const survivorFleet = {
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      cargo_colonists: 350,
    };
    const planKeepSurv = computeOrbitalCargoPlan(
      survivorFleet,
      richPlanet,
      25,
      { ironium: 10, boranium: 0, germanium: 0, colonists: 4 },
      "ironium"
    );
    assert.equal(planKeepSurv.targetCol, 350);
    assert.equal(planKeepSurv.deltas.colonists, 0);
    assert.equal(planKeepSurv.deltas.ironium, 10);
    const planDropSurv = computeOrbitalCargoPlan(
      survivorFleet,
      richPlanet,
      25,
      { ironium: 0, boranium: 0, germanium: 0, colonists: 0 },
      "colonists"
    );
    assert.equal(planDropSurv.deltas.colonists, -350);

    // Full-hold swap (25 kT colonists -> lower to 15 kT colonists + raise Germanium to 10 kT)
    const fullColFleet = {
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      cargo_colonists: 2500,
    };
    const planSwap = computeOrbitalCargoPlan(
      fullColFleet,
      richPlanet,
      25,
      { ironium: 0, boranium: 0, germanium: 10, colonists: 15 },
      "germanium"
    );
    assert.deepEqual(planSwap.deltas, { ironium: 0, boranium: 0, germanium: 10, colonists: -1000 });
    assert.equal(planSwap.hasChanges, true);

    // 137. Mass Driver launch ETA accounts for 0.5 * W^2 launch half-turn
    assert.equal(estimatePacketLaunchTurns(72.0, 12), 1);
    assert.equal(estimatePacketLaunchTurns(72.5, 12), 1);
    assert.equal(estimatePacketLaunchTurns(86.93, 12), 2);
    assert.equal(estimatePacketLaunchTurns(216.4, 12), 2);
    assert.equal(estimatePacketLaunchTurns(217.0, 12), 3);

    // 138. Waypoint reordering helper (swap, out-of-bounds no-op, immutability)
    const wpA = { x: 10, y: 10, warp: 6, task: "None" };
    const wpB = { x: 50, y: 50, warp: 7, target_fleet_id: 42, task: "None" };
    const wpC = { x: 90, y: 90, warp: 7, task: { Patrol: { radius: 100, warp: 7 } } };
    const origOrder = [wpA, wpB, wpC];
    const swapped01 = moveWaypoint(origOrder, 0, 1);
    assert.deepEqual(swapped01, [wpB, wpA, wpC]);
    assert.deepEqual(origOrder, [wpA, wpB, wpC], "moveWaypoint must not mutate input array");
    assert.deepEqual(moveWaypoint(origOrder, 0, -1), origOrder);
    assert.deepEqual(moveWaypoint(origOrder, 2, 3), origOrder);

    // 139. insertWaypointInOrder places manual Intercept/RDV ahead of standing Patrol and strips lone 0-ly placeholder
    const intWp = { x: 120, y: 120, warp: 8, target_fleet_id: 77, task: "None" };
    assert.deepEqual(insertWaypointInOrder([wpC], intWp), [intWp, wpC]);
    assert.deepEqual(insertWaypointInOrder([wpA, wpC], intWp), [wpA, intWp, wpC]);
    const patrolLoopMove = { x: 200, y: 200, warp: 7, target_fleet_id: null, task: { Patrol: { radius: 80, warp: 7 } } };
    assert.deepEqual(insertWaypointInOrder([wpC], patrolLoopMove), [wpC, patrolLoopMove]);
    const dummyHold = [{ x: 62, y: 676, warp: 5, target_fleet_id: null, task: "None" }];
    const fleetAtHold = { x: 62, y: 676 };
    assert.deepEqual(insertWaypointInOrder(dummyHold, intWp, fleetAtHold), [intWp]);
    assert.deepEqual(insertWaypointInOrder(dummyHold, patrolLoopMove, fleetAtHold), [patrolLoopMove]);
    const localPatrol = [{ x: 62, y: 676, warp: 7, target_fleet_id: null, task: { Patrol: { radius: 100, warp: 7 } } }];
    assert.deepEqual(insertWaypointInOrder(localPatrol, intWp, fleetAtHold), [intWp, localPatrol[0]]);
    const localTransport = [{ x: 62, y: 676, warp: 5, target_fleet_id: null, task: "Transport" }];
    assert.deepEqual(insertWaypointInOrder(localTransport, intWp, fleetAtHold), [localTransport[0], intWp]);
    const localInt = [{ x: 62, y: 676, warp: 5, target_fleet_id: 55, task: "None" }];
    assert.deepEqual(insertWaypointInOrder(localInt, intWp, fleetAtHold), [localInt[0], intWp]);

    // 140. resolveWaypointTarget & simulateFleetRouteFuel track live target coordinates when wp.x/wp.y is stale
    const mockDesignStats = {
      1: {
        fuel_capacity: 500,
        cargo_capacity: 0,
        ideal_warp: 7,
        free_warp: 1,
        mass: 50,
        warp_fuel_factors: [0, 0, 20, 40, 80, 120, 160, 200, 250, 320, 400],
      },
    };
    const staleIntWp = { x: 200, y: 100, warp: 5, target_fleet_id: 999, task: "None" };
    const mockState = {
      design_stats: mockDesignStats,
      view: {
        owned_planets: [],
        planet_reports: [],
        owned_fleets: [{ id: 1, x: 100, y: 100, fuel: 500, ships: { 1: 1 }, waypoints: [staleIntWp] }],
        scanned_fleets: [{ id: 999, owner: 2, x: 225, y: 100 }],
      },
    };
    const resolved = resolveWaypointTarget(mockState, staleIntWp);
    assert.equal(resolved.x, 225);
    assert.equal(resolved.y, 100);
    const liveSim = simulateFleetRouteFuel(mockState, mockState.view.owned_fleets[0]);
    assert.equal(Math.round(liveSim.legs[0].legDist), 125);
    assert.equal(liveSim.legs[0].etaYr, 5, "Live 125 ly at W5 (25 ly/yr) takes 5 yr, not stale 100 ly = 4 yr");

    // 141-142. Unowned planet Orbital Cargo plan locks colonists while loading surface minerals,
    // and simulateFleetRouteFuel loads surface minerals at unowned planets
    const unownedCargoPlanet = {
      id: 88,
      name: "Ore Rock",
      surface: { ironium: 80, boranium: 30, germanium: 10 },
      population: 0,
      is_unowned: true,
    };
    const colCarryingHauler = {
      cargo_minerals: { ironium: 5, boranium: 0, germanium: 0 },
      cargo_colonists: 500, // 5 kT colonists locked aboard
    };
    const unownedPlan = computeOrbitalCargoPlan(
      colCarryingHauler,
      unownedCargoPlanet,
      50,
      { ironium: 40, boranium: 20, germanium: 5, colonists: 0 },
      "ironium"
    );
    assert.equal(unownedPlan.targetKt.colonists, 5, "Unowned planet must keep carried colonists locked");
    assert.equal(unownedPlan.deltas.colonists, 0);
    assert.equal(unownedPlan.targetKt.ironium, 20, "Changed ironium clamped to 50 - (5 col + 20 bor + 5 germ) = 20");
    assert.equal(unownedPlan.maxKt.ironium, 20, "Slider max ironium respects 5 col + 20 bor + 5 germ");
    assert.deepEqual(unownedPlan.deltas, { ironium: 15, boranium: 20, germanium: 5, colonists: 0 });

    const unownedSimState = {
      design_stats: {
        2: {
          fuel_capacity: 500,
          cargo_capacity: 100,
          ideal_warp: 5,
          free_warp: 1,
          mass: 60,
          warp_fuel_factors: [0, 0, 20, 40, 80, 120, 160, 200, 250, 320, 400],
        },
      },
      view: {
        owned_planets: [],
        planet_reports: [
          {
            id: 88,
            name: "Ore Rock",
            x: 125,
            y: 100,
            intel: { owner: null, surface: { ironium: 60, boranium: 20, germanium: 10 } },
          },
        ],
        owned_fleets: [
          {
            id: 2,
            x: 100,
            y: 100,
            fuel: 500,
            cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
            cargo_colonists: 0,
            ships: { 2: 1 },
            waypoints: [
              {
                x: 125,
                y: 100,
                warp: 5,
                task: {
                  Transport: {
                    ironium: "LoadAll",
                    boranium: "LoadDunnage",
                    germanium: "NoAction",
                    colonists: "LoadAll",
                    fuel: "NoAction",
                  },
                },
              },
              {
                x: 100,
                y: 100,
                warp: 5,
                task: "None",
              },
            ],
          },
        ],
        scanned_fleets: [],
      },
    };
    const unownedRouteSim = simulateFleetRouteFuel(unownedSimState, unownedSimState.view.owned_fleets[0]);
    const emptyReturnSim = simulateFleetRouteFuel(unownedSimState, {
      ...unownedSimState.view.owned_fleets[0],
      waypoints: [
        { x: 125, y: 100, warp: 5, task: "None" },
        { x: 100, y: 100, warp: 5, task: "None" },
      ],
    });
    // Outbound leg is empty (60 kT); return leg loads 60+20 = 80 kT (total 140 kT, ignoring colonists)
    assert.equal(unownedRouteSim.legs[0].legFuel, emptyReturnSim.legs[0].legFuel);
    assert.ok(
      unownedRouteSim.legs[1].legFuel > emptyReturnSim.legs[1].legFuel,
      `Return leg after loading unowned ore should burn more fuel (${unownedRouteSim.legs[1].legFuel} > ${emptyReturnSim.legs[1].legFuel})`
    );

    // Phone map helpers: labels never collide, close fleets merge, ambiguous taps are spotted
    const {
      ambiguousHits,
      clusterFleetEntries,
      describeMapHit,
      mapLabelBudget,
      minefieldCaption,
      placeMapLabels,
      planetLabelRank,
      rimLabelBox,
      TOUCH_SLOP,
    } = await import(pathToFileURL(path.join(ROOT, "web", "src", "map_touch.js")).href);
    // New-colony template: who is offered it, what goes in it, and what the browser remembers
    {
      const ct = await import(pathToFileURL(path.join(ROOT, "web", "src", "colony_template.js")).href);
      const world = (id, extra = {}) => ({ id, name: `W${id}`, x: 0, y: 0, mines: 0, factories: 0, population: 2500, queue: [], ...extra });
      const gs = {
        view: {
          empire: { designs: [{ id: 1, name: "Scout" }, { id: 2, name: "Fort" }], race: { prt: "Joat", lrts: [] } },
          owned_planets: [
            world(1, { is_homeworld: true }),
            world(2),
            world(3, { factories: 4 }),
            world(4, { queue: [{ kind: "AutoMine", count: 5 }] }),
            world(5, { has_scanner: true, starbase: { design_id: 2 } }),
          ],
          planet_reports: [],
          owned_fleets: [],
        },
        staged_orders: {},
      };
      const ids = (list) => list.map((p) => p.id);
      assert.deepEqual(ids(ct.newColonies(gs)), [2, 5], "Only worlds with nothing built or queued are new");
      assert.deepEqual(ids(ct.newColonies(gs, [2])), [5], "A colony is offered the template once");
      const staged = { ...gs, staged_orders: { planet_queues: { 2: [{ kind: "Mine", count: 1 }] } } };
      assert.deepEqual(ids(ct.newColonies(staged)), [5], "Orders given this year count");

      const queue = [
        { kind: "AutoFactory", count: 10, partial_paid: { resources: 7 } },
        { kind: "Scanner", count: 1 },
        { kind: { Ship: 1 }, count: 2 },
        { kind: { Starbase: 2 }, count: 1 },
        { kind: "AutoPacketMixed", count: 1 },
      ];
      const items = ct.templateItemsFrom(queue, gs.view.empire.designs);
      assert.deepEqual(items.map((i) => i.kind), ["Scanner", { Starbase: 2 }, "AutoFactory"], "Ships and packets are left out");
      assert(!items[2].partial_paid.resources, "What was paid on one planet stays there");
      assert.equal(ct.describeTemplate(items, gs.view.empire.designs), "Planetary Scanner, Fort, Auto Factory ×10");
      assert.deepEqual(ct.templateForPlanet(gs, items, gs.view.owned_planets[4]).map((i) => i.kind), ["AutoFactory"], "Nothing it has already");
      assert(ct.sameQueue(queue.slice(0, 1), [{ kind: "AutoFactory", count: 10 }]));

      const box = new Map();
      const store = { getItem: (k) => box.get(k) ?? null, setItem: (k, v) => box.set(k, v) };
      const mem = new ct.ColonyTemplates(store);
      assert.deepEqual(mem.items(1, 7), []);
      mem.save(1, 7, items);
      mem.markHandled(1, 7, [2, 99], [1, 2, 3]);
      const again = new ct.ColonyTemplates(store);
      assert.equal(again.items(1, 7).length, 3);
      assert.deepEqual(again.handled(1, 7), [2], "Worlds no longer owned are forgotten");
      assert.deepEqual(again.items(1, 8).map((i) => i.kind), ["Scanner", "AutoFactory"], "Another game starts from it, without this game's designs");
      assert.deepEqual(again.handled(1, 8), []);
      assert.deepEqual(again.items(2, 7), [], "Another account does not see it");
      again.save(1, 7, []);
      assert.deepEqual(again.items(1, 7), [], "Deleting sticks");
      for (let g = 100; g < 140; g += 1) again.save(1, g, items);
      assert.equal(again.items(1, 139).length, 3);
      assert(JSON.parse([...box.values()][0]).order.length <= 30, "Old games are dropped");
      box.set([...box.keys()][0], "not json");
      assert.deepEqual(again.items(1, 139), [], "Damaged storage is ignored");

      const quiet = computePreTurnAlerts(gs, null, [2, 5]).alerts;
      assert.equal(quiet.filter((a) => a.target.type === "new_colonies").length, 1, "New colonies share one line");
      const idleIds = quiet.filter((a) => /Idle build queue/.test(a.detail)).map((a) => a.target.id);
      assert.deepEqual(idleIds, [1, 3], "And are not listed as idle too");
    }

    const lblBounds = { x1: 0, y1: 0, x2: 390, y2: 500 };
    const rimOpts = { w: 80, h: 16, bounds: lblBounds };
    const rimAlone = rimLabelBox([{ sx: 200, sy: 200, r: 50 }], rimOpts);
    assert.deepEqual(rimAlone, { x: 160, y: 242, w: 80, h: 16 }, "Caption sits on the bottom of its circle");
    const rimJoined = rimLabelBox([{ sx: 200, sy: 200, r: 50 }, { sx: 200, sy: 240, r: 45 }], rimOpts);
    assert.ok(rimJoined.y < 160, "Caption skips the stretch of edge hidden inside the neighbouring circle");
    const rimEdge = rimLabelBox([{ sx: 380, sy: 200, r: 30 }], rimOpts);
    assert.equal(rimEdge.x + rimEdge.w, 390, "Caption slides back onto the screen");
    const rimForeign = rimLabelBox([{ sx: 200, sy: 200, r: 50 }], { ...rimOpts, avoid: [{ sx: 200, sy: 270, r: 40 }] });
    assert.ok(rimForeign.y + 16 <= 230 || rimForeign.y >= 310, "Caption never sits on another minefield");
    assert.equal(rimLabelBox([{ sx: 200, sy: 200, r: 900 }], rimOpts), null, "No caption when the edge is off screen");
    const rimWall = [{ x: 0, y: 0, w: 390, h: 400 }];
    assert.equal(rimLabelBox([{ sx: 200, sy: 200, r: 50 }], { ...rimOpts, obstacles: rimWall }), null);
    const rimForced = rimLabelBox([{ sx: 200, sy: 200, r: 50 }], {
      ...rimOpts,
      obstacles: [...rimWall, { x: 160, y: 242, w: 80, h: 16 }],
      force: true,
    });
    assert.ok(rimForced && rimForced.y !== 242, "A forced caption takes the least crowded spot");
    const mineGs = { human_empire_id: 1, empires: [{ id: 1, team_id: 1 }, { id: 2, team_id: 1 }, { id: 3, team_id: 2 }] };
    assert.equal(minefieldCaption(mineGs, { owner: 1, mine_type: "Standard" }), "Your mines");
    assert.equal(minefieldCaption(mineGs, { owner: 3, mine_type: "SpeedTrap" }), "Enemy speed traps");
    assert.equal(minefieldCaption({ spectator_omniscient: true }, { owner: 3, mine_type: "Heavy" }), "Heavy mines");
    const lblReqs = Array.from({ length: 60 }, (_, i) => ({
      text: `P${i}`,
      x: 20 + (i % 10) * 36,
      y: 20 + Math.floor(i / 10) * 30,
      r: 6,
      w: 70,
      rank: 60 - i,
    }));
    const lblPlaced = placeMapLabels(lblReqs, { bounds: lblBounds, budget: 12, fontPx: 15 });
    assert.ok(lblPlaced.length > 3 && lblPlaced.length <= 12, `Label budget respected (${lblPlaced.length})`);
    assert.equal(lblPlaced[0].text, "P0", "Highest-ranked label is placed first");
    for (const [i, a] of lblPlaced.entries()) {
      for (const b of lblPlaced.slice(i + 1)) {
        const apart = a.lx + a.w <= b.lx || b.lx + b.w <= a.lx || Math.abs(a.ly - b.ly) >= 15;
        assert.ok(apart, `Labels ${a.text} and ${b.text} overlap`);
      }
    }
    const wall = [{ x: 0, y: 0, w: 390, h: 500 }];
    assert.equal(placeMapLabels([lblReqs[0]], { bounds: lblBounds, obstacles: wall }).length, 0, "Blocked label is left out");
    assert.equal(
      placeMapLabels([{ ...lblReqs[0], force: true }], { bounds: lblBounds, obstacles: wall, budget: 0 }).length,
      1,
      "The selected object keeps its label"
    );
    assert.ok(mapLabelBudget(390, 500) > mapLabelBudget(390, 220), "A smaller visible map carries fewer labels");
    assert.ok(mapLabelBudget(390, 500, 15) > mapLabelBudget(390, 500, 20), "Larger text means fewer labels");
    const rankOwn = planetLabelRank({ owned: { population: 50_000 } });
    const rankEnemy = planetLabelRank({ intel: { owner: 2, estimated_pop: 900_000 } });
    const rankEmpty = planetLabelRank({ hab: 95 });
    assert.ok(rankEnemy > rankOwn && rankOwn > rankEmpty, "Big worlds outrank small ones, which outrank empty stars");

    const mkEntry = (id, owner, sx, sy) => ({ fl: { id, owner }, isOwned: owner === 1, sx, sy, mass: 10 });
    const merged = clusterFleetEntries(
      [mkEntry(1, 1, 100, 100), mkEntry(2, 1, 108, 100), mkEntry(3, 2, 104, 100), mkEntry(4, 1, 200, 100)],
      { radius: 20, isPinned: (e) => e.fl.id === 2 }
    );
    const mergedLeads = merged.filter((e) => e.lead);
    assert.deepEqual(mergedLeads.map((e) => e.fl.id).sort(), [2, 3, 4], "Only same-empire fleets merge; the pinned one leads");
    const pair = mergedLeads.find((e) => e.fl.id === 2);
    assert.equal(pair.count, 2);
    assert.equal(pair.mass, 20);
    assert.deepEqual(pair.members.map((f) => f.id).sort(), [1, 2]);

    assert.equal(ambiguousHits([{ dist: 2 }, { dist: 2 + TOUCH_SLOP + 1 }]).length, 1, "A clear nearest hit needs no question");
    assert.equal(ambiguousHits([{ dist: 4 + TOUCH_SLOP }, { dist: 5 }]).length, 2, "Two hits about as close need one");
    const hitState = { human_empire_id: 1, view: { owned_planets: [{ id: 7, population: 12_000 }] } };
    assert.deepEqual(describeMapHit(hitState, { kind: "planet", item: { id: 7, name: "Sol" } }), {
      title: "Sol",
      detail: "Your planet • 12,000 people",
      tone: "own",
      icon: "planet",
    });
    assert.equal(describeMapHit(hitState, { kind: "planet", item: { id: 8, name: "X", intel: { owner: 2 } } }).tone, "enemy");

    // Ship type icons: parts decide, then the hull; unidentified enemies stay unidentified
    const { fleetShipType, SHIP_TYPES, shipTypeLookup, shipTypeOfDesign } = await import(
      pathToFileURL(path.join(ROOT, "web", "src", "ship_icons.js")).href
    );
    const shipLookup = shipTypeLookup({
      hulls: [
        { id: "Scout" },
        { id: "Destroyer" },
        { id: "SuperMineLayer" },
        { id: "Freighter", cargo_capacity: 70 },
        { id: "Tanker", fuel_gen_per_year: 200 },
      ],
      components: [
        { id: "Laser", kind: { Beam: {} } },
        { id: "Torp", kind: { Torpedo: {} } },
        { id: "Cherry", kind: { Bomb: {} } },
        { id: "Pod", kind: "ColonyPod" },
        { id: "Drill", kind: { Miner: {} } },
        { id: "Layer", kind: { MineLayer: {} } },
      ],
    });
    const shipDesign = (id, hull, ...parts) => ({ id, hull, slots: parts.map((component) => ({ component, count: 1 })) });
    for (const [hull, parts, type] of [
      ["Scout", [], "scout"],
      ["Freighter", [], "freighter"],
      ["Freighter", ["Pod"], "colony"],
      ["Freighter", ["Laser"], "warship"],
      ["Tanker", [], "tanker"],
      ["Destroyer", ["Torp"], "warship"],
      ["Destroyer", ["Laser", "Cherry"], "bomber"],
      ["Destroyer", ["Laser", "Layer"], "warship"],
      ["SuperMineLayer", ["Laser", "Layer"], "minelayer"],
      ["Scout", ["Drill"], "miner"],
      ["NoSuchHull", [], "unknown"],
    ]) {
      assert.equal(shipTypeOfDesign(shipDesign(1, hull, ...parts), shipLookup), type, `${hull} with ${parts} is a ${type}`);
    }
    const emptySlot = { id: 1, hull: "Scout", slots: [{ component: "Laser", count: 0 }] };
    assert.equal(shipTypeOfDesign(emptySlot, shipLookup), "scout", "A slot with nothing in it does not arm a ship");
    const typeState = {
      view: { empire: { id: 1, designs: [shipDesign(1, "Scout"), shipDesign(2, "Destroyer", "Laser"), shipDesign(3, "Freighter")] } },
    };
    assert.equal(fleetShipType(typeState, { owner: 1, ships: { 1: 5, 2: 1, 3: 0 } }, shipLookup), "warship");
    assert.equal(fleetShipType(typeState, { owner: 1, ships: { 1: 5, 2: 0 } }, shipLookup), "scout");
    assert.equal(
      fleetShipType(typeState, { owner: 2, name: "Scout #1", ships_by_design: [] }, shipLookup),
      "unknown",
      "An enemy you have not identified must not be given away"
    );
    assert.equal(
      fleetShipType(typeState, { owner: 2, ships_by_design: [[shipDesign(1, "Destroyer", "Cherry"), 2]] }, shipLookup),
      "bomber"
    );
    for (const [type, { points }] of Object.entries(SHIP_TYPES)) {
      assert(points.every(([x, y]) => Math.hypot(x, y) <= 1.5), `${type} icon stays within its marker`);
    }

    console.log("UI UNIT PASS: 150+ catalog, queue, cargo, helper, vector, battle, minefield, overlay, timeline, sparkline, score-graphs, mining, Race Wizard, Designer P0-P2, Starbase parity, VCR P0-P2 & Waypoint Reorder checks verified.");

    // T-1 Team helpers & Ally Stargate checks
    {
      const teamGs = {
        human_empire_id: 1,
        design_stats: {
          "10": { mass: 120, stargate_mass: 100, stargate_range: 250 },
        },
        view: {
          empire: { id: 1, race: { prt: "Joat" } },
          teams: { "1": 1, "2": 1, "3": 3 },
          ally_stargates: { "20": [100, 250] },
          owned_planets: [
            { id: 10, name: "Home", x: 100, y: 100, starbase: 10 },
          ],
          planet_reports: [
            { id: 10, name: "Home", x: 100, y: 100, intel: { owner: 1 } },
            { id: 20, name: "AllyHub", x: 200, y: 100, intel: { owner: 2, has_starbase: true } },
            { id: 30, name: "Hostile", x: 300, y: 100, intel: { owner: 3, has_starbase: true } },
          ],
        },
      };
      assert.equal(teamOf(teamGs, 2), 1);
      assert.equal(isTeammate(teamGs, 1), true);
      assert.equal(isTeammate(teamGs, 2), true);
      assert.equal(isTeammate(teamGs, 3), false);
      assert.equal(isHostileEmpire(teamGs, 2), false);
      assert.equal(isHostileEmpire(teamGs, 3), true);
      assert.equal(listStargatePlanets(teamGs).length, 2);

      // Own -> Ally gate jump succeeds cleanly
      const ownToAlly = evaluateStargateJump(
        teamGs,
        { ships: { "10": 0 }, cargo_colonists: 0 },
        100,
        100,
        20,
        0,
        0
      );
      assert.equal(ownToAlly.ok, true);
      assert.equal(ownToAlly.allyColonistsBlocked, false);
      assert.equal(ownToAlly.jumpDist, 100);

      // Non-IT carrying colonists off Ally gate sets allyColonistsBlocked: true
      const allyBlocked = evaluateStargateJump(
        teamGs,
        { ships: { "10": 0 }, cargo_colonists: 500 },
        200,
        100,
        10,
        5,
        500
      );
      assert.equal(allyBlocked.allyColonistsBlocked, true);
      assert.equal(allyBlocked.ok, false);
    }

    // armTwoClickConfirm cleanly restores label/title/btn-danger on confirm and timeout
    {
      const mkBtn = (text, title, initialDanger = false) => {
        const cls = new Set(initialDanger ? ["btn", "btn-danger"] : ["btn", "btn-secondary"]);
        return {
          isConnected: true,
          textContent: text,
          title,
          dataset: {},
          classList: {
            add: (c) => cls.add(c),
            remove: (c) => cls.delete(c),
            contains: (c) => cls.has(c),
          },
        };
      };

      const forceBtn = mkBtn("Force", "Resolve turn immediately", false);
      assert.equal(armTwoClickConfirm(forceBtn, "Force?", 25), false);
      assert.equal(forceBtn.textContent, "Force?");
      assert.equal(forceBtn.classList.contains("btn-danger"), true);
      assert.equal(armTwoClickConfirm(forceBtn, "Force?", 25), true);
      assert.equal(forceBtn.textContent, "Force");
      assert.equal(forceBtn.title, "Resolve turn immediately");
      assert.equal(forceBtn.classList.contains("btn-danger"), false);
      assert.equal(forceBtn.dataset.armed, undefined);

      // Timeout restores neutral button; re-arming with old timer pending does not clobber new arm
      assert.equal(armTwoClickConfirm(forceBtn, "Force?", 40), false);
      await new Promise((r) => setTimeout(r, 60));
      assert.equal(forceBtn.textContent, "Force");
      assert.equal(forceBtn.classList.contains("btn-danger"), false);

      // Pre-existing danger button keeps btn-danger on confirm
      const mobDangerBtn = mkBtn("Force Generate", "Force", true);
      assert.equal(armTwoClickConfirm(mobDangerBtn, "Force?", 25), false);
      assert.equal(armTwoClickConfirm(mobDangerBtn, "Force?", 25), true);
      assert.equal(mobDangerBtn.textContent, "Force Generate");
      assert.equal(mobDangerBtn.classList.contains("btn-danger"), true);
    }

    // Verify deep-space salvage appears in view.visible_salvage and /fleets/salvage loads it cleanly
    {
      const createRes = await fetch(`${baseUrl}/api/games`, {
        method: "POST",
        headers: authHeaders,
        body: JSON.stringify({ name: "UI Salvage Check", seed: 515 }),
      });
      assert.equal(createRes.status, 201);
      const created = await createRes.json();
      const expRes = await fetch(`${baseUrl}/api/games/${created.game_id}/export`, {
        headers: authHeaders,
      });
      assert.equal(expRes.status, 200);
      const exp = await expRes.json();
      const home = exp.universe.planets.find((p) => p.owner === 1);
      const sx = Math.min(exp.universe.width - 5, home.x + 12);
      const sy = home.y;
      const did = exp.universe.next_design_id++;
      exp.universe.empires["1"].designs.push({
        id: did,
        name: "UI Salvager",
        hull: "SmallFreighter",
        slots: [{ slot_index: 0, component: "QuickJump5", count: 1 }],
      });
      const fid = exp.universe.next_fleet_id++;
      exp.universe.fleets[String(fid)] = {
        id: fid,
        name: "Salvage Hauler",
        owner: 1,
        x: sx,
        y: sy,
        ships: { [String(did)]: 1 },
        armor_damage: {},
        cargo_colonists: 0,
        cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
        fuel: 50,
        repeat_orders: false,
        battle_plan: {
          primary: "ArmedShips",
          secondary: "Any",
          tactic: "MaximizeDamage",
          disengage_round: 16,
          allow_mine_sweep: true,
        },
        waypoints: [],
      };
      exp.universe.salvage = {
        "1": { id: 1, x: sx, y: sy, minerals: { ironium: 15, boranium: 10, germanium: 5 } },
      };
      exp.universe.next_salvage_id = 2;
      const impRes = await fetch(`${baseUrl}/api/games/import`, {
        method: "POST",
        headers: authHeaders,
        body: JSON.stringify(exp),
      });
      assert.equal(impRes.status, 201);
      const imp = await impRes.json();
      assert.equal(imp.view.visible_salvage.length, 1);
      const xferRes = await fetch(`${baseUrl}/api/games/${imp.game_id}/fleets/salvage`, {
        method: "POST",
        headers: authHeaders,
        body: JSON.stringify({ fleet_id: fid, salvage_id: 1, ironium: 15, boranium: 10, germanium: 5 }),
      });
      assert.equal(xferRes.status, 200);
      const xfer = await xferRes.json();
      assert.equal(xfer.view.visible_salvage.length, 0);
      const fl = xfer.view.owned_fleets.find((f) => f.id === fid);
      assert.equal(fl.cargo_minerals.ironium, 15);
      assert.equal(fl.cargo_minerals.boranium, 10);
      assert.equal(fl.cargo_minerals.germanium, 5);
    }

    // Spectator & Game Rename pure helper assertions
    assert.equal(spectateShareUrl(42, "https://gaseous-orbs.fly.dev/"), "https://gaseous-orbs.fly.dev/?spectate=42");
    assert.equal(spectateShareUrl(0, "https://example.com"), "");
    assert.equal(parseSpectateGameIdFromSearch("?spectate=19"), 19);
    assert.equal(parseSpectateGameIdFromSearch("?spectate=abc"), null);
    assert.equal(parseSpectateGameIdFromSearch("?spectate=0"), null);
    assert.equal(parseSpectateGameIdFromSearch(""), null);

    // AI Arena URL helpers
    assert.equal(
      arenaShareUrl(7, 0, "https://gaseous-orbs.fly.dev/"),
      "https://gaseous-orbs.fly.dev/?arena_series=7&arena_game=0"
    );
    assert.equal(
      arenaShareUrl(7, 2, "https://gaseous-orbs.fly.dev/", 42),
      "https://gaseous-orbs.fly.dev/?arena_series=7&arena_game=2&turn_id=42"
    );
    assert.equal(
      arenaShareUrl(7, 2, "https://gaseous-orbs.fly.dev/", 0),
      "https://gaseous-orbs.fly.dev/?arena_series=7&arena_game=2&turn_id=0"
    );
    assert.equal(
      arenaShareUrl(7, 2, "https://gaseous-orbs.fly.dev/", ""),
      "https://gaseous-orbs.fly.dev/?arena_series=7&arena_game=2"
    );
    assert.equal(arenaShareUrl(0, 0, "https://example.com"), "");
    assert.equal(arenaShareUrl(7, -1, "https://example.com"), "");
    assert.deepEqual(parseArenaParamsFromSearch("?arena_series=12&arena_game=0"), {
      seriesId: 12,
      gameIndex: 0,
      turnId: null,
    });
    assert.deepEqual(parseArenaParamsFromSearch("?foo=1&arena_series=5&arena_game=3&turn_id=19"), {
      seriesId: 5,
      gameIndex: 3,
      turnId: 19,
    });
    assert.deepEqual(parseArenaParamsFromSearch("?arena_series=5&arena_game=3&turn_id=abc"), {
      seriesId: 5,
      gameIndex: 3,
      turnId: null,
    });
    assert.equal(parseArenaParamsFromSearch("?arena_series=0&arena_game=0"), null);
    assert.equal(parseArenaParamsFromSearch("?arena_series=5&arena_game=-1"), null);
    assert.equal(parseArenaParamsFromSearch("?arena_series=5&arena_game=abc"), null);
    assert.equal(parseArenaParamsFromSearch("?arena_series=5"), null);
    assert.equal(parseArenaParamsFromSearch(""), null);

    // Arena My Bots perspective helper (retired Bot B hidden from myBots list)
    assert.equal(
      resolveRecentSeriesViewBotId(
        { user_id: 99, bot_id: 50, opponent: { bot_id: 12 } },
        7
      ),
      12
    );
    assert.equal(
      resolveRecentSeriesViewBotId(
        { user_id: 7, bot_id: 12, opponent: { bot_id: 50 } },
        7
      ),
      12
    );
    assert.equal(
      resolveRecentSeriesViewBotId(
        { user_id: 7, bot_id: 12, opponent: { bot_id: 15 } },
        7
      ),
      12
    );

    // Arena forfeit badge disambiguation
    const winFf = fmtWinnerBadge({ status: "completed", winner_empire: 1, bot_empire_id: 1, forfeited: true });
    assert(winFf.includes("Win") && winFf.includes("Opp Forfeit"), winFf);
    const lossFf = fmtWinnerBadge({ status: "completed", winner_empire: 2, bot_empire_id: 1, forfeited: true });
    assert(lossFf.includes("Loss") && lossFf.includes("Forfeit") && !lossFf.includes("Opp Forfeit"), lossFf);
    const drawFf = fmtWinnerBadge({ status: "completed", winner_empire: null, bot_empire_id: 1, forfeited: true });
    assert(drawFf.includes("Draw") && drawFf.includes("Double Forfeit"), drawFf);
    assert.equal(
      canTogglePublicSpectate({ public_spectate: false, status: "active", human_count: 2 }).allowed,
      false
    );
    assert.equal(
      canTogglePublicSpectate({ public_spectate: true, status: "active", human_count: 2 }).allowed,
      true
    );
    assert.equal(
      canTogglePublicSpectate({ public_spectate: false, status: "finished", human_count: 2 }).allowed,
      true
    );
    assert.equal(
      canTogglePublicSpectate({ public_spectate: false, status: "active", human_count: 1 }).allowed,
      true
    );
    const mockOmni = {
      spectator: true,
      spectator_omniscient: true,
      human_empire_id: 0,
      view: { year: 2401, owned_planets: [], owned_fleets: [], empire: { id: 1 } },
      omniscient: {
        empires: { "1": { id: 1, name: "Alpha" }, "2": { id: 2, name: "Beta" } },
        planets: [{ id: 10, owner: 1 }, { id: 20, owner: 2 }],
        fleets: [{ id: 100, owner: 1 }, { id: 200, owner: 2 }],
        design_stats_by_empire: { "2": { "5": { mass: 42 } } },
        tech_costs_by_empire: { "2": { Energy: 90 } },
        turn_logs_by_empire: { "2": [{ year: 2401, message: "Beta log" }] },
      },
    };
    const focusedE2 = buildOmniscientFocusedGameState(mockOmni, 2);
    assert.equal(focusedE2.human_empire_id, 2);
    assert.equal(focusedE2.view.empire.name, "Beta");
    assert.deepEqual(focusedE2.view.owned_planets.map((p) => p.id), [20]);
    assert.deepEqual(focusedE2.view.owned_fleets.map((f) => f.id), [200]);
    assert.equal(focusedE2.design_stats["5"].mass, 42);
    assert.equal(focusedE2.tech_costs.Energy, 90);
    assert.equal(focusedE2.view.turn_log[0].message, "Beta log");

    // Live HTTP checks: rename, spectate toggle + MP anti-peek lock, guest /api/public/games*
    {
      const regH = await fetch(`${baseUrl}/api/auth/register`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username: "ui_spec_host" }),
      });
      assert.equal(regH.status, 201);
      const hTok = (await regH.json()).token;
      const hHdr = { "Content-Type": "application/json", Authorization: `Bearer ${hTok}` };

      const regG = await fetch(`${baseUrl}/api/auth/register`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username: "ui_spec_guest" }),
      });
      assert.equal(regG.status, 201);
      const gTok = (await regG.json()).token;
      const gHdr = { "Content-Type": "application/json", Authorization: `Bearer ${gTok}` };

      const mkSolo = await fetch(`${baseUrl}/api/games`, {
        method: "POST",
        headers: hHdr,
        body: JSON.stringify({ name: "UI Spec Solo", seed: 101, num_planets: 16, num_empires: 2 }),
      });
      assert.equal(mkSolo.status, 201);
      const solo = await mkSolo.json();
      assert.equal(solo.public_spectate, true);

      // Rename valid + invalid
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${solo.game_id}/rename`, {
          method: "PUT",
          headers: hHdr,
          body: JSON.stringify({ name: "Bad\nName" }),
        })).status,
        400
      );
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${solo.game_id}/rename`, {
          method: "PUT",
          headers: hHdr,
          body: JSON.stringify({ name: "   " }),
        })).status,
        400
      );
      const renRes = await fetch(`${baseUrl}/api/games/${solo.game_id}/rename`, {
        method: "PUT",
        headers: hHdr,
        body: JSON.stringify({ name: "UI Spec Renamed" }),
      });
      assert.equal(renRes.status, 200);
      assert.equal((await renRes.json()).name, "UI Spec Renamed");

      // Advance 1 turn so we have turn 0 and turn 1
      const advRes = await fetch(`${baseUrl}/api/games/${solo.game_id}/turn`, {
        method: "POST",
        headers: hHdr,
        body: JSON.stringify({}),
      });
      assert.equal(advRes.status, 200);
      const adv = await advRes.json();
      const t1Id = adv.timeline.current_turn_id;

      // Unauthenticated public list + status + history + omni + empire POV + score-history + replays
      const pubListRes = await fetch(`${baseUrl}/api/public/games?status=active&type=solo`);
      assert.equal(pubListRes.status, 200);
      const pubList = await pubListRes.json();
      const found = pubList.find((g) => g.id === solo.game_id);
      assert(found, "Solo public game should appear in public list");
      assert.equal(found.name, "UI Spec Renamed");
      assert.equal(found.invite_code, undefined);
      assert.equal(found.winner, undefined);

      const pubStat = await (await fetch(`${baseUrl}/api/public/games/${solo.game_id}/status`)).json();
      assert.equal(pubStat.latest_turn_id, t1Id);
      assert.equal(pubStat.year, 2401);

      const pubHist = await (await fetch(`${baseUrl}/api/public/games/${solo.game_id}/history`)).json();
      assert.equal(pubHist.nodes.length, 2);
      const t0Id = pubHist.nodes[0].id;

      const omniRes = await fetch(`${baseUrl}/api/public/games/${solo.game_id}`);
      assert.equal(omniRes.status, 200);
      const omni = await omniRes.json();
      assert.equal(omni.spectator, true);
      assert.equal(omni.spectator_omniscient, true);
      assert(omni.omniscient?.turn_logs_by_empire, "Omniscient snapshot should include turn_logs_by_empire");

      const povRes = await fetch(`${baseUrl}/api/public/games/${solo.game_id}?pov=empire:2&turn_id=${t0Id}`);
      assert.equal(povRes.status, 200);
      const pov = await povRes.json();
      assert.equal(pov.spectator_omniscient, false);
      assert.equal(pov.human_empire_id, 2);
      assert.equal(pov.game_status.year, 2400);

      // Confirm read-only turn_id did not mutate games.current_turn_id
      const curHost = await (await fetch(`${baseUrl}/api/games/${solo.game_id}`, { headers: hHdr })).json();
      assert.equal(curHost.timeline.current_turn_id, t1Id);

      const repRes = await fetch(`${baseUrl}/api/public/games/${solo.game_id}/history/${t1Id}/replays`);
      assert.equal(repRes.status, 200);

      const scRes = await fetch(`${baseUrl}/api/public/games/${solo.game_id}/score-history?turn_id=${t0Id}&full_branch=false`);
      assert.equal(scRes.status, 200);
      const sc = await scRes.json();
      assert.equal(sc.spectator, true);
      assert.equal(sc.points.length, 1);

      // Solo toggle OFF -> 404, ON -> 200
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${solo.game_id}/spectate`, {
          method: "PUT",
          headers: hHdr,
          body: JSON.stringify({ public_spectate: false }),
        })).status,
        200
      );
      assert.equal((await fetch(`${baseUrl}/api/public/games/${solo.game_id}`)).status, 404);
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${solo.game_id}/spectate`, {
          method: "PUT",
          headers: hHdr,
          body: JSON.stringify({ public_spectate: true }),
        })).status,
        200
      );
      assert.equal((await fetch(`${baseUrl}/api/public/games/${solo.game_id}`)).status, 200);

      // Private active 2-human MP anti-peek lock returns 409
      const lobRes = await fetch(`${baseUrl}/api/games/lobby`, {
        method: "POST",
        headers: hHdr,
        body: JSON.stringify({
          name: "UI Spec MP",
          seed: 102,
          universe_size: "tiny",
          num_planets: 12,
          num_humans: 2,
          num_empires: 2,
          public_spectate: false,
        }),
      });
      assert.equal(lobRes.status, 201);
      const lob = await lobRes.json();
      assert.equal(
        (await fetch(`${baseUrl}/api/games/join`, {
          method: "POST",
          headers: gHdr,
          body: JSON.stringify({ invite_code: lob.invite_code }),
        })).status,
        200
      );
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${lob.game_id}/lobby/seat`, {
          method: "PUT",
          headers: gHdr,
          body: JSON.stringify({ action: "self", ready: true }),
        })).status,
        200
      );
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${lob.game_id}/start`, {
          method: "POST",
          headers: hHdr,
        })).status,
        200
      );
      assert.equal(
        (await fetch(`${baseUrl}/api/games/${lob.game_id}/spectate`, {
          method: "PUT",
          headers: hHdr,
          body: JSON.stringify({ public_spectate: true }),
        })).status,
        409
      );

      // Live HTTP turn-advance test verifying WaypointTask::Hold persists across a resolved turn
      const beforeHold = await (await fetch(`${baseUrl}/api/games/${solo.game_id}`, { headers: hHdr })).json();
      const holdFl = beforeHold.view.owned_fleets[0];
      assert(holdFl, "solo game should have at least one owned fleet");
      const holdWp = buildHoldWaypoint(beforeHold, holdFl);
      assert.equal(holdWp.task, "Hold");
      const stageHoldRes = await fetch(`${baseUrl}/api/games/${solo.game_id}/orders`, {
        method: "PUT",
        headers: hHdr,
        body: JSON.stringify({
          research_field: null,
          research_pct: null,
          planet_queues: {},
          fleet_waypoints: { [String(holdFl.id)]: [holdWp] },
          fleet_battle_plans: {},
          new_designs: [],
          delete_designs: [],
        }),
      });
      assert.equal(stageHoldRes.status, 200);
      const startFuel = holdFl.fuel;
      const startX = holdFl.x;
      const startY = holdFl.y;
      const holdAdvRes = await fetch(`${baseUrl}/api/games/${solo.game_id}/turn`, {
        method: "POST",
        headers: hHdr,
        body: JSON.stringify({}),
      });
      assert.equal(holdAdvRes.status, 200);
      const afterHold = await holdAdvRes.json();
      const holdFlAfter = afterHold.view.owned_fleets.find((f) => f.id === holdFl.id);
      assert(holdFlAfter, "fleet on Hold must still exist after turn advance");
      assert(Math.hypot(holdFlAfter.x - startX, holdFlAfter.y - startY) < 0.01, "fleet on Hold must stay stationary");
      assert(holdFlAfter.fuel >= startFuel, "fleet on Hold must burn 0 fuel");
      assert.equal(holdFlAfter.waypoints.length, 1);
      assert.equal(holdFlAfter.waypoints[0].task, "Hold");
      assert.equal(isFleetGuarding(afterHold, holdFlAfter), true);
      assert.equal(isFleetIdle(afterHold, holdFlAfter), false);

      // Wormholes & Mystery Trader UI helpers + catalog checks
      const catRes = await fetch(`${baseUrl}/api/catalog`);
      assert.equal(catRes.status, 200);
      const catJson = await catRes.json();
      assert(Array.isArray(catJson.mystery_trader_components), "catalog must list mystery_trader_components");
      assert.equal(catJson.mystery_trader_components.length, 5);
      const techTreeMod = await import(pathToFileURL(path.join(ROOT, "web", "src", "tech_tree.js")).href);
      const { buildTechTreeItems, filterAndSortTechTreeItems } = techTreeMod;
      const maxTech = {
        energy: 26,
        weapons: 26,
        propulsion: 26,
        construction: 26,
        electronics: 26,
        biotechnology: 26,
      };
      const zeroTech = {
        energy: 0,
        weapons: 0,
        propulsion: 0,
        construction: 0,
        electronics: 0,
        biotechnology: 0,
      };
      const baseRace = { prt: "Joat", lrts: [] };
      const langston = catJson.components.find((c) => c.id === "LangstonShell");
      assert(langston, "catalog must include LangstonShell");
      assert.equal(isMysteryTraderComponent(catJson, "LangstonShell"), true);
      assert.equal(
        isComponentUnlockedForEmpire(catJson, { tech: maxTech, unlocked_mt_parts: [] }, langston),
        false,
        "Mystery Trader parts must stay locked at max tech until traded"
      );
      assert.equal(
        isComponentUnlockedForEmpire(catJson, { tech: zeroTech, unlocked_mt_parts: ["LangstonShell"] }, langston),
        true,
        "Mystery Trader parts unlock immediately once granted by trade"
      );

      // Tech Tree hides MT parts when disabled and never treats them as researchable
      const ttDisabled = buildTechTreeItems(
        { tech: maxTech, race: baseRace, unlocked_mt_parts: [] },
        catJson,
        { mtEnabled: false }
      );
      assert.equal(
        ttDisabled.filter((it) => it.isMysteryTrader).length,
        0,
        "Tech tree must hide locked MT parts when Mystery Trader is disabled"
      );
      const ttEnabledMax = buildTechTreeItems(
        { tech: maxTech, race: baseRace, unlocked_mt_parts: [] },
        catJson,
        { mtEnabled: true }
      );
      const mtItemsMax = ttEnabledMax.filter((it) => it.isMysteryTrader);
      assert.equal(mtItemsMax.length, 5, "Tech tree shows all 5 MT parts when Mystery Trader is enabled");
      assert(
        mtItemsMax.every((it) => !it.unlocked && it.req === null),
        "Un-traded MT parts must stay locked and non-researchable even at Tech 26"
      );
      for (const f of ["Base", "Energy", "Weapons", "Propulsion", "Construction", "Electronics", "Biotechnology"]) {
        const byField = filterAndSortTechTreeItems(ttEnabledMax, { filterField: f });
        assert(
          byField.every((it) => !it.isMysteryTrader),
          `MT parts must not appear under research filter ${f}`
        );
      }
      assert.equal(
        filterAndSortTechTreeItems(ttEnabledMax, { filterField: "Mystery Trader" }).length,
        5,
        "Mystery Trader filter must show all 5 MT parts"
      );
      const ttTradedZero = buildTechTreeItems(
        { tech: zeroTech, race: baseRace, unlocked_mt_parts: ["LangstonShell"] },
        catJson,
        { mtEnabled: false }
      );
      const tradedLangston = ttTradedZero.find((it) => it.id === "LangstonShell");
      assert(tradedLangston && tradedLangston.unlocked === true && tradedLangston.isMysteryTrader === true);

      // Superseded component filter must not treat locked MT parts as usable
      const lockedMtSup = computeSupersededComponentIds(
        [
          { id: "RoboMiniMiner", mass: 240, req_tech: { construction: 2, electronics: 1 }, allowed_slots: ["Mining", "Mechanical", "General"], kind: { Miner: { mining_rate: 4 } } },
          { id: "AlienMiner", mass: 20, req_tech: { construction: 10, biotechnology: 10 }, allowed_slots: ["Mining", "Mechanical", "General"], kind: { Miner: { mining_rate: 10 } } },
        ],
        maxTech,
        baseRace,
        {},
        { mysteryTraderComponents: ["AlienMiner"], unlockedMtParts: [] }
      );
      assert.equal(lockedMtSup.has("RoboMiniMiner"), false, "Locked MT AlienMiner must not supersede RoboMiniMiner");
      const unlockedMtSup = computeSupersededComponentIds(
        [
          { id: "RoboMiniMiner", mass: 240, req_tech: { construction: 2, electronics: 1 }, allowed_slots: ["Mining", "Mechanical", "General"], kind: { Miner: { mining_rate: 4 } } },
          { id: "AlienMiner", mass: 20, req_tech: { construction: 10, biotechnology: 10 }, allowed_slots: ["Mining", "Mechanical", "General"], kind: { Miner: { mining_rate: 10 } } },
        ],
        { energy: 0, weapons: 0, propulsion: 0, construction: 2, electronics: 1, biotechnology: 0 },
        baseRace,
        {},
        { mysteryTraderComponents: ["AlienMiner"], unlockedMtParts: ["AlienMiner"] }
      );
      assert.equal(unlockedMtSup.has("RoboMiniMiner"), true, "Unlocked MT AlienMiner should supersede RoboMiniMiner");

      const whStatus = describeFleetMapStatus(afterHold, {
        ...holdFlAfter,
        waypoints: [{ x: holdFlAfter.x, y: holdFlAfter.y, warp: 5, task: "Wormhole" }],
      });
      assert.equal(whStatus.label, "Entering Wormhole");
      const mtStatus = describeFleetMapStatus(afterHold, {
        ...holdFlAfter,
        waypoints: [{ x: 100, y: 100, warp: 5, task: { InterceptTrader: { trader_id: 1 } } }],
      });
      assert.equal(mtStatus.label, "Intercept Mystery Trader");

      // AI Arena Stage 2 (M5) pure helper checks
      const goodHdr = new Uint8Array([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
      assert.equal(validateWasmFileClient(1024, goodHdr).ok, true);
      assert.equal(validateWasmFileClient(MAX_WASM_UPLOAD_BYTES + 1, goodHdr).ok, false);
      assert.equal(validateWasmFileClient(4, goodHdr.slice(0, 4)).ok, false);
      assert.equal(validateWasmFileClient(100, new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8])).ok, false);
      const rawBufRes = validateWasmFileClient(100, goodHdr.buffer);
      assert.equal(rawBufRes.ok, false);
      assert(rawBufRes.error.includes("Could not read"), rawBufRes.error);

      const headroom = formatHeadroomSummary({
        max_fuel_used: 2_400_000,
        fuel_limit: 150_000_000,
        peak_memory_bytes: 1_258_291,
        memory_limit_bytes: 33_554_432,
        max_stdout_bytes: 512,
        stdout_limit_bytes: 524_288,
        compiled_size_bytes: 838_860,
      });
      assert(headroom.includes("Fuel 1.6%"), headroom);
      assert(headroom.includes("Mem 1.2/32 MiB"), headroom);
      assert(headroom.includes("Out 0.5 KiB"), headroom);
      assert(headroom.includes(".cwasm 0.80 MiB"), headroom);
      assert.equal(formatHeadroomSummary(null), "");
      assert.equal(formatHeadroomSummary({ max_fuel_used: "bad", fuel_limit: 100 }), "");

      assert.equal(formatRatingDelta(1500, 1562.4), "1500 → 1562 (+62)");
      assert.equal(formatRatingDelta(1500, 1449.6), "1500 → 1450 (-50)");
      assert.equal(formatRatingDelta(null, 1500), "");
      assert.equal(formatRatingDelta("", 1500), "");

      const leagueS = {
        mode: "league_1v1",
        games_completed: 4,
        bot_id: 10,
        bot_name: "Alpha",
        bot_prt: "It",
        bot_wins: 3,
        bot_losses: 1,
        draws: 0,
        score_a: 0.75,
        mean_margin: 0.32,
        rating_before: 1500,
        rating_after: 1555,
        opponent: {
          bot_id: 20,
          bot_name: "Beta",
          prt: "Wm",
          rating_before: 1480,
          rating_after: 1425,
        },
      };
      const viewA = normalizeSeriesForBot(leagueS, 10);
      assert.equal(viewA.isFlipped, false);
      assert.equal(viewA.displayBotName, "Alpha");
      assert.equal(viewA.oppName, "Beta");
      assert.equal(viewA.wins, 3);
      assert.equal(viewA.losses, 1);
      assert.equal(viewA.score, 0.75);
      const viewB = normalizeSeriesForBot(leagueS, 20);
      assert.equal(viewB.isFlipped, true);
      assert.equal(viewB.displayBotName, "Beta");
      assert.equal(viewB.oppName, "Alpha");
      assert.equal(viewB.wins, 1);
      assert.equal(viewB.losses, 3);
      assert.equal(viewB.score, 0.25);
      assert.equal(viewB.meanMargin, -0.32);
      assert.equal(viewB.ratingBefore, 1480);
      assert.equal(viewB.ratingAfter, 1425);
      const unplayedB = normalizeSeriesForBot(
        { ...leagueS, games_completed: 0, score_a: 0, mean_margin: 0 },
        20
      );
      assert.equal(unplayedB.score, null);
      assert(Object.is(unplayedB.meanMargin, 0), "expected +0, not -0");
      const unplayedA = normalizeSeriesForBot({ ...leagueS, games_completed: 0, score_a: 0 }, 10);
      assert.equal(unplayedA.score, null);
      const noOpp = normalizeSeriesForBot({ ...leagueS, opponent: null }, 10);
      assert.equal(noOpp.isFlipped, false);
      assert.equal(noOpp.oppName, null);

      // findBattleNavigation & findStepTurnId
      const pathNoBattles = [
        { id: 10, year: 2400, has_battles: false },
        { id: 11, year: 2401, battle_count: 0 },
      ];
      assert.deepEqual(findBattleNavigation(pathNoBattles, 10), {
        battleCount: 0,
        firstBattleId: null,
        firstBattleYear: null,
        prevBattleId: null,
        prevBattleYear: null,
        nextBattleId: null,
        nextBattleYear: null,
        currentHasBattles: false,
      });
      const pathWithBattles = [
        { id: 1, year: 2400, has_battles: false },
        { id: 2, year: 2410, has_battles: true },
        { id: 3, year: 2411, battle_count: 0 },
        { id: 4, year: 2420, battle_count: 2 },
        { id: 5, year: 2421, has_battles: false },
      ];
      assert.deepEqual(findBattleNavigation(pathWithBattles, 1), {
        battleCount: 2,
        firstBattleId: 2,
        firstBattleYear: 2410,
        prevBattleId: null,
        prevBattleYear: null,
        nextBattleId: 2,
        nextBattleYear: 2410,
        currentHasBattles: false,
      });
      assert.deepEqual(findBattleNavigation(pathWithBattles, 4), {
        battleCount: 2,
        firstBattleId: 2,
        firstBattleYear: 2410,
        prevBattleId: 2,
        prevBattleYear: 2410,
        nextBattleId: null,
        nextBattleYear: null,
        currentHasBattles: true,
      });
      assert.equal(findStepTurnId(pathWithBattles, 1, -1), null);
      assert.equal(findStepTurnId(pathWithBattles, 5, 1), null);
      assert.equal(findStepTurnId(pathWithBattles, 1, 5), 5);
      assert.equal(findStepTurnId(pathWithBattles, 4, -2), 2);
      assert.equal(findStepTurnId([], 1, 1), null);

      // filterBotSeriesHistory (deterministic empty-failed filtering)
      const histSample = [
        { id: 1, mode: "league_1v1", status: "completed", games_completed: 4 },
        { id: 2, mode: "league_1v1", status: "failed", games_completed: 0 },
        { id: 3, mode: "gauntlet_silver", status: "cancelled", games_completed: 0 },
        { id: 4, mode: "calibration", status: "completed", games_completed: 2 },
        { id: 5, mode: "gauntlet_gold", status: "abandoned", games_completed: 1 },
      ];
      const fAllHide = filterBotSeriesHistory(histSample, {
        hideEmptyFailed: true,
        modeFilter: "all",
      });
      assert.deepEqual(fAllHide.visible.map((s) => s.id), [1, 4, 5]);
      assert.equal(fAllHide.hiddenEmptyCount, 2);
      const fAllShow = filterBotSeriesHistory(histSample, {
        hideEmptyFailed: false,
        modeFilter: "all",
      });
      assert.equal(fAllShow.visible.length, 5);
      assert.equal(fAllShow.hiddenEmptyCount, 0);
      const fLeague = filterBotSeriesHistory(histSample, {
        hideEmptyFailed: true,
        modeFilter: "league_1v1",
      });
      assert.deepEqual(fLeague.visible.map((s) => s.id), [1]);
      assert.equal(fLeague.hiddenEmptyCount, 1);
      const fGauntlet = filterBotSeriesHistory(histSample, {
        hideEmptyFailed: true,
        modeFilter: "gauntlet",
      });
      assert.deepEqual(fGauntlet.visible.map((s) => s.id), [4, 5]);
      assert.equal(fGauntlet.hiddenEmptyCount, 1);

      // computeHeadToHeadSnapshot (null on single-empire POV, exact stats on omniscient)
      assert.equal(computeHeadToHeadSnapshot({ spectator_omniscient: false }), null);
      assert.equal(computeHeadToHeadSnapshot({ spectator_omniscient: true, omniscient: null }), null);
      const h2h = computeHeadToHeadSnapshot({
        spectator_omniscient: true,
        spectator_empires: [
          { id: 2, name: "Beta", prt_label: "Wm", annual_resources: 410 },
          { id: 1, name: "Alpha", prt_label: "Joat", annual_resources: 325 },
        ],
        omniscient: {
          empires: {
            "2": {
              name: "Beta",
              race: { prt: "Wm" },
              tech: { energy: 4, weapons: 10, propulsion: 6, construction: 9, electronics: 3, biotechnology: 1 },
              designs: [
                { id: 201, hull: "Destroyer" },
                { id: 202, hull: "Scout" },
              ],
            },
            "1": {
              name: "Alpha",
              race: { prt: "Joat" },
              tech: { energy: 2, weapons: 5, propulsion: 6, construction: 6, electronics: 4, biotechnology: 2 },
              designs: [
                { id: 101, hull: "Scout" },
                { id: 102, hull: "BattleCruiser" },
              ],
            },
          },
          design_stats_by_empire: {
            "1": {
              "101": { weapons: [], bomb_power: 0, bomb_smart_pop: 0 },
              "102": { weapons: [{ damage: 20 }], bomb_power: 0, bomb_smart_pop: 0 },
            },
            "2": {
              "201": { weapons: [{ damage: 15 }], bomb_power: 0, bomb_smart_pop: 0 },
              "202": { weapons: [], bomb_power: 0, bomb_smart_pop: 0 },
            },
          },
          planets: [
            { owner: 1, population: 120000, factories: 40, mines: 35, starbase: 1 },
            { owner: 1, population: 80000, factories: 20, mines: 15, starbase: null },
            { owner: 2, population: 200000, factories: 60, mines: 50, starbase: 2 },
          ],
          fleets: [
            { owner: 1, ships: { "101": 9, "102": 4 } },
            { owner: 2, ships: { "201": 7, "202": 3 } },
          ],
        },
      });
      assert.equal(h2h.length, 2);
      assert.equal(h2h[0].id, 1);
      assert.equal(h2h[0].resYr, 325);
      assert.equal(h2h[0].planets, 2);
      assert.equal(h2h[0].starbases, 1);
      assert.equal(h2h[0].techSum, 25);
      assert.equal(h2h[0].techStr, "E2 W5 P6 C6 El4 B2");
      assert.equal(h2h[0].totalShips, 13);
      assert.equal(h2h[0].hullSummary, "4 BC • 9 SC");
      assert.equal(h2h[1].id, 2);
      assert.equal(h2h[1].resYr, 410);
      assert.equal(h2h[1].hullSummary, "7 DD • 3 SC");

      // ArenaModalController Bot Profile navigation, stale-detail clearing & null-opponent safety
      const stubRoot = {
        innerHTML: "",
        querySelector: () => null,
        querySelectorAll: () => [],
      };
      const { api } = apiMod;
      const origGetBot = api.arenaGetBot;
      const origGetSeries = api.arenaGetSeries;
      try {
        let botHtmlDuringFetch = null;
        let seriesHtmlDuringFetch = null;
        const ctrl = new ArenaModalController(stubRoot, {
          getAuthUser: () => null,
          onWatchGame: () => {},
          onOpenScoreGraph: () => {},
          onRequireAuth: () => {},
          onToast: () => {},
          onCopyText: () => {},
        });
        api.arenaGetBot = async (bid) => {
          botHtmlDuringFetch = stubRoot.innerHTML;
          return {
            bot: {
              id: bid,
              name: "BotAlpha",
              version: 2,
              kind: "wasm_v1",
              status: "active",
              owner_username: "alice",
              prt: "Wm",
              category: "algorithmic",
              rating_1v1: 1520,
              rd_1v1: 110,
              current_tier: "silver",
              series_played: 1,
              best_series_score: 0.75,
            },
            lineage: [
              { id: bid, version: 2, status: "active", prt: "Wm" },
              { id: bid - 1, version: 1, status: "retired", prt: "Wm" },
            ],
            recent_series: [
              {
                id: 50,
                bot_id: bid,
                bot_name: "BotAlpha",
                bot_prt: "Wm",
                mode: "gauntlet_silver",
                status: "completed",
                games_completed: 2,
                games_total: 2,
                bot_wins: 2,
                bot_losses: 0,
                draws: 0,
                score_a: 1.0,
                mean_margin: 0.4,
                opponent: null,
              },
              {
                id: 51,
                bot_id: bid,
                bot_name: "BotAlpha",
                bot_prt: "Wm",
                mode: "gauntlet_silver",
                status: "failed",
                games_completed: 0,
                games_total: 2,
                opponent: null,
              },
            ],
          };
        };
        api.arenaGetSeries = async (sid) => {
          seriesHtmlDuringFetch = stubRoot.innerHTML;
          return {
            series: {
              id: sid,
              bot_id: 10,
              bot_name: "BotAlpha",
              bot_prt: "Wm",
              bot_category: "algorithmic",
              owner_username: "alice",
              mode: "gauntlet_silver",
              runner: "worker",
              status: "completed",
              ranked: true,
              games_completed: 2,
              games_total: 2,
              bot_wins: 2,
              bot_losses: 0,
              draws: 0,
              score_a: 1.0,
              mean_margin: 0.4,
              max_turns: 500,
              opponent: null,
            },
            games: [],
          };
        };

        // Pre-populate stale details and ensure they clear synchronously before fetch resolves
        ctrl.botProfileDetail = { bot: { id: 999, name: "STALE_BOT" } };
        await ctrl.open({ botId: 10 });
        assert(!botHtmlDuringFetch.includes("STALE_BOT"), "botProfileDetail must clear before fetch");
        assert(stubRoot.innerHTML.includes("BotAlpha"));
        assert(stubRoot.innerHTML.includes("Hide 0-game failed/cancelled (1)"));
        assert(!stubRoot.innerHTML.includes("#51"), "0-game failed series must be hidden by default");

        // Navigate into Gauntlet series (null opponent) from Bot Profile and preserve return pointer
        ctrl.seriesDetail = { series: { id: 998, bot_name: "STALE_SERIES" } };
        ctrl.seriesReturnBotId = 10;
        ctrl.seriesId = 50;
        await ctrl.open({ seriesId: 50 });
        assert(!seriesHtmlDuringFetch.includes("STALE_SERIES"), "seriesDetail must clear before fetch");
        assert(stubRoot.innerHTML.includes("← Back to Bot Profile"));
        assert(stubRoot.innerHTML.includes('data-arena-bot="10"'));

        // Opening a different series resets seriesReturnBotId
        await ctrl.open({ seriesId: 60 });
        assert.equal(ctrl.seriesReturnBotId, null);
        assert(stubRoot.innerHTML.includes("← Back to Leaderboard"));
      } finally {
        api.arenaGetBot = origGetBot;
        api.arenaGetSeries = origGetSeries;
      }
    }
  } finally {
    await stopServer(child);
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error("UI UNIT FAILED:", err);
  process.exit(1);
});
