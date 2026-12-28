/* Zero-asset procedural stereo WebAudio synthesizer for the Battle VCR prototype.
 * Lazily initialized on user gesture and feeds both speakers and MediaRecorder audio track.
 */
(function () {
  "use strict";

  window.VcrProto = window.VcrProto || {};

  function panFromGridX(gx) {
    const norm = (Number(gx ?? 4.5) - 4.5) / 4.5;
    return Math.max(-0.78, Math.min(0.78, norm * 0.72));
  }

  class AudioEngine {
    constructor() {
      this.ctx = null;
      this.master = null;
      this.recordDest = null;
      this.noiseBuf = null;
      this.enabled = false;
      this.volume = 0.65;
      this.activeVoices = 0;
      this.maxVoices = 24;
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
      const comp = ctx.createDynamicsCompressor();
      comp.threshold.value = -14;
      comp.knee.value = 18;
      comp.ratio.value = 6;
      comp.attack.value = 0.005;
      comp.release.value = 0.14;

      const master = ctx.createGain();
      master.gain.value = this.enabled ? this.volume : 0;

      const recordDest = ctx.createMediaStreamDestination();
      master.connect(comp);
      comp.connect(ctx.destination);
      comp.connect(recordDest);

      // Shared 1.5s white noise buffer for explosions, whooshes, and EMP crackle.
      const len = Math.floor(ctx.sampleRate * 1.5);
      const buf = ctx.createBuffer(1, len, ctx.sampleRate);
      const data = buf.getChannelData(0);
      for (let i = 0; i < len; i++) {
        data[i] = Math.random() * 2 - 1;
      }

      this.ctx = ctx;
      this.master = master;
      this.recordDest = recordDest;
      this.noiseBuf = buf;
      return true;
    }

    setEnabled(on) {
      this.enabled = Boolean(on);
      if (this.enabled) {
        this.ensureContext();
      }
      if (this.master && this.ctx) {
        this.master.gain.setTargetAtTime(this.enabled ? this.volume : 0, this.ctx.currentTime, 0.02);
      }
    }

    getRecordStreamTrack() {
      if (!this.recordDest) return null;
      const tracks = this.recordDest.stream.getAudioTracks();
      return tracks[0] || null;
    }

    _makePan(pan = 0) {
      if (!this.ctx.createStereoPanner) return this.master;
      const p = this.ctx.createStereoPanner();
      p.pan.value = Math.max(-0.9, Math.min(0.9, pan));
      p.connect(this.master);
      return p;
    }

    _canPlay() {
      if (!this.enabled || !this.ctx || this.ctx.state !== "running") return false;
      if (this.activeVoices >= this.maxVoices) return false;
      return true;
    }

    _track(durationSec) {
      this.activeVoices += 1;
      setTimeout(() => {
        this.activeVoices = Math.max(0, this.activeVoices - 1);
      }, Math.ceil((durationSec + 0.05) * 1000));
    }

    laser(gx = 4.5, pitchScale = 1) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.14);

      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "triangle";
      osc.frequency.setValueAtTime(1480 * pitchScale, now);
      osc.frequency.exponentialRampToValueAtTime(290 * pitchScale, now + 0.11);

      gain.gain.setValueAtTime(0.001, now);
      gain.gain.linearRampToValueAtTime(0.16, now + 0.008);
      gain.gain.exponentialRampToValueAtTime(0.001, now + 0.12);

      osc.connect(gain);
      gain.connect(out);
      osc.start(now);
      osc.stop(now + 0.13);
    }

    gatling(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.22);

      for (let i = 0; i < 5; i++) {
        const t = now + i * 0.032;
        const osc = ctx.createOscillator();
        const g = ctx.createGain();
        osc.type = "sawtooth";
        osc.frequency.setValueAtTime(920 + (i % 2) * 140, t);
        osc.frequency.exponentialRampToValueAtTime(220, t + 0.028);
        g.gain.setValueAtTime(0.001, t);
        g.gain.linearRampToValueAtTime(0.07, t + 0.004);
        g.gain.exponentialRampToValueAtTime(0.001, t + 0.03);
        osc.connect(g);
        g.connect(out);
        osc.start(t);
        osc.stop(t + 0.032);
      }
    }

    sapper(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.32);

      // Electric EMP buzz + high-pass crackle snaps.
      const carrier = ctx.createOscillator();
      const mod = ctx.createOscillator();
      const modGain = ctx.createGain();
      const g = ctx.createGain();
      carrier.type = "square";
      carrier.frequency.setValueAtTime(420, now);
      carrier.frequency.exponentialRampToValueAtTime(160, now + 0.28);
      mod.type = "sawtooth";
      mod.frequency.setValueAtTime(55, now);
      modGain.gain.value = 180;
      mod.connect(modGain);
      modGain.connect(carrier.frequency);

      g.gain.setValueAtTime(0.001, now);
      g.gain.linearRampToValueAtTime(0.11, now + 0.015);
      g.gain.exponentialRampToValueAtTime(0.001, now + 0.29);

      const bp = ctx.createBiquadFilter();
      bp.type = "bandpass";
      bp.frequency.setValueAtTime(2400, now);
      bp.Q.value = 2.4;

      carrier.connect(bp);
      bp.connect(g);
      g.connect(out);
      carrier.start(now);
      mod.start(now);
      carrier.stop(now + 0.3);
      mod.stop(now + 0.3);

      if (this.noiseBuf) {
        const src = ctx.createBufferSource();
        src.buffer = this.noiseBuf;
        const hp = ctx.createBiquadFilter();
        hp.type = "highpass";
        hp.frequency.value = 3200;
        const ng = ctx.createGain();
        ng.gain.setValueAtTime(0.06, now);
        ng.gain.exponentialRampToValueAtTime(0.001, now + 0.22);
        src.connect(hp);
        hp.connect(ng);
        ng.connect(out);
        src.start(now);
        src.stop(now + 0.24);
      }
    }

    heavyBeam(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.55);

      // Rising capacitor charge whine -> deep sub lance.
      const charge = ctx.createOscillator();
      const cg = ctx.createGain();
      charge.type = "sine";
      charge.frequency.setValueAtTime(140, now);
      charge.frequency.exponentialRampToValueAtTime(580, now + 0.14);
      cg.gain.setValueAtTime(0.001, now);
      cg.gain.linearRampToValueAtTime(0.09, now + 0.12);
      cg.gain.exponentialRampToValueAtTime(0.001, now + 0.17);
      charge.connect(cg);
      cg.connect(out);
      charge.start(now);
      charge.stop(now + 0.18);

      const lance = ctx.createOscillator();
      const body = ctx.createOscillator();
      const lp = ctx.createBiquadFilter();
      const lg = ctx.createGain();
      lance.type = "sine";
      lance.frequency.setValueAtTime(118, now + 0.12);
      lance.frequency.exponentialRampToValueAtTime(48, now + 0.48);
      body.type = "sawtooth";
      body.frequency.setValueAtTime(220, now + 0.12);
      body.frequency.exponentialRampToValueAtTime(75, now + 0.44);
      lp.type = "lowpass";
      lp.frequency.setValueAtTime(1600, now + 0.12);
      lp.frequency.exponentialRampToValueAtTime(240, now + 0.48);

      lg.gain.setValueAtTime(0.001, now + 0.12);
      lg.gain.linearRampToValueAtTime(0.24, now + 0.14);
      lg.gain.exponentialRampToValueAtTime(0.001, now + 0.5);

      lance.connect(lg);
      body.connect(lp);
      lp.connect(lg);
      lg.connect(out);
      lance.start(now + 0.12);
      body.start(now + 0.12);
      lance.stop(now + 0.52);
      body.stop(now + 0.52);
    }

    torpSalvo(gx = 4.5, shots = 4) {
      if (!this._canPlay() || !this.noiseBuf) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      const count = Math.max(2, Math.min(6, Math.round(shots / 3) + 1));
      this._track(0.35 + count * 0.04);

      for (let i = 0; i < count; i++) {
        const t = now + i * 0.036;
        const src = ctx.createBufferSource();
        src.buffer = this.noiseBuf;
        const bp = ctx.createBiquadFilter();
        bp.type = "bandpass";
        bp.frequency.setValueAtTime(1800, t);
        bp.frequency.exponentialRampToValueAtTime(380, t + 0.18);
        bp.Q.value = 1.6;
        const g = ctx.createGain();
        g.gain.setValueAtTime(0.001, t);
        g.gain.linearRampToValueAtTime(0.09, t + 0.02);
        g.gain.exponentialRampToValueAtTime(0.001, t + 0.2);
        src.connect(bp);
        bp.connect(g);
        g.connect(out);
        src.start(t, Math.random() * 0.4, 0.22);
      }
    }

    shieldHit(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.2);

      for (const freq of [1680, 2540]) {
        const osc = ctx.createOscillator();
        const g = ctx.createGain();
        osc.type = "sine";
        osc.frequency.setValueAtTime(freq, now);
        osc.frequency.exponentialRampToValueAtTime(freq * 0.86, now + 0.16);
        g.gain.setValueAtTime(0.001, now);
        g.gain.linearRampToValueAtTime(0.055, now + 0.006);
        g.gain.exponentialRampToValueAtTime(0.001, now + 0.17);
        osc.connect(g);
        g.connect(out);
        osc.start(now);
        osc.stop(now + 0.18);
      }
    }

    armorHit(gx = 4.5) {
      if (!this._canPlay() || !this.noiseBuf) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.24);

      const src = ctx.createBufferSource();
      src.buffer = this.noiseBuf;
      const lp = ctx.createBiquadFilter();
      lp.type = "lowpass";
      lp.frequency.setValueAtTime(860, now);
      lp.frequency.exponentialRampToValueAtTime(120, now + 0.2);
      const g = ctx.createGain();
      g.gain.setValueAtTime(0.14, now);
      g.gain.exponentialRampToValueAtTime(0.001, now + 0.21);
      src.connect(lp);
      lp.connect(g);
      g.connect(out);
      src.start(now, Math.random() * 0.3, 0.22);
    }

    kill(gx = 4.5, hullClass = "escort") {
      if (!this._canPlay() || !this.noiseBuf) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      const isSb = hullClass === "starbase";
      const isCap = hullClass === "capital" || hullClass === "cruiser";
      const dur = isSb ? 1.45 : isCap ? 0.68 : 0.34;
      this._track(dur);

      // Sub-bass boom
      const sub = ctx.createOscillator();
      const sg = ctx.createGain();
      sub.type = "sine";
      sub.frequency.setValueAtTime(isSb ? 72 : isCap ? 95 : 130, now);
      sub.frequency.exponentialRampToValueAtTime(isSb ? 20 : 28, now + dur * 0.9);
      sg.gain.setValueAtTime(0.001, now);
      sg.gain.linearRampToValueAtTime(isSb ? 0.42 : isCap ? 0.28 : 0.17, now + 0.015);
      sg.gain.exponentialRampToValueAtTime(0.001, now + dur);
      sub.connect(sg);
      sg.connect(out);
      sub.start(now);
      sub.stop(now + dur + 0.02);

      // Filtered debris blast
      const src = ctx.createBufferSource();
      src.buffer = this.noiseBuf;
      const lp = ctx.createBiquadFilter();
      lp.type = "lowpass";
      lp.frequency.setValueAtTime(isSb ? 2400 : 1400, now);
      lp.frequency.exponentialRampToValueAtTime(95, now + dur);
      const ng = ctx.createGain();
      ng.gain.setValueAtTime(isSb ? 0.34 : isCap ? 0.22 : 0.14, now);
      ng.gain.exponentialRampToValueAtTime(0.001, now + dur);
      src.connect(lp);
      lp.connect(ng);
      ng.connect(out);
      src.start(now, 0, Math.min(1.48, dur));
    }

    warpOut(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.36);

      const osc = ctx.createOscillator();
      const g = ctx.createGain();
      osc.type = "sine";
      osc.frequency.setValueAtTime(190, now);
      osc.frequency.exponentialRampToValueAtTime(2200, now + 0.3);
      g.gain.setValueAtTime(0.001, now);
      g.gain.linearRampToValueAtTime(0.14, now + 0.06);
      g.gain.exponentialRampToValueAtTime(0.001, now + 0.32);
      osc.connect(g);
      g.connect(out);
      osc.start(now);
      osc.stop(now + 0.34);
    }

    regen(gx = 4.5) {
      if (!this._canPlay()) return;
      const ctx = this.ctx;
      const now = ctx.currentTime;
      const out = this._makePan(panFromGridX(gx));
      this._track(0.34);

      for (const [f0, f1] of [[520, 780], [690, 1040]]) {
        const osc = ctx.createOscillator();
        const g = ctx.createGain();
        osc.type = "sine";
        osc.frequency.setValueAtTime(f0, now);
        osc.frequency.exponentialRampToValueAtTime(f1, now + 0.28);
        g.gain.setValueAtTime(0.001, now);
        g.gain.linearRampToValueAtTime(0.04, now + 0.05);
        g.gain.exponentialRampToValueAtTime(0.001, now + 0.3);
        osc.connect(g);
        g.connect(out);
        osc.start(now);
        osc.stop(now + 0.32);
      }
    }
  }

  window.VcrProto.AudioEngine = AudioEngine;
})();
