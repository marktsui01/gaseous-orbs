import {
  buildOmniscientFocusedGameState,
  componentStatsSummary,
  componentTechMeets,
  effectiveNextResearch,
  escHtml,
  estimatedResearchRpYr,
  isComponentUnlockedForEmpire,
  isMysteryTraderComponent,
  traitReqLabels,
  traitReqStatus,
} from "./api.js";
import { empireColor } from "./starmap.js";

const TECH_FIELDS = [
  "Energy",
  "Weapons",
  "Propulsion",
  "Construction",
  "Electronics",
  "Biotechnology",
];

function reqEntries(reqTech) {
  const out = [];
  for (const f of TECH_FIELDS) {
    const val = reqTech?.[f.toLowerCase()] || 0;
    if (val > 0) out.push({ field: f, level: val });
  }
  return out;
}

export function buildTechTreeItems(emp, cat, { mtEnabled = false } = {}) {
  const items = [];
  for (const h of cat?.hulls || []) {
    const req = {
      energy: 0,
      weapons: 0,
      propulsion: 0,
      construction: h.req_construction || 0,
      electronics: 0,
      biotechnology: 0,
    };
    const dockTxt =
      h.dock_capacity === 0
        ? "No Dock"
        : h.dock_capacity != null
          ? `${h.dock_capacity}kT Dock`
          : "Unlim Dock";
    const tr = cat.hull_traits?.[h.id];
    const trStatus = traitReqStatus(tr, emp.race);
    const trTags = traitReqLabels(tr);
    items.push({
      id: h.id,
      category: "Hull",
      name: h.name,
      summary: h.is_starbase
        ? `Starbase • ${dockTxt} • Armor ${h.base_armor} • Init ${h.base_initiative}`
        : `Mass ${h.base_mass}kT • Armor ${h.base_armor} • Init ${h.base_initiative} • Cargo ${h.cargo_capacity}kT`,
      cost: h.cost,
      req,
      isMysteryTrader: false,
      unlocked: componentTechMeets(emp.tech, req) && trStatus.allowed,
      traitStatus: trStatus,
      traitTags: trTags,
    });
  }
  for (const c of cat?.components || []) {
    const isMt = isMysteryTraderComponent(cat, c.id);
    const mtUnlocked = isMt && isComponentUnlockedForEmpire(cat, emp, c);
    if (isMt && !mtEnabled && !mtUnlocked) {
      continue;
    }
    const tr = cat.component_traits?.[c.id];
    const trStatus = traitReqStatus(tr, emp.race);
    const trTags = traitReqLabels(tr);
    items.push({
      id: c.id,
      category: "Part",
      name: c.name,
      summary: componentStatsSummary(c),
      cost: c.cost,
      req: isMt ? null : c.req_tech,
      isMysteryTrader: isMt,
      unlocked: isComponentUnlockedForEmpire(cat, emp, c) && trStatus.allowed,
      traitStatus: trStatus,
      traitTags: trTags,
    });
  }
  return items;
}

export function filterAndSortTechTreeItems(items, { filterField = "All", hideRaceGated = false } = {}) {
  return (items || [])
    .filter((it) => {
      if (hideRaceGated && !it.traitStatus?.allowed) return false;
      if (filterField === "All") return true;
      if (filterField === "Mystery Trader") return Boolean(it.isMysteryTrader);
      if (it.isMysteryTrader) return false;
      const reqs = reqEntries(it.req);
      if (filterField === "Base") return reqs.length === 0;
      return reqs.some((r) => r.field === filterField);
    })
    .sort((a, b) => {
      const bucket = (it) =>
        it.unlocked
          ? 1
          : !it.traitStatus?.allowed
            ? 3
            : it.isMysteryTrader
              ? 2
              : 0;
      const bDiff = bucket(a) - bucket(b);
      if (bDiff !== 0) return bDiff;
      const maxA = Math.max(0, ...reqEntries(a.req).map((r) => r.level));
      const maxB = Math.max(0, ...reqEntries(b.req).map((r) => r.level));
      return maxA - maxB || a.name.localeCompare(b.name);
    });
}

export class TechTreeController {
  constructor(bodyEl, callbacks) {
    this.bodyEl = bodyEl;
    this.callbacks = callbacks;
    this.filterField = "All";
    this.hideRaceGated = false;
    this.gameState = null;
    this.catalog = null;
  }

  open(gameState, catalog) {
    this.gameState = gameState;
    this.catalog = catalog;
    this.render();
  }

  render() {
    const rawGs = this.gameState;
    const cat = this.catalog;
    if (!rawGs?.view || !cat) return;
    const readOnly = Boolean(rawGs.spectator);
    const isOmni = Boolean(rawGs.spectator_omniscient);
    const focusEid = isOmni
      ? this.callbacks.getSpectatorFocusEmpireId?.() ?? rawGs.spectator_empires?.[0]?.id
      : rawGs.human_empire_id;
    const gs = isOmni ? buildOmniscientFocusedGameState(rawGs, focusEid) : rawGs;
    const prevScroll = this.bodyEl.scrollTop;

    const specBarHtml = isOmni
      ? `<div class="spectator-emp-bar">
          <span class="badge badge-spectate">OMNISCIENT</span>
          <div class="quick-list">
            ${(rawGs.spectator_empires || [])
              .map(
                (e) =>
                  `<button type="button" class="quick-chip ${e.id === gs.view.empire.id ? "active" : ""}" data-spec-modal-emp="${e.id}"><span class="victory-emp-dot" style="background:${empireColor(e.id)};display:inline-block;margin-right:4px;"></span>${escHtml(e.name)}</button>`
              )
              .join("")}
          </div>
        </div>`
      : readOnly
        ? `<div class="spectator-emp-bar"><span class="badge badge-spectate">SPECTATING</span><span class="muted small-note">Read-only Empire Tech Tree</span></div>`
        : "";

    const emp = gs.view.empire;
    const activeField = gs.staged_orders?.research_field || emp.research_field;
    const activePct = gs.staged_orders?.research_pct ?? emp.research_pct;
    const nextPolicy = effectiveNextResearch(gs);
    const rpYr = estimatedResearchRpYr(gs);
    const hasGr = Array.isArray(emp.race?.lrts) && emp.race.lrts.includes("Gr");
    const activeRpYr = hasGr ? Math.floor((rpYr * 50) / 100) : rpYr;
    const progressMap = emp.research_progress || {};

    const activeProgress =
      progressMap[activeField] ??
      (Object.keys(progressMap).length === 0 && activeField === emp.research_field
        ? emp.research_invested
        : 0);
    const sideRpYr = hasGr ? Math.floor((rpYr * 15) / 100) : 0;
    const grTotalRpYr = hasGr ? activeRpYr + sideRpYr * 5 : rpYr;
    const activeCost = gs.tech_costs?.[activeField] || 0;
    const activeRem = Math.max(0, activeCost - activeProgress);
    const activeEta = activeCost === 0 ? "MAX" : activeRpYr > 0 ? `${Math.ceil(activeRem / activeRpYr)} yr` : "∞";

    const nextPolicyVal =
      typeof nextPolicy === "string"
        ? nextPolicy
        : nextPolicy?.Field
          ? `Field:${nextPolicy.Field}`
          : "SameField";

    const fieldCardsHtml = TECH_FIELDS.map((f) => {
      const lvl = emp.tech[f.toLowerCase()] ?? 0;
      const cost = gs.tech_costs?.[f] ?? 0;
      const rp = progressMap[f] ?? (f === emp.research_field && Object.keys(progressMap).length === 0 ? emp.research_invested : 0);
      const pct = cost > 0 ? Math.min(100, Math.round((rp / cost) * 100)) : 100;
      const isFocus = f === activeField;
      return `<div class="tech-card ${isFocus ? "unlocked" : ""}">
        <div class="row-between">
          <strong>${f} <span class="accent">L${lvl}</span></strong>
          ${
            isFocus
              ? `<span class="badge badge-ok">Active Focus</span>`
              : readOnly
                ? ""
                : `<button class="btn btn-sm" data-focus-field="${f}">Focus</button>`
          }
        </div>
        <div class="bar-track"><div class="bar-fill" style="width:${pct}%;background:var(--accent);"></div></div>
        <div class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));">${cost === 0 ? "Maxed (L26)" : `${rp} / ${cost} RP (${pct}%)`}</div>
      </div>`;
    }).join("");

    // Group hulls & components into unlockable items
    const mtEnabled = Boolean(gs.view?.enable_mystery_trader);
    const items = buildTechTreeItems(emp, cat, { mtEnabled });
    const showMtFilter = mtEnabled || items.some((it) => it.isMysteryTrader);
    if (!showMtFilter && this.filterField === "Mystery Trader") {
      this.filterField = "All";
    }

    const filtered = filterAndSortTechTreeItems(items, {
      filterField: this.filterField,
      hideRaceGated: this.hideRaceGated,
    });

    const treeCardsHtml = filtered
      .map((it) => {
        const reqs = it.isMysteryTrader ? [] : reqEntries(it.req);
        const reqStr = reqs.length
          ? reqs.map((r) => `${r.field.slice(0, 3)} ${r.level}`).join(" + ")
          : "Base (L0)";
        const missing = reqs
          .filter((r) => (emp.tech[r.field.toLowerCase()] || 0) < r.level)
          .sort((a, b) => (b.level - (emp.tech[b.field.toLowerCase()] || 0)) - (a.level - (emp.tech[a.field.toLowerCase()] || 0)));
        const targetField = missing[0]?.field || null;
        const mtBadge = it.isMysteryTrader ? `<span class="badge">Mystery Trader</span>` : "";
        const traitBadge = !it.traitStatus?.allowed
          ? `<span class="badge badge-danger">${escHtml(it.traitStatus.reason)}</span>`
          : it.traitTags?.length
            ? `<span class="badge">${escHtml(it.traitTags.join(" "))}</span>`
            : "";
        const reqMetaHtml = it.isMysteryTrader
          ? `Unlock: Mystery Trader trade`
          : `Req: ${escHtml(reqStr)}`;
        return `<div class="tech-card ${it.unlocked ? "unlocked" : ""}">
          <div class="row-between">
            <strong><span class="muted">[${it.category}]</span> ${escHtml(it.name)} ${mtBadge} ${traitBadge}</strong>
            ${
              it.unlocked
                ? `<span class="badge badge-ok">Unlocked</span>`
                : !it.traitStatus?.allowed
                  ? `<span class="badge">Race Gated</span>`
                  : it.isMysteryTrader
                    ? `<span class="badge">MT Trade Only</span>`
                    : `<button class="btn btn-sm btn-primary tech-target" data-target-field="${targetField}">Target ${targetField.slice(0, 4)}<span class="phone-text">${targetField.slice(4)}</span></button>`
            }
          </div>
          <div style="font-size:calc(12.5px * var(--fs-scale));">${escHtml(it.summary)}</div>
          <div class="mono muted" style="font-size:calc(12.5px * var(--fs-scale));">${reqMetaHtml} • R:${it.cost.resources} I:${it.cost.minerals.ironium} B:${it.cost.minerals.boranium} G:${it.cost.minerals.germanium}</div>
        </div>`;
      })
      .join("");

    const filterBtns = ["All", "Base", ...TECH_FIELDS, ...(showMtFilter ? ["Mystery Trader"] : [])]
      .map(
        (f) =>
          `<button class="quick-chip ${this.filterField === f ? "active" : ""}" data-tree-filter="${f}">${f}</button>`
      )
      .join("");

    this.bodyEl.innerHTML = `${specBarHtml}
      <div class="panel-box tt-research">
        <div class="row-between" style="flex-wrap:wrap;gap:10px;">
          <div style="flex:1;min-width:260px;">
            <h3>How Research Tax Works in Gaseous Orbs!</h3>
            <div class="muted" style="font-size:calc(13.5px * var(--fs-scale));">
              <strong>Tax %</strong> takes that share of every planet's gross resources <em>before</em> building Mines, Factories, or Ships.
              Any colony whose build queue is empty automatically sends <strong>100% of its unspent resources</strong> to Research!
            </div>
          </div>
          <div class="stat-cell" style="min-width:210px;">
            <div class="lbl">Projected Output (${activeField})</div>
            <div class="val accent">${hasGr ? `Focus ${activeRpYr} (${grTotalRpYr} tot)` : `${rpYr}`} RP/yr • ETA ${activeEta}</div>
            <div class="muted mono" style="font-size:calc(12.5px * var(--fs-scale));">${activeProgress} / ${activeCost} RP</div>
          </div>
        </div>

        <div class="row-actions" style="margin-top:10px;">
          <label class="row-actions">Focus
            <select id="tt-focus-field">${TECH_FIELDS.map((f) => `<option value="${f}" ${f === activeField ? "selected" : ""}>${f}</option>`).join("")}</select>
          </label>
          <label class="row-actions">Tax %
            <input id="tt-tax-pct" type="number" min="0" max="100" step="5" value="${activePct}" style="width:66px;" />
          </label>
          <label class="row-actions">After Level-Up
            <select id="tt-next-policy">
              <option value="SameField" ${nextPolicyVal === "SameField" ? "selected" : ""}>Keep Same Field</option>
              <option value="LowestField" ${nextPolicyVal === "LowestField" ? "selected" : ""}>Switch to Lowest Field</option>
              ${TECH_FIELDS.map((f) => `<option value="Field:${f}" ${nextPolicyVal === `Field:${f}` ? "selected" : ""}>Then -> ${f}</option>`).join("")}
            </select>
          </label>
        </div>
      </div>

      <div class="tech-grid tech-fields-grid">
        ${fieldCardsHtml}
      </div>

      <div class="panel-box">
        <div class="row-between" style="margin-bottom:8px;flex-wrap:wrap;gap:8px;">
          <h3>Hulls &amp; Components Tech Tree</h3>
          <div class="row-actions" style="flex-wrap:wrap;gap:10px;">
            <label class="row-actions" style="gap:5px;font-size:calc(12.5px * var(--fs-scale));cursor:pointer;">
              <input type="checkbox" id="tt-hide-gated" ${this.hideRaceGated ? "checked" : ""} />
              <span>Hide Race-Gated</span>
            </label>
            <div class="quick-list">${filterBtns}</div>
          </div>
        </div>
        <div class="tech-grid">${treeCardsHtml}</div>
      </div>
    `;

    this.bodyEl.querySelectorAll("[data-spec-modal-emp]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.callbacks.onSelectSpectatorFocusEmpire?.(Number(btn.dataset.specModalEmp));
      })
    );
    if (readOnly) {
      this.bodyEl
        .querySelectorAll("#tt-focus-field, #tt-tax-pct, #tt-next-policy")
        .forEach((el) => {
          el.disabled = true;
        });
      this.bodyEl.querySelectorAll("[data-target-field]").forEach((btn) => {
        btn.disabled = true;
      });
    } else {
      this.bodyEl.querySelector("#tt-focus-field")?.addEventListener("change", (e) => {
        this.callbacks.updateOrders((o) => {
          o.research_field = e.target.value;
        });
      });
      this.bodyEl.querySelector("#tt-tax-pct")?.addEventListener("change", (e) => {
        const val = Math.max(0, Math.min(100, Number(e.target.value || 0)));
        this.callbacks.updateOrders((o) => {
          o.research_pct = val;
        });
      });
      this.bodyEl.querySelector("#tt-next-policy")?.addEventListener("change", (e) => {
        const v = e.target.value;
        const policy = v.startsWith("Field:") ? { Field: v.slice(6) } : v;
        this.callbacks.updateOrders((o) => {
          o.next_research = policy;
        });
      });
      this.bodyEl.querySelectorAll("[data-focus-field]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const f = btn.dataset.focusField;
          this.callbacks.updateOrders((o) => {
            o.research_field = f;
          });
        })
      );
      this.bodyEl.querySelectorAll("[data-target-field]").forEach((btn) =>
        btn.addEventListener("click", () => {
          const f = btn.dataset.targetField;
          if (!f) return;
          this.callbacks.updateOrders((o) => {
            o.research_field = f;
          });
          this.callbacks.onToast?.(`Research focus set to ${f}!`);
        })
      );
    }
    this.bodyEl.querySelector("#tt-hide-gated")?.addEventListener("change", (e) => {
      this.hideRaceGated = Boolean(e.target.checked);
      this.render();
    });
    this.bodyEl.querySelectorAll("[data-tree-filter]").forEach((btn) =>
      btn.addEventListener("click", () => {
        this.filterField = btn.dataset.treeFilter;
        this.render();
      })
    );
    this.bodyEl.scrollTop = prevScroll;
  }
}
