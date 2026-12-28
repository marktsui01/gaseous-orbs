// Page controller for the 3D battle viewer: loads battles, runs the clock, draws the HUD.
//
// URL options: ?battle=N  ?t=SECONDS  ?paused  ?view=cinematic|balanced|tactical  ?q=high|medium|low
import { escHtml } from "../api.js";
import { BattleAudio } from "./audio.js";
import { BattleScene, colorOf, VIEWS } from "./scene.js";
import { buildLog, describeFire, distance, drawDetails, drawLog, drawMap, pickOnMap } from "./tactical.js";
import { boardPos, buildTimeline, clamp, rateAt, stackPose, stackState, strengthAt } from "./timeline.js";

const $ = (id) => document.getElementById(id);
const params = new URLSearchParams(location.search);
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;

const state = {
  battles: [], catalog: null, index: 0, tl: null, scene: null,
  t: 0, seen: 0, playing: false, speed: 1, labels: true, map: true, log: null, showLog: false,
  selected: null, comps: new Map(), tags: [], chips: [], graph: null, caption: null,
};

// Sound is on unless the viewer turned it off, but it can only begin once they click or press a key.
const audio = new BattleAudio();
const saved = (value) => {
  try {
    if (value === undefined) return localStorage.getItem("battle3d.sound");
    localStorage.setItem("battle3d.sound", value);
  } catch {
    // Storage may be blocked; the choice then lasts until the page closes.
  }
  return null;
};
let wantSound = saved() !== "off";

const empireName = (id) => `Empire ${id}`;
const fmt = (n) => Number(n || 0).toLocaleString("en-US");

function fail(message) {
  $("loading").classList.remove("done");
  $("loading-text").innerHTML = `${escHtml(message)} <a href="/">Back to the game</a>`;
}

async function getJson(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url} returned ${res.status}`);
  return res.json();
}

async function boot() {
  const quality = params.get("q") || (matchMedia("(pointer: coarse)").matches ? "medium" : "high");
  if (!document.createElement("canvas").getContext("webgl2")) {
    fail("This browser can't draw 3D scenes (WebGL 2 is off).");
    return;
  }
  try {
    [state.battles, state.catalog] = await Promise.all([getJson("/samples/battles.json"), getJson("/api/catalog")]);
    state.scene = new BattleScene($("stage"), { quality, reducedMotion });
  } catch (err) {
    fail(`Couldn't load the battle: ${err.message}.`);
    return;
  }
  state.comps = new Map((state.catalog.components || []).map((c) => [c.id, c]));
  state.scene.onFreeChange = (on) => $("btn-camera").classList.toggle("hidden", !on);
  $("battle-select").innerHTML = state.battles
    .map((b, i) => `<option value="${i}">${escHtml(siteName(b))}, ${b.year}</option>`)
    .join("");
  bindControls();
  setView(VIEWS.includes(params.get("view")) ? params.get("view") : "balanced");
  await loadBattle(clamp(Number(params.get("battle")) || 0, 0, state.battles.length - 1));
  if (params.has("t")) seek(Number(params.get("t")) || 0);
  if (params.has("paused")) setPlaying(false);
  requestAnimationFrame(frame);
}

const siteName = (b) => b.planet_name || "Deep space";

async function loadBattle(i) {
  $("loading").classList.remove("done");
  setPlaying(false);
  // Let the loading screen paint before the heavy synchronous work.
  await new Promise((r) => setTimeout(r, 60));
  try {
    showBattle(i);
  } catch (err) {
    state.tl = null;
    fail(`Couldn't show this battle: ${err.message}.`);
    throw err;
  }
  $("loading").classList.add("done");
  setPlaying(true);
}

function showBattle(i) {
  state.index = i;
  const b = state.battles[i];
  $("battle-select").value = String(i);
  state.tl = buildTimeline(b, state.catalog);
  state.scene.load(state.tl, state.catalog);
  audio.load(state.tl);
  state.t = 0;
  state.seen = 0;
  state.caption = null;
  state.log = buildLog(state.tl, colorOf);
  state.selected = null;
  coverSide();
  $("site-year").textContent = `Year ${b.year}`;
  $("site-name").textContent = b.planet_name ? `Battle of ${b.planet_name}` : "Battle in deep space";
  $("forces").innerHTML = state.tl.empires
    .map((e) => `<li data-e="${e}" style="--c:${colorOf(e)}"><span class="who">${empireName(e)}</span><span class="n"></span><span class="bar"><i></i></span></li>`)
    .join("");
  $("labels").innerHTML = state.tl.stacks
    .map((s) => `<div class="tag" style="--c:${colorOf(s.empire)}"><b>${escHtml(s.design.name)}</b> <span></span><div class="bars"><i class="s"></i><i class="a"></i></div></div>`)
    .join("");
  state.tags = [...$("labels").children].map((el) => ({ el, count: el.querySelector("span"), s: el.querySelector(".s"), a: el.querySelector(".a"), width: el.offsetWidth + 14 }));
  bakeGraph();
  draw();
}

// ---- Clock ---------------------------------------------------------------------------------------

function setPlaying(on) {
  if (on && state.tl && state.t >= state.tl.duration - 0.05) seek(0);
  state.playing = on;
  $("btn-play").textContent = on ? "Pause" : "Play";
  updateSound();
}

/** Sound runs only while a battle is playing in a visible tab. */
function updateSound() {
  $("btn-sound").setAttribute("aria-pressed", String(wantSound && Boolean(audio.ctx)));
  if (!audio.ctx) return;
  if (wantSound && state.playing && !document.hidden) audio.start();
  else audio.stop();
}

function toggleSound(on) {
  wantSound = on;
  saved(on ? "on" : "off");
  if (on) audio.start();
  updateSound();
}

function seek(t) {
  state.t = clamp(t, 0, state.tl.duration);
  draw();
}

function setView(view) {
  state.scene.setView(view);
  document.body.dataset.view = view;
  for (const v of VIEWS) $(`view-${v}`).setAttribute("aria-pressed", String(v === view));
  if (state.tl) draw();
}

/** Tells the board camera when a panel covers the right-hand side. */
function coverSide() {
  const open = state.showLog || state.selected !== null;
  state.scene.lens.right = open && innerWidth > 720 ? 320 / innerWidth : 0;
}

/** Picks a stack to inspect; picking it again lets go. */
function select(i) {
  state.selected = i === state.selected ? null : i;
  state.scene.selected = state.selected;
  coverSide();
  draw();
}

function jumpRound(dir) {
  const rounds = state.tl.rounds;
  if (dir > 0) seek((rounds.find((r) => r.t > state.t + 0.05) || { t: state.tl.endT }).t);
  else seek(([...rounds].reverse().find((r) => r.t < state.t - 1) || { t: 0 }).t);
}

let last = 0;
let slowFrames = 0;
let fastFrames = 0;
function frame(now) {
  requestAnimationFrame(frame);
  const dt = Math.min(0.1, (now - last) / 1000 || 0);
  last = now;
  if (state.playing) {
    state.t = Math.min(state.tl.duration, state.t + dt * state.speed * (reducedMotion ? 1 : rateAt(state.tl, state.t)));
    if (state.t >= state.tl.duration) setPlaying(false);
    adaptQuality(dt);
  }
  if (document.hidden || !state.tl) return;
  draw();
  if (state.playing) audio.update(state.t, slowness(), (i) => state.scene.hear(i));
}

/** Trades resolution for smoothness when the device can't keep up. */
function adaptQuality(dt) {
  slowFrames = dt > 1 / 38 ? slowFrames + 1 : Math.max(0, slowFrames - 0.5);
  fastFrames = dt < 1 / 55 ? fastFrames + 1 : 0;
  const s = state.scene;
  if (slowFrames > 30 && s.pixelScale > 0.5) {
    s.pixelScale = Math.max(0.5, s.pixelScale * 0.82);
    s.resize();
    slowFrames = 0;
  } else if (fastFrames > 900 && s.pixelScale < 1) {
    s.pixelScale = Math.min(1, s.pixelScale * 1.12);
    s.resize();
    fastFrames = 0;
  }
}

// ---- Drawing -------------------------------------------------------------------------------------

/** 0 at normal speed, 1 in full slow motion. */
const slowness = () => (reducedMotion ? 0 : (1 - rateAt(state.tl, state.t)) / 0.72);

function draw() {
  const { tl, scene, t } = state;
  if (!tl) return;
  state.seen = Math.max(state.seen, t);
  const slow = slowness();
  scene.update(t);
  scene.render(slow);
  drawForces();
  drawLabels(slow);
  drawChips();
  drawCaption();
  drawGraph();
  const ctx = { tl, scene, t, colorOf, empireName, comps: state.comps, selected: state.selected };
  if (state.map && state.scene.view !== "cinematic") drawMap(ctx);
  drawDetails(ctx);
  drawLog(state.log, t, state.seen);
  const rd = [...tl.rounds].reverse().find((r) => r.t <= t);
  $("clock").textContent = !rd ? "Deployment" : t > tl.endT ? "Battle over" : `Round ${rd.round}`;
  const next = scene.fireAt(t);
  const f = next && next.launch <= t ? next : null;
  $("log-line").textContent = f ? describeFire(tl, f, empireName) : "";
  $("outcome").classList.toggle("hidden", t < tl.endT + 1.6);
  if (t >= tl.endT + 1.6 && !$("outcome").dataset.ready) drawOutcome();
  if (t < tl.endT + 1.6) delete $("outcome").dataset.ready;
}

function drawForces() {
  for (const li of $("forces").children) {
    const s = strengthAt(state.tl, Number(li.dataset.e), state.t);
    const html = `${s.ships}<small> / ${s.total} ships</small>`;
    const n = li.querySelector(".n");
    if (n.dataset.v !== html) {
      n.innerHTML = html;
      n.dataset.v = html;
    }
    li.querySelector("i").style.width = `${(s.frac * 100).toFixed(1)}%`;
    li.classList.toggle("out", s.hp === 0);
  }
}

/**
 * Names the stacks. Over the board every stack gets a full tag. In close-ups only the two sides of the
 * exchange (and a picked stack) do; the rest get just a name, and only where there is room. Phones leave
 * out the bars except for those involved.
 */
function drawLabels(slow) {
  const { tl, scene, t } = state;
  $("labels").style.opacity = state.labels ? String(1 - slow * 0.8) : "0";
  const placed = (state.placed = []);
  if (!state.labels) return;
  const panels = [$("intel"), $("board-map")].map((el) => el.getBoundingClientRect()); // on phones the map sits apart
  const fire = scene.fireAt(t);
  const lead = (i) => (i === state.selected ? 3 : fire && i === fire.a ? 2 : fire && i === fire.b ? 1 : 0);
  const spots = state.tags.map((tag, i) => {
    const s = tl.stacks[i];
    const st = stackState(s, t);
    const live = scene.live.stacks[i];
    const p = stackPose(scene.live, live, t);
    const top = p.y + (live.block[1] + 0.8) * p.mag;
    const shown = st.onField && t > s.warpIn + 0.5 && t < tl.endT + 1;
    return { i, tag, s, st, at: shown ? scene.project(p.x, top, p.z) : null, climb: scene.overview || !fire || lead(i) > 0 };
  });
  spots.sort((a, b) => lead(b.i) - lead(a.i) || b.s.value * b.s.count - a.s.value * a.s.count);
  const roomy = innerWidth > 720;
  for (const { i, tag, s, st, at, climb } of spots) {
    const full = climb && (roomy || lead(i) > 0);
    const half = tag.width / 2;
    const h = full ? 34 : 20;
    const clash = (y) => placed.find((q) => Math.abs(q.x - at.x) < q.half + half + 8 && y > q.y - q.h - 2 && y - h < q.y + 2);
    let y = at?.y;
    let hit = at && clash(y);
    // Tags that matter climb until they are clear; the others simply give way.
    for (let g = 0; hit && climb && g < 7; g++) {
      y = hit.y - hit.h - 3;
      hit = clash(y);
    }
    const covered = at && panels.some((r) => r.width && at.x + half > r.left && at.x - half < r.right && y > r.top && y - h < r.bottom);
    const show = Boolean(at && !hit && !covered);
    tag.el.classList.toggle("off", !show);
    tag.el.classList.toggle("minor", !full);
    tag.el.classList.toggle("picked", i === state.selected);
    if (!show) continue;
    placed.push({ x: at.x, y, h, half });
    tag.el.style.transform = `translate(${at.x.toFixed(1)}px, ${y.toFixed(1)}px) translate(-50%, -100%)`;
    tag.count.textContent = s.count > 1 ? `×${st.alive}` : "";
    tag.s.style.setProperty("--w", `${s.maxShields ? (st.shields / s.maxShields) * 100 : 0}%`);
    tag.a.style.setProperty("--w", `${(st.armor / s.maxArmor) * 100}%`);
  }
}

/** Distance read-outs on the firing lines, while the board is in view. */
function drawChips() {
  const { tl, scene, t } = state;
  const live = scene.overview && scene.boardLevel > 0.5 ? tl.fires
    .filter((f, i, all) => t > f.launch - 0.1 && t < f.end + 0.5 && !all.slice(0, i).some((g) => g.a === f.a && g.b === f.b && g.reach === f.reach && t < g.end + 0.5 && t > g.launch - 0.1))
    .slice(-state.chips.length) : [];
  // Tags hang above their anchor; keep the read-outs off them.
  const placed = state.placed.map((q) => ({ x: q.x, y: q.y - 17 }));
  state.chips.forEach((el, k) => {
    const f = live[k];
    const [a, b] = f ? [f.a, f.b].map((i) => boardPos(tl.stacks[i], t)) : [];
    const at = f ? scene.projectBoard((a.x + b.x) / 2, (a.y + b.y) / 2) : null;
    el.style.display = at ? "" : "none";
    if (!at) return;
    el.style.setProperty("--c", colorOf(tl.stacks[f.a].empire));
    while (placed.some((q) => Math.abs(q.x - at.x) < 170 && Math.abs(q.y - at.y) < 24)) at.y += 25;
    placed.push(at);
    el.style.transform = `translate(${at.x.toFixed(1)}px, ${at.y.toFixed(1)}px) translate(-50%, -50%)`;
    const text = distance(f);
    if (el.textContent !== text) el.textContent = text;
  });
}

function drawCaption() {
  const { tl, t } = state;
  const rank = { wiped: 3, first: 2, escape: 1, kill: 0 };
  const live = tl.captions.filter((c) => t >= c.t && t < c.t + 1.9).sort((a, b) => rank[b.kind] - rank[a.kind])[0];
  const el = $("caption");
  if (!live) {
    el.style.opacity = "0";
    state.caption = null;
    return;
  }
  if (state.caption !== live) {
    state.caption = live;
    const by = live.by !== undefined ? tl.stacks[live.by] : null;
    const victim = tl.stacks[live.stack];
    const sub = live.kind === "first"
      ? `${escHtml(by.design.name)} strikes ${escHtml(victim.design.name)}`
      : by ? `by ${escHtml(by.design.name)}, ${empireName(by.empire)}` : empireName(victim.empire);
    el.innerHTML = `${escHtml(live.text)}<small>${sub}</small>`;
  }
  const age = t - live.t;
  el.style.opacity = String(clamp(age / 0.12, 0, 1) * clamp((1.9 - age) / 0.5, 0, 1));
}

function drawOutcome() {
  const { tl } = state;
  const { winner_empire: winner, salvage } = tl.replay;
  $("outcome").dataset.ready = "1";
  const holding = new Set(tl.stacks.filter((s) => stackState(s, tl.duration).onField).map((s) => s.empire));
  $("outcome-title").textContent = winner ? `${empireName(winner)} holds the field` : holding.size > 1 ? "No side wins" : "Nobody holds the field";
  $("outcome-title").style.color = winner ? colorOf(winner) : "";
  $("outcome-table").innerHTML = `<tr><th>Fleet</th><th>Brought</th><th>Lost</th><th>Escaped</th></tr>${tl.empires
    .map((e) => {
      const mine = tl.stacks.filter((s) => s.empire === e);
      const sum = (fn) => mine.reduce((m, s) => m + fn(s), 0);
      const alive = (s) => stackState(s, tl.duration).alive;
      return `<tr><td style="color:${colorOf(e)}">${empireName(e)}</td><td>${sum((s) => s.count)}</td><td>${sum((s) => s.count - alive(s))}</td><td>${sum((s) => (s.warpOut < Infinity ? alive(s) : 0))}</td></tr>`;
    })
    .join("")}`;
  $("outcome-salvage").textContent = `Salvage: ${fmt(salvage?.ironium)} ironium, ${fmt(salvage?.boranium)} boranium, ${fmt(salvage?.germanium)} germanium`;
}

// ---- Strength graph, which doubles as the scrubber ------------------------------------------------

function bakeGraph() {
  const { tl } = state;
  const N = 400;
  state.graph = { N, series: tl.empires.map((e) => ({ color: colorOf(e), hp: Array.from({ length: N + 1 }, (_, i) => strengthAt(tl, e, (i / N) * tl.duration).hp) })) };
  state.graph.peak = Math.max(...state.graph.series.flatMap((s) => s.hp), 1);
}

function drawGraph() {
  const { tl, t, seen, graph } = state;
  const c = $("graph");
  const dpr = Math.min(2, devicePixelRatio || 1);
  const [w, h] = [c.clientWidth, c.clientHeight];
  if (c.width !== Math.round(w * dpr)) {
    c.width = Math.round(w * dpr);
    c.height = Math.round(h * dpr);
  }
  const g = c.getContext("2d");
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, h);
  const X = (time) => (time / tl.duration) * w;
  const base = h - 5;
  // Round ticks span the whole track; results stay hidden until you have watched that far.
  g.fillStyle = "rgba(190, 210, 235, 0.16)";
  for (const r of tl.rounds) g.fillRect(X(r.t), 0, 1, base);
  g.fillStyle = "rgba(190, 210, 235, 0.22)";
  g.fillRect(0, base, w, 2);
  g.save();
  g.beginPath();
  g.rect(0, 0, X(seen), h);
  g.clip();
  for (const s of graph.series) {
    const path = new Path2D();
    s.hp.forEach((v, i) => {
      const [x, y] = [(i / graph.N) * w, base - (v / graph.peak) * (base - 8)];
      if (i) path.lineTo(x, y);
      else path.moveTo(x, y);
    });
    g.strokeStyle = s.color;
    g.lineWidth = 2;
    g.stroke(path);
    path.lineTo(w, base);
    path.lineTo(0, base);
    g.globalAlpha = 0.13;
    g.fillStyle = s.color;
    g.fill(path);
    g.globalAlpha = 1;
  }
  for (const f of tl.fires) {
    if (!f.kills) continue;
    g.fillStyle = colorOf(tl.stacks[f.b].empire);
    const x = X(f.end);
    const r = f.wiped ? 4.5 : 2.8;
    g.beginPath();
    g.moveTo(x, base + 1 - r);
    g.lineTo(x + r, base + 1);
    g.lineTo(x, base + 1 + r);
    g.lineTo(x - r, base + 1);
    g.fill();
  }
  g.restore();
  g.fillStyle = "#fff";
  g.fillRect(X(t) - 1, 0, 2, h);
  c.setAttribute("aria-valuemax", String(Math.round(tl.duration)));
  c.setAttribute("aria-valuenow", String(Math.round(t)));
}

// ---- Input ---------------------------------------------------------------------------------------

function bindControls() {
  const toggle = (id, on) => $(id).setAttribute("aria-pressed", String(on));
  let soundBegan = -1e9;
  const beginSound = () => {
    if (wantSound && !audio.ctx && audio.start()) soundBegan = performance.now();
    updateSound();
  };
  addEventListener("pointerup", beginSound);
  addEventListener("keydown", beginSound);
  document.addEventListener("visibilitychange", updateSound);

  const actions = {
    play: () => setPlaying(!state.playing),
    camera: () => {
      state.scene.setFree(false);
      draw();
    },
    map: () => {
      state.map = !state.map;
      toggle("btn-map", state.map);
      $("board-map").classList.toggle("hidden", !state.map);
      draw();
    },
    log: () => {
      state.showLog = !state.showLog;
      toggle("btn-log", state.showLog);
      $("log").classList.toggle("hidden", !state.showLog);
      state.log.now = -1;
      coverSide();
      draw();
    },
    // The first click anywhere starts sound; if it was on this button, leave it on.
    sound: () => toggleSound(performance.now() - soundBegan < 400 || !wantSound || !audio.ctx),
    labels: () => toggle("btn-labels", (state.labels = !state.labels)),
    full: () => (document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen?.()),
  };
  $("btn-play").onclick = actions.play;
  $("btn-camera").onclick = actions.camera;
  $("btn-labels").onclick = actions.labels;
  $("btn-sound").onclick = actions.sound;
  $("btn-map").onclick = actions.map;
  $("btn-log").onclick = actions.log;
  $("btn-close").onclick = () => select(null);
  for (const v of VIEWS) $(`view-${v}`).onclick = () => setView(v);
  $("btn-full").onclick = actions.full;
  $("btn-prev").onclick = () => jumpRound(-1);
  $("btn-next-round").onclick = () => jumpRound(1);
  $("btn-again").onclick = () => {
    seek(0);
    setPlaying(true);
  };
  $("btn-next").onclick = () => loadBattle((state.index + 1) % state.battles.length);
  $("battle-select").onchange = (e) => {
    e.target.blur();
    loadBattle(Number(e.target.value));
  };
  $("speed").onchange = (e) => {
    state.speed = Number(e.target.value);
    e.target.blur();
  };

  state.chips = [...$("chips").children];
  // A click that isn't a drag picks the stack under it.
  let down = null;
  $("stage").addEventListener("pointerdown", (e) => (down = { x: e.clientX, y: e.clientY }));
  $("stage").addEventListener("pointerup", (e) => {
    if (!down || Math.hypot(e.clientX - down.x, e.clientY - down.y) > 6) return;
    const i = state.scene.pick(e.clientX, e.clientY, state.t);
    if (i !== null || state.selected !== null) select(i);
  });
  $("map").addEventListener("click", (e) => {
    const i = pickOnMap(state.tl, state.t, e.offsetX, e.offsetY);
    if (i !== null || state.selected !== null) select(i);
  });
  $("log-list").addEventListener("click", (e) => {
    const row = state.log.rows[e.target.closest("button")?.dataset.i];
    if (row) seek(row.go ?? row.t);
  });

  const graph = $("graph");
  const scrub = (e) => {
    const r = graph.getBoundingClientRect();
    seek(((e.clientX - r.left) / r.width) * state.tl.duration);
  };
  graph.addEventListener("pointerdown", (e) => {
    graph.setPointerCapture(e.pointerId);
    scrub(e);
  });
  graph.addEventListener("pointermove", (e) => {
    if (graph.hasPointerCapture(e.pointerId)) scrub(e);
  });

  const keys = {
    " ": actions.play, c: actions.camera, l: actions.labels, s: actions.sound, m: actions.map, b: actions.log, f: actions.full,
    1: () => setView("cinematic"), 2: () => setView("balanced"), 3: () => setView("tactical"), Escape: () => select(null),
    "[": () => jumpRound(-1), "]": () => jumpRound(1),
    ArrowLeft: () => seek(state.t - 2), ArrowRight: () => seek(state.t + 2),
    Home: () => seek(0), End: () => seek(state.tl.duration),
  };
  addEventListener("keydown", (e) => {
    if (e.ctrlKey || e.metaKey || e.altKey || e.target.tagName === "SELECT") return;
    if (e.key === " " && e.target.tagName === "BUTTON") return;
    const fn = keys[e.key.length === 1 ? e.key.toLowerCase() : e.key];
    if (!fn || !state.tl) return;
    e.preventDefault();
    fn();
  });

  addEventListener("resize", () => {
    state.scene.resize();
    coverSide();
  });

  // Hide the controls while watching undisturbed.
  let idle = 0;
  const wake = () => {
    document.body.classList.remove("idle");
    clearTimeout(idle);
    idle = setTimeout(() => {
      if (state.playing && state.t < state.tl.endT && !document.activeElement?.matches("select, #graph")) document.body.classList.add("idle");
    }, 3500);
  };
  for (const ev of ["pointermove", "pointerdown", "keydown"]) addEventListener(ev, wake);
  wake();
}

// Used by automated checks to jump to exact moments.
window.battle3d = { state, audio, seek, setPlaying, loadBattle, setView, select };
boot();
