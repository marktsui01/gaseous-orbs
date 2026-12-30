import { api, escHtml, formatGravTick, formatRadTick, formatTempTick } from "./api.js";

export const PRT_META = [
  { id: "Joat", name: "Jack of All Trades", desc: "All Tech 3 start, +20% max pop, intrinsic Scout/Frigate/DD scanners." },
  { id: "He", name: "Hyper-Expansionist", desc: "2x pop growth, 0.5x max pop, Mini-Colony & Meta Morph, no Stargates." },
  { id: "Ss", name: "Super-Stealth", desc: "75% free cloak on ships & starbases, cargo-free cloak, 50% empire spying." },
  { id: "Wm", name: "War Monger", desc: "-25% weapon cost, +0.5 battle speed, 1.65x ground atk, no mines, SDI lock." },
  { id: "Ca", name: "Claim Adjuster", desc: "Instant free auto-terraforming, Bio 6 start, Orbital Adjuster." },
  { id: "Is", name: "Inner Strength", desc: "2x ground def, -40% def cost, +25% weapon cost, 50% freighter growth." },
  { id: "Sd", name: "Space Demolition", desc: "50% moving mine lay, remote mine detonation, minefield fleet scan." },
  { id: "Pp", name: "Packet Physics", desc: "0% packet overhead, half decay, W² flight pen-scan, impact terraforming/permaforming." },
  { id: "It", name: "Interstellar Traveler", desc: "Prop/Con 5 start, cargo Stargates, 25% cheaper gates, 2nd starter world." },
  { id: "Ar", name: "Alternate Reality", desc: "Orbital Starbase colonies (Energy economy); no surface mines/factories." },
];

export const LRT_META = [
  { id: "Ife", name: "Improved Fuel Efficiency", tag: "+190", desc: "-15% fuel burn, +1 Prop, Fuel Mizer." },
  { id: "Tt", name: "Total Terraforming", tag: "+310", desc: "Biotech ±3..30% terraforming (70 res)." },
  { id: "Arm", name: "Advanced Remote Mining", tag: "+160", desc: "Unlocks Midget/Miner/Ultra-Miner hulls & Robo-Midget/Ultra Miners." },
  { id: "Isb", name: "Improved Starbases", tag: "+135", desc: "-20% SB cost, +20% cloak, Space Dock & Ultra Station." },
  { id: "Gr", name: "Generalized Research", tag: "+175", desc: "50% chosen + 5x15% all other fields (125% RP)." },
  { id: "Ur", name: "Ultimate Recycling", tag: "+145", desc: "90% mineral & up to 70% resource scrap recovery." },
  { id: "Ma", name: "Mineral Alchemy", tag: "+155", desc: "Alchemy cost reduced from 100 to 25 res/kT." },
  { id: "Rs", name: "Regenerating Shields", tag: "+115", desc: "+40% shields & +10%/rd regen; -50% armor." },
  { id: "Nrse", name: "No Ram Scoop Engines", tag: "-155", desc: "Blocks non-Mizer ramscoops; unlocks Interspace-10." },
  { id: "Ce", name: "Cheap Engines", tag: "-195", desc: "-50% engine cost, +1 Prop, 10% Warp>6 stall." },
  { id: "Obrm", name: "Only Basic Remote Mining", tag: "-185", desc: "+10% max pop; limits ships to Robo-Mini-Miner." },
  { id: "Nas", name: "No Advanced Scanners", tag: "-250", desc: "2x normal scanner range; blocks non-PRT pen scanners." },
  { id: "Lsp", name: "Low Starting Population", tag: "-175", desc: "Start with 17,500 colonists instead of 25,000." },
  { id: "Bet", name: "Bleeding Edge Technology", tag: "-190", desc: "2x prototype cost at excess=0; 5%/lvl up to 80% off." },
];

export const LEFTOVER_OPTIONS = [
  { id: "SurfaceMinerals", label: "Surface Minerals (+10 kT rarest/pt)" },
  { id: "Mines", label: "Extra Mines (1 per 2 pts)" },
  { id: "Factories", label: "Extra Factories (1 per 5 pts)" },
  { id: "Defenses", label: "Extra Defenses (1 per 10 pts)" },
  { id: "MineralConcentration", label: "Mineral Conc. (+1% poorest per 3 pts)" },
];

const TECH_FIELDS = ["Energy", "Weapons", "Propulsion", "Construction", "Electronics", "Biotechnology"];
const WIZARD_TABS = [
  { id: "presets", label: "Identity" },
  { id: "prt", label: "PRT" },
  { id: "lrts", label: "LRTs" },
  { id: "hab", label: "Hab & Growth" },
  { id: "econ", label: "Economy" },
  { id: "tech", label: "Research" },
];

export function cloneRaceConfig(r) {
  return JSON.parse(JSON.stringify(r));
}

export function normalizeImportedRace(raw, fallbackPreset) {
  const base = cloneRaceConfig(fallbackPreset);
  if (!raw || typeof raw !== "object") throw new Error("Invalid race JSON object.");
  const prtOk = PRT_META.some((p) => p.id === raw.prt);
  if (!prtOk) throw new Error(`Unknown PRT '${raw.prt}'.`);
  base.name = String(raw.name || base.name).trim() || "Custom Race";
  base.prt = raw.prt;
  const validLrts = new Set(LRT_META.map((l) => l.id));
  base.lrts = Array.isArray(raw.lrts) ? [...new Set(raw.lrts.filter((x) => validLrts.has(x)))] : [];
  for (const ax of ["grav", "temp", "rad"]) {
    const src = raw[ax];
    if (src && typeof src === "object") {
      const immune = Boolean(src.immune);
      let min = Number.isFinite(Number(src.min)) ? Math.max(0, Math.min(100, Math.round(Number(src.min)))) : 15;
      let max = Number.isFinite(Number(src.max)) ? Math.max(0, Math.min(100, Math.round(Number(src.max)))) : 85;
      if (min > max) [min, max] = [max, min];
      base[ax] = immune ? { min: 0, max: 100, immune: true } : { min, max, immune: false };
    }
  }
  const clamp = (v, lo, hi, def) => {
    const n = Number(v);
    return Number.isFinite(n) ? Math.max(lo, Math.min(hi, Math.round(n))) : def;
  };
  base.growth_rate = clamp(raw.growth_rate, 1, 20, base.growth_rate);
  base.colonists_per_res = clamp(raw.colonists_per_res, 700, 2500, base.colonists_per_res);
  base.factory_output = clamp(raw.factory_output, 5, 15, base.factory_output);
  base.factory_cost = clamp(raw.factory_cost, 5, 25, base.factory_cost);
  base.factory_operable = clamp(raw.factory_operable, 5, 25, base.factory_operable);
  base.factory_less_germ = Boolean(raw.factory_less_germ);
  base.mine_output = clamp(raw.mine_output, 5, 25, base.mine_output);
  base.mine_cost = clamp(raw.mine_cost, 2, 15, base.mine_cost);
  base.mine_operable = clamp(raw.mine_operable, 5, 25, base.mine_operable);
  base.expensive_starts_at_3 = Boolean(raw.expensive_starts_at_3);
  base.leftover_spend = LEFTOVER_OPTIONS.some((o) => o.id === raw.leftover_spend)
    ? raw.leftover_spend
    : "SurfaceMinerals";
  base.tech_costs = {};
  for (const f of TECH_FIELDS) {
    const m = raw.tech_costs?.[f];
    base.tech_costs[f] = m === "Cheap" || m === "Expensive" ? m : "Normal";
  }
  return base;
}

export class RaceWizardController {
  constructor(rootEl, { onValidityChange, onToast, onChange } = {}) {
    this.rootEl = rootEl;
    this.onValidityChange = onValidityChange || (() => {});
    this.onToast = onToast || (() => {});
    this.onChange = onChange || (() => {});
    this.presets = [];
    this.race = null;
    this.breakdown = null;
    this.activeTab = "presets";
    this.previewTimer = null;
    this.previewSeq = 0;
  }

  setCatalog(catalog) {
    this.presets = Array.isArray(catalog?.race_presets) ? catalog.race_presets : [];
    if (!this.race && this.presets.length > 0) {
      const hum = this.presets.find((p) => p.prt === "Joat") || this.presets[0];
      this.race = cloneRaceConfig(hum);
    }
    this.render();
    this.refreshPreviewImmediate();
  }

  getRaceConfig() {
    return this.race ? cloneRaceConfig(this.race) : null;
  }

  setRace(nextRace) {
    this.race = nextRace ? cloneRaceConfig(nextRace) : null;
  }

  notifyChange() {
    this.onChange(this.race);
  }

  isRaceValid() {
    if (!this.race) return true;
    return this.breakdown ? Boolean(this.breakdown.is_valid) : true;
  }

  schedulePreview() {
    clearTimeout(this.previewTimer);
    this.previewTimer = setTimeout(() => {
      this.previewTimer = null;
      this.refreshPreviewImmediate();
    }, 75);
  }

  async ensureFreshPreview() {
    if (this.previewTimer) {
      clearTimeout(this.previewTimer);
      this.previewTimer = null;
      await this.refreshPreviewImmediate();
    } else if (this.previewPromise) {
      await this.previewPromise;
    }
  }

  async refreshPreviewImmediate() {
    if (!this.race) return;
    const seq = ++this.previewSeq;
    const run = (async () => {
      try {
        const bd = await api.previewRace(this.race);
        if (seq !== this.previewSeq) return;
        this.breakdown = bd;
        this.updateApBanner();
        this.onValidityChange(bd.is_valid, bd);
      } catch {
        // Ignore transient offline preview errors
      }
    })();
    this.previewPromise = run;
    await run;
  }

  updateApBanner() {
    if (!this.rootEl) return;
    const badge = this.rootEl.querySelector("#rw-ap-badge");
    const sub = this.rootEl.querySelector("#rw-ap-breakdown");
    if (!badge || !sub) return;
    const bd = this.breakdown;
    if (!bd) {
      badge.textContent = "AP: ...";
      sub.textContent = "Calculating 1,650 Advantage Points...";
      return;
    }
    const rem = bd.remaining;
    badge.textContent = `AP Left: ${rem >= 0 ? `+${rem}` : rem}`;
    badge.className = `ap-badge ${bd.is_valid ? "ap-ok" : "ap-bad"}`;
    const parts = [
      `PRT ${bd.prt_cost}`,
      `LRT ${bd.lrt_cost >= 0 ? `+${bd.lrt_cost}` : bd.lrt_cost}`,
      `Hab ${bd.hab_cost}`,
      `Growth ${bd.growth_cost}`,
      `Econ ${bd.economy_cost}`,
      `Tech ${bd.tech_cost >= 0 ? `+${bd.tech_cost}` : bd.tech_cost}`,
    ];
    const leftLabel =
      LEFTOVER_OPTIONS.find((o) => o.id === this.race?.leftover_spend)?.label?.split(" (")[0] ||
      this.race?.leftover_spend;
    const capNote = bd.is_valid
      ? `Applying ${bd.leftover_capped}/50 leftover pts to ${leftLabel}`
      : "Over 1,650 budget! Trim traits/hab/sliders or add negative LRTs.";
    sub.textContent = `${parts.join(" · ")} | ${capNote}`;
  }

  render() {
    if (!this.rootEl || !this.race) return;
    const r = this.race;

    const tabBtns = WIZARD_TABS.map(
      (t) =>
        `<button type="button" class="quick-chip rw-tab ${this.activeTab === t.id ? "active" : ""}" data-rw-tab="${t.id}">${escHtml(t.label)}</button>`
    ).join("");

    let body = "";
    if (this.activeTab === "presets") {
      const presetOpts = this.presets
        .map(
          (p) =>
            `<option value="${escHtml(p.prt)}" ${r.prt === p.prt ? "selected" : ""}>${escHtml(p.name)} (${escHtml(p.prt)})</option>`
        )
        .join("");
      const spendOpts = LEFTOVER_OPTIONS.map(
        (o) => `<option value="${o.id}" ${r.leftover_spend === o.id ? "selected" : ""}>${escHtml(o.label)}</option>`
      ).join("");
      body = `
        <div class="form-grid">
          <label>Custom Race Name
            <input id="rw-race-name" type="text" value="${escHtml(r.name)}" maxlength="40" />
          </label>
          <label>Load Classic Preset
            <select id="rw-preset-select">${presetOpts}</select>
          </label>
          <label>Spend Leftover AP (up to 50)
            <select id="rw-leftover-spend">${spendOpts}</select>
          </label>
        </div>
        <div class="row-actions" style="margin-top:8px;">
          <button type="button" id="rw-export-race" class="btn btn-secondary btn-sm">Export .race.json</button>
          <label class="btn btn-secondary btn-sm file-btn">
            Import .race.json
            <input id="rw-import-race" type="file" accept=".json,.race,application/json" hidden />
          </label>
        </div>
      `;
    } else if (this.activeTab === "prt") {
      body = `<div class="rw-card-grid">${PRT_META.map(
        (p) => `
          <label class="rw-radio-card ${r.prt === p.id ? "selected" : ""}">
            <input type="radio" name="rw-prt" value="${p.id}" ${r.prt === p.id ? "checked" : ""} />
            <div>
              <strong>${escHtml(p.id)} &mdash; ${escHtml(p.name)}</strong>
              <div class="muted small-note">${escHtml(p.desc)}</div>
            </div>
          </label>
        `
      ).join("")}</div>`;
    } else if (this.activeTab === "lrts") {
      const chosen = new Set(r.lrts || []);
      body = `<div class="rw-card-grid">${LRT_META.map(
        (l) => `
          <label class="rw-check-card ${chosen.has(l.id) ? "selected" : ""}">
            <input type="checkbox" data-rw-lrt="${l.id}" ${chosen.has(l.id) ? "checked" : ""} />
            <div>
              <div class="row-between"><strong>${escHtml(l.id)} &mdash; ${escHtml(l.name)}</strong><span class="mono small-note">${escHtml(l.tag)} AP</span></div>
              <div class="muted small-note">${escHtml(l.desc)}</div>
            </div>
          </label>
        `
      ).join("")}</div>`;
    } else if (this.activeTab === "hab") {
      const axes = [
        { key: "grav", label: "Gravity", fmt: formatGravTick, cls: "hab-grav" },
        { key: "temp", label: "Temperature", fmt: formatTempTick, cls: "hab-temp" },
        { key: "rad", label: "Radiation", fmt: formatRadTick, cls: "hab-rad" },
      ];
      body = axes
        .map(({ key, label, fmt, cls }) => {
          const ax = r[key];
          const left = ax.immune ? 0 : ax.min;
          const width = ax.immune ? 100 : Math.max(2, ax.max - ax.min);
          const spanLabel = ax.immune ? "IMMUNE (Always 100%)" : `${fmt(ax.min)} to ${fmt(ax.max)}`;
          return `
            <div class="rw-hab-row">
              <div class="row-between">
                <strong>${label}: <span class="mono" data-rw-hab-label="${key}">${escHtml(spanLabel)}</span></strong>
                <label class="rw-inline-check"><input type="checkbox" data-rw-immune="${key}" ${ax.immune ? "checked" : ""} /> Immune</label>
              </div>
              <div class="rw-hab-bar"><div class="rw-hab-fill ${cls} ${ax.immune ? "immune" : ""}" style="left:${left}%;width:${width}%;"></div></div>
              <div class="rw-slider-pair">
                <label>Min <input type="range" min="0" max="100" value="${ax.min}" data-rw-hab-min="${key}" ${ax.immune ? "disabled" : ""} /></label>
                <label>Max <input type="range" min="0" max="100" value="${ax.max}" data-rw-hab-max="${key}" ${ax.immune ? "disabled" : ""} /></label>
              </div>
            </div>
          `;
        })
        .join("");
      const growthNote = r.prt === "He" ? ` (effective ${r.growth_rate * 2}% with HE!)` : "";
      body += `
        <div class="rw-hab-row">
          <div class="row-between">
            <strong>Max Population Growth: <span id="rw-growth-val" class="mono">${r.growth_rate}%${growthNote}</span></strong>
            <span class="muted small-note">Classic steep jump at 20%</span>
          </div>
          <input id="rw-growth-rate" type="range" min="1" max="20" value="${r.growth_rate}" style="width:100%;" />
        </div>
      `;
    } else if (this.activeTab === "econ") {
      const isAr = r.prt === "Ar";
      const arNote = isAr
        ? `<div class="warn-banner">Alternate Reality uses Energy-driven Starbase colonies &mdash; planetary factories and mines are disabled (0 AP cost).</div>`
        : "";
      const dis = isAr ? "disabled" : "";
      body = `
        ${arNote}
        <div class="rw-econ-grid">
          <label>Colonists per Resource: <strong class="mono" data-rw-eval="colonists_per_res">${r.colonists_per_res}</strong>
            <input type="range" min="700" max="2500" step="50" value="${r.colonists_per_res}" data-rw-num="colonists_per_res" />
          </label>
          <label>Factory Output (/10): <strong class="mono" data-rw-eval="factory_output">${r.factory_output} res</strong>
            <input type="range" min="5" max="15" value="${r.factory_output}" data-rw-num="factory_output" ${dis} />
          </label>
          <label>Factory Cost (res): <strong class="mono" data-rw-eval="factory_cost">${r.factory_cost} res</strong>
            <input type="range" min="5" max="25" value="${r.factory_cost}" data-rw-num="factory_cost" ${dis} />
          </label>
          <label>Operable Factories (/10k pop): <strong class="mono" data-rw-eval="factory_operable">${r.factory_operable}</strong>
            <input type="range" min="5" max="25" value="${r.factory_operable}" data-rw-num="factory_operable" ${dis} />
          </label>
          <label>Mine Output (/10): <strong class="mono" data-rw-eval="mine_output">${r.mine_output} kT</strong>
            <input type="range" min="5" max="25" value="${r.mine_output}" data-rw-num="mine_output" ${dis} />
          </label>
          <label>Mine Cost (res): <strong class="mono" data-rw-eval="mine_cost">${r.mine_cost} res</strong>
            <input type="range" min="2" max="15" value="${r.mine_cost}" data-rw-num="mine_cost" ${dis} />
          </label>
          <label>Operable Mines (/10k pop): <strong class="mono" data-rw-eval="mine_operable">${r.mine_operable}</strong>
            <input type="range" min="5" max="25" value="${r.mine_operable}" data-rw-num="mine_operable" ${dis} />
          </label>
          <label class="rw-inline-check" style="align-self:end;">
            <input type="checkbox" id="rw-less-germ" ${r.factory_less_germ ? "checked" : ""} ${dis} />
            Factories cost 3kT Germ (-1kT)
          </label>
        </div>
      `;
    } else if (this.activeTab === "tech") {
      body = `
        <div class="rw-tech-grid">
          ${TECH_FIELDS.map((f) => {
            const cur = r.tech_costs?.[f] || "Normal";
            return `
              <div class="rw-tech-row">
                <strong>${f}</strong>
                <div class="rw-tech-pills">
                  ${["Cheap", "Normal", "Expensive"]
                    .map(
                      (m) =>
                        `<button type="button" class="btn btn-sm ${cur === m ? "btn-primary" : "btn-secondary"}" data-rw-tech-field="${f}" data-rw-tech-mod="${m}">${m === "Cheap" ? "-50%" : m === "Expensive" ? "+75%" : "Std"}</button>`
                    )
                    .join("")}
                </div>
              </div>
            `;
          }).join("")}
        </div>
        <label class="rw-inline-check" style="margin-top:8px;">
          <input type="checkbox" id="rw-exp-start3" ${r.expensive_starts_at_3 ? "checked" : ""} />
          All Expensive (+75%) fields start at Tech 3 (4 for JOAT) &mdash; 60 AP
        </label>
      `;
    }

    this.rootEl.innerHTML = `
      <div class="row-between rw-header">
        <h3>Custom Race Wizard <span class="muted small-note">(1,650 AP)</span></h3>
        <span id="rw-ap-badge" class="ap-badge ap-ok">AP: ...</span>
      </div>
      <div id="rw-ap-breakdown" class="muted small-note rw-ap-line">Calculating...</div>
      <div class="rw-tabs-bar">${tabBtns}</div>
      <div class="rw-body">${body}</div>
    `;
    this.updateApBanner();
    this.bindEvents();
  }

  bindEvents() {
    if (!this.rootEl || !this.race) return;
    const r = this.race;

    this.rootEl.querySelectorAll("[data-rw-tab]").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.activeTab = btn.dataset.rwTab;
        this.render();
      });
    });

    this.rootEl.querySelector("#rw-race-name")?.addEventListener("input", (e) => {
      r.name = e.target.value;
      this.notifyChange();
    });
    this.rootEl.querySelector("#rw-preset-select")?.addEventListener("change", (e) => {
      const preset = this.presets.find((p) => p.prt === e.target.value);
      if (preset) {
        this.race = cloneRaceConfig(preset);
        this.render();
        this.refreshPreviewImmediate();
        this.notifyChange();
      }
    });
    this.rootEl.querySelector("#rw-leftover-spend")?.addEventListener("change", (e) => {
      r.leftover_spend = e.target.value;
      this.updateApBanner();
      this.notifyChange();
    });
    this.rootEl.querySelector("#rw-export-race")?.addEventListener("click", () => {
      const blob = new Blob([JSON.stringify(this.race, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `${(this.race.name || "custom_race").replace(/\W+/g, "_")}.race.json`;
      a.click();
      URL.revokeObjectURL(url);
    });
    this.rootEl.querySelector("#rw-import-race")?.addEventListener("change", async (e) => {
      const file = e.target.files?.[0];
      if (!file) return;
      try {
        const raw = JSON.parse(await file.text());
        const fallback = this.presets.find((p) => p.prt === "Joat") || this.presets[0];
        this.race = normalizeImportedRace(raw, fallback);
        this.render();
        this.refreshPreviewImmediate();
        this.notifyChange();
        this.onToast(`Imported race "${this.race.name}".`, false);
      } catch (err) {
        this.onToast(`Race import failed: ${err.message}`, true);
      }
      e.target.value = "";
    });

    this.rootEl.querySelectorAll('input[name="rw-prt"]').forEach((inp) => {
      inp.addEventListener("change", (e) => {
        r.prt = e.target.value;
        this.render();
        this.refreshPreviewImmediate();
        this.notifyChange();
      });
    });

    this.rootEl.querySelectorAll("[data-rw-lrt]").forEach((inp) => {
      inp.addEventListener("change", (e) => {
        const id = inp.dataset.rwLrt;
        const set = new Set(r.lrts || []);
        if (e.target.checked) set.add(id);
        else set.delete(id);
        r.lrts = [...set];
        inp.closest(".rw-check-card")?.classList.toggle("selected", e.target.checked);
        this.refreshPreviewImmediate();
        this.notifyChange();
      });
    });

    this.rootEl.querySelectorAll("[data-rw-immune]").forEach((inp) => {
      inp.addEventListener("change", (e) => {
        const key = inp.dataset.rwImmune;
        if (e.target.checked) {
          r[key] = { min: 0, max: 100, immune: true };
        } else {
          r[key] = { min: 15, max: 85, immune: false };
        }
        this.render();
        this.refreshPreviewImmediate();
        this.notifyChange();
      });
    });

    const syncHabSlider = (key, isMin, val) => {
      const ax = r[key];
      const v = Math.max(0, Math.min(100, Number(val)));
      if (isMin) {
        ax.min = Math.min(v, ax.max);
      } else {
        ax.max = Math.max(v, ax.min);
      }
      const fmt = key === "grav" ? formatGravTick : key === "temp" ? formatTempTick : formatRadTick;
      const lbl = this.rootEl.querySelector(`[data-rw-hab-label="${key}"]`);
      if (lbl) lbl.textContent = `${fmt(ax.min)} to ${fmt(ax.max)}`;
      const minEl = this.rootEl.querySelector(`[data-rw-hab-min="${key}"]`);
      const maxEl = this.rootEl.querySelector(`[data-rw-hab-max="${key}"]`);
      if (minEl) minEl.value = String(ax.min);
      if (maxEl) maxEl.value = String(ax.max);
      const fill = lbl?.closest(".rw-hab-row")?.querySelector(".rw-hab-fill");
      if (fill) {
        fill.style.left = `${ax.min}%`;
        fill.style.width = `${Math.max(2, ax.max - ax.min)}%`;
      }
      this.schedulePreview();
      this.notifyChange();
    };
    this.rootEl.querySelectorAll("[data-rw-hab-min]").forEach((inp) => {
      inp.addEventListener("input", (e) => syncHabSlider(inp.dataset.rwHabMin, true, e.target.value));
    });
    this.rootEl.querySelectorAll("[data-rw-hab-max]").forEach((inp) => {
      inp.addEventListener("input", (e) => syncHabSlider(inp.dataset.rwHabMax, false, e.target.value));
    });

    this.rootEl.querySelector("#rw-growth-rate")?.addEventListener("input", (e) => {
      r.growth_rate = Number(e.target.value);
      const gv = this.rootEl.querySelector("#rw-growth-val");
      if (gv) {
        gv.textContent = r.prt === "He" ? `${r.growth_rate}% (effective ${r.growth_rate * 2}% with HE!)` : `${r.growth_rate}%`;
      }
      this.schedulePreview();
      this.notifyChange();
    });

    this.rootEl.querySelectorAll("[data-rw-num]").forEach((inp) => {
      inp.addEventListener("input", (e) => {
        const key = inp.dataset.rwNum;
        const v = Number(e.target.value);
        r[key] = v;
        const lbl = this.rootEl.querySelector(`[data-rw-eval="${key}"]`);
        if (lbl) {
          lbl.textContent =
            key === "colonists_per_res"
              ? `${v}`
              : key === "mine_output"
                ? `${v} kT`
                : key === "factory_output" || key === "factory_cost" || key === "mine_cost"
                  ? `${v} res`
                  : `${v}`;
        }
        this.schedulePreview();
        this.notifyChange();
      });
    });

    this.rootEl.querySelector("#rw-less-germ")?.addEventListener("change", (e) => {
      r.factory_less_germ = e.target.checked;
      this.refreshPreviewImmediate();
      this.notifyChange();
    });

    this.rootEl.querySelectorAll("[data-rw-tech-field]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const field = btn.dataset.rwTechField;
        const mod = btn.dataset.rwTechMod;
        r.tech_costs = { ...(r.tech_costs || {}), [field]: mod };
        this.render();
        this.refreshPreviewImmediate();
        this.notifyChange();
      });
    });

    this.rootEl.querySelector("#rw-exp-start3")?.addEventListener("change", (e) => {
      r.expensive_starts_at_3 = e.target.checked;
      this.refreshPreviewImmediate();
      this.notifyChange();
    });
  }
}
