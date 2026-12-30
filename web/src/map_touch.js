// Pure helpers behind the phone starmap: which labels to draw, how fleets are merged into
// one marker, and which objects a fingertip could have meant. No DOM or canvas access here.
import { describeFleetMapStatus, formatScannedFleetMotion, isTeammate } from "./api.js";

/** A fingertip can mean anything drawn this close to it (CSS px). */
export const TOUCH_RADIUS = 26;
/** Objects whose distances from the tap differ by less than this cannot be told apart. */
export const TOUCH_SLOP = 6;
/** Fleets drawn closer together than this share one counted marker. */
export const FLEET_CLUSTER_RADIUS = 20;

/** How many labels fit comfortably in the visible map: a budget per screen area, not per zoom level. */
export function mapLabelBudget(width, height, fontPx = 15) {
  const perLabel = 15000 * (fontPx / 15) ** 2;
  return Math.max(5, Math.round((Math.max(0, width) * Math.max(0, height)) / perLabel));
}

/** The biggest worlds are named first; empty stars only once those are all placed. */
export function planetLabelRank({ owned = null, intel = null, hab = null, selected = false }) {
  if (selected) return 1e12;
  const pop = owned ? owned.population || 0 : intel?.owner ? intel.estimated_pop || 0 : 0;
  if (!owned && !intel?.owner) return Math.max(0, Number(hab) || 0);
  const hasBase = Boolean(owned?.starbase || intel?.has_starbase);
  return 1000 + pop + (hasBase ? 300_000 : 0) + (owned ? 100_000 : 0) + (owned?.is_homeworld ? 1e9 : 0);
}

const overlaps = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/**
 * Places labels in rank order beside their markers and leaves out any that would cover
 * another label or marker. A label marked `force` (the selected object) is always placed.
 * Requests: { text, x, y, r, w, rank, force }. Returns { ...request, lx, ly } with ly the baseline.
 */
export function placeMapLabels(requests, { bounds, obstacles = [], budget = Infinity, fontPx = 15 }) {
  const placed = [];
  const taken = [];
  const h = Math.round(fontPx * 1.15);
  const pad = 3;
  const ranked = [...requests].sort((a, b) => b.rank - a.rank);
  for (const req of ranked) {
    if (placed.length >= budget && !req.force) continue;
    const { x, y, r, w } = req;
    if (x < bounds.x1 || x > bounds.x2 || y < bounds.y1 || y > bounds.y2) continue;
    const spots = [
      [x + r + 5, y - h / 2],
      [x - r - 5 - w, y - h / 2],
      [x - w / 2, y + r + 3],
      [x - w / 2, y - r - 3 - h],
    ];
    const boxAt = ([bx, by]) => ({ x: bx, y: by, w, h });
    const inside = (b) => b.x >= bounds.x1 && b.x + b.w <= bounds.x2 && b.y >= bounds.y1 && b.y + b.h <= bounds.y2;
    const free = (b) => {
      const grown = { x: b.x - pad, y: b.y - pad / 2, w: b.w + 2 * pad, h: b.h + pad };
      return !taken.some((t) => overlaps(grown, t)) && !obstacles.some((o) => overlaps(b, o));
    };
    let box = spots.map(boxAt).find((b) => inside(b) && free(b));
    if (!box && req.force) {
      box = boxAt(spots[2]);
      box.x = Math.max(bounds.x1, Math.min(bounds.x2 - w, box.x));
      box.y = Math.max(bounds.y1, Math.min(bounds.y2 - h, box.y));
    }
    if (!box) continue;
    taken.push(box);
    placed.push({ ...req, lx: box.x, ly: box.y + h * 0.8 });
  }
  return placed;
}

const RIM_ANGLES = [90, 270, 60, 120, 240, 300, 30, 150, 0, 180, 210, 330].map((d) => (d * Math.PI) / 180);

/**
 * Finds a spot on the outline of a group of circles for its caption: centred on the largest
 * circle's edge or just outside it, never on a stretch of edge inside another circle of the group,
 * under a toolbar, or over an obstacle, and slid sideways where the screen ends. It also stays
 * off the `avoid` circles, which it could be mistaken for naming. Null when nothing fits, unless
 * `force` is set: then it covers as little as it can, but never another caption (`taken`).
 */
export function rimLabelBox(circles, { w, h, bounds, obstacles = [], taken = [], avoid = [], force = false }) {
  const bySize = [...circles].sort((a, b) => b.r - a.r).slice(0, 24);
  // On the edge itself if possible, else just outside it
  const spots = [0, h * 1.1].flatMap((out) => bySize.flatMap((c) => RIM_ANGLES.map((a) => [c, a, c.r + out])));
  let best = null;
  let bestCovered = Infinity;
  for (const [c, a, r] of spots) {
    const px = c.sx + Math.cos(a) * r;
    const py = c.sy + Math.sin(a) * r;
    if (px < bounds.x1 || px > bounds.x2 || py - h / 2 < bounds.y1 || py + h / 2 > bounds.y2) continue;
    const box = { x: Math.max(bounds.x1, Math.min(bounds.x2 - w, px - w / 2)), y: py - h / 2, w, h };
    if (circles.some((o) => o !== c && Math.hypot(o.sx - px, o.sy - py) < o.r - 0.5)) continue;
    if (taken.some((o) => overlaps(box, o))) continue;
    let covered = 0;
    for (const o of obstacles) {
      if (!overlaps(box, o)) continue;
      covered +=
        (Math.min(box.x + w, o.x + o.w) - Math.max(box.x, o.x)) * (Math.min(box.y + h, o.y + o.h) - Math.max(box.y, o.y));
    }
    if (covered >= bestCovered || (covered > 0 && !force)) continue;
    const touches = (o) =>
      Math.hypot(
        o.sx - Math.max(box.x, Math.min(box.x + w, o.sx)),
        o.sy - Math.max(box.y, Math.min(box.y + h, o.sy))
      ) < o.r;
    if (avoid.some(touches)) continue;
    if (covered === 0) return box;
    best = box;
    bestCovered = covered;
  }
  return best;
}

const MINE_NAMES = { Standard: "mines", Heavy: "heavy mines", SpeedTrap: "speed traps" };

/** Caption of a minefield: whose it is comes first, since that decides whether it is a danger. */
export function minefieldCaption(gameState, mf) {
  const kind = MINE_NAMES[mf.mine_type] || "mines";
  if (gameState?.spectator_omniscient) return kind[0].toUpperCase() + kind.slice(1);
  const whose = mf.owner === gameState?.human_empire_id ? "Your" : isTeammate(gameState, mf.owner) ? "Ally" : "Enemy";
  return `${whose} ${kind}`;
}

/**
 * Merges fleets of one empire that would be drawn on top of each other. Every entry keeps its
 * fleet but moves to its cluster's position; `lead` marks the one that is drawn, carrying the
 * number of fleets (`count`) and their combined mass. `isPinned` fleets lead their cluster.
 */
export function clusterFleetEntries(entries, { radius = FLEET_CLUSTER_RADIUS, isPinned = () => false } = {}) {
  const cells = new Map();
  const cellOf = (v) => Math.floor(v / radius);
  const order = [...entries.filter(isPinned), ...entries.filter((e) => !isPinned(e))];
  for (const entry of order) {
    const cx = cellOf(entry.sx);
    const cy = cellOf(entry.sy);
    let best = null;
    let bestD = radius;
    for (let dx = -1; dx <= 1; dx++) {
      for (let dy = -1; dy <= 1; dy++) {
        for (const c of cells.get(`${cx + dx},${cy + dy}`) || []) {
          if (c.isOwned !== entry.isOwned || c.fl.owner !== entry.fl.owner) continue;
          const d = Math.hypot(c.sx - entry.sx, c.sy - entry.sy);
          if (d < bestD) {
            bestD = d;
            best = c;
          }
        }
      }
    }
    if (best) {
      best.count += 1;
      best.members.push(entry.fl);
      best.mass = (best.mass || 0) + (entry.mass || 0);
      entry.sx = best.sx;
      entry.sy = best.sy;
      entry.lead = false;
    } else {
      entry.lead = true;
      entry.count = 1;
      entry.members = [entry.fl];
      const key = `${cx},${cy}`;
      if (!cells.has(key)) cells.set(key, []);
      cells.get(key).push(entry);
    }
  }
  return entries;
}

/**
 * Keeps the hits a tap could have meant: the nearest one, plus any about as close.
 * More than one left means the player has to say which.
 */
export function ambiguousHits(hits, slop = TOUCH_SLOP) {
  if (hits.length < 2) return hits;
  const sorted = [...hits].sort((a, b) => a.dist - b.dist);
  return sorted.filter((h) => h.dist <= sorted[0].dist + slop);
}

/** Name, one line of detail and an ownership tone for a row in the "Which one?" list. */
export function describeMapHit(gameState, hit) {
  const it = hit.item;
  const me = gameState?.human_empire_id;
  const toneOf = (owner) => (owner == null ? "none" : owner === me ? "own" : isTeammate(gameState, owner) ? "ally" : "enemy");
  if (hit.kind === "planet") {
    const owned = (gameState?.view?.owned_planets || []).find((p) => p.id === it.id);
    const owner = owned ? me : it.intel?.owner ?? null;
    const tone = toneOf(owner);
    const pop = owned ? owned.population : it.intel?.estimated_pop;
    const popTxt = pop ? ` • ${pop.toLocaleString()} people` : "";
    const detail =
      tone === "own"
        ? `Your planet${popTxt}`
        : tone === "ally"
          ? `Ally planet${popTxt}`
          : tone === "enemy"
            ? `Enemy planet${popTxt}`
            : it.hab_now != null
              ? `Empty star • habitability ${it.hab_now}%`
              : "Unexplored star";
    return { title: it.name, detail, tone, icon: "planet" };
  }
  if (hit.kind === "owned_fleet" || hit.kind === "scanned_fleet") {
    const ships = it.total_ships ?? Object.values(it.ships || {}).reduce((a, b) => a + b, 0);
    const shipTxt = `${ships} ship${ships === 1 ? "" : "s"}`;
    const isOwn = hit.kind === "owned_fleet";
    const status = isOwn ? describeFleetMapStatus(gameState, it).label : formatScannedFleetMotion(it).shortText;
    const tone = isOwn ? "own" : toneOf(it.owner);
    const lead = isOwn ? "" : tone === "ally" ? "Ally • " : "Enemy • ";
    return { title: `${it.name} #${it.id}`, detail: `${lead}${shipTxt} • ${status}`, tone, icon: "fleet" };
  }
  const plain = {
    mystery_trader: ["Mystery Trader", `Warp ${it.warp}`],
    wormhole: ["Wormhole", String(it.stability || "")],
    packet: ["Mineral packet", `Warp ${it.warp}`],
    salvage: ["Salvage", "Drifting minerals"],
  }[hit.kind] || ["Object", ""];
  return { title: plain[0], detail: plain[1], tone: "none", icon: "other" };
}
