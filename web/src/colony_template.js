// The build queue a player wants on every new colony. It is offered, never applied unasked, and is
// kept in this browser only: each game has its own, and a new game starts with the last one saved.
import { isPlanetIdle, parseQueueKind, sanitizeQueueTemplate } from "./api.js";

const KEY = "stars_colony_template_v1";
const MAX_GAMES = 30;

const isDesignItem = (item) => item.kind !== null && typeof item.kind === "object";

/** What a colony just founded can build: ships and packets need a starbase, a working world's business. */
export function templateItemsFrom(queue, designs = [], isAr = false) {
  const ids = new Set(designs.map((d) => d.id));
  return sanitizeQueueTemplate(queue, ids, isAr, false).filter(
    (item) => !(isDesignItem(item) && "Ship" in item.kind) && !parseQueueKind(item.kind).isPacket
  );
}

/** Colonies with nothing queued and nothing built yet, except those already dealt with. */
export function newColonies(gameState, handled = []) {
  const skip = new Set(handled);
  return (gameState?.view?.owned_planets || []).filter(
    (p) => !p.is_homeworld && !skip.has(p.id) && !p.mines && !p.factories && isPlanetIdle(gameState, p)
  );
}

/** The template as it applies to one planet: without what is there already, or what no longer exists. */
export function templateForPlanet(gameState, items, planet) {
  const emp = gameState?.view?.empire;
  const ids = new Set((emp?.designs || []).map((d) => d.id));
  ids.delete(planet.starbase?.design_id);
  return sanitizeQueueTemplate(items, ids, emp?.race?.prt === "Ar", Boolean(planet.has_scanner));
}

/** "Auto Factory ×10, Auto Mine ×10" */
export function describeTemplate(items, designs = []) {
  return (items || [])
    .map((item) => {
      const kind = parseQueueKind(item.kind);
      const name = kind.label || designs.find((d) => d.id === kind.designId)?.name || "Starbase";
      return item.count > 1 ? `${name} ×${item.count}` : name;
    })
    .join(", ");
}

export function sameQueue(a, b) {
  const plain = (queue) => JSON.stringify((queue || []).map((item) => [item.kind, item.count]));
  return plain(a) === plain(b);
}

export class ColonyTemplates {
  constructor(storage) {
    this.storage = storage;
  }

  read(userId) {
    try {
      const saved = JSON.parse(this.storage.getItem(`${KEY}_u${userId}`));
      return {
        last: Array.isArray(saved?.last) ? saved.last : [],
        games: saved?.games || {},
        order: Array.isArray(saved?.order) ? saved.order : [],
      };
    } catch {
      return { last: [], games: {}, order: [] };
    }
  }

  update(userId, gameId, change) {
    const saved = this.read(userId);
    const game = saved.games[gameId] || {};
    change(game, saved);
    // The game in play goes last, so the ones left alone for longest are dropped first
    const order = [...saved.order.filter((id) => id !== gameId), gameId].slice(-MAX_GAMES);
    const games = Object.fromEntries(order.map((id) => [id, id === gameId ? game : saved.games[id]]));
    try {
      this.storage.setItem(`${KEY}_u${userId}`, JSON.stringify({ last: saved.last, games, order }));
      return true;
    } catch {
      return false;
    }
  }

  items(userId, gameId) {
    const saved = this.read(userId);
    return saved.games[gameId]?.items || saved.last;
  }

  /** Colonies that had the template, or a "Not now": they are not offered it again. */
  handled(userId, gameId) {
    return this.read(userId).games[gameId]?.handled || [];
  }

  /** Designs belong to one game, so a template carries over to other games without them. */
  save(userId, gameId, items) {
    return this.update(userId, gameId, (game, saved) => {
      game.items = items;
      saved.last = items.filter((item) => !isDesignItem(item));
    });
  }

  /** `ownedIds`: a world lost and settled again counts as new. */
  markHandled(userId, gameId, planetIds, ownedIds) {
    const owned = new Set(ownedIds);
    return this.update(userId, gameId, (game) => {
      game.handled = [...new Set([...(game.handled || []), ...planetIds])].filter((id) => owned.has(id));
    });
  }
}
