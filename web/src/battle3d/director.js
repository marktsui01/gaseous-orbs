// The automatic camera. It reads the finished timeline, so it can line up on the decisive volley
// before it is fired. For each shot it scores several angles (clear line of sight, both subjects in
// frame, light, planet behind) and keeps the best. Camera pose is a pure function of time.
import { clamp, hash, lerp, shipPose, smooth, stackPose, stackState } from "./timeline.js";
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

export function buildDirector(tl, shipInfo, reducedMotion) {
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
      const r = radius[f.a];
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
    // On the receiving end.
    victim(shot, c) {
      const f = shot.fire;
      const v = f.lead.bs;
      const B0 = shipAt(f.b, v, f.impact);
      const A0 = stackAt(f.a, f.impact);
      const dir = angleTo(B0, A0);
      const r = radius[f.b];
      const s = Math.min(spread(f.b, f.launch), r * 4);
      return {
        subjects: (t) => [
          { p: shipAt(f.b, v, t), i: f.b, ship: v, main: true },
          { p: mix(B0, A0, 0.25), i: f.a, soft: true },
        ],
        pose: (t) => {
          const u = (t - shot.t0) / (shot.t1 - shot.t0);
          const B = shipAt(f.b, v, Math.min(t, tl.stacks[f.b].ships[v].deathT));
          const d = (r * 2.6 + s * 0.9 + 2) * c.reach * lerp(1.12, 0.9, smooth(u));
          const a = c.side * lerp(0.75, 1.25, c.lift) + c.side * u * 0.22;
          const out = rotY(dir, a);
          return {
            pos: add(add(B, out, d), [0, 1, 0], r * (0.3 + c.lift * 1.3)),
            look: add(B, dir, r * 0.35),
            fov: 38,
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
          const hold = spread(f.b, f.launch) * 1.6 + radius[f.b] * 2 + 5;
          const total = len(sub(B0, P(0)));
          const along = Math.min(eased(t) * total - 7 * c.reach, total - hold);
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
        if (ang > half * 0.85) score -= (sb.soft ? 0.6 : 2.2) * Math.min(3, ang / half - 0.85 + 0.3);
      }
      score += 0.9 * dot(sunDir, [-view[0], -view[1], -view[2]]); // lit side towards us
      if (tl.replay.planet_name) {
        const toPlanet = norm(sub([PLANET_POS.x, PLANET_POS.y, PLANET_POS.z], pos));
        score += 1.6 * smooth((dot(view, toPlanet) - 0.55) / 0.35);
      }
    }
    return score;
  }

  function resolve(shot, n, prevSide) {
    let best = null;
    const roundish = shot.kind === "wide" || shot.kind === "hero";
    const azs = roundish ? [0, 1, 2, 3, 4, 5, 6, 7].map((k) => (k / 8) * Math.PI * 2 + hash(n, 3)) : [0];
    for (const side of [1, -1]) {
      for (const lift of [0.15, 0.55, 1]) {
        for (const reach of roundish ? [1] : [1, 1.35]) {
          for (const az of azs) {
            const built = makers[shot.kind](shot, { side, lift, reach, az });
            const score =
              scoreShot(shot, built) + (side === prevSide ? 0.4 : 0) - (reach - 1) * 1.5 + hash(n, side + lift * 9, az * 5) * 0.8;
            if (!best || score > best.score) best = { score, side, pose: built.pose };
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
  push("track", 3.3, tl.rounds[0]?.fireT ?? tl.intro + 2, { stack: biggest[0] ?? 0 });

  tl.rounds.forEach((rd, ri) => {
    const fires = tl.fires.filter((f) => f.round === rd.round);
    if (ri > 0) {
      const movers = biggest.filter((i) => {
        const s = tl.stacks[i];
        return stackState(s, rd.t).onField && s.segs.some((g) => g.t0 === rd.t);
      });
      const dur = rd.fireT - rd.t;
      if (movers.length && dur > 1.5 && ri % 2) push("track", rd.t, rd.fireT, { stack: movers[ri % Math.min(2, movers.length)] });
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
