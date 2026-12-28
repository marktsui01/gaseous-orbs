/* WebGL2 Cook-Torrance GGX PBR + real shadow-map renderer for Gaseous Orbs! Battle VCR.
 * Zero external assets or extensions required.
 * Features:
 *  - Real 1024x1024 directional shadow mapping with 3x3 PCF filtering (DEPTH_COMPONENT24).
 *  - Cook-Torrance GGX microfacet PBR with staggered naval hull strakes, weathering, micro-portholes,
 *    procedural space/planet environment reflections, ACES Narkowicz tone mapping & 8 dynamic combat lights.
 *  - 7-octave domain-warped procedural planet with terrain bump relief, cloud shadows & sunset terminator.
 *  - 2,200 pinpoint blackbody stars + half-res RGBA8 separable Gaussian bloom for incandescent cores only.
 */
(function () {
  "use strict";

  window.Vcr3D = window.Vcr3D || {};

  /* ==================== Minimal mat4 Math ==================== */
  function mat4Mul(a, b) {
    const out = new Float32Array(16);
    for (let c = 0; c < 4; c++) {
      for (let r = 0; r < 4; r++) {
        out[c * 4 + r] =
          a[r] * b[c * 4] +
          a[4 + r] * b[c * 4 + 1] +
          a[8 + r] * b[c * 4 + 2] +
          a[12 + r] * b[c * 4 + 3];
      }
    }
    return out;
  }

  function mat4Perspective(fovRad, aspect, near, far) {
    const f = 1 / Math.tan(fovRad * 0.5);
    const nf = 1 / (near - far);
    return new Float32Array([
      f / aspect, 0, 0, 0,
      0, f, 0, 0,
      0, 0, (far + near) * nf, -1,
      0, 0, 2 * far * near * nf, 0,
    ]);
  }

  function mat4Ortho(left, right, bottom, top, near, far) {
    const lr = 1 / (left - right);
    const bt = 1 / (bottom - top);
    const nf = 1 / (near - far);
    return new Float32Array([
      -2 * lr, 0, 0, 0,
      0, -2 * bt, 0, 0,
      0, 0, 2 * nf, 0,
      (left + right) * lr, (top + bottom) * bt, (far + near) * nf, 1,
    ]);
  }

  function mat4LookAt(eye, target, up) {
    let zx = eye[0] - target[0], zy = eye[1] - target[1], zz = eye[2] - target[2];
    const zLen = Math.hypot(zx, zy, zz) || 1;
    zx /= zLen; zy /= zLen; zz /= zLen;
    let xx = up[1] * zz - up[2] * zy;
    let xy = up[2] * zx - up[0] * zz;
    let xz = up[0] * zy - up[1] * zx;
    const xLen = Math.hypot(xx, xy, xz) || 1;
    xx /= xLen; xy /= xLen; xz /= xLen;
    const yx = zy * xz - zz * xy;
    const yy = zz * xx - zx * xz;
    const yz = zx * xy - zy * xx;
    return new Float32Array([
      xx, yx, zx, 0,
      xy, yy, zy, 0,
      xz, yz, zz, 0,
      -(xx * eye[0] + xy * eye[1] + xz * eye[2]),
      -(yx * eye[0] + yy * eye[1] + yz * eye[2]),
      -(zx * eye[0] + zy * eye[1] + zz * eye[2]),
      1,
    ]);
  }

  function mat4TRS(tx, ty, tz, rx, ry, rz, sx, sy = sx, sz = sx) {
    const cy = Math.cos(ry), sy2 = Math.sin(ry);
    const cx = Math.cos(rx), sx2 = Math.sin(rx);
    const cz = Math.cos(rz), sz2 = Math.sin(rz);
    const m00 = (cy * cz + sy2 * sx2 * sz2) * sx;
    const m10 = cx * sz2 * sx;
    const m20 = (-sy2 * cz + cy * sx2 * sz2) * sx;
    const m01 = (-cy * sz2 + sy2 * sx2 * cz) * sy;
    const m11 = cx * cz * sy;
    const m21 = (sy2 * sz2 + cy * sx2 * cz) * sy;
    const m02 = sy2 * cx * sz;
    const m12 = -sx2 * sz;
    const m22 = cy * cx * sz;
    return new Float32Array([
      m00, m10, m20, 0,
      m01, m11, m21, 0,
      m02, m12, m22, 0,
      tx, ty, tz, 1,
    ]);
  }

  function projectPoint(vp, wx, wy, wz, viewW, viewH) {
    const x = vp[0] * wx + vp[4] * wy + vp[8] * wz + vp[12];
    const y = vp[1] * wx + vp[5] * wy + vp[9] * wz + vp[13];
    const w = vp[3] * wx + vp[7] * wy + vp[11] * wz + vp[15];
    if (w <= 0.05) return null;
    const ndcX = x / w;
    const ndcY = y / w;
    return {
      x: (ndcX * 0.5 + 0.5) * viewW,
      y: (1 - (ndcY * 0.5 + 0.5)) * viewH,
      w,
    };
  }

  /* ==================== GLSL Shaders (#version 300 es) ==================== */

  const SHADOW_VS = `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 a_pos;
    uniform mat4 u_lightVP;
    uniform mat4 u_model;
    void main() {
      gl_Position = u_lightVP * u_model * vec4(a_pos, 1.0);
    }
  `;

  const SHADOW_FS = `#version 300 es
    precision mediump float;
    void main() {}
  `;

  const HULL_VS = `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 a_pos;
    layout(location = 1) in vec3 a_norm;
    layout(location = 2) in vec3 a_col;
    layout(location = 3) in vec4 a_mat; // metallic, roughness, emissive, factionTint

    uniform mat4 u_vp;
    uniform mat4 u_lightVP;
    uniform mat4 u_model;

    out vec3 v_worldPos;
    out vec3 v_localPos;
    out vec3 v_localNorm;
    out vec3 v_normal;
    out vec3 v_baseCol;
    out vec4 v_mat;
    out vec4 v_lightPos;

    void main() {
      vec4 wp = u_model * vec4(a_pos, 1.0);
      v_worldPos = wp.xyz;
      v_localPos = a_pos;
      v_localNorm = normalize(a_norm);
      v_normal = mat3(u_model) * a_norm;
      v_baseCol = a_col;
      v_mat = a_mat;
      v_lightPos = u_lightVP * wp;
      gl_Position = u_vp * wp;
    }
  `;

  const HULL_FS = `#version 300 es
    precision highp float;
    in vec3 v_worldPos;
    in vec3 v_localPos;
    in vec3 v_localNorm;
    in vec3 v_normal;
    in vec3 v_baseCol;
    in vec4 v_mat;
    in vec4 v_lightPos;

    uniform vec3 u_camPos;
    uniform vec3 u_empireCol;
    uniform vec3 u_keyDir;
    uniform vec3 u_planetBounceCol;
    uniform float u_damage;
    uniform float u_hitFlash;
    uniform float u_time;
    uniform float u_bloomPass;
    uniform float u_shadowReady;
    uniform sampler2D u_shadowTex;
    uniform vec4 u_lightPosRad[8];
    uniform vec4 u_lightColInt[8];

    out vec4 fragColor;

    const float PI = 3.14159265359;

    float hHash(vec2 p) {
      return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453123);
    }

    float vNoise(vec2 p) {
      vec2 i = floor(p);
      vec2 f = fract(p);
      f = f * f * (3.0 - 2.0 * f);
      return mix(
        mix(hHash(i), hHash(i + vec2(1.0, 0.0)), f.x),
        mix(hHash(i + vec2(0.0, 1.0)), hHash(i + vec2(1.0, 1.0)), f.x),
        f.y
      );
    }

    // Cook-Torrance GGX Microfacet BRDF
    float D_GGX(float NdotH, float rough) {
      float a = rough * rough;
      float a2 = a * a;
      float d = (NdotH * NdotH) * (a2 - 1.0) + 1.0;
      return a2 / max(PI * d * d, 0.0001);
    }

    float G_SchlickGGX(float NdotX, float rough) {
      float r = rough + 1.0;
      float k = (r * r) * 0.125;
      return NdotX / max(NdotX * (1.0 - k) + k, 0.0001);
    }

    float G_Smith(float NdotV, float NdotL, float rough) {
      return G_SchlickGGX(NdotV, rough) * G_SchlickGGX(NdotL, rough);
    }

    vec3 F_Schlick(float cosTheta, vec3 F0) {
      return F0 + (1.0 - F0) * pow(clamp(1.0 - cosTheta, 0.0, 1.0), 5.0);
    }

    float sampleShadowPCF(vec3 Ngeom, vec3 Lkey) {
      if (u_shadowReady < 0.5) return 1.0;
      vec3 proj = v_lightPos.xyz / max(0.0001, v_lightPos.w);
      proj = proj * 0.5 + 0.5;
      if (proj.x < 0.0 || proj.x > 1.0 || proj.y < 0.0 || proj.y > 1.0 || proj.z < 0.0 || proj.z > 1.0) {
        return 1.0;
      }
      float bias = max(0.0035 * (1.0 - max(dot(Ngeom, Lkey), 0.0)), 0.0012);
      float texel = 1.0 / 1024.0;
      float vis = 0.0;
      for (int y = -1; y <= 1; y++) {
        for (int x = -1; x <= 1; x++) {
          float depth = texture(u_shadowTex, proj.xy + vec2(float(x), float(y)) * texel).r;
          vis += (proj.z - bias <= depth) ? 1.0 : 0.0;
        }
      }
      return vis / 9.0;
    }

    vec3 acesFilm(vec3 x) {
      return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
    }

    void main() {
      vec3 N = normalize(v_normal) * (gl_FrontFacing ? 1.0 : -1.0);
      vec3 V = normalize(u_camPos - v_worldPos);
      vec3 Lkey = normalize(u_keyDir);

      float metallic = v_mat.x;
      float rough = clamp(v_mat.y, 0.08, 1.0);
      float emissive = v_mat.z;
      float fTint = v_mat.w;

      // Triplanar object-space UV with fine-scale staggered brick-bond naval hull strakes
      vec3 an = abs(v_localNorm);
      vec2 puv = an.y > max(an.x, an.z) ? v_localPos.xz : (an.x > an.z ? v_localPos.zy : v_localPos.xy);

      float isHullMat = step(emissive, 0.05) * step(0.18, metallic);
      vec2 strakeUv = vec2(puv.x * 7.0, puv.y * 16.0);
      float rowId = floor(strakeUv.y);
      strakeUv.x += mod(rowId, 2.0) * 0.5;
      vec2 cellA = floor(strakeUv);
      vec2 fA = fract(strakeUv);
      float pRnd = hHash(cellA);

      // Finer secondary sub-panel seam + brushed matte ceramic-titanium weathering
      vec2 subUv = vec2(puv.x * 16.0, puv.y * 32.0) + vec2(pRnd * 0.31, 0.0);
      vec2 fB = fract(subUv);
      float grain = vNoise(vec2(puv.x * 36.0, puv.y * 10.0));
      float grime = vNoise(puv * 11.0 + vec2(3.1, 1.7));

      // Ultra-thin hairline expansion joints
      float edgeX = min(fA.x, 1.0 - fA.x);
      float edgeY = min(fA.y, 1.0 - fA.y);
      float seamA = max(1.0 - smoothstep(0.004, 0.022, edgeX), 1.0 - smoothstep(0.006, 0.032, edgeY));
      float seamB = max(1.0 - smoothstep(0.003, 0.018, min(fB.x, 1.0 - fB.x)), 1.0 - smoothstep(0.004, 0.022, min(fB.y, 1.0 - fB.y)));
      float groove = clamp(seamA + seamB * 0.32 * step(0.42, pRnd), 0.0, 1.0) * isHullMat;

      float panelTone = (pRnd - 0.5) * 0.14 + (grain - 0.5) * 0.06 - (grime - 0.5) * 0.08;
      rough = clamp(rough + ((pRnd - 0.5) * 0.18 + (grime - 0.5) * 0.20 + groove * 0.26) * isHullMat, 0.20, 0.90);

      // Star-Wars-style clustered pinprick micro-window constellations along vertical/trench walls
      float sideMask = (1.0 - smoothstep(0.38, 0.62, an.y)) * isHullMat;
      float clusterMask = step(0.60, vNoise(puv * 4.5));
      vec2 winUv = puv * vec2(44.0, 68.0);
      vec2 winCell = floor(winUv);
      vec2 winF = fract(winUv) - 0.5;
      float winDot = smoothstep(0.24, 0.07, abs(winF.x)) * smoothstep(0.16, 0.05, abs(winF.y));
      float winLit = winDot * clusterMask * step(0.80, hHash(winCell)) * sideMask;

      // Restrained military tinting (primary steel stays dark slate; high-fTint livery stripes show faction color)
      vec3 empMuted = mix(vec3(dot(u_empireCol, vec3(0.30, 0.59, 0.11))), u_empireCol, 0.82);
      vec3 tinted = mix(v_baseCol, v_baseCol * empMuted * 1.38, fTint);
      tinted *= (1.0 + panelTone * isHullMat) * (1.0 - groove * 0.36);

      // Smooth localized scorched blast craters & restrained glowing hairline embers (no blocky voxels)
      float scarA = vNoise(puv * 11.0 + vec2(v_localPos.z * 3.1, v_localPos.x * 2.7));
      float scarB = vNoise(puv * 27.0 + vec2(1.9, 4.3));
      float scarField = scarA * 0.65 + scarB * 0.35;
      float burnMask = u_damage * smoothstep(0.52, 0.84, scarField);
      vec3 albedo = mix(tinted, tinted * 0.16, burnMask * 0.76);
      float ember = burnMask * (0.45 + 0.55 * sin(u_time * 13.0 + scarField * 25.0)) * smoothstep(0.76, 0.90, scarField);

      // Subtle bevel normal perturbation across hairline panel seams
      vec3 tangent = normalize(abs(N.y) > 0.9 ? cross(N, vec3(1.0, 0.0, 0.0)) : cross(N, vec3(0.0, 1.0, 0.0)));
      vec3 bitan = normalize(cross(N, tangent));
      float gx = (1.0 - smoothstep(0.0, 0.045, fA.x)) - smoothstep(0.955, 1.0, fA.x);
      float gy = (1.0 - smoothstep(0.0, 0.06, fA.y)) - smoothstep(0.94, 1.0, fA.y);
      vec3 Nb = normalize(N + (tangent * gx + bitan * gy) * 0.09 * isHullMat);

      if (u_bloomPass > 0.5) {
        vec3 emCol = tinted * max(0.0, emissive - 0.95) * 0.52;
        emCol += vec3(1.0, 0.78, 0.42) * winLit * 0.12;
        emCol += vec3(1.0, 0.40, 0.08) * ember * 0.85;
        emCol += vec3(0.95, 0.97, 1.0) * u_hitFlash * 0.42;
        fragColor = vec4(emCol, 1.0);
        return;
      }

      float NdotV = max(dot(Nb, V), 0.001);
      float NdotL = max(dot(Nb, Lkey), 0.0);
      vec3 H = normalize(Lkey + V);
      float NdotH = max(dot(Nb, H), 0.0);
      float HdotV = max(dot(H, V), 0.0);

      vec3 F0 = mix(vec3(0.04), albedo, metallic);
      float D = D_GGX(NdotH, rough);
      float G = G_Smith(NdotV, max(NdotL, 0.001), rough);
      vec3 F = F_Schlick(HdotV, F0);
      vec3 kD = (vec3(1.0) - F) * (1.0 - metallic);
      vec3 sunSpec = (D * G * F) / max(4.0 * NdotV * max(NdotL, 0.001), 0.001);

      float shadow = sampleShadowPCF(N, Lkey);
      vec3 sunRad = vec3(2.85, 2.78, 2.66);
      vec3 col = (kD * albedo / PI + sunSpec) * sunRad * NdotL * (0.14 + 0.86 * shadow);

      // Neutral orbital film vacuum ambient (less blue chrome tint!)
      col += albedo * vec3(0.068, 0.072, 0.084) * (1.0 - groove * 0.42);

      // Physically grounded environment reflection (planet albedo below + subtle neutral zenith sheen)
      vec3 R = reflect(-V, Nb);
      float planetFac = clamp(-R.y * 0.85 + 0.15, 0.0, 1.0);
      vec3 envZenith = vec3(0.065, 0.074, 0.092) + vec3(0.30, 0.31, 0.34) * pow(max(dot(R, Lkey), 0.0), 10.0);
      vec3 envPlanet = u_planetBounceCol * (0.28 + 0.42 * max(dot(vec3(0.0, -1.0, 0.0), -Lkey), 0.0));
      vec3 envCol = mix(envZenith, envPlanet, planetFac);
      vec3 Fenv = F_Schlick(NdotV, F0);
      col += envCol * Fenv * (1.0 - rough * 0.72) * 0.72;
      // Soft diffuse nadir planet-shine on underside hull plating
      col += albedo * u_planetBounceCol * clamp(-Nb.y * 0.6 + 0.25, 0.0, 1.0) * 0.22 * (1.0 - metallic * 0.45);

      // Dynamic 3D combat point lights (GGX specular + diffuse)
      for (int i = 0; i < 8; i++) {
        float rad = u_lightPosRad[i].w;
        if (rad <= 0.01) continue;
        vec3 Lvec = u_lightPosRad[i].xyz - v_worldPos;
        float dist = length(Lvec);
        if (dist >= rad) continue;
        vec3 L = Lvec / max(0.001, dist);
        float att = pow(1.0 - dist / rad, 2.0) * u_lightColInt[i].w * 1.45;
        float ld = max(dot(Nb, L), 0.0);
        if (ld <= 0.0) continue;
        vec3 hL = normalize(L + V);
        float dl = D_GGX(max(dot(Nb, hL), 0.0), rough);
        float gl2 = G_Smith(NdotV, ld, rough);
        vec3 fl = F_Schlick(max(dot(hL, V), 0.0), F0);
        vec3 sp = (dl * gl2 * fl) / max(4.0 * NdotV * ld, 0.001);
        vec3 kDl = (vec3(1.0) - fl) * (1.0 - metallic);
        col += (kDl * albedo / PI + sp) * u_lightColInt[i].rgb * att * ld;
      }

      // Emissives, micro-portholes & subtle molten crater embers
      col += tinted * emissive;
      col += vec3(1.0, 0.82, 0.46) * winLit * 0.78;
      col += vec3(1.0, 0.42, 0.09) * ember * 1.15;
      col = mix(col, vec3(1.4), u_hitFlash * 0.52);

      // ACES Narkowicz filmic tone mapping + slight sRGB lift
      vec3 mapped = acesFilm(col * 0.92);
      mapped = pow(max(mapped, vec3(0.0)), vec3(0.92));
      fragColor = vec4(mapped, 1.0);
    }
  `;

  const PLANET_VS = `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 a_pos;
    layout(location = 1) in vec3 a_norm;
    uniform mat4 u_vp;
    uniform mat4 u_model;
    out vec3 v_local;
    out vec3 v_worldPos;
    out vec3 v_normal;
    void main() {
      v_local = normalize(a_pos);
      vec4 wp = u_model * vec4(a_pos, 1.0);
      v_worldPos = wp.xyz;
      v_normal = normalize(mat3(u_model) * a_norm);
      gl_Position = u_vp * wp;
    }
  `;

  const PLANET_FS = `#version 300 es
    precision highp float;
    in vec3 v_local;
    in vec3 v_worldPos;
    in vec3 v_normal;
    uniform vec3 u_camPos;
    uniform vec3 u_keyDir;
    uniform vec3 u_oceanCol;
    uniform vec3 u_landCol;
    uniform vec3 u_atmoCol;
    uniform vec3 u_cityCol;
    uniform float u_time;
    uniform float u_atmoOnly;
    uniform float u_bloomPass;
    out vec4 fragColor;

    float hash(vec3 p) {
      p = fract(p * 0.3183099 + 0.1);
      p *= 17.0;
      return fract(p.x * p.y * p.z * (p.x + p.y + p.z));
    }

    float noise(vec3 x) {
      vec3 i = floor(x);
      vec3 f = fract(x);
      f = f * f * (3.0 - 2.0 * f);
      return mix(
        mix(mix(hash(i + vec3(0,0,0)), hash(i + vec3(1,0,0)), f.x),
            mix(hash(i + vec3(0,1,0)), hash(i + vec3(1,1,0)), f.x), f.y),
        mix(mix(hash(i + vec3(0,0,1)), hash(i + vec3(1,0,1)), f.x),
            mix(hash(i + vec3(0,1,1)), hash(i + vec3(1,1,1)), f.x), f.y), f.z);
    }

    float fbm6(vec3 p) {
      float v = 0.0, a = 0.5;
      for (int i = 0; i < 6; i++) {
        v += a * noise(p);
        p = p * 2.07 + vec3(1.7, 9.2, 4.3);
        a *= 0.5;
      }
      return v;
    }

    float terrainH(vec3 p) {
      vec3 warp = vec3(
        fbm6(p * 1.9 + vec3(0.4, 2.1, 1.3)),
        fbm6(p * 1.9 + vec3(3.7, 0.8, 2.9)),
        fbm6(p * 1.9 + vec3(1.1, 4.2, 0.5))
      );
      return fbm6(p * 3.1 + (warp - 0.5) * 1.15);
    }

    void main() {
      vec3 N = normalize(v_normal);
      vec3 V = normalize(u_camPos - v_worldPos);
      vec3 L = normalize(u_keyDir);
      float ndl = dot(N, L);
      float lit = smoothstep(-0.08, 0.34, ndl);
      float ndv = max(dot(N, V), 0.0);

      if (u_atmoOnly > 0.5) {
        // Tight soft Rayleigh scattering shell with warm sunset tint along terminator
        float rimFade = pow(ndv, 2.2) * smoothstep(0.0, 0.36, ndv) * (1.0 - smoothstep(0.36, 0.88, ndv));
        float daySide = 0.14 + 0.86 * smoothstep(-0.22, 0.45, ndl);
        float twilight = exp(-pow((ndl - 0.03) * 6.5, 2.0));
        vec3 scatCol = mix(u_atmoCol, vec3(1.0, 0.52, 0.24), twilight * 0.58);
        float a = rimFade * daySide * 1.65;
        fragColor = vec4(scatCol * a, clamp(a * 0.72, 0.0, 1.0));
        return;
      }

      // Domain-warped terrain height + finite-difference relief bump normal near terminator!
      float hC = terrainH(v_local);
      float eps = 0.025;
      float hX = terrainH(normalize(v_local + vec3(eps, 0.0, 0.0)));
      float hY = terrainH(normalize(v_local + vec3(0.0, eps, 0.0)));
      float hZ = terrainH(normalize(v_local + vec3(0.0, 0.0, eps)));
      float landMask = smoothstep(0.49, 0.54, hC);
      vec3 grad = vec3(hX - hC, hY - hC, hZ - hC) / eps;
      vec3 Nbump = normalize(N - (grad - N * dot(grad, N)) * 0.24 * landMask);
      float bumpLit = smoothstep(-0.06, 0.40, dot(Nbump, L));

      // Latitude-driven biomes + high mountain snow + desert/forest blending
      float lat = abs(v_local.y);
      float mtn = smoothstep(0.58, 0.74, hC);
      vec3 shallowCol = mix(u_oceanCol, u_atmoCol * 0.62, 0.35);
      vec3 oceanFinal = mix(u_oceanCol, shallowCol, smoothstep(0.40, 0.495, hC));
      vec3 landBase = mix(u_landCol, u_landCol * vec3(1.22, 1.02, 0.76), smoothstep(0.32, 0.62, lat));
      vec3 landFinal = mix(landBase, vec3(0.48, 0.45, 0.42), mtn * 0.65);
      landFinal = mix(landFinal, vec3(0.84, 0.88, 0.92), smoothstep(0.68, 0.86, lat + mtn * 0.24));
      vec3 surf = mix(oceanFinal, landFinal, landMask);

      // Subtle ocean specular glint
      vec3 H = normalize(L + V);
      float oceanSpec = (1.0 - landMask) * pow(max(dot(N, H), 0.0), 48.0) * 0.55 * lit;

      // Swirling domain-warped cyclonic clouds + offset shadow on surface below
      vec3 cPos = v_local * 4.4 + vec3(u_time * 0.022, 0.15, -u_time * 0.015);
      vec3 cWarp = vec3(noise(cPos * 1.4), noise(cPos * 1.4 + 3.2), noise(cPos * 1.4 - 1.9));
      float nCloud = fbm6(cPos + (cWarp - 0.5) * 1.25);
      float nCloudSh = fbm6(cPos + L * 0.065 + (cWarp - 0.5) * 1.25);
      float cloud = smoothstep(0.50, 0.84, nCloud) * 0.58;
      float cloudShadow = smoothstep(0.50, 0.84, nCloudSh) * 0.34 * (1.0 - cloud * 0.7);
      surf *= (1.0 - cloudShadow);

      // Sunset scattering band right along the day/night terminator
      float sunset = exp(-pow((ndl - 0.02) * 7.5, 2.0));
      vec3 sunCol = mix(vec3(1.02, 0.99, 0.94), vec3(1.18, 0.56, 0.28), sunset * 0.62);
      vec3 col = surf * (0.014 + mix(bumpLit, lit, 0.28) * sunCol) + vec3(oceanSpec * 0.75);
      col = mix(col, vec3(0.84, 0.88, 0.92) * (0.02 + lit * sunCol), cloud);

      // Tight coastal night-side city light clusters
      float night = smoothstep(0.06, -0.20, ndl);
      float coast = landMask * (1.0 - smoothstep(0.52, 0.62, hC));
      float cityN = noise(v_local * 34.0) * noise(v_local * 14.0 + 4.1);
      float cities = night * (coast * 1.3 + landMask * 0.45) * smoothstep(0.46, 0.66, cityN) * (1.0 - cloud * 0.85);
      col += u_cityCol * cities * 1.15;

      // Subtle inner Rayleigh rim glow
      float fres = pow(1.0 - ndv, 4.2);
      col += mix(u_atmoCol, vec3(1.0, 0.52, 0.24), sunset * 0.5) * fres * (0.12 + lit * 0.52);

      if (u_bloomPass > 0.5) {
        fragColor = vec4(u_cityCol * cities * 0.38, 1.0);
        return;
      }
      // Filmic shoulder compression so cloud decks retain soft wispy texture instead of clipping white
      vec3 pmapped = clamp((col * (2.51 * col + 0.03)) / (col * (2.43 * col + 0.59) + 0.14), 0.0, 1.0);
      fragColor = vec4(pow(max(pmapped, vec3(0.0)), vec3(0.92)), 1.0);
    }
  `;

  const UNLIT_VS = `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 a_pos;
    layout(location = 1) in vec4 a_col;
    uniform mat4 u_vp;
    out vec4 v_col;
    void main() {
      v_col = a_col;
      gl_Position = u_vp * vec4(a_pos, 1.0);
    }
  `;

  const UNLIT_FS = `#version 300 es
    precision highp float;
    in vec4 v_col;
    out vec4 fragColor;
    void main() {
      fragColor = v_col;
    }
  `;

  const STAR_VS = `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 a_pos;
    layout(location = 1) in vec4 a_col; // rgb + pinpoint size
    uniform mat4 u_vp;
    out vec3 v_col;
    void main() {
      v_col = a_col.rgb;
      gl_Position = u_vp * vec4(a_pos, 1.0);
      gl_PointSize = a_col.a;
    }
  `;

  const STAR_FS = `#version 300 es
    precision highp float;
    in vec3 v_col;
    out vec4 fragColor;
    void main() {
      vec2 d = gl_PointCoord - 0.5;
      float r = length(d) * 2.0;
      if (r > 1.0) discard;
      float a = pow(1.0 - r, 1.8);
      fragColor = vec4(v_col * a, a);
    }
  `;

  const FULL_VS = `#version 300 es
    precision highp float;
    const vec2 P[3] = vec2[3](vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    out vec2 v_uv;
    void main() {
      vec2 p = P[gl_VertexID];
      v_uv = p * 0.5 + 0.5;
      gl_Position = vec4(p, 0.0, 1.0);
    }
  `;

  const BLUR_FS = `#version 300 es
    precision highp float;
    in vec2 v_uv;
    uniform sampler2D u_tex;
    uniform vec2 u_dir;
    out vec4 fragColor;
    void main() {
      vec3 c = texture(u_tex, v_uv).rgb * 0.227027;
      c += texture(u_tex, v_uv + u_dir * 1.384615).rgb * 0.316216;
      c += texture(u_tex, v_uv - u_dir * 1.384615).rgb * 0.316216;
      c += texture(u_tex, v_uv + u_dir * 3.230769).rgb * 0.070270;
      c += texture(u_tex, v_uv - u_dir * 3.230769).rgb * 0.070270;
      fragColor = vec4(c, 1.0);
    }
  `;

  const COMP_FS = `#version 300 es
    precision highp float;
    in vec2 v_uv;
    uniform sampler2D u_tex;
    uniform float u_strength;
    out vec4 fragColor;
    void main() {
      vec3 b = texture(u_tex, v_uv).rgb * u_strength;
      fragColor = vec4(b, 1.0);
    }
  `;

  /* ==================== Helpers ==================== */
  function buildSphereIndexed(latSegs, lonSegs) {
    const pos = [], norm = [];
    for (let i = 0; i < latSegs; i++) {
      const th0 = (i / latSegs) * Math.PI;
      const th1 = ((i + 1) / latSegs) * Math.PI;
      for (let j = 0; j < lonSegs; j++) {
        const ph0 = (j / lonSegs) * Math.PI * 2;
        const ph1 = ((j + 1) / lonSegs) * Math.PI * 2;
        const pt = (th, ph) => [Math.sin(th) * Math.cos(ph), Math.cos(th), Math.sin(th) * Math.sin(ph)];
        const p0 = pt(th0, ph0), p1 = pt(th0, ph1), p2 = pt(th1, ph1), p3 = pt(th1, ph0);
        for (const v of [p0, p1, p2, p0, p2, p3]) {
          pos.push(v[0], v[1], v[2]);
          norm.push(v[0], v[1], v[2]);
        }
      }
    }
    return { pos: new Float32Array(pos), norm: new Float32Array(norm), count: latSegs * lonSegs * 6 };
  }

  function compileShader(gl, type, src) {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
      const msg = gl.getShaderInfoLog(s);
      gl.deleteShader(s);
      throw new Error(`Shader compile error: ${msg}`);
    }
    return s;
  }

  function linkProgram(gl, vsSrc, fsSrc) {
    const prog = gl.createProgram();
    gl.attachShader(prog, compileShader(gl, gl.VERTEX_SHADER, vsSrc));
    gl.attachShader(prog, compileShader(gl, gl.FRAGMENT_SHADER, fsSrc));
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
      throw new Error(`Program link error: ${gl.getProgramInfoLog(prog)}`);
    }
    return prog;
  }

  function makeFbo(gl, w, h) {
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    const fb = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    return { fb, tex, w, h };
  }

  function hexToRgb01(hex) {
    const c = String(hex || "#38bdf8").replace("#", "");
    const n = parseInt(c, 16);
    return [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
  }

  /* ==================== Main WebGL2 Scene ==================== */
  class WebGLScene {
    constructor(canvas) {
      this.canvas = canvas;
      const gl = canvas.getContext("webgl2", {
        antialias: true,
        alpha: false,
        depth: true,
        preserveDrawingBuffer: true,
      });
      if (!gl) {
        throw new Error("WebGL2 is required for the 3D Battle VCR prototype.");
      }
      this.gl = gl;
      gl.disable(gl.CULL_FACE);
      gl.enable(gl.DEPTH_TEST);

      // Programs
      this.shadowProg = linkProgram(gl, SHADOW_VS, SHADOW_FS);
      this.hullProg = linkProgram(gl, HULL_VS, HULL_FS);
      this.planetProg = linkProgram(gl, PLANET_VS, PLANET_FS);
      this.unlitProg = linkProgram(gl, UNLIT_VS, UNLIT_FS);
      this.starProg = linkProgram(gl, STAR_VS, STAR_FS);
      this.blurProg = linkProgram(gl, FULL_VS, BLUR_FS);
      this.compProg = linkProgram(gl, FULL_VS, COMP_FS);

      this.shu = {
        lightVP: gl.getUniformLocation(this.shadowProg, "u_lightVP"),
        model: gl.getUniformLocation(this.shadowProg, "u_model"),
      };
      this.hu = {
        vp: gl.getUniformLocation(this.hullProg, "u_vp"),
        lightVP: gl.getUniformLocation(this.hullProg, "u_lightVP"),
        model: gl.getUniformLocation(this.hullProg, "u_model"),
        camPos: gl.getUniformLocation(this.hullProg, "u_camPos"),
        empireCol: gl.getUniformLocation(this.hullProg, "u_empireCol"),
        keyDir: gl.getUniformLocation(this.hullProg, "u_keyDir"),
        planetBounceCol: gl.getUniformLocation(this.hullProg, "u_planetBounceCol"),
        damage: gl.getUniformLocation(this.hullProg, "u_damage"),
        hitFlash: gl.getUniformLocation(this.hullProg, "u_hitFlash"),
        time: gl.getUniformLocation(this.hullProg, "u_time"),
        bloomPass: gl.getUniformLocation(this.hullProg, "u_bloomPass"),
        shadowReady: gl.getUniformLocation(this.hullProg, "u_shadowReady"),
        shadowTex: gl.getUniformLocation(this.hullProg, "u_shadowTex"),
        lightPosRad: gl.getUniformLocation(this.hullProg, "u_lightPosRad[0]"),
        lightColInt: gl.getUniformLocation(this.hullProg, "u_lightColInt[0]"),
      };
      this.pu = {
        vp: gl.getUniformLocation(this.planetProg, "u_vp"),
        model: gl.getUniformLocation(this.planetProg, "u_model"),
        camPos: gl.getUniformLocation(this.planetProg, "u_camPos"),
        keyDir: gl.getUniformLocation(this.planetProg, "u_keyDir"),
        oceanCol: gl.getUniformLocation(this.planetProg, "u_oceanCol"),
        landCol: gl.getUniformLocation(this.planetProg, "u_landCol"),
        atmoCol: gl.getUniformLocation(this.planetProg, "u_atmoCol"),
        cityCol: gl.getUniformLocation(this.planetProg, "u_cityCol"),
        time: gl.getUniformLocation(this.planetProg, "u_time"),
        atmoOnly: gl.getUniformLocation(this.planetProg, "u_atmoOnly"),
        bloomPass: gl.getUniformLocation(this.planetProg, "u_bloomPass"),
      };
      this.uu = { vp: gl.getUniformLocation(this.unlitProg, "u_vp") };
      this.su = { vp: gl.getUniformLocation(this.starProg, "u_vp") };
      this.bu = {
        tex: gl.getUniformLocation(this.blurProg, "u_tex"),
        dir: gl.getUniformLocation(this.blurProg, "u_dir"),
      };
      this.cu = {
        tex: gl.getUniformLocation(this.compProg, "u_tex"),
        strength: gl.getUniformLocation(this.compProg, "u_strength"),
      };

      // Real 1024x1024 DEPTH_COMPONENT24 directional shadow map FBO
      this.shadowSize = 1024;
      this.shadowTex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, this.shadowTex);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.DEPTH_COMPONENT24, this.shadowSize, this.shadowSize, 0, gl.DEPTH_COMPONENT, gl.UNSIGNED_INT, null);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.NONE);
      this.shadowFbo = gl.createFramebuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFbo);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, this.shadowTex, 0);
      gl.drawBuffers([gl.NONE]);
      gl.readBuffer(gl.NONE);
      this.shadowReady = gl.checkFramebufferStatus(gl.FRAMEBUFFER) === gl.FRAMEBUFFER_COMPLETE;
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);

      // Dynamic geometry VAO/VBO for lines & volumetric VFX
      this.dynVao = gl.createVertexArray();
      this.dynVbo = gl.createBuffer();
      gl.bindVertexArray(this.dynVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.dynVbo);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 28, 0);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 28, 12);
      gl.bindVertexArray(null);

      // High-res planet UV sphere for crisp horizon silhouette
      const sph = buildSphereIndexed(48, 64);
      this.planetCount = sph.count;
      this.planetVao = gl.createVertexArray();
      gl.bindVertexArray(this.planetVao);
      const pBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, pBuf);
      gl.bufferData(gl.ARRAY_BUFFER, sph.pos, gl.STATIC_DRAW);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);
      const nBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, nBuf);
      gl.bufferData(gl.ARRAY_BUFFER, sph.norm, gl.STATIC_DRAW);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);
      gl.bindVertexArray(null);

      // 2,200 pinpoint stars with realistic blackbody color distribution
      const rng = window.Vcr3D.Ships3D.mulberry32(0x1337beef);
      const stars = [];
      for (let i = 0; i < 2200; i++) {
        const u = rng() * 2 - 1;
        const th = rng() * Math.PI * 2;
        const s = Math.sqrt(Math.max(0, 1 - u * u));
        const rad = 92 + rng() * 26;
        const t = rng();
        const mag = 0.38 + Math.pow(rng(), 1.8) * 0.62;
        let r, g, b;
        if (t > 0.88) { r = 0.74; g = 0.84; b = 1.00; }      // O/B blue-white
        else if (t > 0.62) { r = 0.96; g = 0.97; b = 1.00; } // A/F white
        else if (t > 0.30) { r = 1.00; g = 0.91; b = 0.78; } // G/K warm amber
        else { r = 1.00; g = 0.74; b = 0.56; }               // M dim red-orange
        stars.push(
          s * Math.cos(th) * rad, u * rad, s * Math.sin(th) * rad,
          r * mag, g * mag, b * mag, 1.0 + Math.pow(rng(), 2.2) * 1.3
        );
      }
      this.starCount = 2200;
      this.starVao = gl.createVertexArray();
      gl.bindVertexArray(this.starVao);
      const sBuf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, sBuf);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(stars), gl.STATIC_DRAW);
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 28, 0);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 28, 12);
      gl.bindVertexArray(null);

      this.fullVao = gl.createVertexArray();

      const S3 = window.Vcr3D.Ships3D;
      this.weapons = {
        beamHeavy: this._uploadTurret(S3.buildTurretMesh("beamHeavy")),
        beamLight: this._uploadTurret(S3.buildTurretMesh("beamLight")),
        torpHeavy: this._uploadTurret(S3.buildTurretMesh("torpHeavy")),
        torpLight: this._uploadTurret(S3.buildTurretMesh("torpLight")),
        gatling: this._uploadTurret(S3.buildTurretMesh("gatling")),
        sapper: this._uploadTurret(S3.buildTurretMesh("sapper")),
      };
      this.jammerMesh = this._uploadMesh(S3.buildJammerDish());
      this.missileMesh = this._uploadMesh(S3.buildMissile3D());
      this.wreckMesh = this._uploadMesh(S3.buildWreckChunk3D());
      this.crystalMesh = this._uploadMesh(S3.buildCrystalMesh());
      this.modelCache = new Map();

      this.viewW = 1280;
      this.viewH = 720;
      this.bloomA = null;
      this.bloomB = null;
      this.bloomRbo = null;
      this.bloomFbo = null;
      this.resize(canvas.clientWidth || 1280, canvas.clientHeight || 720, 1);

      this.lightPosRad = new Float32Array(32);
      this.lightColInt = new Float32Array(32);
    }

    _uploadMesh(mesh) {
      if (!mesh) return null;
      const gl = this.gl;
      const vao = gl.createVertexArray();
      const vbo = gl.createBuffer();
      gl.bindVertexArray(vao);
      gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
      gl.bufferData(gl.ARRAY_BUFFER, mesh.vertices, gl.STATIC_DRAW);
      const stride = 52;
      gl.enableVertexAttribArray(0);
      gl.vertexAttribPointer(0, 3, gl.FLOAT, false, stride, 0);
      gl.enableVertexAttribArray(1);
      gl.vertexAttribPointer(1, 3, gl.FLOAT, false, stride, 12);
      gl.enableVertexAttribArray(2);
      gl.vertexAttribPointer(2, 3, gl.FLOAT, false, stride, 24);
      gl.enableVertexAttribArray(3);
      gl.vertexAttribPointer(3, 4, gl.FLOAT, false, stride, 36);
      gl.bindVertexArray(null);
      return { vao, count: mesh.vertexCount, triCount: mesh.triCount };
    }

    _uploadTurret(t) {
      return { base: this._uploadMesh(t.base), barrel: this._uploadMesh(t.barrel) };
    }

    getOrBuildModel(profile) {
      const key = `${profile.hull}:${profile.engineStyle || "ion"}:${profile.weaponMode || "beam"}:${profile.hasStargate ? 1 : 0}:${profile.hasMassDriver ? 1 : 0}`;
      let entry = this.modelCache.get(key);
      if (entry) return entry;
      const raw = window.Vcr3D.Ships3D.buildShipModel(profile);
      entry = {
        body: this._uploadMesh(raw.body),
        ringOuter: this._uploadMesh(raw.ringOuter),
        ringInner: this._uploadMesh(raw.ringInner),
        turrets: raw.turrets || [],
      };
      this.modelCache.set(key, entry);
      return entry;
    }

    resize(cssW, cssH, dpr = 1) {
      const gl = this.gl;
      const w = Math.max(320, Math.round(cssW));
      const h = Math.max(240, Math.round(cssH));
      const pw = Math.round(w * dpr);
      const ph = Math.round(h * dpr);
      this.viewW = w; this.viewH = h; this.pixelW = pw; this.pixelH = ph;
      this.canvas.width = pw; this.canvas.height = ph;

      const bw = Math.max(160, Math.round(pw * 0.5));
      const bh = Math.max(120, Math.round(ph * 0.5));
      if (this.bloomA) {
        gl.deleteFramebuffer(this.bloomA.fb);
        gl.deleteTexture(this.bloomA.tex);
        gl.deleteFramebuffer(this.bloomB.fb);
        gl.deleteTexture(this.bloomB.tex);
        gl.deleteFramebuffer(this.bloomFbo);
        gl.deleteTexture(this.bloomTex);
        gl.deleteRenderbuffer(this.bloomRbo);
      }
      this.bloomA = makeFbo(gl, bw, bh);
      this.bloomB = makeFbo(gl, bw, bh);

      this.bloomTex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, this.bloomTex);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, bw, bh, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      this.bloomRbo = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, this.bloomRbo);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT16, bw, bh);
      this.bloomFbo = gl.createFramebuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.bloomTex, 0);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, this.bloomRbo);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    }

    _uploadLights(lights) {
      this.lightPosRad.fill(0);
      this.lightColInt.fill(0);
      const count = Math.min(8, lights.length);
      for (let i = 0; i < count; i++) {
        const l = lights[i];
        this.lightPosRad[i * 4] = l.x;
        this.lightPosRad[i * 4 + 1] = l.y;
        this.lightPosRad[i * 4 + 2] = l.z;
        this.lightPosRad[i * 4 + 3] = l.radius;
        this.lightColInt[i * 4] = l.r;
        this.lightColInt[i * 4 + 1] = l.g;
        this.lightColInt[i * 4 + 2] = l.b;
        this.lightColInt[i * 4 + 3] = l.intensity;
      }
    }

    _drawShipShadow(inst, timeSec) {
      const gl = this.gl;
      const model = this.getOrBuildModel(inst.profile);
      const isSb = inst.profile.hullClass === "starbase";
      const baseM = mat4TRS(inst.x, inst.y, inst.z, inst.pitch || 0, inst.yaw || 0, inst.roll || 0, inst.scale);

      gl.uniformMatrix4fv(this.shu.model, false, baseM);
      gl.bindVertexArray(model.body.vao);
      gl.drawArrays(gl.TRIANGLES, 0, model.body.count);

      if (model.ringOuter) {
        gl.uniformMatrix4fv(this.shu.model, false, mat4Mul(baseM, mat4TRS(0, 0, 0, 0, timeSec * 0.22, 0, 1)));
        gl.bindVertexArray(model.ringOuter.vao);
        gl.drawArrays(gl.TRIANGLES, 0, model.ringOuter.count);
      }
      if (model.ringInner) {
        gl.uniformMatrix4fv(this.shu.model, false, mat4Mul(baseM, mat4TRS(0, 0, 0, 0, -timeSec * 0.36, 0, 1)));
        gl.bindVertexArray(model.ringInner.vao);
        gl.drawArrays(gl.TRIANGLES, 0, model.ringInner.count);
      }
      if (inst.profile.hasJammer) {
        const jy = isSb ? 1.18 : 0.34;
        const jz = isSb ? 0 : -0.30;
        gl.uniformMatrix4fv(this.shu.model, false, mat4Mul(baseM, mat4TRS(0, jy, jz, 0, timeSec * 2.8, 0, 1)));
        gl.bindVertexArray(this.jammerMesh.vao);
        gl.drawArrays(gl.TRIANGLES, 0, this.jammerMesh.count);
      }
      if (model.turrets.length > 0) {
        const ringSpin = isSb ? -timeSec * 0.36 : 0;
        const cr = Math.cos(ringSpin), sr = Math.sin(ringSpin);
        for (let i = 0; i < model.turrets.length; i++) {
          const tp = model.turrets[i];
          const tx = tp.x * cr + tp.z * sr;
          const tz = -tp.x * sr + tp.z * cr;
          const mesh = this.weapons[tp.kind] || this.weapons.beamLight;
          const localYaw = (inst.turretYaw ?? 0) - (inst.yaw || 0);
          const localPitch = -(inst.turretPitch ?? 0.14);
          const tm = mat4Mul(baseM, mat4TRS(tx, tp.y, tz, 0, localYaw, 0, 1));
          gl.uniformMatrix4fv(this.shu.model, false, tm);
          gl.bindVertexArray(mesh.base.vao);
          gl.drawArrays(gl.TRIANGLES, 0, mesh.base.count);
          const bm = mat4Mul(tm, mat4TRS(0, tp.pivotY ?? (tp.heavy ? 0.044 : 0.032), 0.015, localPitch, 0, 0, 1));
          gl.uniformMatrix4fv(this.shu.model, false, bm);
          gl.bindVertexArray(mesh.barrel.vao);
          gl.drawArrays(gl.TRIANGLES, 0, mesh.barrel.count);
        }
      }
    }

    _drawShipInstance(inst, vp, lightVP, timeSec, bloomPass) {
      const gl = this.gl;
      const model = this.getOrBuildModel(inst.profile);
      const isSb = inst.profile.hullClass === "starbase";
      const empRgb = hexToRgb01(inst.color);
      const baseM = mat4TRS(inst.x, inst.y, inst.z, inst.pitch || 0, inst.yaw || 0, inst.roll || 0, inst.scale);

      gl.uniformMatrix4fv(this.hu.vp, false, vp);
      gl.uniformMatrix4fv(this.hu.lightVP, false, lightVP);
      gl.uniform3fv(this.hu.empireCol, empRgb);
      gl.uniform1f(this.hu.damage, inst.damage || 0);
      gl.uniform1f(this.hu.hitFlash, inst.hitFlash || 0);
      gl.uniform1f(this.hu.time, timeSec);
      gl.uniform1f(this.hu.bloomPass, bloomPass ? 1.0 : 0.0);

      gl.uniformMatrix4fv(this.hu.model, false, baseM);
      gl.bindVertexArray(model.body.vao);
      gl.drawArrays(gl.TRIANGLES, 0, model.body.count);

      if (model.ringOuter) {
        gl.uniformMatrix4fv(this.hu.model, false, mat4Mul(baseM, mat4TRS(0, 0, 0, 0, timeSec * 0.22, 0, 1)));
        gl.bindVertexArray(model.ringOuter.vao);
        gl.drawArrays(gl.TRIANGLES, 0, model.ringOuter.count);
      }
      if (model.ringInner) {
        gl.uniformMatrix4fv(this.hu.model, false, mat4Mul(baseM, mat4TRS(0, 0, 0, 0, -timeSec * 0.36, 0, 1)));
        gl.bindVertexArray(model.ringInner.vao);
        gl.drawArrays(gl.TRIANGLES, 0, model.ringInner.count);
      }
      if (inst.profile.hasJammer) {
        const jy = isSb ? 1.18 : 0.34;
        const jz = isSb ? 0 : -0.30;
        gl.uniformMatrix4fv(this.hu.model, false, mat4Mul(baseM, mat4TRS(0, jy, jz, 0, timeSec * 2.8, 0, 1)));
        gl.bindVertexArray(this.jammerMesh.vao);
        gl.drawArrays(gl.TRIANGLES, 0, this.jammerMesh.count);
      }
      if (!bloomPass && model.turrets.length > 0) {
        const ringSpin = isSb ? -timeSec * 0.36 : 0;
        const cr = Math.cos(ringSpin), sr = Math.sin(ringSpin);
        for (let i = 0; i < model.turrets.length; i++) {
          const tp = model.turrets[i];
          const tx = tp.x * cr + tp.z * sr;
          const tz = -tp.x * sr + tp.z * cr;
          const mesh = this.weapons[tp.kind] || this.weapons.beamLight;
          const localYaw = (inst.turretYaw ?? 0) - (inst.yaw || 0);
          const localPitch = -(inst.turretPitch ?? 0.14);
          const tm = mat4Mul(baseM, mat4TRS(tx, tp.y, tz, 0, localYaw, 0, 1));
          gl.uniformMatrix4fv(this.hu.model, false, tm);
          gl.bindVertexArray(mesh.base.vao);
          gl.drawArrays(gl.TRIANGLES, 0, mesh.base.count);

          const bm = mat4Mul(tm, mat4TRS(0, tp.pivotY ?? (tp.heavy ? 0.044 : 0.032), 0.015, localPitch, 0, 0, 1));
          gl.uniformMatrix4fv(this.hu.model, false, bm);
          gl.bindVertexArray(mesh.barrel.vao);
          gl.drawArrays(gl.TRIANGLES, 0, mesh.barrel.count);
        }
      }
    }

    _drawDynamic(data, mode) {
      if (!data || data.length === 0) return;
      const gl = this.gl;
      gl.bindVertexArray(this.dynVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, this.dynVbo);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.DYNAMIC_DRAW);
      gl.drawArrays(mode, 0, data.length / 7);
    }

    render(frame) {
      const gl = this.gl;
      const { eye, target, up, fovRad, planet, keyDir, timeSec, ships, props, lines, trisAdd, bloomLines, bloomTris } = frame;
      const aspect = this.viewW / Math.max(1, this.viewH);
      const proj = mat4Perspective(fovRad, aspect, 0.15, 180);
      const view = mat4LookAt(eye, target, up);
      const vp = mat4Mul(proj, view);
      this._uploadLights(frame.lights || []);
      const bounceCol = planet ? planet.atmoCol : [0.14, 0.22, 0.34];

      // Build light-space orthographic shadow matrix around frame target
      const kdLen = Math.hypot(keyDir[0], keyDir[1], keyDir[2]) || 1;
      const kdx = keyDir[0] / kdLen, kdy = keyDir[1] / kdLen, kdz = keyDir[2] / kdLen;
      const ext = frame.shadowExtent || 11.0;
      const lightEye = [target[0] + kdx * 14.0, target[1] + kdy * 14.0, target[2] + kdz * 14.0];
      const lightView = mat4LookAt(lightEye, target, [0, 1, 0]);
      const lightProj = mat4Ortho(-ext, ext, -ext, ext, -28.0, 36.0);
      const lightVP = mat4Mul(lightProj, lightView);

      // ===== PASS 0: 1024x1024 Directional Shadow Map =====
      if (this.shadowReady) {
        gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFbo);
        gl.viewport(0, 0, this.shadowSize, this.shadowSize);
        gl.enable(gl.DEPTH_TEST);
        gl.depthMask(true);
        gl.disable(gl.BLEND);
        gl.clear(gl.DEPTH_BUFFER_BIT);
        gl.useProgram(this.shadowProg);
        gl.uniformMatrix4fv(this.shu.lightVP, false, lightVP);
        for (const inst of ships) {
          this._drawShipShadow(inst, timeSec);
        }
      }

      // ===== PASS 1: Main Lit Scene =====
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, this.pixelW, this.pixelH);
      gl.clearColor(0.006, 0.009, 0.016, 1.0);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      gl.enable(gl.DEPTH_TEST);
      gl.depthMask(true);
      gl.disable(gl.BLEND);

      // 1a. Pinpoint blackbody starfield
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE);
      gl.useProgram(this.starProg);
      gl.uniformMatrix4fv(this.su.vp, false, vp);
      gl.bindVertexArray(this.starVao);
      gl.drawArrays(gl.POINTS, 0, this.starCount);
      gl.disable(gl.BLEND);
      gl.depthMask(true);

      // 1b. Domain-warped procedural 3D planet + tight Rayleigh atmosphere
      if (planet) {
        const pm = mat4TRS(planet.x, planet.y, planet.z, 0.12, timeSec * 0.025, 0.1, planet.radius);
        gl.useProgram(this.planetProg);
        gl.uniformMatrix4fv(this.pu.vp, false, vp);
        gl.uniformMatrix4fv(this.pu.model, false, pm);
        gl.uniform3fv(this.pu.camPos, eye);
        gl.uniform3fv(this.pu.keyDir, keyDir);
        gl.uniform3fv(this.pu.oceanCol, planet.oceanCol);
        gl.uniform3fv(this.pu.landCol, planet.landCol);
        gl.uniform3fv(this.pu.atmoCol, planet.atmoCol);
        gl.uniform3fv(this.pu.cityCol, planet.cityCol);
        gl.uniform1f(this.pu.time, timeSec);
        gl.uniform1f(this.pu.atmoOnly, 0.0);
        gl.uniform1f(this.pu.bloomPass, 0.0);
        gl.bindVertexArray(this.planetVao);
        gl.drawArrays(gl.TRIANGLES, 0, this.planetCount);

        const am = mat4TRS(planet.x, planet.y, planet.z, 0.12, timeSec * 0.025, 0.1, planet.radius * 1.07);
        gl.enable(gl.BLEND);
        gl.blendFunc(gl.SRC_ALPHA, gl.ONE);
        gl.depthMask(false);
        gl.uniformMatrix4fv(this.pu.model, false, am);
        gl.uniform1f(this.pu.atmoOnly, 1.0);
        gl.drawArrays(gl.TRIANGLES, 0, this.planetCount);
        gl.depthMask(true);
        gl.disable(gl.BLEND);
      }

      // 1c. Hard-sci-fi GGX PBR ships & shadow-mapped articulated turrets
      gl.useProgram(this.hullProg);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, this.shadowTex);
      gl.uniform1i(this.hu.shadowTex, 1);
      gl.uniform1f(this.hu.shadowReady, this.shadowReady ? 1.0 : 0.0);
      gl.uniform3fv(this.hu.camPos, eye);
      gl.uniform3fv(this.hu.keyDir, keyDir);
      gl.uniform3fv(this.hu.planetBounceCol, bounceCol);
      gl.uniform4fv(this.hu.lightPosRad, this.lightPosRad);
      gl.uniform4fv(this.hu.lightColInt, this.lightColInt);
      for (const inst of ships) {
        this._drawShipInstance(inst, vp, lightVP, timeSec, false);
      }

      // 1d. 3D Props (interceptors, sheared wreckage plates, subtle salvage crystals)
      if (props && props.length > 0) {
        gl.uniform1f(this.hu.damage, 0);
        gl.uniform1f(this.hu.hitFlash, 0);
        gl.uniform1f(this.hu.bloomPass, 0);
        gl.uniformMatrix4fv(this.hu.vp, false, vp);
        gl.uniformMatrix4fv(this.hu.lightVP, false, lightVP);
        for (const pr of props) {
          const mesh = pr.kind === "missile" ? this.missileMesh : pr.kind === "wreck" ? this.wreckMesh : this.crystalMesh;
          const m = mat4TRS(pr.x, pr.y, pr.z, pr.rx || 0, pr.ry || 0, pr.rz || 0, pr.scale || 1);
          gl.uniformMatrix4fv(this.hu.model, false, m);
          gl.uniform3fv(this.hu.empireCol, hexToRgb01(pr.color || "#fde68a"));
          gl.bindVertexArray(mesh.vao);
          gl.drawArrays(gl.TRIANGLES, 0, mesh.count);
        }
      }

      // 1e. Translucent tactical HUD grid & high-energy additive VFX
      gl.useProgram(this.unlitProg);
      gl.uniformMatrix4fv(this.uu.vp, false, vp);
      gl.enable(gl.BLEND);
      gl.depthMask(false);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      if (lines && lines.length) this._drawDynamic(lines, gl.LINES);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE);
      if (trisAdd && trisAdd.length) this._drawDynamic(trisAdd, gl.TRIANGLES);
      if (bloomLines && bloomLines.length) this._drawDynamic(bloomLines, gl.LINES);
      gl.depthMask(true);
      gl.disable(gl.BLEND);

      // ===== PASS 2: Half-Resolution Incandescent Bright Pass =====
      const bw = this.bloomA.w;
      const bh = this.bloomA.h;
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo);
      gl.viewport(0, 0, bw, bh);
      gl.clearColor(0, 0, 0, 1);
      gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
      gl.enable(gl.DEPTH_TEST);

      if (planet) {
        const pm = mat4TRS(planet.x, planet.y, planet.z, 0.12, timeSec * 0.025, 0.1, planet.radius);
        gl.useProgram(this.planetProg);
        gl.uniformMatrix4fv(this.pu.vp, false, vp);
        gl.uniformMatrix4fv(this.pu.model, false, pm);
        gl.uniform1f(this.pu.atmoOnly, 0.0);
        gl.uniform1f(this.pu.bloomPass, 1.0);
        gl.bindVertexArray(this.planetVao);
        gl.drawArrays(gl.TRIANGLES, 0, this.planetCount);
      }

      gl.useProgram(this.hullProg);
      gl.uniform3fv(this.hu.camPos, eye);
      for (const inst of ships) {
        this._drawShipInstance(inst, vp, lightVP, timeSec, true);
      }

      gl.useProgram(this.unlitProg);
      gl.uniformMatrix4fv(this.uu.vp, false, vp);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE);
      gl.depthMask(false);
      if (bloomTris && bloomTris.length) this._drawDynamic(bloomTris, gl.TRIANGLES);
      if (bloomLines && bloomLines.length) this._drawDynamic(bloomLines, gl.LINES);
      gl.depthMask(true);
      gl.disable(gl.BLEND);

      // ===== PASS 3: Separable Gaussian Blur =====
      gl.disable(gl.DEPTH_TEST);
      gl.bindVertexArray(this.fullVao);
      gl.useProgram(this.blurProg);
      gl.activeTexture(gl.TEXTURE0);
      gl.uniform1i(this.bu.tex, 0);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomA.fb);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomTex);
      gl.uniform2f(this.bu.dir, 1.4 / bw, 0);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomB.fb);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomA.tex);
      gl.uniform2f(this.bu.dir, 0, 1.4 / bh);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomA.fb);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomB.tex);
      gl.uniform2f(this.bu.dir, 2.4 / bw, 0);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomB.fb);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomA.tex);
      gl.uniform2f(this.bu.dir, 0, 2.4 / bh);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      // ===== PASS 4: Restrained Additive Bloom Composite =====
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.viewport(0, 0, this.pixelW, this.pixelH);
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.ONE, gl.ONE);
      gl.useProgram(this.compProg);
      gl.bindTexture(gl.TEXTURE_2D, this.bloomB.tex);
      gl.uniform1i(this.cu.tex, 0);
      gl.uniform1f(this.cu.strength, 0.28);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      gl.disable(gl.BLEND);
      gl.enable(gl.DEPTH_TEST);

      return vp;
    }
  }

  window.Vcr3D.WebGLScene = WebGLScene;
  window.Vcr3D.projectPoint = projectPoint;
  window.Vcr3D.hexToRgb01 = hexToRgb01;
})();
