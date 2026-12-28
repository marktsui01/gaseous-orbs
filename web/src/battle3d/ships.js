// Procedural warships. Each hull family has its own silhouette, and the design's real components
// decide what is bolted on: turrets, torpedo tubes, armour plates, shield emitters, engines.
//
// Everything is built from small closed parts that remember their own centre, so the shader can
// blow a ship apart along its real seams.
import {
  BufferAttribute,
  BufferGeometry,
  Color,
  DoubleSide,
  InstancedBufferAttribute,
  InstancedMesh,
  MeshStandardMaterial,
} from "../../vendor/three.min.js";
import { clamp, hash, hashString } from "./timeline.js";

const HULL = [0.2, 0.225, 0.265];
const DARK = [0.05, 0.056, 0.07];
const LIGHT = [0.36, 0.39, 0.44];
const SHIELD_GLOW = [0.35, 0.8, 1.0];

class Kit {
  constructor(accent, seed) {
    this.accent = accent;
    this.seed = seed;
    this.n = 0;
    this.pos = [];
    this.col = [];
    this.mat = []; // glow, window density
    this.part = []; // part centre + random
    this.muzzles = [];
    this.nozzles = [];
  }

  rnd() {
    this.n += 1;
    return hash(this.seed, this.n);
  }

  /** Runs `build`, then stamps every vertex it added with a shared part centre. */
  piece(build) {
    const start = this.pos.length;
    build();
    const c = [0, 0, 0];
    const count = (this.pos.length - start) / 3;
    for (let i = start; i < this.pos.length; i += 3) {
      for (let a = 0; a < 3; a++) c[a] += this.pos[i + a] / count;
    }
    const r = this.rnd();
    for (let i = 0; i < count; i++) this.part.push(c[0], c[1], c[2], r);
  }

  tri(a, b, c, color, glow = 0, win = 0) {
    this.pos.push(...a, ...b, ...c);
    for (let i = 0; i < 3; i++) {
      this.col.push(...color);
      this.mat.push(glow, win);
    }
  }

  quad(a, b, c, d, color, glow, win) {
    this.tri(a, b, c, color, glow, win);
    this.tri(a, c, d, color, glow, win);
  }

  /** Box centred at (x, y, z); `taper` scales the front face, `lift` shifts it up. */
  box(x, y, z, w, h, l, color = HULL, { taper = 1, lift = 0, glow = 0, win = 0 } = {}) {
    this.piece(() => {
      const [hw, hh, hl] = [w / 2, h / 2, l / 2];
      const v = (sx, sy, front) => {
        const k = front ? taper : 1;
        return [x + sx * hw * k, y + sy * hh * k + (front ? lift : 0), z + (front ? hl : -hl)];
      };
      const [a, b, c, d] = [v(-1, -1, 0), v(1, -1, 0), v(1, 1, 0), v(-1, 1, 0)];
      const [e, f, g, i] = [v(-1, -1, 1), v(1, -1, 1), v(1, 1, 1), v(-1, 1, 1)];
      this.quad(a, b, c, d, color, glow, win);
      this.quad(e, f, g, i, color, glow, win);
      this.quad(a, b, f, e, color, glow, win);
      this.quad(d, c, g, i, color, glow, win);
      this.quad(a, d, i, e, color, glow, win);
      this.quad(b, c, g, f, color, glow, win);
    });
  }

  /** Mirrored pair of boxes. */
  pair(x, y, z, w, h, l, color, opts) {
    this.box(x, y, z, w, h, l, color, opts);
    this.box(-x, y, z, w, h, l, color, opts);
  }

  /** Octagonal hull through sections [{ z, w, h, y }]; each segment is its own breakable part. */
  loft(sections, { bevel = 0.42, win = 1, stripe = -1, x = 0, color = HULL } = {}) {
    const ring = (s) => {
      const b = 1 - bevel;
      const y = s.y || 0;
      return [
        [s.w, s.h * b], [s.w * b, s.h], [-s.w * b, s.h], [-s.w, s.h * b],
        [-s.w, -s.h * b], [-s.w * b, -s.h], [s.w * b, -s.h], [s.w, -s.h * b],
      ].map(([px, py]) => [x + px, y + py, s.z]);
    };
    for (let i = 0; i + 1 < sections.length; i++) {
      this.piece(() => {
        const [a, b] = [ring(sections[i]), ring(sections[i + 1])];
        for (let k = 0; k < 8; k++) {
          const m = (k + 1) % 8;
          const accent = i === stripe && (k === 0 || k === 2 || k === 1);
          const c = accent ? this.accent : k >= 4 && k <= 6 ? DARK.map((v) => v * 2) : color;
          this.quad(a[k], a[m], b[m], b[k], c, 0, k === 7 || k === 3 ? win : accent ? 0 : win * 0.35);
        }
        for (const r of [a, b]) for (let k = 1; k < 7; k++) this.tri(r[0], r[k], r[k + 1], DARK, 0, 0);
      });
    }
  }

  /** Flat plate from an outline in x/z, mirrored to both sides. */
  wing(outline, y, thick, { color = HULL, rise = 0, tip = false } = {}) {
    for (const side of [1, -1]) {
      this.piece(() => {
        const maxX = Math.max(...outline.map((p) => p[0]));
        const at = ([x, z], s) => {
          const u = x / maxX;
          return [side * x, y + rise * u + s * thick * 0.5 * (1 - u * 0.65), z];
        };
        const n = outline.length;
        for (let i = 1; i < n - 1; i++) {
          this.tri(at(outline[0], 1), at(outline[i], 1), at(outline[i + 1], 1), color, 0, 0);
          this.tri(at(outline[0], -1), at(outline[i], -1), at(outline[i + 1], -1), DARK.map((v) => v * 2), 0, 0);
        }
        for (let i = 0; i < n; i++) {
          const j = (i + 1) % n;
          const edge = tip && outline[i][0] > maxX * 0.98 && outline[j][0] > maxX * 0.98;
          this.quad(at(outline[i], 1), at(outline[j], 1), at(outline[j], -1), at(outline[i], -1), edge ? this.accent : DARK, edge ? 2.2 : 0, 0);
        }
      });
    }
  }

  /** Cylinder along z (or y) with an optional glowing end. */
  tube(x, y, z, r, l, color = DARK, { sides = 8, axis = "z", r2 = r, capGlow = 0, capColor = color } = {}) {
    this.piece(() => {
      const p = (k, end) => {
        const a = (k / sides) * Math.PI * 2;
        const rr = end ? r2 : r;
        const [c, s] = [Math.cos(a) * rr, Math.sin(a) * rr];
        const o = end ? l / 2 : -l / 2;
        return axis === "z" ? [x + c, y + s, z + o] : [x + c, y + o, z + s];
      };
      const mid = (end) => {
        const o = end ? l / 2 : -l / 2;
        return axis === "z" ? [x, y, z + o] : [x, y + o, z];
      };
      for (let k = 0; k < sides; k++) {
        this.quad(p(k, 0), p(k + 1, 0), p(k + 1, 1), p(k, 1), color, 0, 0);
        this.tri(mid(0), p(k, 0), p(k + 1, 0), axis === "z" ? capColor : color, axis === "z" ? capGlow : 0, 0);
        this.tri(mid(1), p(k, 1), p(k + 1, 1), axis === "y" ? capColor : color, axis === "y" ? capGlow : 0, 0);
      }
    });
  }

  /** Glowing accent line. */
  strip(x, y, z, w, h, l, glow = 2.4) {
    this.box(x, y, z, w, h, l, this.accent, { glow });
  }

  engine(x, y, z, r) {
    this.tube(x, y, z, r * 0.92, r * 2.2, DARK, { r2: r * 1.05 });
    this.tube(x, y, z - r * 1.1, r * 0.78, r * 0.25, DARK, { capGlow: 5, capColor: [0.55, 0.8, 1.0] });
    this.nozzles.push([x, y, z - r * 1.2, r]);
  }

  turret(x, y, z, s, up = 1) {
    this.tube(x, y, z, s * 0.62, s * 0.4, DARK, { axis: "y" });
    this.box(x, y + up * s * 0.42, z, s * 1.05, s * 0.5, s * 1.25, LIGHT, { taper: 0.72 });
    for (const dx of [-0.26, 0.26]) this.tube(x + dx * s, y + up * s * 0.44, z + s * 1.25, s * 0.1, s * 1.5, DARK, { sides: 6 });
    this.muzzles.push({ beam: true, p: [x, y + up * s * 0.44, z + s * 2] });
  }

  launcher(x, y, z, s) {
    this.box(x, y, z, s * 0.95, s * 0.95, s * 2.1, this.accent.map((v) => v * 0.55 + 0.12));
    for (const dx of [-0.22, 0.22]) {
      for (const dy of [-0.22, 0.22]) {
        this.box(x + dx * s, y + dy * s, z + s * 1.07, s * 0.28, s * 0.28, s * 0.06, [1, 0.45, 0.15], { glow: 1.6 });
      }
    }
    this.muzzles.push({ beam: false, p: [x, y, z + s * 1.2] });
  }

  emitter(x, y, z, s) {
    this.tube(x, y, z, s * 0.6, s * 0.35, DARK, { axis: "y", r2: s * 0.42 });
    this.tube(x, y + s * 0.3, z, s * 0.34, s * 0.3, SHIELD_GLOW, { axis: "y", r2: s * 0.12, capGlow: 2.5 });
  }

  greebles(count, w, y, z0, z1, s) {
    for (let i = 0; i < count; i++) {
      const x = (this.rnd() - 0.5) * 2 * w;
      const z = z0 + this.rnd() * (z1 - z0);
      const [a, b, c] = [0.5 + this.rnd(), 0.4 + this.rnd() * 0.8, 0.5 + this.rnd() * 1.4];
      this.box(x, y + b * s * 0.3, z, a * s, b * s, c * s, this.rnd() > 0.6 ? LIGHT : DARK.map((v) => v * 2.2));
    }
  }
}

/** Counts of what the design actually carries. */
export function loadoutOf(design, catalog) {
  const comps = new Map((catalog?.components || []).map((c) => [c.id, c]));
  const out = { beams: 0, torps: 0, shields: 0, armor: 0, engines: 0, sensors: 0 };
  for (const sl of design?.slots || []) {
    const kind = comps.get(sl.component)?.kind;
    if (!kind || typeof kind !== "object") continue;
    if (kind.Beam) out.beams += sl.count;
    else if (kind.Torpedo) out.torps += sl.count;
    else if (kind.Shield || kind.ShieldWithCloak) out.shields += sl.count;
    else if (kind.Armor || kind.ArmorWithCloak) out.armor += sl.count;
    else if (kind.Sharmor) {
      out.shields += sl.count;
      out.armor += sl.count;
    } else if (kind.Engine) out.engines += sl.count;
    else if (kind.Computer || kind.Jammer || kind.Scanner) out.sensors += sl.count;
  }
  return out;
}

const BUILDERS = {
  escort(k, fit) {
    k.loft(
      [
        { z: 2.2, w: 0.07, h: 0.05, y: -0.04 },
        { z: 1.1, w: 0.26, h: 0.19 },
        { z: -0.2, w: 0.42, h: 0.3 },
        { z: -1.2, w: 0.4, h: 0.3 },
        { z: -1.6, w: 0.28, h: 0.22 },
      ],
      { stripe: 1 }
    );
    k.box(0, 0.34, 0.1, 0.3, 0.2, 0.8, DARK, { taper: 0.4 });
    k.box(0, 0.36, 0.42, 0.2, 0.09, 0.2, [0.6, 0.85, 1], { glow: 1.4 });
    k.wing([[0.3, 0.55], [1.55, -0.95], [1.55, -1.45], [0.3, -1.1]], -0.03, 0.13, { rise: -0.28, tip: true });
    k.wing([[0.2, -0.75], [0.55, -1.5], [0.5, -1.8], [0.2, -1.5]], 0.25, 0.08, { color: k.accent, rise: 0.55 });
    for (const x of [-0.24, 0.24]) k.engine(x, 0, -1.6, 0.19);
    const guns = clamp(Math.ceil(fit.beams / 2), 0, 2);
    for (let i = 0; i < guns; i++) k.turret(0, i ? -0.32 : 0.32, i ? 0.5 : -0.6, 0.26, i ? -1 : 1);
    if (fit.torps) for (const x of [-0.78, 0.78]) k.launcher(x, -0.24, -0.5, 0.26);
    return [1.6, 0.6, 2.2];
  },

  cruiser(k, fit) {
    k.loft(
      [
        { z: 3.3, w: 0.16, h: 0.12, y: -0.1 },
        { z: 2.3, w: 0.52, h: 0.3, y: -0.05 },
        { z: 0.6, w: 0.68, h: 0.46 },
        { z: -1.0, w: 0.86, h: 0.55 },
        { z: -2.4, w: 0.72, h: 0.5 },
        { z: -2.9, w: 0.5, h: 0.36 },
      ],
      { stripe: 2 }
    );
    k.box(0, 0.75, -1.1, 0.62, 0.5, 1.3, HULL, { taper: 0.6, win: 1 });
    k.box(0, 1.08, -1.2, 0.9, 0.16, 0.4, LIGHT);
    k.strip(0, 1.08, -0.98, 0.7, 0.07, 0.05, 2);
    k.wing([[0.5, -0.3], [1.9, -1.1], [1.9, -2.0], [0.5, -1.9]], -0.02, 0.24, { rise: -0.2 });
    for (const x of [-1.95, 1.95]) {
      k.loft(
        [
          { z: 0.5, w: 0.12, h: 0.12, y: -0.22 },
          { z: -0.2, w: 0.32, h: 0.34, y: -0.22 },
          { z: -2.5, w: 0.32, h: 0.34, y: -0.22 },
          { z: -2.9, w: 0.22, h: 0.24, y: -0.22 },
        ],
        { x, stripe: 1, win: 0 }
      );
      k.strip(x * 1.17, -0.22, -1.3, 0.05, 0.08, 1.7);
      k.engine(x, -0.22, -2.95, 0.27);
    }
    if (fit.engines > 1) k.engine(0, 0, -2.95, 0.34);
    k.greebles(9, 0.5, 0.5, -2.2, 1.4, 0.2);
    const guns = clamp(Math.ceil(fit.beams / 2), 0, 4);
    const spots = [[0, 0.44, 1.35, 1], [0, 0.52, 0.25, 1], [0, -0.44, 1.0, -1], [0, -0.54, -0.8, -1]];
    for (let i = 0; i < guns; i++) k.turret(spots[i][0], spots[i][1], spots[i][2], 0.38, spots[i][3]);
    const tubes = clamp(Math.ceil(fit.torps / 2), 0, 3);
    for (let i = 0; i < tubes; i++) for (const s of [-1, 1]) k.launcher(s * (0.98 + i * 0.36), -0.3, 0.1 - i * 0.7, 0.34);
    for (let i = 0; i < clamp(fit.armor, 0, 4); i++) k.pair(0.83, 0.02, 1.3 - i * 0.85, 0.12, 0.5, 0.72, LIGHT);
    for (let i = 0; i < clamp(fit.shields, 0, 2); i++) k.emitter(0, 0.56 - i * 1.2, -2.15, 0.34);
    if (fit.sensors) k.tube(0.3, 1.45, -1.3, 0.03, 0.8, LIGHT, { axis: "y", sides: 4, capGlow: 3, capColor: [1, 0.3, 0.2] });
    return [2.4, 1.1, 3.3];
  },

  capital(k, fit) {
    k.loft(
      [
        { z: 6.4, w: 0.9, h: 0.22, y: -0.15 },
        { z: 5.3, w: 1.55, h: 0.55, y: -0.1 },
        { z: 3.9, w: 1.25, h: 0.6 },
        { z: 3.2, w: 0.72, h: 0.55 },
        { z: 1.6, w: 0.95, h: 0.78 },
        { z: -0.6, w: 1.45, h: 1.0 },
        { z: -3.2, w: 1.55, h: 1.05 },
        { z: -5.0, w: 1.1, h: 0.8 },
      ],
      { stripe: 1, bevel: 0.36 }
    );
    k.strip(0, 0.0, 6.42, 1.5, 0.08, 0.06, 3);
    k.wing([[1.2, 0.6], [2.6, -0.4], [3.5, -2.6], [3.3, -5.4], [1.2, -4.4]], -0.05, 0.6, { rise: -0.5 });
    k.wing([[1.4, -1.2], [2.6, -2.8], [2.5, -4.6], [1.4, -4.0]], 0.3, 0.2, { color: k.accent.map((v) => v * 0.7), rise: -0.45 });
    for (const x of [-3.35, 3.35]) {
      k.loft([{ z: -0.8, w: 0.14, h: 0.14, y: -0.5 }, { z: -2.0, w: 0.4, h: 0.5, y: -0.5 }, { z: -5.2, w: 0.42, h: 0.5, y: -0.5 }], { x, stripe: 1 });
      k.strip(x * 1.13, -0.5, -3.4, 0.05, 0.12, 2.6);
      k.engine(x, -0.5, -5.4, 0.42);
    }
    // Command tower
    k.box(0, 1.35, -2.4, 1.25, 0.9, 2.3, HULL, { taper: 0.75, win: 1 });
    k.box(0, 2.1, -2.8, 0.85, 0.75, 1.2, HULL, { taper: 0.8, win: 1 });
    k.box(0, 2.6, -2.75, 1.7, 0.24, 0.6, LIGHT);
    k.strip(0, 2.6, -2.43, 1.4, 0.09, 0.05, 2.4);
    k.tube(0.4, 3.2, -2.9, 0.04, 1.1, LIGHT, { axis: "y", sides: 4, capGlow: 3, capColor: [1, 0.3, 0.2] });
    k.tube(-0.35, 3.0, -2.9, 0.03, 0.7, LIGHT, { axis: "y", sides: 4 });
    for (const [x, y] of [[-0.62, 0.32], [0.62, 0.32], [-0.62, -0.42], [0.62, -0.42]]) k.engine(x, y, -5.1, 0.46);
    k.greebles(22, 1.0, 0.95, -4.4, 1.2, 0.3);
    k.greebles(8, 1.0, 0.5, 3.9, 5.2, 0.24);
    const guns = clamp(Math.ceil(fit.beams / 3), 0, 8);
    const spots = [
      [0, 0.72, 2.3, 1], [0, 1.0, 0.4, 1], [-0.95, 0.5, 4.4, 1], [0.95, 0.5, 4.4, 1],
      [0, -0.75, 2.2, -1], [0, -1.02, -0.6, -1], [-2.5, 0.1, -2.6, 1], [2.5, 0.1, -2.6, 1],
    ];
    for (let i = 0; i < guns; i++) k.turret(spots[i][0], spots[i][1], spots[i][2], 0.58, spots[i][3]);
    const tubes = clamp(Math.ceil(fit.torps / 4), 0, 4);
    for (let i = 0; i < tubes; i++) for (const s of [-1, 1]) k.launcher(s * (1.7 + i * 0.42), -0.55, -0.4 - i * 0.7, 0.46);
    for (let i = 0; i < clamp(Math.ceil(fit.armor / 1.5), 0, 5); i++) k.pair(1.52, 0.1, 0.2 - i * 1.0, 0.18, 1.0, 0.86, LIGHT);
    for (let i = 0; i < clamp(Math.ceil(fit.shields / 2), 0, 4); i++) k.emitter((i % 2 ? 1 : -1) * 0.8, 1.05, 0.2 - Math.floor(i / 2) * 4.2, 0.5);
    return [3.9, 2.2, 6.5];
  },

  bomber(k, fit) {
    k.loft([{ z: 1.9, w: 0.2, h: 0.12 }, { z: 0.9, w: 0.62, h: 0.38 }, { z: -1.2, w: 0.72, h: 0.46 }, { z: -1.8, w: 0.5, h: 0.32 }], { stripe: 1, win: 0.5 });
    k.wing([[0.4, 1.0], [3.1, -1.0], [3.1, -1.6], [1.8, -1.2], [0.4, -1.6]], 0, 0.36, { rise: 0.2, tip: true });
    k.wing([[0.6, 0.35], [2.3, -0.85], [2.0, -1.05], [0.6, -0.6]], 0.2, 0.06, { color: k.accent });
    k.box(0, 0.44, 0.5, 0.5, 0.24, 0.8, [0.5, 0.75, 0.9], { taper: 0.4, glow: 0.5 });
    k.box(0, -0.5, -0.2, 0.75, 0.22, 1.7, DARK);
    for (let i = 0; i < 4; i++) k.box(0, -0.62, 0.4 - i * 0.4, 0.5, 0.06, 0.22, [1, 0.35, 0.1], { glow: 2.2 });
    for (const x of [-1.15, -0.4, 0.4, 1.15]) k.engine(x, 0.02, -1.6, 0.24);
    if (fit.beams) k.turret(0, 0.46, -0.7, 0.3);
    return [3.1, 0.8, 1.9];
  },

  utility(k, fit) {
    k.box(0, 0, 0, 0.36, 0.36, 4.4, DARK);
    k.loft([{ z: 2.9, w: 0.3, h: 0.24 }, { z: 2.3, w: 0.56, h: 0.5 }, { z: 1.5, w: 0.56, h: 0.5 }], { stripe: 1 });
    for (let i = 0; i < 3; i++) {
      for (const [x, y] of [[-0.62, 0.42], [0.62, 0.42], [-0.62, -0.46], [0.62, -0.46]]) {
        const c = hash(k.seed, i, x * 10 + y) > 0.6 ? k.accent.map((v) => v * 0.75) : HULL;
        k.box(x, y, 0.85 - i * 1.0, 1.05, 0.74, 0.88, c);
      }
    }
    k.loft([{ z: -1.8, w: 0.6, h: 0.5 }, { z: -2.7, w: 0.75, h: 0.55 }], { win: 1 });
    for (const x of [-0.4, 0.4]) k.engine(x, 0, -2.75, 0.3);
    if (fit.beams) k.turret(0, 0.5, 1.9, 0.26);
    return [1.3, 0.95, 2.9];
  },

  starbase(k, fit) {
    // Core spindle
    k.tube(0, 0, 0, 2.2, 5, HULL, { axis: "y", sides: 12 });
    k.tube(0, 3.4, 0, 2.2, 1.8, LIGHT, { axis: "y", sides: 12, r2: 1.0 });
    k.tube(0, -3.6, 0, 1.0, 2.4, HULL, { axis: "y", sides: 12, r2: 2.2 });
    k.tube(0, 5.6, 0, 0.42, 2.8, DARK, { axis: "y", sides: 8, r2: 0.12, capGlow: 5, capColor: k.accent });
    k.tube(0, -5.9, 0, 0.12, 2.4, DARK, { axis: "y", sides: 8, r2: 0.5 });
    for (const y of [-1.4, 0, 1.4]) k.tube(0, y, 0, 2.26, 0.12, k.accent, { axis: "y", sides: 12, capGlow: 2 });
    // Habitat ring, spokes and gun towers
    const N = 16;
    const R = 7;
    for (let i = 0; i < N; i++) {
      const [a0, a1] = [(i / N) * Math.PI * 2, ((i + 1) / N) * Math.PI * 2];
      k.piece(() => {
        const p = (a, r, y) => [Math.cos(a) * r, y, Math.sin(a) * r];
        const c = i % 4 === 0 ? k.accent : HULL;
        k.quad(p(a0, R + 0.9, 0.5), p(a1, R + 0.9, 0.5), p(a1, R + 0.9, -0.5), p(a0, R + 0.9, -0.5), c, 0, 1);
        k.quad(p(a0, R - 0.9, 0.5), p(a1, R - 0.9, 0.5), p(a1, R - 0.9, -0.5), p(a0, R - 0.9, -0.5), DARK, 0, 1);
        k.quad(p(a0, R - 0.9, 0.5), p(a1, R - 0.9, 0.5), p(a1, R + 0.9, 0.5), p(a0, R + 0.9, 0.5), c, 0, 0.5);
        k.quad(p(a0, R - 0.9, -0.5), p(a1, R - 0.9, -0.5), p(a1, R + 0.9, -0.5), p(a0, R + 0.9, -0.5), HULL, 0, 0.5);
      });
      if (i % 4 === 2) {
        const [c, s] = [Math.cos(a0), Math.sin(a0)];
        k.piece(() => {
          const w = 0.34;
          const e = (r, y, d) => [c * r - s * d, y, s * r + c * d];
          for (const y of [-w, w]) k.quad(e(2, y, -w), e(R, y, -w), e(R, y, w), e(2, y, w), DARK.map((v) => v * 2));
          for (const d of [-w, w]) k.quad(e(2, -w, d), e(R, -w, d), e(R, w, d), e(2, w, d), HULL, 0, 1);
        });
        k.box(c * (R + 1.5), 0, s * (R + 1.5), 1.5, 1.2, 1.5, HULL, { win: 1 });
        k.strip(c * (R + 1.5), 0.68, s * (R + 1.5), 1.1, 0.08, 1.1, 1.6);
      }
    }
    const guns = clamp(Math.ceil(fit.beams / 4), fit.beams ? 2 : 0, 8);
    for (let i = 0; i < guns; i++) {
      const a = ((i + 0.5) / guns) * Math.PI * 2;
      k.turret(Math.cos(a) * R, 0.55, Math.sin(a) * R, 0.8);
    }
    const tubes = clamp(Math.ceil(fit.torps / 4), fit.torps ? 2 : 0, 8);
    for (let i = 0; i < tubes; i++) {
      const a = ((i + 0.25) / tubes) * Math.PI * 2;
      k.launcher(Math.cos(a) * 2.6, 1.9 - (i % 2) * 3.8, Math.sin(a) * 2.6, 0.7);
    }
    for (let i = 0; i < clamp(Math.ceil(fit.shields / 4), 0, 4); i++) {
      const a = (i / 4) * Math.PI * 2 + 0.4;
      k.emitter(Math.cos(a) * 1.7, 2.7, Math.sin(a) * 1.7, 0.9);
    }
    return [9.2, 6.8, 9.2];
  },
};

/** Builds one design's geometry plus its muzzle, nozzle and size metadata. */
export function buildShip(stack, catalog, accentHex) {
  const c = new Color(accentHex); // linear
  const k = new Kit([c.r, c.g, c.b], hashString(stack.design?.hull || "") % 9973);
  const half = (BUILDERS[stack.family] || BUILDERS.utility)(k, loadoutOf(stack.design, catalog));
  const g = new BufferGeometry();
  g.setAttribute("position", new BufferAttribute(new Float32Array(k.pos), 3));
  g.setAttribute("color", new BufferAttribute(new Float32Array(k.col), 3));
  g.setAttribute("aMat", new BufferAttribute(new Float32Array(k.mat), 2));
  g.setAttribute("aPart", new BufferAttribute(new Float32Array(k.part), 4));
  return { geometry: g, half, radius: Math.hypot(half[0], half[2]) * 0.9, muzzles: k.muzzles, nozzles: k.nozzles };
}

export function makeHullMaterial() {
  const m = new MeshStandardMaterial({
    vertexColors: true,
    flatShading: true,
    side: DoubleSide,
    metalness: 0.45,
    roughness: 0.5,
    envMapIntensity: 0.9,
  });
  m.onBeforeCompile = (sh) => {
    sh.vertexShader = sh.vertexShader
      .replace(
        "#include <common>",
        `#include <common>
        attribute vec2 aMat;
        attribute vec4 aPart;
        attribute vec4 aState; // death age (-1 alive), damage, hit flash, seed
        varying vec2 vMat;
        varying vec3 vLocal;
        varying vec4 vState;
        mat3 spin(vec3 a, float r) {
          float c = cos(r), s = sin(r), t = 1.0 - c;
          return mat3(t*a.x*a.x+c, t*a.x*a.y+s*a.z, t*a.x*a.z-s*a.y,
                      t*a.x*a.y-s*a.z, t*a.y*a.y+c, t*a.y*a.z+s*a.x,
                      t*a.x*a.z+s*a.y, t*a.y*a.z-s*a.x, t*a.z*a.z+c);
        }`
      )
      .replace(
        "#include <begin_vertex>",
        `vec3 transformed = position;
        vLocal = position;
        vMat = aMat;
        vState = aState;
        if (aState.x >= 0.0) {
          float r = fract(aPart.w * 7.31 + aState.w * 3.7);
          float r2 = fract(aPart.w * 13.7 + aState.w * 9.1);
          vec3 axis = normalize(vec3(r - 0.5, r2 - 0.5, aPart.w - 0.5) + 0.001);
          vec3 dir = normalize(aPart.xyz + axis * 1.4 + 0.001);
          // Fast burst that settles into a long drift.
          float push = (1.0 - exp(-aState.x * 1.7)) * (1.6 + 5.0 * r) + aState.x * (0.25 + 0.7 * r2);
          transformed = spin(axis, aState.x * (0.5 + 2.4 * r2)) * (position - aPart.xyz) + aPart.xyz + dir * push;
        }`
      );
    sh.fragmentShader = sh.fragmentShader
      .replace(
        "#include <common>",
        `#include <common>
        varying vec2 vMat;
        varying vec3 vLocal;
        varying vec4 vState;
        float h31(vec3 p) { p = fract(p * vec3(.1031, .1030, .0973)); p += dot(p, p.yzx + 33.33); return fract((p.x + p.y) * p.z); }
        float n3(vec3 p) {
          vec3 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
          return mix(mix(mix(h31(i), h31(i + vec3(1,0,0)), f.x), mix(h31(i + vec3(0,1,0)), h31(i + vec3(1,1,0)), f.x), f.y),
                     mix(mix(h31(i + vec3(0,0,1)), h31(i + vec3(1,0,1)), f.x), mix(h31(i + vec3(0,1,1)), h31(i + vec3(1,1,1)), f.x), f.y), f.z);
        }`
      )
      .replace(
        "#include <color_fragment>",
        `#include <color_fragment>
        vec3 on = abs(normalize(cross(dFdx(vLocal), dFdy(vLocal))));
        vec2 uvp = on.y > on.x && on.y > on.z ? vLocal.xz : on.x > on.z ? vLocal.zy : vLocal.xy;
        // Panel seams and tone variation, faded with distance to avoid shimmer.
        float fw = max(length(fwidth(uvp)), 1e-4);
        vec2 cell = uvp / vec2(0.62, 0.41);
        cell.x += 0.5 * mod(floor(cell.y), 2.0);
        vec2 e = abs(fract(cell) - 0.5);
        float seam = smoothstep(0.44, 0.49, max(e.x, e.y)) * smoothstep(0.12, 0.02, fw);
        float tone = h31(vec3(floor(cell), 3.0));
        diffuseColor.rgb *= (0.82 + 0.34 * tone) * (1.0 - 0.6 * seam);
        // Battle damage: scorching that spreads with lost armour, embers at its edge.
        float dmg = max(vState.y, vState.x >= 0.0 ? 1.0 : 0.0);
        float burn = n3(vLocal * 1.7 + vState.w * 31.0) * 0.65 + n3(vLocal * 5.0 + vState.w * 17.0) * 0.35;
        float reach = 0.18 + dmg * 0.5;
        float scorch = smoothstep(burn - 0.02, burn + 0.2, reach) * smoothstep(0.0, 0.15, dmg);
        float ember = smoothstep(0.035, 0.0, abs(burn - reach + 0.02)) * smoothstep(0.1, 0.5, dmg) * smoothstep(0.35, 0.7, n3(vLocal * 2.3 + 9.0));
        diffuseColor.rgb *= mix(1.0, 0.16, scorch);
        if (vState.x > 2.0) {
          float gone = (vState.x - 2.0) / 4.5;
          if (burn < gone) discard;
          ember += smoothstep(gone + 0.05, gone, burn) * 0.6;
        }`
      )
      .replace(
        "#include <emissivemap_fragment>",
        `#include <emissivemap_fragment>
        float power = vState.x >= 0.0 ? max(0.0, 1.0 - vState.x * 1.6) : 1.0;
        totalEmissiveRadiance += vColor.rgb * vMat.x * power;
        vec2 wc = uvp / vec2(0.17, 0.13);
        vec2 wf = abs(fract(wc) - 0.5);
        float lit = step(0.8, h31(vec3(floor(wc), 7.0 + floor(vState.w * 9.0)))) * step(max(wf.x * 0.8, wf.y * 1.3), 0.3);
        totalEmissiveRadiance += vec3(1.0, 0.82, 0.55) * lit * step(0.6, vMat.y) * 1.3 * power * (1.0 - scorch) * smoothstep(0.1, 0.02, fw);
        totalEmissiveRadiance += vec3(1.0, 0.33, 0.06) * ember * (vState.x >= 0.0 ? 3.5 * exp(-vState.x * 0.45) : 1.3);
        totalEmissiveRadiance += vec3(1.0, 0.55, 0.25) * vState.z * 0.9;
        if (vState.x >= 0.0) totalEmissiveRadiance += vec3(1.0, 0.42, 0.12) * 2.2 * exp(-vState.x * 5.0);`
      );
  };
  return m;
}

export function makeHullMesh(ship, count, material) {
  const g = ship.geometry.clone();
  const state = new InstancedBufferAttribute(new Float32Array(count * 4), 4);
  g.setAttribute("aState", state);
  const mesh = new InstancedMesh(g, material, count);
  mesh.frustumCulled = false;
  mesh.userData.state = state;
  return mesh;
}
