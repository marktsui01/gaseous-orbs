// Warship and starbase models, as plain vertex data (no renderer dependency).
//
// The hull shapes, turrets and engines come from the vcr_3d prototype's CAD-style builder. This
// version reads weapons from the game catalog, and records what the 3D viewer needs around them:
// which chunk each vertex breaks off with, where the engines burn, and where the guns and tubes are.
// Hull space: +Z bow, +Y up, +X starboard.
import { computeStackWeaponRanges } from "../vcr_viewer.js";

function v3Sub(a, b) { return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]; }
function v3Add(a, b) { return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]; }
function v3Scale(a, s) { return [a[0] * s, a[1] * s, a[2] * s]; }
function v3Cross(a, b) {
  return [
    a[1] * b[2] - a[2] * b[1],
    a[2] * b[0] - a[0] * b[2],
    a[0] * b[1] - a[1] * b[0],
  ];
}
function v3Norm(a) {
  const l = Math.hypot(a[0], a[1], a[2]) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
}
function v3Dot(a, b) { return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; }

function mulberry32(seed) {
  let a = seed >>> 0;
  return function () {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/* Matte painted aerospace/ILM miniature hull palette.
 * Large armor plates stay low-metallic matte ceramic-titanium so capital ships feel vast and real
 * instead of shiny die-cast toys. Only bare mechanical components (barrels, coils, frames) stay metallic. */
const MAT = {
  HULL_PRIMARY:  { col: [0.54, 0.56, 0.59], m: 0.24, r: 0.62, e: 0.0,  f: 0.06 },
  HULL_ARMOR:    { col: [0.36, 0.39, 0.43], m: 0.28, r: 0.68, e: 0.0,  f: 0.04 },
  HULL_LIGHT:    { col: [0.66, 0.68, 0.71], m: 0.20, r: 0.58, e: 0.0,  f: 0.05 },
  DREAD_PRIMARY: { col: [0.22, 0.23, 0.26], m: 0.32, r: 0.64, e: 0.0,  f: 0.05 },
  DREAD_ARMOR:   { col: [0.13, 0.14, 0.17], m: 0.36, r: 0.70, e: 0.0,  f: 0.03 },
  DREAD_DARK:    { col: [0.07, 0.08, 0.10], m: 0.45, r: 0.76, e: 0.0,  f: 0.01 },
  HULL_TRIM:     { col: [0.70, 0.72, 0.75], m: 0.24, r: 0.54, e: 0.0,  f: 0.88 },
  DARK_FRAME:    { col: [0.09, 0.10, 0.12], m: 0.55, r: 0.68, e: 0.0,  f: 0.02 },
  GUNMETAL:      { col: [0.18, 0.20, 0.24], m: 0.88, r: 0.32, e: 0.0,  f: 0.02 },
  COPPER_COIL:   { col: [0.64, 0.42, 0.25], m: 0.90, r: 0.30, e: 0.0,  f: 0.00 },
  THERMAL_FIN:   { col: [0.12, 0.13, 0.15], m: 0.56, r: 0.58, e: 0.0,  f: 0.00 },
  CARGO_AMBER:   { col: [0.54, 0.36, 0.17], m: 0.24, r: 0.64, e: 0.0,  f: 0.03 },
  CARGO_TEAL:    { col: [0.19, 0.35, 0.39], m: 0.24, r: 0.62, e: 0.0,  f: 0.03 },
  CARGO_SLATE:   { col: [0.34, 0.37, 0.41], m: 0.30, r: 0.60, e: 0.0,  f: 0.05 },
  RADOME:        { col: [0.11, 0.12, 0.14], m: 0.22, r: 0.68, e: 0.0,  f: 0.00 },
  BIO_DOME:      { col: [0.20, 0.46, 0.35], m: 0.22, r: 0.28, e: 0.24, f: 0.00 },
  WINDOW_GOLD:   { col: [1.00, 0.84, 0.52], m: 0.0,  r: 0.18, e: 0.82, f: 0.00 },
  WINDOW_CYAN:   { col: [0.62, 0.88, 1.00], m: 0.0,  r: 0.18, e: 0.78, f: 0.00 },
  VISOR_RED:     { col: [1.00, 0.26, 0.18], m: 0.0,  r: 0.20, e: 0.92, f: 0.00 },
  WARHEAD_RED:   { col: [0.88, 0.24, 0.18], m: 0.25, r: 0.42, e: 0.42, f: 0.00 },
  NAV_RED:       { col: [1.00, 0.22, 0.24], m: 0.0,  r: 0.22, e: 1.05, f: 0.00 },
  NAV_GREEN:     { col: [0.26, 0.92, 0.52], m: 0.0,  r: 0.22, e: 1.00, f: 0.00 },
  ENGINE_CYAN:   { col: [0.64, 0.90, 1.00], m: 0.0,  r: 0.12, e: 1.80, f: 0.00 },
  ENGINE_VIOLET: { col: [0.78, 0.68, 1.00], m: 0.0,  r: 0.12, e: 1.88, f: 0.00 },
  ENGINE_AMBER:  { col: [1.00, 0.74, 0.38], m: 0.0,  r: 0.12, e: 1.65, f: 0.00 },
  PORTAL_CYAN:   { col: [0.38, 0.82, 0.98], m: 0.0,  r: 0.14, e: 0.92, f: 0.00 },
  CRYSTAL_MAT:   { col: [0.62, 0.72, 0.80], m: 0.58, r: 0.18, e: 0.30, f: 0.65 },
  DRIVER_GOLD:   { col: [0.78, 0.58, 0.24], m: 0.78, r: 0.28, e: 0.26, f: 0.00 },
  SENSOR_AMBER:  { col: [1.00, 0.58, 0.22], m: 0.10, r: 0.25, e: 0.92, f: 0.00 },
  EMP_COIL:      { col: [0.46, 0.78, 1.00], m: 0.25, r: 0.20, e: 0.95, f: 0.00 },
  MOLTEN:        { col: [1.00, 0.44, 0.12], m: 0.08, r: 0.32, e: 1.65, f: 0.00 },
  MISSILE_BODY:  { col: [0.42, 0.45, 0.50], m: 0.78, r: 0.36, e: 0.0,  f: 0.10 },
};

function withAo(mat, aoFactor) {
  const k = Math.max(0.25, Math.min(1.0, aoFactor));
  return {
    col: [mat.col[0] * k, mat.col[1] * k, mat.col[2] * k],
    m: mat.m,
    r: Math.min(0.95, mat.r + (1 - k) * 0.16),
    e: mat.e,
    f: mat.f,
  };
}

class MeshBuilder {
  constructor(detail = true) {
    this.detail = detail;
    this.data = [];
    this.prim = 0; // which solid each vertex belongs to, so wrecks split along real seams
    this.prims = [];
    this.triCount = 0;
    this.nozzles = [];
    this.tubes = [];
  }

  _pushVert(p, n, mat) {
    this.prims.push(this.prim);
    this.data.push(
      p[0], p[1], p[2],
      n[0], n[1], n[2],
      mat.col[0], mat.col[1], mat.col[2],
      mat.m, mat.r, mat.e, mat.f
    );
  }

  addTriSmooth(p0, n0, p1, n1, p2, n2, mat) {
    this._pushVert(p0, v3Norm(n0), mat);
    this._pushVert(p1, v3Norm(n1), mat);
    this._pushVert(p2, v3Norm(n2), mat);
    this.triCount += 1;
  }

  addQuadSmooth(p0, n0, p1, n1, p2, n2, p3, n3, mat) {
    this.addTriSmooth(p0, n0, p1, n1, p2, n2, mat);
    this.addTriSmooth(p0, n0, p2, n2, p3, n3, mat);
  }

  addTri(p0, p1, p2, mat, outwardHint = null) {
    let n = v3Norm(v3Cross(v3Sub(p1, p0), v3Sub(p2, p0)));
    if (outwardHint && v3Dot(n, outwardHint) < 0) {
      n = v3Scale(n, -1);
      this._pushVert(p0, n, mat);
      this._pushVert(p2, n, mat);
      this._pushVert(p1, n, mat);
    } else {
      this._pushVert(p0, n, mat);
      this._pushVert(p1, n, mat);
      this._pushVert(p2, n, mat);
    }
    this.triCount += 1;
  }

  addQuad(p0, p1, p2, p3, mat, outwardHint = null) {
    this.addTri(p0, p1, p2, mat, outwardHint);
    this.addTri(p0, p2, p3, mat, outwardHint);
  }

  addBox(cx, cy, cz, sx, sy, sz, mat, opts = {}) {
    this.prim += 1;
    const hx = sx * 0.5, hy = sy * 0.5, hz = sz * 0.5;
    const b = opts.bevel ? Math.min(opts.bevel, hx * 0.35, hy * 0.35, hz * 0.35) : 0;
    const topScale = opts.taperTop !== undefined ? opts.taperTop : 1;
    const fwdScale = opts.taperFwd !== undefined ? opts.taperFwd : 1;

    const x0b = cx - hx, x1b = cx + hx;
    const x0t = cx - hx * topScale, x1t = cx + hx * topScale;
    const z0b = cz - hz, z1b = cz + hz;
    const z0t = cz - hz * (b > 0 ? 1 - b / hz : 1);
    const z1t = cz + hz * fwdScale;
    const y0 = cy - hy, y1 = cy + hy;

    const c = [
      [x0b, y0, z0b], [x1b, y0, z0b], [x1b, y0, z1b], [x0b, y0, z1b],
      [x0t, y1, z0t], [x1t, y1, z0t], [x1t, y1, z1t], [x0t, y1, z1t],
    ];
    const ctr = [cx, cy, cz];
    const face = (a, b2, c2, d) => {
      const mid = v3Scale(v3Add(v3Add(a, b2), v3Add(c2, d)), 0.25);
      this.addQuad(a, b2, c2, d, mat, v3Sub(mid, ctr));
    };
    face(c[0], c[3], c[2], c[1]);
    face(c[4], c[5], c[6], c[7]);
    face(c[3], c[7], c[6], c[2]);
    face(c[1], c[5], c[4], c[0]);
    face(c[2], c[6], c[5], c[1]);
    face(c[0], c[4], c[7], c[3]);
  }

  /* Sloped armor plate with 45-degree chamfered top edges for crisp scale highlights. */
  addChamferBox(cx, cy, cz, sx, sy, sz, mat, bevel = 0.02, bottomAo = 0.72) {
    this.prim += 1;
    const hx = sx * 0.5, hy = sy * 0.5, hz = sz * 0.5;
    const bv = Math.min(bevel, hx * 0.42, hy * 0.62, hz * 0.42);
    const y0 = cy - hy, ym = cy + hy - bv, y1 = cy + hy;
    const b = [
      [cx - hx, y0, cz - hz], [cx + hx, y0, cz - hz],
      [cx + hx, y0, cz + hz], [cx - hx, y0, cz + hz],
    ];
    const m = [
      [cx - hx, ym, cz - hz], [cx + hx, ym, cz - hz],
      [cx + hx, ym, cz + hz], [cx - hx, ym, cz + hz],
    ];
    const t = [
      [cx - hx + bv, y1, cz - hz + bv], [cx + hx - bv, y1, cz - hz + bv],
      [cx + hx - bv, y1, cz + hz - bv], [cx - hx + bv, y1, cz + hz - bv],
    ];
    const ctr = [cx, cy, cz];
    const q = (p0, p1, p2, p3, mm = mat) => {
      const fm = v3Scale(v3Add(v3Add(p0, p1), v3Add(p2, p3)), 0.25);
      this.addQuad(p0, p1, p2, p3, mm, v3Sub(fm, ctr));
    };
    q(t[0], t[1], t[2], t[3], mat);
    q(b[0], b[3], b[2], b[1], withAo(mat, bottomAo));
    for (let i = 0; i < 4; i++) {
      const j = (i + 1) % 4;
      q(b[i], b[j], m[j], m[i], mat);
      q(m[i], m[j], t[j], t[i], mat);
    }
  }

  /* Deterministic ILM kitbash / trench greeble strip: fine mechanical pipes, junction boxes, vents & ribs. */
  addGreebleStrip(x0, x1, y, z0, z1, seed, opts = {}) {
    if (!this.detail) return;
    const rng = mulberry32(seed);
    const count = opts.count || 14;
    const maxH = opts.maxH || 0.045;
    const baseMat = opts.mat || withAo(MAT.HULL_ARMOR, 0.65);
    const altMat = opts.altMat || MAT.DARK_FRAME;
    const minX = Math.min(x0, x1), maxX = Math.max(x0, x1);
    const minZ = Math.min(z0, z1), maxZ = Math.max(z0, z1);
    for (let i = 0; i < count; i++) {
      const gx = minX + rng() * (maxX - minX);
      const gz = minZ + rng() * (maxZ - minZ);
      const kind = rng();
      if (kind < 0.55) {
        const sx = 0.022 + rng() * 0.048;
        const sz = 0.028 + rng() * 0.072;
        const sy = 0.016 + rng() * maxH;
        this.addBox(gx, y + sy * 0.5, gz, sx, sy, sz, i % 3 === 0 ? altMat : baseMat);
      } else if (kind < 0.80) {
        const len = 0.06 + rng() * 0.14;
        const r = 0.009 + rng() * 0.012;
        this.addCylinderSmooth([gx, y + r, gz - len * 0.5], [gx, y + r, gz + len * 0.5], r, r, 6, MAT.GUNMETAL);
      } else {
        // Tiny armored rib or sensor dome blister
        const r = 0.014 + rng() * 0.022;
        this.addCylinderSmooth([gx, y, gz], [gx, y + maxH * 0.6, gz], r, r * 0.65, 8, i % 2 === 0 ? MAT.GUNMETAL : baseMat);
      }
    }
  }

  /* Tiny pinprick micro-window cluster inside a dark recessed alcove (kilometer-scale visual cue). */
  addTrenchWindowCluster(cx, cy, cz, width, height, normalAxis, winMat = MAT.WINDOW_GOLD) {
    const n = 5;
    const darkBacking = withAo(MAT.DARK_FRAME, 0.42);
    if (normalAxis === "z") {
      this.addBox(cx, cy, cz, width, height, 0.010, darkBacking);
      for (let i = 0; i < n; i++) {
        const ox = ((i / (n - 1)) - 0.5) * width * 0.80;
        this.addBox(cx + ox, cy, cz + 0.006, width * 0.08, height * 0.40, 0.005, winMat);
      }
    } else {
      const s = normalAxis === "-x" ? -1 : 1;
      this.addBox(cx, cy, cz, 0.010, height, width, darkBacking);
      for (let i = 0; i < n; i++) {
        const oz = ((i / (n - 1)) - 0.5) * width * 0.80;
        this.addBox(cx + s * 0.006, cy, cz + oz, 0.005, height * 0.40, width * 0.08, winMat);
      }
    }
  }

  /* Fixed armored multi-tube torpedo launch casemate with deep circular dark bores & warhead pips. */
  addTorpedoTubeBank(cx, cy, cz, cols, rows, pitch, mat = MAT.GUNMETAL, dirSign = 1) {
    const bores = [];
    for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) bores.push([(c - (cols - 1) * 0.5) * pitch, (r - (rows - 1) * 0.5) * pitch, 0]);
    this.tubes.push({ at: [cx, cy, cz], bores });
    const w = cols * pitch + 0.04;
    const h = rows * pitch + 0.036;
    const d = 0.08;
    this.addChamferBox(cx, cy, cz - dirSign * d * 0.4, w, h, d, withAo(mat, 0.78), 0.012, 0.58);
    const boreR = pitch * 0.30;
    const faceZ = cz + dirSign * 0.005;
    for (let r = 0; r < rows; r++) {
      for (let c = 0; c < cols; c++) {
        const px = cx + (c - (cols - 1) * 0.5) * pitch;
        const py = cy + (r - (rows - 1) * 0.5) * pitch;
        this.addCylinderSmooth([px, py, cz - dirSign * 0.02], [px, py, faceZ], boreR * 1.18, boreR * 1.05, 10, MAT.DARK_FRAME, false, false);
        this.addCylinderSmooth([px, py, faceZ - dirSign * 0.012], [px, py, faceZ + dirSign * 0.002], boreR * 0.82, boreR * 0.82, 10, withAo(MAT.DREAD_DARK, 0.45), true, true);
      }
    }
    // Subtle recessed arming indicator bar above tubes
    this.addBox(cx, cy + h * 0.52, cz - dirSign * 0.004, w * 0.58, 0.008, 0.010, MAT.WARHEAD_RED);
  }

  /* Iconic faceted naval shield/sensor dome globe on narrow armored pedestal. */
  addShieldDome(cx, cy, cz, r, mat = MAT.HULL_LIGHT) {
    this.addCylinderSmooth([cx, cy, cz], [cx, cy + r * 0.75, cz], r * 0.35, r * 0.28, 10, MAT.GUNMETAL);
    this.addSphere(cx, cy + r * 1.15, cz, r, 8, 12, mat);
    this.addHorizontalRingSmooth(cy + r * 1.15, r * 1.04, r * 0.16, r * 0.14, 12, MAT.DARK_FRAME);
  }

  /* Recessed dark VLS missile-launch hatch grid. */
  addVlsGrid(cx, cy, cz, rows, cols, pitch, mat = MAT.DARK_FRAME) {
    const w = cols * pitch + 0.03;
    const d = rows * pitch + 0.03;
    this.addBox(cx, cy, cz, w, 0.022, d, withAo(mat, 0.58));
    const cellS = pitch * 0.72;
    for (let r = 0; r < rows; r++) {
      for (let c = 0; c < cols; c++) {
        const px = cx + (c - (cols - 1) * 0.5) * pitch;
        const pz = cz + (r - (rows - 1) * 0.5) * pitch;
        this.addChamferBox(px, cy + 0.012, pz, cellS, 0.014, cellS, MAT.GUNMETAL, 0.006, 0.6);
      }
    }
  }

  /* Thin aft thermal radiator vanes. */
  addRadiatorArray(cx, cy, cz, fins, span, chord, sideSign = 1) {
    const step = fins > 1 ? chord / (fins - 1) : 0;
    const zStart = cz - chord * 0.5;
    for (let i = 0; i < fins; i++) {
      const fz = fins > 1 ? zStart + i * step : cz;
      this.addBox(cx + sideSign * span * 0.5, cy, fz, span, 0.012, 0.032, MAT.THERMAL_FIN);
      this.addBox(cx + sideSign * span * 0.5, cy, fz, span * 0.96, 0.020, 0.008, MAT.GUNMETAL);
    }
    this.addCylinderSmooth([cx, cy, cz - chord * 0.55], [cx, cy, cz + chord * 0.55], 0.015, 0.015, 8, MAT.GUNMETAL);
  }

  addLoft(stations, mat, capEnds = true) {
    if (stations.length < 2) return;
    const nPts = stations[0].pts.length;
    for (let s = 0; s < stations.length - 1; s++) {
      this.prim += 1;
      const stA = stations[s];
      const stB = stations[s + 1];
      const midZ = (stA.z + stB.z) * 0.5;
      let cyA = 0, cxA = 0;
      for (const p of stA.pts) { cxA += p[0]; cyA += p[1]; }
      cxA /= nPts; cyA /= nPts;
      const ctr = [cxA, cyA, midZ];
      for (let i = 0; i < nPts; i++) {
        const j = (i + 1) % nPts;
        const p0 = [stA.pts[i][0], stA.pts[i][1], stA.z];
        const p1 = [stA.pts[j][0], stA.pts[j][1], stA.z];
        const p2 = [stB.pts[j][0], stB.pts[j][1], stB.z];
        const p3 = [stB.pts[i][0], stB.pts[i][1], stB.z];
        const fMid = v3Scale(v3Add(v3Add(p0, p1), v3Add(p2, p3)), 0.25);
        this.addQuad(p0, p1, p2, p3, mat, v3Sub(fMid, ctr));
      }
    }
    if (capEnds) {
      for (const [st, dirZ] of [[stations[0], -1], [stations[stations.length - 1], 1]]) {
        let cx = 0, cy = 0;
        for (const p of st.pts) { cx += p[0]; cy += p[1]; }
        cx /= nPts; cy /= nPts;
        const center = [cx, cy, st.z];
        for (let i = 0; i < nPts; i++) {
          const j = (i + 1) % nPts;
          const p1 = [st.pts[i][0], st.pts[i][1], st.z];
          const p2 = [st.pts[j][0], st.pts[j][1], st.z];
          this.addTri(center, p1, p2, mat, [0, 0, dirZ]);
        }
      }
    }
  }

  addCylinderSmooth(p0, p1, r0, r1, segs, mat, cap0 = true, cap1 = true) {
    this.prim += 1;
    const axis = v3Sub(p1, p0);
    const len = Math.hypot(axis[0], axis[1], axis[2]);
    if (len < 1e-5) return;
    const fwd = v3Scale(axis, 1 / len);
    const upRef = Math.abs(fwd[1]) > 0.9 ? [1, 0, 0] : [0, 1, 0];
    const right = v3Norm(v3Cross(upRef, fwd));
    const up = v3Norm(v3Cross(fwd, right));
    const slope = (r0 - r1) / len;

    const ring0 = [], ring1 = [], norms = [];
    for (let i = 0; i < segs; i++) {
      const a = (i / segs) * Math.PI * 2;
      const dir = v3Add(v3Scale(right, Math.cos(a)), v3Scale(up, Math.sin(a)));
      ring0.push(v3Add(p0, v3Scale(dir, r0)));
      ring1.push(v3Add(p1, v3Scale(dir, r1)));
      norms.push(v3Norm(v3Add(dir, v3Scale(fwd, slope))));
    }
    for (let i = 0; i < segs; i++) {
      const j = (i + 1) % segs;
      this.addQuadSmooth(ring0[i], norms[i], ring0[j], norms[j], ring1[j], norms[j], ring1[i], norms[i], mat);
    }
    if (cap0 && r0 > 1e-5) {
      const nBack = v3Scale(fwd, -1);
      for (let i = 0; i < segs; i++) {
        const j = (i + 1) % segs;
        this.addTri(p0, ring0[j], ring0[i], mat, nBack);
      }
    }
    if (cap1 && r1 > 1e-5) {
      for (let i = 0; i < segs; i++) {
        const j = (i + 1) % segs;
        this.addTri(p1, ring1[i], ring1[j], mat, fwd);
      }
    }
  }

  addFrustum(p0, p1, r0, r1, segs, mat, cap0 = true, cap1 = true) {
    this.addCylinderSmooth(p0, p1, r0, r1, segs, mat, cap0, cap1);
  }

  /* 4 Loadout-Driven 3D Propulsion Styles: ion | ramscoop | warp | pulsar */
  addEngineUnit(cx, cy, cz, radius, length, engineStyle, plasmaMat, segs = 16) {
    const style = engineStyle || "ion";
    this.nozzles.push([cx, cy, cz - length, radius]);
    if (style === "ramscoop") {
      // Magnetic Bussard collector collar + copper induction coils + dark accelerator + cyan throat
      this.addCylinderSmooth([cx, cy, cz + length * 0.24], [cx, cy, cz - length * 0.36], radius * 1.18, radius * 0.94, segs, MAT.HULL_ARMOR, true, false);
      this.addCylinderSmooth([cx, cy, cz + length * 0.02], [cx, cy, cz - length * 0.14], radius * 1.24, radius * 1.24, segs, MAT.COPPER_COIL, false, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.24], [cx, cy, cz - length * 0.38], radius * 1.06, radius * 1.06, segs, MAT.COPPER_COIL, false, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.34], [cx, cy, cz - length * 0.96], radius * 0.92, radius * 1.12, segs, MAT.DARK_FRAME, false, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.60], [cx, cy, cz - length * 0.94], radius * 0.72, radius * 0.96, segs, withAo(MAT.GUNMETAL, 0.48), true, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.64], [cx, cy, cz - length * 0.88], radius * 0.56, radius * 0.14, 14, MAT.ENGINE_CYAN, true, true);
    } else if (style === "warp") {
      // Sleek rectangular/hex armored thrust-vectoring cowl + linear Cherenkov violet-blue emitter slit
      this.addChamferBox(cx, cy, cz - length * 0.48, radius * 2.15, radius * 1.55, length * 1.05, MAT.DREAD_ARMOR, radius * 0.24, 0.58);
      this.addBox(cx, cy + radius * 0.84, cz - length * 0.56, radius * 0.28, radius * 0.44, length * 0.82, MAT.GUNMETAL);
      this.addBox(cx, cy - radius * 0.84, cz - length * 0.56, radius * 0.28, radius * 0.44, length * 0.82, MAT.GUNMETAL);
      this.addBox(cx, cy, cz - length * 0.98, radius * 1.72, radius * 0.96, length * 0.08, withAo(MAT.DREAD_DARK, 0.42));
      this.addBox(cx, cy, cz - length * 1.00, radius * 1.48, radius * 0.42, length * 0.05, MAT.ENGINE_VIOLET);
      // Subtle twin cooling gills
      this.addBox(cx, cy, cz - length * 0.42, radius * 2.22, radius * 0.18, length * 0.46, MAT.COPPER_COIL);
    } else if (style === "pulsar") {
      // Skeletonized open electromagnetic confinement rings around concentric high-energy core
      this.addCylinderSmooth([cx, cy, cz + 0.02], [cx, cy, cz - length * 0.30], radius * 0.88, radius * 0.72, segs, MAT.GUNMETAL, true, false);
      for (let k = 0; k < 3; k++) {
        const rz = cz - length * (0.34 + k * 0.28);
        const rr = radius * (1.06 - k * 0.08);
        this.addCylinderSmooth([cx, cy, rz + 0.028], [cx, cy, rz - 0.028], rr, rr, segs, k === 1 ? MAT.COPPER_COIL : MAT.GUNMETAL, false, false);
      }
      // Core plasma emitter column
      this.addCylinderSmooth([cx, cy, cz - length * 0.28], [cx, cy, cz - length * 0.96], radius * 0.46, radius * 0.28, 12, plasmaMat, true, true);
      // 3 axial truss struts
      for (let s = 0; s < 3; s++) {
        const a = (s / 3) * Math.PI * 2;
        const sx = cx + Math.cos(a) * radius * 0.92, sy = cy + Math.sin(a) * radius * 0.92;
        this.addCylinderSmooth([sx, sy, cz - length * 0.20], [sx, sy, cz - length * 0.96], radius * 0.10, radius * 0.08, 6, MAT.DARK_FRAME);
      }
    } else {
      // Classic machined segmented naval ion thruster bell
      this.addCylinderSmooth([cx, cy, cz + 0.02], [cx, cy, cz - length * 0.72], radius * 1.02, radius * 1.06, segs, MAT.HULL_ARMOR, true, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.34], [cx, cy, cz - length * 0.50], radius * 1.07, radius * 1.08, segs, MAT.GUNMETAL, false, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.68], [cx, cy, cz - length * 1.12], radius * 0.94, radius * 1.18, segs, MAT.DARK_FRAME, false, false);
      this.addCylinderSmooth([cx, cy, cz - length * 1.06], [cx, cy, cz - length * 1.13], radius * 1.16, radius * 1.02, segs, MAT.GUNMETAL, false, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.72], [cx, cy, cz - length * 1.10], radius * 0.74, radius * 1.00, segs, withAo(MAT.GUNMETAL, 0.50), true, false);
      this.addCylinderSmooth([cx, cy, cz - length * 0.76], [cx, cy, cz - length * 0.98], radius * 0.58, radius * 0.16, 14, plasmaMat, true, true);
    }
  }

  addWingPair(rootX, rootY, rootZ0, rootZ1, tipX, tipY, tipZ0, tipZ1, rootThick, tipThick, mat, trimMat, navTip = true) {
    for (const side of [1, -1]) {
      this.prim += 1;
      const rx = rootX * side, tx = tipX * side;
      const rt = rootThick * 0.5, tt = tipThick * 0.5;
      const pRFT = [rx, rootY + rt, rootZ1], pRBT = [rx, rootY + rt, rootZ0];
      const pRFB = [rx, rootY - rt, rootZ1], pRBB = [rx, rootY - rt, rootZ0];
      const pTFT = [tx, tipY + tt, tipZ1], pTBT = [tx, tipY + tt, tipZ0];
      const pTFB = [tx, tipY - tt, tipZ1], pTBB = [tx, tipY - tt, tipZ0];
      const ctr = [(rx + tx) * 0.5, (rootY + tipY) * 0.5, (rootZ0 + rootZ1 + tipZ0 + tipZ1) * 0.25];
      const q = (a, b, c, d, m) => {
        const fm = v3Scale(v3Add(v3Add(a, b), v3Add(c, d)), 0.25);
        this.addQuad(a, b, c, d, m, v3Sub(fm, ctr));
      };
      q(pRFT, pTFT, pTBT, pRBT, mat);
      q(pRFB, pRBB, pTBB, pTFB, withAo(MAT.HULL_ARMOR, 0.72));
      q(pRFT, pRFB, pTFB, pTFT, trimMat || MAT.DARK_FRAME);
      q(pRBT, pTBT, pTBB, pRBB, withAo(MAT.DARK_FRAME, 0.65));
      q(pTFT, pTFB, pTBB, pTBT, trimMat || mat);
      if (navTip) {
        this.addBox(tx + side * 0.012, tipY, (tipZ0 + tipZ1) * 0.5, 0.024, Math.max(0.016, tipThick * 0.9), 0.048, side > 0 ? MAT.NAV_GREEN : MAT.NAV_RED);
      }
    }
  }

  addHorizontalRingSmooth(cy, radius, width, height, segs, mat, stripeMat = null) {
    const rIn = radius - width * 0.5;
    const rOut = radius + width * 0.5;
    const bv = Math.min(width * 0.16, height * 0.22);
    const y0 = cy - height * 0.5, y1 = cy + height * 0.5;
    const y0c = y0 + bv, y1c = y1 - bv;
    const rOutC = rOut - bv, rInC = rIn + bv;
    const nUp = [0, 1, 0], nDn = [0, -1, 0];
    const darkBot = withAo(MAT.DARK_FRAME, 0.65);

    for (let i = 0; i < segs; i++) {
      this.prim += 1;
      const a0 = (i / segs) * Math.PI * 2;
      const a1 = ((i + 1) / segs) * Math.PI * 2;
      const c0 = Math.cos(a0), s0 = Math.sin(a0);
      const c1 = Math.cos(a1), s1 = Math.sin(a1);
      const rN0 = [c0, 0, s0], rN1 = [c1, 0, s1];
      const iN0 = [-c0, 0, -s0], iN1 = [-c1, 0, -s1];
      const topBevelOut0 = v3Norm([c0 * 0.7, 0.7, s0 * 0.7]), topBevelOut1 = v3Norm([c1 * 0.7, 0.7, s1 * 0.7]);
      const botBevelOut0 = v3Norm([c0 * 0.7, -0.7, s0 * 0.7]), botBevelOut1 = v3Norm([c1 * 0.7, -0.7, s1 * 0.7]);

      const isStripe = stripeMat && (i % Math.max(5, Math.floor(segs / 6)) === 0);
      const wallM = isStripe ? stripeMat : mat;
      const deckM = i % 2 === 0 ? mat : MAT.HULL_ARMOR;

      this.addQuadSmooth([c0 * rOut, y0c, s0 * rOut], rN0, [c1 * rOut, y0c, s1 * rOut], rN1, [c1 * rOut, y1c, s1 * rOut], rN1, [c0 * rOut, y1c, s0 * rOut], rN0, wallM);
      this.addQuadSmooth([c0 * rOut, y1c, s0 * rOut], topBevelOut0, [c1 * rOut, y1c, s1 * rOut], topBevelOut1, [c1 * rOutC, y1, s1 * rOutC], topBevelOut1, [c0 * rOutC, y1, s0 * rOutC], topBevelOut0, deckM);
      this.addQuadSmooth([c0 * rOutC, y0, s0 * rOutC], botBevelOut0, [c1 * rOutC, y0, s1 * rOutC], botBevelOut1, [c1 * rOut, y0c, s1 * rOut], botBevelOut1, [c0 * rOut, y0c, s0 * rOut], botBevelOut0, darkBot);
      this.addQuadSmooth([c0 * rIn, y0c, s0 * rIn], iN0, [c0 * rIn, y1c, s0 * rIn], iN0, [c1 * rIn, y1c, s1 * rIn], iN1, [c1 * rIn, y0c, s1 * rIn], iN1, withAo(MAT.DARK_FRAME, 0.72));
      this.addQuadSmooth([c0 * rInC, y1, s0 * rInC], nUp, [c0 * rOutC, y1, s0 * rOutC], nUp, [c1 * rOutC, y1, s1 * rOutC], nUp, [c1 * rInC, y1, s1 * rInC], nUp, deckM);
      this.addQuadSmooth([c0 * rInC, y0, s0 * rInC], nDn, [c1 * rInC, y0, s1 * rInC], nDn, [c1 * rOutC, y0, s1 * rOutC], nDn, [c0 * rOutC, y0, s0 * rOutC], nDn, darkBot);
      this.addQuad([c0 * rIn, y1c, s0 * rIn], [c0 * rInC, y1, s0 * rInC], [c1 * rInC, y1, s1 * rInC], [c1 * rIn, y1c, s1 * rIn], MAT.GUNMETAL, nUp);
      this.addQuad([c0 * rIn, y0c, s0 * rIn], [c1 * rIn, y0c, s1 * rIn], [c1 * rInC, y0, s1 * rInC], [c0 * rInC, y0, s0 * rInC], darkBot, nDn);
    }
  }

  addSphere(cx, cy, cz, r, latSegs, lonSegs, mat) {
    this.prim += 1;
    for (let i = 0; i < latSegs; i++) {
      const th0 = (i / latSegs) * Math.PI;
      const th1 = ((i + 1) / latSegs) * Math.PI;
      for (let j = 0; j < lonSegs; j++) {
        const ph0 = (j / lonSegs) * Math.PI * 2;
        const ph1 = ((j + 1) / lonSegs) * Math.PI * 2;
        const n = (th, ph) => [Math.sin(th) * Math.cos(ph), Math.cos(th), Math.sin(th) * Math.sin(ph)];
        const pt = (nv) => [cx + r * nv[0], cy + r * nv[1], cz + r * nv[2]];
        const n0 = n(th0, ph0), n1 = n(th0, ph1), n2 = n(th1, ph1), n3 = n(th1, ph0);
        this.addQuadSmooth(pt(n0), n0, pt(n1), n1, pt(n2), n2, pt(n3), n3, mat);
      }
    }
  }

  static oct(w, hTop, hBot, bevelX = 0.72) {
    return [
      [w * 0.30, hTop],
      [w * bevelX, hTop * 0.80],
      [w * 0.96, hTop * 0.36],
      [w, hTop * 0.06],
      [w * 0.94, -hBot * 0.38],
      [w * bevelX * 0.84, -hBot],
      [-w * bevelX * 0.84, -hBot],
      [-w * 0.94, -hBot * 0.38],
      [-w, hTop * 0.06],
      [-w * 0.96, hTop * 0.36],
      [-w * bevelX, hTop * 0.80],
      [-w * 0.30, hTop],
    ];
  }
}

function enginePlasmaForTier(tier) {
  if (tier >= 3) return MAT.ENGINE_VIOLET;
  if (tier === 2) return MAT.ENGINE_CYAN;
  return MAT.ENGINE_AMBER;
}

/* ==================== LOADOUT HARDPOINT ASSIGNMENT ==================== */
function assignHardpoints(slots, profile) {
  const mode = profile.weaponMode || "beam";
  if (mode === "none") return [];
  const out = [];
  for (let i = 0; i < slots.length; i++) {
    const s = slots[i];
    let kind;
    if (mode === "torp") {
      kind = s.heavy ? "torpHeavy" : "torpLight";
    } else if (mode === "gatling") {
      kind = "gatling";
    } else if (mode === "sapper") {
      if (profile.hasBeam && s.role === "primary") kind = s.heavy ? "beamHeavy" : "beamLight";
      else kind = "sapper";
    } else if (mode === "hybrid") {
      if (s.role === "secondary" || (slots.length >= 2 && i % 2 === 1 && s.role !== "primary")) {
        kind = s.heavy ? "torpHeavy" : "torpLight";
      } else if (profile.hasGatling && !profile.hasBeam) {
        kind = "gatling";
      } else if (profile.hasSapper && !profile.hasBeam) {
        kind = "sapper";
      } else {
        kind = s.heavy ? "beamHeavy" : "beamLight";
      }
    } else {
      kind = s.heavy ? "beamHeavy" : "beamLight";
    }
    const pivotY =
      kind === "beamHeavy" ? 0.044
        : kind === "beamLight" ? 0.032
          : kind === "torpHeavy" ? 0.048
            : kind === "torpLight" ? 0.036
              : kind === "gatling" ? 0.040
                : 0.044;
    out.push({ x: s.x, y: s.y, z: s.z, heavy: Boolean(s.heavy), kind, pivotY });
  }
  return out;
}

/* ==================== 6 DISTINCT HARDPOINT WEAPON MESHES ==================== */
function buildTurretMesh(kindOrHeavy) {
  let kind = "beamHeavy";
  if (typeof kindOrHeavy === "string") kind = kindOrHeavy;
  else if (kindOrHeavy === false) kind = "beamLight";

  const base = new MeshBuilder();
  const barrel = new MeshBuilder();

  if (kind === "torpHeavy" || kind === "torpLight") {
    const s = kind === "torpHeavy" ? 0.68 : 0.50;
    const cols = kind === "torpHeavy" ? 3 : 2;
    const rows = 2;
    // Low armored traversing cradle base
    base.addCylinderSmooth([0, 0, 0], [0, 0.044 * s, 0], 0.12 * s, 0.105 * s, 14, MAT.DARK_FRAME);
    base.addChamferBox(0, 0.056 * s, 0, 0.16 * s, 0.036 * s, 0.14 * s, MAT.GUNMETAL, 0.008 * s);
    // Elevating armored multi-tube Torpedo / Missile Launch Pod (origin at trunnion pivot)
    const pw = (cols * 0.072 + 0.05) * s;
    const ph = (rows * 0.068 + 0.04) * s;
    const pd = 0.28 * s;
    barrel.addChamferBox(0, 0.03 * s, 0.01 * s, pw, ph, pd, MAT.HULL_ARMOR, 0.018 * s, 0.60);
    // Overhanging blast shield brow + thin red warhead strip
    barrel.addBox(0, 0.03 * s + ph * 0.46, 0.01 * s + pd * 0.48, pw * 0.92, 0.022 * s, 0.04 * s, MAT.DREAD_ARMOR);
    barrel.addBox(0, 0.03 * s + ph * 0.52, 0.01 * s + pd * 0.16, pw * 0.58, 0.010 * s, 0.022 * s, MAT.WARHEAD_RED);
    // Rear blast-vent louvers
    barrel.addBox(0, 0.03 * s, 0.01 * s - pd * 0.50, pw * 0.78, ph * 0.66, 0.014 * s, withAo(MAT.DARK_FRAME, 0.45));
    // Deep recessed circular torpedo bores facing +Z
    const tubeR = 0.024 * s;
    for (let r = 0; r < rows; r++) {
      for (let c = 0; c < cols; c++) {
        const tx = (c - (cols - 1) * 0.5) * 0.070 * s;
        const ty = 0.03 * s + (r - (rows - 1) * 0.5) * 0.062 * s;
        barrel.addCylinderSmooth([tx, ty, 0.01 * s + pd * 0.30], [tx, ty, 0.01 * s + pd * 0.53], tubeR * 1.15, tubeR * 1.05, 10, MAT.GUNMETAL, false, false);
        barrel.addCylinderSmooth([tx, ty, 0.01 * s + pd * 0.42], [tx, ty, 0.01 * s + pd * 0.54], tubeR * 0.80, tubeR * 0.80, 10, withAo(MAT.DREAD_DARK, 0.40), true, true);
      }
    }
    return { base: base, barrel: barrel };
  }

  if (kind === "gatling") {
    const s = 0.54;
    base.addChamferBox(0, 0.036 * s, -0.02 * s, 0.19 * s, 0.088 * s, 0.24 * s, MAT.HULL_ARMOR, 0.018 * s, 0.65);
    // Rear drum ammo feed magazine
    base.addCylinderSmooth([-0.10 * s, 0.055 * s, -0.07 * s], [0.10 * s, 0.055 * s, -0.07 * s], 0.048 * s, 0.048 * s, 12, MAT.GUNMETAL);
    base.addBox(0, 0.088 * s, -0.02 * s, 0.09 * s, 0.008 * s, 0.04 * s, MAT.HULL_TRIM);
    // 6-barrel tight rotary PDC bundle
    barrel.addCylinderSmooth([0, 0, 0.0], [0, 0, 0.06 * s], 0.056 * s, 0.056 * s, 12, MAT.DARK_FRAME);
    barrel.addCylinderSmooth([0, 0, 0.24 * s], [0, 0, 0.27 * s], 0.050 * s, 0.050 * s, 12, MAT.GUNMETAL);
    for (let i = 0; i < 6; i++) {
      const a = (i / 6) * Math.PI * 2;
      const bx = Math.cos(a) * 0.032 * s, by = Math.sin(a) * 0.032 * s;
      barrel.addCylinderSmooth([bx, by, 0.0], [bx, by, 0.36 * s], 0.011 * s, 0.009 * s, 8, MAT.GUNMETAL);
    }
    return { base: base, barrel: barrel };
  }

  if (kind === "sapper") {
    const s = 0.58;
    base.addChamferBox(0, 0.042 * s, -0.02 * s, 0.20 * s, 0.098 * s, 0.22 * s, MAT.DREAD_ARMOR, 0.020 * s, 0.65);
    base.addBox(0, 0.092 * s, -0.04 * s, 0.14 * s, 0.028 * s, 0.12 * s, MAT.COPPER_COIL);
    // Armored EMP yoke with twin concentric copper induction coils & ionized discharge prongs
    barrel.addBox(0, 0, 0.02 * s, 0.14 * s, 0.035 * s, 0.10 * s, MAT.GUNMETAL);
    barrel.addCylinderSmooth([0, 0, 0.06 * s], [0, 0, 0.12 * s], 0.072 * s, 0.072 * s, 14, MAT.COPPER_COIL);
    barrel.addCylinderSmooth([0, 0, 0.18 * s], [0, 0, 0.22 * s], 0.056 * s, 0.056 * s, 14, MAT.COPPER_COIL);
    barrel.addCylinderSmooth([0, 0, 0.08 * s], [0, 0, 0.22 * s], 0.026 * s, 0.020 * s, 10, MAT.EMP_COIL);
    for (const ox of [-0.045 * s, 0.045 * s]) {
      barrel.addCylinderSmooth([ox, 0, 0.06 * s], [ox, 0, 0.34 * s], 0.013 * s, 0.008 * s, 8, MAT.GUNMETAL);
    }
    return { base: base, barrel: barrel };
  }

  // beamHeavy (compact triple-barrel stealth gunhouse) or beamLight (dual-barrel)
  const heavy = kind !== "beamLight";
  const s = heavy ? 0.62 : 0.46;
  base.addChamferBox(0, 0.042 * s, -0.01 * s, 0.20 * s, 0.094 * s, 0.24 * s, MAT.HULL_ARMOR, 0.022 * s, 0.65);
  base.addChamferBox(0, 0.082 * s, -0.04 * s, 0.14 * s, 0.028 * s, 0.13 * s, MAT.GUNMETAL, 0.008 * s);
  base.addBox(0, 0.060 * s, 0.105 * s, 0.13 * s, 0.042 * s, 0.028 * s, withAo(MAT.DARK_FRAME, 0.50));
  base.addBox(0, 0.098 * s, -0.04 * s, 0.09 * s, 0.008 * s, 0.032 * s, MAT.HULL_TRIM);
  const offs = heavy ? [-0.048 * s, 0, 0.048 * s] : [-0.036 * s, 0.036 * s];
  for (const ox of offs) {
    barrel.addCylinderSmooth([ox, 0, 0], [ox, 0, 0.36 * s], 0.016 * s, 0.009 * s, 12, MAT.GUNMETAL);
    barrel.addCylinderSmooth([ox, 0, 0.34 * s], [ox, 0, 0.39 * s], 0.013 * s, 0.012 * s, 10, MAT.DARK_FRAME);
    barrel.addCylinderSmooth([ox, 0, 0.10 * s], [ox, 0, 0.15 * s], 0.019 * s, 0.017 * s, 10, MAT.HULL_ARMOR);
  }
  return { base: base, barrel: barrel };
}

/* ==================== 10 DISTINCT HARD-SCI-FI HULL ARCHITECTURES ==================== */

/* Scouts & Frigates keep the silhouettes the user liked, updated with matte armor & loadout mounts/engines. */
function buildScout(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addLoft([
    { z: -0.78, pts: MeshBuilder.oct(0.22, 0.11, 0.08) },
    { z: -0.25, pts: MeshBuilder.oct(0.29, 0.14, 0.10) },
    { z: 0.35,  pts: MeshBuilder.oct(0.19, 0.10, 0.07) },
    { z: 0.98,  pts: MeshBuilder.oct(0.04, 0.025, 0.02) },
  ], MAT.HULL_PRIMARY);
  mb.addChamferBox(0, 0.11, 0.16, 0.14, 0.06, 0.32, MAT.RADOME, 0.015);
  mb.addBox(0, 0.135, 0.22, 0.09, 0.018, 0.14, MAT.WINDOW_CYAN);
  mb.addBox(0, 0.125, -0.34, 0.16, 0.014, 0.34, MAT.HULL_TRIM);
  mb.addWingPair(0.18, -0.02, -0.74, -0.06, 0.64, -0.10, -0.84, -0.46, 0.045, 0.018, MAT.HULL_ARMOR, MAT.HULL_TRIM);
  mb.addWingPair(0.12, 0.03, 0.26, 0.64, 0.32, 0.02, 0.12, 0.32, 0.025, 0.012, MAT.HULL_ARMOR, MAT.GUNMETAL, false);
  mb.addCylinderSmooth([0.16, 0.04, -0.60], [0.16, 0.04, -0.16], 0.042, 0.042, 12, MAT.GUNMETAL);
  mb.addCylinderSmooth([-0.16, 0.04, -0.60], [-0.16, 0.04, -0.16], 0.042, 0.042, 12, MAT.GUNMETAL);
  mb.addEngineUnit(0, 0, -0.78, 0.13, 0.22, profile.engineStyle, plasma, 16);
  return { bodies: [mb], turrets: [] };
}

function buildFrigate(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addLoft([
    { z: -0.86, pts: MeshBuilder.oct(0.34, 0.14, 0.12) },
    { z: -0.30, pts: MeshBuilder.oct(0.42, 0.18, 0.14) },
    { z: 0.25,  pts: MeshBuilder.oct(0.30, 0.15, 0.11) },
    { z: 0.72,  pts: MeshBuilder.oct(0.16, 0.09, 0.06) },
    { z: 1.04,  pts: MeshBuilder.oct(0.05, 0.035, 0.025) },
  ], MAT.HULL_PRIMARY);
  mb.addChamferBox(0, 0.16, -0.15, 0.14, 0.07, 1.06, withAo(MAT.DARK_FRAME, 0.65), 0.018);
  mb.addChamferBox(0, 0.185, 0.22, 0.18, 0.08, 0.36, MAT.HULL_ARMOR, 0.018);
  mb.addBox(0, 0.20, 0.36, 0.12, 0.022, 0.04, MAT.WINDOW_CYAN);
  if (profile.weaponMode === "torp" || profile.weaponMode === "hybrid") {
    mb.addTorpedoTubeBank(0, 0.09, 0.72, 2, 1, 0.062, MAT.GUNMETAL, 1);
  } else if (profile.weaponMode !== "none") {
    mb.addVlsGrid(0, 0.17, 0.56, 2, 2, 0.065);
  }
  mb.addWingPair(0.28, -0.02, -0.78, 0.18, 0.94, -0.14, -0.70, -0.32, 0.068, 0.024, MAT.HULL_ARMOR, MAT.HULL_TRIM);
  for (const s of [-1, 1]) {
    mb.addBox(s * 0.42, 0.03, -0.28, 0.09, 0.014, 0.52, MAT.HULL_TRIM);
    if (profile.weaponMode === "torp") {
      mb.addTorpedoTubeBank(s * 0.56, -0.10, 0.16, 1, 2, 0.055, MAT.GUNMETAL, 1);
      mb.addCylinderSmooth([s * 0.56, -0.10, -0.44], [s * 0.56, -0.10, 0.12], 0.056, 0.052, 12, MAT.HULL_ARMOR);
    } else {
      mb.addCylinderSmooth([s * 0.56, -0.10, -0.46], [s * 0.56, -0.10, 0.18], 0.052, 0.038, 12, MAT.GUNMETAL);
      mb.addCylinderSmooth([s * 0.56, -0.10, 0.18], [s * 0.56, -0.10, 0.28], 0.022, 0.018, 10, MAT.RADOME);
    }
    mb.addEngineUnit(s * 0.22, 0.0, -0.86, 0.115, 0.22, profile.engineStyle, plasma, 16);
  }
  const slots = profile.weaponMode === "none" ? [] : [{ x: 0, y: 0.20, z: -0.34, heavy: false, role: "primary" }];
  return { bodies: [mb], turrets: assignHardpoints(slots, profile) };
}

function buildDestroyer(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addLoft([
    { z: -0.96, pts: MeshBuilder.oct(0.42, 0.18, 0.16) },
    { z: -0.20, pts: MeshBuilder.oct(0.48, 0.21, 0.17) },
    { z: 0.34,  pts: MeshBuilder.oct(0.38, 0.17, 0.13) },
    { z: 0.62,  pts: MeshBuilder.oct(0.26, 0.12, 0.09) },
  ], MAT.HULL_PRIMARY);
  for (const s of [-1, 1]) {
    mb.addChamferBox(s * 0.22, 0.01, 0.74, 0.18, 0.15, 0.76, MAT.HULL_ARMOR, 0.024);
    mb.addChamferBox(s * 0.22, 0.06, 1.08, 0.12, 0.08, 0.22, MAT.HULL_LIGHT, 0.018);
    mb.addBox(s * 0.22, 0.092, 0.76, 0.05, 0.010, 0.46, MAT.HULL_TRIM);
    if (profile.weaponMode === "torp" || profile.weaponMode === "hybrid") {
      mb.addTorpedoTubeBank(s * 0.44, 0.08, 0.32, 2, 2, 0.058, MAT.GUNMETAL, 1);
    } else {
      mb.addChamferBox(s * 0.44, 0.08, 0.08, 0.16, 0.13, 0.48, MAT.GUNMETAL, 0.018);
    }
    mb.addChamferBox(s * 0.52, -0.02, -0.64, 0.46, 0.060, 0.24, withAo(MAT.DARK_FRAME, 0.7), 0.012);
    mb.addCylinderSmooth([s * 0.72, 0.0, -0.96], [s * 0.72, 0.0, -0.22], 0.132, 0.105, 16, MAT.HULL_ARMOR);
    mb.addEngineUnit(s * 0.72, 0.0, -0.96, 0.125, 0.24, profile.engineStyle, plasma, 16);
    mb.addEngineUnit(s * 0.18, 0.0, -0.94, 0.112, 0.20, profile.engineStyle, plasma, 16);
    mb.addRadiatorArray(s * 0.44, 0.0, -0.80, 4, 0.16, 0.24, s);
  }
  if (profile.weaponMode === "torp") {
    mb.addTorpedoTubeBank(0, 0.0, 0.68, 2, 2, 0.064, MAT.DREAD_ARMOR, 1);
  } else {
    mb.addCylinderSmooth([0, 0.0, 0.30], [0, 0.0, 1.06], 0.036, 0.022, 12, MAT.GUNMETAL);
    mb.addCylinderSmooth([0, 0.0, 0.48], [0, 0.0, 0.64], 0.046, 0.046, 12, MAT.COPPER_COIL);
  }
  mb.addGreebleStrip(-0.34, 0.34, 0.18, -0.78, 0.26, 0x101, { count: 16, maxH: 0.028 });
  // Compact armored destroyer CIC bridge
  mb.addChamferBox(0, 0.26, -0.44, 0.28, 0.16, 0.38, MAT.HULL_ARMOR, 0.022, 0.68);
  mb.addTrenchWindowCluster(0, 0.29, -0.25, 0.20, 0.028, "z", MAT.WINDOW_GOLD);
  mb.addCylinderSmooth([0, 0.34, -0.48], [0, 0.56, -0.50], 0.012, 0.004, 8, MAT.GUNMETAL);
  const slots = [
    { x: 0, y: 0.20, z: 0.24, heavy: false, role: "primary" },
    { x: 0, y: -0.17, z: -0.10, heavy: false, role: "secondary" },
  ];
  return { bodies: [mb], turrets: assignHardpoints(slots, profile) };
}

/* CRUISER: Lean Fast Strike Spearhead (L = 3.20, W = 0.96, H = 0.22) */
function buildCruiser(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addLoft([
    { z: -1.56, pts: MeshBuilder.oct(0.32, 0.11, 0.10) },
    { z: -0.88, pts: MeshBuilder.oct(0.42, 0.13, 0.11) },
    { z: -0.10, pts: MeshBuilder.oct(0.38, 0.12, 0.11) },
    { z: 0.68,  pts: MeshBuilder.oct(0.24, 0.09, 0.08) },
    { z: 1.32,  pts: MeshBuilder.oct(0.11, 0.05, 0.04) },
    { z: 1.64,  pts: MeshBuilder.oct(0.03, 0.02, 0.018) },
  ], MAT.HULL_PRIMARY);
  // Razor-prow dorsal ridge & deep shadowed lateral mechanical trenches
  mb.addChamferBox(0, 0.12, 0.20, 0.14, 0.05, 2.28, MAT.HULL_ARMOR, 0.014);
  mb.addBox(0, 0.15, 0.92, 0.05, 0.010, 1.02, MAT.HULL_TRIM);
  mb.addCylinderSmooth([0, 0.06, 1.50], [0, 0.06, 1.88], 0.014, 0.004, 8, MAT.GUNMETAL);
  for (const s of [-1, 1]) {
    // Deep side trench recess packed with greebles
    mb.addBox(s * 0.36, 0.0, -0.18, 0.12, 0.065, 1.72, withAo(MAT.DARK_FRAME, 0.48));
    mb.addGreebleStrip(s * 0.34, s * 0.40, -0.02, -0.96, 0.62, 0x200 + (s > 0 ? 1 : 2), { count: 14, maxH: 0.032 });
    mb.addTrenchWindowCluster(s * 0.415, 0.0, -0.35, 0.28, 0.022, s > 0 ? "x" : "-x", MAT.WINDOW_GOLD);
    // Thin cantilevered truss pylons to slender twin engineering nacelles
    mb.addBox(s * 0.56, 0.02, -1.04, 0.48, 0.036, 0.34, withAo(MAT.DARK_FRAME, 0.68));
    mb.addCylinderSmooth([s * 0.80, 0.04, -1.58], [s * 0.80, 0.04, -0.26], 0.115, 0.088, 18, MAT.HULL_ARMOR);
    mb.addCylinderSmooth([s * 0.80, 0.04, -0.58], [s * 0.80, 0.04, -0.42], 0.122, 0.122, 18, MAT.HULL_TRIM);
    mb.addEngineUnit(s * 0.80, 0.04, -1.56, 0.115, 0.28, profile.engineStyle, plasma, 18);
    mb.addEngineUnit(s * 0.18, 0.0, -1.54, 0.095, 0.24, profile.engineStyle, plasma, 16);
    if (profile.weaponMode === "torp" || profile.weaponMode === "hybrid") {
      mb.addTorpedoTubeBank(s * 0.26, 0.04, 0.86, 2, 1, 0.056, MAT.GUNMETAL, 1);
    }
  }
  // Low flush recessed dorsal CIC bridge (sleek cruiser silhouette, NOT a tall house!)
  mb.addChamferBox(0, 0.165, -0.58, 0.32, 0.095, 0.58, MAT.HULL_ARMOR, 0.022, 0.65);
  mb.addChamferBox(0, 0.222, -0.66, 0.22, 0.055, 0.34, MAT.HULL_LIGHT, 0.015, 0.72);
  mb.addTrenchWindowCluster(0, 0.225, -0.48, 0.16, 0.020, "z", MAT.WINDOW_GOLD);
  mb.addGreebleStrip(-0.24, 0.24, 0.11, -1.35, 0.35, 0x222, { count: 18, maxH: 0.026 });

  const slots = [
    { x: 0, y: 0.145, z: 0.42, heavy: true, role: "primary" },
    { x: 0, y: 0.145, z: -0.06, heavy: true, role: "secondary" },
    { x: 0, y: 0.125, z: -1.14, heavy: false, role: "secondary" },
  ];
  return { bodies: [mb], turrets: assignHardpoints(slots, profile) };
}

/* BATTLECRUISER: Heavy Arrow-Wing Pocket Capital (L = 3.55, W = 1.32, H = 0.26) — distinct from Cruiser! */
function buildBattleCruiser(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addLoft([
    { z: -1.68, pts: MeshBuilder.oct(0.46, 0.14, 0.13) },
    { z: -0.96, pts: MeshBuilder.oct(0.56, 0.16, 0.14) },
    { z: -0.10, pts: MeshBuilder.oct(0.48, 0.15, 0.13) },
    { z: 0.72,  pts: MeshBuilder.oct(0.32, 0.12, 0.10) },
    { z: 1.48,  pts: MeshBuilder.oct(0.14, 0.06, 0.05) },
    { z: 1.86,  pts: MeshBuilder.oct(0.04, 0.025, 0.02) },
  ], MAT.HULL_PRIMARY);

  // Sunken central dorsal weapons deck trough
  mb.addBox(0, 0.14, 0.26, 0.34, 0.035, 1.84, withAo(MAT.DARK_FRAME, 0.56));
  mb.addGreebleStrip(-0.14, 0.14, 0.155, -0.60, 1.15, 0x301, { count: 22, maxH: 0.022 });

  // Broad swept armored shoulder arrow-wings + heavy dual flank reactor booms
  for (const s of [-1, 1]) {
    mb.addWingPair(0.38, 0.02, -1.50, 0.62, 1.16, -0.02, -1.58, -0.62, 0.12, 0.045, MAT.HULL_ARMOR, MAT.HULL_LIGHT, true);
    mb.addBox(s * 0.72, 0.088, -0.82, 0.44, 0.012, 0.10, MAT.HULL_TRIM);
    // Raised heavy shoulder armor casemates framing sunken central deck
    mb.addChamferBox(s * 0.36, 0.14, 0.18, 0.28, 0.12, 1.56, MAT.HULL_ARMOR, 0.026);
    // Flank heavy reactor booms + aft radiators
    mb.addCylinderSmooth([s * 0.88, -0.02, -1.66], [s * 0.88, -0.02, -0.34], 0.145, 0.118, 18, MAT.HULL_ARMOR);
    mb.addCylinderSmooth([s * 0.88, -0.02, -0.64], [s * 0.88, -0.02, -0.48], 0.152, 0.152, 18, MAT.COPPER_COIL);
    mb.addRadiatorArray(s * 1.00, 0.0, -1.24, 5, 0.26, 0.46, s);
    // Deep side trench window cluster
    mb.addTrenchWindowCluster(s * 0.505, 0.12, -0.08, 0.36, 0.026, s > 0 ? "x" : "-x", MAT.WINDOW_GOLD);
    if (profile.weaponMode === "torp" || profile.weaponMode === "hybrid") {
      mb.addTorpedoTubeBank(s * 0.36, 0.12, 0.96, 2, 2, 0.056, MAT.GUNMETAL, 1);
    }
    // 4 stern propulsion units (2 wide outer boom + 2 inner main)
    mb.addEngineUnit(s * 0.88, -0.02, -1.66, 0.14, 0.30, profile.engineStyle, plasma, 18);
    mb.addEngineUnit(s * 0.24, 0.0, -1.68, 0.125, 0.28, profile.engineStyle, plasma, 18);
  }

  // Compact stepped aft armored command citadel + dual sensor mast
  mb.addChamferBox(0, 0.22, -0.96, 0.52, 0.16, 0.68, MAT.HULL_ARMOR, 0.026, 0.64);
  mb.addChamferBox(0, 0.33, -1.04, 0.34, 0.10, 0.44, MAT.HULL_LIGHT, 0.020, 0.72);
  mb.addTrenchWindowCluster(0, 0.34, -0.82, 0.24, 0.022, "z", MAT.WINDOW_GOLD);
  mb.addShieldDome(-0.14, 0.38, -1.10, 0.045, MAT.HULL_LIGHT);
  mb.addShieldDome(0.14, 0.38, -1.10, 0.045, MAT.HULL_LIGHT);

  const slots = [
    { x: 0, y: 0.155, z: 0.76, heavy: true, role: "primary" },
    { x: 0, y: 0.155, z: 0.16, heavy: true, role: "primary" },
    { x: -0.36, y: 0.20, z: -0.18, heavy: true, role: "secondary" },
    { x: 0.36, y: 0.20, z: -0.18, heavy: true, role: "secondary" },
  ];
  return { bodies: [mb], turrets: assignHardpoints(slots, profile) };
}

/* BATTLESHIP: Grand Imperial Dagger-Wedge Super-Cruiser (L = 4.10, W = 1.66, H = 0.28, L/H ≈ 14.6) */
function buildBattleship(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  // Sweeping flat triangular dagger-wedge upper & lower carapaces split by deep equatorial trench
  const bowZ = 2.15, sternZ = -1.85, maxW = 0.83;
  const upperSt = [
    { z: sternZ, pts: [[0, 0.17], [maxW * 0.56, 0.13], [maxW, 0.032], [-maxW, 0.032], [-maxW * 0.56, 0.13]] },
    { z: -0.90,  pts: [[0, 0.155], [maxW * 0.48, 0.12], [maxW * 0.82, 0.030], [-maxW * 0.82, 0.030], [-maxW * 0.48, 0.12]] },
    { z: 0.35,   pts: [[0, 0.115], [maxW * 0.31, 0.09], [maxW * 0.50, 0.026], [-maxW * 0.50, 0.026], [-maxW * 0.31, 0.09]] },
    { z: 1.45,   pts: [[0, 0.068], [maxW * 0.13, 0.052], [maxW * 0.20, 0.020], [-maxW * 0.20, 0.020], [-maxW * 0.13, 0.052]] },
    { z: bowZ,   pts: [[0, 0.026], [0.035, 0.020], [0.045, 0.012], [-0.045, 0.012], [-0.035, 0.020]] },
  ];
  const lowerSt = [
    { z: sternZ, pts: [[maxW, -0.032], [maxW * 0.52, -0.11], [0, -0.145], [-maxW * 0.52, -0.11], [-maxW, -0.032]] },
    { z: -0.90,  pts: [[maxW * 0.82, -0.030], [maxW * 0.44, -0.095], [0, -0.125], [-maxW * 0.44, -0.095], [-maxW * 0.82, -0.030]] },
    { z: 0.35,   pts: [[maxW * 0.50, -0.026], [maxW * 0.28, -0.075], [0, -0.095], [-maxW * 0.28, -0.075], [-maxW * 0.50, -0.026]] },
    { z: 1.45,   pts: [[maxW * 0.20, -0.020], [maxW * 0.11, -0.045], [0, -0.055], [-maxW * 0.11, -0.045], [-maxW * 0.20, -0.020]] },
    { z: bowZ,   pts: [[0.045, -0.012], [0.035, -0.018], [0, -0.022], [-0.035, -0.018], [-0.045, -0.012]] },
  ];
  mb.addLoft(upperSt, MAT.HULL_PRIMARY);
  mb.addLoft(lowerSt, withAo(MAT.HULL_ARMOR, 0.72));

  // Recessed deep dark equatorial mechanical canyon core between upper & lower wedges
  mb.addLoft([
    { z: sternZ + 0.04, pts: [[maxW * 0.90, 0.034], [maxW * 0.90, -0.034], [-maxW * 0.90, -0.034], [-maxW * 0.90, 0.034]] },
    { z: 0.35,          pts: [[maxW * 0.45, 0.028], [maxW * 0.45, -0.028], [-maxW * 0.45, -0.028], [-maxW * 0.45, 0.028]] },
    { z: bowZ - 0.10,   pts: [[0.04, 0.014], [0.04, -0.014], [-0.04, -0.014], [-0.04, 0.014]] },
  ], withAo(MAT.DREAD_DARK, 0.50));

  // Dense equatorial trench greebles, hangar bays, pinprick window clusters & thin livery stripes
  for (const s of [-1, 1]) {
    for (let i = 0; i < 6; i++) {
      const tz = -1.65 + i * 0.52;
      const frac = (bowZ - tz) / (bowZ - sternZ);
      const edgeX = s * (maxW * Math.min(1, frac) * 0.92);
      mb.addGreebleStrip(edgeX - s * 0.04, edgeX + s * 0.02, -0.01, tz - 0.20, tz + 0.20, 0x400 + i * 17 + (s > 0 ? 1 : 0), { count: 6, maxH: 0.032 });
    }
    // Subtle recessed equatorial squadron stripe
    mb.addBox(s * 0.42, 0.10, -0.35, 0.06, 0.010, 1.35, MAT.HULL_TRIM);
    // Pinprick micro-window strips along upper terrace & flank trench
    mb.addTrenchWindowCluster(s * 0.66, 0.0, -1.02, 0.36, 0.026, s > 0 ? "x" : "-x", MAT.WINDOW_GOLD);
    mb.addTrenchWindowCluster(s * 0.42, 0.0, 0.15, 0.32, 0.024, s > 0 ? "x" : "-x", MAT.WINDOW_CYAN);
    if (profile.weaponMode === "torp" || profile.weaponMode === "hybrid") {
      mb.addTorpedoTubeBank(s * 0.24, 0.075, 0.95, 2, 2, 0.052, MAT.GUNMETAL, 1);
    }
  }

  // Ventral glowing hangar bay trench
  mb.addBox(0, -0.10, 0.15, 0.36, 0.036, 0.88, withAo(MAT.DREAD_DARK, 0.38));
  for (let d = 0; d < 5; d++) {
    mb.addBox(0, -0.118, -0.18 + d * 0.16, 0.04, 0.008, 0.03, MAT.WINDOW_CYAN);
  }

  // 4-tier stepped ILM wedding-cake superstructure terraced gracefully toward stern
  const tiers = [
    { z: -0.92, w: 0.96, h: 0.08, d: 1.56, mat: MAT.HULL_ARMOR },
    { z: -1.04, w: 0.72, h: 0.08, d: 1.24, mat: MAT.HULL_PRIMARY },
    { z: -1.14, w: 0.50, h: 0.075, d: 0.92, mat: MAT.HULL_LIGHT },
    { z: -1.24, w: 0.34, h: 0.068, d: 0.62, mat: MAT.HULL_ARMOR },
  ];
  let curY = 0.14;
  for (let i = 0; i < tiers.length; i++) {
    const tr = tiers[i];
    mb.addChamferBox(0, curY + tr.h * 0.5, tr.z, tr.w, tr.h, tr.d, tr.mat, 0.018, 0.66);
    mb.addGreebleStrip(-tr.w * 0.44, tr.w * 0.44, curY + tr.h, tr.z - tr.d * 0.44, tr.z + tr.d * 0.44, 0x500 + i * 31, { count: 14, maxH: 0.024 });
    mb.addTrenchWindowCluster(0, curY + tr.h * 0.5, tr.z + tr.d * 0.502, tr.w * 0.54, 0.020, "z", MAT.WINDOW_GOLD);
    curY += tr.h;
  }

  // Narrow armored neck + iconic wide slender horizontal T-shaped Command Bridge Tower + twin deflector globes
  mb.addChamferBox(0, curY + 0.12, -1.28, 0.14, 0.24, 0.28, MAT.HULL_ARMOR, 0.014);
  mb.addChamferBox(0, curY + 0.26, -1.24, 0.48, 0.085, 0.22, MAT.HULL_LIGHT, 0.016, 0.72);
  mb.addTrenchWindowCluster(0, curY + 0.265, -1.13, 0.36, 0.020, "z", MAT.WINDOW_GOLD);
  mb.addShieldDome(-0.17, curY + 0.30, -1.25, 0.044, MAT.HULL_LIGHT);
  mb.addShieldDome(0.17, curY + 0.30, -1.25, 0.044, MAT.HULL_LIGHT);
  mb.addCylinderSmooth([0, curY + 0.30, -1.28], [0, curY + 0.44, -1.30], 0.010, 0.004, 8, MAT.GUNMETAL);
  mb.addBox(0, curY + 0.42, -1.30, 0.18, 0.010, 0.012, MAT.GUNMETAL);

  // Dense armored stern engineering cowling + 7 recessed propulsion units (3 large + 4 secondary)
  mb.addBox(0, 0.0, sternZ + 0.04, maxW * 1.56, 0.20, 0.18, withAo(MAT.DREAD_DARK, 0.58));
  for (const [ex, ey, er, el] of [
    [0, 0.0, 0.13, 0.28], [-0.34, 0.0, 0.115, 0.26], [0.34, 0.0, 0.115, 0.26],
    [-0.58, 0.03, 0.068, 0.22], [0.58, 0.03, 0.068, 0.22],
    [-0.58, -0.04, 0.068, 0.22], [0.58, -0.04, 0.068, 0.22],
  ]) {
    mb.addEngineUnit(ex, ey, sternZ + 0.02, er, el, profile.engineStyle, plasma, 18);
  }

  // 6 compact realistically-scaled loadout hardpoints
  const slots = [
    { x: 0, y: 0.132, z: 0.72, heavy: true, role: "primary" },
    { x: 0, y: 0.155, z: 0.16, heavy: true, role: "primary" },
    { x: -0.34, y: 0.112, z: 0.02, heavy: true, role: "secondary" },
    { x: 0.34, y: 0.112, z: 0.02, heavy: true, role: "secondary" },
    { x: -0.52, y: 0.118, z: -0.84, heavy: true, role: "secondary" },
    { x: 0.52, y: 0.118, z: -0.84, heavy: true, role: "secondary" },
  ];
  return { bodies: [mb], turrets: assignHardpoints(slots, profile) };
}

/* DREADNOUGHT / NUBIAN: Menacing Obsidian Split-Prow Siege Leviathan (L = 4.60, W = 1.72, H = 0.30)
 * Completely distinct architecture from the Imperial Battleship! */
function buildDreadnought(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  // Main brutalist armored aft body
  mb.addLoft([
    { z: -2.14, pts: MeshBuilder.oct(0.76, 0.16, 0.15, 0.78) },
    { z: -1.30, pts: MeshBuilder.oct(0.86, 0.19, 0.17, 0.78) },
    { z: -0.25, pts: MeshBuilder.oct(0.80, 0.18, 0.16, 0.76) },
    { z: 0.52,  pts: MeshBuilder.oct(0.66, 0.15, 0.14, 0.74) },
  ], MAT.DREAD_PRIMARY);

  // Massive split twin-mandible cleaver prow jaws framing a deep central spinal siege canyon
  for (const s of [-1, 1]) {
    const jawSt = [
      { z: 0.42, pts: [[s * 0.22, 0.15], [s * 0.68, 0.14], [s * 0.78, 0.02], [s * 0.66, -0.13], [s * 0.22, -0.13]] },
      { z: 1.48, pts: [[s * 0.18, 0.12], [s * 0.52, 0.11], [s * 0.60, 0.015], [s * 0.48, -0.10], [s * 0.18, -0.10]] },
      { z: 2.24, pts: [[s * 0.14, 0.08], [s * 0.30, 0.07], [s * 0.34, 0.01], [s * 0.28, -0.06], [s * 0.14, -0.06]] },
      { z: 2.48, pts: [[s * 0.16, 0.035], [s * 0.20, 0.03], [s * 0.21, 0.0], [s * 0.19, -0.025], [s * 0.16, -0.025]] },
    ];
    mb.addLoft(jawSt, MAT.DREAD_ARMOR);
    // Aggressive serrated overhanging flank armor skirts casting dark shadows
    for (let k = 0; k < 4; k++) {
      const kz = -1.55 + k * 0.62;
      mb.addChamferBox(s * 0.84, 0.09, kz, 0.22, 0.06, 0.46, MAT.DREAD_ARMOR, 0.016, 0.50);
      mb.addGreebleStrip(s * 0.74, s * 0.82, -0.02, kz - 0.20, kz + 0.20, 0x700 + k * 19 + (s > 0 ? 1 : 0), { count: 7, maxH: 0.038, mat: MAT.DREAD_PRIMARY });
    }
    // Razor-thin sinister faction war-stripe down each jaw blade
    mb.addBox(s * 0.40, 0.132, 1.38, 0.045, 0.012, 1.48, MAT.HULL_TRIM);
    mb.addBox(s * 0.76, 0.130, -0.92, 0.045, 0.012, 1.54, MAT.HULL_TRIM);
    // Dorsal armored outer rib fins
    mb.addBox(s * 0.64, 0.20, -1.18, 0.08, 0.12, 0.96, MAT.DREAD_ARMOR);
  }

  // Deep dark recessed spinal siege canyon core + greebles
  mb.addBox(0, -0.03, 1.32, 0.40, 0.12, 1.88, withAo(MAT.DREAD_DARK, 0.42));
  mb.addGreebleStrip(-0.14, 0.14, 0.025, 0.48, 2.08, 0x777, { count: 24, maxH: 0.032, mat: MAT.GUNMETAL });

  // Loadout-driven spinal canyon payload!
  if (profile.weaponMode === "torp") {
    // Immense siege torpedo silo banks lining both canyon jaws & cheek bunkers!
    mb.addTorpedoTubeBank(0, 0.04, 0.56, 3, 2, 0.068, MAT.DREAD_ARMOR, 1);
    for (const s of [-1, 1]) {
      mb.addTorpedoTubeBank(s * 0.36, 0.02, 1.48, 2, 2, 0.062, MAT.GUNMETAL, 1);
      mb.addTorpedoTubeBank(s * 0.66, 0.03, 0.52, 2, 2, 0.064, MAT.DREAD_ARMOR, 1);
    }
  } else {
    // Colossal recessed spinal particle-accelerator cannon with copper/energy containment rings!
    const coilMat = profile.weaponMode === "sapper" ? MAT.EMP_COIL : MAT.COPPER_COIL;
    mb.addCylinderSmooth([0, 0.03, 0.42], [0, 0.03, 2.26], 0.068, 0.046, 14, MAT.GUNMETAL);
    for (let r = 0; r < 6; r++) {
      const rz = 0.72 + r * 0.26;
      const rr = 0.088 - r * 0.005;
      mb.addCylinderSmooth([0, 0.03, rz], [0, 0.03, rz + 0.055], rr, rr, 14, r % 2 === 0 ? coilMat : MAT.DREAD_ARMOR);
    }
    if (profile.weaponMode === "hybrid") {
      for (const s of [-1, 1]) {
        mb.addTorpedoTubeBank(s * 0.66, 0.03, 0.52, 2, 2, 0.062, MAT.GUNMETAL, 1);
      }
    }
  }

  // Prominent dorsal & ventral brutalist vertical armored keel stabilizer blades
  mb.addBox(0, 0.28, -1.68, 0.075, 0.28, 0.88, MAT.DREAD_ARMOR);
  mb.addBox(0, -0.24, -1.48, 0.085, 0.24, 1.08, MAT.DREAD_ARMOR);

  // Low-hunkered brutalist canted-forward predator citadel (NO wedding-cake tower!)
  mb.addChamferBox(0, 0.23, -0.78, 0.88, 0.14, 1.38, MAT.DREAD_ARMOR, 0.034, 0.55);
  mb.addChamferBox(0, 0.31, -0.58, 0.56, 0.11, 0.86, MAT.DREAD_PRIMARY, 0.026, 0.60);
  // Narrow sinister glowing crimson/amber armored command visor slit
  mb.addBox(0, 0.315, -0.148, 0.42, 0.036, 0.022, withAo(MAT.DREAD_DARK, 0.40));
  for (let m = -1; m <= 1; m++) {
    mb.addBox(m * 0.11, 0.315, -0.136, 0.075, 0.015, 0.008, MAT.VISOR_RED);
  }
  mb.addGreebleStrip(-0.38, 0.38, 0.30, -1.42, -0.82, 0x808, { count: 16, maxH: 0.030, mat: MAT.GUNMETAL });

  // Heavy twin-bank armored stern engine cowling + 8 stern thrusters
  mb.addBox(0, 0.0, -2.08, 1.48, 0.28, 0.20, withAo(MAT.DREAD_DARK, 0.52));
  for (const [ex, ey, er] of [
    [-0.22, 0.04, 0.125], [0.22, 0.04, 0.125], [-0.22, -0.08, 0.095], [0.22, -0.08, 0.095],
    [-0.56, 0.02, 0.115], [0.56, 0.02, 0.115], [-0.56, -0.09, 0.072], [0.56, -0.09, 0.072],
  ]) {
    mb.addEngineUnit(ex, ey, -2.14, er, 0.30, profile.engineStyle, plasma, 16);
  }

  // 8 compact loadout-typed weapon emplacements (mandible brow + broadside shoulders + dorsal aft)
  const slots = [
    { x: -0.34, y: 0.115, z: 1.44, heavy: true, role: "primary" },
    { x: 0.34, y: 0.115, z: 1.44, heavy: true, role: "primary" },
    { x: -0.52, y: 0.15, z: 0.42, heavy: true, role: "secondary" },
    { x: 0.52, y: 0.15, z: 0.42, heavy: true, role: "secondary" },
    { x: -0.60, y: 0.175, z: -0.45, heavy: true, role: "primary" },
    { x: 0.60, y: 0.175, z: -0.45, heavy: true, role: "primary" },
    { x: -0.58, y: 0.18, z: -1.16, heavy: true, role: "secondary" },
    { x: 0.58, y: 0.18, z: -1.16, heavy: true, role: "secondary" },
  ];
  return { bodies: [mb], turrets: assignHardpoints(slots, profile) };
}

function buildBomber(plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addLoft([
    { z: -0.58, pts: MeshBuilder.oct(0.46, 0.15, 0.15) },
    { z: 0.0,   pts: MeshBuilder.oct(0.54, 0.19, 0.17) },
    { z: 0.52,  pts: MeshBuilder.oct(0.32, 0.12, 0.10) },
    { z: 0.80,  pts: MeshBuilder.oct(0.12, 0.05, 0.04) },
  ], MAT.DREAD_PRIMARY);
  mb.addChamferBox(0, 0.19, 0.18, 0.24, 0.09, 0.42, MAT.RADOME, 0.022);
  mb.addBox(0, 0.21, 0.34, 0.14, 0.018, 0.05, MAT.WINDOW_CYAN);
  mb.addWingPair(0.38, -0.02, -0.58, 0.40, 1.40, -0.08, -0.78, -0.22, 0.10, 0.030, MAT.HULL_ARMOR, MAT.HULL_TRIM);
  for (const s of [-1, 1]) {
    mb.addBox(s * 0.82, 0.018, -0.22, 0.34, 0.012, 0.09, MAT.HULL_TRIM);
    mb.addTorpedoTubeBank(s * 0.58, -0.13, 0.22, 2, 1, 0.058, MAT.GUNMETAL, 1);
    mb.addCylinderSmooth([s * 0.58, -0.14, -0.46], [s * 0.58, -0.14, 0.18], 0.112, 0.105, 14, MAT.DARK_FRAME);
    mb.addEngineUnit(s * 0.28, 0.0, -0.58, 0.12, 0.22, profile.engineStyle, plasma, 16);
  }
  return { bodies: [mb], turrets: [] };
}

function buildFreighter(hull, plasma, profile) {
  const mb = new MeshBuilder(profile.detail);
  mb.addBox(0, 0.0, -0.06, 0.22, 0.14, 2.00, withAo(MAT.DARK_FRAME, 0.62));
  mb.addBox(0, 0.09, -0.06, 0.10, 0.05, 1.94, MAT.GUNMETAL);
  mb.addChamferBox(0, 0.08, 0.92, 0.58, 0.34, 0.42, MAT.HULL_PRIMARY, 0.030);
  mb.addTrenchWindowCluster(0, 0.14, 1.135, 0.40, 0.038, "z", MAT.WINDOW_GOLD);
  mb.addBox(0, 0.255, 0.92, 0.48, 0.014, 0.09, MAT.HULL_TRIM);

  if (hull.includes("Colony")) {
    mb.addSphere(0, 0.08, -0.02, 0.46, 16, 24, MAT.BIO_DOME);
    mb.addHorizontalRingSmooth(0.08, 0.48, 0.08, 0.09, 24, MAT.HULL_LIGHT, MAT.HULL_TRIM);
    mb.addHorizontalRingSmooth(0.28, 0.41, 0.05, 0.05, 22, MAT.GUNMETAL);
  } else if (hull.includes("MineLayer")) {
    for (const z of [-0.42, 0.0, 0.42]) {
      for (const s of [-1, 1]) mb.addSphere(s * 0.36, 0.0, z, 0.17, 10, 14, MAT.CARGO_AMBER);
    }
  } else {
    const palettes = [MAT.CARGO_AMBER, MAT.CARGO_TEAL, MAT.CARGO_SLATE, MAT.HULL_ARMOR];
    let idx = 0;
    for (const z of [-0.52, -0.04, 0.44]) {
      for (const s of [-1, 1]) {
        mb.addChamferBox(s * 0.36, 0.02, z, 0.34, 0.34, 0.40, palettes[idx % palettes.length], 0.026, 0.72);
        idx++;
      }
    }
  }
  mb.addChamferBox(0, 0.0, -0.96, 0.96, 0.24, 0.34, MAT.HULL_ARMOR, 0.024);
  for (const s of [-1, 1]) {
    mb.addEngineUnit(s * 0.38, 0.0, -1.12, 0.145, 0.24, profile.engineStyle, plasma, 16);
    mb.addRadiatorArray(s * 0.50, 0.0, -0.82, 4, 0.18, 0.28, s);
  }
  return { bodies: [mb], turrets: [] };
}

function buildStarbase(hull, profile) {
  const isUltra = hull === "UltraStation" || hull === "DeathStar";
  const scale = isUltra ? 1.26 : hull === "SpaceDock" ? 0.85 : 1.0;

  const core = new MeshBuilder(profile.detail);
  core.addCylinderSmooth([0, -0.78 * scale, 0], [0, 0.78 * scale, 0], 0.33 * scale, 0.29 * scale, 28, MAT.HULL_PRIMARY);
  core.addCylinderSmooth([0, 0.78 * scale, 0], [0, 1.18 * scale, 0], 0.27 * scale, 0.08 * scale, 24, MAT.HULL_ARMOR);
  core.addCylinderSmooth([0, -0.78 * scale, 0], [0, -1.18 * scale, 0], 0.29 * scale, 0.11 * scale, 24, withAo(MAT.DARK_FRAME, 0.68));
  for (const wy of [-0.40, -0.05, 0.30, 0.62]) {
    core.addHorizontalRingSmooth(wy * scale, 0.32 * scale, 0.045 * scale, 0.042 * scale, 28, MAT.GUNMETAL);
    core.addHorizontalRingSmooth((wy + 0.025) * scale, 0.335 * scale, 0.010 * scale, 0.010 * scale, 28, MAT.WINDOW_GOLD);
  }
  core.addHorizontalRingSmooth(0.76 * scale, 0.295 * scale, 0.024 * scale, 0.052 * scale, 28, MAT.HULL_TRIM);
  core.addSphere(0, -0.95 * scale, 0, 0.20 * scale, 12, 20, MAT.PORTAL_CYAN);

  if (profile.hasStargate) {
    core.addHorizontalRingSmooth(0.0, 0.64 * scale, 0.11 * scale, 0.09 * scale, 32, MAT.GUNMETAL, MAT.HULL_TRIM);
    core.addCylinderSmooth([0, -0.012, 0], [0, 0.012, 0], 0.56 * scale, 0.56 * scale, 32, MAT.PORTAL_CYAN);
  }
  if (profile.hasMassDriver) {
    core.addChamferBox(0, 0.34 * scale, 0.68 * scale, 0.14 * scale, 0.14 * scale, 1.06 * scale, MAT.GUNMETAL, 0.016);
    core.addBox(0, 0.38 * scale, 0.90 * scale, 0.045 * scale, 0.045 * scale, 0.92 * scale, MAT.DRIVER_GOLD);
  }

  const outer = new MeshBuilder(profile.detail);
  const outerR = (isUltra ? 1.24 : 1.02) * scale;
  const outerSegs = isUltra ? 36 : 30;
  outer.addHorizontalRingSmooth(0.0, outerR, 0.28 * scale, 0.22 * scale, outerSegs, MAT.HULL_PRIMARY, MAT.HULL_TRIM);
  outer.addHorizontalRingSmooth(0.0, outerR + 0.142 * scale, 0.016 * scale, 0.016 * scale, outerSegs, MAT.WINDOW_CYAN);
  const spokes = isUltra ? 6 : 4;
  for (let i = 0; i < spokes; i++) {
    const a = (i / spokes) * Math.PI * 2;
    outer.addCylinderSmooth([Math.cos(a) * 0.33 * scale, 0, Math.sin(a) * 0.33 * scale], [Math.cos(a) * outerR, 0, Math.sin(a) * outerR], 0.072 * scale, 0.064 * scale, 12, withAo(MAT.DARK_FRAME, 0.72));
    const px = Math.cos(a) * (outerR + 0.16 * scale);
    const pz = Math.sin(a) * (outerR + 0.16 * scale);
    outer.addChamferBox(px, 0, pz, 0.22 * scale, 0.26 * scale, 0.22 * scale, MAT.HULL_ARMOR, 0.022);
    outer.addGreebleStrip(px - 0.06 * scale, px + 0.06 * scale, 0.13 * scale, pz - 0.06 * scale, pz + 0.06 * scale, 0x900 + i * 17, { count: 4, maxH: 0.022 });
    outer.addBox(px * 1.055, 0.16 * scale, pz * 1.055, 0.030 * scale, 0.030 * scale, 0.030 * scale, i % 2 === 0 ? MAT.NAV_RED : MAT.NAV_GREEN);
  }

  const inner = new MeshBuilder(profile.detail);
  const innerR = (isUltra ? 0.78 : 0.64) * scale;
  inner.addHorizontalRingSmooth(0.46 * scale, innerR, 0.18 * scale, 0.14 * scale, isUltra ? 28 : 22, MAT.HULL_ARMOR, MAT.HULL_TRIM);
  for (let i = 0; i < 4; i++) {
    const a = (i / 4) * Math.PI * 2 + Math.PI / 4;
    inner.addCylinderSmooth([Math.cos(a) * 0.26 * scale, 0.46 * scale, Math.sin(a) * 0.26 * scale], [Math.cos(a) * innerR, 0.46 * scale, Math.sin(a) * innerR], 0.046 * scale, 0.046 * scale, 10, MAT.GUNMETAL);
  }

  const turretCount = isUltra ? 6 : 4;
  const slots = [];
  for (let i = 0; i < turretCount; i++) {
    const a = (i / turretCount) * Math.PI * 2;
    slots.push({
      x: Math.cos(a) * innerR,
      y: 0.53 * scale,
      z: Math.sin(a) * innerR,
      heavy: true,
      role: i % 2 === 0 ? "primary" : "secondary",
    });
  }
  return { bodies: [core, outer, inner], turrets: assignHardpoints(slots, profile) };
}

/* ==================== HULL TABLE ==================== */

// Builder, scale, and rough size [width, height, length] before scaling.
const SIZE = {
  scout: [1.3, 0.3, 1.9],
  frigate: [1.9, 0.45, 2.1],
  destroyer: [1.75, 0.75, 2.3],
  cruiser: [1.9, 0.4, 3.7],
  battlecruiser: [2.5, 0.6, 3.9],
  battleship: [1.75, 0.95, 4.3],
  dreadnought: [1.95, 0.7, 4.95],
  bomber: [2.8, 0.45, 1.7],
  freighter: [1.35, 0.6, 2.5],
  starbase: [2.5, 2.4, 2.5],
};
const FORMS = {
  Scout: ["scout", 1.6], Frigate: ["frigate", 1.8], Destroyer: ["destroyer", 2.1], Privateer: ["destroyer", 2.0],
  Cruiser: ["cruiser", 2.4], Rogue: ["cruiser", 2.5], MetaMorph: ["cruiser", 2.4], BattleCruiser: ["battlecruiser", 2.6],
  Battleship: ["battleship", 3.3], Galleon: ["battleship", 3.0], Dreadnought: ["dreadnought", 3.5], Nubian: ["dreadnought", 3.4],
  Bomber: ["bomber", 2.0], B17Bomber: ["bomber", 2.3], B52Bomber: ["bomber", 2.7], StealthBomber: ["bomber", 2.2],
  SmallFreighter: ["freighter", 1.7], MediumFreighter: ["freighter", 2.1], LargeFreighter: ["freighter", 2.6], SuperFreighter: ["freighter", 3.0],
  MiniColonyShip: ["freighter", 1.8], SuperFuelXport: ["freighter", 2.6], SuperMineLayer: ["freighter", 2.6], UltraMiner: ["freighter", 2.6],
  OrbitalFort: ["starbase", 4.4], SpaceDock: ["starbase", 5.4], OrbitalStarbase: ["starbase", 5.6],
  UltraStation: ["starbase", 5.4], DeathStar: ["starbase", 5.9],
};

/** Which model a hull uses and how big it is on the field. */
export function hullForm(hull) {
  const [kind, scale] = FORMS[hull] || ["freighter", 2.1];
  return { kind, scale, size: SIZE[kind].map((v) => v * scale) };
}

const BUILDERS = {
  scout: buildScout, frigate: buildFrigate, destroyer: buildDestroyer, cruiser: buildCruiser, battlecruiser: buildBattleCruiser,
  battleship: buildBattleship, dreadnought: buildDreadnought, bomber: buildBomber,
};
// Weapons one emplacement stands for, so a lightly armed hull shows fewer guns.
const PER_MOUNT = { battleship: 2, dreadnought: 2, starbase: 4 };
const HIGH_ENGINES = /^(TransGalactic|Interspace10|GalaxyScoop|EnigmaPulsar)/;
const MID_ENGINES = /^(DaddyLongLegs7|LongHump6|RadiatingHydroRam|SubGalacticScoop|AlphaDrive8|FuelMizer)/;

/** What the design's real components mean for its looks. */
export function visualProfile(design, catalog, detail = true) {
  const comps = new Map((catalog?.components || []).map((c) => [c.id, c.kind]));
  const p = {
    hull: design?.hull || "", detail, engineTier: 1, engineStyle: "ion", weaponMode: "none", weapons: 0,
    hasBeam: false, hasTorp: false, hasGatling: false, hasSapper: false, hasStargate: false, hasMassDriver: false,
  };
  for (const sl of design?.slots || []) {
    const id = String(sl?.component || "");
    if (!id || !sl.count) continue;
    const kind = comps.get(id) || {};
    if (kind.Beam) {
      p.weapons += sl.count;
      if (kind.Beam.is_gatling) p.hasGatling = true;
      else if (kind.Beam.is_sapper) p.hasSapper = true;
      else p.hasBeam = true;
    } else if (kind.Torpedo) {
      p.weapons += sl.count;
      p.hasTorp = true;
    }
    if (HIGH_ENGINES.test(id)) p.engineTier = 3;
    else if (MID_ENGINES.test(id)) p.engineTier = Math.max(p.engineTier, 2);
    if (id === "EnigmaPulsar" || id === "Overthruster") p.engineStyle = "pulsar";
    else if (p.engineStyle !== "pulsar" && /Scoop|Ram/.test(id)) p.engineStyle = "ramscoop";
    else if (p.engineStyle === "ion" && /^(TransGalacticDrive|Interspace10)$/.test(id)) p.engineStyle = "warp";
    if (id.startsWith("Stargate")) p.hasStargate = true;
    if (id.includes("Driver")) p.hasMassDriver = true;
  }
  const energy = p.hasBeam || p.hasGatling || p.hasSapper;
  if (energy && p.hasTorp) p.weaponMode = "hybrid";
  else if (p.hasTorp) p.weaponMode = "torp";
  else if (p.hasGatling && !p.hasBeam) p.weaponMode = "gatling";
  else if (p.hasSapper) p.weaponMode = "sapper";
  else if (p.hasBeam) p.weaponMode = "beam";
  return p;
}

const TURRET_SCALE = 1.3; // reads better at battle distances
// Barrel tips of each weapon mount relative to its pivot, matching buildTurretMesh.
const MUZZLES = {
  beamHeavy: [-0.048, 0, 0.048].map((x) => [x * 0.62, 0, 0.39 * 0.62]),
  beamLight: [-0.036, 0.036].map((x) => [x * 0.46, 0, 0.39 * 0.46]),
  gatling: [[0, 0, 0.36 * 0.54]],
  sapper: [[0, 0, 0.34 * 0.58]],
  torpHeavy: [-0.07, 0, 0.07].flatMap((x) => [-0.001, 0.061].map((y) => [x * 0.68, y * 0.68, 0.16 * 0.68])),
  torpLight: [-0.035, 0.035].flatMap((x) => [-0.001, 0.061].map((y) => [x * 0.5, y * 0.5, 0.16 * 0.5])),
};

/**
 * Builds one design in world units, centred on the origin, in the empire's colours. `enlarge` multiplies
 * the hull's usual size.
 * Returns flat arrays per vertex: pos(3) normal(3) color(3) mat(metal, rough, glow) part(centre, random)
 * mount(pivot x, pivot z, 1 when it turns with the guns, 1 / scale).
 * Each gun has the barrel tips (`muzzles`) relative to its pivot; `fixed` ones are tubes built into the bow.
 */
export function buildHull(design, catalog, accent, detail = true, enlarge = 1) {
  const { kind, scale: base } = hullForm(design?.hull);
  const scale = base * enlarge;
  const profile = visualProfile(design, catalog, detail);
  const model = BUILDERS[kind]
    ? BUILDERS[kind](enginePlasmaForTier(profile.engineTier), profile)
    : kind === "starbase" ? buildStarbase(profile.hull, profile) : buildFreighter(profile.hull, enginePlasmaForTier(profile.engineTier), profile);

  const least = profile.weaponMode === "hybrid" ? 2 : 1;
  const mounts = model.turrets.slice(0, Math.max(least, Math.round(profile.weapons / (PER_MOUNT[kind] || 1))));
  if (!model.turrets.length && (profile.hasBeam || profile.hasGatling || profile.hasSapper)) {
    // Freighters, scouts and bombers carry guns on a dorsal mount.
    const top = { scout: [0.13, 0.42], bomber: [0.17, -0.2], freighter: [0.25, 0.9] }[kind] || [0.2, 0];
    mounts.push(...assignHardpoints([{ x: 0, y: top[0], z: top[1], heavy: false, role: "primary" }], profile));
  }

  // Centre the ship on its own bounding box.
  const lo = [Infinity, Infinity, Infinity];
  const hi = [-Infinity, -Infinity, -Infinity];
  for (const b of model.bodies) {
    for (let i = 0; i < b.data.length; i += 13) {
      for (let a = 0; a < 3; a++) {
        lo[a] = Math.min(lo[a], b.data[i + a]);
        hi[a] = Math.max(hi[a], b.data[i + a]);
      }
    }
  }
  const mid = lo.map((v, a) => (v + hi[a]) / 2);
  const size = lo.map((v, a) => hi[a] - v);
  const place = (p) => p.map((v, a) => (v - mid[a]) * scale);

  const out = { pos: [], normal: [], color: [], mat: [], part: [], mount: [] };
  const emit = (b, at, k, partOf, turret) => {
    for (let i = 0, v = 0; i < b.data.length; i += 13, v++) {
      const d = b.data;
      out.pos.push((d[i] * k + at[0] - mid[0]) * scale, (d[i + 1] * k + at[1] - mid[1]) * scale, (d[i + 2] * k + at[2] - mid[2]) * scale);
      out.normal.push(d[i + 3], d[i + 4], d[i + 5]);
      const tint = d[i + 12];
      const livery = tint > 0.5;
      // Stripes take the empire's colour outright; plating is darkened paintwork with a hint of it.
      const w = livery ? 1 : tint * 7;
      const paint = d[i + 11] > 0.05 ? 1 : 0.56;
      for (let a = 0; a < 3; a++) {
        const base = d[i + 6 + a] * paint;
        out.color.push(livery ? accent[a] * 0.75 : base * (1 - w) + base * w * (0.25 + accent[a] * 1.9));
      }
      out.mat.push(d[i + 9], d[i + 10], livery ? 0.3 : d[i + 11]);
      out.part.push(...partOf(b.prims[v]));
      out.mount.push((at[0] - mid[0]) * scale, (at[2] - mid[2]) * scale, turret ? 1 : 0, 1 / scale);
    }
  };

  for (const b of model.bodies) emit(b, [0, 0, 0], 1, chunker(b, mid, size, scale), false);
  const guns = [];
  mounts.forEach((m, i) => {
    const { base, barrel } = buildTurretMesh(m.kind);
    const c = [...place([m.x, m.y, m.z]), rand(i + 5)];
    emit(base, [m.x, m.y, m.z], TURRET_SCALE, () => c, true);
    emit(barrel, [m.x, m.y + m.pivotY * TURRET_SCALE, m.z], TURRET_SCALE, () => c, true);
    guns.push({
      beam: !m.kind.startsWith("torp"),
      style: m.kind.startsWith("beam") ? "beam" : m.kind,
      fixed: false,
      pivot: place([m.x, m.y + m.pivotY * TURRET_SCALE, m.z]),
      muzzles: MUZZLES[m.kind].map((p) => p.map((v) => v * TURRET_SCALE * scale)),
    });
  });
  for (const t of model.bodies.flatMap((b) => b.tubes)) guns.push({ beam: false, style: "tube", fixed: true, pivot: place(t.at), muzzles: t.bores.map((p) => p.map((v) => v * scale)) });

  let far = 0;
  for (let i = 0; i < out.pos.length; i += 3) far = Math.max(far, Math.hypot(out.pos[i], out.pos[i + 1], out.pos[i + 2]));

  return {
    ...out,
    count: out.pos.length / 3,
    bubble: far * 1.04 + 0.15, // radius of the sphere that holds the whole ship
    half: size.map((v) => (v * scale) / 2),
    guns,
    nozzles: model.bodies.flatMap((b) => b.nozzles).map((n) => [...place(n.slice(0, 3)), n[3] * scale]),
    ranges: computeStackWeaponRanges(design, catalog),
  };
}

const rand = (n) => mulberry32(n * 7919 + 13)();

/** Groups neighbouring solids so a dying ship splits into a few dozen chunks, not confetti. */
function chunker(b, mid, size, scale) {
  const sums = new Map();
  for (let i = 0, v = 0; i < b.data.length; i += 13, v++) {
    const s = sums.get(b.prims[v]) || [0, 0, 0, 0];
    for (let a = 0; a < 3; a++) s[a] += b.data[i + a];
    s[3] += 1;
    sums.set(b.prims[v], s);
  }
  const cells = [3, 2, 7];
  const chunks = new Map();
  const home = new Map();
  for (const [prim, s] of sums) {
    const c = [0, 1, 2].map((a) => s[a] / s[3] - mid[a]);
    const key = c.map((v, a) => Math.floor((v / size[a] + 0.5) * cells[a] * 0.999)).join();
    const g = chunks.get(key) || { sum: [0, 0, 0], n: 0, r: rand(chunks.size + 1) };
    for (let a = 0; a < 3; a++) g.sum[a] += c[a] * s[3];
    g.n += s[3];
    chunks.set(key, g);
    home.set(prim, g);
  }
  return (prim) => {
    const g = home.get(prim);
    g.out ||= [...g.sum.map((v) => (v / g.n) * scale), g.r];
    return g.out;
  };
}
