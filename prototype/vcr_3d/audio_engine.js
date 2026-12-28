/* Physically grounded procedural stereo WebAudio synthesizer for the 3D Battle VCR.
 * Designed for military hard-sci-fi foley (hull-transmitted ordnance thumps, PDC bursts,
 * railgun cracks, solid-rocket ignitions, stressed steel & seismic detonations) — zero
 * cartoon laser "pew-pew" sweeps. Lazily initialized on user gesture.
 */
(function () {
  "use strict";

  window.VcrProto = window.VcrProto || {};

  function panFromGridX(gx) {
    const norm = (Number(gx ?? 4.5) - 4.5) / 4.5;
    return Math.max(-0.78, Math.min(0.78, norm * 0.72));
  }

  function makeSoftClipCurve(drive = 1.9, samples = 1024) {
    const curve = new Float32Array(samples);
    const norm = Math.tanh(drive) || 1;
    for (let i = 0; i < samples; i++) {
      const x = (i * 2) / (samples - 1) - 1;
      curve[i] = Math.tanh(x * drive) / norm;
    }
    return curve;
  }

  class AudioEngine {
    constructor() {
      this.ctx = null;
      this.master = null;
      this.wetSend = null;
      this.shaper = null;
      this.recordDest = null;
      this.whiteBuf = null;
      this.brownBuf = null;
      this.crackleBuf = null;
      this.enabled = false;
      this.volume = 0.68;
      this.activeVoices = 0;
      this.maxVoices = 26;
    }

    _clampFreq(f) {
      const maxF = this.ctx ? this.ctx.sampleRate * 0.44 : 18000;
      return Math.max(18, Math.min(maxF, f));
    }

    _safeGain(v) {
      return Math.max(0.0001, v);
    }

    ensureContext() {
      if (this.ctx) {
        if (this.ctx.state === "suspended") {
          this.ctx.resume().catch(() => {});
        }
        return true;
      }
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return false;
      const ctx = new AC();
      const sr = ctx.sampleRate;

      // Master bus: compressor -> speaker & MediaRecorder
      const comp = ctx.createDynamicsCompressor();
      comp.threshold.value = -13;
      comp.knee.value = 16;
      comp.ratio.value = 7;
      comp.attack.value = 0.004;
      comp.release.value = 0.16;

      const master = ctx.createGain();
      master.gain.value = this.enabled ? this.volume : 0;

      // Soft-clipping bus shaper for percussive ordnance punch
      const shaper = ctx.createWaveShaper();
      shaper.curve = makeSoftClipCurve(1.9);
      shaper.oversample = "2x";

      // Procedural metallic ship-hull / comms-bay impulse reverb (0.48s stereo)
      const irLen = Math.floor(sr * 0.48);
      const irBuf = ctx.createBuffer(2, irLen, sr);
      const taps = [0.007, 0.013, 0.021, 0.034];
      for (let ch = 0; ch < 2; ch++) {
        const d = irBuf.getChannelData(ch);
        let lp = 0;
        for (let i = 0; i < irLen; i++) {
          const t = i / sr;
          const env = Math.exp(-t * 9.5);
          const raw = (Math.random() * 2 - 1) * env * 0.35;
          lp = lp * 0.62 + raw * 0.38; // lowpass ~2.6 kHz feel
          d[i] = lp;
        }
        for (const tp of taps) {
          const idx = Math.floor((tp + ch * 0.0018) * sr);
          if (idx < irLen) d[idx] += (ch === 0 ? 0.52 : -0.46) * Math.exp(-tp * 14);
        }
      }
      const convolver = ctx.createConvolver();
      convolver.buffer = irBuf;
      const wetGain = ctx.createGain();
      wetGain.gain.value = 0.14;
      const wetSend = ctx.createGain();
      wetSend.gain.value = 1.0;

      const recordDest = ctx.createMediaStreamDestination();
      master.connect(comp);
      wetSend.connect(convolver);
      convolver.connect(wetGain);
      wetGain.connect(comp);
      comp.connect(ctx.destination);
      comp.connect(recordDest);

      // Pre-compute 3 mono 1.8s procedural buffers: white, leaky brown turbulence, sparse arc crackle
      const len = Math.floor(sr * 1.8);
      const whiteBuf = ctx.createBuffer(1, len, sr);
      const brownBuf = ctx.createBuffer(1, len, sr);
      const crackleBuf = ctx.createBuffer(1, len, sr);
      const wd = whiteBuf.getChannelData(0);
      const bd = brownBuf.getChannelData(0);
      const cd = crackleBuf.getChannelData(0);
      let lastB = 0;
      let maxB = 0.001;
      for (let i = 0; i < len; i++) {
        const w = Math.random() * 2 - 1;
        wd[i] = w;
        lastB = (lastB + 0.028 * w) / 1.028;
        bd[i] = lastB;
        if (Math.abs(lastB) > maxB) maxB = Math.abs(lastB);
        cd[i] = Math.random() < 0.035 ? (Math.random() * 2 - 1) : (Math.random() * 2 - 1) * 0.04;
      }
      const invB = 0.88 / maxB;
      for (let i = 0; i < len; i++) bd[i] *= invB;

      this.ctx = ctx;
      this.master = master;
      this.wetSend = wetSend;
      this.shaper = shaper;
      this.recordDest = recordDest;
      this.whiteBuf = whiteBuf;
      this.brownBuf = brownBuf;
      this.crackleBuf = crackleBuf;
      return true;
    }

    setEnabled(on) {
      this.enabled = Boolean(on);
      if (this.enabled) this.ensureContext();
      if (this.master && this.ctx) {
        this.master.gain.setTargetAtTime(this.enabled ? this.volume : 0, this.ctx.currentTime, 0.02);
      }
    }

    getRecordStreamTrack() {
      if (!this.recordDest) return null;
      const tracks = this.recordDest.stream.getAudioTracks();
      return tracks[0] || null;
    }

    _makeOut(gx = 4.5, sendWet = true) {
      if (!this.ctx.createStereoPanner) return this.master;
      const p = this.ctx.createStereoPanner();
      p.pan.value = Math.max(-0.88, Math.min(0.88, panFromGridX(gx)));
      p.connect(this.master);
      if (sendWet && this.wetSend) p.connect(this.wetSend);
      return p;
    }

    _makeDriveBus(dest) {
      const sh = this.ctx.createWaveShaper();
      sh.curve = makeSoftClipCurve(1.85);
      sh.connect(dest);
      return sh;
    }

    _canPlay() {
      if (!this.enabled || !this.ctx || this.ctx.state !== "running") return false;
      return this.activeVoices < this.maxVoices;
    }

    _track(durationSec) {
      this.activeVoices += 1;
      setTimeout(() => {
        this.activeVoices = Math.max(0, this.activeVoices - 1);
      }, Math.ceil((durationSec + 0.06) * 1000));
    }

    _playNoise(buf, startAt, dur, filterType, fStart, fEnd, Q, peakGain, dest, offset = 0) {
      if (!buf) return;
      const ctx = this.ctx;
      const src = ctx.createBufferSource();
      src.buffer = buf;
      const flt = ctx.createBiquadFilter();
      flt.type = filterType;
      flt.Q.value = Q;
      flt.frequency.setValueAtTime(this._clampFreq(fStart), startAt);
      if (fEnd && fEnd !== fStart) {
        flt.frequency.exponentialRampToValueAtTime(this._clampFreq(fEnd), startAt + Math.max(0.01, dur));
      }
      const g = ctx.createGain();
      const atk = Math.min(0.012, dur * 0.16);
      g.gain.setValueAtTime(0.0001, startAt);
      g.gain.linearRampToValueAtTime(this._safeGain(peakGain), startAt + atk);
      g.gain.exponentialRampToValueAtTime(0.0001, startAt + Math.max(0.02, dur));
      src.connect(flt);
      flt.connect(g);
      g.connect(dest);
      const maxOff = Math.max(0, buf.duration - dur - 0.02);
      src.start(startAt, Math.min(offset, maxOff), Math.min(buf.duration - 0.02, dur + 0.04));
    }

    _playThump(startAt, dur, f0, f1, peakGain, dest, oscType = "sine") {
      const ctx = this.ctx;
      const osc = ctx.createOscillator();
      osc.type = oscType;
      osc.frequency.setValueAtTime(this._clampFreq(f0), startAt);
      osc.frequency.exponentialRampToValueAtTime(this._clampFreq(f1), startAt + Math.max(0.015, dur));
      const g = ctx.createGain();
      g.gain.setValueAtTime(0.0001, startAt);
      g.gain.linearRampToValueAtTime(this._safeGain(peakGain), startAt + 0.004);
      g.gain.exponentialRampToValueAtTime(0.0001, startAt + dur);
      osc.connect(g);
      g.connect(dest);
      osc.start(startAt);
      osc.stop(startAt + dur + 0.02);
    }

    /* Classic Star Wars (Ben Burtt guy-wire) dispersive metallic blaster / turbolaser bolt */
    _playBlasterBolt(startAt, fStart, fEnd, dur, peakGain, bus, out) {
      const ctx = this.ctx;
      const tEnd = startAt + Math.max(0.05, dur);

      // 1. Dispersive guy-wire pitch sweep with tracking resonant bandpass (the iconic "PYEWWW!" twang)
      const osc = ctx.createOscillator();
      osc.type = "sawtooth";
      osc.frequency.setValueAtTime(this._clampFreq(fStart), startAt);
      osc.frequency.exponentialRampToValueAtTime(this._clampFreq(fEnd), tEnd);

      // Subtle metallic inharmonic FM ring on initial attack (like a struck tensioned steel wire)
      const fmOsc = ctx.createOscillator();
      fmOsc.type = "sine";
      fmOsc.frequency.setValueAtTime(this._clampFreq(fStart * 2.76), startAt);
      fmOsc.frequency.exponentialRampToValueAtTime(this._clampFreq(fEnd * 2.1), startAt + dur * 0.55);
      const fmGain = ctx.createGain();
      fmGain.gain.setValueAtTime(fStart * 0.34, startAt);
      fmGain.gain.exponentialRampToValueAtTime(0.01, startAt + dur * 0.45);
      fmOsc.connect(fmGain);
      fmGain.connect(osc.frequency);

      const bp = ctx.createBiquadFilter();
      bp.type = "bandpass";
      bp.Q.value = 4.2;
      bp.frequency.setValueAtTime(this._clampFreq(fStart * 1.15), startAt);
      bp.frequency.exponentialRampToValueAtTime(this._clampFreq(fEnd * 1.25), tEnd);

      const g = ctx.createGain();
      g.gain.setValueAtTime(0.0001, startAt);
      g.gain.linearRampToValueAtTime(this._safeGain(peakGain), startAt + 0.004);
      g.gain.exponentialRampToValueAtTime(this._safeGain(peakGain * 0.45), startAt + dur * 0.42);
      g.gain.exponentialRampToValueAtTime(0.0001, tEnd);

      osc.connect(bp);
      bp.connect(g);
      g.connect(bus);
      osc.start(startAt);
      fmOsc.start(startAt);
      osc.stop(tEnd + 0.02);
      fmOsc.stop(tEnd + 0.02);

      // 2. Clean core sine/triangle harmonic tracking underneath for crisp vocal "pew" focus
      const core = ctx.createOscillator();
      core.type = "triangle";
      core.frequency.setValueAtTime(this._clampFreq(fStart * 0.98), startAt);
      core.frequency.exponentialRampToValueAtTime(this._clampFreq(fEnd * 0.96), tEnd);
      const cg = ctx.createGain();
      cg.gain.setValueAtTime(0.0001, startAt);
      cg.gain.linearRampToValueAtTime(this._safeGain(peakGain * 0.55), startAt + 0.005);
      cg.gain.exponentialRampToValueAtTime(0.0001, tEnd);
      core.connect(cg);
      cg.connect(out);
      core.start(startAt);
      core.stop(tEnd + 0.02);

      // 3. Sharp metallic hammer-strike attack crack
      this._playNoise(this.whiteBuf, startAt, 0.012, "bandpass", Math.min(3600, fStart * 1.4), fEnd * 2.0, 2.0, peakGain * 0.52, bus, Math.random() * 0.6);
    }

    /* Classic Star Wars blaster "pew-pew" (slight pitch variance per shot) */
    laser(gx = 4.5, pitchScale = 1) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      this._track(0.18);

      const jitter = 0.92 + Math.random() * 0.16;
      const s = Math.max(0.7, Math.min(1.4, (pitchScale || 1) * jitter));
      this._playBlasterBolt(now, 2550 * s, 255 * s, 0.145, 0.24, bus, out);
      this._playThump(now, 0.055, 155 * s, 68 * s, 0.11, bus);
    }

    /* Rapid Star Wars quad-turbolaser / X-wing rapid "pew-pew-pew-pew!" burst */
    gatling(gx = 4.5) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      this._track(0.32);

      const pitches = [1.08, 0.96, 1.04, 0.92];
      for (let i = 0; i < pitches.length; i++) {
        const t = now + i * 0.052;
        const p = pitches[i];
        this._playBlasterBolt(t, 2750 * p, 290 * p, 0.095, 0.17, bus, out);
        this._playThump(t, 0.032, 175 * p, 78 * p, 0.075, bus);
      }
    }

    /* High-voltage arc / EMP disruptor: 60/120 Hz transformer hum + sparse arc-welder crackle */
    sapper(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      this._track(0.36);

      const bp = ctx.createBiquadFilter();
      bp.type = "lowpass";
      bp.frequency.setValueAtTime(640, now);
      bp.connect(bus);
      for (const freq of [60, 120]) {
        const osc = ctx.createOscillator();
        osc.type = "sawtooth";
        osc.frequency.setValueAtTime(freq, now);
        osc.frequency.exponentialRampToValueAtTime(freq * 0.88, now + 0.28);
        const g = ctx.createGain();
        g.gain.setValueAtTime(0.0001, now);
        g.gain.linearRampToValueAtTime(freq === 60 ? 0.10 : 0.06, now + 0.018);
        g.gain.exponentialRampToValueAtTime(0.0001, now + 0.29);
        osc.connect(g);
        g.connect(bp);
        osc.start(now);
        osc.stop(now + 0.31);
      }
      this._playNoise(this.crackleBuf, now, 0.28, "bandpass", 2200, 1300, 2.4, 0.26, bus, Math.random() * 0.6);
      this._playThump(now + 0.01, 0.18, 82, 30, 0.22, bus);
    }

    /* Imperial capital heavy turbolaser: deep booming Star Wars "BWWEEWW-THOOM!" bolt */
    heavyBeam(gx = 4.5) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      this._track(0.56);

      const jitter = 0.94 + Math.random() * 0.12;
      this._playBlasterBolt(now, 1520 * jitter, 135 * jitter, 0.24, 0.28, bus, out);
      this._playThump(now, 0.42, 74, 26, 0.30, bus);
      this._playNoise(this.brownBuf, now, 0.38, "lowpass", 880, 150, 0.9, 0.22, bus, Math.random() * 0.5);
    }

    /* VLS cold-launch pneumatic tube thuds + solid-rocket motor ignition roar */
    torpSalvo(gx = 4.5, shots = 4) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const count = Math.max(2, Math.min(6, Math.round((shots || 4) / 3) + 1));
      this._track(0.42 + count * 0.04);

      for (let i = 0; i < count; i++) {
        const t = now + i * 0.032;
        this._playThump(t, 0.065, 118, 44, 0.14, out);
        const ign = t + 0.025;
        this._playNoise(this.brownBuf, ign, 0.34, "bandpass", 340, 820, 0.9, 0.14, out, Math.random() * 0.5);
        this._playNoise(this.whiteBuf, ign, 0.28, "bandpass", 720, 280, 1.3, 0.065, out, Math.random() * 0.8);
      }
    }

    /* Deflector kinetic absorption: taut thud + electrostatic snap + damped metallic modes */
    shieldHit(gx = 4.5) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      this._track(0.18);

      this._playThump(now, 0.09, 92, 36, 0.17, out);
      this._playNoise(this.crackleBuf, now, 0.11, "highpass", 1800, 1400, 1.0, 0.13, out, Math.random() * 0.7);
      for (const [f, g] of [[340, 0.048], [525, 0.036]]) {
        this._playThump(now, 0.10, f, f * 0.92, g, out);
      }
    }

    /* Hypervelocity kinetic armor impact: anvil snap + damped steel-plate ring + compartment thud */
    armorHit(gx = 4.5) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      this._track(0.24);

      this._playNoise(this.whiteBuf, now, 0.018, "bandpass", 1600, 520, 1.2, 0.28, bus, Math.random() * 0.6);
      this._playNoise(this.brownBuf, now, 0.19, "lowpass", 240, 75, 0.8, 0.26, bus, Math.random() * 0.6);
      for (const [f, g] of [[215, 0.055], [348, 0.040], [560, 0.025]]) {
        this._playThump(now, 0.095, f, f * 0.96, g, out);
      }
    }

    /* Multi-stage hull rupture & reactor detonation */
    kill(gx = 4.5, hullClass = "escort") {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      const isSb = hullClass === "starbase";
      const isCap = hullClass === "capital" || hullClass === "cruiser";
      const dur = isSb ? 1.70 : isCap ? 0.85 : 0.36;
      this._track(dur);

      // Sharp initial hull breach snap
      this._playNoise(this.whiteBuf, now, 0.024, "bandpass", 1800, 420, 1.1, isSb ? 0.34 : 0.24, bus, Math.random() * 0.5);
      // Staggered secondary munition cook-offs on capital/starbase ruptures
      if (isSb || isCap) {
        const pops = isSb ? [0.048, 0.092, 0.145, 0.215] : [0.052, 0.115];
        for (const off of pops) {
          this._playNoise(this.crackleBuf, now + off, 0.075, "bandpass", 650 + Math.random() * 800, 220, 1.0, 0.20, bus, Math.random() * 0.7);
          this._playThump(now + off, 0.14, 105 + Math.random() * 30, 32, 0.18, bus);
        }
      }
      // Deep saturated sub-bass pressure wave
      this._playThump(now, dur * 0.92, isSb ? 46 : isCap ? 64 : 95, isSb ? 17 : isCap ? 22 : 32, isSb ? 0.44 : isCap ? 0.32 : 0.22, bus);
      // Roaring brown-noise fireball
      this._playNoise(this.brownBuf, now, dur, "lowpass", isSb ? 1400 : isCap ? 980 : 680, 68, 0.8, isSb ? 0.42 : isCap ? 0.30 : 0.20, bus, Math.random() * 0.15);
      // Low stressed-steel structural groan (filtered to avoid raw synth buzz)
      if (isSb || isCap) {
        const ctx = this.ctx;
        const osc = ctx.createOscillator();
        osc.type = "sawtooth";
        osc.frequency.setValueAtTime(98, now + 0.04);
        osc.frequency.exponentialRampToValueAtTime(48, now + 0.04 + dur * 0.72);
        const lp = ctx.createBiquadFilter();
        lp.type = "lowpass";
        lp.frequency.setValueAtTime(260, now + 0.04);
        lp.frequency.exponentialRampToValueAtTime(110, now + 0.04 + dur * 0.72);
        const gg = ctx.createGain();
        gg.gain.setValueAtTime(0.0001, now + 0.04);
        gg.gain.linearRampToValueAtTime(isSb ? 0.14 : 0.075, now + 0.08);
        gg.gain.exponentialRampToValueAtTime(0.0001, now + 0.04 + dur * 0.72);
        osc.connect(lp);
        lp.connect(gg);
        gg.connect(out);
        osc.start(now + 0.04);
        osc.stop(now + 0.06 + dur * 0.72);
      }
    }

    /* Frame-shift compression boom: low intake swell -> sonic crack + gravity-wave thump */
    warpOut(gx = 4.5) {
      if (!this._canPlay()) return;
      const now = this.ctx.currentTime;
      const out = this._makeOut(gx, true);
      const bus = this._makeDriveBus(out);
      this._track(0.38);

      this._playNoise(this.brownBuf, now, 0.12, "bandpass", 75, 150, 1.8, 0.20, out, Math.random() * 0.4);
      const snap = now + 0.12;
      this._playNoise(this.whiteBuf, snap, 0.024, "bandpass", 2100, 600, 1.4, 0.26, bus, Math.random() * 0.5);
      this._playThump(snap, 0.24, 54, 24, 0.26, bus);
    }

    /* Subtle industrial capacitor flux recharge swell + relay click */
    regen(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makeOut(gx, false);
      this._track(0.28);

      const lp = ctx.createBiquadFilter();
      lp.type = "lowpass";
      lp.frequency.setValueAtTime(280, now);
      lp.connect(out);
      for (const [f, pk] of [[78, 0.045], [156, 0.024]]) {
        const osc = ctx.createOscillator();
        osc.type = "triangle";
        osc.frequency.setValueAtTime(f, now);
        osc.frequency.linearRampToValueAtTime(f * 1.03, now + 0.20);
        const g = ctx.createGain();
        g.gain.setValueAtTime(0.0001, now);
        g.gain.linearRampToValueAtTime(pk, now + 0.06);
        g.gain.exponentialRampToValueAtTime(0.0001, now + 0.22);
        osc.connect(g);
        g.connect(lp);
        osc.start(now);
        osc.stop(now + 0.24);
      }
      this._playNoise(this.whiteBuf, now + 0.005, 0.008, "highpass", 2200, 2200, 1.0, 0.05, out, Math.random() * 0.5);
    }
  }

  window.VcrProto.AudioEngine = AudioEngine;
})();
