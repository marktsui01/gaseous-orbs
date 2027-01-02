import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const SERVER_BIN = path.join(ROOT, "target", "debug", "server");
// CHROMIUM_BIN overrides; otherwise use the first installed browser (CI runners ship Chrome).
const CHROMIUM_BIN =
  process.env.CHROMIUM_BIN ||
  ["/usr/bin/chromium", "/usr/bin/google-chrome", "/opt/pw-browsers/chromium"].find((p) => fs.existsSync(p)) ||
  "chromium";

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
      if (res.ok) return;
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for /api/health");
}

async function waitForCdpWsUrl(port, child) {
  for (let i = 0; i < 200; i++) {
    if (child.exitCode !== null) {
      throw new Error(`Chromium exited early with code ${child.exitCode}`);
    }
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/list`);
      if (res.ok) {
        const targets = await res.json();
        const page = targets.find((t) => t.type === "page" && t.webSocketDebuggerUrl);
        if (page) return page.webSocketDebuggerUrl;
      }
    } catch {
      // retry
    }
    await new Promise((r) => setTimeout(r, 120));
  }
  throw new Error("Timed out waiting for Chromium CDP endpoint");
}

async function stopProc(child) {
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

class CdpClient {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.consoleErrors = [];
    this.pageExceptions = [];

    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id) {
        const p = this.pending.get(msg.id);
        if (p) {
          this.pending.delete(msg.id);
          if (msg.error) p.reject(new Error(`${msg.error.message || "CDP error"}`));
          else p.resolve(msg.result);
        }
        return;
      }
      if (msg.method === "Runtime.consoleAPICalled" && msg.params?.type === "error") {
        const args = (msg.params.args || []).map((a) => a.value ?? a.description ?? "").join(" ");
        this.consoleErrors.push(args);
      } else if (msg.method === "Runtime.exceptionThrown") {
        const desc =
          msg.params?.exceptionDetails?.exception?.description ||
          msg.params?.exceptionDetails?.text ||
          "Uncaught exception";
        this.pageExceptions.push(desc);
      }
    });
  }

  static async connect(wsUrl) {
    const ws = new WebSocket(wsUrl);
    await new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve, { once: true });
      ws.addEventListener("error", reject, { once: true });
    });
    const client = new CdpClient(ws);
    await client.send("Page.enable");
    await client.send("Runtime.enable");
    return client;
  }

  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async eval(expression) {
    const res = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(res.exceptionDetails.exception?.description || res.exceptionDetails.text);
    }
    return res.result?.value;
  }

  async waitFor(expression, label, timeoutMs = 8000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const val = await this.eval(expression);
      if (val) return val;
      await new Promise((r) => setTimeout(r, 80));
    }
    throw new Error(`Timed out waiting for: ${label}`);
  }

  async click(selector, label = selector) {
    await this.waitFor(`Boolean(document.querySelector(${JSON.stringify(selector)}))`, `exists: ${label}`);
    const clicked = await this.eval(`(() => {
      const el = document.querySelector(${JSON.stringify(selector)});
      if (!el || el.disabled) return false;
      el.click();
      return true;
    })()`);
    assert(clicked, `Element ${label} (${selector}) missing or disabled`);
  }

  async touchTap(x, y) {
    await this.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: [{ x, y, radiusX: 4, radiusY: 4, force: 1, id: 1 }],
    });
    await new Promise((r) => setTimeout(r, 40));
    await this.send("Input.dispatchTouchEvent", {
      type: "touchEnd",
      touchPoints: [],
    });
  }

  async touchDrag(x1, y1, x2, y2) {
    await this.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: [{ x: x1, y: y1, radiusX: 4, radiusY: 4, force: 1, id: 1 }],
    });
    for (let i = 1; i <= 5; i++) {
      const x = x1 + ((x2 - x1) * i) / 5;
      const y = y1 + ((y2 - y1) * i) / 5;
      await this.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: [{ x, y, radiusX: 4, radiusY: 4, force: 1, id: 1 }],
      });
      await new Promise((r) => setTimeout(r, 20));
    }
    await this.send("Input.dispatchTouchEvent", {
      type: "touchEnd",
      touchPoints: [],
    });
  }

  async screenshot(dir, filename) {
    if (!dir) return;
    await new Promise((r) => setTimeout(r, 150));
    const { data } = await this.send("Page.captureScreenshot", { format: "png" });
    fs.writeFileSync(path.join(dir, filename), Buffer.from(data, "base64"));
  }

  close() {
    try {
      this.ws.close();
    } catch {
      // ignore
    }
  }
}

async function setMobileViewport(cdp, width, height) {
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width,
    height,
    deviceScaleFactor: 1,
    mobile: true,
  });
  await cdp.send("Emulation.setTouchEmulationEnabled", {
    enabled: true,
    maxTouchPoints: 5,
  });
  await new Promise((r) => setTimeout(r, 150));
}

async function main() {
  assert(fs.existsSync(SERVER_BIN), `Missing server binary at ${SERVER_BIN}`);
  assert(fs.existsSync(CHROMIUM_BIN), `Chromium not found at ${CHROMIUM_BIN}`);

  const scArgIdx = process.argv.indexOf("--screenshots");
  const screenshotDir = scArgIdx >= 0 ? process.argv[scArgIdx + 1] : null;
  if (screenshotDir) fs.mkdirSync(screenshotDir, { recursive: true });

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "stars-ui-mobile-"));
  const dbPath = path.join(tmpDir, "mobile_test.db");
  const chromeProfile = path.join(tmpDir, "chrome-profile");
  fs.mkdirSync(chromeProfile, { recursive: true });

  const srvPort = await findFreePort();
  const cdpPort = await findFreePort();
  const baseUrl = `http://127.0.0.1:${srvPort}`;

  const serverChild = spawn(SERVER_BIN, [], {
    cwd: ROOT,
    env: {
      ...process.env,
      STARS_ADDR: `127.0.0.1:${srvPort}`,
      STARS_DB_PATH: dbPath,
      STARS_WEB_DIR: path.join(ROOT, "web"),
    },
    stdio: ["ignore", "pipe", "pipe"],
  });

  let chromeChild = null;
  let cdp = null;

  try {
    await waitForHealth(baseUrl, serverChild);

    chromeChild = spawn(
      CHROMIUM_BIN,
      [
        "--headless",
        "--disable-gpu",
        "--disable-dev-shm-usage",
        "--no-sandbox",
        `--remote-debugging-port=${cdpPort}`,
        `--user-data-dir=${chromeProfile}`,
        "about:blank",
      ],
      { cwd: ROOT, stdio: ["ignore", "pipe", "pipe"] }
    );

    const wsUrl = await waitForCdpWsUrl(cdpPort, chromeChild);
    cdp = await CdpClient.connect(wsUrl);

    // 1. 390x844 iPhone 14 Portrait flow (including mobile registration modal & account dialog)
    await setMobileViewport(cdp, 390, 844);
    await cdp.send("Page.navigate", { url: baseUrl });
    await cdp.waitFor(
      `Boolean(document.getElementById("modal-auth")) && !document.getElementById("modal-auth").classList.contains("hidden") && Boolean(document.getElementById("auth-panel-register")) && !document.getElementById("auth-panel-register").classList.contains("hidden")`,
      "mobile auth registration modal visible",
      12000
    );
    assert.equal(
      await cdp.eval(`document.documentElement.scrollWidth - window.innerWidth`),
      0,
      "Auth modal must have zero horizontal overflow on 390x844 mobile"
    );
    await cdp.eval(`(() => {
      document.getElementById("auth-register-username").value = "mob_tunky";
      document.getElementById("auth-register-form").requestSubmit();
    })()`);
    await cdp.waitFor(
      `Boolean(document.getElementById("auth-panel-created")) && !document.getElementById("auth-panel-created").classList.contains("hidden")`,
      "mobile created token screen visible"
    );
    await cdp.click("#btn-auth-continue", "Mobile continue to game");
    await cdp.waitFor(
      `Boolean(document.getElementById("btn-mobile-menu")) && document.getElementById("hud-game-name")?.textContent !== "No Sector Loaded" && document.getElementById("hud-game-name")?.textContent !== ""`,
      "mobile boot ready",
      12000
    );

    await cdp.click("#btn-mobile-menu", "Open Mobile Menu for Account check");
    await cdp.waitFor(`!document.getElementById("modal-mobile-menu").classList.contains("hidden")`, "Mobile Menu opened for Account check");
    await cdp.click("#btn-mob-account", "Open Account modal on mobile");
    await cdp.waitFor(`!document.getElementById("modal-account").classList.contains("hidden")`, "Mobile Account modal opened");
    assert.equal(
      await cdp.eval(`document.documentElement.scrollWidth - window.innerWidth`),
      0,
      "Mobile Account modal must have zero horizontal overflow on 390x844"
    );
    await cdp.click('#modal-account [data-close="modal-account"]', "Close Mobile Account modal");

    const initMetrics = await cdp.eval(`(() => {
      const tb = document.querySelector(".map-toolbar").getBoundingClientRect();
      const zg = document.querySelector(".map-zoom-group").getBoundingClientRect();
      const ov = document.getElementById("map-overlay-mode").getBoundingClientRect();
      const bannerDisp = getComputedStyle(document.getElementById("mobile-plot-banner")).display;
      return {
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        hudH: document.querySelector(".hud-bar").getBoundingClientRect().height,
        bannerDisp,
        ovRight: ov.right,
        tbTop: tb.top,
        tbBottom: tb.bottom,
        zgTop: zg.top,
        navTop: document.getElementById("mobile-bottom-nav").getBoundingClientRect().top,
        endBtnTop: document.getElementById("btn-end-turn").getBoundingClientRect().top,
      };
    })()`);
    assert.equal(initMetrics.overflow, 0, `Root horizontal overflow at 390px: ${JSON.stringify(initMetrics)}`);
    assert.equal(initMetrics.bannerDisp, "none", "Plot banner must stay hidden when Plot Route is off");
    assert(initMetrics.ovRight <= 390, `View overlay select clipped off screen: ${JSON.stringify(initMetrics)}`);
    assert(initMetrics.zgTop >= initMetrics.tbBottom, `Zoom group overlaps toolbar: ${JSON.stringify(initMetrics)}`);
    assert(
      initMetrics.endBtnTop >= initMetrics.navTop,
      `End Turn must sit in the bottom nav, within thumb reach: ${JSON.stringify(initMetrics)}`
    );
    assert(initMetrics.tbBottom - initMetrics.tbTop <= 48, `Map toolbar must stay on one row: ${JSON.stringify(initMetrics)}`);

    // Every visible control has to be big enough for a fingertip
    const checkTapTargets = async (label) => {
      const small = await cdp.eval(`(() => {
        const out = [];
        for (const el of document.querySelectorAll("button, select, input, summary")) {
          if (el.type === "checkbox" || el.type === "radio") continue;
          const r = el.getBoundingClientRect();
          if (r.width < 1 || r.height < 1 || r.bottom < 0 || r.top > innerHeight) continue;
          const at = document.elementFromPoint(
            Math.min(innerWidth - 1, Math.max(0, r.x + r.width / 2)),
            Math.min(innerHeight - 1, Math.max(0, r.y + r.height / 2))
          );
          if (!at || !(el.contains(at) || at.contains(el))) continue;
          if (Math.min(r.width, r.height) < 43.5) out.push((el.id || el.textContent.trim().slice(0, 20)) + " " + Math.round(r.width) + "x" + Math.round(r.height));
        }
        return out;
      })()`);
      assert.deepEqual(small, [], `${label}: controls under 44px`);
    };
    await checkTapTargets("390x844 map");
    await cdp.click("#btn-map-tools", "Open map tools");
    const toolsOk = await cdp.eval(`(() => {
      const shown = (id) => document.getElementById(id).getBoundingClientRect().width > 0;
      return ["btn-toggle-scanners", "btn-plot-mode", "btn-ruler-mode", "btn-map-layers"].every(shown);
    })()`);
    assert(toolsOk, "Tools reveals Scanners, Plot Route, Ruler and Layers");
    await checkTapTargets("390x844 map tools");
    await cdp.click("#btn-map-tools", "Close map tools");

    // Regression checks: .hud-bar zero overlaps, hidden desktop buttons, #btn-replay-start glyph, Arena tab clipping & collapsible filters
    const checkHudBarNoOverlap = async (label) => {
      const hm = await cdp.eval(`(() => {
        const arenaDisp = getComputedStyle(document.getElementById("btn-arena")).display;
        const pubDisp = getComputedStyle(document.getElementById("hud-public-badge")).display;
        const gamesW = document.getElementById("btn-games-modal").getBoundingClientRect().width;
        const replayGlyph = (document.getElementById("btn-replay-start")?.textContent || "").trim();
        const kids = [...document.querySelectorAll(".hud-bar button")].filter((el) => {
          const st = getComputedStyle(el);
          if (st.display === "none" || st.visibility === "hidden") return false;
          const r = el.getBoundingClientRect();
          return r.width > 0.5 && r.height > 0.5;
        });
        const overlaps = [];
        for (let i = 0; i < kids.length; i++) {
          for (let j = i + 1; j < kids.length; j++) {
            const a = kids[i].getBoundingClientRect();
            const b = kids[j].getBoundingClientRect();
            const ix = Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left));
            const iy = Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));
            if (ix > 1.5 && iy > 1.5) overlaps.push([kids[i].id || kids[i].textContent.trim(), kids[j].id || kids[j].textContent.trim(), Math.round(ix), Math.round(iy)]);
          }
        }
        return { arenaDisp, pubDisp, gamesW: Math.round(gamesW), replayGlyph, overlaps };
      })()`);
      assert.equal(hm.arenaDisp, "none", `${label}: #btn-arena must be hidden on mobile`);
      assert.equal(hm.pubDisp, "none", `${label}: #hud-public-badge must be hidden on mobile`);
      assert(hm.gamesW >= 48, `${label}: #btn-games-modal crushed (${hm.gamesW}px)`);
      assert(!hm.replayGlyph.includes("⏮"), `${label}: #btn-replay-start must not use missing glyph`);
      assert.equal(hm.overlaps.length, 0, `${label}: .hud-bar overlaps: ${JSON.stringify(hm.overlaps)}`);
    };
    await checkHudBarNoOverlap("390x844 boot");

    // Check AI Arena mobile tab width + collapsible secondary filters
    await cdp.click("#btn-mobile-menu", "Open Mobile Menu for Arena check");
    await cdp.waitFor(`!document.getElementById("modal-mobile-menu").classList.contains("hidden")`, "Mobile Menu opened for Arena check");
    await cdp.click("#btn-mob-arena", "Open AI Arena on mobile");
    await cdp.waitFor(`!document.getElementById("modal-arena").classList.contains("hidden") && Boolean(document.querySelector('[data-arena-tab="leaderboard"]'))`, "AI Arena opened on mobile");
    const arenaCheck = await cdp.eval(`(() => {
      const lb = document.querySelector('[data-arena-tab="leaderboard"]');
      const sec = document.querySelector(".arena-filters-secondary");
      const tog = document.getElementById("btn-arena-filters-toggle");
      return {
        lbOverflow: lb ? lb.scrollWidth - lb.clientWidth : 999,
        secDisplay: sec ? getComputedStyle(sec).display : "missing",
        togDisplay: tog ? getComputedStyle(tog).display : "missing",
      };
    })()`);
    assert(arenaCheck.lbOverflow <= 1, `Arena Leaderboard tab clipped on 390px: ${JSON.stringify(arenaCheck)}`);
    assert.equal(arenaCheck.secDisplay, "none", `Arena secondary filters should start collapsed on mobile: ${JSON.stringify(arenaCheck)}`);
    assert.notEqual(arenaCheck.togDisplay, "none", `Arena Filters toggle button must be visible on mobile: ${JSON.stringify(arenaCheck)}`);
    await cdp.click("#btn-arena-filters-toggle", "Expand Arena filters");
    await cdp.waitFor(`getComputedStyle(document.querySelector(".arena-filters-secondary")).display !== "none"`, "Arena filters expanded");
    await cdp.click('[data-close="modal-arena"]', "Close AI Arena modal");

    // Open mobile menu -> Launch m1_expansion_and_colonize -> switch to Habitability view
    await cdp.click("#btn-mobile-menu", "Open Mobile Menu");
    await cdp.waitFor(`!document.getElementById("modal-mobile-menu").classList.contains("hidden")`, "Mobile Menu opened");
    await cdp.click("#btn-mob-games", "Open Sectors from Mobile Menu");
    await cdp.waitFor(`document.querySelectorAll('#scenarios-list [data-launch-scen]').length === 5`, "Scenarios listed");
    await cdp.click('[data-launch-scen="m1_expansion_and_colonize"]', "Launch M1");
    await cdp.waitFor(`document.getElementById("modal-games").classList.contains("hidden")`, "M1 launched");

    // Touch drag pan & real touch tap on Sol
    const solPt = await cdp.eval(`(() => {
      const c = document.getElementById("starmap-canvas");
      const r = c.getBoundingClientRect();
      return { x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
    })()`);
    await cdp.touchDrag(solPt.x, solPt.y, solPt.x + 60, solPt.y + 40);
    await cdp.click("#btn-zoom-fit", "Fit galaxy after pan");

    // Open Planet sheet via bottom nav -> verify half & full states -> back to Map
    await cdp.click('[data-mobile-nav="planet"]', "Open Planet bottom sheet");
    await cdp.waitFor(
      `document.querySelector('.inspector-dock')?.getAttribute('data-sheet') === 'half'`,
      "Sheet at half"
    );
    await checkTapTargets("390x844 Planet sheet");
    const foldedPicker = await cdp.eval(`({
      chips: document.querySelectorAll("[data-pick-planet]").length,
      title: document.getElementById("mobile-sheet-title").textContent,
      detailTop: document.querySelector("#inspector-content .panel-box").getBoundingClientRect().top,
      bodyTop: document.getElementById("inspector-scroll").getBoundingClientRect().top,
    })`);
    assert.equal(foldedPicker.chips, 0, "Colony list starts folded into the sheet header");
    assert(foldedPicker.detailTop - foldedPicker.bodyTop <= 16, `The planet itself must come first: ${JSON.stringify(foldedPicker)}`);
    await cdp.click("#btn-sheet-picker", "Unfold the colony list");
    await cdp.waitFor(`document.querySelectorAll("[data-pick-planet]").length >= 1`, "Colony list unfolded");
    await cdp.click("[data-pick-planet]", "Pick a colony");
    await cdp.waitFor(`document.querySelectorAll("[data-pick-planet]").length === 0`, "Picking a colony folds the list again");

    await cdp.waitFor(
      `document.querySelector(".inspector-dock").getAnimations().length === 0`,
      "Sheet finished sliding"
    );
    // Tapping between the homeworld and the fleets orbiting it could mean either: the map asks
    const orbitPt = await cdp.eval(`(() => {
      const c = document.getElementById("starmap-canvas").getBoundingClientRect();
      const sheetTop = document.querySelector(".inspector-dock").getBoundingClientRect().top;
      return { x: Math.round(c.left + c.width / 2), y: Math.round((c.top + sheetTop) / 2) };
    })()`);
    await cdp.touchTap(orbitPt.x + 7, orbitPt.y - 7);
    await cdp.waitFor(`!document.getElementById("map-chooser").classList.contains("hidden")`, "Ambiguous tap asks which object was meant");
    const chooser = await cdp.eval(`(() => {
      const box = document.getElementById("map-chooser").getBoundingClientRect();
      const hit = document.elementFromPoint(box.x + box.width / 2, box.bottom - 30);
      return {
        rows: [...document.querySelectorAll("[data-choice]")].map((b) => b.textContent.replace(/\\s+/g, " ").trim()),
        onTop: Boolean(hit?.closest("#map-chooser")),
      };
    })()`);
    assert(chooser.rows.length >= 2 && chooser.onTop, `Chooser lists every candidate, above the sheet: ${JSON.stringify(chooser)}`);
    assert(
      chooser.rows.some((row) => /(Colony ship|Scout|Warship|Freighter) • \d+ ship/.test(row)),
      `Fleets in the list say what kind of ship they are: ${JSON.stringify(chooser)}`
    );
    await checkTapTargets("390x844 Which one?");
    await cdp.eval(`document.querySelector('.map-choice .map-choice-ship').closest("button").click()`);
    await cdp.waitFor(
      `document.getElementById("map-chooser").classList.contains("hidden") &&
       document.querySelector('.inspector-dock').dataset.sheet === "half" &&
       document.querySelector('[data-mobile-nav="fleet"]').classList.contains("active")`,
      "Choosing the fleet opens it"
    );
    await cdp.click('[data-mobile-nav="planet"]', "Back to the Planet sheet");
    await cdp.click("#btn-sheet-expand", "Expand Planet sheet");
    await cdp.waitFor(
      `document.querySelector('.inspector-dock')?.getAttribute('data-sheet') === 'full'`,
      "Sheet at full"
    );
    const mineralGapOk = await cdp.eval(`(() => {
      const grid = document.querySelector('.mineral-grid');
      const box = grid?.closest('.panel-box')?.getBoundingClientRect();
      const labels = [...document.querySelectorAll('.mineral-row > span:first-child')];
      const tracks = [...document.querySelectorAll('.mineral-row .bar-track')];
      const stocks = [...document.querySelectorAll('.mineral-row .mineral-stock')];
      const rates = [...document.querySelectorAll('.mineral-row .mineral-rate')];
      return Boolean(box) &&
        labels.length === 3 &&
        stocks.length === 3 &&
        rates.length === 3 &&
        rates.every((r) => /\\+\\d+\\/yr/.test(r.textContent)) &&
        labels.every((l, i) =>
          l.getBoundingClientRect().right < tracks[i].getBoundingClientRect().left &&
          tracks[i].getBoundingClientRect().right < stocks[i].getBoundingClientRect().left &&
          stocks[i].getBoundingClientRect().right < rates[i].getBoundingClientRect().left &&
          rates[i].getBoundingClientRect().right <= box.right + 1
        );
    })()`);
    assert(mineralGapOk, "Expected clean non-overlapping 4-column mineral stock, +rate/yr, and conc layout");

    // Verify mobile-only x10 build queue toggle works for Factories and stays within sheet width
    await cdp.waitFor(
      `Boolean(document.getElementById("btn-queue-x10")) && getComputedStyle(document.getElementById("btn-queue-x10")).display !== "none"`,
      "Mobile x10 toggle visible in Planet sheet"
    );
    await cdp.click("#btn-queue-x10", "Toggle x10 ON on mobile");
    await cdp.waitFor(
      `document.querySelector('[data-add-q="Factory:1"]')?.textContent === "+10 Factories" && document.querySelector('[data-add-q="Factory:5"]')?.textContent === "+50 Factories"`,
      "Build queue labels switched to x10"
    );
    await cdp.click('[data-add-q="Factory:1"]', "Queue +10 Factories via mobile x10 toggle");
    await cdp.waitFor(
      `document.querySelector('.queue-item strong')?.textContent.includes("10x Manual Factory")`,
      "10x Manual Factory queued via mobile x10 toggle"
    );
    await cdp.click("#btn-queue-x10", "Toggle x10 OFF on mobile");
    await cdp.waitFor(
      `document.querySelector('[data-add-q="Factory:1"]')?.textContent === "+1 Factory"`,
      "Build queue labels restored after toggling x10 OFF"
    );

    await cdp.click('[data-mobile-nav="map"]', "Collapse sheet via Map button");
    await cdp.waitFor(
      `document.querySelector('.inspector-dock')?.getAttribute('data-sheet') === 'closed'`,
      "Sheet closed via Map nav"
    );

    // Fleet sheet Option A Orbital Cargo sliders + Plot Route mobile banner
    await cdp.click('[data-mobile-nav="fleet"]', "Open Fleet sheet");
    await cdp.waitFor(`Boolean(document.getElementById("btn-fleet-rendezvous"))`, "Fleet controls visible");
    const fleetTitles = [];
    for (let i = 0; i < 2; i++) {
      fleetTitles.push(await cdp.eval(`document.getElementById("mobile-sheet-title").textContent`));
      await cdp.click("#btn-sheet-next", "Step to the next fleet");
    }
    assert.notEqual(fleetTitles[0], fleetTitles[1], "› steps to another fleet");
    await cdp.click("#btn-sheet-picker", "Unfold the fleet list");
    await cdp.waitFor(`document.querySelectorAll("[data-pick-fleet]").length >= 2`, "Fleet list unfolded");
    const pickedMobCol = await cdp.eval(`(() => {
      const chips = [...document.querySelectorAll('[data-pick-fleet]')];
      const target = chips.find((c) => c.textContent.includes("Mayflower II"));
      if (!target) return false;
      target.click();
      return true;
    })()`);
    assert(pickedMobCol, "Expected Mayflower II chip on mobile Fleet sheet");
    await cdp.waitFor(
      `Boolean(document.getElementById("cargo-slider-col")) && Boolean(document.getElementById("btn-cargo-apply"))`,
      "Mobile Option A Orbital Cargo sliders rendered"
    );
    const mobCargoOverflow = await cdp.eval(`(() => {
      const p = document.getElementById("orbital-cargo-panel");
      return p ? p.scrollWidth - p.clientWidth : 999;
    })()`);
    assert(mobCargoOverflow <= 1, `Mobile Orbital Cargo overflow at 390px: ${mobCargoOverflow}`);
    await cdp.eval(`(() => {
      const sl = document.getElementById("cargo-slider-col");
      sl.value = "5";
      sl.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.waitFor(`!document.getElementById("btn-cargo-apply").disabled`, "Mobile Apply Cargo enabled");
    await cdp.click("#btn-cargo-apply", "Apply mobile cargo load");
    await cdp.waitFor(
      `document.getElementById("inspector-content").textContent.includes("500 col")`,
      "Mobile cargo transfer applied cleanly"
    );
    await cdp.click("#btn-plot-mode", "Activate Plot Route mode");
    await cdp.waitFor(
      `document.querySelector('.inspector-dock')?.getAttribute('data-sheet') === 'closed' && getComputedStyle(document.getElementById("mobile-plot-banner")).display === "flex"`,
      "Plot Route collapses sheet and shows mobile banner"
    );
    const tapWorldPt = await cdp.eval(`(() => {
      const c = document.getElementById("starmap-canvas").getBoundingClientRect();
      return { x: Math.round(c.left + c.width * 0.45), y: Math.round(c.top + c.height * 0.45) };
    })()`);
    await cdp.touchTap(tapWorldPt.x, tapWorldPt.y);
    await cdp.click("#btn-mobile-plot-done", "Finish mobile plot mode");
    await cdp.waitFor(
      `getComputedStyle(document.getElementById("mobile-plot-banner")).display === "none" && document.querySelector('.inspector-dock')?.getAttribute('data-sheet') === 'half' && document.querySelectorAll('[data-wp-del]').length >= 1`,
      "Waypoint plotted via touch and Plot banner dismissed"
    );

    // Verify Designer, Tech Tree, and Reports modals have zero horizontal overflow on 390px
    await cdp.click("#btn-mobile-menu", "Open Menu for Designer");
    await cdp.click("#btn-mob-designer", "Open Designer");
    await cdp.waitFor(
      `Boolean(document.getElementById("des-name")) && document.getElementById("des-stats-col")?.textContent.includes("Blueprint Preview")`,
      "Designer & preview loaded"
    );
    const designerMobileOk = await cdp.eval(`(() => {
      const body = document.getElementById("designer-body");
      const visPanels = [...body.querySelectorAll(":scope > .panel-box")].filter(
        (p) => getComputedStyle(p).display !== "none"
      );
      return {
        tabsCount: body.querySelectorAll("[data-des-mob-tab]").length,
        overflow: body.scrollWidth - body.clientWidth,
        panelHeights: visPanels.map((p) => p.getBoundingClientRect().height),
      };
    })()`);
    assert.equal(designerMobileOk.tabsCount, 3, `Expected 3 Designer mobile tabs, got ${JSON.stringify(designerMobileOk)}`);
    assert(designerMobileOk.overflow <= 1, `Designer horizontal overflow: ${JSON.stringify(designerMobileOk)}`);
    await checkTapTargets("390x844 Designer");
    assert(
      designerMobileOk.panelHeights.length === 1 && designerMobileOk.panelHeights[0] >= 180,
      `Designer active tab panel crushed: ${JSON.stringify(designerMobileOk)}`
    );
    for (const tab of ["blueprints", "preview", "editor"]) {
      await cdp.click(`[data-des-mob-tab="${tab}"]`, `Designer mobile tab ${tab}`);
      const tabOk = await cdp.eval(`(() => {
        const body = document.getElementById("designer-body");
        const active = body.querySelector(':scope > .panel-box.des-mob-active');
        const footer = document.getElementById("des-mobile-footer");
        const footerHidden = !footer || getComputedStyle(footer).display === "none";
        const footerBottom = footer ? footer.getBoundingClientRect().bottom : 0;
        return {
          overflow: body.scrollWidth - body.clientWidth,
          h: active ? active.getBoundingClientRect().height : 0,
          footerHidden,
          footerBottom,
          innerH: window.innerHeight,
        };
      })()`);
      assert(tabOk.overflow <= 1 && tabOk.h >= 180, `Designer mobile tab ${tab} broken: ${JSON.stringify(tabOk)}`);
      if (tab !== "editor") {
        assert(tabOk.footerHidden, `Designer save bar belongs to the Configure tab, not ${tab}: ${JSON.stringify(tabOk)}`);
      } else {
        assert(!tabOk.footerHidden && tabOk.footerBottom <= tabOk.innerH + 1, `Designer mobile footer off-screen on ${tab}: ${JSON.stringify(tabOk)}`);
      }
    }
    await cdp.click('[data-close="modal-designer"]', "Close Designer");

    await cdp.click("#btn-mobile-menu", "Open Menu for Tech Tree");
    await cdp.click("#btn-mob-tech-tree", "Open Tech Tree");
    await cdp.waitFor(`document.querySelectorAll("#tech-modal-body .tech-card").length >= 6`, "Tech cards loaded");
    const techOverflow = await cdp.eval(`(() => {
      const b = document.getElementById("tech-modal-body");
      return b.scrollWidth - b.clientWidth;
    })()`);
    assert(techOverflow <= 1, `Tech Tree horizontal overflow: ${techOverflow}`);
    await cdp.click('[data-close="modal-tech"]', "Close Tech Tree");

    await cdp.click("#btn-mobile-menu", "Open Menu for Scores & Graphs");
    await cdp.click("#btn-mob-scores", "Open Scores & Graphs");
    await cdp.waitFor(`Boolean(document.getElementById("victory-chart-svg"))`, "Scores & Graphs SVG chart loaded on mobile");
    const scoresOverflow = await cdp.eval(`(() => {
      const b = document.getElementById("victory-modal-body");
      return b.scrollWidth - b.clientWidth;
    })()`);
    assert(scoresOverflow <= 1, `Scores/Victory modal overflowed horizontally on mobile: ${scoresOverflow}`);
    await cdp.click('[data-close="modal-victory"]', "Close Scores & Graphs");

    // Verify Custom Race Wizard fits 390px mobile modal cleanly with zero horizontal overflow
    await cdp.click("#btn-mobile-menu", "Open Menu for Games/Race Wizard");
    await cdp.click("#btn-mob-games", "Open Games & Race Wizard on mobile");
    await cdp.waitFor(
      `!document.getElementById("modal-games").classList.contains("hidden") && Boolean(document.getElementById("rw-ap-badge"))`,
      "Race Wizard rendered in mobile modal"
    );
    const rwMobCheck = await cdp.eval(`(() => {
      const b = document.querySelector("#modal-games .modal-body");
      const activeTab = document.querySelector(".rw-tab.active");
      const yr = document.getElementById("hud-year")?.getBoundingClientRect();
      return {
        overflow: b.scrollWidth - b.clientWidth,
        tabBg: activeTab ? getComputedStyle(activeTab).backgroundColor : "",
        yrWidth: yr?.width || 0,
      };
    })()`);
    assert(rwMobCheck.overflow <= 1, `Mobile Race Wizard horizontal overflow: ${rwMobCheck.overflow}`);
    assert(rwMobCheck.yrWidth > 0, `Mobile #hud-year should be visible (width=${rwMobCheck.yrWidth})`);
    assert(rwMobCheck.tabBg && !rwMobCheck.tabBg.includes("255, 255, 255"), `Race Wizard active tab should not render white: ${rwMobCheck.tabBg}`);
    await cdp.click('[data-close="modal-games"]', "Close Games modal");

    // 2. 375x667 iPhone SE check
    await setMobileViewport(cdp, 375, 667);
    const seMetrics = await cdp.eval(`(() => {
      const tb = document.querySelector(".map-toolbar").getBoundingClientRect();
      const zg = document.querySelector(".map-zoom-group").getBoundingClientRect();
      const ov = document.getElementById("map-overlay-mode").getBoundingClientRect();
      return {
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        ovRight: ov.right,
        zgTop: zg.top,
        tbBottom: tb.bottom,
      };
    })()`);
    assert.equal(seMetrics.overflow, 0, `SE horizontal overflow: ${JSON.stringify(seMetrics)}`);
    assert(seMetrics.ovRight <= 375, `View overlay clipped at 375px: ${JSON.stringify(seMetrics)}`);
    assert(seMetrics.zgTop >= seMetrics.tbBottom, `Zoom pill overlaps toolbar at 375px: ${JSON.stringify(seMetrics)}`);
    await checkHudBarNoOverlap("375x667 map");
    await cdp.click('[data-mobile-nav="fleet"]', "Open Fleet sheet at 375px");
    await cdp.waitFor(`Boolean(document.getElementById("orbital-cargo-panel"))`, "375px Orbital Cargo visible");
    const seCargoOverflow = await cdp.eval(`(() => {
      const p = document.getElementById("orbital-cargo-panel");
      const ic = document.getElementById("inspector-content");
      return {
        panelOverflow: p ? p.scrollWidth - p.clientWidth : 999,
        dockOverflow: ic ? ic.scrollWidth - ic.clientWidth : 999,
      };
    })()`);
    assert(
      seCargoOverflow.panelOverflow <= 1 && seCargoOverflow.dockOverflow <= 1,
      `375px Orbital Cargo overflow: ${JSON.stringify(seCargoOverflow)}`
    );
    await cdp.click('[data-mobile-nav="map"]', "Close 375px Fleet sheet");

    // 3. 844x390 Landscape check (side-docked sheet, bottom-left zoom pill, compact 2-col VCR)
    await setMobileViewport(cdp, 932, 430);
    const bigLand = await cdp.eval(`({
      nav: getComputedStyle(document.getElementById("mobile-bottom-nav")).display,
      overflow: document.documentElement.scrollWidth - window.innerWidth,
    })`);
    assert(bigLand.nav !== "none" && bigLand.overflow === 0, `A large phone held sideways keeps the phone layout: ${JSON.stringify(bigLand)}`);
    await checkTapTargets("932x430 map");
    // Turning the phone refits the map, so pressing Fit changes nothing
    const mapPixels = `document.getElementById("starmap-canvas").toDataURL()`;
    await new Promise((res) => setTimeout(res, 300));
    const turnedMap = await cdp.eval(mapPixels);
    await cdp.click("#btn-zoom-fit", "Fit after turning the phone");
    await new Promise((res) => setTimeout(res, 300));
    assert(turnedMap === (await cdp.eval(mapPixels)), "Turning the phone must leave the whole galaxy in view");

    // Every dialog, on a small phone and sideways: fits, can be closed, readable text, full-size controls
    const dialogs = [
      ["btn-mobile-menu", "modal-mobile-menu", []],
      ["btn-mob-games", "modal-games", ['[data-games-tab="new"]', '[data-games-tab="public"]']],
      ["btn-mob-tech-tree", "modal-tech", []],
      ["btn-mob-reports", "modal-reports", ['[data-rep-tab="surveyed"]', '[data-rep-tab="fleets"]', '[data-rep-tab="mines"]']],
      ["btn-mob-designer", "modal-designer", ['[data-des-mob-tab="blueprints"]', '[data-des-mob-tab="preview"]']],
      ["btn-jump-picker", "modal-jump", []],
      ["btn-mob-scores", "modal-victory", ['[data-vic-tab="scoreboard"]']],
      ["btn-timeline-toggle", "modal-timeline", []],
      ["btn-mob-account", "modal-account", []],
      ["btn-mob-arena", "modal-arena", []],
      ["btn-mob-vcr", "modal-vcr", []],
    ];
    const dialogProblems = (id) => `(() => {
      const card = document.querySelector("#${id} .modal-card");
      const box = card.getBoundingClientRect();
      const bad = [];
      const shown = (el) => { const r = el.getBoundingClientRect(); return r.width > 1 && r.height > 1 && getComputedStyle(el).visibility !== "hidden" ? r : null; };
      const name = (el) => el.id || el.textContent.trim().slice(0, 24) || String(el.className);
      if (box.left < -1 || box.right > innerWidth + 1 || box.bottom > innerHeight + 1) bad.push("card off screen");
      const x = card.querySelector("[data-close]").getBoundingClientRect();
      if (x.top < 0 || x.right > innerWidth || x.bottom > innerHeight) bad.push("close button off screen");
      const scrolls = (el) => { for (let p = el.parentElement; p && p !== card; p = p.parentElement) if (/auto|scroll/.test(getComputedStyle(p).overflowX) && p.scrollWidth > p.clientWidth + 1) return true; return false; };
      for (const el of card.querySelectorAll("*")) {
        const r = shown(el);
        if (!r) continue;
        if (r.right > box.right + 1 && !scrolls(el)) bad.push("sticks out: " + name(el));
        const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
        const drawn = el.ownerSVGElement ? el.ownerSVGElement.getBoundingClientRect().width / (el.ownerSVGElement.viewBox.baseVal.width || 1) : 1;
        const px = parseFloat(getComputedStyle(el).fontSize) * drawn;
        if (own && !el.closest("option") && px < 11.9) bad.push("text " + px.toFixed(1) + "px: " + name(el));
        if (!el.matches("button, select, input, summary")) continue;
        if (!el.matches("[data-close]") && !scrolls(el) && r.right > x.left + 1 && r.left < x.right - 1 && r.bottom > x.top + 1 && r.top < x.bottom - 1) bad.push("under the close button: " + name(el));
        const target = el.matches("[type=checkbox], [type=radio]") ? el.closest("label, td, th") || el : el;
        const t = target.getBoundingClientRect();
        if (Math.min(t.width, t.height) < 43.5) bad.push("small " + Math.round(t.width) + "x" + Math.round(t.height) + ": " + name(el));
      }
      return [...new Set(bad)].slice(0, 12);
    })()`;
    for (const [w, h] of [[360, 640], [844, 390]]) {
      await setMobileViewport(cdp, w, h);
      for (const [opener, id, tabs] of dialogs) {
        await cdp.eval(`document.getElementById("${opener}").click()`);
        await cdp.waitFor(
          `!document.getElementById("${id}").classList.contains("hidden") && document.querySelector("#${id} .modal-body").textContent.trim().length > 20 && !/^Loading/.test(document.querySelector("#${id} .modal-body").textContent.trim()) && document.getAnimations().length === 0`,
          `${id} open at ${w}x${h}`
        );
        assert.deepEqual(await cdp.eval(dialogProblems(id)), [], `${id} at ${w}x${h}`);
        for (const tab of tabs) {
          await cdp.eval(`document.querySelector('#${id} ${tab}').click()`);
          assert.deepEqual(await cdp.eval(dialogProblems(id)), [], `${id} ${tab} at ${w}x${h}`);
        }
        await cdp.eval(`document.querySelector('[data-close="${id}"]').click()`);
      }
    }

    // Sideways, a report is mostly its table, and ticking a fleet does not move the rows
    await setMobileViewport(cdp, 844, 390);
    await cdp.eval(`document.getElementById("btn-mob-reports").click()`);
    await cdp.eval(`(() => { const s = document.querySelector(".reports-tab-select"); s.value = "fleets"; s.dispatchEvent(new Event("change", { bubbles: true })); })()`);
    const fleetRows = `(() => {
      const wrap = document.querySelector("#modal-reports .report-table-wrap").getBoundingClientRect();
      const row = document.querySelector("#modal-reports tbody tr").getBoundingClientRect();
      const bar = document.querySelector(".fleet-report-bulk-bar").getBoundingClientRect();
      return { share: (Math.min(wrap.bottom, innerHeight) - row.top) / innerHeight, rowTop: row.top, bar: bar.height, barBottom: bar.bottom };
    })()`;
    const untickedRows = await cdp.eval(fleetRows);
    assert(untickedRows.share > 0.65 && untickedRows.bar === 0, `Fleet rows get most of a sideways screen: ${JSON.stringify(untickedRows)}`);
    await cdp.eval(`document.querySelector("[data-rep-fleet-select]").click()`);
    const tickedRows = await cdp.eval(fleetRows);
    assert(
      tickedRows.rowTop === untickedRows.rowTop && tickedRows.bar >= 44 && tickedRows.barBottom <= 390,
      `Buttons for ticked fleets appear below the table: ${JSON.stringify(tickedRows)}`
    );
    await cdp.eval(`document.getElementById("rep-fleets-clear-sel").click()`);
    await cdp.eval(`document.querySelector('[data-close="modal-reports"]').click()`);

    // Sideways, the map's own buttons sit in the gap of the top bar
    for (const [w, h] of [[844, 390], [667, 375]]) {
      await setMobileViewport(cdp, w, h);
      await new Promise((res) => setTimeout(res, 200));
      const gap = await cdp.eval(`(() => {
        const box = (id) => document.getElementById(id).getBoundingClientRect().toJSON();
        const hud = document.querySelector(".hud-bar").getBoundingClientRect();
        const left = Math.max(...[...document.querySelectorAll(".hud-left > *")].map((e) => e.getBoundingClientRect().right));
        const right = Math.min(...[...document.querySelectorAll(".hud-right > :not(#btn-end-turn)")].map((e) => e.getBoundingClientRect()).filter((r) => r.width > 0).map((r) => r.left));
        return { left, right, hud: hud.bottom, find: box("btn-jump-picker"), tools: box("btn-map-tools") };
      })()`);
      assert(
        gap.find.left >= gap.left && gap.tools.right <= gap.right && gap.tools.bottom <= gap.hud,
        `Find and Tools fit between the year and the alerts at ${w}x${h}: ${JSON.stringify(gap)}`
      );
      await checkTapTargets(`${w}x${h} map`);
    }

    // Map text and icon sizes, and the panel that holds them, on every shape of phone
    const canvasPixels = `document.getElementById("starmap-canvas").toDataURL()`;
    for (const [w, h] of [[360, 640], [390, 844], [667, 375], [844, 390]]) {
      await setMobileViewport(cdp, w, h);
      await new Promise((res) => setTimeout(res, 200));
      await cdp.click("#btn-map-tools", "Open map tools for sizes");
      await cdp.click("#btn-map-layers", "Open Layers for sizes");
      const panel = await cdp.eval(`(() => {
        const r = document.getElementById("map-layers-popover").getBoundingClientRect();
        const nav = document.getElementById("mobile-bottom-nav").getBoundingClientRect();
        const inNav = r.right > nav.left && r.left < nav.right && r.bottom > nav.top && r.top < nav.bottom;
        return r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight && !inNav;
      })()`);
      assert(panel, `Layers panel fits the screen at ${w}x${h}`);
      await checkTapTargets(`${w}x${h} Layers panel`);
      await cdp.click("#btn-map-tools", "Close map tools after sizes");
    }
    const normalSizes = await cdp.eval(canvasPixels);
    for (const kind of ["text", "icons"]) {
      await cdp.eval(`document.querySelector('[data-map-size-group="${kind}"] [data-size="small"]').click()`);
    }
    assert.deepEqual(
      await cdp.eval(`[localStorage.getItem("stars_map_text_size"), localStorage.getItem("stars_map_icon_size"), document.querySelector('[data-map-size-cycle="icons"]').textContent]`),
      ["small", "small", "Map icons: Small"],
      "Map sizes are remembered and shown in the menu"
    );
    assert((await cdp.eval(canvasPixels)) !== normalSizes, "Small text and icons change the map");
    for (const kind of ["text", "icons"]) {
      await cdp.eval(`document.querySelector('[data-map-size-group="${kind}"] [data-size="normal"]').click()`);
    }

    // Full-screen map: all of the screen, bars back while a sheet is open, and out again
    await cdp.click("#btn-map-full", "Full-screen map");
    const mapHeight = `Math.round(document.getElementById("starmap-canvas").getBoundingClientRect().height)`;
    assert.equal(await cdp.eval(mapHeight), 390, "Full-screen map fills the phone");
    await cdp.eval(`document.querySelector('[data-mobile-nav="planet"]').click()`);
    assert(
      await cdp.eval(`document.getElementById("mobile-bottom-nav").getBoundingClientRect().height > 0 && document.getElementById("btn-end-turn").getBoundingClientRect().height > 0`),
      "The bars are there while a sheet is open"
    );
    await cdp.click('[data-mobile-nav="map"]', "Back to the full-screen map");
    assert.equal(await cdp.eval(mapHeight), 390, "Closing the sheet returns to the full-screen map");
    await cdp.click("#btn-map-full", "Leave the full-screen map");
    assert((await cdp.eval(mapHeight)) < 390, "The bars return");
    await cdp.click('[data-mobile-nav="planet"]', "Open Planet sheet in landscape");
    await cdp.waitFor(
      `document.querySelector('.inspector-dock')?.getAttribute('data-sheet') === 'half'`,
      "Landscape sheet open"
    );
    const landMetrics = await cdp.eval(`(() => {
      const dock = document.querySelector(".inspector-dock").getBoundingClientRect();
      const tb = document.querySelector(".map-toolbar").getBoundingClientRect();
      const pill = document.querySelector(".sheet-pill");
      const nav = document.getElementById("mobile-bottom-nav").getBoundingClientRect();
      return {
        overflow: document.documentElement.scrollWidth - window.innerWidth,
        dockLeft: dock.left,
        dockWidth: dock.width,
        tbRight: tb.right,
        pillDisplay: pill ? getComputedStyle(pill).display : "none",
        navRight: nav.right,
      };
    })()`);
    assert.equal(landMetrics.overflow, 0, `Landscape overflow: ${JSON.stringify(landMetrics)}`);
    assert(landMetrics.dockLeft >= 400 && landMetrics.navRight <= 80, `Landscape side-sheet / zoom layout invalid: ${JSON.stringify(landMetrics)}`);
    assert(landMetrics.tbRight <= landMetrics.dockLeft + 2, `Landscape toolbar overlapped drawer: ${JSON.stringify(landMetrics)}`);
    assert.equal(landMetrics.pillDisplay, "none", `Landscape drawer pill should be hidden: ${JSON.stringify(landMetrics)}`);
    await checkTapTargets("844x390 Planet drawer");
    const landX10Disp = await cdp.eval(`getComputedStyle(document.getElementById("btn-queue-x10")).display`);
    assert.notEqual(landX10Disp, "none", "Mobile x10 toggle should also appear in landscape mobile drawer");

    // Sideways the top bar steps aside for a panel, and an expanded panel takes the left bar's place too
    const onTop = (id) => `(() => {
      const el = document.getElementById("${id}");
      const r = el.getBoundingClientRect();
      return r.width > 0 && el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    })()`;
    const barsShown = async () => [await cdp.eval(onTop("hud-year")), await cdp.eval(onTop("btn-end-turn"))];
    assert.deepEqual(await barsShown(), [false, true], "A panel beside the map hides the top bar and keeps the left bar");
    await cdp.eval(`document.getElementById("inspector-scroll").scrollTop = 200`);
    await cdp.click("#btn-sheet-expand", "Expand Planet sideways");
    await cdp.waitFor(`document.querySelector(".inspector-dock").getAnimations().length === 0`, "Expanded panel has settled");
    const wide = await cdp.eval(`(() => {
      const scroll = document.getElementById("inspector-scroll");
      const [first, queue] = [document.querySelector("#inspector-content > .panel-box"), document.querySelector("#inspector-content > .second-col")].map((el) => el.getBoundingClientRect());
      return { dock: document.querySelector(".inspector-dock").getBoundingClientRect().toJSON(), beside: queue.left >= first.right && Math.abs(queue.top - first.top) < 2, over: scroll.scrollWidth - scroll.clientWidth, h: scroll.clientHeight };
    })()`);
    assert.deepEqual(await barsShown(), [false, false], "An expanded panel hides both bars");
    assert(wide.dock.width === 844 && wide.dock.height === 390 && wide.beside && wide.over <= 0 && wide.h >= 330, `Expanded panel: whole screen, two columns: ${JSON.stringify(wide)}`);
    await checkTapTargets("844x390 expanded Planet");
    await cdp.click("#btn-sheet-close", "Back to the map from an expanded panel");
    assert.deepEqual(await barsShown(), [true, true], "Closing the panel brings both bars back");

    // Another subject opens at its top
    await cdp.eval(`document.querySelector('[data-mobile-nav="planet"]').click(); document.getElementById("inspector-scroll").scrollTop = 200; document.querySelector('[data-mobile-nav="fleet"]').click()`);
    assert.equal(await cdp.eval(`document.getElementById("inspector-scroll").scrollTop`), 0, "Fleet opens at its top after reading down in Planet");
    await cdp.eval(`document.querySelector('[data-mobile-nav="map"]').click()`);

    // Panels push the map aside only while they are open, but a view the player chose stays
    for (const [w, h] of [[390, 844], [844, 390]]) {
      await setMobileViewport(cdp, w, h);
      await new Promise((res) => setTimeout(res, 300));
      await cdp.eval(`document.getElementById("btn-zoom-fit").click()`);
      const fitted = await cdp.eval(canvasPixels);
      const visit = (during) => `document.querySelector('[data-mobile-nav="planet"]').click(); ${during} document.querySelector('[data-mobile-nav="map"]').click()`;
      await cdp.eval(visit(`document.getElementById("btn-sheet-expand").click();`));
      assert((await cdp.eval(canvasPixels)) === fitted, `Closing a panel puts the map back at ${w}x${h}`);
      await cdp.eval(visit(`document.getElementById("starmap-canvas").dispatchEvent(new WheelEvent("wheel", { deltaY: -300, clientX: 150, clientY: 150, bubbles: true, cancelable: true }));`));
      assert((await cdp.eval(canvasPixels)) !== fitted, `Closing a panel keeps a view the player zoomed to at ${w}x${h}`);
      await cdp.eval(`document.getElementById("btn-zoom-fit").click()`);
    }

    // Launch M1 Tactical Siege -> End Turn -> verify landscape VCR modal fits cleanly
    await cdp.click("#btn-mobile-menu", "Menu for Siege");
    await cdp.click("#btn-mob-games", "Games for Siege");
    await cdp.click('[data-launch-scen="m1_tactical_siege"]', "Launch Siege");
    await cdp.waitFor(`document.getElementById("hud-year").textContent === "2435"`, "Siege Yr 2435 loaded");
    await cdp.click("#btn-end-turn", "Advance turn for Battle VCR");
    await cdp.waitFor(`document.getElementById("hud-year").textContent === "2436"`, "Year 2436 reached", 12000);
    await cdp.click("#btn-mobile-menu", "Menu for VCR");
    await cdp.click("#btn-mob-vcr", "Open VCR in landscape");
    await cdp.waitFor(`Boolean(document.getElementById("vcr-play"))`, "VCR controls rendered");
    const vcrLand = await cdp.eval(`(() => {
      const c = document.getElementById("vcr-canvas").getBoundingClientRect();
      const play = document.getElementById("vcr-play").getBoundingClientRect();
      const slider = document.getElementById("vcr-scrubber").getBoundingClientRect();
      return { cw: c.width, boardBottom: c.bottom, playBottom: play.bottom, sliderBottom: slider.bottom, winH: window.innerHeight };
    })()`);
    assert(
      vcrLand.cw >= 330 && vcrLand.boardBottom <= vcrLand.winH && vcrLand.playBottom <= vcrLand.winH && vcrLand.sliderBottom <= vcrLand.winH,
      `Landscape battle board fills the height with its controls on screen: ${JSON.stringify(vcrLand)}`
    );
    await cdp.click('[data-close="modal-vcr"]', "Close VCR modal");

    // 4. Custom Game / Multiplayer modal across 390x844, 375x667, and 844x390 + Solo 2v2 launch
    await setMobileViewport(cdp, 390, 844);
    await cdp.click("#btn-mobile-menu", "Open Menu for Custom Game");
    await cdp.click("#btn-mob-games", "Open Games modal for Custom Game");
    await cdp.waitFor(`!document.getElementById("modal-games").classList.contains("hidden") && Boolean(document.querySelector('[data-games-tab="new"]'))`, "Games modal opened for Custom Game");
    await cdp.click('[data-games-tab="new"]', "Switch to New Sector tab");
    await cdp.waitFor(`Boolean(document.getElementById("btn-create-mp-lobby")) && document.getElementById("btn-create-mp-lobby").getBoundingClientRect().width > 0`, "New Sector tab visible");
    const mobGamesCheck = await cdp.eval(`(() => {
      const body = document.querySelector("#modal-games .modal-body");
      const br = body.getBoundingClientRect();
      const btn = document.getElementById("btn-create-mp-lobby").getBoundingClientRect();
      return {
        hasHumansInput: Boolean(document.getElementById("new-mp-humans")),
        btnRightOk: btn.right <= br.right + 1,
        btnWidth: btn.width,
        docOverflow: document.documentElement.scrollWidth - window.innerWidth,
        bodyOverflow: body.scrollWidth - body.clientWidth,
      };
    })()`);
    assert.equal(mobGamesCheck.hasHumansInput, false, "Mobile #new-mp-humans must be removed");
    assert(mobGamesCheck.btnRightOk && mobGamesCheck.btnWidth > 0 && mobGamesCheck.bodyOverflow <= 1 && mobGamesCheck.docOverflow === 0, `Mobile Games Custom Game button layout issue: ${JSON.stringify(mobGamesCheck)}`);

    await cdp.eval(`(() => {
      document.getElementById("new-game-name").value = "Mobile 2v2";
      document.getElementById("new-game-planets").value = "24";
      document.getElementById("new-game-empires").value = "4";
    })()`);
    await cdp.click("#btn-create-mp-lobby", "Open Custom Game modal on mobile");
    await cdp.waitFor(
      `!document.getElementById("modal-lobby").classList.contains("hidden") && document.getElementById("lobby-invite-row").classList.contains("hidden") && document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 4`,
      "Mobile 4-seat Custom Game modal opened"
    );

    const checkMobileLobbyLayout = async (label) => {
      const m = await cdp.eval(`(() => {
        const body = document.querySelector("#modal-lobby .modal-body");
        const br = body.getBoundingClientRect();
        const bad = [];
        for (const el of document.querySelectorAll("#lobby-seats-list select, #lobby-seats-list button, #lobby-invite-row code, #lobby-invite-row button, #lobby-map-editor input, #lobby-map-editor select, .lobby-footer-actions button")) {
          if (el.offsetParent === null) continue;
          const r = el.getBoundingClientRect();
          if (r.right > br.right + 1 || r.left < br.left - 1 || r.width <= 0) {
            bad.push({ tag: el.tagName, id: el.id, cls: el.className, txt: (el.textContent || "").slice(0, 20), l: Math.round(r.left), r: Math.round(r.right), bl: Math.round(br.left), br: Math.round(br.right) });
          }
        }
        return {
          docOverflow: document.documentElement.scrollWidth - window.innerWidth,
          bodyOverflow: body.scrollWidth - body.clientWidth,
          bad,
        };
      })()`);
      assert.equal(m.docOverflow, 0, `${label} document horizontal overflow: ${JSON.stringify(m)}`);
      assert(m.bodyOverflow <= 1, `${label} #modal-lobby .modal-body overflow: ${JSON.stringify(m)}`);
      assert.equal(m.bad.length, 0, `${label} clipped controls: ${JSON.stringify(m.bad)}`);
    };

    // Map editor starts collapsed on narrow mobile viewports with summary visible
    const mobMapInit = await cdp.eval(`({
      summary: document.getElementById("lobby-map-summary").textContent,
      editorHidden: document.getElementById("lobby-map-editor").classList.contains("hidden"),
      toggleTxt: document.getElementById("btn-lobby-toggle-map").textContent.trim(),
    })`);
    assert(mobMapInit.summary.includes("24 planets"), `Expected mobile map summary, got ${JSON.stringify(mobMapInit)}`);
    assert.equal(mobMapInit.editorHidden, true, "Mobile map editor should start collapsed");
    assert.equal(mobMapInit.toggleTxt, "Edit Map", "Mobile toggle button should say Edit Map");

    const setMobSelect = async (selector, value, waitExpr, label) => {
      await cdp.eval(`(() => {
        const sel = document.querySelector(${JSON.stringify(selector)});
        sel.value = ${JSON.stringify(value)};
        sel.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
      await cdp.waitFor(waitExpr, label);
    };

    await setMobSelect('#lobby-seats-list [data-seat-team="2"]', "1", `document.querySelector('#lobby-seats-list [data-seat-team="2"]')?.value === "1"`, "Mobile AI#2 Team 1");
    await setMobSelect('#lobby-seats-list [data-seat-ai-race="2"]', "He", `document.querySelector('#lobby-seats-list [data-seat-ai-race="2"]')?.value === "He"`, "Mobile AI#2 race He");
    await setMobSelect('#lobby-seats-list [data-seat-diff="2"]', "FrigateRush", `document.querySelector('#lobby-seats-list [data-seat-diff="2"]')?.value === "FrigateRush"`, "Mobile AI#2 FrigateRush");
    await setMobSelect('#lobby-seats-list [data-seat-team="3"]', "2", `document.querySelector('#lobby-seats-list [data-seat-team="3"]')?.value === "2"`, "Mobile AI#3 Team 2");
    await setMobSelect('#lobby-seats-list [data-seat-diff="3"]', "PacketSpam", `document.querySelector('#lobby-seats-list [data-seat-diff="3"]')?.value === "PacketSpam" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.value === "Pp" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.disabled === true`, "Mobile AI#3 PacketSpam locks Pp");
    await setMobSelect('#lobby-seats-list [data-seat-team="4"]', "2", `document.querySelector('#lobby-seats-list [data-seat-team="4"]')?.value === "2"`, "Mobile AI#4 Team 2");
    await setMobSelect('#lobby-seats-list [data-seat-diff="4"]', "MineWall", `document.querySelector('#lobby-seats-list [data-seat-diff="4"]')?.value === "MineWall" && document.querySelector('#lobby-seats-list [data-seat-ai-race="4"]')?.value === "Sd" && document.querySelector('#lobby-seats-list [data-seat-ai-race="4"]')?.disabled === true`, "Mobile AI#4 MineWall locks Sd");

    const mobTeamsTxt = await cdp.eval(`document.getElementById("lobby-teams-summary").textContent`);
    assert(mobTeamsTxt.includes("Teams (2):"), `Expected Teams (2): on mobile, got ${mobTeamsTxt}`);
    await checkMobileLobbyLayout("390x844 Custom 2v2");
    await cdp.screenshot(screenshotDir, "01_mobile_390_custom_2v2.png");

    await cdp.click("#btn-lobby-add-human", "Add human seat on mobile");
    await cdp.waitFor(
      `document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 5 && !document.getElementById("lobby-invite-row").classList.contains("hidden")`,
      "Mobile invite code bar shown for 2-human lobby"
    );
    await checkMobileLobbyLayout("390x844 MP 2-human");
    await cdp.screenshot(screenshotDir, "02_mobile_390_mp_2h.png");

    await cdp.click('#lobby-seats-list [data-seat-remove="5"]', "Remove extra human seat on mobile");
    await cdp.waitFor(
      `document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 4 && document.getElementById("lobby-invite-row").classList.contains("hidden")`,
      "Mobile returned to 1-human solo setup"
    );

    await setMobileViewport(cdp, 375, 667);
    await checkMobileLobbyLayout("375x667 Custom 2v2");
    await cdp.screenshot(screenshotDir, "03_mobile_375_custom_2v2.png");

    await setMobileViewport(cdp, 844, 390);
    await checkMobileLobbyLayout("844x390 Landscape Custom 2v2");
    await cdp.screenshot(screenshotDir, "04_mobile_844_landscape_custom.png");

    await setMobileViewport(cdp, 390, 844);
    await cdp.click("#btn-lobby-toggle-map", "Expand mobile map editor");
    await cdp.waitFor(`!document.getElementById("lobby-map-editor").classList.contains("hidden")`, "Mobile map editor expanded");
    await cdp.eval(`(() => {
      const sz = document.getElementById("lobby-cfg-size");
      sz.value = "medium";
      sz.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(`document.getElementById("lobby-map-summary").textContent.includes("Medium (1200×1200 ly)")`, "Mobile map size updated to Medium");
    await cdp.eval(`(() => {
      const pl = document.getElementById("lobby-cfg-planets");
      pl.value = "26";
      pl.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(`document.getElementById("lobby-map-summary").textContent.includes("26 planets")`, "Mobile planets updated to 26");
    await checkMobileLobbyLayout("390x844 Custom 2v2 Map Open");
    await setMobileViewport(cdp, 375, 667);
    await checkMobileLobbyLayout("375x667 Custom 2v2 Map Open");
    await setMobileViewport(cdp, 844, 390);
    await checkMobileLobbyLayout("844x390 Landscape Map Open");
    await setMobileViewport(cdp, 390, 844);
    await cdp.screenshot(screenshotDir, "06_mobile_390_map_editor.png");

    // Edit race inside mobile lobby without clicking Save & Close, then start directly
    await cdp.click("#btn-lobby-toggle-race", "Open race wizard on mobile");
    await cdp.waitFor(`!document.getElementById("lobby-race-wizard-box").classList.contains("hidden")`, "Mobile race wizard expanded");
    await cdp.eval(`(() => {
      const rname = document.getElementById("rw-race-name");
      rname.value = "Mob Unsaved HE";
      rname.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.click('[data-rw-tab="prt"]', "Mobile PRT tab");
    await cdp.waitFor(`Boolean(document.querySelector('input[name="rw-prt"][value="He"]'))`, "Mobile PRT radios visible");
    await cdp.eval(`(() => {
      const radio = document.querySelector('input[name="rw-prt"][value="He"]');
      radio.checked = true;
      radio.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.click("#btn-lobby-start", "Start Solo 2v2 on mobile without manual Save Race");
    await cdp.waitFor(
      `document.getElementById("modal-lobby").classList.contains("hidden") && document.getElementById("hud-game-name").textContent === "Mobile 2v2" && document.getElementById("hud-year").textContent === "2400"`,
      "Mobile Solo 2v2 started"
    );
    const mobStartedState = await cdp.eval(`(async () => {
      const tok = sessionStorage.getItem("stars_active_token_v1");
      const accs = JSON.parse(localStorage.getItem("stars_saved_accounts_v1") || "[]");
      const me = accs.find((a) => a.token === tok);
      const gid = Number(localStorage.getItem(me?.id != null ? "stars_last_game_id_u" + me.id : "stars_last_game_id"));
      const res = await fetch("/api/games/" + gid, { headers: tok ? { Authorization: "Bearer " + tok } : {} });
      return await res.json();
    })()`);
    assert.equal(mobStartedState?.view?.width, 1200, `Expected mobile width 1200, got ${mobStartedState?.view?.width}`);
    assert.equal(mobStartedState?.view?.planet_reports?.length, 26, `Expected mobile 26 planets, got ${mobStartedState?.view?.planet_reports?.length}`);
    assert.equal(mobStartedState?.view?.empire?.race?.prt, "He", `Expected mobile auto-saved race He, got ${JSON.stringify(mobStartedState?.view?.empire?.race)}`);
    assert.equal(mobStartedState?.view?.empire?.race?.name, "Mob Unsaved HE", `Expected mobile auto-saved race name, got ${JSON.stringify(mobStartedState?.view?.empire?.race)}`);
    const mobSoloHud = await cdp.eval(`({
      mpStatHidden: document.getElementById("hud-mp-status").classList.contains("hidden"),
      forceHidden: document.getElementById("btn-force-turn").classList.contains("hidden"),
      docOverflow: document.documentElement.scrollWidth - window.innerWidth,
    })`);
    assert.equal(mobSoloHud.mpStatHidden, true, "Mobile MP pill hidden in solo mode");
    assert.equal(mobSoloHud.forceHidden, true, "Mobile Force button hidden in solo mode");
    assert.equal(mobSoloHud.docOverflow, 0, `Mobile started solo overflow: ${JSON.stringify(mobSoloHud)}`);
    await cdp.click("#btn-end-turn", "Advance Mobile Solo 2v2 turn");
    await cdp.waitFor(`document.getElementById("hud-year").textContent === "2401"`, "Mobile Solo 2v2 advanced to 2401", 12000);
    await cdp.screenshot(screenshotDir, "05_mobile_390_started_solo_2v2.png");

    // Spectating: the list of things under the finger and the panels must not collide with the turn controls
    await cdp.click("#btn-games-modal", "Open Sectors & Saves");
    const soloToggle = `[...document.querySelectorAll("[data-toggle-spec-gid]")].find((b) => b.closest(".saved-game-row").textContent.includes("Mobile 2v2"))`;
    await cdp.waitFor(`${soloToggle}?.dataset.specNext === "0"`, "The started game is listed, and public as new games are");
    const soloGid = await cdp.eval(`Number(${soloToggle}.dataset.toggleSpecGid)`);
    await cdp.click('[data-games-tab="public"]', "Public games");
    await cdp.waitFor(`Boolean(document.querySelector('[data-pub-spectate="${soloGid}"]'))`, "Game listed as public");
    await cdp.click(`[data-pub-spectate="${soloGid}"]`, "Spectate it");
    await cdp.waitFor(
      `document.body.classList.contains("mobile-spectating") && document.body.classList.contains("mobile-replay-active") && !document.querySelector(".modal-backdrop:not(.hidden)")`,
      "Spectating with turn controls"
    );
    // The part of each control that something else covers, or that is off the screen
    const covered = (selector) => `[...document.querySelectorAll(${JSON.stringify(selector)})].filter((el) => {
      const r = el.getBoundingClientRect();
      if (r.width < 1 || getComputedStyle(el).visibility === "hidden") return false;
      return [[3, r.height / 2], [r.width - 3, r.height / 2], [r.width / 2, 3], [r.width / 2, r.height - 3]].some(([x, y]) => {
        const hit = document.elementFromPoint(r.left + x, r.top + y);
        // A disabled button lets the bar it stands on through
        return !(hit && (el.contains(hit) || hit.contains(el)));
      });
    }).map((el) => el.id || el.textContent.trim())`;
    for (const [w, h] of [[390, 844], [360, 560], [844, 390], [667, 342]]) {
      const at = `spectating at ${w}x${h}`;
      await setMobileViewport(cdp, w, h);
      await new Promise((res) => setTimeout(res, 300));
      await checkHudBarNoOverlap(at);
      await checkTapTargets(at);
      assert.deepEqual(await cdp.eval(covered(".replay-bar button, .replay-bar input, .mobile-spectator-bar select")), [], `Turn controls are clear, ${at}`);

      // Fleets start in orbit of their homeworld, so tapping it must ask which one was meant
      await cdp.eval(`document.querySelector('[data-mobile-nav="planet"]').click()`);
      await cdp.eval(`document.querySelector('[data-mobile-nav="map"]').click(); document.getElementById("btn-zoom-fit").click()`);
      let asked = false;
      const spots = await cdp.eval(`(() => {
        const r = document.getElementById("starmap-canvas").getBoundingClientRect();
        const out = [];
        for (let y = r.top + 12; y < r.bottom; y += 24) for (let x = r.left + 12; x < r.right; x += 24)
          if (document.elementFromPoint(x, y)?.id === "starmap-canvas") out.push([x, y]);
        return out;
      })()`);
      for (const [x, y] of spots) {
        await cdp.touchTap(x, y);
        asked = await cdp.eval(`(() => {
          if (!document.getElementById("map-chooser").classList.contains("hidden") && document.querySelector("#map-chooser-list .map-choice-ship")) return true;
          document.querySelector('[data-mobile-nav="map"]').click();
          return false;
        })()`);
        if (asked) break;
      }
      assert(asked, `A crowded spot lists what is there, ${at}`);
      const hiddenRows = await cdp.eval(`[...document.querySelectorAll("#btn-map-chooser-close, #map-chooser-list [data-choice]")].filter((el) => {
        el.scrollIntoView({ block: "nearest" });
        const r = el.getBoundingClientRect();
        return [r.top + 4, r.bottom - 4].some((y) => !el.contains(document.elementFromPoint(r.left + r.width / 2, y)));
      }).length`);
      assert.equal(hiddenRows, 0, `Every row of the list can be tapped, ${at}`);

      const picked = await cdp.eval(`(() => {
        const row = document.querySelector("#map-chooser-list .map-choice-ship").closest("button");
        const name = row.querySelector("strong").textContent;
        row.click();
        return name;
      })()`);
      await cdp.waitFor(`document.querySelector(".inspector-dock").getAnimations().length === 0`, "Panel has settled");
      const first = await cdp.eval(`document.querySelector("#inspector-content .panel-box").textContent.trim()`);
      assert(first.startsWith(picked.split(" #")[0]), `The ship that was tapped comes first, ${at}: ${picked} / ${first.slice(0, 60)}`);
      if (w > h) {
        assert.deepEqual(await cdp.eval(covered(".replay-bar button, .mobile-spectator-bar select")), [], `Turn controls stay clear of the panel, ${at}`);
        const toastGap = await cdp.eval(`(() => {
          const box = document.querySelector(".toast-container");
          const probe = box.appendChild(Object.assign(document.createElement("div"), { className: "toast", textContent: "Test message" }));
          const gap = document.getElementById("replay-bar").getBoundingClientRect().top - probe.getBoundingClientRect().bottom;
          probe.remove();
          return gap;
        })()`);
        assert(toastGap >= 0, `Messages stay above the turn controls, ${at}: ${toastGap}`);
        assert(await cdp.eval(`document.getElementById("btn-replay-prev").getBoundingClientRect().width >= 43.5`), `Turns can be stepped beside the panel, ${at}`);
      }
      await cdp.click("#btn-sheet-picker", "Unfold the fleets");
      const listed = `document.querySelectorAll("#inspector-content [data-pick-fleet]").length`;
      const all = await cdp.eval(listed);
      assert(all >= 2, `Fleets of every empire are listed, ${at}`);
      await cdp.eval(`(() => {
        const box = document.getElementById("fleet-quick-search");
        box.value = "zzz";
        box.dispatchEvent(new Event("input", { bubbles: true }));
      })()`);
      assert.equal(await cdp.eval(listed), 0, `The filter box filters, ${at}`);
      await cdp.eval(`(() => {
        const box = document.getElementById("fleet-quick-search");
        box.value = "";
        box.dispatchEvent(new Event("input", { bubbles: true }));
        document.querySelector('[data-mobile-nav="map"]').click();
      })()`);
    }

    // New colonies: make a template on one, use it on the rest, and keep it after a reload
    const colonyGame = await cdp.eval(`(async () => {
      const call = async (path, body) => {
        const res = await fetch(path, {
          method: body ? "POST" : "GET",
          headers: { "Content-Type": "application/json", Authorization: "Bearer " + sessionStorage.getItem("stars_active_token_v1") },
          body: body && JSON.stringify(body),
        });
        if (!res.ok) throw new Error(path + " " + res.status + " " + (await res.text()));
        return res.json();
      };
      const solo = await call("/api/games", { name: "Colonies", seed: 11, num_planets: 16, num_empires: 2 });
      const save = await call("/api/games/" + solo.game_id + "/export");
      const free = Object.values(save.universe.planets).filter((p) => p.owner == null).slice(0, 3);
      for (const p of free) Object.assign(p, { owner: save.human_empire_id, population: 2500 });
      const made = await call("/api/games/import", save);
      for (const key of Object.keys(localStorage)) if (key.startsWith("stars_last_game_id")) localStorage.setItem(key, made.game_id);
      return { id: made.game_id, colonies: free.length };
    })()`);
    assert.equal(colonyGame.colonies, 3);
    const openColonyGame = async () => {
      await cdp.send("Page.navigate", { url: baseUrl });
      await cdp.waitFor(`document.getElementById("colony-card")?.offsetHeight > 0`, "New colony card", 12000);
    };
    const cardText = `document.getElementById("colony-card").textContent.replace(/\\s+/g, " ").trim()`;
    await setMobileViewport(cdp, 390, 844);
    await openColonyGame();
    for (const [w, h] of [[390, 844], [360, 560], [844, 390], [667, 342]]) {
      const at = `new colonies at ${w}x${h}`;
      await setMobileViewport(cdp, w, h);
      await new Promise((res) => setTimeout(res, 300));
      await checkTapTargets(at);
      assert.deepEqual(await cdp.eval(covered(".colony-card button, .map-zoom-group button")), [], `Card and map buttons are clear, ${at}`);
      const overlap = await cdp.eval(`(() => {
        const box = document.querySelector(".toast-container");
        const probe = box.appendChild(Object.assign(document.createElement("div"), { className: "toast", textContent: "Test message" }));
        const gap = document.getElementById("colony-card").getBoundingClientRect().top - probe.getBoundingClientRect().bottom;
        probe.remove();
        return gap;
      })()`);
      assert(overlap >= 0, `Messages stay off the card, ${at}: ${overlap}`);
    }
    await setMobileViewport(cdp, 390, 844);
    assert.match(await cdp.eval(cardText), /^3 new colonies.*Make a template/);
    await cdp.click("#btn-colony-card-use", "Make a template");
    await cdp.click("[data-open-colony]", "Open the first colony");
    await cdp.waitFor(`Boolean(document.querySelector('[data-add-q="AutoFactory:10"]'))`, "Build queue shown");
    assert.equal(await cdp.eval(`document.getElementById("colony-card").offsetHeight`), 0, "The card makes way for the panel");
    await cdp.eval(`document.querySelector('[data-add-q="AutoFactory:10"]').click()`);
    await cdp.eval(`document.querySelector('[data-add-q="AutoMine:10"]').click()`);
    await cdp.eval(`document.getElementById("btn-colony-template-save").click()`);
    assert.equal(await cdp.eval(`Boolean(document.getElementById("btn-colony-template-save"))`), false, "Saved");
    await cdp.eval(`document.querySelector('[data-mobile-nav="map"]').click()`);
    assert.match(await cdp.eval(cardText), /^2 new colonies.*Auto Factory ×10, Auto Mine ×10.*Use for all/);
    await cdp.click("#btn-colony-card-choose", "Choose colonies");
    await cdp.eval(`document.querySelector("[data-colony]").click()`);
    await cdp.click("#btn-colonies-apply", "Use it on one");
    assert.match(await cdp.eval(cardText), /^New colony: /);
    await cdp.waitFor(
      `(async () => {
        const res = await fetch("/api/games/${colonyGame.id}", { headers: { Authorization: "Bearer " + sessionStorage.getItem("stars_active_token_v1") } });
        return Object.keys((await res.json()).staged_orders.planet_queues).length === 2;
      })()`,
      "Both queues saved on the server"
    );
    await openColonyGame();
    assert.match(await cdp.eval(cardText), /^New colony: .*Auto Factory ×10/, "The template survives a reload");
    await cdp.click("#btn-colony-card-skip", "Not now");
    assert.equal(await cdp.eval(`document.getElementById("colony-card").offsetHeight`), 0, "Not now puts it away");

    assert.deepEqual(cdp.consoleErrors, [], `Mobile console errors: ${cdp.consoleErrors.join(" | ")}`);
    assert.deepEqual(cdp.pageExceptions, [], `Mobile page exceptions: ${cdp.pageExceptions.join(" | ")}`);

    console.log(
      `UI MOBILE PASS: 390x844, 375x667, and 844x390 mobile flows + Custom Game 2v2 verified (0 console errors, 0 exceptions${screenshotDir ? `, screenshots -> ${screenshotDir}` : ""}).`
    );
  } catch (err) {
    if (cdp) {
      if (cdp.consoleErrors.length) console.error("Captured consoleErrors:", cdp.consoleErrors);
      if (cdp.pageExceptions.length) console.error("Captured pageExceptions:", cdp.pageExceptions);
    }
    throw err;
  } finally {
    if (cdp) cdp.close();
    await stopProc(chromeChild);
    await stopProc(serverChild);
    fs.rmSync(tmpDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
  }
}

main().catch((err) => {
  console.error("UI MOBILE TEST FAILED:", err);
  process.exit(1);
});
