// Battle effects. Each system bakes the whole battle into one instanced buffer and works out what is
// visible from the time uniform, so any moment can be drawn directly without simulating up to it.
import {
  AdditiveBlending,
  BufferAttribute,
  BufferGeometry,
  DoubleSide,
  DynamicDrawUsage,
  IcosahedronGeometry,
  InstancedBufferAttribute,
  InstancedBufferGeometry,
  InstancedMesh,
  Mesh,
  Points,
  ShaderMaterial,
  SphereGeometry,
} from "../../vendor/three.min.js";
import { clamp, hash } from "./timeline.js";

const NOISE = `
float h11(float p) { p = fract(p * .1031); p *= p + 33.33; p *= p + p; return fract(p); }
float h21(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
float n2(vec2 p) {
  vec2 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
  return mix(mix(h21(i), h21(i + vec2(1, 0)), f.x), mix(h21(i + vec2(0, 1)), h21(i + vec2(1, 1)), f.x), f.y);
}
float fbm2(vec2 p) { float a = 0.5, s = 0.0; for (int i = 0; i < 4; i++) { s += a * n2(p); p = p * 2.03 + 17.1; a *= 0.5; } return s; }
`;

function fxMaterial(uniforms, vertexShader, fragmentShader, extra = {}) {
  return new ShaderMaterial({
    uniforms,
    vertexShader,
    fragmentShader: NOISE + fragmentShader,
    transparent: true,
    depthWrite: false,
    blending: AdditiveBlending,
    side: DoubleSide,
    ...extra,
  });
}

// Premultiplied "over" blending instead of additive: custom, one, one minus source alpha.
const OVER = { blending: 5, blendSrc: 201, blendDst: 205 };

/** Instanced strip geometry: x in [-1, 1] across, y in [0, 1] along. */
function stripGeometry(segments) {
  const g = new InstancedBufferGeometry();
  const pos = [];
  const idx = [];
  for (let i = 0; i <= segments; i++) pos.push(-1, i / segments, 0, 1, i / segments, 0);
  for (let i = 0; i < segments; i++) {
    const a = i * 2;
    idx.push(a, a + 1, a + 2, a + 1, a + 3, a + 2);
  }
  g.setAttribute("position", new BufferAttribute(new Float32Array(pos), 3));
  g.setIndex(idx);
  return g;
}

function instanced(g, spec, rows) {
  g.instanceCount = rows.length;
  let o = 0;
  for (const [name, size] of spec) {
    const arr = new Float32Array(Math.max(1, rows.length) * size);
    rows.forEach((r, i) => {
      for (let k = 0; k < size; k++) arr[i * size + k] = r[o + k];
    });
    g.setAttribute(name, new InstancedBufferAttribute(arr, size));
    o += size;
  }
  return g;
}

function finish(g, mat, order) {
  const mesh = new Mesh(g, mat);
  mesh.frustumCulled = false;
  mesh.renderOrder = order;
  return mesh;
}

// ---- Beams -------------------------------------------------------------------------------------

const BEAM_STYLE = { beam: 0, gatling: 1, sapper: 2 };

/** rows: { from, to, fromEnd, toEnd, t0, dur, color, width, style }. Both ends follow their ships while it burns. */
export function makeBeams(beams, uniforms) {
  const rows = beams.map((b) => [
    ...b.from, ...b.to, ...b.fromEnd, ...b.toEnd, b.t0, b.dur, ...b.color, b.width, BEAM_STYLE[b.style] || 0, b.seed,
  ]);
  const g = instanced(
    stripGeometry(1),
    [["aFrom", 3], ["aTo", 3], ["aFromEnd", 3], ["aToEnd", 3], ["aTime", 2], ["aColor", 3], ["aMisc", 3]],
    rows
  );
  const mat = fxMaterial(
    uniforms,
    `uniform float uTime; uniform float uPx;
    attribute vec3 aFrom, aTo, aFromEnd, aToEnd, aColor, aMisc; attribute vec2 aTime;
    varying vec2 vUv; varying vec3 vCol; varying float vAge, vLen, vStyle, vSeed;
    void main() {
      float u = (uTime - aTime.x) / aTime.y;
      vAge = u; vCol = aColor; vStyle = aMisc.y; vSeed = aMisc.z;
      vec3 a = mix(aFrom, aFromEnd, u), b = mix(aTo, aToEnd, u);
      vLen = length(b - a);
      vUv = vec2(position.x, position.y);
      if (u < 0.0 || u > 1.0) { gl_Position = vec4(2.0, 2.0, 2.0, 1.0); return; }
      vec4 mv = viewMatrix * vec4(mix(a, b, position.y), 1.0);
      vec3 dir = mat3(viewMatrix) * normalize(b - a);
      vec3 side = normalize(cross(dir, normalize(-mv.xyz)));
      float w = max(aMisc.x * 3.2, -mv.z * uPx * 3.0);
      mv.xyz += side * position.x * w;
      gl_Position = projectionMatrix * mv;
    }`,
    `uniform float uTime;
    varying vec2 vUv; varying vec3 vCol; varying float vAge, vLen, vStyle, vSeed;
    void main() {
      float env = smoothstep(0.0, 0.06, vAge) * (1.0 - smoothstep(0.45, 1.0, vAge));
      float x = vUv.x;
      float along = vUv.y * vLen;
      if (vStyle > 1.5) x += sin(along * 0.9 - uTime * 40.0 + vSeed * 9.0) * 0.28;
      float r = abs(x);
      float core = smoothstep(0.17, 0.03, r);
      float halo = exp(-r * r * 9.0);
      float flow = 0.7 + 0.6 * n2(vec2(along * 0.6 - uTime * 60.0, x * 2.0 + vSeed * 50.0));
      float a = env;
      if (vStyle > 0.5 && vStyle < 1.5) a *= smoothstep(0.45, 0.62, fract(along * 0.07 - uTime * 9.0 + vSeed));
      vec3 c = vCol * halo * 0.75 * flow + mix(vCol, vec3(1.0), 0.25) * core * 2.4;
      c *= smoothstep(0.0, 0.015, vUv.y);
      gl_FragColor = vec4(c * a, 1.0);
    }`
  );
  return finish(g, mat, 4);
}

// ---- Torpedoes ---------------------------------------------------------------------------------

export function bezier(a, b, c, u, out = [0, 0, 0]) {
  const v = 1 - u;
  for (let i = 0; i < 3; i++) out[i] = v * v * a[i] + 2 * v * u * b[i] + u * u * c[i];
  return out;
}

const TORP_VERT = `
  uniform float uTime; uniform float uPx;
  attribute vec3 aP0, aP1, aP2, aColor; attribute vec4 aData; // t0, t1, size, missile
  varying vec2 vUv; varying vec3 vCol; varying float vFade, vMissile, vSeed;
  vec3 bez(float u) { float v = 1.0 - u; return v*v*aP0 + 2.0*v*u*aP1 + u*u*aP2; }
`;

/** Glowing warheads plus tapering trails that follow a curved path. */
export function makeTorpedoes(torps, uniforms) {
  const spec = [["aP0", 3], ["aP1", 3], ["aP2", 3], ["aColor", 3], ["aData", 4]];
  const rows = torps.map((s) => [...s.p0, ...s.p1, ...s.p2, ...s.color, s.t0, s.t1, s.size, s.missile ? 1 : 0]);
  const trail = finish(
    instanced(stripGeometry(20), spec, rows),
    fxMaterial(
      uniforms,
      `${TORP_VERT}
      void main() {
        float dur = aData.y - aData.x;
        float age = uTime - aData.x;
        float linger = 0.45 + aData.w * 0.5;
        vUv = position.xy; vCol = aColor; vMissile = aData.w; vSeed = fract(aData.x * 7.7);
        if (age < 0.0 || age > dur + linger) { gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vFade = 0.0; return; }
        float len = mix(0.22, 0.4, aData.w) / max(dur, 0.2);
        float head = age / dur;
        float u = clamp(head - (1.0 - position.y) * len, 0.0, 1.0);
        // Launch slowly, then accelerate.
        float eu = mix(u, u * u, 0.45);
        float eu2 = mix(min(u + 0.02, 1.02), (u + 0.02) * (u + 0.02), 0.45);
        vFade = 1.0 - smoothstep(dur, dur + linger, age);
        vec4 mv = viewMatrix * vec4(bez(eu), 1.0);
        vec3 dir = mat3(viewMatrix) * normalize(bez(eu2) - bez(eu) + 1e-4);
        vec3 side = normalize(cross(dir, normalize(-mv.xyz)));
        float spread = mix(1.0 - 0.0 * position.y, 1.7 - position.y, aData.w);
        mv.xyz += side * position.x * max(aData.z * 0.55 * spread, -mv.z * uPx * 1.4);
        gl_Position = projectionMatrix * mv;
      }`,
      `uniform float uTime;
      varying vec2 vUv; varying vec3 vCol; varying float vFade, vMissile, vSeed;
      void main() {
        float r = abs(vUv.x), y = vUv.y;
        float a = exp(-r * r * 6.0) * pow(y, 1.6);
        float smoke = 0.5 + 0.9 * n2(vec2(vUv.x * 2.0 + vSeed * 40.0, y * 9.0 - uTime * 4.0));
        vec3 hot = mix(vCol * vCol, vCol, y);
        gl_FragColor = vec4(hot * a * mix(1.5, smoke * 1.5, vMissile) * vFade, 1.0);
      }`
    ),
    3
  );
  const head = finish(
    instanced(stripGeometry(1), spec, rows),
    fxMaterial(
      uniforms,
      `${TORP_VERT}
      uniform float uAspect;
      void main() {
        float u = (uTime - aData.x) / (aData.y - aData.x);
        vUv = vec2(position.x, position.y * 2.0 - 1.0); vCol = aColor; vMissile = aData.w; vSeed = fract(aData.x * 7.7);
        vFade = 1.0;
        if (u < 0.0 || u > 1.0) { gl_Position = vec4(2.0, 2.0, 2.0, 1.0); return; }
        vec4 mv = viewMatrix * vec4(bez(mix(u, u * u, 0.45)), 1.0);
        mv.xy += vUv * max(aData.z * 2.1, -mv.z * uPx * 5.0);
        gl_Position = projectionMatrix * mv;
      }`,
      `uniform float uTime;
      varying vec2 vUv; varying vec3 vCol; varying float vFade, vMissile, vSeed;
      void main() {
        float r = length(vUv);
        float flick = 0.85 + 0.3 * h11(floor(uTime * 50.0) + vSeed * 100.0);
        float glow = exp(-r * r * 7.0) * 1.3 + smoothstep(0.24, 0.05, r) * 3.0;
        float star = (exp(-abs(vUv.x) * 26.0) * exp(-abs(vUv.y) * 4.0) + exp(-abs(vUv.y) * 26.0) * exp(-abs(vUv.x) * 4.0)) * 1.2;
        vec3 c = mix(vCol, vec3(1.0), smoothstep(0.2, 0.03, r) * 0.7) * (glow + star) * flick * smoothstep(1.0, 0.7, r);
        gl_FragColor = vec4(c, 1.0);
      }`
    ),
    5
  );
  return [trail, head];
}

// ---- Billboards: flashes, fireballs, shockwaves, warp streaks ------------------------------------

const KIND = { flash: 0, fireball: 1, ring: 2, warp: 3, smoke: 4 };

/** rows: { p, t0, dur, size, color, kind, dir }. A flash's `drift` is how far it moves while it lasts. */
export function makeBillboards(items, uniforms) {
  const rows = items.map((b) => [
    ...b.p, b.t0, b.dur, b.size, KIND[b.kind], ...b.color, b.seed ?? hash(b.t0 * 1000, b.size * 100), ...(b.kind === "flash" ? b.drift || [0, 0, 0] : b.dir || [0, 1, 0]),
  ]);
  const g = instanced(
    stripGeometry(1),
    [["aPos", 3], ["aData", 4], ["aColor", 4], ["aDir", 3]],
    rows
  );
  const vert = `uniform float uTime; uniform float uPx;
    attribute vec3 aPos, aDir; attribute vec4 aData, aColor;
    varying vec2 vUv; varying vec4 vCol; varying float vAge, vKind;
    void main() {
      float u = (uTime - aData.x) / aData.y;
      vUv = vec2(position.x, position.y * 2.0 - 1.0); vCol = aColor; vAge = u; vKind = aData.w;
      if (u < 0.0 || u > 1.0) { gl_Position = vec4(2.0, 2.0, 2.0, 1.0); return; }
      vec4 mv = viewMatrix * vec4(aPos + (vKind < 0.5 ? aDir * u : vec3(0.0)), 1.0);
      if (vKind > 1.5 && vKind < 2.5) { // shockwave: flat disc facing aDir
        vec3 n = normalize(aDir);
        vec3 s = normalize(cross(n, abs(n.y) > 0.9 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 1.0, 0.0)));
        vec3 t = cross(n, s);
        mv = viewMatrix * vec4(aPos + (s * vUv.x + t * vUv.y) * aData.z, 1.0);
      } else if (vKind > 2.5 && vKind < 3.5) { // warp streak along aDir
        vec3 dir = mat3(viewMatrix) * normalize(aDir);
        vec3 side = normalize(cross(dir, normalize(-mv.xyz)));
        mv.xyz += dir * vUv.y * aData.z * 9.0 + side * vUv.x * aData.z * 0.35;
      } else {
        // Flashes right by the lens fade out rather than whiting out the frame.
        if (vKind < 0.5) vCol.rgb *= smoothstep(4.0, 26.0, -mv.z);
        // Nudge towards the camera so the burst is not cut in half by the hull it covers.
        mv.xyz += normalize(-mv.xyz) * min(aData.z * 0.5, -mv.z * 0.5);
        mv.xy += vUv * max(aData.z, -mv.z * uPx * 4.0);
      }
      gl_Position = projectionMatrix * mv;
    }`;
  const frag = `uniform float uTime;
    varying vec2 vUv; varying vec4 vCol; varying float vAge, vKind;
    void main() {
      float r = length(vUv);
      vec3 c = vec3(0.0); float a = 1.0;
      if (vKind < 0.5) {
        float k = 1.0 - vAge;
        float ang = atan(vUv.y, vUv.x);
        float rays = pow(max(0.0, n2(vec2(ang * 4.0 + vCol.a * 40.0, 1.0))), 3.0) * exp(-r * 3.0) * 1.5;
        c = mix(vCol.rgb, vec3(1.0), k * 0.3) * (exp(-r * r * 11.0) * 0.9 + rays * 0.8) * k * k * k * smoothstep(1.0, 0.6, r);
      } else if (vKind < 1.5) {
        // Fireball: hot gas that expands, tears up and cools.
        float grow = 0.35 + 0.65 * (1.0 - exp(-vAge * 6.0));
        vec2 q = vUv / grow;
        float rr = length(q);
        float n = fbm2(q * 2.3 + vCol.a * 30.0 + vec2(0.0, -vAge * 1.3));
        float m = fbm2(q * 5.0 - vCol.a * 21.0 + n * 1.5);
        float body = smoothstep(1.0, 0.1, rr + (n - 0.5) * 1.1 + vAge * 0.45);
        float heat = clamp(body * (1.25 - vAge * 1.35) + (m - 0.5) * 0.7, 0.0, 1.0);
        vec3 ramp = mix(vec3(0.5, 0.05, 0.01), vec3(1.0, 0.36, 0.06), smoothstep(0.05, 0.45, heat));
        ramp = mix(ramp, vec3(1.0, 0.72, 0.34), smoothstep(0.55, 1.0, heat));
        c = ramp * heat * heat * body * 2.3 * (1.0 - smoothstep(0.55, 1.0, vAge)) * mix(vec3(1.0), vCol.rgb * 1.6, 0.25);
      } else if (vKind < 2.5) {
        float R = 1.0 - exp(-vAge * 3.2);
        float w = 0.008 + 0.035 * vAge;
        float ring = exp(-pow((r - R * 0.92) / w, 2.0));
        float wake = smoothstep(R, R * 0.4, r) * step(r, R) * 0.0 + smoothstep(R * 0.55, R * 0.92, r) * step(r, R * 0.92) * 0.16;
        c = vCol.rgb * (ring * 0.8 + wake * 0.3) * pow(1.0 - vAge, 1.6);
      } else if (vKind < 3.5) {
        float k = 1.0 - vAge;
        c = mix(vCol.rgb, vec3(1.0), 0.5) * exp(-vUv.x * vUv.x * 14.0) * exp(-abs(vUv.y) * 2.6) * k * k * 5.0 * smoothstep(1.0, 0.8, abs(vUv.y));
      } else {
        // Smoke: darkens what is behind it.
        float grow = 0.4 + 0.6 * (1.0 - exp(-vAge * 3.0));
        float n = fbm2(vUv * 2.6 + vCol.a * 60.0 + vec2(vAge * 0.4, 0.0));
        a = smoothstep(1.0, 0.0, r / grow + (n - 0.5) * 1.3) * smoothstep(0.0, 0.12, vAge) * (1.0 - smoothstep(0.35, 1.0, vAge)) * 0.6;
        c = mix(vec3(0.05, 0.05, 0.06), vec3(0.5, 0.17, 0.05), smoothstep(0.35, 0.0, vAge) * n) * a;
        gl_FragColor = vec4(c, a); return;
      }
      gl_FragColor = vec4(c, 1.0);
    }`;
  return finish(g, fxMaterial(uniforms, vert, frag), 6);
}

export function makeSmoke(items, uniforms) {
  const mesh = makeBillboards(items, uniforms);
  Object.assign(mesh.material, OVER);
  mesh.renderOrder = 2;
  return mesh;
}

// ---- Sparks ------------------------------------------------------------------------------------

/** bursts: { p, t0, count, speed, life, size, color, dir, focus } */
export function makeSparks(bursts, uniforms) {
  const total = bursts.reduce((m, b) => m + b.count, 0);
  const pos = new Float32Array(total * 3);
  const vel = new Float32Array(total * 3);
  const data = new Float32Array(total * 4);
  const col = new Float32Array(total * 3);
  let i = 0;
  bursts.forEach((b, bi) => {
    for (let k = 0; k < b.count; k++, i++) {
      const z = hash(k, bi, 1) * 2 - 1;
      const a = hash(k, bi, 2) * Math.PI * 2;
      const r = Math.sqrt(1 - z * z);
      const sp = b.speed * (0.15 + hash(k, bi, 3) ** 2 * 1.2);
      const d = [r * Math.cos(a), z, r * Math.sin(a)];
      for (let c = 0; c < 3; c++) {
        pos[i * 3 + c] = b.p[c] + d[c] * (b.radius || 0);
        vel[i * 3 + c] = (d[c] + (b.dir ? b.dir[c] * b.focus : 0)) * sp;
        col[i * 3 + c] = b.color[c];
      }
      data[i * 4] = b.t0;
      data[i * 4 + 1] = b.life * (0.35 + hash(k, bi, 4));
      data[i * 4 + 2] = b.size * (0.5 + hash(k, bi, 5));
      data[i * 4 + 3] = hash(k, bi, 6);
    }
  });
  const g = new BufferGeometry();
  g.setAttribute("position", new BufferAttribute(pos, 3));
  g.setAttribute("aVel", new BufferAttribute(vel, 3));
  g.setAttribute("aData", new BufferAttribute(data, 4));
  g.setAttribute("aColor", new BufferAttribute(col, 3));
  const mat = fxMaterial(
    uniforms,
    `uniform float uTime; uniform float uPx;
    attribute vec3 aVel, aColor; attribute vec4 aData;
    varying vec3 vCol; varying float vAge;
    void main() {
      float age = uTime - aData.x;
      vAge = age / aData.y;
      if (age < 0.0 || vAge > 1.0) { gl_Position = vec4(2.0, 2.0, 2.0, 1.0); gl_PointSize = 0.0; return; }
      vec3 p = position + aVel * (1.0 - exp(-age * 1.5)) / 1.5;
      vec4 mv = viewMatrix * vec4(p, 1.0);
      vCol = mix(mix(aColor, vec3(1.0), 0.6), aColor, smoothstep(0.0, 0.35, vAge));
      vCol *= (1.0 - vAge) * (0.6 + 0.8 * step(0.4, fract(aData.w * 17.0 + age * 9.0)));
      float px = aData.z / (-mv.z * uPx * 2.0);
      gl_PointSize = clamp(px, 1.5, 40.0);
      vCol *= clamp(px / 1.5, 0.25, 1.0);
      gl_Position = projectionMatrix * mv;
    }`,
    `varying vec3 vCol; varying float vAge;
    void main() {
      float r = length(gl_PointCoord - 0.5) * 2.0;
      gl_FragColor = vec4(vCol * (exp(-r * r * 4.0) * 2.0 + smoothstep(0.4, 0.1, r) * 2.0), 1.0);
    }`
  );
  const pts = new Points(g, mat);
  pts.frustumCulled = false;
  pts.renderOrder = 5;
  return pts;
}

// ---- Shields -----------------------------------------------------------------------------------

const CELLS = 6; // honeycomb cells along each edge of the icosahedron
const FINE = 2; // mesh triangles along each cell

/**
 * A sphere tiled with a true honeycomb. Every corner of the coarse triangles is the centre of a cell, so
 * the lattice has the same size everywhere, with no seam and no pinched poles.
 */
function honeycombSphere() {
  const base = new IcosahedronGeometry(1, 0).attributes.position.array;
  const n = CELLS * FINE;
  const pos = [];
  const bary = [];
  const ids = [];
  const cellId = (p) => hash(Math.round(p[0] * 500), Math.round(p[1] * 500), Math.round(p[2] * 500));
  for (let f = 0; f < base.length; f += 9) {
    const [A, B, C] = [0, 3, 6].map((o) => [base[f + o], base[f + o + 1], base[f + o + 2]]);
    const at = (i, j, m) => {
      const p = A.map((v, k) => v + ((B[k] - v) * i) / m + ((C[k] - v) * j) / m);
      const l = Math.hypot(...p);
      return p.map((v) => v / l);
    };
    for (let i = 0; i < n; i++) {
      for (let j = 0; j < n - i; j++) {
        const tris = [[[i, j], [i + 1, j], [i, j + 1]]];
        if (i + j < n - 1) tris.push([[i + 1, j], [i + 1, j + 1], [i, j + 1]]);
        for (const tri of tris) {
          // The coarse triangle around this one, and where each corner lies within it.
          const mid = [0, 1].map((k) => tri.reduce((m, p) => m + p[k], 0) / 3 / FINE);
          const [I, J] = mid.map(Math.floor);
          const down = mid[0] - I + mid[1] - J > 1;
          const corners = down ? [[I + 1, J + 1], [I, J + 1], [I + 1, J]] : [[I, J], [I + 1, J], [I, J + 1]];
          const id = corners.map((c) => cellId(at(c[0], c[1], CELLS)));
          for (const [a, b] of tri) {
            const [u, v] = down ? [I + 1 - a / FINE, J + 1 - b / FINE] : [a / FINE - I, b / FINE - J];
            pos.push(...at(a, b, n));
            bary.push(1 - u - v, u, v);
            ids.push(...id);
          }
        }
      }
    }
  }
  const g = new BufferGeometry();
  g.setAttribute("position", new BufferAttribute(new Float32Array(pos), 3));
  g.setAttribute("aBary", new BufferAttribute(new Float32Array(bary), 3));
  g.setAttribute("aCell", new BufferAttribute(new Float32Array(ids), 3));
  return g;
}

/** Places a point of a shield bubble: returns it in view space, with its direction from the centre in o. */
const BUBBLE = `
    vec4 bubble(float grow, out vec3 o) {
      mat4 mvm = viewMatrix * modelMatrix * instanceMatrix;
      vec4 mid = mvm * vec4(0.0, 0.0, 0.0, 1.0);
      o = mat3(mvm) * position * grow;
      vec4 mv = vec4(mid.xyz + o, 1.0);
      // A wide lens stretches spheres into eggs towards the edge of the frame. Widen them to match.
      float away = length(mid.xy);
      if (mid.z < -0.1 && away > 1e-3) {
        vec2 r = mid.xy / away;
        vec2 across = o.xy - r * dot(o.xy, r);
        mv.xy += across * (min(length(mid.xyz) / -mid.z, 1.45) - 1.0);
      }
      return mv;
    }`;

/** Shields at rest: only a faint rim shows, so a plain sphere does. aStrength = shields left, 0 to 1. */
export function makeIdleShields(count, uniforms) {
  const g = new SphereGeometry(1, 36, 18);
  const strength = new InstancedBufferAttribute(new Float32Array(count), 1).setUsage(DynamicDrawUsage);
  g.setAttribute("aStrength", strength);
  const mat = fxMaterial(
    uniforms,
    `${BUBBLE}
    attribute float aStrength; varying vec3 vN, vView; varying float vStrength, vNear;
    void main() {
      vec3 o; vec4 mv = bubble(1.0, o);
      vN = normalize(o); vView = normalize(-mv.xyz); vStrength = aStrength;
      vNear = smoothstep(6.0, 60.0, -mv.z);
      gl_Position = projectionMatrix * mv;
    }`,
    `varying vec3 vN, vView; varying float vStrength, vNear;
    void main() {
      float rim = pow(1.0 - abs(dot(normalize(vN), normalize(vView))), 2.5);
      float a = (1.0 - exp(-rim * vStrength * 0.055)) * 0.85 * mix(0.15, 1.0, vNear);
      gl_FragColor = vec4(vec3(0.16, 0.5, 1.0) * a * 1.15, a * 0.8);
    }`,
    OVER
  );
  const mesh = new InstancedMesh(g, mat, count);
  mesh.frustumCulled = false;
  mesh.renderOrder = 3.8; // under the flashes and beams, which would otherwise sort by chance
  mesh.userData = { strength };
  return mesh;
}

/** Shields being hit or failing. aHitA/aHitB = direction and age of the last two impacts; aLook = strength, collapse age. */
export function makeShields(count, uniforms) {
  const g = honeycombSphere();
  const dynamic = (n) => new InstancedBufferAttribute(new Float32Array(count * n), n).setUsage(DynamicDrawUsage);
  const hits = [dynamic(4), dynamic(4)];
  const look = dynamic(2);
  g.setAttribute("aHitA", hits[0]);
  g.setAttribute("aHitB", hits[1]);
  g.setAttribute("aLook", look);
  const mat = fxMaterial(
    uniforms,
    `${BUBBLE}
    attribute vec4 aHitA, aHitB; attribute vec2 aLook; attribute vec3 aBary, aCell;
    varying vec3 vN, vP, vView, vBary; flat varying vec3 vCell; varying vec4 vHitA, vHitB; varying vec2 vLook; varying float vNear;
    void main() {
      vP = position; vHitA = aHitA; vHitB = aHitB; vLook = aLook; vBary = aBary; vCell = aCell;
      vec3 o; vec4 mv = bubble(1.0 + (aLook.y >= 0.0 ? aLook.y * 0.35 : 0.0), o);
      vN = normalize(o); vView = normalize(-mv.xyz);
      vNear = smoothstep(6.0, 60.0, -mv.z); // a bubble right by the lens must not white out the frame
      gl_Position = projectionMatrix * mv;
    }`,
    `varying vec3 vN, vP, vView, vBary; flat varying vec3 vCell; varying vec4 vHitA, vHitB; varying vec2 vLook; varying float vNear;
    float impact(vec4 hit, vec3 q, float cells) {
      if (hit.w < 0.0 || hit.w >= 1.0) return 0.0;
      float d = acos(clamp(dot(q, normalize(hit.xyz)), -1.0, 1.0));
      float k = 1.0 - hit.w;
      float splash = exp(-d * d * 3.2) * k * k;
      float ripple = exp(-pow((d - hit.w * 2.6) * 6.0, 2.0)) * k;
      return splash * (0.35 + 2.4 * cells) + ripple * (0.22 + 1.1 * cells);
    }
    void main() {
      float rim = pow(1.0 - abs(dot(normalize(vN), normalize(vView))), 2.5);
      float px = fwidth(vBary.x) + fwidth(vBary.y);
      vec3 q = normalize(vP);
      // Cell walls run where the two nearest cell centres are equally far.
      float hi = max(vBary.x, max(vBary.y, vBary.z));
      float lo = min(vBary.x, min(vBary.y, vBary.z));
      float wall = hi - (1.0 - hi - lo);
      float cells = mix(1.0 - smoothstep(0.05, 0.13 + px, wall), 0.16, smoothstep(0.25, 0.8, px));
      float id = hi == vBary.x ? vCell.x : hi == vBary.y ? vCell.y : vCell.z;
      float recent = max(vHitA.w >= 0.0 ? 1.0 - vHitA.w : 0.0, vHitB.w >= 0.0 ? 1.0 - vHitB.w : 0.0);
      float e = max(impact(vHitA, q, cells), impact(vHitB, q, cells)) + rim * recent * 0.55 + rim * vLook.x * 0.05;
      if (vLook.y >= 0.0 && vLook.y < 1.0) {
        // Collapse: the lattice flares, then breaks up cell by cell.
        float gone = smoothstep(id, id + 0.15, vLook.y * 1.3);
        e += (cells * 2.0 + rim * 1.5 + 0.12) * (1.0 - gone) * (1.0 - vLook.y);
      }
      // Coverage levels off, so overlapping bubbles and massed hits stay blue instead of adding up to white.
      float a = (1.0 - exp(-e * 1.1)) * 0.85 * mix(0.15, 1.0, vNear);
      vec3 c = mix(vec3(0.16, 0.5, 1.0), vec3(0.6, 0.88, 1.0), smoothstep(0.35, 0.85, a));
      gl_FragColor = vec4(c * a * 1.15, a * 0.8);
    }`,
    OVER
  );
  const mesh = new InstancedMesh(g, mat, count);
  mesh.frustumCulled = false;
  mesh.renderOrder = 3.9;
  mesh.userData = { hits, look };
  return mesh;
}

// ---- Engine exhaust ----------------------------------------------------------------------------

/** Exhaust plumes for one stack, sharing its ships' instance matrices. */
export function makeExhaust(nozzles, count, color, uniforms) {
  const pos = [];
  const uv = [];
  const sides = 10;
  for (const [x, y, z, r] of nozzles) {
    for (let k = 0; k < sides; k++) {
      const p = (i, end) => {
        const a = (i / sides) * Math.PI * 2;
        const rr = end ? r * 0.1 : r * 0.85;
        return [x + Math.cos(a) * rr, y + Math.sin(a) * rr, z - (end ? r * 6.5 : 0)];
      };
      const [a, b, c, d] = [p(k, 0), p(k + 1, 0), p(k + 1, 1), p(k, 1)];
      pos.push(...a, ...b, ...c, ...a, ...c, ...d);
      uv.push(0, z, 0, z, 1, z, 0, z, 1, z, 1, z);
    }
  }
  const g = new BufferGeometry();
  g.setAttribute("position", new BufferAttribute(new Float32Array(pos), 3));
  g.setAttribute("aU", new BufferAttribute(new Float32Array(uv), 2));
  const thrust = new InstancedBufferAttribute(new Float32Array(count), 1).setUsage(DynamicDrawUsage);
  g.setAttribute("aThrust", thrust);
  const mat = fxMaterial(
    { ...uniforms, uColor: { value: color } },
    `attribute vec2 aU; attribute float aThrust; varying float vU, vT;
    void main() {
      vU = aU.x; vT = aThrust;
      vec3 p = position; p.z = mix(aU.y, p.z, clamp(aThrust, 0.0, 3.0));
      gl_Position = projectionMatrix * viewMatrix * modelMatrix * instanceMatrix * vec4(p, 1.0);
    }`,
    `uniform float uTime; uniform vec3 uColor; varying float vU, vT;
    void main() {
      float f = pow(1.0 - vU, 2.2) * (0.85 + 0.15 * sin(uTime * 70.0 + vU * 20.0));
      vec3 c = mix(uColor, vec3(0.75, 0.9, 1.0), 0.4 * (1.0 - vU));
      gl_FragColor = vec4(c * f * 0.8 * clamp(vT * 1.2, 0.0, 1.4), 1.0);
    }`
  );
  const mesh = new InstancedMesh(g, mat, count);
  mesh.frustumCulled = false;
  mesh.renderOrder = 3;
  mesh.userData.thrust = thrust;
  return mesh;
}

export const lum = (c) => clamp(c[0] * 0.3 + c[1] * 0.6 + c[2] * 0.1, 0, 1);
