// Battle sound, synthesised in the browser: no recordings, no downloads. The weapon, impact and
// explosion voices come from the vcr_3d prototype's audio engine.
//
// buildCues() turns a battle into a list of timed sounds. BattleAudio plays the ones each frame passes,
// placed by where they happen relative to the camera.
import { clamp, hash } from "./timeline.js";

const PER_VOLLEY = 5; // sounds a volley may make, however many shots it fires
const MAX_VOICES = 32;
const VOLUME = 0.6;

/** Every sound of the battle in time order: { t, kind, stack, gain, ... }. */
export function buildCues(tl) {
  const cues = [];
  const thin = (list, n) => (list.length <= n ? list : Array.from({ length: n }, (_, i) => list[Math.floor((i * (list.length - 1)) / (n - 1))]));
  const byFire = tl.fires.map(() => []);
  for (const s of tl.shots) byFire[s.fire].push(s);
  tl.fires.forEach((f, i) => {
    const shots = byFire[i];
    const heavy = f.look.power >= 1.15 || tl.stacks[f.a].family === "capital" || tl.stacks[f.a].family === "starbase";
    const some = thin(shots, PER_VOLLEY);
    // Bigger salvos are louder, but not in proportion.
    const loud = clamp((shots.length / some.length) ** 0.25, 1, 1.5) / Math.sqrt(some.length);
    const kind = f.torp ? "launch" : f.look.style !== "beam" ? f.look.style : heavy ? "heavyBeam" : "laser";
    for (const s of some) cues.push({ t: s.t0, kind, stack: f.a, gain: loud * 1.3, seed: s.seed });
    for (const s of thin(shots.filter((x) => x.hit), PER_VOLLEY - 1)) {
      cues.push({ t: s.t1, kind: s.shielded ? "shieldHit" : "armourHit", stack: f.b, gain: loud * (f.torp ? 1.5 : 0.8), seed: s.seed });
    }
    if (f.shieldsDown) cues.push({ t: f.impact, kind: "collapse", stack: f.b, gain: 1 });
  });
  tl.stacks.forEach((s, i) => {
    const size = s.family === "starbase" ? 3 : s.family === "capital" ? 2 : s.family === "cruiser" ? 1.5 : 1;
    if (s.family !== "starbase") cues.push({ t: s.warpIn, kind: "warp", stack: i, gain: 0.5 + size * 0.2 });
    if (s.warpOut < Infinity) cues.push({ t: s.warpOut, kind: "warp", stack: i, gain: 0.9 });
    // Ships that go up together make one bigger bang.
    let last = null;
    for (const t of s.ships.map((k) => k.deathT).filter((v) => v < Infinity).sort((a, b) => a - b)) {
      if (last && t - last.t < 0.22) last.gain = Math.min(2, last.gain + 0.15);
      else cues.push((last = { t, kind: "explosion", stack: i, gain: 1.4, size, seed: hash(i, Math.round(t * 100)) }));
    }
  });
  return cues.sort((a, b) => a.t - b.t);
}

const RANK = { explosion: 3, collapse: 2, warp: 2 };

export class BattleAudio {
  constructor() {
    this.ctx = null;
    this.cues = [];
    this.next = 0;
    this.t = 0;
    this.ends = [];
    this.on = false;
  }

  load(tl) {
    this.cues = buildCues(tl);
    this.seek(0);
  }

  /** Starts sound. Browsers only allow this in response to a click or key press. */
  start(ctx = null) {
    if (!this.ctx) {
      const Context = globalThis.AudioContext || globalThis.webkitAudioContext;
      if (!ctx && !Context) return false;
      this.ctx = ctx || new Context();
      this.build();
    }
    this.on = true;
    this.ctx.resume?.();
    this.level(VOLUME);
    return true;
  }

  stop() {
    this.on = false;
    this.level(0);
  }

  level(v) {
    this.master?.gain.setTargetAtTime(v, this.ctx.currentTime, 0.03);
  }

  build() {
    const { ctx } = this;
    const sr = ctx.sampleRate;
    const noise = (sec, fn) => {
      const buf = ctx.createBuffer(1, Math.floor(sr * sec), sr);
      fn(buf.getChannelData(0));
      return buf;
    };
    this.white = noise(2, (d) => d.forEach((_, i) => (d[i] = Math.random() * 2 - 1)));
    this.brown = noise(4, (d) => {
      let v = 0;
      let peak = 0.001;
      for (let i = 0; i < d.length; i++) {
        v = (v + 0.028 * (Math.random() * 2 - 1)) / 1.028;
        d[i] = v;
        peak = Math.max(peak, Math.abs(v));
      }
      // Meet at the ends, so it can loop without a click.
      const n = Math.floor(sr * 0.05);
      for (let i = 0; i < n; i++) d[d.length - n + i] += (d[0] - d[d.length - n + i]) * (i / n);
      d.forEach((x, i) => (d[i] = (x * 0.88) / peak));
    });
    this.crackle = noise(2, (d) => d.forEach((_, i) => (d[i] = (Math.random() * 2 - 1) * (Math.random() < 0.035 ? 1 : 0.04))));
    this.curve = new Float32Array(1024).map((_, i) => Math.tanh(((i * 2) / 1023 - 1) * 1.85) / Math.tanh(1.85));

    // voices -> bus -> muffle -> master -> limiter; with a share sent through a short reverb.
    // Explosions skip the muffling, so they stay sharp in slow motion.
    this.limiter = ctx.createDynamicsCompressor();
    Object.entries({ threshold: -13, knee: 16, ratio: 7, attack: 0.004, release: 0.16 }).forEach(([k, v]) => (this.limiter[k].value = v));
    // The limiter lets the first instant of a bang through; this rounds it off below full scale.
    const ceiling = ctx.createWaveShaper();
    ceiling.curve = new Float32Array(4097).map((_, i) => {
      const x = i / 2048 - 1;
      const over = Math.abs(x) - 0.7;
      return over <= 0 ? x : Math.sign(x) * (0.7 + 0.2 * Math.tanh(over / 0.2));
    });
    this.limiter.connect(ceiling).connect(ctx.destination);
    this.master = ctx.createGain();
    this.master.gain.value = 0;
    this.master.connect(this.limiter);
    this.muffle = ctx.createBiquadFilter();
    this.muffle.type = "lowpass";
    this.muffle.frequency.value = this.hz(20000);
    this.muffle.connect(this.master);
    this.reverb = ctx.createConvolver();
    const len = Math.floor(sr * 1.5);
    const ir = ctx.createBuffer(2, len, sr);
    for (let ch = 0; ch < 2; ch++) {
      const d = ir.getChannelData(ch);
      let low = 0;
      for (let i = 0; i < len; i++) {
        low = low * 0.7 + (Math.random() * 2 - 1) * Math.exp((-i / sr) * 4.2) * 0.3;
        d[i] = low * 0.3;
      }
    }
    this.reverb.connect(this.muffle);
    this.reverb.buffer = ir;
    this.newBus();

    const hum = ctx.createBufferSource();
    hum.buffer = this.brown;
    hum.loop = true;
    const low = ctx.createBiquadFilter();
    low.type = "lowpass";
    low.frequency.value = 95;
    const g = ctx.createGain();
    g.gain.value = 0.11;
    hum.connect(low).connect(g).connect(this.muffle);
    hum.start();
  }

  /** Voices play into buses that can be faded out and dropped when the viewer jumps elsewhere. */
  newBus() {
    const { ctx } = this;
    const old = [this.bus, this.front].filter(Boolean);
    for (const b of old) {
      b.gain.cancelScheduledValues(ctx.currentTime);
      b.gain.setTargetAtTime(0, ctx.currentTime, 0.02);
    }
    if (old.length) setTimeout(() => old.forEach((b) => b.disconnect()), 250);
    [this.bus, this.front] = [this.muffle, this.master].map((to) => {
      const bus = ctx.createGain();
      bus.connect(to);
      const send = ctx.createGain();
      send.gain.value = 0.35;
      bus.connect(send).connect(this.reverb);
      return bus;
    });
    this.ends = [];
  }

  seek(t) {
    this.t = t;
    this.next = this.cues.findIndex((c) => c.t > t);
    if (this.next < 0) this.next = this.cues.length;
    if (this.ctx) this.newBus();
  }

  /**
   * Plays everything between the last call and battle time t. `slow` is 0 at normal speed and 1 in full
   * slow motion; `hear(stack)` gives { pan, gain } from the camera.
   */
  update(t, slow, hear) {
    if (t < this.t - 0.001 || t > this.t + 1) this.seek(t);
    this.t = t;
    const due = [];
    while (this.next < this.cues.length && this.cues[this.next].t <= t) due.push(this.cues[this.next++]);
    if (!this.on || !this.ctx || this.ctx.state !== "running") return;
    const open = this.hz(20000);
    this.muffle.frequency.setTargetAtTime(open * (900 / open) ** clamp(slow, 0, 1), this.ctx.currentTime, 0.06);
    for (const c of due) this.play(c, this.ctx.currentTime + 0.005, hear(c.stack), 1 + slow);
  }

  play(cue, at, { pan, gain }, stretch = 1) {
    this.ends = this.ends.filter((e) => e > at);
    const room = MAX_VOICES - (RANK[cue.kind] ? 0 : 8); // keep some voices free for the big moments
    if (this.ends.length >= room) return;
    const big = cue.kind === "explosion";
    const bus = big ? this.front : this.bus;
    if (big) {
      // Everything else makes way for a moment.
      this.bus.gain.setTargetAtTime(0.35, at, 0.015);
      this.bus.gain.setTargetAtTime(1, at + 0.35 * stretch, 0.2);
    }
    const out = this.ctx.createGain();
    out.gain.value = cue.gain * gain;
    const panner = this.ctx.createStereoPanner?.();
    if (panner) {
      panner.pan.value = clamp(pan, -0.85, 0.85);
      out.connect(panner).connect(bus);
    } else out.connect(bus);
    const drive = this.ctx.createWaveShaper();
    drive.curve = this.curve;
    drive.connect(out);
    this.ends.push(at + this[cue.kind](at, { out, drive, stretch, seed: cue.seed ?? 0.5, size: cue.size ?? 1 }));
  }

  // ---- Building blocks ---------------------------------------------------------------------------

  hz(f) {
    return clamp(f, 18, this.ctx.sampleRate * 0.44);
  }

  noise(buf, at, dur, type, f0, f1, q, peak, dest) {
    const { ctx } = this;
    const src = ctx.createBufferSource();
    src.buffer = buf;
    src.loop = true;
    const filter = ctx.createBiquadFilter();
    filter.type = type;
    filter.Q.value = q;
    filter.frequency.setValueAtTime(this.hz(f0), at);
    filter.frequency.exponentialRampToValueAtTime(this.hz(f1), at + dur);
    const g = ctx.createGain();
    g.gain.setValueAtTime(0.0001, at);
    g.gain.linearRampToValueAtTime(peak, at + Math.min(0.012, dur * 0.16));
    g.gain.exponentialRampToValueAtTime(0.0001, at + dur);
    src.connect(filter).connect(g).connect(dest);
    src.start(at, Math.random() * (buf.duration - 0.1));
    src.stop(at + dur + 0.02);
  }

  tone(at, dur, f0, f1, peak, dest, type = "sine", attack = 0.004) {
    const { ctx } = this;
    const osc = ctx.createOscillator();
    osc.type = type;
    osc.frequency.setValueAtTime(this.hz(f0), at);
    osc.frequency.exponentialRampToValueAtTime(this.hz(f1), at + dur);
    const g = ctx.createGain();
    g.gain.setValueAtTime(0.0001, at);
    g.gain.linearRampToValueAtTime(peak, at + attack);
    g.gain.exponentialRampToValueAtTime(0.0001, at + dur);
    osc.connect(g).connect(dest);
    osc.start(at);
    osc.stop(at + dur + 0.02);
    return osc;
  }

  /** The struck-guy-wire blaster bolt: a falling, ringing sweep with a clean core and a hammer crack. */
  bolt(at, f0, f1, dur, peak, { out, drive }) {
    const { ctx } = this;
    const band = ctx.createBiquadFilter();
    band.type = "bandpass";
    band.Q.value = 4.2;
    band.frequency.setValueAtTime(this.hz(f0 * 1.15), at);
    band.frequency.exponentialRampToValueAtTime(this.hz(f1 * 1.25), at + dur);
    band.connect(drive);
    const wire = this.tone(at, dur, f0, f1, peak, band, "sawtooth");
    const ring = ctx.createOscillator();
    ring.frequency.setValueAtTime(this.hz(f0 * 2.76), at);
    ring.frequency.exponentialRampToValueAtTime(this.hz(f1 * 2.1), at + dur * 0.55);
    const depth = ctx.createGain();
    depth.gain.setValueAtTime(f0 * 0.34, at);
    depth.gain.exponentialRampToValueAtTime(0.01, at + dur * 0.45);
    ring.connect(depth).connect(wire.frequency);
    ring.start(at);
    ring.stop(at + dur);
    this.tone(at, dur, f0 * 0.98, f1 * 0.96, peak * 0.55, out, "triangle", 0.005);
    this.noise(this.white, at, 0.02, "bandpass", Math.min(3600, f0 * 1.4), f1 * 2, 2, peak * 0.52, drive);
  }

  /** The "pew": a pure whistle that drops fast, then settles, with a faint echo just behind it. */
  pew(at, f0, f1, dur, peak, dest) {
    const { ctx } = this;
    for (const [delay, share] of [[0, 1], [0.07, 0.3]]) {
      const t = at + delay;
      const osc = ctx.createOscillator();
      osc.type = "triangle";
      osc.frequency.setValueAtTime(this.hz(f0), t);
      osc.frequency.setTargetAtTime(f1, t, dur * 0.24);
      const g = ctx.createGain();
      g.gain.setValueAtTime(0.0001, t);
      g.gain.linearRampToValueAtTime(peak * share, t + 0.004);
      g.gain.setTargetAtTime(0.0001, t + dur * 0.45, dur * 0.16);
      osc.connect(g).connect(dest);
      osc.start(t);
      osc.stop(t + dur * 1.3);
    }
  }

  // ---- Voices: each schedules itself at `at` and returns how long it lasts --------------------------

  laser(at, v) {
    const k = 0.92 + v.seed * 0.16;
    this.bolt(at, 2550 * k, 255 * k, 0.145 * v.stretch, 0.24, v);
    this.pew(at, 3900 * k, 420 * k, 0.2 * v.stretch, 0.2, v.out);
    this.tone(at, 0.055, 155 * k, 68 * k, 0.11, v.drive);
    return 0.3 * v.stretch;
  }

  heavyBeam(at, v) {
    const k = 0.94 + v.seed * 0.12;
    this.bolt(at, 1520 * k, 135 * k, 0.24 * v.stretch, 0.28, v);
    this.pew(at, 2700 * k, 240 * k, 0.28 * v.stretch, 0.2, v.out);
    this.tone(at, 0.42 * v.stretch, 74, 26, 0.3, v.drive);
    this.noise(this.brown, at, 0.38 * v.stretch, "lowpass", 880, 150, 0.9, 0.22, v.drive);
    return 0.45 * v.stretch;
  }

  gatling(at, v) {
    [1.08, 0.96, 1.04, 0.92].forEach((k, i) => {
      const t = at + i * 0.052 * v.stretch;
      this.bolt(t, 2750 * k, 290 * k, 0.095, 0.17, v);
      this.pew(t, 4300 * k, 700 * k, 0.09, 0.09, v.out);
      this.tone(t, 0.032, 175 * k, 78 * k, 0.075, v.drive);
    });
    return 0.32 * v.stretch;
  }

  sapper(at, v) {
    const low = this.ctx.createBiquadFilter();
    low.type = "lowpass";
    low.frequency.value = 640;
    low.connect(v.drive);
    this.tone(at, 0.29 * v.stretch, 60, 53, 0.1, low, "sawtooth", 0.018);
    this.tone(at, 0.29 * v.stretch, 120, 106, 0.06, low, "sawtooth", 0.018);
    this.noise(this.crackle, at, 0.28 * v.stretch, "bandpass", 2200, 1300, 2.4, 0.26, v.drive);
    this.tone(at + 0.01, 0.18, 82, 30, 0.22, v.drive);
    return 0.32 * v.stretch;
  }

  /** Torpedo launch: a thud from the tube, then the motor lights and hisses away. */
  launch(at, v) {
    const k = 0.9 + v.seed * 0.2;
    this.tone(at, 0.075, 118 * k, 44, 0.2, v.out);
    const burn = 0.4 * v.stretch;
    this.noise(this.brown, at + 0.025, burn, "bandpass", 340 * k, 820 * k, 0.9, 0.36, v.out);
    this.noise(this.white, at + 0.025, burn * 0.85, "bandpass", 1100 * k, 320, 1.3, 0.085, v.out);
    const hiss = 0.75 * v.stretch;
    this.noise(this.white, at + 0.03, hiss, "bandpass", 6800 * k, 3000 * k, 0.7, 0.13, v.out);
    return hiss + 0.05;
  }

  shieldHit(at, v) {
    this.tone(at, 0.09, 92, 36, 0.17, v.out);
    this.noise(this.crackle, at, 0.13 * v.stretch, "highpass", 1800, 1400, 1, 0.13, v.out);
    this.tone(at, 0.22 * v.stretch, 340 + v.seed * 60, 313, 0.05, v.out);
    this.tone(at, 0.16 * v.stretch, 525 + v.seed * 80, 480, 0.036, v.out);
    return 0.24 * v.stretch;
  }

  armourHit(at, v) {
    this.noise(this.white, at, 0.022, "bandpass", 1600, 520, 1.2, 0.28, v.drive);
    this.noise(this.brown, at, 0.22 * v.stretch, "lowpass", 260, 75, 0.8, 0.3, v.drive);
    for (const [f, g] of [[215, 0.055], [348, 0.04], [560, 0.025]]) this.tone(at, 0.12, f * (0.94 + v.seed * 0.12), f * 0.9, g, v.out);
    return 0.24 * v.stretch;
  }

  /** Shields failing: the field whines down and shatters. */
  collapse(at, v) {
    this.tone(at, 0.55 * v.stretch, 920, 70, 0.1, v.out, "triangle", 0.01);
    this.tone(at, 0.5 * v.stretch, 1390, 95, 0.05, v.out, "sine", 0.01);
    this.noise(this.crackle, at, 0.6 * v.stretch, "bandpass", 3800, 900, 0.9, 0.3, v.out);
    this.tone(at, 0.3, 80, 28, 0.25, v.out);
    return 0.65 * v.stretch;
  }

  explosion(at, { out, drive, stretch, size, seed }) {
    const dur = (0.35 + size * 0.42) * (0.6 + 0.4 * stretch);
    const deep = 95 - size * 17;
    this.noise(this.white, at, 0.028, "bandpass", 1800, 420, 1.1, 0.22 + size * 0.04, drive);
    // Munitions cooking off after the first blast.
    for (let i = 1; i < size * 2; i++) {
      const t = at + i * 0.075 * stretch * (0.7 + 0.6 * hash(Math.round(seed * 1e6), i));
      this.noise(this.crackle, t, 0.09, "bandpass", 650 + 800 * hash(Math.round(seed * 1e6), i, 2), 220, 1, 0.2, drive);
      this.tone(t, 0.16, 105 + 30 * hash(Math.round(seed * 1e6), i, 3), 32, 0.18, drive);
    }
    this.tone(at, dur, deep, deep * 0.35, 0.16 + size * 0.09, drive);
    // The boom: one layer felt on big speakers, and one high enough for a laptop or phone to play.
    this.tone(at, dur * 1.3, 62 - size * 5, 27, 0.3 + size * 0.06, out, "sine", 0.012);
    this.tone(at, 0.5 + size * 0.15, 150 - size * 8, 74, 0.5 + size * 0.06, out, "triangle", 0.008);
    this.noise(this.brown, at, dur * 1.25, "lowpass", 480 + size * 300, 60, 0.8, 0.16 + size * 0.09, drive);
    if (size >= 1.5) {
      // Hull frames giving way.
      const low = this.ctx.createBiquadFilter();
      low.type = "lowpass";
      low.frequency.setValueAtTime(260, at);
      low.frequency.exponentialRampToValueAtTime(110, at + dur);
      low.connect(out);
      this.tone(at + 0.04, dur * 0.8, 98, 48, 0.035 * size, low, "sawtooth", 0.04);
    }
    return dur * 1.3;
  }

  warp(at, { out, drive }) {
    this.noise(this.brown, at, 0.16, "bandpass", 75, 190, 1.8, 0.24, out);
    this.noise(this.white, at + 0.12, 0.03, "bandpass", 2100, 600, 1.4, 0.2, drive);
    this.tone(at + 0.12, 0.45, 62, 24, 0.3, drive);
    return 0.6;
  }
}
