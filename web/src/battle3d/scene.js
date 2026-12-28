// Assembles one battle: ships, effects, lights, environment, camera and post-processing.
import {
  ACESFilmicToneMapping, Color, EffectComposer, Group, HalfFloatType,
  Matrix4, OrbitControls, OutputPass, PCFShadowMap, PerspectiveCamera, PointLight,
  Quaternion, RenderPass, Scene, ShaderPass, UnrealBloomPass, Vector2, Vector3, Vector4, WebGLRenderer, WebGLRenderTarget,
} from "../../vendor/three.min.js";
import { empireColor } from "../starmap.js";
import { Board, BOARD_Y } from "./board.js";
import { boardPose, buildDirector, usedBoard } from "./director.js";
import { buildEnvironment, SUN_DIR } from "./environment.js";
import { bezier, makeBeams, makeBillboards, makeExhaust, makeShields, makeSmoke, makeSparks, makeTorpedoes } from "./fx.js";
import { buildShip, makeHullMaterial, makeHullMesh, makeHullShadowMaterial } from "./ships.js";
import { boardPos, clamp, gridToWorld, hash, shipPose, smooth, stackPose, stackState, targetOf, worldToGrid } from "./timeline.js";

export const QUALITY = {
  high: { sky: 1024, planet: 2048, dpr: 2, samples: 4, sparks: 1, shadow: 2048 },
  medium: { sky: 768, planet: 1024, dpr: 1.5, samples: 2, sparks: 0.7, shadow: 1024 },
  low: { sky: 384, planet: 768, dpr: 1, samples: 0, sparks: 0.45, shadow: 0 },
};

/**
 * How a battle is shown. Cinematic is pure film. Balanced cuts to the board for each round's movement and
 * keeps it faintly underneath the close-ups. Tactical holds on the whole board.
 */
export const VIEWS = ["cinematic", "balanced", "tactical"];

export const colorOf = (empire) => empireColor(empire, "classic");

const GradeShader = {
  uniforms: {
    tDiffuse: { value: null }, uTime: { value: 0 }, uAspect: { value: 1.6 }, uFocus: { value: 0 },
    uWaves: { value: [0, 1, 2, 3].map(() => new Vector4(0, 0, 0, 0)) },
  },
  vertexShader: `varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`,
  fragmentShader: `
    uniform sampler2D tDiffuse; uniform float uTime, uAspect, uFocus; uniform vec4 uWaves[4]; varying vec2 vUv;
    float h(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
    void main() {
      vec2 uv = vUv;
      for (int i = 0; i < 4; i++) { // refraction from blast waves
        vec4 w = uWaves[i];
        if (w.w <= 0.0) continue;
        vec2 d = (vUv - w.xy) * vec2(uAspect, 1.0);
        float r = length(d), band = (r - w.z) / (0.02 + w.z * 0.22);
        uv -= normalize(d + 1e-5) * vec2(1.0 / uAspect, 1.0) * exp(-band * band) * w.w * 0.035;
      }
      vec2 c = uv - 0.5;
      float r2 = dot(c, c);
      vec2 ca = c * r2 * (0.006 + 0.012 * uFocus);
      vec3 col = vec3(texture2D(tDiffuse, uv + ca).r, texture2D(tDiffuse, uv).g, texture2D(tDiffuse, uv - ca).b);
      col *= 1.0 - smoothstep(0.16, 0.62, r2) * (0.55 + 0.3 * uFocus);
      col = mix(col, col * vec3(0.95, 1.0, 1.07), 0.6);
      col += (h(vUv * 917.0 + fract(uTime) * 61.0) - 0.5) * 0.012;
      gl_FragColor = vec4(max(col, 0.0), 1.0);
    }`,
};

// Caps stacked additive glow while keeping its hue, so big blasts stay orange instead of clipping white.
const LimitShader = {
  uniforms: { tDiffuse: { value: null } },
  vertexShader: GradeShader.vertexShader,
  fragmentShader: `uniform sampler2D tDiffuse; varying vec2 vUv;
    void main() {
      vec3 c = texture2D(tDiffuse, vUv).rgb;
      float m = max(c.r, max(c.g, c.b));
      if (m > 1.0) c *= (1.0 + 1.1 * (1.0 - exp(-(m - 1.0) * 0.45))) / m;
      gl_FragColor = vec4(c, 1.0);
    }`,
};

export class BattleScene {
  constructor(canvas, { quality = "high", reducedMotion = false } = {}) {
    this.q = QUALITY[quality] || QUALITY.high;
    this.reducedMotion = reducedMotion;
    this.renderer = new WebGLRenderer({ canvas, antialias: false, powerPreference: "high-performance" });
    this.renderer.toneMapping = ACESFilmicToneMapping;
    this.renderer.toneMappingExposure = 1.05;
    this.scene = new Scene();
    this.camera = new PerspectiveCamera(42, 1.6, 0.3, 6000);
    this.uniforms = { uTime: { value: 0 }, uPx: { value: 0.001 } };
    this.controls = new OrbitControls(this.camera, canvas);
    this.controls.enableDamping = true;
    this.controls.minDistance = 4;
    this.controls.maxDistance = 420;
    this.free = false;
    this.view = "balanced";
    this.selected = null;
    // Taking hold of the scene pivots around whatever the shot was looking at.
    let held = false;
    this.controls.addEventListener("start", () => {
      held = true;
      if (!this.free) this.controls.target.copy(this.look);
    });
    this.controls.addEventListener("end", () => (held = false));
    this.controls.addEventListener("change", () => held && this.setFree(true));
    this.look = new Vector3();

    const target = new WebGLRenderTarget(8, 8, { type: HalfFloatType, samples: this.q.samples });
    this.composer = new EffectComposer(this.renderer, target);
    this.composer.addPass(new RenderPass(this.scene, this.camera));
    this.composer.addPass(new ShaderPass(LimitShader));
    this.bloom = new UnrealBloomPass(new Vector2(8, 8), 0.5, 0.45, 1.0);
    this.composer.addPass(this.bloom);
    this.grade = new ShaderPass(GradeShader);
    this.composer.addPass(this.grade);
    this.composer.addPass(new OutputPass());

    this.hullMaterial = makeHullMaterial();
    if (this.q.shadow) {
      this.renderer.shadowMap.enabled = true;
      this.renderer.shadowMap.type = PCFShadowMap;
      this.shadowMaterial = makeHullShadowMaterial();
    }
    this.lights = [0, 1, 2].map(() => {
      const l = new PointLight(0xffffff, 0, 90, 1.6);
      this.scene.add(l);
      return l;
    });
    this.pixelScale = 1;
    this.lens = { aspect: 1.6 };
    this.plans = {};
    this.root = null;
  }

  setFree(on) {
    if (on === this.free) return;
    this.free = on;
    this.onFreeChange?.(on);
  }

  setView(view) {
    this.view = view;
    this.setFree(false);
  }

  /** The camera plan for the current view. Planning takes a moment, so each is made once, when needed. */
  get director() {
    const board = this.view !== "cinematic";
    const key = board ? "board" : "film";
    this.plans[key] ||= buildDirector(this.tl, this.info, { reducedMotion: this.reducedMotion, board, lens: this.lens });
    return this.plans[key];
  }

  resize() {
    const el = this.renderer.domElement;
    const w = Math.max(1, el.clientWidth);
    const h = Math.max(1, el.clientHeight);
    const dpr = Math.min(this.q.dpr, window.devicePixelRatio || 1) * this.pixelScale;
    this.renderer.setPixelRatio(dpr);
    this.renderer.setSize(w, h, false);
    this.composer.setPixelRatio(dpr);
    this.composer.setSize(w, h);
    this.bloom.setSize((w * dpr) / 2, (h * dpr) / 2);
    this.camera.aspect = w / h;
    // How much of each edge the panels cover, for framing the board (see battle3d.css).
    const phone = w <= 720;
    Object.assign(this.lens, { aspect: w / h, left: phone ? 0 : 262 / w, top: (phone ? 236 : 62) / h, bottom: (phone ? 216 : 150) / h, lift: 0.11 });
    // Raise the picture slightly so subjects clear the control deck.
    this.camera.setViewOffset(w, h, 0, Math.round(h * 0.055), w, h);
    this.camera.updateProjectionMatrix();
    this.width = w;
    this.height = h;
    this.pixelHeight = h * dpr;
  }

  load(tl, catalog) {
    this.unload();
    this.tl = tl;
    this.root = new Group();
    this.scene.add(this.root);
    this.env = buildEnvironment(this.renderer, this.scene, tl.replay, this.q);
    if (this.q.shadow) {
      const { sun } = this.env;
      sun.castShadow = true;
      sun.shadow.mapSize.set(this.q.shadow, this.q.shadow);
      sun.shadow.bias = -0.0006;
      sun.shadow.normalBias = 0.05;
      this.root.add(sun.target);
    }

    this.info = tl.stacks.map((s) => buildShip(s, catalog, colorOf(s.empire), this.q !== QUALITY.low));
    this.hulls = tl.stacks.map((s, i) => {
      const mesh = makeHullMesh(this.info[i], s.count, this.hullMaterial, this.shadowMaterial);
      this.root.add(mesh);
      return mesh;
    });
    this.exhausts = tl.stacks.map((s, i) => {
      if (!this.info[i].nozzles.length) return null;
      const m = makeExhaust(this.info[i].nozzles, s.count, new Color(colorOf(s.empire)), this.uniforms);
      this.root.add(m);
      return m;
    });
    this.shipCount = tl.stacks.reduce((m, s) => m + s.count, 0);
    this.shields = makeShields(this.shipCount, this.uniforms);
    this.root.add(this.shields);
    // When a stack's shields run out, every bubble collapses together.
    for (const s of tl.stacks) {
      s.collapse = Infinity;
      for (let k = 1; k < s.states.length; k++) {
        if (s.states[k].shields === 0 && s.states[k - 1].shields > 0) {
          s.collapse = s.states[k].t;
          break;
        }
      }
    }
    this.bakeEffects();
    this.board = new Board(tl, this.info, colorOf, this.uniforms);
    this.root.add(this.board.group);
    this.plans = {};
    this.used = usedBoard(tl);
    this.selected = null;
    this.setFree(false);
    this.resize();
  }

  /** World position of a point given in a ship's local space. */
  localToWorld(si, k, p, t) {
    const o = shipPose(this.tl, this.tl.stacks[si], k, t);
    const [s, c] = [Math.sin(o.h), Math.cos(o.h)];
    return [o.x + p[0] * c + p[2] * s, o.y + p[1], o.z - p[0] * s + p[2] * c];
  }

  bakeEffects() {
    const { tl, info } = this;
    const beams = [];
    const torps = [];
    const boards = [];
    const smoke = [];
    const sparks = [];
    this.blasts = [];
    const sq = this.q.sparks;
    const norm = (v) => {
      const l = Math.hypot(...v) || 1;
      return v.map((x) => x / l);
    };

    for (const s of tl.shots) {
      const guns = info[s.a].guns.filter((m) => m.beam !== s.torp);
      const half = info[s.b].half;
      const target = this.localToWorld(s.b, s.bs, [0, 0, 0], s.t1);
      // Fire from the mount closest to the target, so round stations use the side that faces it.
      let from = null;
      const options = (guns.length ? guns : [{ pivot: [0, 0, info[s.a].half[2] * 0.8], reach: 0 }]).map((m) => {
        const p = this.localToWorld(s.a, s.as, m.pivot, s.t0);
        const flat = Math.hypot(target[0] - p[0], target[2] - p[2]) || 1;
        return [p[0] + ((target[0] - p[0]) / flat) * m.reach, p[1], p[2] + ((target[2] - p[2]) / flat) * m.reach];
      });
      const d2 = (p) => Math.hypot(p[0] - target[0], p[1] - target[1], p[2] - target[2]);
      options.sort((p, q) => d2(p) - d2(q));
      from = options[(s.mount + Math.floor(s.seed * 2)) % Math.min(options.length, 3)];

      const dir = norm(target.map((v, i) => v - from[i]));
      const reach = Math.min(half[0], half[2]);
      const jitter = [(hash(s.t0 * 997, 1) - 0.5) * half[0] * 0.7, (hash(s.t0 * 997, 2) - 0.5) * half[1] * 0.6, (hash(s.t0 * 997, 3) - 0.5) * half[2] * 0.7];
      let to = target.map((v, i) => v + jitter[i] - dir[i] * reach * (s.shielded ? 1.15 : 0.35));
      const color = s.look.color;
      // Small ships beside big ones fire correspondingly finer shots.
      const pw = s.look.power * clamp(Math.sqrt(tl.stacks[s.a].scale), 0.6, 1.25);
      if (!s.torp) {
        beams.push({ from, to, t0: s.t0, dur: s.look.style === "gatling" ? 0.7 : 0.5, color, width: 0.15 * pw, style: s.look.style, seed: s.seed });
        boards.push({ p: from, t0: s.t0, dur: 0.3, size: 1.5 * pw, color, kind: "flash" });
        boards.push({ p: to, t0: s.t0 + 0.05, dur: 0.45, size: 2.4 * pw, color, kind: "flash" });
      } else {
        const dist = d2(from);
        let t1 = s.t1;
        if (!s.hit) {
          // A miss crosses close by and burns out behind the target.
          const side = [dir[2], 0, -dir[0]];
          const off = (s.seed > 0.5 ? 1 : -1) * (reach * 1.5 + 2.5);
          to = target.map((v, i) => v + side[i] * off + dir[i] * 26 + (i === 1 ? (s.seed - 0.5) * 9 : 0));
          t1 += (26 / Math.max(20, dist)) * (s.t1 - s.t0);
        }
        const lift = dist * 0.09;
        const sw = [(hash(s.seed * 1e4, 1) - 0.5) * 2, (hash(s.seed * 1e4, 2) - 0.25) * 1.4, (hash(s.seed * 1e4, 3) - 0.5) * 2];
        const p1 = from.map((v, i) => v + (to[i] - v) * 0.42 + sw[i] * lift);
        Object.assign(s, { p0: from, p1, p2: to });
        torps.push({ p0: from, p1, p2: to, t0: s.t0, t1, color, size: 0.42 * pw, missile: s.look.style === "missile" });
        boards.push({ p: from, t0: s.t0, dur: 0.25, size: 1.3 * pw, color, kind: "flash" });
        if (!s.hit) boards.push({ p: to, t0: t1, dur: 0.3, size: 1.2, color, kind: "flash" });
      }
      if (s.hit) {
        const n = Math.round((s.torp ? 26 : 8) * sq);
        const c = s.shielded ? [0.45, 0.75, 1.0] : [1.0, 0.62, 0.25];
        sparks.push({ p: to, t0: s.t1, count: n, speed: 9, life: 0.7, size: 0.16, color: c, dir: dir.map((v) => -v), focus: 0.9 });
        if (s.torp) {
          boards.push({ p: to, t0: s.t1, dur: 0.4, size: 3.4 * pw, color: s.shielded ? [0.5, 0.8, 1.0] : [1.0, 0.7, 0.4], kind: "flash" });
          if (!s.shielded) boards.push({ p: to, t0: s.t1, dur: 0.8, size: 2.1 * pw, color, kind: "fireball" });
        }
      }
      // For the light pool.
      this.blasts.push({ t: s.t1, p: to, power: (s.torp ? 1 : 0.7) * pw * (s.hit ? 1 : 0) * (s.shielded ? 0.3 : 1), color, life: s.torp ? 4 : 5, shake: 0 });
    }

    tl.stacks.forEach((s, si) => {
      const { half } = info[si];
      const size = Math.max(half[0], half[2]);
      const big = s.family === "capital" || s.family === "starbase";
      const col = new Color(colorOf(s.empire)).toArray();
      s.ships.forEach((ship, k) => {
        const pose = shipPose(tl, s, k, s.warpIn + 1.2);
        const dir = [Math.sin(pose.h), 0, Math.cos(pose.h)];
        if (s.family !== "starbase") {
          const seed = hash(s.id, k);
          const t0 = s.warpIn + seed * 0.45;
          boards.push({ p: [pose.x, pose.y, pose.z].map((v, i) => v - dir[i] * size * 5), t0: t0 - 0.1, dur: 0.8, size, color: col, kind: "warp", dir });
          boards.push({ p: [pose.x, pose.y, pose.z], t0: t0 - 0.05, dur: 0.6, size: size * 1.9, color: col, kind: "flash" });
          if (s.warpOut < Infinity && ship.deathT === Infinity) {
            const o = shipPose(tl, s, k, s.warpOut);
            const d = [Math.sin(o.h), 0, Math.cos(o.h)];
            const tO = s.warpOut + seed * 0.35;
            boards.push({ p: [o.x, o.y, o.z].map((v, i) => v + d[i] * size * 8), t0: tO + 0.25, dur: 0.9, size, color: col, kind: "warp", dir: d });
            boards.push({ p: [o.x, o.y, o.z].map((v, i) => v + d[i] * size * 6), t0: tO + 0.4, dur: 0.6, size: size * 2.4, color: col, kind: "flash" });
          }
        }
        if (ship.deathT === Infinity) return;
        const t = ship.deathT;
        const at = (lx, ly, lz) => this.localToWorld(si, k, [lx, ly, lz], t);
        const c = at(0, 0, 0);
        // Secondary blasts ripple along the hull after the main one.
        const n = big ? 9 : 4;
        for (let j = 0; j < n; j++) {
          const p = at((hash(k, j, 1) - 0.5) * half[0] * 1.4, (hash(k, j, 2) - 0.5) * half[1], (hash(k, j, 3) - 0.5) * half[2] * 1.7);
          boards.push({ p, t0: t + (j ? j * (big ? 0.16 : 0.09) : 0), dur: 1.5 + hash(k, j, 4) * 1.0, size: size * (j ? 0.55 : 1.0) * (0.8 + hash(k, j, 5) * 0.5), color: [1, 0.6, 0.3], kind: "fireball" });
        }
        boards.push({ p: c, t0: t, dur: 0.35, size: size * 2.6, color: [1.0, 0.55, 0.25], kind: "flash" });
        const tilt = norm([hash(k, 21) - 0.5, 0.8, hash(k, 22) - 0.5]);
        boards.push({ p: c, t0: t + 0.03, dur: big ? 2.2 : 1.5, size: size * (big ? 6 : 4.2), color: [0.75, 0.82, 1.0], kind: "ring", dir: tilt });
        for (let j = 0; j < (big ? 4 : 2); j++) {
          smoke.push({ p: at((hash(k, j, 7) - 0.5) * half[0], 0, (hash(k, j, 8) - 0.5) * half[2]), t0: t + 0.1 + j * 0.12, dur: 3.5, size: size * 1.5, color: [0, 0, 0], kind: "smoke" });
        }
        sparks.push({ p: c, t0: t, count: Math.round((big ? 420 : 190) * sq), speed: 9 + size * 2.4, life: 2.4, size: 0.24, color: [1.0, 0.5, 0.16], radius: size * 0.3, focus: 0 });
        this.blasts.push({ t, p: c, power: 4 * size, color: [1.0, 0.42, 0.14], life: 2.6, shake: size, wave: size * (big ? 7 : 5) });
      });
    });

    this.blasts.sort((a, b) => a.t - b.t);
    this.root.add(makeBeams(beams, this.uniforms));
    this.root.add(...makeTorpedoes(torps, this.uniforms));
    this.root.add(makeBillboards(boards, this.uniforms));
    this.root.add(makeSmoke(smoke, this.uniforms));
    this.root.add(makeSparks(sparks, this.uniforms));
    this.stats = { beams: beams.length, torps: torps.length, boards: boards.length, sparks: sparks.reduce((m, s) => m + s.count, 0) };
  }

  unload() {
    if (!this.root) return;
    this.env.dispose();
    this.board.dispose();
    this.scene.remove(this.root);
    this.root.traverse((o) => {
      o.geometry?.dispose();
      if (o.material && o.material !== this.hullMaterial && o.material.isMaterial) o.material.dispose();
    });
    this.root = null;
  }

  update(t) {
    const { tl } = this;
    this.uniforms.uTime.value = t;
    const m = new Matrix4();
    const q = new Quaternion();
    const qz = new Quaternion();
    const pos = new Vector3();
    const scale = new Vector3();
    const Y = new Vector3(0, 1, 0);
    const Z = new Vector3(0, 0, 1);
    const X = new Vector3(1, 0, 0);
    const o = {};
    let si = 0;
    const { hit, look } = this.shields.userData;

    tl.stacks.forEach((s, i) => {
      const mesh = this.hulls[i];
      const ex = this.exhausts[i];
      const state = mesh.userData.state;
      const st = stackState(s, t);
      const full = (s.maxArmor / s.count) * Math.max(1, st.alive);
      const damage = clamp(1 - st.armor / full, 0, 1);
      const aim = targetOf(s, t);
      const foe = aim ? stackPose(tl, tl.stacks[aim.target], t) : null;
      const swing = aim ? smooth((t - aim.t) / 0.45) : 0;
      const { half } = this.info[i];
      for (let k = 0; k < s.count; k++, si++) {
        const p = shipPose(tl, s, k, t, o);
        const ship = s.ships[k];
        q.setFromAxisAngle(Y, p.h);
        q.multiply(qz.setFromAxisAngle(X, p.pitch)).multiply(qz.setFromAxisAngle(Z, p.roll));
        pos.set(p.x, p.y, p.z);
        const vis = p.visible ? 1 : 0;
        scale.set(vis * (1 - p.stretch * 0.5), vis * (1 - p.stretch * 0.5), vis * (1 + p.stretch * 9));
        m.compose(pos, q, scale);
        mesh.setMatrixAt(k, m);
        let last = null;
        for (const f of ship.flashes) if (f.t <= t && t - f.t < 1) last = f;
        // Turrets swing from the bow towards the stack they are shooting at.
        let yaw = 0;
        if (foe) {
          const want = Math.atan2(foe.x - p.x, foe.z - p.z) - p.h;
          yaw = Math.atan2(Math.sin(want), Math.cos(want)) * swing;
        }
        // A dying ship keeps burning from the inside; the survivors carry the stack's armour damage.
        state.setXYZW(k, p.deathAge, damage * (0.65 + 0.7 * hash(s.id, k, 8)), yaw, hash(s.id, k, 2));
        if (ex) {
          ex.setMatrixAt(k, m);
          ex.userData.thrust.setX(k, p.deathAge >= 0 ? 0 : 0.35 + clamp(p.v / 16, 0, 1.3) + p.stretch * 1.5);
        }
        // Shield bubble
        const collapseAge = (t - s.collapse) / 0.9;
        const up = st.shields > 0 && s.maxShields > 0 && p.deathAge < 0;
        const show = p.visible && p.deathAge < 0 && (up || (collapseAge >= 0 && collapseAge < 1)) && p.stretch === 0;
        scale.set(half[0] * 1.25 + 0.4, half[1] * 1.5 + 0.5, half[2] * 1.2 + 0.4).multiplyScalar(show ? 1 : 0);
        m.compose(pos, q, scale);
        this.shields.setMatrixAt(si, m);
        look.setXY(si, up ? st.shields / s.maxShields : 0, collapseAge >= 0 && collapseAge < 1 ? collapseAge : -1);
        if (last && show) {
          const from = shipPose(tl, tl.stacks[last.a], last.as, last.t);
          const d = pos.set(from.x - p.x, from.y - p.y, from.z - p.z).normalize().applyQuaternion(q.invert());
          hit.setXYZW(si, d.x, d.y, d.z, clamp(t - last.t, 0, 1));
        } else hit.setXYZW(si, 0, 0, 1, -1);
      }
      mesh.instanceMatrix.needsUpdate = true;
      state.needsUpdate = true;
      if (ex) {
        ex.instanceMatrix.needsUpdate = true;
        ex.userData.thrust.needsUpdate = true;
      }
    });
    this.shields.instanceMatrix.needsUpdate = true;
    hit.needsUpdate = true;
    look.needsUpdate = true;

    this.updateCamera(t);
    this.updateBoard(t);
    this.updateBlasts(t);
    this.uniforms.uPx.value = (2 * Math.tan((this.camera.fov * Math.PI) / 360)) / this.pixelHeight;
    this.env.update(t, this.pixelHeight);
    this.grade.uniforms.uTime.value = t % 60;
    this.grade.uniforms.uAspect.value = this.camera.aspect;
  }

  updateCamera(t) {
    if (this.free) this.controls.update();
    else {
      const p = this.view === "tactical" ? boardPose(this.used, this.lens) : this.director.pose(t);
      this.camera.position.set(...p.pos);
      // Portrait screens need a wider lens to keep the same subjects in frame.
      const fov = this.camera.aspect < 1 && !p.fit ? Math.min(80, p.fov * 1.55) : p.fov;
      if (Math.abs(this.camera.fov - fov) > 0.01) {
        this.camera.fov = fov;
        this.camera.updateProjectionMatrix();
      }
      this.look.set(...p.look);
      this.camera.lookAt(this.look);
    }
    this.camera.updateMatrixWorld();
    this.aimShadows();
  }

  /** Spends the shadow map on the part of the field in view. */
  aimShadows() {
    if (!this.q.shadow) return;
    const { sun } = this.env;
    const at = this.free ? this.controls.target : this.look;
    const r = clamp(this.camera.position.distanceTo(at) * 0.85, 24, 125);
    sun.target.position.copy(at);
    sun.target.updateMatrixWorld();
    sun.position.copy(at).addScaledVector(SUN_DIR, 260);
    const c = sun.shadow.camera;
    Object.assign(c, { left: -r, right: r, top: r, bottom: -r, near: 40, far: 520 });
    c.updateProjectionMatrix();
  }

  /** The shot on screen, or null while the viewer holds the camera. */
  shotAt(t) {
    if (this.free || this.view === "tactical") return null;
    return this.director.shots[this.director.shotIndex(t)];
  }

  /** The volley the viewer should be following: the one this shot is about, else the biggest under way. */
  fireAt(t) {
    const shot = this.shotAt(t);
    if (shot?.fire && t > shot.fire.launch - 1 && t < shot.fire.end + 1.2) return shot.fire;
    const live = this.tl.fires.filter((f) => t > f.launch - 0.2 && t < f.end + 0.8);
    return live.length ? live.reduce((m, f) => (f.score > m.score ? f : m)) : null;
  }

  /** Whose weapon reach to show: the picked stack, or whoever is firing. */
  focusAt(t) {
    if (this.selected !== null && stackState(this.tl.stacks[this.selected], t).onField) return this.selected;
    return this.fireAt(t)?.a ?? null;
  }

  updateBoard(t) {
    const { tl } = this;
    const shot = this.shotAt(t);
    const overview = this.view === "tactical" || shot?.kind === "board";
    let level = this.view === "cinematic" ? 0 : overview ? 1 : this.free ? 0.8 : 0.42;
    level *= smooth((t - 2.4) / 1.2) * (1 - smooth((t - tl.endT - 0.5) / 1.2));
    const focus = this.focusAt(t);
    const reach = (i) => {
      if (this.selected !== null) return i === this.selected ? 1 : 0;
      return i === focus && !overview ? 1.3 : 0;
    };
    const zones = !overview ? 0 : this.selected === null ? 0.8 : 0.2;
    this.board.update(t, { level, reach, zones, selected: this.selected });
    this.boardLevel = level;
    this.overview = overview;
  }

  updateBlasts(t) {
    const cam = this.camera.position;
    const live = [];
    let shake = 0;
    for (const b of this.blasts) {
      if (b.t > t) break;
      const age = t - b.t;
      if (age > 2.5) continue;
      const v = b.power * Math.exp(-age * b.life);
      if (v > 0.02) live.push({ b, v, age });
      if (b.shake) shake += (b.shake * 1.6 * Math.exp(-age * 3.5)) / (8 + Math.hypot(b.p[0] - cam.x, b.p[1] - cam.y, b.p[2] - cam.z));
    }
    live.sort((x, y) => y.v - x.v);
    this.lights.forEach((l, i) => {
      const e = live[i];
      l.intensity = e ? Math.min(200, e.v * 20) : 0;
      if (e) {
        l.position.set(e.b.p[0], e.b.p[1] + 1.5, e.b.p[2]);
        l.color.setRGB(...e.b.color);
      }
    });
    const waves = this.grade.uniforms.uWaves.value;
    const big = live.filter((e) => e.b.wave && e.age < 1.3).slice(0, 4);
    const v = new Vector3();
    waves.forEach((w, i) => {
      const e = big[i];
      w.set(0, 0, 0, 0);
      if (!e || this.reducedMotion) return;
      const dist = cam.distanceTo(v.set(...e.b.p));
      v.project(this.camera);
      if (v.z > 1) return;
      const r = (e.b.wave * (1 - Math.exp(-e.age * 2.2))) / (dist * 2 * Math.tan((this.camera.fov * Math.PI) / 360));
      w.set(v.x * 0.5 + 0.5, v.y * 0.5 + 0.5, r, (1 - e.age / 1.3) ** 2 * clamp(40 / dist, 0.1, 1));
    });
    if (shake > 0.002 && !this.free && !this.reducedMotion) {
      const k = Math.min(0.022, shake * 0.035);
      this.camera.rotateX(Math.sin(t * 61) * k);
      this.camera.rotateY(Math.sin(t * 53 + 2) * k);
      this.camera.rotateZ(Math.sin(t * 47 + 4) * k * 0.7);
    }
  }

  render(focus = 0) {
    this.grade.uniforms.uFocus.value = focus;
    this.composer.render();
  }

  /** A world position as board squares. */
  toBoard(v) {
    return { x: worldToGrid(v.x), y: worldToGrid(v.z) };
  }

  /** Screen position of a spot on the board, given in squares. */
  projectBoard(gx, gy) {
    const w = gridToWorld(gx, gy);
    return this.project(w.x, BOARD_Y, w.z);
  }

  /** The stack under a screen point, if any. */
  pick(x, y, t) {
    let best = null;
    this.tl.stacks.forEach((s, i) => {
      if (!stackState(s, t).onField || t < s.warpIn) return;
      const o = stackPose(this.tl, s, t);
      const g = boardPos(s, t);
      for (const p of [this.project(o.x, o.y, o.z), this.projectBoard(g.x, g.y)]) {
        const d = p ? Math.hypot(p.x - x, p.y - y) : Infinity;
        if (d < 70 && (!best || d < best.d)) best = { i, d };
      }
    });
    return best ? best.i : null;
  }

  /** Screen position of a stack, or null when it is behind the camera or out of frame. */
  project(x, y, z) {
    const v = new Vector3(x, y, z).project(this.camera);
    if (v.z > 1 || Math.abs(v.x) > 1.02 || Math.abs(v.y) > 1.02) return null;
    return { x: (v.x * 0.5 + 0.5) * this.width, y: (-v.y * 0.5 + 0.5) * this.height };
  }
}
