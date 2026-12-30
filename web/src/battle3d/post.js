// Post-processing for slow devices. The full chain (see scene.js) copies the whole frame many times, which
// is what weak graphics chips are worst at. This one blurs a small copy for the glow, then does everything
// else in a single pass straight to the screen, aiming for the same picture.
import { HalfFloatType, ShaderPass, WebGLRenderTarget } from "../../vendor/three.min.js";

const LEVELS = 6; // glow sizes, from a quarter of the frame's width down

const vertexShader = `varying vec2 vUv; void main() { vUv = uv; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }`;

/** Limits stacked glow as LimitShader does. */
const LIMIT = `vec3 limit(vec3 c) { float m = max(c.r, max(c.g, c.b)); return m > 1.0 ? c * (1.0 + 1.1 * (1.0 - exp(-(m - 1.0) * 0.45))) / m : c; }`;

const pass = (uniforms, body, blend = {}) => {
  const p = new ShaderPass({ uniforms: { tDiffuse: { value: null }, ...uniforms }, vertexShader, fragmentShader: `uniform sampler2D tDiffuse; varying vec2 vUv; ${body}` });
  Object.assign(p.material, { depthTest: false, depthWrite: false }, blend);
  return p;
};

export class LeanPost {
  /** `grade` holds the shared look uniforms: uTime, uAspect, uFocus and uWaves. */
  constructor(renderer, scene, camera, grade) {
    Object.assign(this, { renderer, scene, camera });
    const target = (depthBuffer) => new WebGLRenderTarget(8, 8, { type: HalfFloatType, depthBuffer });
    this.frame = target(true);
    this.glow = Array.from({ length: LEVELS }, () => target(false));
    const texel = () => ({ uTexel: { value: [0, 0] } });
    // Four taps between pixels cover a 4x4 block, so small bright sparks don't flicker as they move.
    this.bright = pass(texel(), `uniform vec2 uTexel; ${LIMIT}
      vec3 take(vec2 o) { vec3 c = limit(texture2D(tDiffuse, vUv + o * uTexel).rgb); return c * smoothstep(1.0, 1.01, dot(c, vec3(0.299, 0.587, 0.114))); }
      void main() { gl_FragColor = vec4((take(vec2(-1.0)) + take(vec2(1.0, -1.0)) + take(vec2(-1.0, 1.0)) + take(vec2(1.0))) * 0.25, 1.0); }`);
    this.down = pass(texel(), `uniform vec2 uTexel;
      void main() {
        vec3 c = texture2D(tDiffuse, vUv).rgb * 4.0;
        for (int i = 0; i < 4; i++) c += texture2D(tDiffuse, vUv + (vec2(i & 1, i >> 1) * 2.0 - 1.0) * uTexel).rgb;
        gl_FragColor = vec4(c / 8.0, 1.0);
      }`);
    // Adds each blurrier level to the sharper one above it.
    this.up = pass(texel(), `uniform vec2 uTexel;
      void main() {
        vec3 c = vec3(0.0);
        for (int i = 0; i < 4; i++) {
          vec2 d = vec2(i & 1, i >> 1) * 2.0 - 1.0;
          c += texture2D(tDiffuse, vUv + d * uTexel).rgb * 2.0 + texture2D(tDiffuse, vUv + (i < 2 ? vec2(d.x, 0.0) : vec2(0.0, i == 2 ? -1.0 : 1.0)) * 2.0 * uTexel).rgb;
        }
        gl_FragColor = vec4(c / 12.0, 1.0);
      }`, { blending: 5, blendSrc: 201, blendDst: 201, transparent: true });
    // Clearing first tells the graphics chip it need not fetch what was there before.
    this.bright.clear = this.down.clear = true;
    this.final = pass({}, `uniform sampler2D tGlow; uniform float uTime, uAspect, uFocus; uniform vec4 uWaves[4]; ${LIMIT}
      float h(vec2 p) { vec3 q = fract(vec3(p.xyx) * .1031); q += dot(q, q.yzx + 33.33); return fract((q.x + q.y) * q.z); }
      void main() {
        vec2 uv = vUv;
        for (int i = 0; i < 4; i++) {
          vec4 w = uWaves[i];
          if (w.w <= 0.0) continue;
          vec2 d = (vUv - w.xy) * vec2(uAspect, 1.0);
          float r = length(d), band = (r - w.z) / (0.02 + w.z * 0.22);
          uv -= normalize(d + 1e-5) * vec2(1.0 / uAspect, 1.0) * exp(-band * band) * w.w * 0.035;
        }
        vec2 c = uv - 0.5;
        float r2 = dot(c, c);
        vec3 col = limit(texture2D(tDiffuse, uv).rgb) + texture2D(tGlow, uv).rgb * GLOW;
        col *= 1.0 - smoothstep(0.16, 0.62, r2) * (0.55 + 0.3 * uFocus);
        col = mix(col, col * vec3(0.95, 1.0, 1.07), 0.6);
        col += (h(vUv * 917.0 + fract(uTime) * 61.0) - 0.5) * 0.012;
        gl_FragColor = vec4(max(col, 0.0), 1.0);
        #include <tonemapping_fragment>
        #include <colorspace_fragment>
      }`);
    // Shared, not copied: the scene updates these every frame.
    Object.assign(this.final.uniforms, grade, { tDiffuse: { value: null }, tGlow: { value: this.glow[0].texture } });
    this.final.material.defines = { GLOW: "0.7" }; // matched by eye and average brightness to the full chain
    this.final.renderToScreen = true;
  }

  setSize(w, h) {
    this.frame.setSize(w, h);
    this.glow.forEach((t, i) => t.setSize(Math.max(2, w >> (i + 2)), Math.max(2, h >> (i + 2))));
  }

  render() {
    const { renderer, frame, glow } = this;
    const run = (p, from, to) => {
      if (p.uniforms.uTexel) p.uniforms.uTexel.value = [1 / from.width, 1 / from.height];
      p.render(renderer, to, from);
    };
    renderer.setRenderTarget(frame);
    renderer.clear();
    renderer.render(this.scene, this.camera);
    const gl = renderer.getContext();
    gl.invalidateFramebuffer(gl.FRAMEBUFFER, [gl.DEPTH_ATTACHMENT]); // depth is not needed again, so don't store it
    const auto = renderer.autoClear;
    renderer.autoClear = false;
    run(this.bright, frame, glow[0]);
    for (let i = 1; i < LEVELS; i++) run(this.down, glow[i - 1], glow[i]);
    for (let i = LEVELS - 1; i > 0; i--) run(this.up, glow[i], glow[i - 1]);
    run(this.final, frame, null);
    renderer.autoClear = auto;
  }

  dispose() {
    for (const p of [this.bright, this.down, this.up, this.final]) p.dispose();
    for (const t of [this.frame, ...this.glow]) t.dispose();
  }
}
