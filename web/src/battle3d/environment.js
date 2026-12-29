// Backdrop: a nebula and star field baked to a cube map (which also lights the hulls), a sun, and a
// planet when the battle happened over one. Look and palette are seeded from the battle site.
import {
  AdditiveBlending,
  BackSide,
  BoxGeometry,
  BufferAttribute,
  BufferGeometry,
  CubeCamera,
  DirectionalLight,
  Group,
  HalfFloatType,
  HemisphereLight,
  LinearFilter,
  Mesh,
  OrthographicCamera,
  PlaneGeometry,
  PMREMGenerator,
  Points,
  RepeatWrapping,
  Scene,
  ShaderMaterial,
  SphereGeometry,
  Vector3,
  WebGLCubeRenderTarget,
  WebGLRenderTarget,
} from "../../vendor/three.min.js";
import { hash, hashString } from "./timeline.js";

export const SUN_DIR = new Vector3(0.62, 0.42, 0.5).normalize();
export const PLANET_POS = new Vector3(-210, -330, -470);
export const PLANET_RADIUS = 360;

const NOISE3 = `
float h31(vec3 p) { p = fract(p * vec3(.1031, .1030, .0973)); p += dot(p, p.yzx + 33.33); return fract((p.x + p.y) * p.z); }
float n3(vec3 p) {
  vec3 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
  return mix(mix(mix(h31(i), h31(i + vec3(1,0,0)), f.x), mix(h31(i + vec3(0,1,0)), h31(i + vec3(1,1,0)), f.x), f.y),
             mix(mix(h31(i + vec3(0,0,1)), h31(i + vec3(1,0,1)), f.x), mix(h31(i + vec3(0,1,1)), h31(i + vec3(1,1,1)), f.x), f.y), f.z);
}
float fbm(vec3 p) { float a = 0.5, s = 0.0; for (int i = 0; i < 6; i++) { s += a * n3(p); p = p * 2.02 + 11.7; a *= 0.5; } return s; }
`;

const NEBULAE = [
  { a: [0.05, 0.16, 0.34], b: [0.5, 0.12, 0.42], c: [1.0, 0.5, 0.3] },
  { a: [0.03, 0.24, 0.28], b: [0.08, 0.34, 0.55], c: [0.75, 0.9, 0.6] },
  { a: [0.24, 0.06, 0.16], b: [0.7, 0.24, 0.1], c: [1.0, 0.72, 0.35] },
  { a: [0.09, 0.08, 0.34], b: [0.3, 0.14, 0.6], c: [0.4, 0.8, 1.0] },
];

// land, land2, sea, cloud, atmosphere, bands (gas giant), heat (glowing cracks)
const PLANETS = [
  { land: [0.16, 0.24, 0.1], land2: [0.42, 0.34, 0.2], sea: [0.02, 0.09, 0.2], cloud: 0.62, air: [0.3, 0.6, 1.0], bands: 0, heat: 0 },
  { land: [0.45, 0.22, 0.11], land2: [0.62, 0.4, 0.24], sea: [0.26, 0.11, 0.07], cloud: 0.25, air: [1.0, 0.55, 0.32], bands: 0, heat: 0 },
  { land: [0.62, 0.72, 0.8], land2: [0.85, 0.9, 0.95], sea: [0.1, 0.28, 0.42], cloud: 0.45, air: [0.5, 0.85, 1.0], bands: 0, heat: 0 },
  { land: [0.06, 0.05, 0.06], land2: [0.16, 0.12, 0.11], sea: [0.05, 0.03, 0.03], cloud: 0.12, air: [1.0, 0.35, 0.12], bands: 0, heat: 1 },
  { land: [0.7, 0.5, 0.32], land2: [0.9, 0.78, 0.6], sea: [0.45, 0.26, 0.18], cloud: 0, air: [1.0, 0.75, 0.5], bands: 1, heat: 0 },
  { land: [0.2, 0.36, 0.55], land2: [0.5, 0.72, 0.82], sea: [0.1, 0.2, 0.42], cloud: 0, air: [0.4, 0.75, 1.0], bands: 1, heat: 0 },
];

const v3 = (a) => new Vector3(...a);

export function buildEnvironment(renderer, scene, replay, quality) {
  const seed = hashString(`${replay.planet_name || ""}${replay.location_x}${replay.location_y}`);
  const rnd = (k) => hash(seed % 99991, k);
  const group = new Group();
  const cleanup = [];

  // --- Nebula cube map, rendered once ---
  const neb = NEBULAE[Math.floor(rnd(1) * NEBULAE.length)];
  const skyMat = new ShaderMaterial({
    side: BackSide,
    depthWrite: false,
    uniforms: {
      uA: { value: v3(neb.a) }, uB: { value: v3(neb.b) }, uC: { value: v3(neb.c) },
      uOff: { value: new Vector3(rnd(2) * 40, rnd(3) * 40, rnd(4) * 40) },
      uSun: { value: SUN_DIR },
    },
    vertexShader: `varying vec3 vD; void main() { vD = position; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`,
    fragmentShader: `${NOISE3}
      uniform vec3 uA, uB, uC, uOff, uSun; varying vec3 vD;
      float stars(vec3 d, float scale, float cut) {
        vec3 p = d * scale, i = floor(p), f = fract(p) - 0.5;
        float r = h31(i);
        vec3 o = (vec3(h31(i + 3.1), h31(i + 5.7), h31(i + 9.2)) - 0.5) * 0.6;
        return step(cut, r) * smoothstep(0.16, 0.0, length(f - o)) * pow((r - cut) / (1.0 - cut), 3.0);
      }
      void main() {
        vec3 d = normalize(vD);
        vec3 q = d * 1.6 + uOff;
        vec3 w = vec3(fbm(q), fbm(q + 5.2), fbm(q + 9.1)) - 0.5;
        float n = fbm(q + w * 2.6);
        float fil = 1.0 - abs(2.0 * fbm(q * 2.1 + w * 3.4 + 3.0) - 1.0);
        float dust = fbm(q * 2.7 - w * 2.0 + 20.0);
        float band = exp(-pow(dot(d, normalize(vec3(0.35, 0.8, -0.45))) * 1.7, 2.0));
        float dens = smoothstep(0.42, 0.85, n * 0.75 + band * 0.32);
        vec3 c = uA * (0.1 + 0.85 * smoothstep(0.3, 0.8, n) * (0.35 + band));
        c += uB * dens * (0.35 + 0.8 * pow(fil, 3.0));
        c += uC * pow(fil, 9.0) * dens * 0.4;
        c *= mix(1.0, 0.16, smoothstep(0.5, 0.72, dust) * (0.4 + 0.6 * band));
        // Deep, contrasty space: the light in the frame should come from the battle.
        c = pow(c, vec3(1.35)) * 0.3;
        float s = stars(d, 90.0, 0.975) * 2.2 + stars(d + 0.37, 190.0, 0.97) * 1.3 + stars(d - 0.21, 50.0, 0.988) * 5.0;
        vec3 tint = mix(vec3(1.0, 0.8, 0.62), vec3(0.7, 0.84, 1.0), h31(floor(d * 60.0)));
        c += tint * s * (1.0 - dens * 0.55);
        float sun = max(dot(d, uSun), 0.0);
        c += vec3(1.0, 0.85, 0.65) * (pow(sun, 14.0) * 0.07 + pow(sun, 180.0) * 0.6);
        gl_FragColor = vec4(c, 1.0);
      }`,
  });
  const skyScene = new Scene();
  const skyBox = new Mesh(new BoxGeometry(10, 10, 10), skyMat);
  skyScene.add(skyBox);
  const cube = new WebGLCubeRenderTarget(quality.sky, { type: HalfFloatType, generateMipmaps: false, minFilter: LinearFilter });
  new CubeCamera(0.1, 20, cube).update(renderer, skyScene);
  scene.background = cube.texture;
  scene.backgroundIntensity = 1;
  const pmrem = new PMREMGenerator(renderer);
  const env = pmrem.fromCubemap(cube.texture);
  pmrem.dispose();
  scene.environment = env.texture;
  scene.environmentIntensity = 3.2;
  cleanup.push(() => cube.dispose(), () => env.dispose(), () => skyMat.dispose(), () => skyBox.geometry.dispose());

  // --- Light ---
  const sun = new DirectionalLight(0xfff0dc, 3.4);
  sun.position.copy(SUN_DIR).multiplyScalar(100);
  const p = replay.planet_name ? PLANETS[Math.floor(rnd(5) * PLANETS.length)] : null;
  const fill = new HemisphereLight(0x7fa8e8, 0x1a1420, 0.35);
  if (p) fill.groundColor.setRGB(p.air[0] * 0.5, p.air[1] * 0.5, p.air[2] * 0.5);
  group.add(sun, fill);

  const sprite = new Mesh(
    new PlaneGeometry(1, 1),
    new ShaderMaterial({
      transparent: true, depthWrite: false, blending: AdditiveBlending,
      vertexShader: `varying vec2 vUv; void main() { vUv = uv * 2.0 - 1.0; vec4 mv = modelViewMatrix * vec4(0.0, 0.0, 0.0, 1.0); mv.xy += position.xy * 1500.0; gl_Position = projectionMatrix * mv; }`,
      fragmentShader: `varying vec2 vUv; void main() { float r = length(vUv);
        float disc = smoothstep(0.05, 0.035, r) * 12.0;
        float glow = exp(-r * 9.0) * 1.1 + exp(-abs(vUv.y) * 90.0) * exp(-abs(vUv.x) * 5.0) * 0.4;
        gl_FragColor = vec4(vec3(1.0, 0.88, 0.7) * (disc + glow) * smoothstep(1.0, 0.7, r), 1.0); }`,
    })
  );
  sprite.position.copy(SUN_DIR).multiplyScalar(2400);
  sprite.frustumCulled = false;
  group.add(sprite);

  // --- Planet ---
  if (p) {
    const surface = new WebGLRenderTarget(quality.planet, quality.planet / 2, { type: HalfFloatType });
    surface.texture.wrapS = RepeatWrapping;
    const bake = new Mesh(
      new PlaneGeometry(2, 2),
      new ShaderMaterial({
        uniforms: {
          uL: { value: v3(p.land) }, uL2: { value: v3(p.land2) }, uS: { value: v3(p.sea) },
          uBands: { value: p.bands }, uHeat: { value: p.heat }, uCloud: { value: p.cloud },
          uOff: { value: new Vector3(rnd(6) * 30, rnd(7) * 30, rnd(8) * 30) },
        },
        vertexShader: `varying vec2 vUv; void main() { vUv = uv; gl_Position = vec4(position.xy, 0.0, 1.0); }`,
        fragmentShader: `${NOISE3}
          uniform vec3 uL, uL2, uS, uOff; uniform float uBands, uHeat, uCloud; varying vec2 vUv;
          void main() {
            float th = vUv.x * 6.2831853, ph = vUv.y * 3.1415927;
            vec3 d = vec3(-cos(th) * sin(ph), -cos(ph), sin(th) * sin(ph));
            vec3 c; float glow = 0.0;
            if (uBands > 0.5) {
              float w = fbm(d * vec3(3.0, 7.0, 3.0) + uOff) - 0.5;
              float y = d.y * 9.0 + w * 2.4 + fbm(d * 14.0 + uOff) * 0.7;
              float b = 0.5 + 0.5 * sin(y * 2.2 + uOff.x);
              c = mix(uL, uL2, b);
              c = mix(c, uS, smoothstep(0.55, 0.95, 0.5 + 0.5 * sin(y * 5.1 + 2.0)) * 0.6);
              c *= 0.85 + 0.3 * fbm(d * vec3(10.0, 50.0, 10.0) + w * 5.0);
            } else {
              vec3 q = d * 2.1 + uOff;
              float warp = fbm(q * 1.7);
              float h = fbm(q + warp * 0.8);
              float det = fbm(d * 22.0 + uOff);
              float land = smoothstep(0.49, 0.515, h + (det - 0.5) * 0.08);
              c = mix(uS * (0.7 + 0.6 * h), mix(uL, uL2, smoothstep(0.5, 0.68, h + (det - 0.5) * 0.35)) * (0.6 + 0.8 * det), land);
              c = mix(c, vec3(0.85, 0.9, 0.95), smoothstep(0.82, 0.9, abs(d.y) + (det - 0.5) * 0.25) * (1.0 - uHeat));
              float crack = 1.0 - abs(2.0 * fbm(q * 3.1 + warp) - 1.0);
              glow = uHeat * smoothstep(0.93, 0.995, crack) * smoothstep(0.35, 0.6, h);
              vec3 cw = d * 3.2 + uOff.yzx; cw += (fbm(cw) - 0.5) * 1.8;
              float cl = smoothstep(0.52, 0.76, fbm(cw * vec3(1.0, 1.7, 1.0)) + 0.1 * (det - 0.5));
              c = mix(c, vec3(0.92, 0.94, 0.97), cl * uCloud * 1.35);
            }
            gl_FragColor = vec4(c, glow);
          }`,
      })
    );
    const bakeScene = new Scene();
    bakeScene.add(bake);
    renderer.setRenderTarget(surface);
    renderer.render(bakeScene, new OrthographicCamera(-1, 1, 1, -1, 0, 1));
    renderer.setRenderTarget(null);
    bake.geometry.dispose();
    bake.material.dispose();

    const planet = new Mesh(
      new SphereGeometry(PLANET_RADIUS, 128, 64),
      new ShaderMaterial({
        uniforms: { uMap: { value: surface.texture }, uSun: { value: SUN_DIR }, uAir: { value: v3(p.air) }, uTexel: { value: 1 / quality.planet } },
        vertexShader: `varying vec2 vUv; varying vec3 vN, vW; void main() { vUv = uv; vN = normalize(mat3(modelMatrix) * normal); vec4 w = modelMatrix * vec4(position, 1.0); vW = w.xyz; gl_Position = projectionMatrix * viewMatrix * w; }`,
        fragmentShader: `uniform sampler2D uMap; uniform vec3 uSun, uAir; uniform float uTexel; varying vec2 vUv; varying vec3 vN, vW;
          void main() {
            vec3 n = normalize(vN), v = normalize(cameraPosition - vW);
            vec4 t = texture2D(uMap, vUv);
            float e = dot(texture2D(uMap, vUv + vec2(uTexel * 1.5, 0.0)).rgb - t.rgb, vec3(0.4));
            float l = dot(n, uSun);
            float day = smoothstep(-0.08, 0.35, l);
            vec3 c = t.rgb * (day * max(0.0, 0.08 + l + clamp(e * 1.2, -0.25, 0.25))) * 0.42;
            float rim = pow(1.0 - max(dot(n, v), 0.0), 3.2);
            c = mix(c, uAir * day * 0.5, rim * 0.85);
            c += uAir * rim * smoothstep(-0.35, 0.2, l) * 0.2;
            c += vec3(1.0, 0.3, 0.05) * t.a * 0.7;
            gl_FragColor = vec4(c, 1.0);
          }`,
      })
    );
    const air = new Mesh(
      new SphereGeometry(PLANET_RADIUS * 1.05, 96, 48),
      new ShaderMaterial({
        transparent: true, depthWrite: false, side: BackSide, blending: AdditiveBlending,
        uniforms: { uSun: { value: SUN_DIR }, uAir: { value: v3(p.air) } },
        vertexShader: `varying vec3 vN, vW; void main() { vN = normalize(mat3(modelMatrix) * normal); vec4 w = modelMatrix * vec4(position, 1.0); vW = w.xyz; gl_Position = projectionMatrix * viewMatrix * w; }`,
        fragmentShader: `uniform vec3 uSun, uAir; varying vec3 vN, vW;
          void main() { vec3 n = normalize(vN), v = normalize(vW - cameraPosition);
            float r = max(dot(n, v), 0.0); float a = pow(smoothstep(0.0, 0.33, r), 3.0);
            gl_FragColor = vec4(uAir * a * smoothstep(-0.4, 0.45, dot(n, uSun)) * 0.75, 1.0); }`,
      })
    );
    const world = new Group();
    world.add(planet);
    // Tilted so the poles, where the map pinches, face away from the battle.
    world.rotation.set(-0.6, rnd(9) * 6.28, 0);
    world.position.copy(PLANET_POS);
    air.position.copy(PLANET_POS);
    group.add(world, air);
    group.userData.spin = world;
    cleanup.push(() => surface.dispose());
  }

  // --- Dust motes that give the camera something to move past ---
  const N = 700;
  const dust = new Float32Array(N * 3);
  for (let i = 0; i < N * 3; i++) dust[i] = hash(i, 77);
  const dg = new BufferGeometry();
  dg.setAttribute("position", new BufferAttribute(dust, 3));
  const motes = new Points(
    dg,
    new ShaderMaterial({
      transparent: true, depthWrite: false, blending: AdditiveBlending,
      uniforms: { uPxH: { value: 720 } },
      vertexShader: `uniform float uPxH; varying float vA;
        void main() {
          vec3 p = cameraPosition + (fract(position - cameraPosition / 90.0) - 0.5) * 90.0;
          vec4 mv = viewMatrix * vec4(p, 1.0);
          float d = -mv.z;
          vA = smoothstep(1.0, 8.0, d) * smoothstep(45.0, 20.0, d) * 0.35;
          gl_PointSize = clamp(uPxH * 0.05 / d, 1.0, 3.5);
          gl_Position = projectionMatrix * mv;
        }`,
      fragmentShader: `varying float vA; void main() { gl_FragColor = vec4(vec3(0.7, 0.82, 1.0) * vA * smoothstep(0.5, 0.1, length(gl_PointCoord - 0.5)), 1.0); }`,
    })
  );
  motes.frustumCulled = false;
  group.add(motes);
  scene.add(group);

  return {
    sun,
    fill,
    hasPlanet: Boolean(p),
    update(t, pxH) {
      if (group.userData.spin) group.userData.spin.rotation.y = rnd(9) * 6.28 + t * 0.004;
      motes.material.uniforms.uPxH.value = pxH;
    },
    dispose() {
      scene.remove(group);
      group.traverse((o) => {
        o.geometry?.dispose();
        o.material?.dispose();
      });
      cleanup.forEach((f) => f());
      scene.background = null;
      scene.environment = null;
    },
  };
}
