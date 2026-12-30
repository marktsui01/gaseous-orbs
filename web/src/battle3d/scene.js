// Assembles one battle: ships, effects, lights, environment, camera and post-processing.
import {
  ACESFilmicToneMapping, Color, EffectComposer, Group, HalfFloatType,
  Matrix4, OrbitControls, OutputPass, PCFShadowMap, PerspectiveCamera, PointLight,
  Quaternion, RenderPass, Scene, ShaderPass, UnrealBloomPass, Vector2, Vector3, Vector4, WebGLRenderer, WebGLRenderTarget,
} from "../../vendor/three.min.js";
import { empireColor } from "../starmap.js";
import { Board } from "./board.js";
import { boardPose, buildDirector, buildOverview } from "./director.js";
import { buildEnvironment, SUN_DIR } from "./environment.js";
import { bezier, makeBeams, makeBillboards, makeExhaust, makeIdleShields, makeShields, makeSmoke, makeSparks, makeTorpedoes } from "./fx.js";
import { LeanPost } from "./post.js";
import { buildShip, makeHullMaterial, makeHullMesh, makeHullShadowMaterial } from "./ships.js";
import { BOARD_Y, boardPos, boardView, clamp, gridToWorld, hash, shipPoint, shipPose, smooth, stackPose, stackState, turretYaw, worldToGrid } from "./timeline.js";

export const QUALITY = {
  high: { sky: 1024, planet: 2048, dpr: 2, samples: 4, sparks: 1, shadow: 2048 },
  medium: { sky: 768, planet: 1024, dpr: 1.5, samples: 2, sparks: 0.7, shadow: 1024 },
  low: { sky: 384, planet: 768, dpr: 1, samples: 0, sparks: 0.45, shadow: 0, lean: true },
};

/**
 * How a battle is shown. Cinematic is pure film. Balanced cuts to the board for each round's movement and
 * keeps it faintly underneath the close-ups. Tactical holds on the whole board.
 */
export const VIEWS = ["cinematic", "balanced", "tactical"];

export const colorOf = (empire) => empireColor(empire, "classic");

const SLIDE = 0.05; // how far close-ups move right to clear the side panel, as a share of the width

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

    this.grade = new ShaderPass(GradeShader);
    if (this.q.lean) this.lean = new LeanPost(this.renderer, this.scene, this.camera, this.grade.uniforms);
    else {
      const target = new WebGLRenderTarget(8, 8, { type: HalfFloatType, samples: this.q.samples });
      this.composer = new EffectComposer(this.renderer, target);
      this.composer.addPass(new RenderPass(this.scene, this.camera));
      this.composer.addPass(new ShaderPass(LimitShader));
      this.bloom = new UnrealBloomPass(new Vector2(8, 8), 0.5, 0.45, 1.0);
      this.composer.addPass(this.bloom);
      this.composer.addPass(this.grade);
      this.composer.addPass(new OutputPass());
    }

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
    if (this.lean) this.lean.setSize(Math.round(w * dpr), Math.round(h * dpr));
    else {
      this.composer.setPixelRatio(dpr);
      this.composer.setSize(w, h);
      this.bloom.setSize((w * dpr) / 2, (h * dpr) / 2);
    }
    this.camera.aspect = w / h;
    // How much of each edge the panels cover, for framing the board (see battle3d.css).
    const phone = w <= 720;
    Object.assign(this.lens, { aspect: w / h, left: phone ? 0 : 280 / w, top: (phone ? 250 : 62) / h, bottom: (phone ? 256 : 150) / h, lift: 0.11, slide: phone ? 0 : SLIDE * 2 });
    this.width = w;
    this.height = h;
    this.pixelHeight = h * dpr;
    this.shift = null;
  }

  /** Slides the picture so subjects clear the control deck and, in close-ups, the side panel. */
  placePicture() {
    const { width: w, height: h } = this;
    const shift = this.overview || this.view === "cinematic" || w <= 720 ? 0 : -Math.round(w * SLIDE);
    if (shift === this.shift) return;
    this.shift = shift;
    this.camera.setViewOffset(w, h, shift, Math.round(h * 0.055), w, h);
    this.camera.updateProjectionMatrix();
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
      const mesh = makeHullMesh(this.info[i], s.ships.length, this.hullMaterial, this.shadowMaterial);
      this.root.add(mesh);
      return mesh;
    });
    this.exhausts = tl.stacks.map((s, i) => {
      if (!this.info[i].nozzles.length) return null;
      const m = makeExhaust(this.info[i].nozzles, s.ships.length, new Color(colorOf(s.empire)), this.uniforms);
      this.root.add(m);
      return m;
    });
    this.shipCount = tl.stacks.reduce((m, s) => m + s.ships.length, 0);
    this.shields = makeShields(this.shipCount, this.uniforms);
    this.idleShields = makeIdleShields(this.shipCount, this.uniforms);
    this.root.add(this.idleShields, this.shields);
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
    // Close-ups fly in formation; board shots use enlarged ships sitting on their squares.
    this.modes = { film: { tl }, board: { tl: boardView(tl) } };
    this.enter("film");
    this.board = new Board(tl, this.info, colorOf, this.uniforms);
    this.root.add(this.board.group);
    this.plans = {};
    this.framing = buildOverview(tl, { reducedMotion: this.reducedMotion });
    this.selected = null;
    this.setFree(false);
    this.resize();
  }

  /** Switches to one of the two arrangements, preparing its effects the first time. */
  enter(name) {
    if (this.mode === this.modes[name]) return;
    this.mode = this.modes[name];
    if (!this.mode.group) this.bakeEffects(this.mode);
    for (const m of Object.values(this.modes)) if (m.group) m.group.visible = m === this.mode;
  }

  /** The timeline as currently arranged on screen. */
  get live() {
    return this.mode.tl;
  }

  /**
   * The barrel a shot leaves from, as a function of time: `at(t)` follows the ship and its turret. Prefers
   * a mount of the right kind on the side facing the target, and bow tubes only when they point its way.
   */
  muzzle(tl, s, target) {
    const { guns, half } = this.info[s.a];
    const stack = tl.stacks[s.a];
    const of = (list, test) => {
      const some = list.filter(test);
      return some.length ? some : list;
    };
    const pose = shipPose(tl, stack, s.as, s.t0);
    const bearing = Math.atan2(target[0] - pose.x, target[2] - pose.z) - pose.h;
    let mounts = of(guns, (g) => g.beam !== s.torp);
    if (!s.torp) mounts = of(mounts, (g) => g.style === s.look.style);
    else mounts = of(mounts, (g) => !g.fixed || Math.cos(bearing) > 0.35);
    if (!mounts.length) mounts = [{ pivot: [0, 0, half[2] * 0.8], muzzles: [[0, 0, 0]], fixed: true }];
    const d2 = (g) => {
      const p = shipPoint(pose, g.pivot);
      return Math.hypot(p[0] - target[0], p[1] - target[1], p[2] - target[2]);
    };
    mounts = [...mounts].sort((p, q) => d2(p) - d2(q));
    const pick = s.mount + Math.floor(s.seed * 97);
    const gun = mounts[pick % Math.min(mounts.length, 3)];
    const tip = gun.muzzles[Math.floor(s.seed * 7919) % gun.muzzles.length];
    const at = (t) => {
      const p = shipPose(tl, stack, s.as, t);
      return shipPoint(p, tip, gun.pivot, gun.fixed ? 0 : turretYaw(tl, stack, s.as, t, p));
    };
    return { at, bow: gun.fixed ? [Math.sin(pose.h), 0, Math.cos(pose.h)] : null };
  }

  /** Prepares one arrangement's effects. The close-up set also gives the camera each torpedo's path. */
  bakeEffects(mode) {
    const { info } = this;
    const { tl } = mode;
    const beams = [];
    const torps = [];
    const boards = [];
    const smoke = [];
    const sparks = [];
    const blasts = (mode.blasts = []);
    // Shield impacts on each ship: when, and from which direction.
    const ripples = (mode.ripples = tl.stacks.map((s) => s.ships.map(() => [])));
    const sq = this.q.sparks;
    const norm = (v) => {
      const l = Math.hypot(...v) || 1;
      return v.map((x) => x / l);
    };
    const less = (p, q) => p.map((v, i) => v - q[i]);
    // Massed hits on one ship share their glare, so a big salvo doesn't white out the picture.
    const crowd = new Map();
    const target = (s) => `${s.fire}:${s.bs}`;
    for (const s of tl.shots) if (s.hit) crowd.set(target(s), (crowd.get(target(s)) || 0) + 1);

    for (const s of tl.shots) {
      const foe = tl.stacks[s.b];
      const spot = [0, 1, 2].map((i) => (hash(s.t0 * 997, i + 1) - 0.5) * info[s.b].half[i] * [0.7, 0.6, 0.7][i]);
      const place = (p, t) => shipPoint(shipPose(tl, foe, s.bs, t), p);
      const centre = place([0, 0, 0], s.t1);
      const mag = shipPose(tl, foe, s.bs, s.t1).mag;
      const { at, bow } = this.muzzle(tl, s, centre);
      const from = at(s.t0);
      // Shots stop on the shield bubble while it holds, and on the hull once it is down.
      const touch = (origin, t) => {
        const mid = place([0, 0, 0], t);
        const aim = place(spot, t);
        const dir = norm(less(aim, origin));
        if (!s.shielded) return less(aim, dir.map((v) => v * Math.min(info[s.b].half[0], info[s.b].half[2]) * mag * 0.35));
        const r = info[s.b].bubble * mag;
        const rel = less(origin, mid);
        const b = rel.reduce((m, v, i) => m + v * dir[i], 0);
        const c = rel.reduce((m, v) => m + v * v, 0) - r * r;
        const d = b * b - c;
        // Point blank, the muzzle can already be inside the bubble.
        return c <= 0 || d < 0 ? aim : origin.map((v, i) => v + dir[i] * (-b - Math.sqrt(d)));
      };
      let to = touch(from, s.t1);
      const dir = norm(less(to, from));
      const color = s.look.color;
      // Small ships beside big ones fire correspondingly finer shots.
      const own = tl.stacks[s.a];
      const pw = s.look.power * clamp(Math.sqrt(own.scale * shipPose(tl, own, s.as, s.t0).mag), 0.6, 1.4);
      const share = s.hit ? Math.max(0.3, crowd.get(target(s)) ** -0.5) : 1;
      const dim = (c, k = 1) => c.map((v) => v * share * k);
      if (!s.torp) {
        const dur = s.look.style === "gatling" ? 0.7 : 0.5;
        const fromEnd = at(s.t0 + dur);
        const toEnd = touch(fromEnd, s.t0 + dur);
        beams.push({ from, to, fromEnd, toEnd, t0: s.t0, dur, color, width: 0.15 * pw, style: s.look.style, seed: s.seed });
        boards.push({ p: from, drift: less(at(s.t0 + 0.3), from), t0: s.t0, dur: 0.3, size: 1.5 * pw, color, kind: "flash" });
        boards.push({ p: to, drift: less(toEnd, to), t0: s.t0 + 0.05, dur: 0.45, size: (s.shielded ? 1.6 : 2.4) * pw, color: dim(color), kind: "flash" });
      } else {
        const dist = Math.hypot(...less(centre, from));
        let t1 = s.t1;
        if (!s.hit) {
          // A miss crosses close by and burns out behind the target.
          const side = [dir[2], 0, -dir[0]];
          const off = (s.seed > 0.5 ? 1 : -1) * (info[s.b].bubble * mag * 1.1 + 1.5);
          to = centre.map((v, i) => v + side[i] * off + dir[i] * 26 + (i === 1 ? (s.seed - 0.5) * 9 : 0));
          t1 += (26 / Math.max(20, dist)) * (s.t1 - s.t0);
        }
        const lift = dist * 0.09;
        const sw = [(hash(s.seed * 1e4, 1) - 0.5) * 2, (hash(s.seed * 1e4, 2) - 0.25) * 1.4, (hash(s.seed * 1e4, 3) - 0.5) * 2];
        // Turrets fire at the target; torpedoes from bow tubes leave straight ahead, then curve round to it.
        const p1 = bow
          ? from.map((v, i) => v + bow[i] * dist * 0.4 + sw[i] * lift * 0.5)
          : from.map((v, i) => v + (to[i] - v) * 0.42 + sw[i] * lift);
        if (mode === this.modes.film) Object.assign(s, { p0: from, p1, p2: to });
        torps.push({ p0: from, p1, p2: to, t0: s.t0, t1, color, size: 0.42 * pw, missile: s.look.style === "missile" });
        boards.push({ p: from, drift: less(at(s.t0 + 0.25), from), t0: s.t0, dur: 0.25, size: 1.3 * pw, color, kind: "flash" });
        if (!s.hit) boards.push({ p: to, t0: t1, dur: 0.3, size: 1.2, color, kind: "flash" });
      }
      if (s.hit) {
        const n = Math.round((s.torp ? 26 : 8) * sq);
        const c = s.shielded ? [0.45, 0.75, 1.0] : [1.0, 0.62, 0.25];
        sparks.push({ p: to, t0: s.t1, count: n, speed: 9, life: 0.7, size: 0.16, color: c, dir: dir.map((v) => -v), focus: 0.9 });
        if (s.torp) {
          boards.push({ p: to, t0: s.t1, dur: 0.4, size: (s.shielded ? 1.9 : 3.4) * pw, color: dim(s.shielded ? [0.4, 0.75, 1.0] : [1.0, 0.7, 0.4]), kind: "flash" });
          if (!s.shielded) boards.push({ p: to, t0: s.t1, dur: 0.8, size: 2.1 * pw, color, kind: "fireball" });
        }
        if (s.shielded) {
          // Impacts in quick succession read as one ripple.
          const list = ripples[s.b][s.bs];
          if (!list.length || s.t1 - list[list.length - 1].t > 0.16) list.push({ t: s.t1, dir: norm(less(to, centre)) });
        }
      }
      // For the light pool.
      blasts.push({ t: s.t1, p: to, power: (s.torp ? 1 : 0.7) * pw * (s.hit ? 1 : 0) * (s.shielded ? 0.3 : 1), color, life: s.torp ? 4 : 5, shake: 0 });
    }

    tl.stacks.forEach((s, si) => {
      const big = s.family === "capital" || s.family === "starbase";
      const col = new Color(colorOf(s.empire)).toArray();
      s.ships.forEach((ship, k) => {
        const pose = shipPose(tl, s, k, s.warpIn + 1.2);
        const half = info[si].half.map((v) => v * shipPose(tl, s, k, Math.min(ship.deathT, tl.duration)).mag);
        const size = Math.max(half[0], half[2]);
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
        const wreck = shipPose(tl, s, k, t);
        const at = (...p) => shipPoint(wreck, p.map((v) => v / wreck.mag));
        const c = at(0, 0, 0);
        // Secondary blasts ripple along the hull after the main one.
        const n = big ? 9 : 4;
        for (let j = 0; j < n; j++) {
          const p = at((hash(k, j, 1) - 0.5) * half[0] * 1.4, (hash(k, j, 2) - 0.5) * half[1], (hash(k, j, 3) - 0.5) * half[2] * 1.7);
          boards.push({ p, t0: t + (j ? j * (big ? 0.16 : 0.09) : 0), dur: 1.5 + hash(k, j, 4) * 1.0, size: size * (j ? 0.55 : 1.0) * (0.8 + hash(k, j, 5) * 0.5), color: [1, 0.6, 0.3], kind: "fireball" });
        }
        const together = s.ships.filter((o) => Math.abs(o.deathT - t) < 0.4).length;
        boards.push({ p: c, t0: t, dur: 0.35, size: size * 2.6, color: [1.0, 0.55, 0.25].map((v) => v / together ** 0.7), kind: "flash" });
        const tilt = norm([hash(k, 21) - 0.5, 0.8, hash(k, 22) - 0.5]);
        boards.push({ p: c, t0: t + 0.03, dur: big ? 2.2 : 1.5, size: size * (big ? 6 : 4.2), color: [0.75, 0.82, 1.0], kind: "ring", dir: tilt });
        for (let j = 0; j < (big ? 4 : 2); j++) {
          smoke.push({ p: at((hash(k, j, 7) - 0.5) * half[0], 0, (hash(k, j, 8) - 0.5) * half[2]), t0: t + 0.1 + j * 0.12, dur: 3.5, size: size * 1.5, color: [0, 0, 0], kind: "smoke" });
        }
        sparks.push({ p: c, t0: t, count: Math.round((big ? 420 : 190) * sq), speed: 9 + size * 2.4, life: 2.4, size: 0.24, color: [1.0, 0.5, 0.16], radius: size * 0.3, focus: 0 });
        blasts.push({ t, p: c, power: 4 * size, color: [1.0, 0.42, 0.14], life: 2.6, shake: size, wave: size * (big ? 7 : 5) });
      });
    });

    blasts.sort((a, b) => a.t - b.t);
    mode.group = new Group();
    mode.group.add(makeBeams(beams, this.uniforms), ...makeTorpedoes(torps, this.uniforms), makeBillboards(boards, this.uniforms));
    mode.group.add(makeSmoke(smoke, this.uniforms), makeSparks(sparks, this.uniforms));
    this.root.add(mode.group);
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
    this.mode = null;
    this.root = null;
  }

  /** Frees everything, including the WebGL context, of which a browser allows only a few. */
  dispose() {
    this.unload();
    this.controls.dispose();
    this.lean?.dispose();
    for (const pass of this.composer?.passes || [this.grade]) pass.dispose?.();
    this.composer?.dispose();
    this.hullMaterial.dispose();
    this.shadowMaterial?.dispose();
    this.renderer.dispose();
    this.renderer.forceContextLoss();
  }

  update(t) {
    // Once the viewer takes the camera, keep whichever arrangement was on screen.
    if (!this.free) this.overview = this.view === "tactical" || this.shotAt(t)?.kind === "board";
    this.enter(this.overview ? "board" : "film");
    const tl = this.live;
    this.uniforms.uTime.value = t;
    this.env.fill.intensity = this.overview ? 1.5 : 0.35;
    const m = new Matrix4();
    const q = new Quaternion();
    const qz = new Quaternion();
    const pos = new Vector3();
    const scale = new Vector3();
    const Y = new Vector3(0, 1, 0);
    const Z = new Vector3(0, 0, 1);
    const X = new Vector3(1, 0, 0);
    const o = {};
    let resting = 0; // bubbles with nothing going on, drawn the cheap way
    let active = 0;
    const { hits, look } = this.shields.userData;
    const { strength } = this.idleShields.userData;

    tl.stacks.forEach((s, i) => {
      const mesh = this.hulls[i];
      const ex = this.exhausts[i];
      const state = mesh.userData.state;
      const st = stackState(s, t);
      const full = (s.maxArmor / s.count) * Math.max(1, st.alive);
      const damage = clamp(1 - st.armor / full, 0, 1);
      const { bubble } = this.info[i];
      for (let k = 0; k < s.ships.length; k++) {
        const p = shipPose(tl, s, k, t, o);
        q.setFromAxisAngle(Y, p.h);
        q.multiply(qz.setFromAxisAngle(X, p.pitch)).multiply(qz.setFromAxisAngle(Z, p.roll));
        pos.set(p.x, p.y, p.z);
        const vis = p.visible ? 1 : 0;
        scale.set(1 - p.stretch * 0.5, 1 - p.stretch * 0.5, 1 + p.stretch * 9).multiplyScalar(vis * p.mag);
        m.compose(pos, q, scale);
        mesh.setMatrixAt(k, m);
        const yaw = vis && p.deathAge < 0 ? turretYaw(tl, s, k, t, p) : 0;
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
        if (!show) continue;
        m.compose(pos, q.identity(), scale.setScalar(bubble * p.mag));
        const left = up ? st.shields / s.maxShields : 0;
        const list = this.mode.ripples[i][k];
        let n = list.length - 1;
        while (n >= 0 && list[n].t > t) n--;
        const collapsing = collapseAge >= 0 && collapseAge < 1;
        if (!collapsing && !(n >= 0 && t - list[n].t < 1)) {
          this.idleShields.setMatrixAt(resting, m);
          strength.setX(resting++, left);
          continue;
        }
        this.shields.setMatrixAt(active, m);
        look.setXY(active, left, collapsing ? collapseAge : -1);
        hits[0].setXYZW(active, 0, 0, 1, -1);
        hits[1].setXYZW(active, 0, 0, 1, -1);
        // Each impact keeps its slot until two newer ones have landed.
        for (const j of [n, n - 1]) if (j >= 0 && t - list[j].t < 1) hits[j % 2].setXYZW(active, ...list[j].dir, t - list[j].t);
        active++;
      }
      mesh.instanceMatrix.needsUpdate = true;
      state.needsUpdate = true;
      if (ex) {
        ex.instanceMatrix.needsUpdate = true;
        ex.userData.thrust.needsUpdate = true;
      }
    });
    this.idleShields.count = resting;
    this.shields.count = active;
    this.shields.instanceMatrix.needsUpdate = this.idleShields.instanceMatrix.needsUpdate = strength.needsUpdate = true;
    for (const h of hits) h.needsUpdate = true;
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
    this.placePicture();
    if (this.free) this.controls.update();
    else {
      const p = this.view === "tactical" ? boardPose(this.framing(t), this.lens) : this.director.pose(t);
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
    const tl = this.live;
    const { overview } = this;
    let level = this.view === "cinematic" ? 0 : overview ? 1 : this.free ? 0.8 : 0.42;
    level *= smooth((t - 2.4) / 1.2) * (1 - smooth((t - tl.endT - 0.5) / 1.2));
    const focus = this.focusAt(t);
    const reach = (i) => {
      if (this.selected !== null) return i === this.selected ? 1 : 0;
      return i === focus && !overview ? 1.3 : 0;
    };
    const zones = !overview ? 0 : this.selected === null ? 0.8 : 0.2;
    this.board.update(tl, t, { level, reach, zones, selected: this.selected });
    this.boardLevel = level;
  }

  updateBlasts(t) {
    const cam = this.camera.position;
    const live = [];
    let shake = 0;
    for (const b of this.mode.blasts) {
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
    (this.lean || this.composer).render();
  }

  /** How a stack sounds from the camera: left or right, and how loud. */
  hear(i) {
    const p = stackPose(this.live, this.live.stacks[i], this.uniforms.uTime.value);
    const v = new Vector3(p.x, p.y, p.z);
    const d = v.distanceTo(this.camera.position);
    v.applyMatrix4(this.camera.matrixWorldInverse);
    return { pan: (v.x / Math.max(12, Math.hypot(v.x, v.z))) * 1.1, gain: 0.35 + 0.65 / (1 + (d / 70) ** 2) };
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
      const o = stackPose(this.live, this.live.stacks[i], t);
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
