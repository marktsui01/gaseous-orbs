// Page controller for the 3D battle viewer: loads battles, runs the clock, draws the HUD.
//
// URL options: ?battle=N  ?t=SECONDS  ?paused  ?q=high|medium|low
import { escHtml } from "../api.js";
import { BattleScene, colorOf } from "./scene.js";
import { buildTimeline, clamp, rateAt, stackPose, stackState, strengthAt } from "./timeline.js";

const $ = (id) => document.getElementById(id);
const params = new URLSearchParams(location.search);
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;

const state = {
  battles: [], catalog: null, index: 0, tl: null, scene: null,
  t: 0, seen: 0, playing: false, speed: 1, labels: true, tags: [], graph: null, caption: null,
};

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
  state.scene.onFreeChange = (on) => $("btn-camera").setAttribute("aria-pressed", String(!on));
  $("battle-select").innerHTML = state.battles
    .map((b, i) => `<option value="${i}">${escHtml(siteName(b))}, ${b.year}</option>`)
    .join("");
  bindControls();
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
  state.index = i;
  const b = state.battles[i];
  $("battle-select").value = String(i);
  state.tl = buildTimeline(b, state.catalog);
  state.scene.load(state.tl, state.catalog);
  state.t = 0;
  state.seen = 0;
  state.caption = null;
  $("site-year").textContent = `Year ${b.year}`;
  $("site-name").textContent = b.planet_name ? `Battle of ${b.planet_name}` : "Battle in deep space";
  $("forces").innerHTML = state.tl.empires
    .map((e) => `<li data-e="${e}" style="--c:${colorOf(e)}"><span class="who">${empireName(e)}</span><span class="n"></span><span class="bar"><i></i></span></li>`)
    .join("");
  $("labels").innerHTML = state.tl.stacks
    .map((s) => `<div class="tag" style="--c:${colorOf(s.empire)}"><b>${escHtml(s.design.name)}</b> <span></span><div class="bars"><i class="s"></i><i class="a"></i></div></div>`)
    .join("");
  state.tags = [...$("labels").children].map((el) => ({ el, count: el.querySelector("span"), s: el.querySelector(".s"), a: el.querySelector(".a") }));
  bakeGraph();
  draw();
  $("loading").classList.add("done");
  setPlaying(true);
}

// ---- Clock ---------------------------------------------------------------------------------------

function setPlaying(on) {
  if (on && state.tl && state.t >= state.tl.duration - 0.05) seek(0);
  state.playing = on;
  $("btn-play").textContent = on ? "Pause" : "Play";
}

function seek(t) {
  state.t = clamp(t, 0, state.tl.duration);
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
  const dt = Math.min(0.1, (now - last) / 1000 || 0);
  last = now;
  if (state.playing) {
    state.t = Math.min(state.tl.duration, state.t + dt * state.speed * (reducedMotion ? 1 : rateAt(state.tl, state.t)));
    if (state.t >= state.tl.duration) setPlaying(false);
    adaptQuality(dt);
  }
  if (!document.hidden) draw();
  requestAnimationFrame(frame);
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

function draw() {
  const { tl, scene, t } = state;
  if (!tl) return;
  state.seen = Math.max(state.seen, t);
  const slow = reducedMotion ? 0 : (1 - rateAt(tl, t)) / 0.72;
  scene.update(t);
  scene.render(slow);
  drawForces();
  drawLabels(slow);
  drawCaption();
  drawGraph();
  const rd = [...tl.rounds].reverse().find((r) => r.t <= t);
  $("clock").textContent = !rd ? "Deployment" : t > tl.endT ? "Battle over" : `Round ${rd.round}`;
  const f = [...tl.fires].reverse().find((x) => x.launch <= t && t < x.end + 1.2);
  $("log-line").textContent = f ? describe(f) : "";
  $("outcome").classList.toggle("hidden", t < tl.endT + 1.6);
  if (t >= tl.endT + 1.6 && !$("outcome").dataset.ready) drawOutcome();
  if (t < tl.endT + 1.6) delete $("outcome").dataset.ready;
}

function describe(f) {
  const { stacks } = state.tl;
  const dmg = [f.shieldDmg && `${fmt(f.shieldDmg)} shields`, f.armorDmg && `${fmt(f.armorDmg)} armour`].filter(Boolean).join(" and ");
  const hits = f.torp ? ` ${f.hits} of ${f.shots} hit.` : "";
  const kills = f.kills ? ` ${f.kills} ${f.kills > 1 ? "ships" : "ship"} destroyed.` : "";
  const who = (i) => `${empireName(stacks[i].empire)}'s ${stacks[i].design.name}`;
  return `${who(f.a)} fires ${f.weapon} at ${who(f.b)}.${hits}${dmg ? ` ${dmg} damage.` : ""}${kills}`;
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

function drawLabels(slow) {
  const { tl, scene, t } = state;
  $("labels").style.opacity = state.labels ? String(1 - slow * 0.8) : "0";
  if (!state.labels) return;
  const placed = [];
  state.tags.forEach((tag, i) => {
    const s = tl.stacks[i];
    const st = stackState(s, t);
    const p = stackPose(tl, s, t);
    const at = st.onField && t > s.warpIn + 0.5 && t < tl.endT + 1 ? scene.project(p.x, p.y + scene.info[i].half[1] * 1.6 + 1.6, p.z) : null;
    tag.el.style.display = at ? "" : "none";
    if (!at) return;
    if (at.x < 300 && at.y < 225) {
      tag.el.style.display = "none"; // keep clear of the force summary
      return;
    }
    // Nudge labels upward until they no longer overlap.
    let y = at.y;
    for (let g = 0; g < 6; g++) {
      const clash = placed.find((q) => Math.abs(q.x - at.x) < 150 && Math.abs(q.y - y) < 34);
      if (!clash) break;
      y = clash.y - 35;
    }
    placed.push({ x: at.x, y });
    tag.el.style.transform = `translate(${at.x.toFixed(1)}px, ${y.toFixed(1)}px) translate(-50%, -100%)`;
    tag.count.textContent = s.count > 1 ? `×${st.alive}` : "";
    tag.s.style.setProperty("--w", `${s.maxShields ? (st.shields / s.maxShields) * 100 : 0}%`);
    tag.a.style.setProperty("--w", `${(st.armor / s.maxArmor) * 100}%`);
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
  $("outcome-title").textContent = winner ? `${empireName(winner)} holds the field` : "Neither side breaks";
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
  const actions = {
    play: () => setPlaying(!state.playing),
    camera: () => state.scene.setFree(!state.scene.free),
    labels: () => toggle("btn-labels", (state.labels = !state.labels)),
    grid: () => {
      state.scene.setGrid(!state.scene.showGrid);
      toggle("btn-grid", state.scene.showGrid);
    },
    full: () => (document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen?.()),
  };
  $("btn-play").onclick = actions.play;
  $("btn-camera").onclick = actions.camera;
  $("btn-labels").onclick = actions.labels;
  $("btn-grid").onclick = actions.grid;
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
    " ": actions.play, c: actions.camera, l: actions.labels, g: actions.grid, f: actions.full,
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

  addEventListener("resize", () => state.scene.resize());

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
window.battle3d = { state, seek, setPlaying, loadBattle };
boot();
