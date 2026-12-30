// Turns a BattleReplay into a seekable, choreographed timeline.
//
// Pure data, no rendering: every query is a function of battle time `t`, so the viewer can scrub,
// rewind and slow down freely. The event log stays the single source of truth. Moves within a round
// glide together and volleys overlap, but outcomes (who fires, how many torpedoes hit, who dies)
// always follow log order.
import { buildReplayFrames, classifyHullVisual } from "../vcr_viewer.js";
import { hullForm } from "./hulls.js";

export const CELL = 20;
export const BOARD_Y = -14; // height of the combat board beneath the fight
const DT = 0.05;
const INTRO = 5;
const OUTRO = 7;
const MAX_BEAMS_PER_VOLLEY = 24;
const MAX_TORPS_PER_VOLLEY = 72;
const MAX_MODELS = 160; // ships drawn before each one has to stand for several

export const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
export const lerp = (a, b, u) => a + (b - a) * u;
export const smooth = (u) => {
  const x = clamp(u, 0, 1);
  return x * x * (3 - 2 * x);
};

export function hash(a, b = 0, c = 0) {
  let h = Math.imul(a + 1, 374761393) ^ Math.imul(b + 7, 668265263) ^ Math.imul(c + 13, 1542469173);
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  h ^= h >>> 16;
  return (h >>> 0) / 4294967296;
}

export function hashString(s) {
  let h = 2166136261;
  for (const ch of String(s)) h = Math.imul(h ^ ch.codePointAt(0), 16777619);
  return h >>> 0;
}

const SHIP_VALUE = { escort: 1, cruiser: 2.2, capital: 5, bomber: 1.6, utility: 0.8, starbase: 8 };

export function gridToWorld(gx, gy) {
  return { x: (gx - 4.5) * CELL, z: (gy - 4.5) * CELL };
}
export const worldToGrid = (v) => v / CELL + 4.5;

const BEAM_COLORS = [
  [1.0, 0.45, 0.14], // point blank
  [1.0, 0.16, 0.2],
  [0.25, 1.0, 0.42],
  [0.66, 0.3, 1.0],
];
const TORP_COLORS = [
  [0.45, 0.8, 1.0],
  [0.35, 1.0, 0.75],
  [0.75, 0.55, 1.0],
  [1.0, 0.55, 0.85],
];

/** Colour and behaviour of a weapon, from its catalog entry. */
export function weaponLook(comp, isTorp) {
  const beam = comp?.kind?.Beam;
  const torp = comp?.kind?.Torpedo;
  if (isTorp) {
    const capital = Boolean(torp?.is_capital_missile);
    return {
      style: capital ? "missile" : "torpedo",
      color: capital ? [1.0, 0.6, 0.22] : TORP_COLORS[hashString(comp?.id || "") % TORP_COLORS.length],
      power: clamp(Math.sqrt((torp?.damage || 20) / 60), 0.5, 2.2),
    };
  }
  const style = beam?.is_sapper ? "sapper" : beam?.is_gatling ? "gatling" : "beam";
  const color =
    style === "sapper"
      ? [0.2, 0.75, 1.0]
      : style === "gatling"
        ? [1.0, 0.82, 0.3]
        : BEAM_COLORS[clamp(beam?.range ?? 1, 0, 3)];
  return { style, color, power: clamp(Math.sqrt((beam?.damage || 20) / 60), 0.5, 2.2) };
}

/**
 * Where each ship of a stack flies relative to the stack's centre: a staggered block, packed so that
 * even big stacks stay close to the size of their combat square.
 */
export function formation(count, [w, h, l]) {
  const step = [w * 1.22 + 0.3, Math.max(h * 1.5, 2.6), l * 1.1 + 0.3];
  const n = [1, 1, 1];
  while (n[0] * n[1] * n[2] < count) {
    // Grow the axis that keeps the block smallest, a little reluctant to stack upwards.
    const cost = [n[0] * step[0], n[1] * step[1] * 1.5, n[2] * step[2] * 0.9];
    n[cost.indexOf(Math.min(...cost))] += 1;
  }
  return Array.from({ length: count }, (_, k) => {
    const row = Math.floor(k / (n[0] * n[1]));
    const slot = k % (n[0] * n[1]);
    const col = slot % n[0];
    const layer = Math.floor(slot / n[0]);
    const inRow = Math.min(n[0], Math.min(count - row * n[0] * n[1], n[0] * n[1]) - layer * n[0]);
    const x = col - (inRow - 1) / 2;
    return {
      x: (x + (layer % 2) * 0.25 * (n[0] > 1 ? 1 : 0)) * step[0] + (hash(k, 3) - 0.5) * w * 0.12,
      y: (layer - (n[1] - 1) / 2) * step[1] + (hash(k, 5) - 0.5) * h * 0.5,
      z: ((n[2] - 1) / 2 - row) * step[2] - Math.abs(x) * l * 0.16 + (hash(k, 4) - 0.5) * l * 0.1,
    };
  });
}

const BLOCK_LIMIT = 28; // widest a stack's formation may grow through enlargement, in world units

/**
 * How much to enlarge or shrink each stack's ships. The biggest ship present sets the scale: it is drawn
 * large, and smaller ones shrink faster than their real proportions so it towers over them. With only
 * small ships about, everything is enlarged so their detail shows. Beside a starbase nothing is enlarged,
 * and the station itself is always drawn at its usual size. `squad` is how many ships each model stands for.
 */
export function fleetScales(stacks, squad = 1) {
  const forms = stacks.map((s) => hullForm(s.design?.hull));
  const isShip = forms.map((f) => f.kind !== "starbase");
  const lengths = forms.map((f) => Math.max(...f.size));
  const biggest = Math.max(1, ...lengths.filter((_, i) => isShip[i]));
  const scalesFor = (top) =>
    lengths.map((len, i) => (isShip[i] ? (top * (0.1 + 0.9 * (len / biggest) ** 2.2)) / len : 1));
  const crowded = (scales) =>
    stacks.some((s, i) => {
      if (scales[i] <= 1) return false;
      const [w, h, l] = forms[i].size.map((v) => v * scales[i]);
      const at = formation(Math.ceil(s.count / squad), [w, h, l]);
      const span = (k) => Math.max(...at.map((p) => p[k])) - Math.min(...at.map((p) => p[k]));
      return Math.max(span("x") + w, span("z") + l) > BLOCK_LIMIT;
    });
  if (!isShip.every(Boolean)) return scalesFor(biggest);
  // From about 7 units for a lone scout to 20 for a dreadnought; a combat square is 20 across. Big stacks
  // get less, so they stay near their own square.
  let top = 7 + Math.max(0, biggest - 3) * 0.9;
  while (top > biggest && crowded(scalesFor(top))) top = Math.max(biggest, top * 0.95);
  return scalesFor(top);
}

function catmull(p0, p1, p2, p3, u) {
  const u2 = u * u;
  const u3 = u2 * u;
  return (
    0.5 *
    (2 * p1 + (p2 - p0) * u + (2 * p0 - 5 * p1 + 4 * p2 - p3) * u2 + (3 * p1 - p0 - 3 * p2 + p3) * u3)
  );
}

function pathAt(pts, u) {
  const n = pts.length - 1;
  const f = clamp(u, 0, 1) * n;
  const i = Math.min(n - 1, Math.floor(f));
  const at = (j) => pts[clamp(j, 0, n)];
  const [a, b, c, d] = [at(i - 1), at(i), at(i + 1), at(i + 2)];
  return { x: catmull(a.x, b.x, c.x, d.x, f - i), z: catmull(a.z, b.z, c.z, d.z, f - i) };
}

/**
 * How many ships each model stands for: one, unless the fleets are so big that drawing every ship would
 * bury the battle (and the graphics card). Counts, damage and losses always come from the log.
 */
export function squadSize(stacks) {
  const models = (n) => stacks.reduce((m, s) => m + Math.ceil(s.count / n), 0);
  const limit = Math.max(MAX_MODELS, stacks.length * 2);
  let n = 1;
  while (models(n) > limit) n += 1;
  return n;
}

/** Splits a replay into rounds, keeping the frame index of every event. */
function groupRounds(replay) {
  const rounds = [];
  (replay.events || []).forEach((ev, i) => {
    const idx = i + 1; // frame 0 is deployment
    if (ev.RoundStart) rounds.push({ round: ev.RoundStart.round, idx, moves: new Map(), fires: [], exits: [] });
    const cur = rounds[rounds.length - 1];
    if (!cur) return;
    if (ev.Move) {
      if (!cur.moves.has(ev.Move.stack_id)) cur.moves.set(ev.Move.stack_id, []);
      cur.moves.get(ev.Move.stack_id).push(ev.Move);
    } else if (ev.FireBeam) cur.fires.push({ idx, torp: false, ...ev.FireBeam });
    else if (ev.FireTorpedo) cur.fires.push({ idx, torp: true, ...ev.FireTorpedo });
    else if (ev.Disengage) cur.exits.push(ev.Disengage.stack_id);
  });
  return rounds;
}

export function buildTimeline(replay, catalog = null) {
  const frames = buildReplayFrames(replay, catalog);
  const comps = new Map((catalog?.components || []).map((c) => [c.name, c]));
  const compsById = new Map((catalog?.components || []).map((c) => [c.id, c]));
  const rounds = groupRounds(replay);

  const squad = squadSize(replay.initial_stacks || []);
  const scales = fleetScales(replay.initial_stacks || [], squad);
  const stacks = (replay.initial_stacks || []).map((s, i) => {
    const family = classifyHullVisual(s.design?.hull, catalog);
    const start = gridToWorld(s.start_x, s.start_y);
    const ang = i * 2.399;
    const lane = family === "starbase" ? 0 : 2.6;
    const size = hullForm(s.design?.hull).size.map((v) => v * scales[i]);
    const models = Math.ceil(s.count / squad);
    const places = formation(models, size);
    const reach = (axis, k) => Math.max(...places.map((o) => Math.abs(o[axis]))) + size[k] / 2;
    return {
      index: i,
      id: s.stack_id,
      empire: s.empire_id,
      design: s.design,
      scale: scales[i],
      family,
      count: s.count,
      squad,
      length: size[2],
      block: [reach("x", 0), reach("y", 1), reach("z", 2)], // half extents of the whole formation
      value: SHIP_VALUE[family],
      maxShields: s.max_shields,
      maxArmor: s.max_armor,
      lane: {
        x: Math.cos(ang) * lane,
        y: family === "starbase" ? -3 : ((i % 5) - 2) * 3.6,
        z: Math.sin(ang) * lane,
      },
      start,
      segs: [],
      states: [{ t: -1, shields: s.max_shields, armor: s.max_armor, count: s.count }],
      ships: Array.from({ length: models }, (_, k) => ({
        offset: places[k],
        deathT: Infinity,
      })),
      aims: [],
      warpIn: 0,
      warpOut: Infinity,
      destroyedT: Infinity,
      lastLaunch: 0,
      lastState: 0,
    };
  });
  const byId = new Map(stacks.map((s) => [s.id, s]));
  const teamOrder = [...new Set(stacks.map((s) => s.empire))];
  stacks.forEach((s, i) => {
    s.warpIn = s.family === "starbase" ? -10 : 1.0 + teamOrder.indexOf(s.empire) * 1.1 + i * 0.22;
  });

  const shots = [];
  const fires = [];
  const marks = [];
  const captions = [];
  let firstBlood = false;
  let t = INTRO;

  for (const rd of rounds) {
    const mark = { round: rd.round, idx: rd.idx, t };
    marks.push(mark);

    // Regenerating shields tick between rounds; the frame state already includes it.
    for (const s of stacks) {
      const st = frames[rd.idx].stacks.get(s.id);
      s.states.push({ t: Math.max(t, s.lastState + 0.01), shields: st.shields, armor: st.armor, count: st.count });
    }

    let maxSteps = 0;
    for (const m of rd.moves.values()) maxSteps = Math.max(maxSteps, m.length);
    const moveDur = maxSteps ? 1.35 + 0.34 * maxSteps : 0.25;
    for (const [sid, moves] of rd.moves) {
      const s = byId.get(sid);
      const last = s.segs[s.segs.length - 1];
      const from = last ? last.pts[last.pts.length - 1] : s.start;
      const pts = [from, ...moves.map((m) => gridToWorld(m.to_x, m.to_y))];
      s.segs.push({ t0: t, t1: t + moveDur, pts });
    }
    for (const sid of rd.exits) {
      const s = byId.get(sid);
      s.warpOut = t + moveDur * 0.9;
      captions.push({ t: s.warpOut, kind: "escape", stack: s.index, text: `${s.design.name} jumps clear` });
    }
    mark.fireT = t + moveDur;

    // Volleys: overlapping, but spread over a budget that shrinks for long battles.
    const budget = clamp(36 / Math.max(6, rounds.length), 2, 4.5);
    const stagger = clamp(budget / Math.max(1, rd.fires.length), 0.12, 0.7);
    let cursor = t + moveDur + 0.1;
    let phaseEnd = cursor;
    for (const f of rd.fires) {
      const a = byId.get(f.attacker);
      const b = byId.get(f.target);
      const before = frames[f.idx - 1].stacks.get(b.id);
      const after = frames[f.idx].stacks.get(b.id);
      const aShips = a.ships.map((_, k) => k).filter((k) => a.ships[k].deathT === Infinity);
      const bShips = b.ships.map((_, k) => k).filter((k) => b.ships[k].deathT === Infinity);
      const comp = comps.get(f.weapon_name);
      const look = weaponLook(comp, f.torp);
      const slot = (a.design.slots || []).find((sl) => compsById.get(sl.component)?.name === f.weapon_name);
      const wiped = after.count === 0 && before.count > 0;

      const pa = stackCell(a);
      const pb = stackCell(b);
      const [sa, sb] = [a, b].map((x) => frames[f.idx - 1].stacks.get(x.id));
      const weapon = f.torp ? comp?.kind?.Torpedo : comp?.kind?.Beam;
      const dist = Math.hypot(pa.x - pb.x, pa.z - pb.z);
      const travel = f.torp ? 0.75 + dist / 94 : 0.1;
      const n = f.torp
        ? clamp(Math.max(f.shots / squad, Math.min(f.shots, 12)) | 0, 1, MAX_TORPS_PER_VOLLEY)
        : clamp(aShips.length * Math.min(2, slot?.count || 1), 1, MAX_BEAMS_PER_VOLLEY);
      const hits = f.torp ? Math.round((f.hits / Math.max(1, f.shots)) * n) : n;
      const spread = f.torp ? Math.min(0.9, n * 0.045) : Math.min(0.4, n * 0.03);

      // Keep log order visible: a stack's state only moves forward, and nobody dies before shooting.
      let launch = cursor;
      if (f.kills > 0) launch = Math.max(launch, b.lastLaunch + 0.05 - travel);
      launch = Math.max(launch, b.lastState + 0.05 - travel - spread * 0.5);
      const impact = launch + travel + spread * 0.5;
      const end = launch + travel + spread;

      // Victims are picked once, then the hits that kill them are aimed at them.
      const victims = [...bShips].sort((x, y) => hash(x, f.idx, 1) - hash(y, f.idx, 1)).slice(0, bShips.length - Math.ceil(after.count / squad));
      const hitOrder = Array.from({ length: n }, (_, i) => i).sort(
        (x, y) => hash(x, f.idx, 2) - hash(y, f.idx, 2)
      );
      const isHit = new Set(hitOrder.slice(0, hits));
      const hitList = [...isHit].sort((x, y) => x - y);
      const killer = new Map();
      victims.forEach((v, i) => {
        const h = hitList[Math.max(0, Math.floor(((i + 1) / victims.length) * hitList.length) - 1)];
        if (!killer.has(h)) killer.set(h, []);
        killer.get(h).push(v);
      });
      const survivors = bShips.filter((k) => !victims.includes(k));
      const pool = survivors.length ? survivors : bShips;

      const shielded = before.shields > 0;
      const aimAt = {}; // which ship each attacker's guns turn to
      for (let i = 0; i < n; i++) {
        const t0 = launch + (n > 1 ? (i / (n - 1)) * spread : 0);
        const t1 = t0 + travel;
        const kills = killer.get(i) || [];
        const bs = kills.length ? kills[0] : pool[Math.floor(hash(i, f.idx, 3) * pool.length)];
        aimAt[aShips[i % aShips.length]] ??= bs;
        shots.push({
          torp: f.torp,
          fire: fires.length,
          a: a.index,
          as: aShips[i % aShips.length],
          mount: Math.floor(i / aShips.length),
          b: b.index,
          bs,
          t0,
          t1,
          hit: isHit.has(i),
          shielded,
          look,
          seed: hash(i, f.idx, 9),
        });
        kills.forEach((v, j) => {
          b.ships[v].deathT = t1 + 0.04 + j * 0.13;
        });
      }

      a.aims.push({ t: launch - 0.5, target: b.index, at: aimAt });
      b.aims.push({ t: impact, target: a.index, weak: true });
      a.lastLaunch = Math.max(a.lastLaunch, launch + spread);
      b.lastState = impact;
      b.states.push({ t: impact, shields: after.shields, armor: after.armor, count: after.count });
      const lastDeath = victims.reduce((m, v) => Math.max(m, b.ships[v].deathT), 0);
      if (wiped) b.destroyedT = lastDeath;

      const dmgFrac = (f.shield_dmg + f.armor_dmg) / Math.max(1, b.maxShields + b.maxArmor);
      const score = f.kills * b.value + (wiped ? 6 + b.value * 2 : 0) + dmgFrac * 6 + 0.1;
      const fire = {
        idx: f.idx,
        round: rd.round,
        torp: f.torp,
        a: a.index,
        b: b.index,
        launch,
        impact,
        end: Math.max(end, lastDeath),
        kills: f.kills,
        hits: f.hits,
        shots: f.shots,
        shieldDmg: f.shield_dmg,
        armorDmg: f.armor_dmg,
        shieldsDown: shielded && after.shields === 0 && after.count > 0,
        wiped,
        weapon: f.weapon_name,
        // Combat distance and weapon reach, both in squares; diagonals count as one.
        dist: Math.max(Math.abs(sa.x - sb.x), Math.abs(sa.y - sb.y)),
        reach: weapon ? weapon.range + (a.family === "starbase" ? 1 : 0) : null,
        look,
        score,
        lead: shots[shots.length - 1 - Math.floor((n - 1) / 2)],
      };
      fires.push(fire);
      if (f.kills > 0) {
        if (!firstBlood) {
          captions.push({ t: impact, kind: "first", stack: b.index, by: a.index, text: "First blood" });
          firstBlood = true;
        }
        const many = f.kills > 1 ? ` ×${f.kills}` : "";
        captions.push({
          t: fire.end,
          kind: wiped ? "wiped" : "kill",
          stack: b.index,
          by: a.index,
          text: wiped ? `${b.design.name} ${b.count > 1 ? "stack " : ""}destroyed` : `${b.design.name}${many} lost`,
        });
      }

      cursor = Math.max(cursor, launch) + stagger * (f.kills ? 1.6 : 1) + (wiped ? 0.8 : 0);
      phaseEnd = Math.max(phaseEnd, fire.end + (wiped ? 1.4 : f.kills ? 0.8 : 0.35));
    }
    mark.end = phaseEnd;
    t = phaseEnd;
  }

  // The last round's shield regeneration happens after its final volley.
  const last = frames[frames.length - 1].stacks;
  for (const s of stacks) {
    const st = last.get(s.id);
    s.states.push({ t: Math.max(t, s.lastState + 0.01), shields: st.shields, armor: st.armor, count: st.count });
  }

  const endT = t + 0.6;
  const duration = endT + OUTRO;
  captions.sort((x, y) => x.t - y.t);

  const tl = {
    replay,
    stacks,
    shots,
    fires,
    rounds: marks,
    captions,
    frames,
    intro: INTRO,
    endT,
    duration,
    empires: teamOrder,
    squad,
  };
  bakePoses(tl);
  spreadStacks(tl);
  tl.slow = pickSlowMoments(tl);
  return tl;

  function stackCell(s) {
    const seg = s.segs[s.segs.length - 1];
    return seg ? seg.pts[seg.pts.length - 1] : s.start;
  }
}

function rawPosition(s, t) {
  let p = s.start;
  for (const seg of s.segs) {
    if (t < seg.t0) break;
    p = t >= seg.t1 ? seg.pts[seg.pts.length - 1] : pathAt(seg.pts, smooth((t - seg.t0) / (seg.t1 - seg.t0)));
  }
  return p;
}

/** A stack's place on the 10x10 combat board, in (fractional) squares, without its flying offset. */
export function boardPos(s, t) {
  const p = rawPosition(s, t);
  return { x: worldToGrid(p.x), y: worldToGrid(p.z) };
}

/** The stack this one is shooting at, for turret tracking and target lines. */
export function targetOf(s, t) {
  let cur = null;
  for (const a of s.aims) {
    if (a.t > t) break;
    if (!a.weak || !cur) cur = a;
  }
  return cur;
}

/** Samples smoothed position, heading, bank and speed for each stack at a fixed step. */
function bakePoses(tl) {
  const n = Math.ceil(tl.duration / DT) + 2;
  tl.samples = n;
  for (const s of tl.stacks) {
    s.pose = {
      x: new Float32Array(n),
      z: new Float32Array(n),
      h: new Float32Array(n),
      roll: new Float32Array(n),
      v: new Float32Array(n),
    };
    s.aims.sort((a, b) => a.t - b.t);
    for (let i = 0; i < n; i++) {
      const p = rawPosition(s, i * DT);
      s.pose.x[i] = p.x + s.lane.x;
      s.pose.z[i] = p.z + s.lane.z;
    }
  }
  for (const s of tl.stacks) {
    const { x, z, h, roll, v } = s.pose;
    let heading = Math.atan2(-s.start.x, -s.start.z);
    let want = heading;
    let rate = 0;
    let bank = 0;
    let aim = -1;
    for (let i = 0; i < n; i++) {
      const t = i * DT;
      const j = Math.min(n - 1, i + 1);
      const dx = (x[j] - x[i]) / DT;
      const dz = (z[j] - z[i]) / DT;
      const speed = Math.hypot(dx, dz);
      while (aim + 1 < s.aims.length && s.aims[aim + 1].t <= t) aim += 1;
      if (speed > 2.5) want = Math.atan2(dx, dz);
      else if (aim >= 0) {
        // Return fire keeps ships facing the last stack they shot at, or that shot at them.
        const foe = tl.stacks[s.aims[aim].target].pose;
        const fx = foe.x[i] - x[i];
        const fz = foe.z[i] - z[i];
        if (Math.hypot(fx, fz) > 1) want = Math.atan2(fx, fz);
      }
      if (s.family === "starbase") {
        heading += 0.05 * DT;
      } else {
        const diff = Math.atan2(Math.sin(want - heading), Math.cos(want - heading));
        const agility = s.family === "capital" ? 9 : s.family === "escort" ? 24 : 15;
        rate += (diff * agility - rate * 2 * Math.sqrt(agility)) * DT;
        heading += rate * DT;
        bank += (clamp(-rate * 0.6, -0.75, 0.75) - bank) * 0.15;
      }
      h[i] = heading;
      roll[i] = bank;
      v[i] = i ? v[i - 1] + (speed - v[i - 1]) * 0.2 : speed;
    }
  }
}

const SETTLE = 0.45; // seconds a stack takes to ease into a new place

/** Runs `want(i, sample)` for every stack and eases towards it, storing the result with `put`. */
function easeInto(tl, dims, want, put) {
  const pos = tl.stacks.map(() => null);
  const vel = tl.stacks.map(() => Array(dims).fill(0));
  const w = 2 / SETTLE;
  for (let n = 0; n < tl.samples; n++) {
    const goals = want(n);
    tl.stacks.forEach((_, i) => {
      if (!goals[i]) return put(i, n, pos[i] || Array(dims).fill(0));
      pos[i] ||= [...goals[i]];
      for (let d = 0; d < dims; d++) {
        vel[i][d] += (w * w * (goals[i][d] - pos[i][d]) - 2 * w * vel[i][d]) * DT;
        pos[i][d] += vel[i][d] * DT;
      }
      put(i, n, pos[i]);
    });
  }
}

const leaves = (s) => Math.min(s.destroyedT, s.warpOut);
const AHEAD = [0, 6, 12, 18]; // samples to look ahead, so stacks part before they meet

/**
 * Keeps stacks out of each other. The game lets any number share a square; here they fly above one
 * another, always in the same order, and opponents in one square also back off to face each other.
 */
function spreadStacks(tl) {
  const { stacks } = tl;
  const order = stacks.map((_, i) => i).sort((a, b) => stacks[a].lane.y - stacks[b].lane.y || a - b);
  const fixed = stacks.map((s) => s.family === "starbase");
  const floor = stacks.map((s) => BOARD_Y + 1.5 + s.block[1]);
  const wide = (i, n, ux, uz) => {
    const h = stacks[i].pose.h[n];
    const across = ux * Math.cos(h) - uz * Math.sin(h);
    const along = ux * Math.sin(h) + uz * Math.cos(h);
    return Math.hypot(across * stacks[i].block[0], along * stacks[i].block[2]) * 1.12;
  };
  const push = stacks.map((s) => ({ x: new Float32Array(tl.samples), y: new Float32Array(tl.samples), z: new Float32Array(tl.samples) }));
  easeInto(
    tl,
    3,
    (n) => {
      const t = n * DT;
      const here = order.filter((i) => t < leaves(stacks[i]) + 0.1);
      const x = stacks.map(() => 0);
      const z = stacks.map(() => 0);
      const y = stacks.map((s, i) => (fixed[i] ? s.lane.y : Math.max(s.lane.y, floor[i])));
      const pairs = [];
      here.forEach((a, k) => {
        for (const b of here.slice(k + 1)) {
          let near = null;
          for (const m of AHEAD) {
            const j = Math.min(tl.samples - 1, n + m);
            const dx = stacks[b].pose.x[j] - stacks[a].pose.x[j];
            const dz = stacks[b].pose.z[j] - stacks[a].pose.z[j];
            const d = Math.hypot(dx, dz);
            if (!near || d < near.d) near = { d, ux: d > 0.1 ? dx / d : 1, uz: d > 0.1 ? dz / d : 0 };
          }
          const r = wide(a, n, near.ux, near.uz) + wide(b, n, near.ux, near.uz);
          if (near.d >= r) continue;
          if (stacks[a].empire !== stacks[b].empire && near.d < CELL * 0.75) {
            const back = Math.min(r, CELL * 0.75) - near.d;
            const shared = fixed[a] || fixed[b] ? 1 : 0.5;
            const [ka, kb] = [fixed[a] ? 0 : shared * back, fixed[b] ? 0 : shared * back];
            x[a] -= near.ux * ka;
            z[a] -= near.uz * ka;
            x[b] += near.ux * kb;
            z[b] += near.uz * kb;
            near.d += back;
          }
          const gap = (stacks[a].block[1] + stacks[b].block[1]) * 1.05 + 0.8;
          pairs.push({ a, b, gap: gap * Math.sqrt(Math.max(0, 1 - (near.d / r) ** 4)) });
        }
      });
      for (let pass = 0; pass < 8; pass++) {
        for (const { a, b, gap } of pairs) {
          const short = gap - (y[b] - y[a]);
          if (short <= 0) continue;
          // The lower stack gives way downwards until it reaches the board.
          const down = fixed[a] ? 0 : Math.min(fixed[b] ? short : short / 2, y[a] - floor[a]);
          y[a] -= down;
          if (!fixed[b]) y[b] += short - down;
        }
      }
      return stacks.map((_, i) => {
        if (t >= leaves(stacks[i]) + 0.1) return null;
        const k = Math.min(1, (CELL * 0.42) / (Math.hypot(x[i], z[i]) || 1));
        return [x[i] * k, y[i], z[i] * k];
      });
    },
    (i, n, [x, y, z]) => {
      push[i].x[n] = x;
      push[i].y[n] = y;
      push[i].z[n] = z;
    }
  );
  stacks.forEach((s, i) => {
    s.pose.y = push[i].y;
    for (let n = 0; n < tl.samples; n++) {
      s.pose.x[n] += push[i].x[n];
      s.pose.z[n] += push[i].z[n];
    }
  });
}

/**
 * How much each stack's ships are enlarged on the board: one size per hull size for the whole battle, so a
 * ship never grows or shrinks and two stacks of a kind always match. The widest formation of each just
 * overfills a square, so huge fleets are drawn small and skirmishes large.
 */
export function boardScales(stacks) {
  const len = stacks.map((s) => s.length);
  const mags = stacks.map((s) => clamp((CELL * 1.2) / (2 * Math.max(s.block[0], s.block[2])), 0.3, 2.6));
  const alike = (a, b) => Math.abs(len[a] - len[b]) <= len[b] * 0.02;
  const fits = mags.map((_, i) => Math.min(...mags.filter((_, k) => alike(k, i))));
  // Whatever the room, a bigger hull still looks clearly bigger.
  const order = len.map((_, k) => k).sort((a, b) => len[b] - len[a]);
  for (const i of order) {
    for (const k of order) if (len[k] < len[i] && !alike(k, i)) fits[k] = Math.min(fits[k], (fits[i] * len[i] * (len[k] / len[i]) ** 0.6) / len[k]);
  }
  return fits;
}

/**
 * The same battle arranged for looking down on the whole board: every stack sits just above its own
 * square, and stacks sharing a square move apart, over its edges if need be, rather than shrink.
 * Everything but the poses is shared with `tl`.
 */
export function boardView(tl) {
  const n = tl.samples;
  const mags = boardScales(tl.stacks);
  const stacks = tl.stacks.map((s, i) => ({ ...s, mag: mags[i], pose: { ...s.pose, x: new Float32Array(n), y: new Float32Array(n), z: new Float32Array(n) } }));
  const STRAY = CELL * 0.6; // how far a stack may sit from the middle of its square
  easeInto(
    tl,
    3,
    (j) => {
      const t = j * DT;
      const spots = tl.stacks.map((s, i) => {
        if (t >= leaves(s) + 0.1) return null;
        const p = boardPos(s, t + SETTLE * 0.6);
        const h = s.pose.h[j];
        const [sin, cos] = [Math.abs(Math.sin(h)), Math.abs(Math.cos(h))];
        const [bx, , bz] = s.block;
        return { at: `${Math.round(p.x)},${Math.round(p.y)}`, w: (sin * bz + cos * bx) * mags[i], d: (cos * bz + sin * bx) * mags[i], x: 0, y: 0, z: 0 };
      });
      const squares = new Map();
      spots.forEach((o, i) => o && squares.set(o.at, [...(squares.get(o.at) || []), i]));
      for (const mates of squares.values()) {
        if (mates.length === 1) continue;
        // In rows down the square, as close as they can stand, squeezed only if they would stray too far.
        const total = mates.reduce((m, i) => m + spots[i].d * 2, 0);
        const reach = (total - spots[mates[0]].d - spots[mates.at(-1)].d) / 2;
        const squeeze = Math.min(1, STRAY / reach);
        let along = -reach;
        mates.forEach((i, k) => {
          if (k) along += spots[mates[k - 1]].d + spots[i].d;
          spots[i].z = along * squeeze;
          if (squeeze === 1) return;
          // What still overlaps passes above, the furthest row highest, so none hides another.
          spots[i].y = mates.slice(k + 1).reduce((m, o) => m + tl.stacks[o].block[1] * mags[o] * 2, 0) * Math.min(1, (1 - squeeze) * 4);
        });
      }
      return spots.map((o) => o && [o.x, o.y, o.z]);
    },
    (i, j, [x, y, z]) => {
      const p = rawPosition(tl.stacks[i], j * DT);
      const o = stacks[i].pose;
      o.x[j] = p.x + x;
      o.z[j] = p.z + z;
      o.y[j] = BOARD_Y + 1.5 + stacks[i].block[1] * mags[i] + y;
    }
  );
  return { ...tl, stacks };
}

/** The few impacts worth slowing down for, spaced so they stay special. */
function pickSlowMoments(tl) {
  const ranked = tl.fires.filter((f) => f.kills > 0).sort((a, b) => b.score - a.score);
  const limit = 2 + Math.floor(tl.rounds.length / 4);
  const picked = [];
  for (const f of ranked) {
    if (picked.length >= limit) break;
    if (picked.every((p) => Math.abs(p.t - f.end) > 6)) picked.push({ t: f.end, fire: f });
  }
  return picked.sort((a, b) => a.t - b.t);
}

/** Playback rate at battle time t: 1 normally, dipping around the decisive impacts. */
export function rateAt(tl, t) {
  let rate = 1;
  for (const m of tl.slow) {
    const d = t - m.t;
    if (d > -0.5 && d < 1.0) {
      const k = d < 0 ? smooth((d + 0.5) / 0.35) : 1 - smooth((d - 0.45) / 0.55);
      rate = Math.min(rate, lerp(1, 0.28, k));
    }
  }
  return rate;
}

export function stackPose(tl, s, t, out = {}) {
  const f = clamp(t / DT, 0, tl.samples - 1.001);
  const i = Math.floor(f);
  const u = f - i;
  const p = s.pose;
  out.x = lerp(p.x[i], p.x[i + 1], u);
  out.z = lerp(p.z[i], p.z[i + 1], u);
  out.y = lerp(p.y[i], p.y[i + 1], u);
  out.mag = s.mag ?? 1;
  out.h = lerp(p.h[i], p.h[i + 1], u);
  out.roll = lerp(p.roll[i], p.roll[i + 1], u);
  out.v = lerp(p.v[i], p.v[i + 1], u);
  return out;
}

const scratch = {};
/** World pose of one ship. `stretch` > 0 while it is warping in or out; `alive` is false once gone. */
export function shipPose(tl, s, k, t, out = {}) {
  const ship = s.ships[k];
  const dead = t > ship.deathT;
  const tt = dead ? ship.deathT : t;
  const p = stackPose(tl, s, tt, scratch);
  const seed = hash(s.id, k);
  const wob = s.family === "starbase" ? 0 : 1;
  const sin = Math.sin(p.h);
  const cos = Math.cos(p.h);
  const [ox, oy, oz] = [ship.offset.x * p.mag, ship.offset.y * p.mag, ship.offset.z * p.mag];
  out.mag = p.mag;
  out.x = p.x + ox * cos + oz * sin + Math.sin(tt * 0.7 + seed * 40) * 0.25 * wob;
  out.y = p.y + oy + Math.sin(tt * 0.9 + seed * 60) * 0.35 * wob;
  out.z = p.z - ox * sin + oz * cos;
  out.h = p.h + Math.sin(tt * 0.5 + seed * 30) * 0.04 * wob;
  out.roll = p.roll + Math.sin(tt * 0.6 + seed * 20) * 0.05 * wob;
  out.pitch = Math.sin(tt * 0.45 + seed * 50) * 0.03 * wob;
  out.v = p.v;
  out.stretch = 0;
  out.visible = true;
  out.deathAge = dead ? t - ship.deathT : -1;
  if (dead) {
    // Wrecks coast on.
    const drift = (1 - Math.exp(-(t - ship.deathT) * 0.6)) * p.v * 0.8;
    out.x += sin * drift;
    out.z += cos * drift;
    out.y -= (t - ship.deathT) * 0.25;
    if (t - ship.deathT > 7) out.visible = false;
    return out;
  }
  const inT = s.warpIn + seed * 0.45;
  if (t < inT) {
    const u = (t - inT + 0.5) / 0.5;
    if (u <= 0) out.visible = false;
    const e = 1 - clamp(u, 0, 1) ** 3;
    out.x -= sin * e * 170;
    out.z -= cos * e * 170;
    out.stretch = e;
  }
  const outT = s.warpOut + seed * 0.35;
  if (t > outT) {
    const u = (t - outT) / 0.55;
    if (u >= 1) out.visible = false;
    const e = clamp(u, 0, 1) ** 3;
    out.x += sin * e * 220;
    out.z += cos * e * 220;
    out.stretch = e;
  }
  return out;
}

/** Where a point fixed to a ship is in the world. `yaw` turns `p` about the ship's axis first, around `pivot`. */
export function shipPoint(pose, p, pivot = null, yaw = 0) {
  let [x, y, z] = p;
  if (pivot) {
    const [s, c] = [Math.sin(yaw), Math.cos(yaw)];
    [x, y, z] = [pivot[0] + x * c + z * s, pivot[1] + y, pivot[2] - x * s + z * c];
  }
  // Roll, then pitch, then heading, as the renderer does.
  const [sr, cr, sp, cp] = [Math.sin(pose.roll), Math.cos(pose.roll), Math.sin(pose.pitch), Math.cos(pose.pitch)];
  const [sh, ch] = [Math.sin(pose.h), Math.cos(pose.h)];
  [x, y] = [x * cr - y * sr, x * sr + y * cr];
  [y, z] = [y * cp - z * sp, y * sp + z * cp];
  const m = pose.mag;
  return [pose.x + (x * ch + z * sh) * m, pose.y + y * m, pose.z + (z * ch - x * sh) * m];
}

const wrap = (a) => Math.atan2(Math.sin(a), Math.cos(a));
const aimed = {};
/** How far a ship's turrets are turned from the bow: they swing from one target to the next. */
export function turretYaw(tl, s, k, t, pose) {
  let cur = null;
  let prev = null;
  for (const a of s.aims) {
    if (a.weak) continue;
    if (a.t > t) break;
    prev = cur;
    cur = a;
  }
  if (!cur) return 0;
  const towards = (a) => {
    const foe = tl.stacks[a.target];
    const at = a.at[k] === undefined ? stackPose(tl, foe, t, aimed) : shipPose(tl, foe, a.at[k], t, aimed);
    return wrap(Math.atan2(at.x - pose.x, at.z - pose.z) - pose.h);
  };
  const from = prev ? towards(prev) : 0;
  return from + wrap(towards(cur) - from) * smooth((t - cur.t) / 0.45);
}

export function stackState(s, t) {
  let st = s.states[0];
  for (const x of s.states) {
    if (x.t > t) break;
    st = x;
  }
  let alive = 0;
  for (const k of s.ships) if (k.deathT > t) alive += 1;
  if (alive && s.squad > 1) alive = Math.max(1, st.count);
  return { shields: st.shields, armor: st.armor, alive, gone: t > s.warpOut, onField: alive > 0 && t <= s.warpOut };
}

/** Remaining shields + armour on the field, as a fraction of what each empire brought. */
export function strengthAt(tl, empire, t) {
  let now = 0;
  let max = 0;
  let ships = 0;
  let total = 0;
  for (const s of tl.stacks) {
    if (s.empire !== empire) continue;
    max += s.maxShields + s.maxArmor;
    total += s.count;
    const st = stackState(s, t);
    if (st.alive) ships += st.alive;
    if (st.onField) now += st.shields + st.armor;
  }
  return { hp: now, max, ships, total, frac: max ? now / max : 0 };
}
