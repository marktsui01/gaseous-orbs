// The tactical read-outs around the 3D scene: a live map of the combat board, details of a picked
// stack, and a battle log that only ever shows what has already happened on screen.
import { escHtml } from "../api.js";
import { boardPos, clamp, stackPose, stackState, targetOf } from "./timeline.js";

const $ = (id) => document.getElementById(id);
const fmt = (n) => Number(n || 0).toLocaleString("en-US");
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

/** Combat distance in squares: a diagonal step counts as one. */
export function squaresApart(a, b) {
  return Math.max(Math.abs(Math.round(a.x) - Math.round(b.x)), Math.abs(Math.round(a.y) - Math.round(b.y)));
}

export function describeFire(tl, f, empireName) {
  const who = (i) => `${empireName(tl.stacks[i].empire)}'s ${tl.stacks[i].design.name}`;
  const dmg = [f.shieldDmg && `${fmt(f.shieldDmg)} shields`, f.armorDmg && `${fmt(f.armorDmg)} armour`].filter(Boolean).join(" and ");
  const hits = f.torp ? ` ${f.hits} of ${f.shots} hit.` : "";
  const kills = f.kills ? ` ${plural(f.kills, "ship")} destroyed.` : "";
  return `${who(f.a)} fires ${f.weapon} at ${who(f.b)}, ${distance(f)}.${hits}${dmg ? ` ${dmg} damage.` : ""}${kills}`;
}

export const distance = (f) => (f.dist === 0 ? "same square" : `${plural(f.dist, "square")} away`) + (f.reach === null ? "" : ` (reach ${f.reach})`);

// ---- Map -----------------------------------------------------------------------------------------

const SIZES = { capital: 7.5, cruiser: 6, bomber: 5.5, escort: 4.6, utility: 5, starbase: 7 };

/** Draws the board from straight above: x runs right and y runs down, as in the 3D board view. */
export function drawMap({ tl, scene, t, colorOf, selected }) {
  const c = $("map");
  const w = c.clientWidth;
  if (!w) return;
  const dpr = Math.min(2, devicePixelRatio || 1);
  if (c.width !== Math.round(w * dpr)) c.width = c.height = Math.round(w * dpr);
  const g = c.getContext("2d");
  const pad = 13;
  const q = (w - pad) / 10;
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.clearRect(0, 0, w, w);
  const at = (p) => [pad + (p.x + 0.5) * q, (p.y + 0.5) * q];

  g.strokeStyle = "rgba(150, 185, 225, 0.2)";
  g.lineWidth = 1;
  g.beginPath();
  for (let i = 0; i <= 10; i++) {
    const v = Math.min(Math.round(i * q) + 0.5, 10 * q - 0.5);
    g.moveTo(pad + v, 0);
    g.lineTo(pad + v, 10 * q);
    g.moveTo(pad, v);
    g.lineTo(w, v);
  }
  g.stroke();
  g.fillStyle = "rgba(190, 208, 230, 0.75)";
  g.font = "9px Inter, system-ui, sans-serif";
  g.textAlign = "center";
  g.textBaseline = "middle";
  for (let i = 0; i < 10; i++) {
    g.fillText(String(i), pad + (i + 0.5) * q, w - pad / 2);
    g.fillText(String(i), pad / 2 - 1, (i + 0.5) * q);
  }

  g.save();
  g.beginPath();
  g.rect(pad, 0, 10 * q, 10 * q);
  g.clip();
  // What the 3D camera is looking at.
  if (scene.view !== "tactical" || scene.free) {
    const cam = scene.camera;
    const [cx, cy] = at(scene.toBoard(cam.position));
    const e = cam.matrixWorld.elements;
    const dir = Math.atan2(-e[10], -e[8]);
    const half = Math.atan(Math.tan((cam.fov * Math.PI) / 360) * cam.aspect);
    const grad = g.createRadialGradient(cx, cy, 0, cx, cy, w * 0.75);
    grad.addColorStop(0, "rgba(255, 255, 255, 0.26)");
    grad.addColorStop(1, "rgba(255, 255, 255, 0)");
    g.fillStyle = grad;
    g.beginPath();
    g.moveTo(cx, cy);
    g.arc(cx, cy, w * 1.5, dir - half, dir + half);
    g.fill();
  }

  const focus = scene.focusAt(t);
  const live = tl.stacks.map((s, i) => ({ s, i, st: stackState(s, t), p: boardPos(s, t) }));
  const zone = (i, k) => {
    const r = scene.info[i].ranges;
    const [x, y] = at(live[i].p);
    g.strokeStyle = g.fillStyle = colorOf(tl.stacks[i].empire);
    for (const [on, range, dash] of [[r.hasTorp, r.torpRange, [4, 3]], [r.hasBeam, r.beamRange, []]]) {
      if (!on) continue;
      const h = (range + 0.5) * q;
      g.globalAlpha = 0.13 * k;
      g.fillRect(x - h, y - h, h * 2, h * 2);
      g.globalAlpha = 0.9 * k;
      g.setLineDash(dash);
      g.strokeRect(x - h, y - h, h * 2, h * 2);
    }
    g.setLineDash([]);
    g.globalAlpha = 1;
  };
  if (focus !== null && live[focus].st.onField) zone(focus, 1);

  for (const f of tl.fires) {
    if (t < f.launch - 0.1 || t > f.end + 0.3) continue;
    g.strokeStyle = colorOf(tl.stacks[f.a].empire);
    g.lineWidth = 1.8;
    g.beginPath();
    g.moveTo(...at(live[f.a].p));
    g.lineTo(...at(live[f.b].p));
    g.stroke();
  }

  const shared = new Map();
  for (const { s, i, st, p } of live) {
    if (t < s.warpIn) continue;
    const dead = st.alive === 0;
    const since = dead ? t - s.destroyedT : 0;
    if ((dead && since > 3) || (!dead && !st.onField)) continue;
    // Stacks in one square sit side by side.
    const key = `${Math.round(p.x)},${Math.round(p.y)}`;
    const n = shared.get(key) || 0;
    shared.set(key, n + 1);
    const [bx, by] = at(p);
    const [x, y] = [bx + (n % 2 ? 1 : -1) * Math.ceil(n / 2) * 7, by + (n > 1 ? 6 : 0)];
    const color = colorOf(s.empire);
    if (dead) {
      g.globalAlpha = 1 - since / 3;
      g.strokeStyle = color;
      g.lineWidth = 2;
      g.beginPath();
      g.moveTo(x - 4, y - 4);
      g.lineTo(x + 4, y + 4);
      g.moveTo(x + 4, y - 4);
      g.lineTo(x - 4, y + 4);
      g.stroke();
      g.globalAlpha = 1;
      continue;
    }
    const size = (SIZES[s.family] * w) / 210;
    g.save();
    g.translate(x, y);
    g.fillStyle = color;
    g.strokeStyle = i === selected ? "#fff" : "rgba(4, 6, 11, 0.9)";
    g.lineWidth = i === selected ? 2 : 1.4;
    g.beginPath();
    if (s.family === "starbase") g.rect(-size * 0.8, -size * 0.8, size * 1.6, size * 1.6);
    else {
      g.rotate(Math.PI - stackPose(tl, s, t).h);
      g.moveTo(0, -size);
      g.lineTo(size * 0.72, size * 0.75);
      g.lineTo(0, size * 0.35);
      g.lineTo(-size * 0.72, size * 0.75);
    }
    g.closePath();
    g.stroke();
    g.fill();
    g.restore();
  }
  g.restore();

  const s = focus === null ? null : tl.stacks[focus];
  const r = focus === null ? null : scene.info[focus].ranges;
  const reach = r && [r.hasBeam && `beams\u00a0${r.beamRange}`, r.hasTorp && `torpedoes\u00a0${r.torpRange}`].filter(Boolean).join(", ");
  setHtml($("map-note"), s ? `<b style="color:${colorOf(s.empire)}">${escHtml(s.design.name)}</b> ${reach ? `reach: ${reach}` : "unarmed"}` : scene.overview ? "Shaded: squares each empire can hit" : "Click a stack to see its reach");
}

/** Stack index at a map position in CSS pixels, or null. */
export function pickOnMap(tl, t, x, y) {
  const w = $("map").clientWidth;
  const pad = 13;
  const q = (w - pad) / 10;
  let best = null;
  tl.stacks.forEach((s, i) => {
    if (!stackState(s, t).onField) return;
    const p = boardPos(s, t);
    const d = Math.hypot(pad + (p.x + 0.5) * q - x, (p.y + 0.5) * q - y);
    if (d < q * 1.4 && (!best || d < best.d)) best = { i, d };
  });
  return best ? best.i : null;
}

function setHtml(el, html) {
  if (el.dataset.v === html) return;
  el.innerHTML = html;
  el.dataset.v = html;
}

// ---- Stack details -------------------------------------------------------------------------------

/** One row of ten squares, filled as far as the weapon reaches. */
const pips = (n) => `<span class="pips" aria-hidden="true">${Array.from({ length: 6 }, (_, i) => `<i class="${i < n ? "on" : ""}"></i>`).join("")}</span>`;

function weaponRows(s, comps) {
  const bonus = s.family === "starbase" ? 1 : 0;
  const rows = new Map();
  for (const sl of s.design.slots || []) {
    const comp = comps.get(sl.component);
    const w = comp?.kind?.Beam || comp?.kind?.Torpedo;
    if (!w || !sl.count) continue;
    const row = rows.get(comp.id) || { name: comp.name, n: 0, reach: w.range + bonus, damage: w.damage, torp: Boolean(comp.kind.Torpedo) };
    row.n += sl.count;
    rows.set(comp.id, row);
  }
  return [...rows.values()].sort((a, b) => b.reach - a.reach);
}

export function drawDetails({ tl, scene, t, comps, colorOf, empireName, selected }) {
  const el = $("details");
  el.classList.toggle("hidden", selected === null);
  if (selected === null) return;
  const s = tl.stacks[selected];
  const st = stackState(s, t);
  const p = boardPos(s, t);
  // Totals so far, from the last logged event whose effect is on screen.
  const done = tl.fires.filter((f) => f.impact <= t);
  const mine = done.filter((f) => f.a === selected);
  const dealt = mine.reduce((m, f) => m + f.shieldDmg + f.armorDmg, 0);
  const kills = mine.reduce((m, f) => m + f.kills, 0);
  const place = st.alive === 0 ? "Destroyed" : st.gone ? "Escaped" : `Square ${Math.round(p.x)}, ${Math.round(p.y)}`;
  const bar = (cls, name, v, max) =>
    `<div class="stat ${cls}"><span>${name}</span><span>${fmt(v)} / ${fmt(max)}</span><i style="--w:${max ? (v / max) * 100 : 0}%"></i></div>`;

  let foes = "";
  if (st.onField) {
    const r = scene.info[selected].ranges;
    foes = tl.stacks
      .map((o, i) => ({ o, i, d: squaresApart(p, boardPos(o, t)) }))
      .filter(({ o }) => o.empire !== s.empire && stackState(o, t).onField)
      .sort((a, b) => a.d - b.d)
      .slice(0, 4)
      .map(({ o, d }) => {
        const theirs = scene.info[o.index].ranges;
        const can = r.hasWeapons && d <= r.maxRange;
        const back = theirs.hasWeapons && d <= theirs.maxRange;
        const note = can && back ? "both in reach" : can ? "in our reach" : back ? "can hit us" : "out of reach";
        return `<li><b style="color:${colorOf(o.empire)}">${escHtml(o.design.name)}</b><span>${d === 0 ? "same square" : plural(d, "square")}, ${note}</span></li>`;
      })
      .join("");
  }
  const target = targetOf(s, t);
  const weapons = weaponRows(s, comps);
  setHtml(
    $("details-body"),
    `<h2 style="color:${colorOf(s.empire)}">${escHtml(s.design.name)}</h2>
     <p class="sub">${empireName(s.empire)}, ${escHtml(s.design.hull.replace(/([a-z])([A-Z])/g, "$1 $2"))}<br>${place}, ${st.alive} of ${plural(s.count, "ship")}</p>
     ${s.maxShields ? bar("s", "Shields", st.onField ? st.shields : 0, s.maxShields) : ""}
     ${bar("a", "Armour", st.alive ? st.armor : 0, s.maxArmor)}
     <h3>Weapons</h3>
     ${weapons.length ? `<ul class="guns">${weapons.map((w) => `<li><span>${escHtml(w.name)} ×${w.n}</span><span class="reach">${pips(w.reach)} reach ${w.reach}</span></li>`).join("")}</ul>` : `<p class="sub">Unarmed</p>`}
     ${foes ? `<h3>Nearest enemies</h3><ul class="foes">${foes}</ul>` : ""}
     <p class="sub">Dealt ${fmt(dealt)} damage, ${plural(kills, "kill")}${target && !target.weak && st.onField ? `<br>Firing at ${escHtml(tl.stacks[target.target].design.name)}` : ""}</p>`
  );
}

// ---- Battle log ----------------------------------------------------------------------------------

export function buildLog(tl, colorOf) {
  const name = (i) => `<b style="color:${colorOf(tl.stacks[i].empire)}">${escHtml(tl.stacks[i].design.name)}</b>`;
  const rows = [];
  for (const r of tl.rounds) rows.push({ t: r.t, cls: "round", html: `Round ${r.round}` });
  for (const f of tl.fires) {
    const hit = f.torp ? `${f.hits} of ${f.shots} hit` : `${fmt(f.shieldDmg + f.armorDmg)} damage`;
    rows.push({ t: f.impact, go: f.launch - 0.6, cls: f.kills ? "kill" : "", html: `${name(f.a)} ▸ ${name(f.b)} <span>${escHtml(f.weapon)}, ${hit}${f.kills ? `, ${plural(f.kills, "ship")} lost` : ""}</span>` });
  }
  for (const s of tl.stacks) if (s.warpOut < Infinity) rows.push({ t: s.warpOut, cls: "kill", html: `${name(s.index)} <span>jumps clear</span>` });
  rows.sort((a, b) => a.t - b.t);
  const el = $("log-list");
  el.innerHTML = rows.map((r, i) => `<li class="${r.cls}" hidden><button type="button" data-i="${i}">${r.html}</button></li>`).join("");
  return { rows, items: [...el.children], shown: 0, now: -1 };
}

export function drawLog(log, t, seen) {
  // Nothing appears here before it has been watched.
  while (log.shown < log.rows.length && log.rows[log.shown].t <= seen) log.items[log.shown++].hidden = false;
  let now = -1;
  for (let i = 0; i < log.shown && log.rows[i].t <= t; i++) now = i;
  if (now === log.now) return;
  log.items[log.now]?.classList.remove("now");
  log.items[now]?.classList.add("now");
  log.now = now;
  const box = $("log-list");
  const item = log.items[now];
  if (item && box.clientHeight) box.scrollTop = clamp(item.offsetTop - box.clientHeight * 0.6, 0, box.scrollHeight);
}
