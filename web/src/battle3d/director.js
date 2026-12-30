// The automatic camera. It reads the finished timeline, so it can line up on the decisive volley
// before it is fired. For each shot it scores several angles (attacker and target both in frame, clear
// line of sight, light, planet behind) and keeps the best. Camera pose is a pure function of time.
//
// With `board` on, every round's movement is shown from above over the combat board, always from the
// same side, so close-ups can be placed on the grid.
import { BOARD_Y, boardPos, CELL, clamp, gridToWorld, hash, lerp, shipPose, smooth, stackPose, stackState } from "./timeline.js";
import { PLANET_POS, SUN_DIR } from "./environment.js";

const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const add = (a, b, k = 1) => [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k];
const len = (a) => Math.hypot(a[0], a[1], a[2]);
const norm = (a) => {
  const l = len(a) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
};
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const mix = (a, b, u) => [lerp(a[0], b[0], u), lerp(a[1], b[1], u), lerp(a[2], b[2], u)];
const rotY = (d, a) => [d[0] * Math.cos(a) + d[2] * Math.sin(a), d[1], -d[0] * Math.sin(a) + d[2] * Math.cos(a)];

/**
 * Looks down at the board from its near side, fitting world points into the part of the screen that
 * the panels leave free. `lens` gives the aspect and the covered fraction of each edge.
 */
export function boardPose(points, { aspect, left = 0, right = 0, top = 0, bottom = 0, lift = 0 }, fov = 36, el = 0.95) {
  const [sin, cos] = [Math.sin(el), Math.cos(el)];
  const tanV = Math.tan((fov * Math.PI) / 360);
  const [tx, ty] = [tanV * aspect * (0.96 - left - right), tanV * (0.98 - top - bottom)];
  const lo = [0, 1, 2].map((a) => Math.min(...points.map((p) => p[a])));
  const hi = [0, 1, 2].map((a) => Math.max(...points.map((p) => p[a])));
  const c = lo.map((v, a) => (v + hi[a]) / 2);
  let d = 40;
  for (const p of points) {
    const r = sub(p, c);
    const depth = -r[1] * sin - r[2] * cos;
    d = Math.max(d, Math.abs(r[0]) / tx - depth, Math.abs(r[1] * cos - r[2] * sin) / ty - depth);
  }
  const [sx, sy] = [(left - right) * tanV * aspect * d, (bottom - top - lift) * tanV * d];
  const look = add(c, [-sx, -sy * cos, sy * sin]);
  return { pos: add(look, [0, sin * d, cos * d]), look, fov, fit: true };
}

/** Corners of the part of the board used from time `t` on, with a margin. */
function usedBoard(tl, t) {
  const pts = tl.stacks.filter((s) => stackState(s, t).onField).flatMap((s) => {
    const p = boardPos(s, t);
    return [gridToWorld(p.x, p.y), ...s.segs.filter((g) => g.t1 > t).flatMap((g) => g.pts)];
  });
  if (!pts.length) return null;
  const span = (k) => {
    const [lo, hi] = [Math.min(...pts.map((p) => p[k])), Math.max(...pts.map((p) => p[k]))];
    const half = Math.max(CELL * 2.2, (hi - lo) / 2 + CELL * 1.1);
    // Slide back onto the board where the margin would run off it.
    const mid = clamp((lo + hi) / 2, -CELL * 5.4 + Math.min(half, CELL * 5.4), CELL * 5.4 - Math.min(half, CELL * 5.4));
    return [mid - half, mid + half];
  };
  const [x, z] = [span("x"), span("z")];
  return [[x[0], z[0]], [x[1], z[0]], [x[1], z[1]], [x[0], z[1]]].map((p) => [p[0], BOARD_Y, p[1]]);
}

const CLOSE_IN = 1.6; // seconds the overview takes to move in

/**
 * The view of the whole board. As stacks fall or leave it closes in on the squares still to be used, at
 * the start of a round. It never pulls back, and only moves when there is clearly something to gain.
 */
export function buildOverview(tl, { reducedMotion = false } = {}) {
  const size = (p) => Math.max(p[1][0] - p[0][0], p[2][2] - p[1][2]);
  const steps = [{ t: 0, pts: usedBoard(tl, 0) }];
  if (!reducedMotion) {
    for (const { t } of tl.rounds) {
      const pts = usedBoard(tl, t);
      if (pts && size(pts) < size(steps.at(-1).pts) * 0.85) steps.push({ t, pts });
    }
  }
  return (t) => {
    let k = steps.length - 1;
    while (k > 0 && steps[k].t > t) k--;
    const { t: from, pts } = steps[k];
    return k ? pts.map((p, i) => mix(steps[k - 1].pts[i], p, smooth((t - from) / CLOSE_IN))) : pts;
  };
}

/** Whether a world point is inside the picture. `slide` is how far the picture is moved right, in half-widths. */
export function inFrame(p, cam, aspect, margin = 0.95, slide = 0) {
  const f = norm(sub(cam.look, cam.pos));
  const r = norm([-f[2], 0, f[0]]);
  const u = [r[1] * f[2] - r[2] * f[1], r[2] * f[0] - r[0] * f[2], r[0] * f[1] - r[1] * f[0]];
  const v = sub(p, cam.pos);
  const z = dot(v, f);
  if (z <= 0) return false;
  const tan = Math.tan((cam.fov * Math.PI) / 360);
  return Math.abs(dot(v, r) / (z * tan * aspect) + slide) < margin && Math.abs(dot(v, u)) < z * tan * margin;
}

export function buildDirector(tl, shipInfo, { reducedMotion = false, board = false, lens = { aspect: 1.6 } } = {}) {
  const tmp = {};
  const shipAt = (si, k, t) => {
    const p = shipPose(tl, tl.stacks[si], k, t, tmp);
    return [p.x, p.y, p.z];
  };
  const stackAt = (si, t) => {
    const p = stackPose(tl, tl.stacks[si], t, tmp);
    return [p.x, p.y, p.z];
  };
  const radius = tl.stacks.map((_, i) => shipInfo[i].radius);
  // How far a stack's living ships spread from its centre.
  const spread = (si, t) => {
    const s = tl.stacks[si];
    let r = 0;
    for (const k of s.ships) if (k.deathT > t) r = Math.max(r, Math.hypot(k.offset.x, k.offset.y, k.offset.z));
    return r + radius[si];
  };
  const onField = (t) => tl.stacks.map((s, i) => i).filter((i) => stackState(tl.stacks[i], t).onField);

  function field(t) {
    const ids = onField(t);
    if (!ids.length) return { c: [0, 0, 0], r: 30 };
    const pts = ids.map((i) => stackAt(i, t));
    const c = pts.reduce((m, p) => add(m, p, 1 / pts.length), [0, 0, 0]);
    const r = Math.max(...pts.map((p, k) => len(sub(p, c)) + spread(ids[k], t)));
    return { c, r: Math.max(14, r) };
  }

  // ---- Shot generators: each returns { pose(t), subjects } for a candidate (side, lift, reach) ----
  // Small ships are filmed from further back when they face a bigger one, or being closer makes them look its equal.
  const standBack = (near, far) => clamp(Math.sqrt(radius[far] / radius[near]), 1, 1.8);
  const angleTo = (a, b) => norm([b[0] - a[0], 0, b[2] - a[2]]);

  const makers = {
    wide(shot, c) {
      const f0 = field(shot.t0 + 0.1);
      const f1 = field(shot.t1 - 0.1);
      const az0 = c.az;
      return {
        subjects: (t) => onField(t).map((i) => ({ p: stackAt(i, t), i })),
        pose: (t) => {
          const u = smooth((t - shot.t0) / (shot.t1 - shot.t0));
          const ctr = mix(f0.c, f1.c, u);
          const d = (lerp(f0.r, f1.r, u) * 1.55 + 8) * c.reach * lerp(1.06, 0.94, u);
          const az = az0 + (t - shot.t0) * 0.045 * c.side;
          const el = 0.2 + c.lift * 0.3;
          return {
            pos: add(ctr, [Math.sin(az) * Math.cos(el) * d, Math.sin(el) * d, Math.cos(az) * Math.cos(el) * d]),
            look: add(ctr, [0, -d * 0.03, 0]),
            fov: 42,
          };
        },
      };
    },
    // The manoeuvre seen from above, over the numbered board.
    board(shot) {
      const pts = [];
      for (const t of [shot.t0 + 0.05, shot.t1]) {
        for (const i of onField(t)) {
          const g = boardPos(tl.stacks[i], t);
          for (const [dx, dy] of [[-1.3, -1.3], [1.3, 1.3]]) {
            const w = gridToWorld(g.x + dx, g.y + dy);
            pts.push([w.x, BOARD_Y, w.z]);
          }
        }
      }
      if (!pts.length) pts.push(...usedBoard(tl, 0));
      return {
        subjects: () => [],
        pose: (t) => {
          const p = boardPose(pts, lens, 36, 0.74);
          const u = clamp((t - shot.t0) / (shot.t1 - shot.t0), 0, 1);
          return { ...p, pos: mix(p.pos, p.look, reducedMotion ? 0 : 0.06 * smooth(u)) };
        },
      };
    },
    // Travelling beside a moving stack.
    track(shot, c) {
      const si = shot.stack;
      const mid = (shot.t0 + shot.t1) / 2;
      const s = spread(si, mid);
      const h = stackPose(tl, tl.stacks[si], mid, {}).h;
      const fwd = [Math.sin(h), 0, Math.cos(h)];
      const base = rotY(fwd, c.side * (0.5 + c.lift * 0.5));
      return {
        subjects: (t) => [{ p: stackAt(si, t), i: si, main: true }],
        pose: (t) => {
          const u = (t - shot.t0) / (shot.t1 - shot.t0);
          const p = stackAt(si, t);
          const d = (s * 1.75 + 6) * c.reach;
          const dir = rotY(base, c.side * lerp(-0.2, 0.3, u));
          return {
            pos: add(add(p, dir, d), [0, 1, 0], s * (0.12 + c.lift * 0.45) + 1.2),
            look: add(p, fwd, s * 0.15),
            fov: 38,
          };
        },
      };
    },
    // Over the shooter's shoulder at its target.
    shoulder(shot, c) {
      const f = shot.fire;
      const t = f.launch;
      const lead = f.lead;
      const A0 = shipAt(lead.a, lead.as, t);
      const B0 = stackAt(f.b, t);
      const dir = angleTo(A0, B0);
      const right = rotY(dir, Math.PI / 2);
      const r = radius[f.a] * standBack(f.a, f.b);
      return {
        subjects: (tt) => [
          { p: shipAt(lead.a, lead.as, tt), i: f.a, ship: lead.as, near: true },
          { p: stackAt(f.b, tt), i: f.b, main: true },
        ],
        pose: (tt) => {
          const u = (tt - shot.t0) / (shot.t1 - shot.t0);
          const A = shipAt(lead.a, lead.as, tt);
          const B = stackAt(f.b, tt);
          let pos = add(A, dir, -r * (3.0 * c.reach) + u * r * 0.7);
          pos = add(pos, right, c.side * r * (1.5 - u * 0.35));
          pos = add(pos, [0, 1, 0], r * (0.65 + c.lift * 1.0));
          return { pos, look: mix(A, B, 0.62), fov: 40 };
        },
      };
    },
    // On the receiving end: past the victim, looking back at whoever is shooting.
    victim(shot, c) {
      const f = shot.fire;
      const v = f.lead.bs;
      const B0 = shipAt(f.b, v, f.impact);
      const A0 = stackAt(f.a, f.launch);
      const L = len(sub(A0, B0));
      const dir = angleTo(B0, A0);
      const r = radius[f.b];
      const s = Math.min(spread(f.b, f.launch), r * 3);
      return {
        subjects: (t) => [
          { p: shipAt(f.b, v, t), i: f.b, ship: v, main: true },
          { p: A0, i: f.a },
        ],
        pose: (t) => {
          const u = (t - shot.t0) / (shot.t1 - shot.t0);
          const B = shipAt(f.b, v, Math.min(t, tl.stacks[f.b].ships[v].deathT));
          const d = (r * 2.5 + s * 0.8 + 3) * standBack(f.b, f.a) * c.reach * lerp(1.1, 0.92, smooth(u));
          const out = rotY(dir, c.side * (c.angle + u * 0.16));
          return {
            pos: add(add(B, out, d), [0, 1, 0], r * (0.35 + c.lift * 1.2)),
            look: add(B, dir, Math.min(L * 0.5, d * 0.75)),
            fov: 42,
          };
        },
      };
    },
    // Riding behind a torpedo salvo.
    chase(shot, c) {
      const f = shot.fire;
      const s = f.lead;
      const P = (u) => {
        const v = 1 - u;
        return [0, 1, 2].map((i) => v * v * s.p0[i] + 2 * v * u * s.p1[i] + u * u * s.p2[i]);
      };
      const eased = (t) => {
        const u = clamp((t - s.t0) / (s.t1 - s.t0), 0, 1);
        return lerp(u, u * u, 0.45);
      };
      const B0 = stackAt(f.b, f.impact);
      const dir = norm(sub(B0, P(0)));
      const right = rotY(angleTo(P(0), B0), Math.PI / 2);
      return {
        subjects: (t) => [{ p: stackAt(f.b, t), i: f.b, main: true }],
        pose: (t) => {
          const hold = spread(f.b, f.launch) * 1.4 + radius[f.b] * 2 + 5;
          const total = len(sub(B0, P(0)));
          // Start behind the launching ship, then close in with the salvo.
          const back = lerp(radius[f.a] * 2.6 + 7, 7, smooth(eased(t) * 2.5)) * c.reach;
          const along = Math.min(eased(t) * total - back, total - hold);
          let pos = add(P(0), dir, along);
          pos = add(pos, right, c.side * (2.2 + 1.5 * c.lift));
          pos = add(pos, [0, 1, 0], 1.6 + c.lift * 3);
          return { pos, look: mix(P(Math.min(1, eased(t) + 0.15)), B0, 0.7), fov: 48 };
        },
      };
    },
    hero(shot, c) {
      const ids = onField(shot.t0);
      const si = ids.sort((a, b) => strength(b) - strength(a))[0] ?? 0;
      const s = spread(si, shot.t0);
      return {
        subjects: (t) => [{ p: stackAt(si, t), i: si, main: true }],
        pose: (t) => {
          const u = (t - shot.t0) / (shot.t1 - shot.t0);
          const p = stackAt(si, t);
          const az = c.az + c.side * u * 0.55;
          const d = (s * 1.9 + 9) * c.reach * lerp(0.9, 1.3, u);
          const el = 0.1 + c.lift * 0.25;
          return {
            pos: add(p, [Math.sin(az) * Math.cos(el) * d, Math.sin(el) * d, Math.cos(az) * Math.cos(el) * d]),
            look: p,
            fov: 38,
          };
        },
      };
    },
  };

  function strength(i) {
    const s = tl.stacks[i];
    return s.value * s.count;
  }

  // ---- Scoring -----------------------------------------------------------------------------------
  const sunDir = [SUN_DIR.x, SUN_DIR.y, SUN_DIR.z];
  function scoreShot(shot, built) {
    let score = 0;
    const span = shot.t1 - shot.t0;
    // Reward showing whole exchanges: the attacker as it fires and the target as it is hit.
    for (const f of tl.fires) {
      if (f.impact < shot.t0 || f.launch > shot.t1) continue;
      const w = f === shot.fire ? 5 : 1;
      const seen = (i, ship, t) => t >= shot.t0 && t <= shot.t1 && inFrame(shipAt(i, ship, t), built.pose(t), lens.aspect, 0.95, board ? lens.slide : 0);
      const a = seen(f.a, f.lead.as, f.launch);
      const b = seen(f.b, f.lead.bs, f.impact);
      score += w * (a && b ? 1 : a || b ? 0.3 : 0);
    }
    for (const u of [0.08, 0.35, 0.65, 0.95]) {
      const t = shot.t0 + span * u;
      const { pos, look, fov } = built.pose(t);
      const view = norm(sub(look, pos));
      const subjects = built.subjects(t);
      const own = new Set(subjects.map((s) => s.i));
      for (let i = 0; i < tl.stacks.length; i++) {
        const s = tl.stacks[i];
        if (!stackState(s, t).onField) continue;
        for (let k = 0; k < s.ships.length; k++) {
          if (s.ships[k].deathT < t) continue;
          const p = shipAt(i, k, t);
          const rel = sub(p, pos);
          const d = len(rel);
          if (d < radius[i] * 1.5 + 0.8) score -= 9;
          // Does this ship stand between the camera and the main subject?
          for (const sb of subjects) {
            if (!sb.main || (sb.i === i && (sb.ship === undefined || sb.ship === k))) continue;
            const to = sub(sb.p, pos);
            const L = len(to);
            const n = norm(to);
            const a = dot(rel, n);
            if (a > 0 && a < L - radius[i]) {
              const off = len(sub(rel, [n[0] * a, n[1] * a, n[2] * a]));
              if (off < radius[i]) score -= own.has(i) ? 1.2 : 3.5;
            }
          }
        }
      }
      const half = ((fov * Math.PI) / 180) * 0.5;
      for (const sb of subjects) {
        const ang = Math.acos(clamp(dot(norm(sub(sb.p, pos)), view), -1, 1));
        if (ang > half * 0.85) score -= 2.2 * Math.min(3, ang / half - 0.85 + 0.3);
      }
      score += 0.9 * dot(sunDir, [-view[0], -view[1], -view[2]]); // lit side towards us
      if (tl.replay.planet_name) {
        const toPlanet = norm(sub([PLANET_POS.x, PLANET_POS.y, PLANET_POS.z], pos));
        score += 0.9 * smooth((dot(view, toPlanet) - 0.55) / 0.35);
      }
    }
    return score;
  }

  function resolve(shot, n, prevSide) {
    if (shot.kind === "board") return { ...shot, pose: makers.board(shot).pose, side: prevSide, score: 0 };
    let best = null;
    const roundish = shot.kind === "wide" || shot.kind === "hero";
    const azs = roundish ? [0, 1, 2, 3, 4, 5, 6, 7].map((k) => (k / 8) * Math.PI * 2 + hash(n, 3)) : [0];
    const angles = shot.kind === "victim" ? [1.75, 2.2, 2.65] : [0];
    for (const side of [1, -1]) {
      for (const lift of [0.15, 0.55, 1]) {
        for (const reach of roundish ? [1] : [1, 1.35]) {
          for (const az of azs) {
            for (const angle of angles) {
              const built = makers[shot.kind](shot, { side, lift, reach, az, angle });
              const score =
                scoreShot(shot, built) + (side === prevSide ? 0.4 : 0) - (reach - 1) * 1.5 + hash(n, side + lift * 9, (az + angle) * 5) * 0.8;
              if (!best || score > best.score) best = { score, side, pose: built.pose };
            }
          }
        }
      }
    }
    return { ...shot, pose: best.pose, side: best.side, score: best.score };
  }

  // ---- Shot list ---------------------------------------------------------------------------------
  const plan = [];
  const push = (kind, t0, t1, extra = {}) => {
    if (t1 - t0 > 0.05) plan.push({ kind, t0, t1, ...extra });
  };
  const biggest = tl.stacks.map((_, i) => i).filter((i) => tl.stacks[i].family !== "starbase").sort((a, b) => strength(b) - strength(a));
  push("wide", 0, 3.3);
  push(board ? "board" : "track", 3.3, tl.rounds[0]?.fireT ?? tl.intro + 2, { stack: biggest[0] ?? 0 });

  tl.rounds.forEach((rd, ri) => {
    const fires = tl.fires.filter((f) => f.round === rd.round);
    if (ri > 0) {
      const movers = biggest.filter((i) => {
        const s = tl.stacks[i];
        return stackState(s, rd.t).onField && s.segs.some((g) => g.t0 === rd.t);
      });
      const dur = rd.fireT - rd.t;
      if (movers.length && board) push("board", rd.t, rd.fireT);
      else if (movers.length && dur > 1.5 && ri % 2) push("track", rd.t, rd.fireT, { stack: movers[ri % Math.min(2, movers.length)] });
      else push("wide", rd.t, rd.fireT);
    }
    let t = rd.fireT;
    const end = rd.end;
    let guard = 0;
    while (t < end - 0.05 && guard++ < 8) {
      // Best event we can still set up, preferring kills that are a short beat away.
      const rest = fires.filter((f) => f.end > t + 0.7);
      if (!rest.length) break;
      const top = rest.reduce((m, f) => (f.score - Math.max(0, f.end - t - 3.2) * 0.6 > m.score - Math.max(0, m.end - t - 3.2) * 0.6 ? f : m));
      const quiet = top.score < 0.6;
      const lead = top.torp ? 1.9 : 1.3;
      let start = Math.max(t, top.end - lead - 1.2);
      if (start - t < 1.5) start = t;
      else {
        const opener = rest.find((f) => f.launch < start) || rest[0];
        push(quiet ? "wide" : "shoulder", t, start, { fire: opener });
      }
      let stop = Math.min(end, Math.max(top.end + (top.wiped ? 1.7 : top.kills ? 1.1 : 0.6), start + 2.3));
      if (end - stop < 1.4) stop = end;
      const flight = top.lead.t1 - top.lead.t0;
      const kind = quiet
        ? hash(ri, guard) > 0.5 ? "wide" : "shoulder"
        : top.torp && flight > 1.3 && hash(ri, guard, 5) > 0.45 ? "chase"
        : top.kills ? "victim"
        : hash(ri, guard, 2) > 0.5 ? "shoulder" : "victim";
      push(kind, start, stop, { fire: top });
      t = stop;
    }
    if (t < end) push("wide", t, end);
  });
  push("hero", plan.length ? plan[plan.length - 1].t1 : 0, tl.duration + 1);

  // Fold slivers into their neighbour so no shot is too short to read.
  const merged = [];
  for (const s of plan) {
    const last = merged[merged.length - 1];
    const sliver = s.t1 - s.t0 < 1.1;
    if (last && sliver && s.fire?.kills) {
      // A kill must stay on screen: borrow time from the previous shot, or take it over.
      const want = Math.max(last.t0, s.t1 - 2.4);
      if (want - last.t0 < 1.3) merged[merged.length - 1] = { ...s, t0: last.t0 };
      else {
        last.t1 = want;
        merged.push({ ...s, t0: want });
      }
    } else if (last && (sliver || (last.kind === "wide" && s.kind === "wide" && s.t1 - last.t0 < 5))) last.t1 = s.t1;
    else merged.push({ ...s });
  }
  // Every stack that is wiped out gets its moment, even when another volley won the slot.
  let lastWipe = -9;
  for (const f of tl.fires.filter((x) => x.wiped).sort((a, b) => a.end - b.end)) {
    const covered = merged.find((s) => s.t0 <= f.end - 0.6 && s.t1 > f.end + 0.5);
    if ((covered && covered.fire?.b === f.b && covered.kind !== "wide") || f.end - lastWipe < 2.6) continue;
    lastWipe = f.end;
    const [a, b] = [f.end - 1.5, f.end + 1.4];
    const out = [];
    for (const s of merged) {
      if (s.t1 <= a || s.t0 >= b) out.push(s);
      else {
        if (a - s.t0 > 0.9) out.push({ ...s, t1: a });
        if (s.t1 - b > 0.9) out.push({ ...s, t0: b });
      }
    }
    out.push({ kind: "victim", t0: a, t1: b, fire: f });
    out.sort((x, y) => x.t0 - y.t0);
    // Close any gap a dropped remainder left behind.
    for (let i = 0; i + 1 < out.length; i++) {
      if (out[i].fire === f && out[i].kind === "victim") out[i].t1 = out[i + 1].t0;
      else if (out[i + 1].fire === f) out[i + 1].t0 = out[i].t1;
    }
    merged.splice(0, merged.length, ...out);
  }

  let side = 1;
  const shots = merged.map((s, i) => {
    const r = resolve(s, i, side);
    side = r.side;
    return r;
  });

  const noise = (t, k) => Math.sin(t * 1.3 + k * 9) * 0.6 + Math.sin(t * 2.9 + k * 5) * 0.3 + Math.sin(t * 7.1 + k * 3) * 0.1;

  return {
    shots,
    shotIndex(t) {
      let i = 0;
      while (i + 1 < shots.length && shots[i + 1].t0 <= t) i += 1;
      return i;
    },
    pose(t) {
      const s = shots[this.shotIndex(t)];
      const p = s.pose(t);
      const d = len(sub(p.look, p.pos));
      const k = reducedMotion ? 0 : d * 0.004;
      p.look = add(p.look, [noise(t, 1) * k, noise(t, 2) * k, noise(t, 3) * k]);
      return p;
    },
  };
}
