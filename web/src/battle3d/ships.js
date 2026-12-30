// Turns hull data into instanced Three.js meshes, and shades them: armour plating, lit windows,
// battle damage, turrets that follow their target, and break-up along real seams.
import {
  BufferAttribute,
  BufferGeometry,
  Color,
  DoubleSide,
  InstancedBufferAttribute,
  InstancedMesh,
  MeshDepthMaterial,
  MeshStandardMaterial,
  RGBADepthPacking,
} from "../../vendor/three.min.js";
import { buildHull } from "./hulls.js";

/** One design's geometry plus its gun, engine and size metadata. */
export function buildShip(stack, catalog, accentHex, detail) {
  const c = new Color(accentHex); // linear
  const hull = buildHull(stack.design, catalog, [c.r, c.g, c.b], detail, stack.scale);
  const g = new BufferGeometry();
  const set = (name, data, n) => g.setAttribute(name, new BufferAttribute(new Float32Array(data), n));
  set("position", hull.pos, 3);
  set("normal", hull.normal, 3);
  set("color", hull.color, 3);
  set("aMat", hull.mat, 3);
  set("aPart", hull.part, 4);
  set("aMount", hull.mount, 4);
  const { half, bubble, guns, nozzles, ranges } = hull;
  return { geometry: g, half, bubble, radius: Math.hypot(half[0], half[2]) * 0.9, guns, nozzles, ranges };
}

// Shared by the visible and the shadow pass, so both move the same way.
const MOTION_HEAD = `#include <common>
  attribute vec4 aPart;   // centre of the chunk this vertex breaks off with, random
  attribute vec4 aMount;  // turret pivot x, z; 1 when it turns; 1 / hull scale
  attribute vec4 aState;  // death age (-1 alive), damage, turret yaw, seed
  mat3 spin(vec3 a, float r) {
    float c = cos(r), s = sin(r), t = 1.0 - c;
    return mat3(t*a.x*a.x+c, t*a.x*a.y+s*a.z, t*a.x*a.z-s*a.y,
                t*a.x*a.y-s*a.z, t*a.y*a.y+c, t*a.y*a.z+s*a.x,
                t*a.x*a.z+s*a.y, t*a.y*a.z-s*a.x, t*a.z*a.z+c);
  }`;
const MOTION_BODY = `
  mat3 turn = mat3(1.0), tumble = mat3(1.0);
  vec3 fling = vec3(0.0);
  if (aMount.z > 0.5) turn = spin(vec3(0.0, 1.0, 0.0), aState.z);
  if (aState.x >= 0.0) {
    float r = fract(aPart.w * 7.31 + aState.w * 3.7);
    float r2 = fract(aPart.w * 13.7 + aState.w * 9.1);
    vec3 axis = normalize(vec3(r - 0.5, r2 - 0.5, aPart.w - 0.5) + 0.001);
    vec3 dir = normalize(aPart.xyz + axis * 1.4 + 0.001);
    // Fast burst that settles into a long drift.
    fling = dir * clamp(0.42 / aMount.w, 0.5, 1.5) * ((1.0 - exp(-aState.x * 1.7)) * (1.2 + 4.5 * r) + aState.x * (0.25 + 0.7 * r2));
    tumble = spin(axis, aState.x * (0.4 + 2.0 * r2));
  }`;
const MOTION_APPLY = `
  vec3 pivot = vec3(aMount.x, 0.0, aMount.y);
  vec3 transformed = turn * (position - pivot) + pivot;
  transformed = tumble * (transformed - aPart.xyz) + aPart.xyz + fling;`;

export function makeHullMaterial() {
  const m = new MeshStandardMaterial({ vertexColors: true, side: DoubleSide, envMapIntensity: 0.55 });
  m.onBeforeCompile = (sh) => {
    sh.vertexShader = sh.vertexShader
      .replace(
        "#include <common>",
        `${MOTION_HEAD}
        attribute vec3 aMat;
        varying vec3 vMat, vLocal, vFace;
        varying vec4 vState;`
      )
      .replace("#include <beginnormal_vertex>", `${MOTION_BODY}\n vec3 objectNormal = tumble * turn * normal;`)
      .replace(
        "#include <begin_vertex>",
        `${MOTION_APPLY}
        vLocal = position * aMount.w;
        vFace = normal;
        vMat = aMat;
        vState = aState;`
      );
    sh.fragmentShader = sh.fragmentShader
      .replace(
        "#include <common>",
        `#include <common>
        varying vec3 vMat, vLocal, vFace;
        varying vec4 vState;
        float h31(vec3 p) { p = fract(p * vec3(.1031, .1030, .0973)); p += dot(p, p.yzx + 33.33); return fract((p.x + p.y) * p.z); }
        float h2(vec2 p) { return h31(vec3(p, 1.7)); }
        float n2(vec2 p) {
          vec2 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
          return mix(mix(h2(i), h2(i + vec2(1,0)), f.x), mix(h2(i + vec2(0,1)), h2(i + vec2(1,1)), f.x), f.y);
        }
        float n3(vec3 p) {
          vec3 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
          return mix(mix(mix(h31(i), h31(i + vec3(1,0,0)), f.x), mix(h31(i + vec3(0,1,0)), h31(i + vec3(1,1,0)), f.x), f.y),
                     mix(mix(h31(i + vec3(0,0,1)), h31(i + vec3(1,0,1)), f.x), mix(h31(i + vec3(0,1,1)), h31(i + vec3(1,1,1)), f.x), f.y), f.z);
        }`
      )
      .replace(
        "#include <color_fragment>",
        `#include <color_fragment>
        // Staggered armour strakes with hairline joints and weathering, fading out before they shimmer.
        vec3 an = abs(vFace);
        vec2 puv = an.y > max(an.x, an.z) ? vLocal.xz : (an.x > an.z ? vLocal.zy : vLocal.xy);
        float px = max(length(fwidth(puv)), 1e-5);
        float plated = step(vMat.z, 0.05) * step(0.18, vMat.x);
        vec2 st = puv * vec2(7.0, 16.0);
        st.x += mod(floor(st.y), 2.0) * 0.5;
        float tone = h2(floor(st));
        vec2 edge = min(fract(st), 1.0 - fract(st));
        float groove = max(1.0 - smoothstep(0.004, 0.03, edge.x), 1.0 - smoothstep(0.006, 0.05, edge.y)) * smoothstep(0.02, 0.004, px);
        vec2 sb = puv * vec2(16.0, 32.0) + vec2(tone * 0.31, 0.0);
        vec2 sbe = min(fract(sb), 1.0 - fract(sb));
        groove += max(1.0 - smoothstep(0.003, 0.03, sbe.x), 1.0 - smoothstep(0.004, 0.04, sbe.y)) * 0.32 * step(0.42, tone) * smoothstep(0.01, 0.002, px);
        groove = clamp(groove, 0.0, 1.0) * plated;
        float grime = n2(puv * 11.0 + vec2(3.1, 1.7));
        float grain = n2(puv * vec2(36.0, 10.0));
        diffuseColor.rgb *= (1.0 + ((tone - 0.5) * 0.3 + (grain - 0.5) * 0.1 - (grime - 0.5) * 0.22) * plated) * (1.0 - 0.45 * groove);
        // Battle damage: scorching that spreads with lost armour, embers at its edge.
        float dmg = max(vState.y, vState.x >= 0.0 ? 1.0 : 0.0);
        float burn = 1.0, scorch = 0.0, ember = 0.0;
        if (dmg > 0.0) {
          burn = n3(vLocal * 4.6 + vState.w * 31.0) * 0.65 + n3(vLocal * 14.0 + vState.w * 17.0) * 0.35;
          float reach = 0.16 + dmg * (vState.x >= 0.0 ? 0.52 : 0.3);
          scorch = smoothstep(burn - 0.02, burn + 0.2, reach) * smoothstep(0.0, 0.15, dmg);
          if (dmg > 0.1) ember = smoothstep(0.016, 0.0, abs(burn - reach + 0.02)) * smoothstep(0.1, 0.5, dmg) * smoothstep(0.35, 0.7, n3(vLocal * 6.0 + 9.0));
        }
        diffuseColor.rgb *= mix(1.0, 0.22, scorch);
        if (vState.x > 2.0) {
          float gone = (vState.x - 2.0) / 4.5;
          if (burn < gone) discard;
          ember += smoothstep(gone + 0.05, gone, burn) * 0.6;
        }`
      )
      .replace("#include <roughnessmap_fragment>", "float roughnessFactor = clamp(vMat.y + ((tone - 0.5) * 0.18 + (grime - 0.5) * 0.2 + groove * 0.26) * plated + scorch * 0.2, 0.2, 0.95);")
      .replace("#include <metalnessmap_fragment>", "float metalnessFactor = vMat.x * (1.0 - scorch);")
      .replace(
        "#include <emissivemap_fragment>",
        `#include <emissivemap_fragment>
        float power = vState.x >= 0.0 ? max(0.0, 1.0 - vState.x * 1.6) : 1.0;
        totalEmissiveRadiance += vColor.rgb * vMat.z * power;
        // Clusters of portholes along the flanks.
        vec2 wc = puv * vec2(44.0, 68.0);
        vec2 wf = fract(wc) - 0.5;
        float lit = smoothstep(0.3, 0.1, abs(wf.x)) * smoothstep(0.24, 0.08, abs(wf.y));
        if (lit > 0.0) lit *= step(0.6, n2(puv * 4.5)) * step(0.8, h2(floor(wc)));
        lit *= (1.0 - smoothstep(0.38, 0.62, an.y)) * plated * smoothstep(0.03, 0.006, px);
        totalEmissiveRadiance += vec3(1.0, 0.82, 0.5) * lit * 1.6 * power * (1.0 - scorch);
        totalEmissiveRadiance += vec3(1.0, 0.33, 0.06) * ember * (vState.x >= 0.0 ? 3.5 * exp(-vState.x * 0.45) : 1.3);
        if (vState.x >= 0.0) totalEmissiveRadiance += vec3(1.0, 0.42, 0.12) * 2.2 * exp(-vState.x * 5.0);`
      );
  };
  return m;
}

/** Shadow pass that follows the same turret and break-up motion. */
export function makeHullShadowMaterial() {
  const m = new MeshDepthMaterial({ depthPacking: RGBADepthPacking, side: DoubleSide });
  m.onBeforeCompile = (sh) => {
    sh.vertexShader = sh.vertexShader.replace("#include <common>", MOTION_HEAD).replace("#include <begin_vertex>", `${MOTION_BODY}${MOTION_APPLY}`);
  };
  return m;
}

export function makeHullMesh(ship, count, material, shadowMaterial) {
  const g = ship.geometry;
  const state = new InstancedBufferAttribute(new Float32Array(count * 4), 4);
  g.setAttribute("aState", state);
  const mesh = new InstancedMesh(g, material, count);
  mesh.frustumCulled = false;
  mesh.userData.state = state;
  if (shadowMaterial) {
    mesh.castShadow = true;
    mesh.receiveShadow = true;
    mesh.customDepthMaterial = shadowMaterial;
  }
  return mesh;
}
