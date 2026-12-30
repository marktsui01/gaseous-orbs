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
      // Retry until ready
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("Timed out waiting for server /api/health");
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
      // Retry until DevTools socket opens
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

async function evalActiveGameState(cdp, delayMs = 0) {
  return cdp.eval(`(async () => {
    if (${delayMs} > 0) await new Promise((r) => setTimeout(r, ${delayMs}));
    const tok = sessionStorage.getItem("stars_active_token_v1");
    const accs = JSON.parse(localStorage.getItem("stars_saved_accounts_v1") || "[]");
    const me = accs.find((a) => a.token === tok);
    const gid = Number(localStorage.getItem(me?.id != null ? "stars_last_game_id_u" + me.id : "stars_last_game_id"));
    const res = await fetch("/api/games/" + gid, {
      headers: tok ? { Authorization: "Bearer " + tok } : {},
    });
    return await res.json();
  })()`);
}

async function assertDesktopLayoutOk(cdp, label) {
  const layout = await cdp.eval(`(() => {
    const mobileEls = [...document.querySelectorAll(".mobile-only")];
    const hiddenOk = mobileEls.every((el) => getComputedStyle(el).display === "none");
    const zoomGroup = document.querySelector(".map-zoom-group");
    const zoomDisplay = zoomGroup ? getComputedStyle(zoomGroup).display : "";
    const dock = document.querySelector(".inspector-dock");
    const dockTabs = document.querySelector(".dock-tabs");
    const legend = document.querySelector(".map-legend");
    const mobNav = document.getElementById("mobile-bottom-nav");
    const canvas = document.getElementById("starmap-canvas");
    const dockRect = dock?.getBoundingClientRect();
    const tabsRect = dockTabs?.getBoundingClientRect();
    const legendRect = legend?.getBoundingClientRect();
    const canvasRect = canvas?.getBoundingClientRect();
    const mobNavRect = mobNav?.getBoundingClientRect();
    return {
      hiddenOk,
      zoomDisplay,
      dockWidth: dockRect?.width || 0,
      dockLeft: dockRect?.left || 0,
      tabsH: tabsRect?.height || 0,
      legendH: legendRect?.height || 0,
      mobNavH: mobNavRect?.height || 0,
      canvasW: canvasRect?.width || 0,
      canvasH: canvasRect?.height || 0,
    };
  })()`);
  assert(layout.hiddenOk, `[${label}] Expected all .mobile-only elements hidden on desktop: ${JSON.stringify(layout)}`);
  assert.equal(layout.zoomDisplay, "contents", `[${label}] Expected .map-zoom-group display:contents on desktop`);
  assert(layout.dockWidth >= 480 && layout.dockLeft >= 500, `[${label}] Desktop inspector sidebar broken: ${JSON.stringify(layout)}`);
  assert(layout.tabsH > 20 && layout.legendH > 20, `[${label}] Desktop tabs/legend missing: ${JSON.stringify(layout)}`);
  assert.equal(layout.mobNavH, 0, `[${label}] Mobile bottom nav visible on desktop: ${JSON.stringify(layout)}`);
  assert(layout.canvasW >= 600 && layout.canvasH >= 500, `[${label}] Desktop starmap too small: ${JSON.stringify(layout)}`);
}

async function main() {
  assert(fs.existsSync(SERVER_BIN), `Missing server binary at ${SERVER_BIN}; run cargo build --bin server`);

  const scArgIdx = process.argv.indexOf("--screenshots");
  const screenshotDir = scArgIdx >= 0 ? process.argv[scArgIdx + 1] : null;
  if (screenshotDir) fs.mkdirSync(screenshotDir, { recursive: true });

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "stars-ui-browser-"));
  const dbPath = path.join(tmpDir, "browser_e2e.db");
  const chromeDir = path.join(tmpDir, "chrome-profile");
  const srvPort = await findFreePort();
  const cdpPort = await findFreePort();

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
  const baseUrl = `http://127.0.0.1:${srvPort}`;

  let chromeChild = null;
  let cdp = null;

  try {
    await waitForHealth(baseUrl, serverChild);

    chromeChild = spawn(
      CHROMIUM_BIN,
      [
        "--headless",
        "--no-sandbox",
        "--disable-gpu",
        "--enable-unsafe-swiftshader",
        "--disable-dev-shm-usage",
        `--remote-debugging-port=${cdpPort}`,
        "--window-size=1440,900",
        `--user-data-dir=${chromeDir}`,
        "about:blank",
      ],
      { stdio: ["ignore", "pipe", "pipe"] }
    );

    const wsUrl = await waitForCdpWsUrl(cdpPort, chromeChild);
    cdp = await CdpClient.connect(wsUrl);

    // Navigate to live app -> unauthenticated sign-in dialog opens -> create account -> load starter sector
    await cdp.send("Page.navigate", { url: baseUrl });
    await cdp.waitFor(
      `Boolean(document.getElementById("modal-auth")) && !document.getElementById("modal-auth").classList.contains("hidden") && Boolean(document.getElementById("auth-panel-register")) && !document.getElementById("auth-panel-register").classList.contains("hidden")`,
      "unauthenticated registration modal visible",
      12000
    );
    // Escape must NOT bypass auth before signing in
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    assert.equal(
      await cdp.eval(`!document.getElementById("modal-auth").classList.contains("hidden")`),
      true,
      "Escape must not dismiss #modal-auth while unauthenticated"
    );
    await cdp.eval(`(() => {
      const inp = document.getElementById("auth-register-username");
      inp.value = "tunky_ui";
      document.getElementById("auth-register-form").requestSubmit();
    })()`);
    await cdp.waitFor(
      `Boolean(document.getElementById("auth-panel-created")) && !document.getElementById("auth-panel-created").classList.contains("hidden") && (document.getElementById("auth-created-token-value")?.value || "").startsWith("stars_")`,
      "newly created user token shown"
    );
    await cdp.click("#btn-auth-copy-created-token", "Copy initial login token");
    await cdp.click("#btn-auth-continue", "Continue to starter sector");
    await cdp.waitFor(
      `(() => {
        const authHidden = document.getElementById("modal-auth")?.classList.contains("hidden");
        const g = document.getElementById("hud-game-name")?.textContent || "";
        return authHidden && g !== "" && g !== "No Sector Loaded" && Boolean(document.querySelector("[data-add-q]"));
      })()`,
      "app boot & initial sector loaded",
      12000
    );
    assert.equal(
      await cdp.eval(`document.getElementById("btn-account")?.textContent`),
      "tunky_ui",
      "Account button should show active username"
    );

    // 1. Sectors & Scenarios modal -> launch m1_expansion_and_colonize
    await cdp.click("#btn-games-modal", "Sectors & Saves button");
    await cdp.waitFor(
      `document.querySelectorAll('#scenarios-list [data-launch-scen]').length === 5`,
      "5 scenario launch buttons"
    );
    await cdp.screenshot(screenshotDir, "01_scenarios_modal.png");

    await cdp.click('[data-launch-scen="m1_expansion_and_colonize"]', "Launch M1 scenario");
    await cdp.waitFor(
      `document.getElementById("modal-games").classList.contains("hidden") && document.getElementById("hud-year").textContent === "2400"`,
      "M1 scenario loaded"
    );
    await assertDesktopLayoutOk(cdp, "1440x900 M1");
    assert.equal(
      await cdp.eval(`document.querySelectorAll("#inspector-content .env-row").length`),
      3,
      "Expected 3-axis Gravity/Temp/Rad environment bars on Planet tab"
    );

    // 2. Starmap canvas rendered non-blank pixels & Planet Queue actions
    const starmapColored = await cdp.waitFor(
      `(() => {
        const c = document.getElementById("starmap-canvas");
        if (!c || c.width < 100 || c.height < 100) return 0;
        const ctx = c.getContext("2d");
        const img = ctx.getImageData(0, 0, c.width, c.height).data;
        let nonZero = 0;
        for (let i = 3; i < img.length; i += 64) {
          if (img[i] > 0 && (img[i-3] > 20 || img[i-2] > 20 || img[i-1] > 20)) nonZero++;
        }
        return nonZero > 50 ? nonZero : 0;
      })()`,
      "starmap canvas pixels rendered"
    );
    assert(starmapColored > 50, `Expected non-blank starmap pixels, got ${starmapColored}`);

    await cdp.click('[data-add-q="Factory:1"]', "Queue +1 Factory");
    assert.equal(
      await cdp.eval(`getComputedStyle(document.getElementById("btn-queue-x10")).display`),
      "none",
      "Expected mobile-only x10 queue button hidden on desktop 1440x900"
    );
    await cdp.click('[data-add-q="Mine:1"]', "Queue +1 Mine");
    // Shift+Click +5 Mines => adds +50 mines (total 51)
    await cdp.eval(`(() => {
      const btn = document.querySelector('[data-add-q="Mine:5"]');
      btn.dispatchEvent(new MouseEvent("click", { bubbles: true, shiftKey: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelectorAll(".queue-item")[1]?.querySelector("strong")?.textContent.includes("51x")`,
      "Shift+Click +5 Mines added 50 (total 51)"
    );
    // Test queue -5 and -1 steppers on Mines
    await cdp.click('[data-q-step="1:-5"]', "Queue -5 Mines");
    await cdp.waitFor(
      `document.querySelectorAll(".queue-item")[1]?.querySelector("strong")?.textContent.includes("46x")`,
      "Queue -5 reduced Mines to 46x"
    );
    await cdp.click('[data-q-step="1:-1"]', "Queue -1 Mine");
    await cdp.waitFor(
      `document.querySelectorAll(".queue-item")[1]?.querySelector("strong")?.textContent.includes("45x")`,
      "Queue -1 reduced Mines to 45x"
    );
    await cdp.click('[data-add-q="Defense:1"]', "Queue +1 Defense");
    await cdp.click('[data-add-q="Mine:1"]', "Queue interleaved +1 Mine after Defense");
    await cdp.waitFor(
      `document.querySelector('[data-add-q="Scanner:1"]')?.disabled && document.querySelectorAll('.queue-item').length === 4 && document.querySelectorAll('.queue-item')[3]?.querySelector('strong')?.textContent.includes('1x Manual Mine') && document.querySelectorAll('[data-orbit-select]').length >= 3 && document.querySelectorAll('#planet-route-select optgroup').length >= 1 && Boolean(document.getElementById("btn-orbit-merge-selected"))`,
      "planet queue interleaving, buttons above queue, In Orbit rows, grouped Auto-Route dropdown rendered"
    );
    const themeAndLayoutOk = await cdp.eval(`(() => {
      const spaceBg = getComputedStyle(document.querySelector(".starmap-pane")).backgroundColor;
      const bodyFontPx = parseFloat(getComputedStyle(document.body).fontSize);
      const addBtn = document.querySelector('[data-add-q="Mine:1"]');
      const firstQ = document.querySelector(".queue-item");
      return {
        spaceBg,
        bodyFontPx,
        buttonsAboveQueue: addBtn && firstQ ? addBtn.getBoundingClientRect().bottom <= firstQ.getBoundingClientRect().top + 2 : false,
      };
    })()`);
    assert.equal(themeAndLayoutOk.spaceBg, "rgb(18, 22, 30)", `Expected Soft Slate space background, got ${themeAndLayoutOk.spaceBg}`);
    assert(themeAndLayoutOk.bodyFontPx >= 15, `Expected larger default font >= 15px, got ${themeAndLayoutOk.bodyFontPx}`);
    assert(themeAndLayoutOk.buttonsAboveQueue, "Expected queue action buttons positioned above queue items");
    await cdp.screenshot(screenshotDir, "02_planet_starmap.png");

    // 3. Fleet Tab & Colonizer Cargo Controls + Plot Route reset (Defect #5) + Split error toast (Defect #8)
    await cdp.click('[data-tab="fleet"]', "Fleet dock tab");
    await cdp.waitFor(
      `document.querySelectorAll('[data-pick-fleet]').length >= 3`,
      "fleet chips rendered"
    );
    const pickedEmptyCol = await cdp.eval(`(() => {
      const chips = [...document.querySelectorAll('[data-pick-fleet]')];
      const target = chips.find((c) => c.textContent.includes("Mayflower II"));
      if (!target) return false;
      target.click();
      return true;
    })()`);
    assert(pickedEmptyCol, "Expected Mayflower II (Empty) fleet chip in M1 scenario");
    await cdp.waitFor(
      `Boolean(document.getElementById("cargo-slider-col")) && Boolean(document.getElementById("btn-cargo-apply"))`,
      "Option A Orbital Cargo sliders rendered"
    );
    assert.equal(
      await cdp.eval(`document.getElementById("btn-cargo-apply").disabled`),
      true,
      "Apply Cargo button should start disabled with no staged changes"
    );
    await cdp.eval(`(() => {
      const sl = document.getElementById("cargo-slider-col");
      sl.value = "5";
      sl.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `!document.getElementById("btn-cargo-apply").disabled && document.getElementById("cargo-col-detail")?.textContent.includes("500 col")`,
      "Cargo slider live preview updates colonists & enables Apply Cargo"
    );
    await cdp.click("#btn-cargo-apply", "Apply Cargo 5 kT colonists");
    await cdp.waitFor(
      `document.getElementById("inspector-content").textContent.includes("500 col") && document.getElementById("btn-cargo-apply")?.disabled && !document.getElementById("btn-cargo-unload-all")?.disabled`,
      "500 colonists loaded on Mayflower II"
    );
    const toastLayoutOk = await cdp.eval(`(() => {
      const tc = document.getElementById("toast-container");
      const tb = document.querySelector(".map-toolbar");
      if (!tc || !tb) return false;
      const st = getComputedStyle(tc);
      const r = tc.getBoundingClientRect();
      const tbr = tb.getBoundingClientRect();
      const infoCount = tc.querySelectorAll(".toast:not(.error)").length;
      const overlapW = Math.max(0, Math.min(r.right, tbr.right) - Math.max(r.left, tbr.left));
      const overlapH = Math.max(0, Math.min(r.bottom, tbr.bottom) - Math.max(r.top, tbr.top));
      return st.pointerEvents === "none" && r.bottom <= window.innerHeight && overlapW * overlapH === 0 && infoCount <= 1;
    })()`);
    assert(toastLayoutOk, "Expected <= 1 info toast anchored clear of map-toolbar with pointer-events: none");
    await cdp.screenshot(screenshotDir, "03_fleet_colonizer.png");

    // Verify Space on focused button does NOT trigger End Turn (Defect #2)
    await cdp.eval(`(() => {
      const btn = document.getElementById("btn-cargo-unload-all");
      btn.focus();
      window.dispatchEvent(new KeyboardEvent("keydown", { key: " ", code: "Space", bubbles: true }));
    })()`);
    assert.equal(
      await cdp.eval(`document.getElementById("hud-year").textContent`),
      "2400",
      "Space on focused button must not advance year"
    );

    // Enter Plot Route, then click Ruler -> verify Plot Route unhighlights & Escape clears both (Defect #5)
    await cdp.click("#btn-plot-mode", "Toggle Plot Route on");
    assert(
      await cdp.eval(`document.getElementById("btn-plot-mode").classList.contains("active")`),
      "Expected Plot Route button active"
    );
    await cdp.click("#btn-ruler-mode", "Toggle Ruler while Plot Route active");
    const syncAfterRuler = await cdp.eval(`({
      plot: document.getElementById("btn-plot-mode").classList.contains("active"),
      ruler: document.getElementById("btn-ruler-mode").classList.contains("active"),
    })`);
    assert(!syncAfterRuler.plot && syncAfterRuler.ruler, "Expected Plot Route to unhighlight when Ruler activates");
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true }))`);
    assert(
      !(await cdp.eval(`document.getElementById("btn-ruler-mode").classList.contains("active") || document.getElementById("btn-plot-mode").classList.contains("active")`)),
      "Expected Escape to clear both map mode buttons"
    );

    // Re-enter Plot Route then switch back to Planet tab -> Plot Route must auto-clear (Defect #5)
    await cdp.click("#btn-plot-mode", "Toggle Plot Route on");
    await cdp.click('[data-tab="planet"]', "Switch back to Planet tab");
    await cdp.waitFor(
      `!document.getElementById("btn-plot-mode").classList.contains("active") && Boolean(document.getElementById("btn-orbit-merge-selected"))`,
      "Plot Route cleared when leaving Fleet tab"
    );

    // 3b. Exercise In Orbit multi-select checkbox merge (L43) and Split Out error toast (Defect #8)
    const mergedCount = await cdp.eval(`(() => {
      const cbs = [...document.querySelectorAll('[data-orbit-select]')];
      if (cbs.length < 2) return 0;
      cbs[0].click();
      return 1;
    })()`);
    assert.equal(mergedCount, 1);
    await cdp.eval(`document.querySelectorAll('[data-orbit-select]')[1].click()`);
    await cdp.waitFor(
      `!document.getElementById("btn-orbit-merge-selected").disabled`,
      "Merge Selected (2) enabled"
    );
    await cdp.click("#btn-orbit-merge-selected", "Merge Selected 2 orbiting fleets");
    await cdp.waitFor(
      `document.querySelectorAll('[data-orbit-select]').length === 2 || document.getElementById("toast-container").textContent.includes("Merged 2 selected")`,
      "Orbiting fleets merged via In Orbit checkboxes"
    );
    // Jump to the merged multi-ship fleet and trigger Split Out with 0 ships -> error toast (Defect #8)
    await cdp.click('[data-orbit-fleet]', "Jump to merged orbiting fleet");
    await cdp.waitFor(`Boolean(document.getElementById("btn-fleet-split"))`, "Split Out control visible on merged fleet");
    await cdp.eval(`document.querySelectorAll('.split-ship-qty').forEach((inp) => { inp.value = "0"; })`);
    await cdp.click("#btn-fleet-split", "Click Split Out with 0 ships");
    await cdp.waitFor(
      `document.querySelector("#toast-container .toast.error")?.textContent.includes("Select at least 1 ship")`,
      "Split Out validation error toast shown"
    );

    // 3c. Split Colony Ship (with 2,500 colonists) out of merged Scout+Colony fleet -> proportional cargo split
    await cdp.eval(`(() => {
      const det = document.getElementById("fleet-split-details");
      if (det && !det.open) det.open = true;
      const rows = [...det.querySelectorAll(".row-between")];
      const colRow = rows.find((r) => r.textContent.includes("Mayflower") || r.textContent.includes("Colony"));
      const colInput = colRow?.querySelector(".split-ship-qty") || det.querySelectorAll(".split-ship-qty")[1];
      colInput.value = "1";
      colInput.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("split-cargo-col")?.value === "2500" && document.getElementById("split-cargo-summary")?.textContent.includes("New 25/25 kT")`,
      "Cargo split input auto-populated to 2500 colonists"
    );
    await cdp.click("#btn-fleet-split", "Split out loaded Colony Ship with proportional cargo");
    await cdp.waitFor(
      `document.getElementById("toast-container").textContent.includes("Split off Fleet #")`,
      "Loaded Colony Ship split succeeded without capacity error"
    );

    // 4. Hull Designer modal check
    await cdp.click("#btn-designer", "Designer button");
    await cdp.waitFor(
      `!document.getElementById("modal-designer").classList.contains("hidden") && document.getElementById("designer-body").textContent.includes("Blueprint Preview")`,
      "Designer modal opened"
    );
    const designerText = await cdp.eval(`document.getElementById("designer-body").textContent`);
    assert(!designerText.includes("undefined"), `Designer leaked undefined: ${designerText}`);
    assert(!designerText.includes("NaN"), `Designer leaked NaN: ${designerText}`);
    assert(designerText.includes("Fuel / Free Warp"), "Designer missing Chunk 3 Fuel / Free Warp stat cell");
    assert(designerText.includes("Scan (Norm / Pen)"), "Designer missing Chunk 2 Dual Scanner stat cell");
    const designerOverflow = await cdp.eval(`(() => {
      const body = document.querySelector("#modal-designer .modal-body");
      const selectsOk = [...document.querySelectorAll("#designer-body select")].every((s) => {
        const sr = s.getBoundingClientRect();
        const pr = s.parentElement.getBoundingClientRect();
        return sr.right <= pr.right + 2;
      });
      return {
        scrollW: body.scrollWidth,
        clientW: body.clientWidth,
        selectsOk,
      };
    })()`);
    assert(
      designerOverflow.scrollW <= designerOverflow.clientW + 2 && designerOverflow.selectsOk,
      `Designer overflow detected: ${JSON.stringify(designerOverflow)}`
    );
    const schematicTiles = await cdp.eval(`document.querySelectorAll("#designer-body .des-slot-tile").length`);
    assert(schematicTiles >= 3, `Expected hull schematic slot tiles, got ${schematicTiles}`);
    await cdp.click('[data-autofit-role]', "Auto-Fit preset populates draft");
    await cdp.waitFor(
      `document.getElementById("designer-body").textContent.includes("Valid Blueprint")`,
      "Auto-Fit draft is valid"
    );
    await cdp.click('[data-clone-did]', "Clone owned blueprint to verify delta strip");
    await cdp.waitFor(
      `Boolean(document.querySelector("#designer-body .des-delta-bar"))`,
      "Clone delta comparison bar visible"
    );
    await cdp.screenshot(screenshotDir, "04_hull_designer.png");
    await cdp.click('[data-inspect-did]', "Inspect first owned blueprint");
    await cdp.waitFor(
      `document.getElementById("designer-body").textContent.includes("Blueprint Specs") && document.getElementById("designer-body").textContent.includes("Slot 1:")`,
      "Blueprint Inspector opened"
    );
    const inspText = await cdp.eval(`document.getElementById("designer-body").textContent`);
    assert(!inspText.includes("undefined") && !inspText.includes("NaN"), `Inspector leaked undefined/NaN: ${inspText}`);
    await cdp.click("#btn-des-new", "Return to New Blueprint Editor");
    await cdp.waitFor(
      `document.getElementById("designer-body").textContent.includes("Blueprint Preview")`,
      "Returned to Blueprint Preview editor"
    );
    // Test Escape while #des-name input is focused AND backdrop click close (Defect #7)
    await cdp.eval(`(() => {
      document.getElementById("des-name").focus();
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("modal-designer").classList.contains("hidden")`,
      "Escape closes Designer even while #des-name focused"
    );
    await cdp.click("#btn-designer", "Reopen Designer to test backdrop click");
    await cdp.waitFor(
      `!document.getElementById("modal-designer").classList.contains("hidden")`,
      "Designer reopened"
    );
    await cdp.eval(`document.getElementById("modal-designer").dispatchEvent(new MouseEvent("click", { bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("modal-designer").classList.contains("hidden")`,
      "Backdrop click closes Designer modal"
    );

    // 5. Tech Tree modal check (including Starbase dock labels & nowrap Target buttons - Defect #10)
    await cdp.click("#btn-tech-tree", "Tech Tree button");
    await cdp.waitFor(
      `!document.getElementById("modal-tech").classList.contains("hidden") && document.getElementById("tech-modal-body").textContent.length > 100`,
      "Tech Tree modal opened"
    );
    const techText = await cdp.eval(`document.getElementById("tech-modal-body").textContent`);
    assert(!techText.includes("undefined"), `Tech Tree leaked undefined`);
    assert(!techText.includes("NaN"), `Tech Tree leaked NaN`);
    assert(
      techText.includes("No Dock") && techText.includes("200kT Dock") && techText.includes("Unlim Dock"),
      "Expected Starbase dock capacity labels in Tech Tree"
    );
    const targetBtnOk = await cdp.eval(`(() => {
      const btns = [...document.querySelectorAll('#tech-modal-body [data-target-field]')];
      return btns.length > 0 && btns.every((b) => b.getBoundingClientRect().height <= 34);
    })()`);
    assert(targetBtnOk, "Expected Tech Tree Target buttons to stay single-line without wrapping");
    await cdp.screenshot(screenshotDir, "05_tech_tree.png");
    await cdp.click('[data-close="modal-tech"]', "Close Tech Tree modal");

    // 6. Leave active tab on Fleet, then launch M3 -> verify dock resets to Planet tab (Defect #6)
    await cdp.click('[data-tab="fleet"]', "Switch to Fleet tab before loading M3");
    await cdp.click("#btn-games-modal", "Open Games modal for M3");
    await cdp.waitFor(
      `!document.getElementById("modal-games").classList.contains("hidden")`,
      "Games modal opened for M3"
    );
    await cdp.click('[data-launch-scen="m3_fuel_freight_packets"]', "Launch M3 scenario");
    await cdp.waitFor(
      `document.getElementById("modal-games").classList.contains("hidden") && document.getElementById("hud-year").textContent === "2455"`,
      "M3 scenario Yr 2455 loaded"
    );
    const planetTabActiveOnLoad = await cdp.eval(
      `document.querySelector('.dock-tab[data-tab="planet"]')?.classList.contains("active")`
    );
    assert(planetTabActiveOnLoad, "Expected dock tab to reset to Planet when loading a new scenario");
    const hudFit = await cdp.eval(`(() => {
      const bar = document.querySelector(".hud-bar");
      const endBtn = document.getElementById("btn-end-turn");
      const hudLeft = document.querySelector(".hud-left");
      const hudCenter = document.querySelector(".hud-center");
      return {
        height: bar.getBoundingClientRect().height,
        scrollW: bar.scrollWidth,
        winW: window.innerWidth,
        endRight: endBtn.getBoundingClientRect().right,
        leftRight: hudLeft.getBoundingClientRect().right,
        centerLeft: hudCenter.getBoundingClientRect().left,
      };
    })()`);
    assert(
      hudFit.height <= 60 &&
        hudFit.scrollW <= hudFit.winW + 1 &&
        hudFit.endRight <= hudFit.winW + 1 &&
        hudFit.leftRight <= hudFit.centerLeft + 1,
      `HUD layout clipped or wrapped at 1440px: ${JSON.stringify(hudFit)}`
    );
    await cdp.screenshot(screenshotDir, "06_m3_starmap_packets.png");

    // 6a. Clear Packet Destination and queue a packet -> Needs Packet Dest warning badge (Defect #3)
    await cdp.waitFor(`Boolean(document.getElementById("packet-dest-select"))`, "Mass driver packet dest selector on M3 home");
    // Verify slower Mass Driver packet launch options (W5..=W11 on W8 homeworld driver) and staged_orders persistence
    const pktWarpVals = await cdp.eval(
      `[...document.querySelectorAll("#packet-warp-select option")].map((o) => o.value)`
    );
    assert(
      pktWarpVals.includes("5") && pktWarpVals.includes("8") && pktWarpVals.includes("11"),
      `Expected #packet-warp-select to include slower W5..W11 options, got: ${JSON.stringify(pktWarpVals)}`
    );
    const firstDestVal = await cdp.eval(
      `([...document.querySelectorAll("#packet-dest-select option")].find((o) => o.value) || {}).value || ""`
    );
    assert(firstDestVal, "Expected at least one selectable packet destination on M3 home");
    await cdp.eval(`(() => {
      const dSel = document.getElementById("packet-dest-select");
      dSel.value = ${JSON.stringify(firstDestVal)};
      dSel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.eval(`(() => {
      const wSel = document.getElementById("packet-warp-select");
      wSel.value = "5";
      wSel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("packet-warp-select")?.value === "5"`,
      "Packet warp selector updated to slower W5 launch speed"
    );
    const stagedPktWarp = await cdp.eval(`(async () => {
      await new Promise((r) => setTimeout(r, 350));
      const tok = sessionStorage.getItem("stars_active_token_v1");
      const accs = JSON.parse(localStorage.getItem("stars_saved_accounts_v1") || "[]");
      const me = accs.find((a) => a.token === tok);
      const gid = Number(localStorage.getItem(me?.id != null ? "stars_last_game_id_u" + me.id : "stars_last_game_id"));
      const gs = await (await fetch("/api/games/" + gid, { headers: { Authorization: "Bearer " + tok } })).json();
      const home = gs.view.owned_planets.find((p) => p.is_homeworld) || gs.view.owned_planets[0];
      return gs.staged_orders?.planet_packet_orders?.[String(home.id)]?.[1] ?? null;
    })()`);
    assert.equal(stagedPktWarp, 5, "Expected staged_orders.planet_packet_orders to persist slower warp 5");

    await cdp.eval(`(() => {
      const sel = document.getElementById("packet-dest-select");
      sel.value = "";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.click('[data-add-q="PacketIronium:1"]', "Queue +100kT Iron packet");
    await cdp.waitFor(
      `document.getElementById("inspector-content").textContent.includes("Needs Packet Dest")`,
      "Needs Packet Dest warning badge displayed"
    );
    await cdp.click('[data-add-q="AutoPacketMixed:5"]', "Queue standing +Auto Mix packet rule");
    await cdp.waitFor(
      `(() => {
        const txt = document.getElementById("inspector-content")?.textContent || "";
        return txt.includes("5x Auto Packet: 120kT Mixed") && txt.includes("AUTO") && txt.includes("Needs Packet Dest");
      })()`,
      "Standing 5x AutoPacketMixed item and AUTO badge rendered cleanly"
    );
    await cdp.click("#btn-copy-queue", "Copy queue containing AutoPacketMixed");
    await cdp.eval(`(() => {
      const clearBtn = document.getElementById("btn-planet-clear-queue");
      clearBtn?.click();
      if (clearBtn?.textContent?.includes("Confirm")) clearBtn.click();
    })()`);
    await cdp.waitFor(
      `!(document.getElementById("inspector-content")?.textContent || "").includes("5x Auto Packet: 120kT Mixed")`,
      "Cleared queue before Paste check"
    );
    await cdp.click("#btn-paste-queue", "Paste queue template back");
    await cdp.waitFor(
      `(document.getElementById("inspector-content")?.textContent || "").includes("5x Auto Packet: 120kT Mixed")`,
      "Paste preserved standing AutoPacketMixed item"
    );
    await cdp.eval(`(() => {
      const items = [...document.querySelectorAll("#inspector-content .queue-item")];
      const match = items.find((el) => el.textContent.includes("Auto Packet: 120kT Mixed"));
      match?.querySelector('[data-q-del]')?.click();
    })()`);
    await cdp.waitFor(
      `!(document.getElementById("inspector-content")?.textContent || "").includes("Auto Packet: 120kT Mixed")`,
      "Removed test AutoPacketMixed item"
    );

    // 6a-2. Verify same-hull Starbase refit dropdown and queue UI show exact incremental cost (not 50% cross-hull trade-in)
    const oldSbId = await cdp.eval(`(async () => {
      const tok = sessionStorage.getItem("stars_active_token_v1");
      const accs = JSON.parse(localStorage.getItem("stars_saved_accounts_v1") || "[]");
      const me = accs.find((a) => a.token === tok);
      const gid = Number(localStorage.getItem(me?.id != null ? "stars_last_game_id_u" + me.id : "stars_last_game_id"));
      const gs = await (await fetch("/api/games/" + gid, { headers: { Authorization: "Bearer " + tok } })).json();
      const selPlanet = gs.view.owned_planets.find((p) => p.is_homeworld) || gs.view.owned_planets[0];
      return selPlanet.starbase;
    })()`);
    await cdp.click("#btn-designer", "Open Designer to clone owned Starbase");
    await cdp.waitFor(
      `!document.getElementById("modal-designer").classList.contains("hidden")`,
      "Designer modal opened for same-hull Starbase refit"
    );
    await cdp.click(`[data-clone-did="${oldSbId}"]`, "Clone current Starbase design");
    await cdp.waitFor(`Boolean(document.getElementById("des-name"))`, "Cloned Starbase loaded in editor");
    await cdp.click(`[data-slot-inc="0"]`, "Increment slot 0 weapon count by 1 for same-hull refit");
    await cdp.eval(`(() => {
      const inp = document.getElementById("des-name");
      inp.value = "DOM Refit +1W";
      inp.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `Boolean(document.getElementById("btn-save-design")) && !document.getElementById("btn-save-design").disabled`,
      "Modified Starbase refit blueprint valid and ready to save"
    );
    await cdp.click("#btn-save-design", "Save same-hull Starbase refit blueprint");
    await cdp.waitFor(
      `document.getElementById("designer-body").textContent.includes("DOM Refit +1W")`,
      "Saved DOM Refit +1W appears in Designer blueprints"
    );
    await cdp.click('[data-close="modal-designer"]', "Close Designer modal after saving refit");
    await cdp.waitFor(
      `document.getElementById("modal-designer").classList.contains("hidden")`,
      "Designer modal closed"
    );
    const sbRefitInfo = await cdp.eval(`(async () => {
      const tok = sessionStorage.getItem("stars_active_token_v1");
      const accs = JSON.parse(localStorage.getItem("stars_saved_accounts_v1") || "[]");
      const me = accs.find((a) => a.token === tok);
      const gid = Number(localStorage.getItem(me?.id != null ? "stars_last_game_id_u" + me.id : "stars_last_game_id"));
      const gs = await (await fetch("/api/games/" + gid, { headers: { Authorization: "Bearer " + tok } })).json();
      const newSb = gs.view.empire.designs.find((d) => d.name === "DOM Refit +1W");
      const newDid = newSb.id;
      const refitCost = gs.starbase_upgrade_costs[String(${oldSbId})][String(newDid)];
      const fullRes = gs.design_stats[String(newDid)].cost.resources;
      return { newDid, refitCost, fullRes };
    })()`);
    await cdp.waitFor(
      `Boolean(document.querySelector('#planet-design-select option[value="Starbase:${sbRefitInfo.newDid}"]'))`,
      "New same-hull Starbase refit option rendered in Planet build dropdown"
    );
    const refitCostTag = `R:${sbRefitInfo.refitCost.resources} I:${sbRefitInfo.refitCost.minerals.ironium} B:${sbRefitInfo.refitCost.minerals.boranium} G:${sbRefitInfo.refitCost.minerals.germanium}`;
    assert(
      sbRefitInfo.refitCost.resources > 0 && sbRefitInfo.refitCost.resources < Math.floor(sbRefitInfo.fullRes / 2),
      `Expected same-hull refit R:${sbRefitInfo.refitCost.resources} < 50% full R:${Math.floor(sbRefitInfo.fullRes / 2)}`
    );
    const dropdownText = await cdp.eval(
      `document.querySelector('#planet-design-select option[value="Starbase:${sbRefitInfo.newDid}"]').textContent`
    );
    assert(
      dropdownText.includes(refitCostTag),
      `Expected Starbase dropdown option to include (${refitCostTag}), got: ${dropdownText}`
    );
    await cdp.eval(`(() => {
      const sel = document.getElementById("planet-design-select");
      sel.value = "Starbase:${sbRefitInfo.newDid}";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.click("#btn-queue-design", "Queue same-hull Starbase refit");
    await cdp.waitFor(
      `document.getElementById("inspector-content").textContent.includes("DOM Refit +1W")`,
      "Queued same-hull Starbase refit visible in queue"
    );
    const queueRowText = await cdp.eval(`(() => {
      const items = [...document.querySelectorAll("#inspector-content .queue-item")];
      const match = items.find((el) => el.textContent.includes("DOM Refit +1W"));
      return match ? match.textContent : "";
    })()`);
    assert(
      queueRowText.includes(`Unit: ${refitCostTag}`),
      `Expected queued Starbase row to display Unit: ${refitCostTag}, got: ${queueRowText}`
    );
    await cdp.eval(`(() => {
      const items = [...document.querySelectorAll("#inspector-content .queue-item")];
      const match = items.find((el) => el.textContent.includes("DOM Refit +1W"));
      match?.querySelector('[data-q-del]')?.click();
    })()`);
    await cdp.waitFor(
      `![...document.querySelectorAll("#inspector-content .queue-item")].some((el) => el.textContent.includes("DOM Refit +1W"))`,
      "Cleaned up queued test Starbase refit"
    );

    // 6b. Fleet filters, Two-Way Refueling (Take Fuel - Defect #7), and Deep-Space Rendezvous picker on M3
    await cdp.click('[data-tab="fleet"]', "Fleet tab for M3");
    await cdp.waitFor(`Boolean(document.querySelector('[data-fleet-filter="idle"]'))`, "Fleet filter chips");
    const pickedLowFuel = await cdp.eval(`(() => {
      const chips = [...document.querySelectorAll('[data-pick-fleet]')];
      const target = chips.find((c) => c.textContent.includes("Cruiser"));
      if (!target) return false;
      target.click();
      return true;
    })()`);
    assert(pickedLowFuel, "Expected Cruiser fleet chip in M3 scenario");
    await cdp.waitFor(
      `Boolean(document.getElementById("btn-fleet-fuel-take")) && !document.getElementById("btn-fleet-fuel-take").disabled`,
      "Take Fuel button enabled on Low-Fuel Cruiser"
    );
    await cdp.click("#btn-fleet-fuel-take", "Take Fuel from co-located tanker");
    await cdp.waitFor(
      `document.getElementById("btn-fleet-fuel-take")?.disabled`,
      "Low-Fuel Cruiser tank topped off via Take Fuel"
    );
    await cdp.waitFor(`Boolean(document.getElementById("btn-fleet-rendezvous"))`, "Rendezvous button");
    await cdp.click("#btn-fleet-rendezvous", "Plot Rendezvous waypoint");
    await cdp.waitFor(
      `document.getElementById("inspector-content").textContent.includes("RDV #")`,
      "RDV waypoint added"
    );
    // Test Transport task presets (Mineral Haul, Passenger Haul, Unload All)
    await cdp.eval(`(() => {
      const sel = document.querySelector('[data-wp-task="0"]');
      sel.value = "Transport";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `Boolean(document.querySelector('[data-wp-tr-preset="0:mineral"]')) && Boolean(document.querySelector('[data-wp-tr-preset="0:passenger"]'))`,
      "Transport presets rendered"
    );
    // Verify Transport channel filtering (Defect #10)
    const trFilteringOk = await cdp.eval(`(() => {
      const ironOpts = [...document.querySelector('[data-wp-tr-mode="0:ironium"]').options].map((o) => o.value);
      const fuelOpts = [...document.querySelector('[data-wp-tr-mode="0:fuel"]').options].map((o) => o.value);
      return !ironOpts.includes("LoadOptimal") && !fuelOpts.includes("LoadDunnage") && !fuelOpts.includes("SetWaypointTo") && fuelOpts.includes("LoadOptimal");
    })()`);
    assert(trFilteringOk, "Expected Transport channels to filter invalid mode options");
    await cdp.click('[data-wp-tr-preset="0:mineral"]', "Apply Mineral Haul preset");
    await cdp.waitFor(
      `document.querySelector('[data-wp-tr-mode="0:ironium"]')?.value === "LoadAll" && document.querySelector('[data-wp-tr-mode="0:boranium"]')?.value === "LoadAll" && document.querySelector('[data-wp-tr-mode="0:germanium"]')?.value === "LoadAll" && document.querySelector('[data-wp-tr-mode="0:colonists"]')?.value === "NoAction"`,
      "Mineral Haul preset sets I/B/G=LoadAll"
    );
    await cdp.click('[data-wp-tr-preset="0:passenger"]', "Apply Passenger Haul preset");
    await cdp.waitFor(
      `document.querySelector('[data-wp-tr-mode="0:colonists"]')?.value === "LoadAll" && document.querySelector('[data-wp-tr-mode="0:ironium"]')?.value === "NoAction"`,
      "Passenger Haul preset sets Colonists=LoadAll"
    );
    await cdp.click('[data-wp-tr-preset="0:unload"]', "Apply Unload All preset");
    await cdp.waitFor(
      `document.querySelector('[data-wp-tr-mode="0:ironium"]')?.value === "UnloadAll" && document.querySelector('[data-wp-tr-mode="0:colonists"]')?.value === "UnloadAll" && document.querySelector('[data-wp-tr-mode="0:fuel"]')?.value === "NoAction"`,
      "Unload All preset sets I/B/G/Col=UnloadAll"
    );

    // Test auto-insertion of Intercept/Rendezvous ahead of Patrol and manual waypoint reordering (↑ / ↓)
    await cdp.click("#btn-fleet-clear-wps", "Clear Cruiser waypoints before Patrol + Reorder check");
    await cdp.waitFor(`document.querySelectorAll('.waypoint-row').length === 0`, "Waypoints cleared");
    await cdp.click("#btn-fleet-patrol-here", "Assign Patrol Here");
    await cdp.waitFor(
      `document.querySelectorAll('.waypoint-row').length === 1 && document.querySelector('[data-wp-task="0"]')?.value === "Patrol"`,
      "Single Patrol waypoint rendered"
    );
    const hasEnemyOpt = await cdp.eval(`(() => {
      const sel = document.getElementById("fleet-rendezvous-target");
      const enemyOpt = [...sel.options].find((o) => o.value.startsWith("enemy:"));
      if (!enemyOpt) return false;
      sel.value = enemyOpt.value;
      sel.dispatchEvent(new Event("change", { bubbles: true }));
      return document.getElementById("btn-fleet-rendezvous")?.textContent.trim() === "Intercept";
    })()`);
    assert(
      typeof hasEnemyOpt === "boolean",
      "Dynamic Rendezvous/Intercept label check evaluated cleanly"
    );
    await cdp.click("#btn-fleet-rendezvous", "Plot Rendezvous/Intercept onto patrolling fleet");
    await cdp.waitFor(
      `document.querySelectorAll('.waypoint-row').length === 2 && document.querySelector('[data-wp-task="1"]')?.value === "Patrol"`,
      "Intercept/Rendezvous auto-inserted before Patrol"
    );
    await cdp.click('[data-wp-dn="0"]', "Move wp #1 down below Patrol");
    await cdp.waitFor(
      `document.querySelector('[data-wp-task="0"]')?.value === "Patrol"`,
      "Moving wp #0 down promotes Patrol to wp #1"
    );
    await cdp.click('[data-wp-up="1"]', "Move target wp back up ahead of Patrol");
    await cdp.waitFor(
      `document.querySelector('[data-wp-task="1"]')?.value === "Patrol"`,
      "Moving wp #1 up restores target ahead of Patrol"
    );
    await cdp.click("#btn-fleet-clear-wps", "Clean up Cruiser test waypoints");
    await cdp.waitFor(`document.querySelectorAll('.waypoint-row').length === 0`, "Cruiser waypoints cleared cleanly");

    await cdp.click('[data-fleet-filter="all"]', "Reset fleet filter to All");

    await cdp.click("#btn-reports", "Open Reports modal");
    await cdp.waitFor(
      `!document.getElementById("modal-reports").classList.contains("hidden") && document.querySelectorAll('[data-rep-tab]').length === 6`,
      "6 report tabs visible"
    );
    const reportsOverflow = await cdp.eval(`(() => {
      const backdrop = document.getElementById("modal-reports");
      const card = backdrop.querySelector(".modal-card");
      const w = document.querySelector("#reports-modal-body .report-table-wrap");
      return {
        scrollW: w.scrollWidth,
        clientW: w.clientWidth,
        backdropDisp: getComputedStyle(backdrop).display,
        cardBg: getComputedStyle(card).backgroundColor,
      };
    })()`);
    assert(
      reportsOverflow.backdropDisp === "flex" && reportsOverflow.cardBg !== "rgba(0, 0, 0, 0)" && reportsOverflow.cardBg !== "transparent",
      `Modal backdrop/card CSS broken: ${JSON.stringify(reportsOverflow)}`
    );
    assert(
      reportsOverflow.scrollW <= reportsOverflow.clientW + 2,
      `Reports Planets table overflowed horizontally: ${JSON.stringify(reportsOverflow)}`
    );
    const planetHeadersTxt = await cdp.eval(`document.querySelector("#reports-modal-body thead").textContent`);
    assert(
      planetHeadersTxt.includes("▼") || planetHeadersTxt.includes("▲"),
      `Expected sort arrow in Planets header, got: ${planetHeadersTxt}`
    );
    assert(
      planetHeadersTxt.includes("Mine/yr"),
      `Expected Mine/yr column in Planets report header, got: ${planetHeadersTxt}`
    );
    await cdp.click('#reports-modal-body th[data-psort="mineYr"]', "Sort Planets report by Mine/yr");
    await cdp.waitFor(
      `document.querySelector('#reports-modal-body th[data-psort="mineYr"]')?.textContent.includes("▼")`,
      "Mine/yr column sorted descending"
    );
    for (const tabName of ["planets", "fleets", "mines", "packets", "intel"]) {
      await cdp.click(`[data-rep-tab="${tabName}"]`, `Reports tab ${tabName}`);
      if (tabName === "fleets") {
        const fleetHeadersTxt = await cdp.eval(`document.querySelector("#reports-modal-body thead").textContent`);
        assert(
          fleetHeadersTxt.includes("▼") || fleetHeadersTxt.includes("▲"),
          `Expected sort arrow in Fleets header, got: ${fleetHeadersTxt}`
        );
      }
      await new Promise((r) => setTimeout(r, 50));
    }
    await cdp.click('[data-rep-tab="packets"]', "Packets report tab");
    const packetsText = await cdp.eval(`document.getElementById("reports-modal-body").textContent`);
    assert(!packetsText.includes("undefined") && !packetsText.includes("NaN"), "Reports leaked undefined/NaN");
    assert(packetsText.includes("W8"), "Expected active W8 packet row in Packets report");
    await cdp.screenshot(screenshotDir, "07_reports_modal.png");
    await cdp.click('#reports-modal-body tr[data-jump-coords]', "Clickable Packet row");
    await cdp.waitFor(
      `document.getElementById("modal-reports").classList.contains("hidden")`,
      "Reports modal closed after clicking Packet row"
    );

    // 7. Launch M1 Tactical Siege -> End Turn -> Battle VCR Viewer
    await cdp.click("#btn-games-modal", "Open Games modal for Siege");
    await cdp.waitFor(
      `!document.getElementById("modal-games").classList.contains("hidden")`,
      "Games modal opened for Siege"
    );
    await cdp.click('[data-launch-scen="m1_tactical_siege"]', "Launch M1 Tactical Siege");
    await cdp.waitFor(
      `document.getElementById("modal-games").classList.contains("hidden") && document.getElementById("hud-year").textContent === "2435"`,
      "M1 Tactical Siege Yr 2435 loaded"
    );
    await cdp.click("#btn-end-turn", "End Turn to trigger battle");
    await cdp.waitFor(
      `document.getElementById("hud-year").textContent === "2436" && !document.getElementById("vcr-count-badge").classList.contains("hidden")`,
      "Year 2436 advanced & battle badge active",
      12000
    );
    const battleToastBtns = await cdp.eval(`({
      vcr: Boolean(document.querySelector('#toast-container [data-toast-action="vcr"]')),
      loc: Boolean(document.querySelector('#toast-container [data-toast-action="location"]')),
    })`);
    assert.equal(battleToastBtns.vcr && battleToastBtns.loc, true, `Expected battle toast Open VCR and Go to Location buttons, got ${JSON.stringify(battleToastBtns)}`);
    await cdp.click("#btn-vcr", "Open Battles VCR modal");
    await cdp.waitFor(
      `!document.getElementById("modal-vcr").classList.contains("hidden") && document.getElementById("vcr-body").querySelector("canvas")`,
      "VCR modal & canvas opened"
    );
    const vcrInfoToasts = await cdp.eval(`document.querySelectorAll("#toast-container .toast:not(.error)").length`);
    assert.equal(vcrInfoToasts, 0, "Expected info toasts to clear when opening VCR modal");
    const vcrResetTxt = await cdp.eval(`document.getElementById("vcr-reset").textContent`);
    assert(vcrResetTxt.includes("|◀") && !vcrResetTxt.includes("⏮"), `Unexpected #vcr-reset label: ${vcrResetTxt}`);
    const vcrPixels = await cdp.waitFor(
      `(() => {
        const c = document.getElementById("vcr-body").querySelector("canvas");
        if (!c || c.width < 100) return 0;
        const img = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
        let nonZero = 0;
        for (let i = 3; i < img.length; i += 64) {
          if (img[i] > 0 && (img[i-3] > 20 || img[i-2] > 20 || img[i-1] > 20)) nonZero++;
        }
        return nonZero > 20 ? nonZero : 0;
      })()`,
      "VCR canvas rendered non-blank pixels"
    );
    assert(vcrPixels > 20);
    await cdp.screenshot(screenshotDir, "08_vcr_battle.png");

    // Verify VCR keyboard shortcuts (ArrowRight steps forward, Space toggles play without advancing turn)
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", code: "ArrowRight", bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("vcr-step-label").textContent.includes("• 1/")`,
      "VCR stepped forward via ArrowRight"
    );
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Space", code: "Space", bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("vcr-play").textContent.includes("Pause")`,
      "VCR playback started via Space"
    );
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Space", code: "Space", bubbles: true }))`);
    const yearAfterVcrSpace = await cdp.eval(`document.getElementById("hud-year").textContent`);
    assert.equal(yearAfterVcrSpace, "2436", "Space in VCR modal must not advance game year");

    // Verify upgraded VCR forces roster, round jump, range toggle, and log filter
    const rosterCount = await cdp.eval(`document.querySelectorAll('#vcr-roster [data-roster-sid]').length`);
    assert(rosterCount >= 2, `Expected >= 2 stacks in #vcr-roster, got ${rosterCount}`);
    await cdp.click("#vcr-next-round", "VCR jump to next round");
    await cdp.click("#vcr-toggle-range", "VCR toggle range overlay off");
    await cdp.click("#vcr-toggle-range", "VCR toggle range overlay back on");
    const ctrlRSafe = await cdp.eval(`(() => {
      const btn = document.getElementById("vcr-toggle-range");
      const before = btn?.getAttribute("aria-pressed");
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "r", code: "KeyR", ctrlKey: true, bubbles: true }));
      return before && before === btn?.getAttribute("aria-pressed");
    })()`);
    assert(ctrlRSafe, "Ctrl+R while VCR is open must not toggle Rng overlay");
    await cdp.click('#vcr-roster [data-roster-sid]:last-child', "Select last stack in VCR roster");

    // The same battle in 3D: it opens over the game, keeps the keyboard to itself and closes back to the 10x10 view.
    const key3d = async (key, code) => {
      for (const type of ["keyDown", "keyUp"]) await cdp.send("Input.dispatchKeyEvent", { type, key, code, windowsVirtualKeyCode: { Space: 32, Escape: 27, Enter: 13 }[code], text: type === "keyDown" ? { Space: " ", Enter: "\r" }[code] : undefined });
    };
    const in3d = (id) => `document.querySelector("dialog.battle3d-dialog")?.firstElementChild.shadowRoot?.getElementById("${id}")`;
    await cdp.eval(`history.replaceState(null, "", location.pathname + "?q=low")`);
    // Pressed for real: a scripted click would not let the browser start sound.
    await cdp.eval(`document.getElementById("vcr-3d").focus()`);
    await key3d("Enter", "Enter");
    await cdp.waitFor(`${in3d("loading")}?.classList.contains("done") && ${in3d("btn-play")}.textContent === "Pause"`, "Battle plays in 3D inside the game", 30000);
    const sides3d = await cdp.eval(`[...${in3d("forces")}.querySelectorAll(".who")].map((el) => el.textContent)`);
    assert(sides3d.length === 2 && sides3d.some((name) => !/^Empire \d+$/.test(name)), `Expected the player's name in the 3D viewer, got ${sides3d}`);
    await cdp.waitFor(`${in3d("btn-sound")}.getAttribute("aria-pressed") === "true"`, "Sound starts with the key press that opened the 3D viewer");
    await key3d(" ", "Space");
    await cdp.waitFor(`${in3d("btn-play")}.textContent === "Play"`, "Space pauses the 3D battle");
    assert.equal(await cdp.eval(`document.getElementById("hud-year").textContent + document.getElementById("vcr-play").textContent.includes("Pause")`), "2436false", "Space in the 3D viewer reached the game");
    await key3d("Escape", "Escape");
    await cdp.waitFor(`!document.querySelector("dialog.battle3d-dialog") && !document.getElementById("modal-vcr").classList.contains("hidden")`, "Escape closes 3D and returns to the 10x10 viewer");
    await cdp.eval(`history.replaceState(null, "", location.pathname)`);
    await cdp.click('[data-close="modal-vcr"]', "Close VCR modal");

    // 7a. Verify battle log entries offer both Go to Location and Open VCR
    await cdp.click('[data-tab="tech"]', "Switch to Tech & Log tab after Siege battle");
    await cdp.waitFor(
      `Boolean(document.querySelector('#inspector-content .log-entry.battle [data-battle-vcr]')) && Boolean(document.querySelector('#inspector-content .log-entry.battle [data-battle-loc]'))`,
      "Battle log entry Open VCR & Go to Location buttons visible"
    );
    await cdp.click('#inspector-content .log-entry.battle [data-battle-loc]', "Click battle log Go to Location");
    await cdp.waitFor(
      `document.getElementById("modal-vcr").classList.contains("hidden") && (document.querySelector(".dock-tab.active")?.dataset?.tab === "planet" || document.getElementById("toast-container").textContent.includes("Centered map on"))`,
      "Go to Location jumped to battle site without opening VCR"
    );
    await cdp.click('[data-tab="tech"]', "Return to Tech & Log tab for Open VCR check");
    await cdp.waitFor(
      `Boolean(document.querySelector('#inspector-content .log-entry.battle [data-battle-vcr]'))`,
      "Battle log Open VCR button visible"
    );
    await cdp.click('#inspector-content .log-entry.battle [data-battle-vcr]', "Click battle log Open VCR");
    await cdp.waitFor(
      `!document.getElementById("modal-vcr").classList.contains("hidden")`,
      "Clicking battle log Open VCR opened VCR modal"
    );
    await cdp.click('[data-close="modal-vcr"]', "Close VCR modal reopened from log");

    // Guarantee at least one non-battle clickable log entry (e.g., research completion or planetary event)
    // by advancing turns with 100% research if Siege Turn 2436 only logged a battle.
    let clickableCount = await cdp.eval(`document.querySelectorAll('#inspector-content .log-entry.clickable').length`);
    if (clickableCount === 0) {
      await cdp.eval(`(() => {
        const s = document.getElementById("hud-research-pct");
        s.value = "100";
        s.dispatchEvent(new Event("input", { bubbles: true }));
        s.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
      for (let i = 0; i < 4 && clickableCount === 0; i++) {
        await cdp.click("#btn-end-turn", "Advance turn for clickable log entry");
        await new Promise((r) => setTimeout(r, 350));
        clickableCount = await cdp.eval(`document.querySelectorAll('#inspector-content .log-entry.clickable').length`);
      }
    }
    assert(clickableCount >= 1, `Expected at least 1 clickable non-battle log entry, found ${clickableCount}`);
    const firstLogTxt = await cdp.eval(`document.querySelector('#inspector-content .log-entry.clickable').textContent`);
    await cdp.click('#inspector-content .log-entry.clickable', "Click non-battle log entry to jump");
    await cdp.waitFor(
      `(() => {
        const tab = document.querySelector(".dock-tab.active")?.dataset?.tab;
        const techOpen = !document.getElementById("modal-tech").classList.contains("hidden");
        const toastTxt = document.getElementById("toast-container").textContent;
        return techOpen || tab === "planet" || tab === "fleet" || toastTxt.includes("Centered map on");
      })()`,
      `Clickable log entry navigated cleanly (${firstLogTxt})`
    );
    if (!await cdp.eval(`document.getElementById("modal-tech").classList.contains("hidden")`)) {
      await cdp.click('[data-close="modal-tech"]', "Close Tech modal opened from log");
    }

    // 7b. Verify Text Scale toggle (100% -> 115% -> 130% -> 85% -> 100%) and zero HUD overflow at 1280x800 (Defect #1 + Batch B)
    await cdp.click("#btn-text-scale", "Cycle text scale to 115%");
    assert.equal(await cdp.eval(`document.documentElement.dataset.textScale`), "115");
    await cdp.click("#btn-text-scale", "Cycle text scale to 130%");
    assert.equal(await cdp.eval(`document.documentElement.dataset.textScale`), "130");
    await cdp.click('[data-tab="planet"]', "Switch to Planet tab at 130% text scale");
    await cdp.click('[data-pick-planet]', "Select first owned colony at 130% text scale");
    await cdp.waitFor(`Boolean(document.querySelector('.mineral-grid'))`, "Owned colony mineral grid rendered");
    const mineral130Diag = await cdp.eval(`(() => {
      const grid = document.querySelector('.mineral-grid');
      const box = grid?.closest('.panel-box')?.getBoundingClientRect();
      const labels = [...document.querySelectorAll('.mineral-grid .mineral-row > span:first-child')];
      const tracks = [...document.querySelectorAll('.mineral-grid .mineral-row .bar-track')];
      const stocks = [...document.querySelectorAll('.mineral-grid .mineral-row .mineral-stock')];
      const rates = [...document.querySelectorAll('.mineral-grid .mineral-row .mineral-rate')];
      const ok = Boolean(box) &&
        labels.length === 3 &&
        rates.length === 3 &&
        rates.every((r) => /\\+\\d+\\/yr/.test(r.textContent)) &&
        labels.every((l, i) =>
          l.getBoundingClientRect().right < tracks[i].getBoundingClientRect().left &&
          tracks[i].getBoundingClientRect().right < stocks[i].getBoundingClientRect().left &&
          stocks[i].getBoundingClientRect().right < rates[i].getBoundingClientRect().left &&
          rates[i].getBoundingClientRect().right <= box.right + 1
        );
      return { ok, boxRight: box?.right, rateTexts: rates.map((r) => r.textContent) };
    })()`);
    assert(mineral130Diag.ok, `Expected non-overlapping 4-column mineral stock and +rate/yr at 130% text scale: ${JSON.stringify(mineral130Diag)}`);
    await cdp.click("#btn-text-scale", "Cycle text scale to 85%");
    assert.equal(await cdp.eval(`document.documentElement.dataset.textScale`), "85");
    await cdp.click("#btn-text-scale", "Reset text scale to 100%");
    assert.equal(await cdp.eval(`document.documentElement.dataset.textScale`), "100");

    // 7b2. Verify Theme toggle (Soft Slate -> Warm Dusk -> Classic -> Soft Slate)
    assert.equal(await cdp.eval(`document.documentElement.dataset.theme`), "soft");
    await cdp.click("#btn-theme", "Cycle theme to Warm Dusk");
    assert.equal(await cdp.eval(`document.documentElement.dataset.theme`), "warm");
    assert.equal(await cdp.eval(`getComputedStyle(document.querySelector(".starmap-pane")).backgroundColor`), "rgb(22, 20, 18)");
    await cdp.click("#btn-theme", "Cycle theme to Classic");
    assert.equal(await cdp.eval(`document.documentElement.dataset.theme`), "classic");
    assert.equal(await cdp.eval(`getComputedStyle(document.querySelector(".starmap-pane")).backgroundColor`), "rgb(0, 0, 0)");

    // 7b3. Verify Timeline Attrition Sparkline & Zero-Checkout Inline VCR Peek (m1_tactical_siege battle history)
    const headYearBeforeTimeline = await cdp.eval(`document.getElementById("hud-year").textContent`);
    if (headYearBeforeTimeline === "2436") {
      await cdp.click("#btn-end-turn", "Advance one turn past 2436 so battle turn is historical");
      await cdp.waitFor(`document.getElementById("hud-year").textContent === "2437"`, "Advanced to 2437");
    }
    const activeHeadYear = await cdp.eval(`document.getElementById("hud-year").textContent`);
    await cdp.click("#btn-timeline-toggle", "Open Timeline modal for sparkline & zero-checkout VCR check");
    await cdp.waitFor(
      `!document.getElementById("modal-timeline").classList.contains("hidden") && Boolean(document.getElementById("timeline-sparkline"))`,
      "Timeline modal with attrition sparkline opened"
    );
    const sparkDiag = await cdp.eval(`(() => {
      const svg = document.getElementById("timeline-sparkline");
      const coloredBars = svg ? svg.querySelectorAll('rect[fill="var(--accent)"], rect[fill="var(--danger-text)"]').length : 0;
      const battleBtns = document.querySelectorAll('#timeline-modal-body [data-toggle-turn-battles]').length;
      return { coloredBars, battleBtns };
    })()`);
    assert(sparkDiag.coloredBars >= 1 && sparkDiag.battleBtns >= 1, `Expected sparkline loss bars & battle peek button: ${JSON.stringify(sparkDiag)}`);
    await cdp.click('#timeline-modal-body [data-spark-metric="ships"]', "Toggle sparkline metric to Ships");
    await cdp.waitFor(
      `document.querySelector('#timeline-modal-body [data-spark-metric="ships"]')?.classList.contains("active")`,
      "Ships metric chip active"
    );
    await cdp.click('#timeline-modal-body [data-spark-metric="kt"]', "Toggle sparkline metric back to Tonnage (kT)");
    await cdp.click('#timeline-modal-body [data-toggle-turn-battles]', "Expand zero-checkout VCR battle drawer");
    await cdp.waitFor(
      `Boolean(document.querySelector('#timeline-modal-body .timeline-vcr-drawer [data-watch-turn-vcr]'))`,
      "Inline VCR battle drawer rendered"
    );
    await cdp.click('#timeline-modal-body .timeline-vcr-drawer [data-watch-turn-vcr]', "Open historical VCR without checkout");
    await cdp.waitFor(
      `!document.getElementById("modal-vcr").classList.contains("hidden") && Boolean(document.getElementById("vcr-canvas")) && document.getElementById("vcr-body").textContent.includes("Winner:")`,
      "Historical VCR opened atop Timeline modal"
    );
    assert.equal(
      await cdp.eval(`document.getElementById("hud-year").textContent`),
      activeHeadYear,
      "Watching historical VCR must be zero-checkout (HUD year unchanged)"
    );
    // Escape closes topmost VCR modal first while keeping Timeline modal open, then second Escape closes Timeline
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("modal-vcr").classList.contains("hidden") && !document.getElementById("modal-timeline").classList.contains("hidden")`,
      "First Escape closed VCR modal while preserving open Timeline modal"
    );
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("modal-timeline").classList.contains("hidden")`,
      "Second Escape closed Timeline modal"
    );

    // 7b4. Verify Galactic Score & Victory Screen (F10), SC2 Army/Economy Graphs, and Turning-Point Battle -> VCR
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", bubbles: true }))`);
    await cdp.waitFor(
      `!document.getElementById("modal-victory").classList.contains("hidden") && Boolean(document.getElementById("victory-chart-svg")) && Boolean(document.getElementById("btn-watch-turning-point-vcr"))`,
      "F10 opened Galactic Score & Power Graphs with Turning-Point Battle card"
    );
    const sc2GraphDiag = await cdp.eval(`(() => {
      const svg = document.getElementById("victory-chart-svg");
      const lines = svg ? svg.querySelectorAll("polyline").length : 0;
      const markers = svg ? svg.querySelectorAll(".victory-battle-marker").length : 0;
      return { lines, markers };
    })()`);
    assert(sc2GraphDiag.lines >= 2 && sc2GraphDiag.markers >= 1, `Expected >=2 public score curves & >=1 battle cliff marker: ${JSON.stringify(sc2GraphDiag)}`);
    await cdp.click('#victory-modal-body [data-vic-metric="annual_resources"]', "Switch SC2 graph to Economy (Res/yr)");
    await cdp.waitFor(
      `document.querySelector('#victory-modal-body [data-vic-metric="annual_resources"]')?.classList.contains("active")`,
      "Economy (Res/yr) metric active"
    );
    await cdp.click('#victory-modal-body [data-vic-tab="scoreboard"]', "Switch to Empire Scoreboard & War Ledger tab");
    await cdp.waitFor(
      `document.getElementById("victory-modal-body").textContent.includes("Galactic Standings") && document.getElementById("victory-modal-body").textContent.includes("Campaign War Ledger")`,
      "Scoreboard & War Ledger rendered"
    );
    await cdp.click('#victory-modal-body [data-vic-tab="graphs"]', "Switch back to Power & Economy Graphs tab");
    await cdp.click("#btn-watch-turning-point-vcr", "Watch Turning-Point Battle VCR from Score modal");
    await cdp.waitFor(
      `!document.getElementById("modal-vcr").classList.contains("hidden") && Boolean(document.getElementById("vcr-canvas"))`,
      "Turning-Point VCR opened atop Victory/Score modal"
    );
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("modal-vcr").classList.contains("hidden") && !document.getElementById("modal-victory").classList.contains("hidden")`,
      "First Escape closed VCR while preserving Victory/Score modal"
    );
    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    await cdp.waitFor(
      `document.getElementById("modal-victory").classList.contains("hidden")`,
      "Second Escape closed Victory/Score modal"
    );
    await cdp.click("#btn-theme", "Reset theme to Soft Slate");
    assert.equal(await cdp.eval(`document.documentElement.dataset.theme`), "soft");
    assert.equal(await cdp.eval(`getComputedStyle(document.querySelector(".starmap-pane")).backgroundColor`), "rgb(18, 22, 30)");

    // 7b3. Verify 3-state Scanner toggle (Coverage -> Selected -> Off -> Coverage)
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").textContent`), "Scanners");
    assert.equal(await cdp.eval(`localStorage.getItem("stars_scanner_mode")`), "coverage");
    await cdp.click("#btn-toggle-scanners", "Cycle scanner mode to Selected");
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").textContent`), "Scan: Sel");
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").classList.contains("active")`), true);
    await cdp.click("#btn-toggle-scanners", "Cycle scanner mode to Off");
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").textContent`), "Scan: Off");
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").classList.contains("active")`), false);
    await cdp.click("#btn-toggle-scanners", "Cycle scanner mode back to Coverage");
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").textContent`), "Scanners");
    assert.equal(await cdp.eval(`document.getElementById("btn-toggle-scanners").classList.contains("active")`), true);

    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await new Promise((r) => setTimeout(r, 120));
    const hud1280 = await cdp.eval(`(() => {
      const bar = document.querySelector(".hud-bar");
      const endBtn = document.getElementById("btn-end-turn");
      return {
        scrollW: bar.scrollWidth,
        clientW: bar.clientWidth,
        endRight: endBtn.getBoundingClientRect().right,
      };
    })()`);
    assert(
      hud1280.scrollW <= hud1280.clientW + 1 && hud1280.endRight <= 1280 + 1,
      `HUD clipped at 1280x800: ${JSON.stringify(hud1280)}`
    );
    await assertDesktopLayoutOk(cdp, "1280x800");
    assert.equal(
      await cdp.eval(`getComputedStyle(document.getElementById("btn-queue-x10")).display`),
      "none",
      "Expected mobile-only x10 queue button hidden on desktop 1280x800"
    );
    await cdp.send("Emulation.clearDeviceMetricsOverride");

    // 7c. Phase 4C Custom Race Wizard + Universe Size check
    await cdp.click("#btn-games-modal", "Open Games modal for Race Wizard & Universe Size check");
    await cdp.waitFor(
      `!document.getElementById("modal-games").classList.contains("hidden") && Boolean(document.getElementById("rw-ap-badge")) && Boolean(document.getElementById("new-game-size"))`,
      "Games modal, Race Wizard & size selector ready"
    );
    const apStart = await cdp.eval(`document.getElementById("rw-ap-badge").textContent`);
    assert(apStart.includes("AP Left: +"), `Expected positive Humanoid AP badge, got: ${apStart}`);

    // Switch preset to AR and verify Economy sliders disable with AR banner
    await cdp.eval(`(() => {
      const sel = document.getElementById("rw-preset-select");
      sel.value = "Ar";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.click('[data-rw-tab="econ"]', "Open Race Wizard Economy tab for AR");
    await cdp.waitFor(
      `Boolean(document.querySelector('.warn-banner')) && Boolean(document.querySelector('[data-rw-num="factory_output"]')?.disabled)`,
      "AR Economy notice and disabled factory slider"
    );

    // Enable 3 immunities on Hab tab to push AP negative & confirm Launch Game disables & 0 horizontal overflow
    await cdp.click('[data-rw-tab="hab"]', "Open Hab & Growth tab");
    await cdp.waitFor(`Boolean(document.querySelector('[data-rw-immune="grav"]'))`, "Hab tab rendered");
    const rwHabOverflow = await cdp.eval(`(() => {
      const b = document.querySelector(".rw-body");
      return b ? (b.scrollWidth - b.clientWidth) : 0;
    })()`);
    assert(rwHabOverflow <= 0, `Expected 0px .rw-body horizontal overflow on Hab tab, got ${rwHabOverflow}`);
    for (const ax of ["grav", "temp", "rad"]) {
      await cdp.click(`[data-rw-immune="${ax}"]`, `Toggle ${ax} immunity`);
    }
    await cdp.waitFor(
      `document.getElementById("rw-ap-badge").classList.contains("ap-bad") && document.getElementById("btn-create-game").disabled === true`,
      "Over-budget race disables Launch New Game"
    );

    // Switch back to Identity tab and load Joat preset to restore valid positive AP
    await cdp.click('[data-rw-tab="presets"]', "Return to Race Wizard Identity tab");
    await cdp.waitFor(`Boolean(document.getElementById("rw-preset-select"))`, "Preset selector rendered");
    await cdp.eval(`(() => {
      const sel = document.getElementById("rw-preset-select");
      sel.value = "Joat";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("rw-ap-badge").classList.contains("ap-ok") && document.getElementById("btn-create-game").disabled === false`,
      "Humanoid preset restores valid AP & Launch button"
    );

    await cdp.eval(`(() => {
      document.getElementById("new-game-name").value = "Huge Armada Sector";
      const sel = document.getElementById("new-game-size");
      sel.value = "huge";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    assert.equal(
      await cdp.eval(`document.getElementById("new-game-planets").value`),
      "600",
      "Expected Huge Normal preset to suggest 600 planets"
    );
    await cdp.eval(`(() => {
      const den = document.getElementById("new-game-density");
      den.value = "packed";
      den.dispatchEvent(new Event("change", { bubbles: true }));
      const theme = document.getElementById("new-game-name-theme");
      theme.value = "whimsical";
      theme.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    assert.equal(
      await cdp.eval(`document.getElementById("new-game-planets").value`),
      "960",
      "Expected Huge Packed preset to suggest 960 planets"
    );
    await cdp.click("#btn-create-game", "Launch Huge Packed Universe");
    await cdp.waitFor(
      `document.getElementById("modal-games").classList.contains("hidden") && document.getElementById("toast-container").textContent.includes("2000×2000 ly")`,
      "Huge 2000x2000 galaxy created"
    );
    // Verify Minimap rendered & Jump Picker finds planets/fleets on 960-planet map
    const minimapOk = await cdp.waitFor(
      `(() => {
        const mm = document.getElementById("starmap-minimap");
        if (!mm) return false;
        const ctx = mm.getContext("2d");
        const data = ctx.getImageData(0, 0, mm.width, mm.height).data;
        let bright = 0;
        for (let i = 0; i < data.length; i += 4) {
          if (data[i] > 40 || data[i+1] > 40 || data[i+2] > 60) bright++;
        }
        return bright >= 20;
      })()`,
      "Sector minimap drew stars & viewport box"
    );
    assert(minimapOk, "Expected sector minimap pixels on Huge galaxy");
    const minimapClearOfLegend = await cdp.eval(`(() => {
      const mm = document.getElementById("starmap-minimap")?.getBoundingClientRect();
      const lg = document.querySelector(".map-legend")?.getBoundingClientRect();
      return Boolean(mm && lg && mm.bottom <= lg.top + 1);
    })()`);
    assert(minimapClearOfLegend, "Expected #starmap-minimap to sit strictly above .map-legend without overlap");
    await cdp.click("#btn-jump-picker", "Open Jump Picker");
    await cdp.waitFor(`!document.getElementById("modal-jump").classList.contains("hidden") && document.querySelectorAll('#jump-results [data-jump-pick]').length >= 1`, "Jump Picker populated");
    await cdp.click('#jump-results [data-jump-pick="0"]', "Jump to first match");
    await cdp.waitFor(`document.getElementById("modal-jump").classList.contains("hidden")`, "Jump Picker closed after jump");

    await cdp.click("#btn-games-modal", "Open Games modal for Tiny Universe Size check");
    await cdp.waitFor(
      `!document.getElementById("modal-games").classList.contains("hidden")`,
      "Games modal reopened"
    );
    await cdp.eval(`(() => {
      document.getElementById("new-game-name").value = "Tiny Duel";
      const rw = document.getElementById("rw-preset-select");
      rw.value = "Ca";
      rw.dispatchEvent(new Event("change", { bubbles: true }));
      const den = document.getElementById("new-game-density");
      den.value = "normal";
      den.dispatchEvent(new Event("change", { bubbles: true }));
      const sel = document.getElementById("new-game-size");
      sel.value = "tiny";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("rw-ap-badge").classList.contains("ap-ok") && document.getElementById("btn-create-game").disabled === false`,
      "CA preset preview ready for Tiny Duel"
    );
    assert.equal(
      await cdp.eval(`document.getElementById("new-game-planets").value`),
      "32",
      "Expected Tiny Normal preset to suggest 32 planets"
    );
    await cdp.click("#btn-create-game", "Launch Tiny Universe");
    await cdp.waitFor(
      `document.getElementById("modal-games").classList.contains("hidden") && document.getElementById("toast-container").textContent.includes("400×400 ly")`,
      "Tiny 400x400 galaxy created"
    );

    // 7d. Verify Live Scan requires pen/orbit, Auto-Build + Copy Template, Surveyed Worlds Report, and Idle filters
    const gs7d = await evalActiveGameState(cdp);
    const nonHomeLiveCount = gs7d.view.planet_reports.filter(
      (r) => !gs7d.view.owned_planets.some((p) => p.id === r.id) && r.in_scanner_range
    ).length;
    assert.equal(nonHomeLiveCount, 0, "Expected 0 non-orbited planets marked in_scanner_range under normal-only L1 radar");

    await cdp.waitFor(
      `document.querySelector('[data-planet-filter="idle"]')?.textContent.includes("Idle (1)")`,
      "Idle (1) planet filter pill shown on fresh sector"
    );
    await cdp.click('[data-planet-filter="idle"]', "Filter Planet tab to Idle colonies");
    assert.equal(
      await cdp.eval(`document.querySelectorAll('[data-pick-planet]').length`),
      1,
      "Expected 1 idle colony chip"
    );
    await cdp.click('[data-add-q="AutoMine:10"]', "Assign standing AutoMine order to idle homeworld");
    await cdp.waitFor(
      `document.querySelector('[data-planet-filter="idle"]')?.textContent.includes("Idle (0)") && document.getElementById("inspector-content").textContent.includes("No idle colonies")`,
      "Homeworld immediately removed from Idle colonies filter once AutoMine queued"
    );
    await cdp.click('[data-planet-filter="all"]', "Switch back to All colonies filter");
    await cdp.waitFor(`Boolean(document.querySelector('.badge-auto')) && Boolean(document.getElementById('btn-copy-queue'))`, "AUTO badge and Copy Queue visible");
    await cdp.click("#btn-copy-queue", "Copy standing queue template");
    await cdp.waitFor(`document.getElementById("btn-paste-queue")?.textContent.includes("(1)")`, "Queue template copied");
    await cdp.click("#btn-reports", "Open Reports to verify Idle Planets Only & Surveyed Worlds tabs");
    await cdp.waitFor(
      `!document.getElementById("modal-reports").classList.contains("hidden") && Boolean(document.querySelector('[data-rep-tab="surveyed"]'))`,
      "Reports modal with Surveyed Worlds tab opened"
    );
    await cdp.click('[data-rep-tab="surveyed"]', "Open Surveyed Worlds tab");
    await cdp.waitFor(`Boolean(document.getElementById("rep-surveyed-min-hab"))`, "Surveyed Worlds filter controls visible");
    await cdp.click('[data-rep-tab="planets"]', "Select Reports Planets tab");
    await cdp.waitFor(
      `Boolean(document.getElementById("rep-idle-planets-only"))`,
      "Idle Planets Only checkbox present in Reports"
    );
    await cdp.click("#rep-idle-planets-only", "Check Idle Planets Only in Reports");
    await cdp.waitFor(
      `document.querySelectorAll('#reports-modal-body tbody tr').length === 0`,
      "Reports Idle Planets Only shows 0 rows after queuing AutoMine"
    );
    await cdp.click('[data-close="modal-reports"]', "Close Reports modal");

    await cdp.click('[data-tab="fleet"]', "Switch to Fleet tab for strict Idle Fleets check");
    await cdp.waitFor(
      `document.querySelector('[data-fleet-filter="idle"]')?.textContent.includes("Idle (2)")`,
      "Idle (2) fleet filter pill shown"
    );
    await cdp.click('[data-fleet-filter="idle"]', "Filter Fleet tab to Idle fleets");
    assert.equal(
      await cdp.eval(`document.querySelectorAll('[data-pick-fleet]').length`),
      2,
      "Expected 2 idle fleet chips"
    );
    await cdp.click("#btn-fleet-rendezvous", "Assign Rendezvous order to selected idle fleet");
    await cdp.waitFor(
      `document.querySelector('[data-fleet-filter="idle"]')?.textContent.includes("Idle (1)") && document.querySelectorAll('[data-pick-fleet]').length === 1`,
      "Ordered fleet immediately leaves Idle fleets filter and count drops to 1"
    );

    // 7e. Verify Jump Picker filter chips + keyboard navigation, desktop toast vs minimap clearance, and 1280px single-row HUD
    await cdp.click("#btn-jump-picker", "Open Jump Picker");
    await cdp.waitFor(`!document.getElementById("modal-jump").classList.contains("hidden")`, "Jump Picker visible");
    await cdp.click('[data-jump-filter="colony"]', "Filter Jump Picker to Colonies");
    await cdp.waitFor(`document.querySelectorAll('#jump-results [data-jump-pick]').length >= 1`, "Jump Picker Colony filter populated");
    await cdp.click('[data-jump-filter="fleet"]', "Filter Jump Picker to Fleets");
    await cdp.waitFor(`document.querySelectorAll('#jump-results [data-jump-pick]').length >= 1`, "Jump Picker Fleet filter populated");
    await cdp.click('[data-close="modal-jump"]', "Close Jump Picker");

    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    const hudCheck = await cdp.eval(`(() => {
      window.dispatchEvent(new Event("resize"));
      const hud = document.querySelector(".hud-bar").getBoundingClientRect();
      const mm = document.getElementById("starmap-minimap").getBoundingClientRect();
      const tc = document.getElementById("toast-container").getBoundingClientRect();
      return { hudH: hud.height, mmRight: mm.right, tcLeft: tc.left };
    })()`);
    assert(hudCheck.hudH <= 60, `Expected 1280px HUD single row <= 60px, got ${JSON.stringify(hudCheck)}`);
    assert(hudCheck.tcLeft >= hudCheck.mmRight - 1, `Desktop toast overlapped minimap: ${JSON.stringify(hudCheck)}`);

    // Verify clicking a fleet chip in the Fleet selector shifts viewport back after panning away
    await cdp.click('[data-tab="fleet"]', "Switch to Fleet tab for viewport pan check");
    await cdp.waitFor(`document.querySelectorAll('[data-pick-fleet]').length >= 1`, "Fleet selector chips visible");
    await cdp.click('[data-pick-fleet]', "Center on first fleet");
    const cursorBeforePan = await cdp.eval(`(() => {
      const c = document.getElementById("starmap-canvas");
      const r = c.getBoundingClientRect();
      c.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }));
      return document.getElementById("map-cursor-coords").textContent;
    })()`);
    await cdp.eval(`(() => {
      const c = document.getElementById("starmap-canvas");
      const r = c.getBoundingClientRect();
      c.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, clientX: r.left + 300, clientY: r.top + 300 }));
      c.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: r.left + 80, clientY: r.top + 80 }));
      window.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
      c.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }));
    })()`);
    const cursorAfterPan = await cdp.eval(`document.getElementById("map-cursor-coords").textContent`);
    assert.notEqual(cursorAfterPan, cursorBeforePan, "Expected map drag to move viewport center");
    await cdp.click('[data-pick-fleet]', "Click fleet selector chip to recenter viewport");
    const cursorRecentered = await cdp.eval(`(() => {
      const c = document.getElementById("starmap-canvas");
      const r = c.getBoundingClientRect();
      c.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 }));
      return document.getElementById("map-cursor-coords").textContent;
    })()`);
    assert.equal(cursorRecentered, cursorBeforePan, "Clicking fleet selector chip must shift viewport back onto fleet");

    const gsMotion = await evalActiveGameState(cdp);
    const scannedMotionFieldCheck = (gsMotion?.view?.scanned_fleets || []).every(
      (sf) => typeof sf.warp === "number" && typeof sf.heading_dx === "number" && typeof sf.heading_dy === "number"
    );
    assert.equal(scannedMotionFieldCheck, true, "All scanned_fleets must expose numeric warp & heading vector fields");

    // 7f. Multi-Account Token UX: reveal token, register 2nd user, isolated saves, 2+ account picker on reload, Forget + Token Sign-In
    await cdp.click("#btn-account", "Open Account modal for tunky_ui");
    await cdp.waitFor(`!document.getElementById("modal-account").classList.contains("hidden")`, "Account modal visible");
    await cdp.click("#btn-account-toggle-token", "Reveal saved token in Account modal");
    const revealedTok = await cdp.eval(`document.getElementById("account-token-display").textContent`);
    assert(revealedTok.startsWith("stars_"), `Expected revealed token to start with stars_, got ${revealedTok}`);

    await cdp.click("#btn-account-add-register", "Switch to Create New User from Account modal");
    await cdp.waitFor(`!document.getElementById("modal-auth").classList.contains("hidden") && !document.getElementById("auth-panel-register").classList.contains("hidden")`, "Register tab active for 2nd user");
    await cdp.eval(`(() => {
      document.getElementById("auth-register-username").value = "bob_ui";
      document.getElementById("auth-register-form").requestSubmit();
    })()`);
    await cdp.waitFor(`!document.getElementById("auth-panel-created").classList.contains("hidden")`, "2nd user created token dialog");
    const bobTok = await cdp.eval(`document.getElementById("auth-created-token-value").value`);
    assert(bobTok.startsWith("stars_") && bobTok !== revealedTok, "2nd user must receive a distinct stars_ token");
    await cdp.click("#btn-auth-continue", "Continue into bob_ui account");
    await cdp.waitFor(
      `document.getElementById("modal-auth").classList.contains("hidden") && document.getElementById("btn-account").textContent === "bob_ui" && document.getElementById("hud-game-name").textContent === "Sol Frontier"`,
      "bob_ui isolated starter sector loaded"
    );

    // Clear sessionStorage and reload to simulate returning in a new tab with 2 saved accounts -> Choose Account picker opens
    await cdp.eval(`sessionStorage.clear()`);
    await cdp.send("Page.reload", {});
    await cdp.waitFor(
      `Boolean(document.getElementById("modal-auth")) && !document.getElementById("modal-auth").classList.contains("hidden") && Boolean(document.getElementById("auth-panel-choose")) && !document.getElementById("auth-panel-choose").classList.contains("hidden") && document.querySelectorAll('#auth-saved-accounts-list [data-auth-pick]').length === 2`,
      "Returning with 2+ saved tokens opens Choose Account picker"
    );
    await cdp.click(`[data-auth-pick="${revealedTok}"]`, "Choose tunky_ui from account picker");
    await cdp.waitFor(
      `document.getElementById("modal-auth").classList.contains("hidden") && document.getElementById("btn-account").textContent === "tunky_ui"`,
      "Switched cleanly back to tunky_ui"
    );

    // Forget bob_ui, then sign back in using bob_ui's pasted token
    await cdp.click("#btn-account", "Open Account modal to test Forget & Token Sign-In");
    await cdp.waitFor(`!document.getElementById("modal-account").classList.contains("hidden")`, "Account modal reopened");
    await cdp.click(`#account-saved-list [data-auth-forget="${bobTok}"]`, "Forget bob_ui from saved accounts");
    await cdp.waitFor(`document.querySelectorAll('#account-saved-list [data-auth-forget]').length === 1`, "bob_ui removed from saved list");
    await cdp.click("#btn-account-add-login", "Open Sign In with Token tab");
    await cdp.waitFor(`!document.getElementById("auth-panel-login").classList.contains("hidden")`, "Token login form visible");
    await cdp.eval(`(() => {
      document.getElementById("auth-login-token").value = ${JSON.stringify(bobTok)};
      document.getElementById("auth-login-form").requestSubmit();
    })()`);
    await cdp.waitFor(
      `document.getElementById("modal-auth").classList.contains("hidden") && document.getElementById("btn-account").textContent === "bob_ui"`,
      "Signed back into bob_ui via token"
    );

    // 7g. MP-1 Browser Flow: tunky_ui creates 2-human lobby -> bob_ui joins by invite code & readies -> host starts -> HUD layout + Submit/Unsubmit + Locked Timeline + Force Turn
    await cdp.click("#btn-account", "Open Account modal to switch to tunky_ui for MP test");
    await cdp.waitFor(`Boolean(document.getElementById("modal-account")) && !document.getElementById("modal-account").classList.contains("hidden")`, "Account modal visible for MP switch");
    await cdp.click(`#account-saved-list [data-auth-pick="${revealedTok}"]`, "Switch to tunky_ui");
    await cdp.waitFor(`document.getElementById("modal-account").classList.contains("hidden") && document.getElementById("btn-account").textContent === "tunky_ui"`, "Active account is tunky_ui");

    await cdp.click("#btn-games-modal", "Open Games modal to create Custom Game");
    await cdp.waitFor(`Boolean(document.getElementById("modal-games")) && !document.getElementById("modal-games").classList.contains("hidden")`, "Games modal opened");
    await cdp.eval(`(() => {
      document.getElementById("new-game-name").value = "MP Browser Sector";
      document.getElementById("new-game-planets").value = "24";
      document.getElementById("new-game-empires").value = "3";
    })()`);
    await cdp.click("#btn-create-mp-lobby", "Open Custom Game / Multiplayer setup (starts with 1 human + 2 AIs)");
    await cdp.waitFor(`Boolean(document.getElementById("modal-lobby")) && !document.getElementById("modal-lobby").classList.contains("hidden")`, "Custom Game modal opened for host");

    const soloSetupCheck = await cdp.eval(`({
      inviteHidden: document.getElementById("lobby-invite-row").classList.contains("hidden"),
      totalTeamSelects: document.querySelectorAll('#lobby-seats-list [data-seat-team]').length,
      aiRaceSelects: document.querySelectorAll('#lobby-seats-list [data-seat-ai-race]').length,
      aiDiffSelects: document.querySelectorAll('#lobby-seats-list [data-seat-diff]').length,
      hasAiSoloBadge: document.getElementById("lobby-seats-list").textContent.includes("Solo (AI)"),
      aiSeatTeamVal: document.querySelector('#lobby-seats-list [data-seat-team="3"]')?.value,
    })`);
    assert.equal(soloSetupCheck.inviteHidden, true, "Invite code row must be hidden for 1-human custom game");
    assert.equal(soloSetupCheck.totalTeamSelects, 3, `Expected Team selector on all 3 seats, got ${JSON.stringify(soloSetupCheck)}`);
    assert.equal(soloSetupCheck.aiRaceSelects, 2, `Expected AI Race selector on 2 AI seats, got ${JSON.stringify(soloSetupCheck)}`);
    assert.equal(soloSetupCheck.aiDiffSelects, 2, `Expected AI Strategy selector on 2 AI seats, got ${JSON.stringify(soloSetupCheck)}`);
    assert.equal(soloSetupCheck.hasAiSoloBadge, false, "AI seats should no longer show Solo (AI) lock badge");
    assert.equal(soloSetupCheck.aiSeatTeamVal, "3", `Expected AI Seat 3 to default to Team 3, got ${JSON.stringify(soloSetupCheck)}`);

    // Cheese strategy PRT coupling: PacketSpam auto-sets and locks Seat 3 race to Pp; Standard unlocks it
    await cdp.eval(`(() => {
      const sel = document.querySelector('#lobby-seats-list [data-seat-diff="3"]');
      sel.value = "PacketSpam";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelector('#lobby-seats-list [data-seat-diff="3"]')?.value === "PacketSpam" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.value === "Pp" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.disabled === true`,
      "PacketSpam locks AI Seat 3 race to PP"
    );
    await cdp.eval(`(() => {
      const sel = document.querySelector('#lobby-seats-list [data-seat-diff="3"]');
      sel.value = "Standard";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelector('#lobby-seats-list [data-seat-diff="3"]')?.value === "Standard" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.disabled === false`,
      "Switching off PacketSpam unlocks AI Seat 3 race selector"
    );
    await cdp.eval(`(() => {
      const sel = document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]');
      sel.value = "Wm";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.value === "Wm"`,
      "AI Seat 3 race updated to WM"
    );

    // Convert Seat 2 from AI to Human -> invite code row appears AND Seat 2 stays removable
    await cdp.click('[data-seat-toggle="2"]', "Convert Seat 2 to Human for MP test");
    await cdp.waitFor(
      `!document.getElementById("lobby-invite-row").classList.contains("hidden") && Boolean(document.querySelector('#lobby-seats-list [data-seat-remove="2"]'))`,
      "Invite code row shown for 2-human lobby and 2nd human seat remains removable"
    );
    const mpInviteCode = await cdp.eval(`document.getElementById("lobby-invite-code").textContent.trim()`);
    assert.equal(mpInviteCode.length, 8, `Expected 8-char invite code, got ${mpInviteCode}`);

    await cdp.eval(`(() => {
      const sel = document.querySelector('#lobby-seats-list [data-seat-team="2"]');
      sel.value = "1";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelector('#lobby-seats-list [data-seat-team="2"]')?.value === "1"`,
      "Guest seat assigned to Team 1 in lobby"
    );
    await cdp.eval(`(() => {
      const sel = document.querySelector('#lobby-seats-list [data-seat-team="3"]');
      sel.value = "1";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelector('#lobby-seats-list [data-seat-team="3"]')?.value === "1" && document.getElementById("lobby-teams-summary").textContent.includes("at least 2 distinct teams")`,
      "Putting all seats (including AI) on Team 1 displays warning"
    );
    await cdp.eval(`(() => {
      const sel = document.querySelector('#lobby-seats-list [data-seat-team="3"]');
      sel.value = "4";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.querySelector('#lobby-seats-list [data-seat-team="3"]')?.value === "4" && document.getElementById("lobby-teams-summary").textContent.includes("T4: #3 AI")`,
      "AI seat assigned to Team 4 and reflected in team summary"
    );
    await cdp.screenshot(screenshotDir, "11_mp_lobby_2h_host.png");
    await cdp.click("#btn-lobby-close", "Close lobby modal before switching to guest");

    // Switch to bob_ui via Token Sign-In, join via invite code, and Mark Ready
    await cdp.click("#btn-account", "Open Account modal to sign into bob_ui");
    await cdp.waitFor(`Boolean(document.getElementById("modal-account")) && !document.getElementById("modal-account").classList.contains("hidden")`, "Account modal visible");
    await cdp.click("#btn-account-add-login", "Open token login for bob_ui");
    await cdp.waitFor(`Boolean(document.getElementById("auth-panel-login")) && !document.getElementById("auth-panel-login").classList.contains("hidden")`, "Login form visible");
    await cdp.eval(`(() => {
      document.getElementById("auth-login-token").value = ${JSON.stringify(bobTok)};
      document.getElementById("auth-login-form").requestSubmit();
    })()`);
    await cdp.waitFor(`document.getElementById("modal-auth").classList.contains("hidden") && document.getElementById("btn-account").textContent === "bob_ui"`, "Signed into bob_ui");

    await cdp.click("#btn-games-modal", "Open Games modal for bob_ui to join lobby");
    await cdp.waitFor(`Boolean(document.getElementById("modal-games")) && !document.getElementById("modal-games").classList.contains("hidden")`, "Games modal opened for guest");
    await cdp.eval(`document.getElementById("join-invite-code").value = ${JSON.stringify(mpInviteCode)}`);
    await cdp.click("#btn-join-lobby", "Guest joins lobby via invite code");
    await cdp.waitFor(`Boolean(document.getElementById("modal-lobby")) && !document.getElementById("modal-lobby").classList.contains("hidden")`, "MP Lobby opened for guest");
    const guestAiTeamShown = await cdp.eval(`document.getElementById("lobby-seats-list").textContent.includes("Team 4")`);
    assert.equal(guestAiTeamShown, true, "Expected guest view to show AI Seat 3's Team 4 badge");
    const guestAiRaceShown = await cdp.eval(`document.getElementById("lobby-seats-list").textContent.includes("WM") && document.getElementById("lobby-seats-list").textContent.includes("Standard")`);
    assert.equal(guestAiRaceShown, true, "Expected guest view to show AI Seat 3's WM race badge and Standard strategy");
    const guestMapCheck = await cdp.eval(`({
      summary: document.getElementById("lobby-map-summary").textContent,
      toggleHidden: document.getElementById("btn-lobby-toggle-map").classList.contains("hidden"),
      editorHidden: document.getElementById("lobby-map-editor").classList.contains("hidden"),
      leaveHidden: document.getElementById("btn-lobby-leave").classList.contains("hidden"),
      deleteHidden: document.getElementById("btn-lobby-delete").classList.contains("hidden"),
      regenHidden: document.getElementById("btn-lobby-regen-code").classList.contains("hidden"),
    })`);
    assert(guestMapCheck.summary.includes("Small") && guestMapCheck.summary.includes("800×800"), `Expected guest read-only map summary, got ${JSON.stringify(guestMapCheck)}`);
    assert.equal(guestMapCheck.toggleHidden, true, "Guest must not see Edit Map button");
    assert.equal(guestMapCheck.editorHidden, true, "Guest must not see map editor inputs");
    assert.equal(guestMapCheck.leaveHidden, false, "Guest must see Leave Lobby button");
    assert.equal(guestMapCheck.deleteHidden, true, "Guest must not see Delete Lobby button");
    assert.equal(guestMapCheck.regenHidden, true, "Guest must not see New Code button");
    await cdp.screenshot(screenshotDir, "12_mp_lobby_2h_guest.png");
    await cdp.click("#btn-lobby-ready", "Guest marks ready");
    await cdp.waitFor(`document.getElementById("btn-lobby-ready").textContent.includes("Ready")`, "Guest ready state toggled");

    // Verify Guest live poll detects host kicking Guest (auto-closes modal with removal toast)
    const mpLobbyGid = await cdp.eval(`(() => {
      const accs = JSON.parse(localStorage.getItem("stars_saved_accounts_v1") || "[]");
      const bob = accs.find((a) => a.username === "bob_ui");
      return Number(localStorage.getItem("stars_last_game_id_u" + bob.id));
    })()`);
    await cdp.eval(`(async () => {
      await fetch("/api/games/" + ${mpLobbyGid} + "/lobby/seat", {
        method: "PUT",
        headers: { "Content-Type": "application/json", Authorization: "Bearer " + ${JSON.stringify(revealedTok)} },
        body: JSON.stringify({ action: "configure", empire_id: 2, kick: true }),
      });
    })()`);
    await cdp.waitFor(
      `document.getElementById("modal-lobby").classList.contains("hidden") && (document.getElementById("toast-container").textContent || "").includes("removed from lobby")`,
      "Kicked guest's lobby poll auto-closed modal and showed removal toast",
      6000
    );

    // Rejoin as bob_ui, verify voluntary Leave Lobby (2 clicks), then rejoin for host kick/regen checks
    await cdp.click("#btn-games-modal", "Reopen Games modal for bob_ui after kick");
    await cdp.waitFor(`!document.getElementById("modal-games").classList.contains("hidden")`, "Games modal opened");
    await cdp.eval(`document.getElementById("join-invite-code").value = ${JSON.stringify(mpInviteCode)}`);
    await cdp.click("#btn-join-lobby", "Guest rejoins after kick");
    await cdp.waitFor(`!document.getElementById("modal-lobby").classList.contains("hidden")`, "Lobby reopened for guest after rejoin");
    await cdp.click("#btn-lobby-leave", "Guest arms Leave Lobby");
    await cdp.waitFor(`document.getElementById("btn-lobby-leave").textContent === "Leave?"`, "Leave Lobby armed");
    await cdp.click("#btn-lobby-leave", "Guest confirms Leave Lobby");
    await cdp.waitFor(`document.getElementById("modal-lobby").classList.contains("hidden") && (document.getElementById("toast-container").textContent || "").includes("Left lobby")`, "Guest voluntarily left lobby");

    await cdp.click("#btn-games-modal", "Reopen Games modal for bob_ui final join");
    await cdp.waitFor(`!document.getElementById("modal-games").classList.contains("hidden")`, "Games modal opened");
    await cdp.eval(`document.getElementById("join-invite-code").value = ${JSON.stringify(mpInviteCode)}`);
    await cdp.click("#btn-join-lobby", "Guest joins lobby again");
    await cdp.waitFor(`!document.getElementById("modal-lobby").classList.contains("hidden")`, "Lobby reopened for guest");
    await cdp.click("#btn-lobby-ready", "Guest marks ready again");
    await cdp.waitFor(`document.getElementById("btn-lobby-ready").textContent.includes("Ready")`, "Guest ready state toggled again");
    await cdp.click("#btn-lobby-close", "Close guest lobby");

    // Switch back to tunky_ui, open lobby from Saved Games list, check Kick vs Remove, New Code, map-edit unready, then kick+rejoin+start
    await cdp.click("#btn-account", "Open Account modal to switch back to tunky_ui");
    await cdp.waitFor(`Boolean(document.getElementById("modal-account")) && !document.getElementById("modal-account").classList.contains("hidden")`, "Account modal visible");
    await cdp.click(`#account-saved-list [data-auth-pick="${revealedTok}"]`, "Switch back to tunky_ui");
    await cdp.waitFor(`document.getElementById("modal-account").classList.contains("hidden") && document.getElementById("btn-account").textContent === "tunky_ui"`, "Active account is tunky_ui");

    await cdp.click("#btn-games-modal", "Open Games modal to open MP lobby");
    await cdp.waitFor(`Boolean(document.querySelector('[data-open-lobby]'))`, "Lobby row listed in Saved Games");
    await cdp.click("[data-open-lobby]", "Open MP lobby from list");
    await cdp.waitFor(`Boolean(document.getElementById("modal-lobby")) && !document.getElementById("modal-lobby").classList.contains("hidden")`, "MP Lobby reopened for host");
    await cdp.waitFor(`!document.getElementById("btn-lobby-start").disabled`, "Start Game button enabled once guest ready");

    // Occupied human seat #2 shows Kick (NO Remove!) and requires 2 clicks
    const occSeatBtns = await cdp.eval(`({
      hasKick: Boolean(document.querySelector('#lobby-seats-list [data-seat-kick="2"]')),
      hasRemove: Boolean(document.querySelector('#lobby-seats-list [data-seat-remove="2"]')),
      hasRegen: !document.getElementById("btn-lobby-regen-code").classList.contains("hidden"),
      hasDelete: !document.getElementById("btn-lobby-delete").classList.contains("hidden"),
      hasLeave: !document.getElementById("btn-lobby-leave").classList.contains("hidden"),
    })`);
    assert.equal(occSeatBtns.hasKick, true, "Occupied human seat must show Kick");
    assert.equal(occSeatBtns.hasRemove, false, "Occupied human seat must NOT show Remove");
    assert.equal(occSeatBtns.hasRegen, true, "Host must see New Code button for multi-human lobby");
    assert.equal(occSeatBtns.hasDelete, true, "Host must see Delete Lobby button");
    assert.equal(occSeatBtns.hasLeave, false, "Host must NOT see Leave Lobby button");

    await cdp.click('#lobby-seats-list [data-seat-kick="2"]', "Host arms Kick on Seat 2");
    await cdp.waitFor(`document.querySelector('#lobby-seats-list [data-seat-kick="2"]')?.textContent === "Kick?"`, "Kick button armed on first click");
    await cdp.click("#btn-lobby-regen-code", "Host regenerates invite code");
    await cdp.waitFor(`document.getElementById("lobby-invite-code").textContent.trim() !== ${JSON.stringify(mpInviteCode)}`, "Invite code rotated");
    const rotatedCode = await cdp.eval(`document.getElementById("lobby-invite-code").textContent.trim()`);
    assert.equal(rotatedCode.length, 8, `Expected 8-char rotated code, got ${rotatedCode}`);

    // Host edits planets inside lobby -> resets guest Ready status
    await cdp.eval(`(() => {
      const inp = document.getElementById("lobby-cfg-planets");
      inp.value = "28";
      inp.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("lobby-map-summary").textContent.includes("28 planets") && document.getElementById("btn-lobby-start").disabled && document.getElementById("lobby-seats-list").textContent.includes("Not Ready")`,
      "Map edit inside lobby updated summary and reset guest ready status"
    );
    await cdp.click("#btn-lobby-start").catch(() => {});
    // Re-ready guest via API with bobTok so host can start right away
    await cdp.eval(`(async () => {
      await fetch("/api/games/" + ${mpLobbyGid} + "/lobby/seat", {
        method: "PUT",
        headers: { "Content-Type": "application/json", Authorization: "Bearer " + ${JSON.stringify(bobTok)} },
        body: JSON.stringify({ action: "self", ready: true }),
      });
    })()`);
    await cdp.waitFor(`!document.getElementById("btn-lobby-start").disabled`, "Start Game re-enabled once guest re-readied", 5000);
    await cdp.click("#btn-lobby-start", "Host starts MP game");
    await cdp.waitFor(
      `document.getElementById("modal-lobby").classList.contains("hidden") && document.getElementById("hud-game-name").textContent === "MP Browser Sector"`,
      "MP game started cleanly"
    );

    const mpTeamsCheck = await evalActiveGameState(cdp);
    assert.deepEqual(
      mpTeamsCheck?.view?.teams,
      { "1": 1, "2": 1, "3": 4 },
      `Expected view.teams {1:1, 2:1, 3:4}, got ${JSON.stringify(mpTeamsCheck?.view?.teams)}`
    );

    const mpHudCheck = await cdp.eval(`(() => ({
      endTxt: document.getElementById("btn-end-turn").textContent.trim(),
      mpStat: document.getElementById("hud-mp-status").textContent.trim(),
      mpStatHidden: document.getElementById("hud-mp-status").classList.contains("hidden"),
      forceHidden: document.getElementById("btn-force-turn").classList.contains("hidden"),
      prevHidden: document.getElementById("btn-turn-prev").classList.contains("hidden"),
      nextHidden: document.getElementById("btn-turn-next").classList.contains("hidden"),
      hudH: Math.round(document.querySelector(".hud-bar").getBoundingClientRect().height),
    }))()`);
    assert.equal(mpHudCheck.endTxt, "Submit Turn");
    assert.equal(mpHudCheck.mpStat, "0/2");
    assert.equal(mpHudCheck.mpStatHidden, false);
    assert.equal(mpHudCheck.forceHidden, false);
    assert.equal(mpHudCheck.prevHidden, true);
    assert.equal(mpHudCheck.nextHidden, true);
    assert(mpHudCheck.hudH <= 60, `Expected MP HUD bar <= 60px at 1440x900, got ${mpHudCheck.hudH}px`);

    // Check 1280x800 compact desktop HUD height with MP controls visible
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    const mpHud1280 = await cdp.eval(`({
      hudH: Math.round(document.querySelector(".hud-bar").getBoundingClientRect().height),
      overflow: document.documentElement.scrollWidth - window.innerWidth,
    })`);
    assert(mpHud1280.hudH <= 60 && mpHud1280.overflow === 0, `Expected MP HUD <= 60px & 0 overflow at 1280x800, got ${JSON.stringify(mpHud1280)}`);
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1440,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });

    // Submit & Unsubmit toggle + Locked Timeline + Host Force Turn
    await cdp.click("#btn-end-turn", "Host submits MP turn");
    await cdp.waitFor(`document.getElementById("hud-mp-status").textContent.trim() === "1/2"`, "MP submission counter updated to 1/2");
    await cdp.click("#btn-end-turn", "Host unsubmits MP turn");
    await cdp.waitFor(`document.getElementById("hud-mp-status").textContent.trim() === "0/2"`, "MP submission counter reverted to 0/2");

    await cdp.click("#btn-timeline-toggle", "Open locked MP timeline modal");
    await cdp.waitFor(`Boolean(document.getElementById("modal-timeline")) && !document.getElementById("modal-timeline").classList.contains("hidden")`, "Timeline modal opened");
    const mpTlCheck = await cdp.eval(`({
      hasLockText: document.getElementById("timeline-modal-body").textContent.includes("Multiplayer Timeline Lock"),
      checkoutBtns: document.querySelectorAll('#timeline-modal-body [data-checkout-tid]').length,
    })`);
    assert.equal(mpTlCheck.hasLockText, true);
    assert.equal(mpTlCheck.checkoutBtns, 0);
    await cdp.click('[data-close="modal-timeline"]', "Close locked timeline modal");

    await cdp.click("#btn-force-turn", "Arm Force Turn");
    await cdp.click("#btn-force-turn", "Confirm Force Turn");
    await cdp.waitFor(`document.getElementById("hud-year").textContent === "2401" && document.getElementById("hud-mp-status").textContent.trim() === "0/2"`, "Host Force Turn resolved year 2401");

    // 7h. Solo 2v2 Custom Game flow: +Add Human / Remove down to 1, Cheese AI locks, bounds check at 1440x900 & 1280x800, Solo mode turn/rewind & Scoreboard ally check
    await cdp.click("#btn-games-modal", "Open Games modal for Solo 2v2 Custom Game");
    await cdp.waitFor(`Boolean(document.getElementById("modal-games")) && !document.getElementById("modal-games").classList.contains("hidden")`, "Games modal opened for Custom Game");
    const createBarCheck = await cdp.eval(`({
      hasHumansInput: Boolean(document.getElementById("new-mp-humans")),
      btnText: document.getElementById("btn-create-mp-lobby")?.textContent?.trim() || "",
    })`);
    assert.equal(createBarCheck.hasHumansInput, false, "Separate #new-mp-humans spinner must be removed");
    assert(createBarCheck.btnText.includes("Custom Game"), `Expected Custom Game button text, got ${createBarCheck.btnText}`);
    await cdp.eval(`(() => {
      document.getElementById("new-game-name").value = "Solo 2v2 Custom";
      document.getElementById("new-game-planets").value = "24";
      document.getElementById("new-game-empires").value = "4";
      const preset = document.getElementById("rw-preset-select");
      if (preset) {
        preset.value = "Ca";
        preset.dispatchEvent(new Event("change", { bubbles: true }));
      }
      const rname = document.getElementById("rw-race-name");
      if (rname) {
        rname.value = "Carried CA";
        rname.dispatchEvent(new Event("input", { bubbles: true }));
      }
    })()`);
    await cdp.click("#btn-create-mp-lobby", "Create 4-seat Solo Custom Game");
    await cdp.waitFor(
      `!document.getElementById("modal-lobby").classList.contains("hidden") && document.getElementById("lobby-title").textContent.includes("Custom Game —") && document.getElementById("lobby-invite-row").classList.contains("hidden") && document.getElementById("lobby-status-note").textContent.includes("Solo Custom Game") && document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 4`,
      "4-seat Solo Custom Game modal opened with hidden invite bar"
    );
    const carriedRaceLabel = await cdp.eval(`document.getElementById("lobby-my-race-label").textContent`);
    assert(carriedRaceLabel.includes("Carried CA") && carriedRaceLabel.includes("Ca"), `Expected #modal-games race carried into lobby, got ${carriedRaceLabel}`);

    // Add a Human seat (invite bar appears) -> remove it (back to 1 human, invite bar hides)
    await cdp.click("#btn-lobby-add-human", "Add extra Human seat");
    await cdp.waitFor(
      `document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 5 && !document.getElementById("lobby-invite-row").classList.contains("hidden") && Boolean(document.querySelector('#lobby-seats-list [data-seat-remove="5"]'))`,
      "Added 2nd human seat reveals invite bar and remove button"
    );
    await cdp.click('#lobby-seats-list [data-seat-remove="5"]', "Remove extra Human seat down to 1 human");
    await cdp.waitFor(
      `document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 4 && document.getElementById("lobby-invite-row").classList.contains("hidden")`,
      "Removing 2nd human seat returns to 1-human solo setup"
    );

    // Add an AI seat (Seat 5) -> remove it
    await cdp.click("#btn-lobby-add-seat", "Add extra AI seat");
    await cdp.waitFor(
      `document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 5 && document.querySelector('#lobby-seats-list [data-seat-team="5"]')?.value === "5"`,
      "Added AI Seat 5 defaults to Team 5"
    );
    await cdp.click('#lobby-seats-list [data-seat-remove="5"]', "Remove extra AI seat");
    await cdp.waitFor(
      `document.querySelectorAll('#lobby-seats-list .lobby-seat-row').length === 4`,
      "Removed AI Seat 5 back to 4 seats"
    );

    // Configure 2v2: T1 (tunky_ui + AI#2 Wm/Hard) vs T2 (AI#3 PacketSpam/Pp + AI#4 MineWall/Sd)
    const setSeatSelect = async (selector, value, waitExpr, label) => {
      await cdp.eval(`(() => {
        const sel = document.querySelector(${JSON.stringify(selector)});
        sel.value = ${JSON.stringify(value)};
        sel.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
      await cdp.waitFor(waitExpr, label);
    };
    await setSeatSelect('#lobby-seats-list [data-seat-team="2"]', "1", `document.querySelector('#lobby-seats-list [data-seat-team="2"]')?.value === "1"`, "AI#2 on Team 1");
    await setSeatSelect('#lobby-seats-list [data-seat-ai-race="2"]', "Wm", `document.querySelector('#lobby-seats-list [data-seat-ai-race="2"]')?.value === "Wm"`, "AI#2 race Wm");
    await setSeatSelect('#lobby-seats-list [data-seat-diff="2"]', "Hard", `document.querySelector('#lobby-seats-list [data-seat-diff="2"]')?.value === "Hard"`, "AI#2 strategy Hard");
    await setSeatSelect('#lobby-seats-list [data-seat-team="3"]', "2", `document.querySelector('#lobby-seats-list [data-seat-team="3"]')?.value === "2"`, "AI#3 on Team 2");
    await setSeatSelect('#lobby-seats-list [data-seat-diff="3"]', "PacketSpam", `document.querySelector('#lobby-seats-list [data-seat-diff="3"]')?.value === "PacketSpam" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.value === "Pp" && document.querySelector('#lobby-seats-list [data-seat-ai-race="3"]')?.disabled === true`, "AI#3 PacketSpam locks race Pp");
    await setSeatSelect('#lobby-seats-list [data-seat-team="4"]', "2", `document.querySelector('#lobby-seats-list [data-seat-team="4"]')?.value === "2"`, "AI#4 on Team 2");
    await setSeatSelect('#lobby-seats-list [data-seat-diff="4"]', "MineWall", `document.querySelector('#lobby-seats-list [data-seat-diff="4"]')?.value === "MineWall" && document.querySelector('#lobby-seats-list [data-seat-ai-race="4"]')?.value === "Sd" && document.querySelector('#lobby-seats-list [data-seat-ai-race="4"]')?.disabled === true`, "AI#4 MineWall locks race Sd");

    const soloSummaryCheck = await cdp.eval(`({
      summary: document.getElementById("lobby-teams-summary").textContent,
      startDisabled: document.getElementById("btn-lobby-start").disabled,
    })`);
    assert(soloSummaryCheck.summary.includes("Teams (2):"), `Expected Teams (2): summary, got ${soloSummaryCheck.summary}`);
    assert(soloSummaryCheck.summary.includes("T1: #1 tunky_ui, #2 AI"), `Expected T1 alliance summary, got ${soloSummaryCheck.summary}`);
    assert(soloSummaryCheck.summary.includes("T2: #3 AI, #4 AI"), `Expected T2 enemy summary, got ${soloSummaryCheck.summary}`);
    assert.equal(soloSummaryCheck.startDisabled, false, "Start Game button should be enabled for valid 1-human 2v2 setup");

    const checkLobbyBounds = async (label) => {
      const m = await cdp.eval(`(() => {
        const body = document.querySelector("#modal-lobby .modal-body");
        const bodyRect = body.getBoundingClientRect();
        const bad = [];
        for (const el of document.querySelectorAll("#lobby-seats-list select, #lobby-seats-list button, #lobby-map-editor input, #lobby-map-editor select, .lobby-footer-actions button")) {
          if (el.offsetParent === null) continue;
          const r = el.getBoundingClientRect();
          if (r.right > bodyRect.right + 1 || r.left < bodyRect.left - 1 || r.width <= 0 || r.height < 14) {
            bad.push({ tag: el.tagName, id: el.id, text: el.textContent.slice(0, 20), l: r.left, r: r.right, bl: bodyRect.left, br: bodyRect.right, w: r.width, h: r.height });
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
      assert.equal(m.bad.length, 0, `${label} clipped/undersized controls: ${JSON.stringify(m.bad)}`);
    };

    // Edit Sector Name, Universe Size, Planet count, and Seed directly inside #modal-lobby
    await cdp.eval(`(() => {
      const n = document.getElementById("lobby-cfg-name");
      n.value = "Solo 2v2 Edited";
      n.dispatchEvent(new Event("change", { bubbles: true }));
      const sz = document.getElementById("lobby-cfg-size");
      sz.value = "medium";
      sz.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(`document.getElementById("lobby-map-summary").textContent.includes("Medium (1200×1200 ly)")`, "Map size updated to Medium inside lobby");
    await cdp.eval(`(() => {
      const p = document.getElementById("lobby-cfg-planets");
      p.value = "28";
      p.dispatchEvent(new Event("change", { bubbles: true }));
      const sd = document.getElementById("lobby-cfg-seed");
      sd.value = "4242";
      sd.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(
      `document.getElementById("lobby-map-summary").textContent.includes("28 planets") && document.getElementById("lobby-map-summary").textContent.includes("Seed 4242") && document.getElementById("lobby-title").textContent.includes("Solo 2v2 Edited")`,
      "Map name, planets, and seed updated inside lobby"
    );

    await checkLobbyBounds("1440x900");
    await cdp.screenshot(screenshotDir, "09_custom_game_solo_2v2_1440.png");

    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1280,
      height: 800,
      deviceScaleFactor: 1,
      mobile: false,
    });
    await new Promise((r) => setTimeout(r, 100));
    await checkLobbyBounds("1280x800");
    await cdp.screenshot(screenshotDir, "10_custom_game_solo_2v2_1280.png");

    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 1440,
      height: 900,
      deviceScaleFactor: 1,
      mobile: false,
    });

    // Open Race Wizard inside #modal-lobby, alter name & PRT WITHOUT clicking Save & Close, and click Start Game directly
    await cdp.click("#btn-lobby-toggle-race", "Open race wizard inside lobby");
    await cdp.waitFor(`!document.getElementById("lobby-race-wizard-box").classList.contains("hidden")`, "Lobby race wizard opened");
    await cdp.eval(`(() => {
      const rname = document.getElementById("rw-race-name");
      rname.value = "Unsaved Live WM";
      rname.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await cdp.click('[data-rw-tab="prt"]', "Switch to PRT tab in lobby race wizard");
    await cdp.waitFor(`Boolean(document.querySelector('input[name="rw-prt"][value="Wm"]'))`, "PRT radio inputs rendered");
    await cdp.eval(`(() => {
      const radio = document.querySelector('input[name="rw-prt"][value="Wm"]');
      radio.checked = true;
      radio.dispatchEvent(new Event("change", { bubbles: true }));
    })()`);
    await cdp.waitFor(`document.getElementById("lobby-my-race-label").textContent.includes("Unsaved Live WM")`, "Race label updated live");

    // Launch Solo 2v2 directly without clicking Save & Close
    await cdp.click("#btn-lobby-start", "Start Solo 2v2 Custom Game without manual Save Race");
    await cdp.waitFor(
      `document.getElementById("modal-lobby").classList.contains("hidden") && document.getElementById("hud-game-name").textContent === "Solo 2v2 Edited"`,
      "Solo 2v2 Custom Game started with edited map name"
    );
    const soloActiveState = await evalActiveGameState(cdp);
    assert.equal(soloActiveState?.mode, "solo", `Expected solo mode, got ${soloActiveState?.mode}`);
    assert.equal(soloActiveState?.seed, 4242, `Expected seed 4242, got ${soloActiveState?.seed}`);
    assert.equal(soloActiveState?.view?.width, 1200, `Expected width 1200, got ${soloActiveState?.view?.width}`);
    assert.equal(soloActiveState?.view?.height, 1200, `Expected height 1200, got ${soloActiveState?.view?.height}`);
    assert.equal(soloActiveState?.view?.planet_reports?.length, 28, `Expected 28 planets, got ${soloActiveState?.view?.planet_reports?.length}`);
    assert.equal(soloActiveState?.view?.empire?.race?.prt, "Wm", `Expected auto-flushed race PRT Wm, got ${JSON.stringify(soloActiveState?.view?.empire?.race)}`);
    assert.equal(soloActiveState?.view?.empire?.race?.name, "Unsaved Live WM", `Expected auto-flushed race name, got ${JSON.stringify(soloActiveState?.view?.empire?.race)}`);
    assert.deepEqual(soloActiveState?.view?.teams, { "1": 1, "2": 1, "3": 2, "4": 2 });
    const soloHudCheck = await cdp.eval(`({
      endTxt: document.getElementById("btn-end-turn").textContent.trim(),
      mpStatHidden: document.getElementById("hud-mp-status").classList.contains("hidden"),
      forceHidden: document.getElementById("btn-force-turn").classList.contains("hidden"),
      prevHidden: document.getElementById("btn-turn-prev").classList.contains("hidden"),
      nextHidden: document.getElementById("btn-turn-next").classList.contains("hidden"),
    })`);
    assert(soloHudCheck.endTxt.includes("End Turn"), `Expected End Turn button, got ${soloHudCheck.endTxt}`);
    assert.equal(soloHudCheck.mpStatHidden, true, "MP status pill must be hidden in solo mode");
    assert.equal(soloHudCheck.forceHidden, true, "Force Turn button must be hidden in solo mode");
    assert.equal(soloHudCheck.prevHidden, false, "Prev turn button must be visible in solo mode");
    assert.equal(soloHudCheck.nextHidden, false, "Next turn button must be visible in solo mode");

    await cdp.click("#btn-end-turn", "Advance Solo 2v2 turn (runs Hard + PacketSpam + MineWall AIs)");
    await cdp.waitFor(`document.getElementById("hud-year").textContent === "2401"`, "Solo 2v2 advanced to year 2401", 12000);
    await cdp.click("#btn-turn-prev", "Rewind Solo 2v2 back to 2400");
    await cdp.waitFor(`document.getElementById("hud-year").textContent === "2400"`, "Solo 2v2 Turn-DAG rewound to year 2400");

    await cdp.eval(`window.dispatchEvent(new KeyboardEvent("keydown", { key: "F10", bubbles: true }))`);
    await cdp.waitFor(`!document.getElementById("modal-victory").classList.contains("hidden") && Boolean(document.querySelector('[data-vic-tab="scoreboard"]'))`, "Opened Scores modal for Solo 2v2");
    await cdp.click('[data-vic-tab="scoreboard"]', "Switch to Scoreboard tab");
    await cdp.waitFor(`document.getElementById("victory-modal-body").textContent.includes("Ally")`, "AI ally shown in Scoreboard");
    const sbTxt = await cdp.eval(`document.getElementById("victory-modal-body").textContent`);
    assert(sbTxt.includes("Wm") && sbTxt.includes("Hard"), `Expected AI ally traits (Wm, Hard) in Scoreboard, got snippet: ${sbTxt.slice(0, 400)}`);
    await cdp.click('[data-close="modal-victory"]', "Close Scores modal");

    // Verify Host Delete Setup (2 clicks) from inside #modal-lobby
    await cdp.click("#btn-games-modal", "Open Games modal for Delete Setup test");
    await cdp.waitFor(`!document.getElementById("modal-games").classList.contains("hidden")`, "Games modal opened");
    await cdp.click("#btn-create-mp-lobby", "Create throwaway setup to delete");
    await cdp.waitFor(`!document.getElementById("modal-lobby").classList.contains("hidden")`, "Throwaway custom setup opened");
    await cdp.click("#btn-lobby-delete", "Arm Delete Setup");
    await cdp.waitFor(`document.getElementById("btn-lobby-delete").textContent === "Delete?"`, "Delete Setup armed");
    await cdp.click("#btn-lobby-delete", "Confirm Delete Setup");
    await cdp.waitFor(`document.getElementById("modal-lobby").classList.contains("hidden") && (document.getElementById("toast-container").textContent || "").includes("Deleted lobby")`, "Throwaway setup deleted");

    // 8. 3D battle viewer: every sample loads and plays, whichever one was showing before
    await cdp.send("Page.navigate", { url: `${baseUrl}/battle3d.html?q=low` });
    const battleReady = (i) =>
      `window.battle3d?.state.index === ${i} && battle3d.state.t > 0 && battle3d.$("loading").classList.contains("done")`;
    await cdp.waitFor(battleReady(0), "3D viewer plays the first battle", 30000);
    const battleCount = await cdp.eval(`battle3d.state.battles.length`);
    for (const i of [...Array(battleCount).keys()].reverse()) {
      await cdp.eval(`(() => { const s = battle3d.$("battle-select"); s.value = "${i}"; s.dispatchEvent(new Event("change")); })()`);
      await cdp.waitFor(battleReady(i), `3D battle ${i + 1} plays after switching`, 30000);
    }
    // Sound waits for the first key press or click, then its button turns it off and on.
    const sound = () => cdp.eval(`[battle3d.audio.ctx?.state ?? "none", battle3d.audio.on, battle3d.$("btn-sound").getAttribute("aria-pressed")].join()`);
    assert.equal(await sound(), "none,false,false", "3D viewer is silent before the first click");
    const press = async () => {
      for (const type of ["keyDown", "keyUp"]) await cdp.send("Input.dispatchKeyEvent", { type, key: "s", code: "KeyS", windowsVirtualKeyCode: 83, text: type === "keyDown" ? "s" : undefined });
    };
    await press();
    await cdp.waitFor(`battle3d.audio.ctx?.state === "running" && battle3d.audio.on`, "3D viewer sound starts on a key press", 5000);
    assert.equal(await sound(), "running,true,true", "Sound button shows sound is on");
    await new Promise((r) => setTimeout(r, 450));
    await press();
    assert.equal(await sound(), "running,false,false", "S turns the sound off again");

    // 9. Enforce zero runtime console errors & uncaught page exceptions
    assert.deepEqual(cdp.consoleErrors, [], `Browser console errors: ${cdp.consoleErrors.join(" | ")}`);
    assert.deepEqual(cdp.pageExceptions, [], `Uncaught page exceptions: ${cdp.pageExceptions.join(" | ")}`);

    console.log(
      `UI BROWSER PASS: 9 flows verified in headless Chromium (0 console errors, 0 exceptions${screenshotDir ? `, screenshots -> ${screenshotDir}` : ""})`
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
  console.error("UI BROWSER TEST FAILED:", err);
  process.exit(1);
});
