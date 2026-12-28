// The 10x10 combat board drawn beneath the fight: numbered squares, the square each stack really
// occupies, this round's moves, who is firing at whom, and weapon reach.
//
// Reach is a square, not a circle: the game counts a diagonal step as one, so a range-3 weapon covers
// every square up to three columns and three rows away.
import {
  BoxGeometry, CanvasTexture, Color, DynamicDrawUsage, Group, InstancedBufferAttribute, InstancedBufferGeometry,
  LinearFilter, Mesh, PlaneGeometry, ShaderMaterial, Vector2,
} from "../../vendor/three.min.js";
import { boardPos, CELL, clamp, gridToWorld, stackPose, stackState } from "./timeline.js";

export const BOARD_Y = -14;
const EDGE = CELL * 5;
const MARGIN = 1; // squares of space around the board for the numbers

const glsl = (v) => Number(v).toFixed(3);

function numberTexture() {
  const px = 96;
  const n = 10 + MARGIN * 2;
  const c = document.createElement("canvas");
  c.width = c.height = px * n;
  const g = c.getContext("2d");
  g.font = `600 ${px * 0.42}px Inter, system-ui, sans-serif`;
  g.textAlign = "center";
  g.textBaseline = "middle";
  g.fillStyle = "#fff";
  for (let i = 0; i < 10; i++) {
    const at = (i + MARGIN + 0.5) * px;
    for (const edge of [0.5, n - 0.5]) {
      g.fillText(String(i), at, edge * px);
      g.fillText(String(i), edge * px, at);
    }
  }
  const tex = new CanvasTexture(c);
  tex.minFilter = LinearFilter;
  tex.generateMipmaps = false;
  return tex;
}

function instanced(base, count, attrs, vertexShader, fragmentShader, uniforms) {
  const g = new InstancedBufferGeometry();
  g.index = base.index;
  g.setAttribute("position", base.attributes.position);
  g.setAttribute("uv", base.attributes.uv);
  const data = {};
  for (const [name, size] of Object.entries(attrs)) {
    data[name] = new InstancedBufferAttribute(new Float32Array(count * size), size).setUsage(DynamicDrawUsage);
    g.setAttribute(name, data[name]);
  }
  const mesh = new Mesh(g, new ShaderMaterial({ uniforms, vertexShader, fragmentShader, transparent: true, depthWrite: false }));
  mesh.frustumCulled = false;
  mesh.userData = { data, count, n: 0 };
  return mesh;
}

const begin = (mesh) => (mesh.userData.n = 0);
function add(mesh, values) {
  const { data, count, n } = mesh.userData;
  if (n >= count) return;
  for (const [name, v] of Object.entries(values)) data[name].array.set(v, n * data[name].itemSize);
  mesh.userData.n += 1;
}
function finish(mesh) {
  mesh.geometry.instanceCount = mesh.userData.n;
  mesh.visible = mesh.userData.n > 0;
  for (const a of Object.values(mesh.userData.data)) a.needsUpdate = true;
}

export class Board {
  constructor(tl, info, colorOf, uniforms) {
    this.tl = tl;
    this.info = info;
    this.colors = tl.stacks.map((s) => new Color(colorOf(s.empire)).toArray());
    this.group = new Group();
    this.level = { value: 0 };
    this.up = { value: new Vector2(0, 1) };

    const size = CELL * (10 + MARGIN * 2);
    const flat = new PlaneGeometry(size, size).rotateX(-Math.PI / 2);
    this.grid = new Mesh(
      flat,
      new ShaderMaterial({
        transparent: true,
        depthWrite: false,
        uniforms: { uLevel: this.level, uNum: { value: numberTexture() }, uUp: this.up },
        vertexShader: `varying vec2 vP, vUv; void main() { vP = position.xz; vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`,
        fragmentShader: `uniform float uLevel; uniform vec2 uUp; uniform sampler2D uNum; varying vec2 vP, vUv;
          void main() {
            vec2 g = vP / ${glsl(CELL)} + 5.0;
            vec2 fw = fwidth(g);
            vec2 d = abs(fract(g + 0.5) - 0.5);
            float inside = step(-0.01, min(g.x, g.y)) * step(max(g.x, g.y), 10.01);
            float line = max(1.0 - smoothstep(0.004, 0.004 + fw.x * 1.4, d.x), 1.0 - smoothstep(0.004, 0.004 + fw.y * 1.4, d.y)) * inside;
            vec2 e = min(abs(g), abs(g - 10.0));
            float rim = (1.0 - smoothstep(0.0, 0.03 + fw.x, min(e.x, e.y))) * inside;
            vec2 f = fract(vUv * ${glsl(10 + MARGIN * 2)}) - 0.5; // each number turns to face the camera
            float num = texture2D(uNum, (floor(vUv * ${glsl(10 + MARGIN * 2)}) + vec2(dot(f, vec2(uUp.y, -uUp.x)), dot(f, uUp)) + 0.5) / ${glsl(10 + MARGIN * 2)}).a;
            vec3 c = vec3(0.24, 0.55, 0.85) * line * 0.55 + vec3(0.4, 0.75, 1.0) * rim * 0.6 + vec3(0.6, 0.8, 1.0) * num * 0.8;
            float a = max(max(line * 0.5, rim * 0.8), num * 0.85);
            // A dark sheet under the lines keeps the board readable over a bright planet.
            float sheet = 0.6 * inside * uLevel;
            gl_FragColor = vec4(c / max(a + sheet, 0.001), clamp((a + sheet) * uLevel, 0.0, 1.0));
          }`,
      })
    );
    this.grid.renderOrder = -3;
    this.grid.onBeforeRender = (_r, _s, camera) => {
      const e = camera.matrixWorld.elements;
      const [x, z] = [-e[8], -e[10]];
      if (Math.abs(x) > Math.abs(z)) this.up.value.set(Math.sign(x), 0);
      else this.up.value.set(0, z > 0 ? -1 : 1);
      this.grid.material.uniformsNeedUpdate = true;
    };

    const n = tl.stacks.length;
    const quad = new PlaneGeometry(2, 2).rotateX(-Math.PI / 2);
    // Weapon reach and occupied squares.
    this.zones = instanced(
      quad, n * 3 + 100 * tl.empires.length, { aRect: 4, aColor: 3, aStyle: 2, aSides: 4 },
      `attribute vec4 aRect, aSides; attribute vec3 aColor; attribute vec2 aStyle;
       varying vec2 vP, vL; varying vec3 vC; varying vec2 vS; varying vec2 vHalf; varying vec4 vSides;
       void main() {
         vec2 p = aRect.xy + position.xz * aRect.zw;
         vP = p; vL = position.xz * aRect.zw; vHalf = aRect.zw; vC = aColor; vS = aStyle; vSides = aSides;
         gl_Position = projectionMatrix * modelViewMatrix * vec4(p.x, 0.0, p.y, 1.0);
       }`,
      `uniform float uTime; varying vec2 vP, vL; varying vec3 vC; varying vec2 vS; varying vec2 vHalf; varying vec4 vSides;
       void main() {
         if (max(abs(vP.x), abs(vP.y)) > ${glsl(EDGE)}) discard;
         vec2 e = vHalf - abs(vL);
         float d = min(e.x, e.y);
         float w = max(fwidth(vP.x) + fwidth(vP.y), 0.02);
         float a;
         if (vS.y < 0.5) { // occupied square
           a = 0.3 + 0.7 * (1.0 - smoothstep(0.5, 0.5 + w, d));
         } else if (vS.y > 2.5) { // part of an empire's combined reach: outlined only at its outer edge
           vec4 gap = vec4(vHalf.x + vL.x, vHalf.x - vL.x, vHalf.y + vL.y, vHalf.y - vL.y);
           vec4 near = (1.0 - smoothstep(0.45, 0.45 + w, gap)) * vSides;
           vec4 soft = exp(-gap * 0.4) * vSides;
           a = 0.13 + max(max(near.x, near.y), max(near.z, near.w)) + 0.2 * max(max(soft.x, soft.y), max(soft.z, soft.w));
         } else {
           float border = 1.0 - smoothstep(0.35, 0.35 + w, d);
           float along = e.x < e.y ? vL.y : vL.x;
           if (vS.y > 1.5) border *= smoothstep(0.42, 0.5, abs(fract(along / 5.0) - 0.5) + 0.2); // torpedoes: dashed
           float hatch = smoothstep(0.42, 0.5, abs(fract((vP.x + vP.y) / 5.0) - 0.5));
           a = border + (0.09 + 0.1 * hatch * step(vS.y, 1.5)) + 0.22 * exp(-d * 0.35);
         }
         gl_FragColor = vec4(vC * 1.1, clamp(a * vS.x, 0.0, 1.0));
       }`,
      uniforms
    );
    this.zones.renderOrder = -2;
    // Move trails and firing lines.
    this.strips = instanced(
      quad, 160, { aLine: 4, aColor: 3, aStyle: 3 },
      `attribute vec4 aLine; attribute vec3 aColor; attribute vec3 aStyle; varying vec2 vU; varying vec3 vC, vS;
       void main() {
         vec2 d = aLine.zw - aLine.xy; float L = max(length(d), 0.001); d /= L;
         vec2 p = aLine.xy + d * (position.x * 0.5 + 0.5) * L + vec2(-d.y, d.x) * position.z * aStyle.y;
         vU = vec2((position.x * 0.5 + 0.5) * L, position.z); vC = aColor; vS = aStyle;
         gl_Position = projectionMatrix * modelViewMatrix * vec4(p.x, 0.05, p.y, 1.0);
       }`,
      `uniform float uTime; varying vec2 vU; varying vec3 vC, vS;
       void main() {
         float dash = vS.z > 0.0 ? smoothstep(0.3, 0.4, abs(fract(vU.x / 4.0 - uTime * vS.z) - 0.5) + 0.1) : 1.0;
         gl_FragColor = vec4(vC * 1.3, vS.x * dash * (1.0 - smoothstep(0.7, 1.0, abs(vU.y))));
       }`,
      uniforms
    );
    this.strips.renderOrder = -1;
    // Plumb lines from each stack down to its square.
    this.stalks = instanced(
      new BoxGeometry(0.1, 1, 0.1).translate(0, 0.5, 0), n, { aFoot: 4, aColor: 3, aTop: 3 },
      `attribute vec4 aFoot; attribute vec3 aColor, aTop; varying float vH, vA; varying vec3 vC;
       void main() {
         vH = position.y; vA = aFoot.w; vC = aColor;
         vec3 p = mix(vec3(aFoot.x, 0.0, aFoot.z), aTop, position.y) + vec3(position.x, 0.0, position.z) * aFoot.y;
         gl_Position = projectionMatrix * modelViewMatrix * vec4(p, 1.0);
       }`,
      `varying float vH, vA; varying vec3 vC; void main() { gl_FragColor = vec4(vC * 1.2, vA * (0.85 - 0.5 * vH)); }`,
      uniforms
    );
    this.group.add(this.grid, this.zones, this.strips, this.stalks);
    this.group.position.y = BOARD_Y;
  }

  /**
   * level: how strongly the board shows (0 hides it).
   * reach: stack index -> strength of its own weapon-range square.
   * zones: strength of each empire's combined reach.
   */
  update(t, { level, reach, zones, selected }) {
    this.group.visible = level > 0.01;
    this.level.value = level;
    if (!this.group.visible) return;
    const { tl } = this;
    for (const m of [this.zones, this.strips, this.stalks]) begin(m);
    if (zones > 0.01) this.drawEmpireReach(t, zones * level);
    const world = (p) => [(p.x - 4.5) * CELL, (p.y - 4.5) * CELL];

    tl.stacks.forEach((s, i) => {
      const st = stackState(s, t);
      if (!st.onField || t < s.warpIn) return;
      const color = this.colors[i];
      const p = boardPos(s, t);
      const [x, z] = world(p);
      const r = this.info[i].ranges;
      const k = reach(i) * level;
      if (k > 0.01 && r.hasWeapons) {
        const zone = (range, kind) => add(this.zones, { aRect: [x, z, (range + 0.5) * CELL - 0.3, (range + 0.5) * CELL - 0.3], aColor: color, aStyle: [k * 0.75, kind] });
        if (r.hasTorp) zone(r.torpRange, 2);
        if (r.hasBeam) zone(r.beamRange, 1);
      }
      // The square it stands in, snapped the way the rules see it.
      const cell = gridToWorld(clamp(Math.round(p.x), 0, 9), clamp(Math.round(p.y), 0, 9));
      add(this.zones, { aRect: [cell.x, cell.z, CELL / 2 - 0.8, CELL / 2 - 0.8], aColor: color, aStyle: [level * (selected === i ? 0.95 : 0.55), 0] });
      const o = stackPose(tl, s, t);
      add(this.stalks, { aFoot: [x, 1 + level, z, level * 0.9], aColor: color, aTop: [o.x, o.y - BOARD_Y, o.z] });

      // This round's path, revealed as the stack flies it.
      const seg = [...s.segs].reverse().find((g) => g.t0 <= t);
      const age = seg ? t - seg.t1 : 9;
      if (seg && age < 2.5) {
        const u = clamp((t - seg.t0) / (seg.t1 - seg.t0), 0, 1) * (seg.pts.length - 1);
        const fade = level * 0.8 * (1 - clamp(age / 2.5, 0, 1));
        for (let j = 0; j < seg.pts.length - 1 && j < u; j++) {
          const [a, b] = [seg.pts[j], seg.pts[j + 1]];
          const f = Math.min(1, u - j);
          add(this.strips, { aLine: [a.x, a.z, a.x + (b.x - a.x) * f, a.z + (b.z - a.z) * f], aColor: color, aStyle: [fade, 0.7, 0] });
        }
      }
    });
    for (const f of tl.fires) {
      if (t < f.launch - 0.15 || t > f.end + 0.4) continue;
      const [a, b] = [f.a, f.b].map((i) => world(boardPos(tl.stacks[i], t)));
      add(this.strips, { aLine: [...a, ...b], aColor: this.colors[f.a], aStyle: [level, 0.55, 2.2] });
    }
    for (const m of [this.zones, this.strips, this.stalks]) finish(m);
  }

  /** Every square each empire can hit right now. */
  drawEmpireReach(t, strength) {
    const { tl } = this;
    for (const e of tl.empires) {
      const mask = new Uint8Array(100);
      let color = null;
      tl.stacks.forEach((s, i) => {
        const r = this.info[i].ranges;
        if (s.empire !== e || !r.hasWeapons || t < s.warpIn || !stackState(s, t).onField) return;
        color = this.colors[i];
        const p = boardPos(s, t);
        const [cx, cy] = [Math.round(p.x), Math.round(p.y)];
        for (let y = Math.max(0, cy - r.maxRange); y <= Math.min(9, cy + r.maxRange); y++) {
          for (let x = Math.max(0, cx - r.maxRange); x <= Math.min(9, cx + r.maxRange); x++) mask[y * 10 + x] = 1;
        }
      });
      if (!color) continue;
      const out = (x, y) => (x < 0 || y < 0 || x > 9 || y > 9 || !mask[y * 10 + x] ? 1 : 0);
      for (let k = 0; k < 100; k++) {
        if (!mask[k]) continue;
        const [x, y] = [k % 10, Math.floor(k / 10)];
        const w = gridToWorld(x, y);
        add(this.zones, { aRect: [w.x, w.z, CELL / 2, CELL / 2], aColor: color, aStyle: [strength, 3], aSides: [out(x - 1, y), out(x + 1, y), out(x, y - 1), out(x, y + 1)] });
      }
    }
  }

  dispose() {
    this.grid.material.uniforms.uNum.value.dispose();
  }
}
