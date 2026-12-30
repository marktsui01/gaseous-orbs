// What kind of ship a fleet is, and the map shape that stands for it.

/**
 * Shapes are outlines in a box from -1 to 1 with the nose up. None is a circle (planets) or a
 * diamond (packets and salvage), and each differs from the others in outline, not just in detail,
 * so they still read at a dozen pixels.
 */
export const SHIP_TYPES = {
  bomber: {
    label: "Bomber",
    points: [[0, -0.62], [1.2, 0.3], [1.2, 0.8], [0.5, 0.42], [0, 0.85], [-0.5, 0.42], [-1.2, 0.8], [-1.2, 0.3]],
  },
  warship: {
    label: "Warship",
    points: [[0, -1.15], [0.38, -0.2], [1, 0.25], [1, 0.95], [0.36, 0.62], [0, 0.95], [-0.36, 0.62], [-1, 0.95], [-1, 0.25], [-0.38, -0.2]],
  },
  colony: { label: "Colony ship", points: [[0, -1.05], [0.95, -0.15], [0.95, 0.85], [-0.95, 0.85], [-0.95, -0.15]] },
  minelayer: {
    label: "Minelayer",
    points: Array.from({ length: 12 }, (_, i) => {
      const r = i % 2 ? 0.5 : 1.15;
      const a = (i * Math.PI) / 6;
      return [r * Math.sin(a), -r * Math.cos(a)];
    }),
  },
  miner: { label: "Miner", points: [[-1, -0.8], [1, -0.8], [1, -0.4], [0, 1.05], [-1, -0.4]] },
  freighter: { label: "Freighter", points: [[-1.05, -0.65], [1.05, -0.65], [1.05, 0.65], [-1.05, 0.65]] },
  tanker: {
    label: "Fuel tanker",
    points: [[0, -1.2], [0.42, -0.4], [0.74, 0.2], [0.62, 0.72], [0, 1], [-0.62, 0.72], [-0.74, 0.2], [-0.42, -0.4]],
  },
  scout: { label: "Scout", points: [[0, -1.2], [0.55, 0.95], [0, 0.55], [-0.55, 0.95]] },
  unknown: { label: "Unknown ship", points: [[0, -1], [0.83, 0.67], [-0.83, 0.67]] },
};

/** With several kinds together, the icon shows the one that matters most: the first of these. */
const PRIORITY = Object.keys(SHIP_TYPES);

/** Indexes the catalog once, for shipTypeOfDesign. */
export function shipTypeLookup(catalog) {
  return {
    hulls: new Map((catalog?.hulls || []).map((h) => [h.id, h])),
    kinds: new Map(
      (catalog?.components || []).map((c) => [c.id, typeof c.kind === "string" ? c.kind : Object.keys(c.kind || {})[0]])
    ),
  };
}

/** A design is what its parts let it do; the hull only decides when the parts do not. */
export function shipTypeOfDesign(design, lookup) {
  if (!design || !lookup?.hulls?.size) return "unknown";
  const has = new Set((design.slots || []).filter((s) => s.count > 0).map((s) => lookup.kinds.get(s.component)));
  const hull = lookup.hulls.get(design.hull);
  if (has.has("Bomb")) return "bomber";
  if (has.has("ColonyPod") || has.has("OrbitalConstructionPod")) return "colony";
  if (has.has("Miner")) return "miner";
  const armed = has.has("Beam") || has.has("Torpedo");
  if (has.has("MineLayer") && (!armed || /MineLayer/.test(design.hull))) return "minelayer";
  if (armed) return "warship";
  if (hull?.cargo_capacity > 0 || has.has("Cargo")) return "freighter";
  if (hull?.fuel_gen_per_year > 0) return "tanker";
  return hull ? "scout" : "unknown";
}

/** Whichever of these types matters most. */
export function leadShipType(types) {
  return PRIORITY.find((t) => types.includes(t)) || "unknown";
}

/**
 * The type a fleet is drawn as. Enemy fleets only list designs you have met in battle, so the
 * rest stay "unknown": the map must not give away more than your scanners know.
 */
export function fleetShipType(gameState, fleet, lookup) {
  const known = (fleet?.ships_by_design || []).map(([design]) => design);
  if (!known.length && fleet?.ships && fleet.owner === gameState?.view?.empire?.id) {
    for (const d of gameState.view.empire.designs || []) {
      if (fleet.ships[d.id] > 0) known.push(d);
    }
  }
  return leadShipType(known.map((d) => shipTypeOfDesign(d, lookup)));
}

/** Adds the outline of a ship type to the canvas path, `r` px from the middle to the edge. */
export function traceShipIcon(ctx, type, x, y, r) {
  const { points } = SHIP_TYPES[type] || SHIP_TYPES.unknown;
  ctx.beginPath();
  points.forEach(([px, py], i) => (i ? ctx.lineTo(x + px * r, y + py * r) : ctx.moveTo(x + px * r, y + py * r)));
  ctx.closePath();
}

/** The same outline for HTML; it takes the colour of the text around it. */
export function shipIconSvg(type) {
  const { points } = SHIP_TYPES[type] || SHIP_TYPES.unknown;
  const pts = points.map(([x, y]) => `${x.toFixed(2)},${y.toFixed(2)}`).join(" ");
  return `<svg class="ship-icon" viewBox="-1.3 -1.3 2.6 2.6" aria-hidden="true"><polygon points="${pts}" /></svg>`;
}

/** Every icon with its name. */
export function shipLegendHtml() {
  return Object.keys(SHIP_TYPES)
    .map((t) => `<span>${shipIconSvg(t)} ${SHIP_TYPES[t].label}</span>`)
    .join("");
}
