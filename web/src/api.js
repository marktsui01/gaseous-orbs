export const SAVED_ACCOUNTS_KEY = "stars_saved_accounts_v1";
export const ACTIVE_TOKEN_KEY = "stars_active_token_v1";

function defaultLocalStorage() {
  try {
    return typeof globalThis.localStorage !== "undefined" ? globalThis.localStorage : null;
  } catch {
    return null;
  }
}

function defaultSessionStorage() {
  try {
    return typeof globalThis.sessionStorage !== "undefined" ? globalThis.sessionStorage : null;
  } catch {
    return null;
  }
}

export function loadSavedAccounts(storage = defaultLocalStorage()) {
  if (!storage) return [];
  try {
    const raw = storage.getItem(SAVED_ACCOUNTS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    const seen = new Set();
    const clean = [];
    for (const entry of parsed) {
      const token = typeof entry?.token === "string" ? entry.token.trim() : "";
      const username = typeof entry?.username === "string" ? entry.username.trim() : "";
      if (!token || !username || seen.has(token)) continue;
      seen.add(token);
      clean.push({
        id: entry.id ?? null,
        username,
        token,
        createdAt: entry.createdAt || null,
      });
    }
    return clean;
  } catch {
    return [];
  }
}

export function upsertSavedAccount(account, storage = defaultLocalStorage()) {
  const token = typeof account?.token === "string" ? account.token.trim() : "";
  const username = typeof account?.username === "string" ? account.username.trim() : "";
  if (!token || !username) return loadSavedAccounts(storage);
  const entry = {
    id: account.id ?? null,
    username,
    token,
    createdAt: account.createdAt || null,
  };
  const normName = username.toLowerCase();
  const prev = loadSavedAccounts(storage).filter(
    (a) =>
      a.token !== token &&
      !(entry.id != null && a.id != null && a.id === entry.id) &&
      a.username.toLowerCase() !== normName
  );
  const next = [entry, ...prev];
  if (storage) {
    storage.setItem(SAVED_ACCOUNTS_KEY, JSON.stringify(next));
  }
  return next;
}

export function removeSavedAccount(tokenOrUserId, storage = defaultLocalStorage()) {
  const prev = loadSavedAccounts(storage);
  const next = prev.filter((a) => {
    if (typeof tokenOrUserId === "number") {
      return a.id !== tokenOrUserId;
    }
    return a.token !== tokenOrUserId;
  });
  if (storage) {
    if (next.length > 0) {
      storage.setItem(SAVED_ACCOUNTS_KEY, JSON.stringify(next));
    } else {
      storage.removeItem(SAVED_ACCOUNTS_KEY);
    }
  }
  return next;
}

export function getActiveAuthToken(sessionStore = defaultSessionStorage()) {
  if (!sessionStore) return null;
  try {
    const raw = sessionStore.getItem(ACTIVE_TOKEN_KEY);
    const trimmed = typeof raw === "string" ? raw.trim() : "";
    return trimmed || null;
  } catch {
    return null;
  }
}

export function setActiveAuthToken(token, sessionStore = defaultSessionStorage()) {
  if (!sessionStore) return;
  try {
    const trimmed = typeof token === "string" ? token.trim() : "";
    if (trimmed) {
      sessionStore.setItem(ACTIVE_TOKEN_KEY, trimmed);
    } else {
      sessionStore.removeItem(ACTIVE_TOKEN_KEY);
    }
  } catch {
    // Ignore storage access errors in restricted contexts
  }
}

export function getAuthHeaders(explicitToken = null, sessionStore = defaultSessionStorage()) {
  const tok =
    typeof explicitToken === "string" && explicitToken.trim()
      ? explicitToken.trim()
      : getActiveAuthToken(sessionStore);
  return tok ? { Authorization: `Bearer ${tok}` } : {};
}

export function lastGameStorageKey(userId) {
  return userId != null ? `stars_last_game_id_u${userId}` : "stars_last_game_id";
}

async function requestJson(url, options = {}) {
  const opts = { ...options };
  const useAuth = opts.auth !== false;
  const explicitToken = opts.token || null;
  delete opts.auth;
  delete opts.token;
  const headers = {
    ...(useAuth ? getAuthHeaders(explicitToken) : {}),
    ...(opts.headers || {}),
  };
  if (opts.body !== undefined && typeof opts.body !== "string") {
    opts.body = JSON.stringify(opts.body);
    headers["Content-Type"] = headers["Content-Type"] || "application/json";
  }
  opts.headers = headers;
  const resp = await fetch(url, opts);
  const text = await resp.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { error: text };
    }
  }
  if (!resp.ok) {
    const msg = data?.error || `${resp.status} ${resp.statusText}`;
    const err = new Error(msg);
    err.status = resp.status;
    err.code = data?.code || null;
    throw err;
  }
  return data;
}

async function requestBinary(url, { method = "POST", body, contentType = "application/wasm", headers: extra = {} } = {}) {
  const hasContentType = Object.keys(extra).some((k) => k.toLowerCase() === "content-type");
  const headers = {
    ...getAuthHeaders(),
    ...(hasContentType ? {} : { "Content-Type": contentType }),
    ...extra,
  };
  const resp = await fetch(url, { method, headers, body });
  const text = await resp.text();
  let data = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = { error: text };
    }
  }
  if (!resp.ok) {
    const msg = data?.error || `${resp.status} ${resp.statusText}`;
    const err = new Error(msg);
    err.status = resp.status;
    err.code = data?.code || null;
    throw err;
  }
  return data;
}

export const api = {
  health: () => requestJson("/api/health", { auth: false }),
  authRegister: (username) =>
    requestJson("/api/auth/register", { method: "POST", body: { username }, auth: false }),
  authLogin: (token) =>
    requestJson("/api/auth/login", { method: "POST", body: { token }, auth: false }),
  authMe: (token = null) => requestJson("/api/auth/me", token ? { token } : {}),
  catalog: () => requestJson("/api/catalog", { auth: false }),
  previewRace: (race) => requestJson("/api/race/preview", { method: "POST", body: race, auth: false }),
  listScenarios: () => requestJson("/api/scenarios", { auth: false }),
  listGames: () => requestJson("/api/games"),
  createGame: (payload) => requestJson("/api/games", { method: "POST", body: payload }),
  createLobby: (payload) => requestJson("/api/games/lobby", { method: "POST", body: payload }),
  joinLobby: (inviteCode) =>
    requestJson("/api/games/join", { method: "POST", body: { invite_code: inviteCode } }),
  getLobby: (id) => requestJson(`/api/games/${id}/lobby`),
  updateLobbyConfig: (id, payload) =>
    requestJson(`/api/games/${id}/lobby/config`, { method: "PUT", body: payload }),
  updateLobbySeat: (id, payload) =>
    requestJson(`/api/games/${id}/lobby/seat`, { method: "PUT", body: payload }),
  leaveLobby: (id) => requestJson(`/api/games/${id}/lobby/leave`, { method: "POST" }),
  regenerateLobbyCode: (id) =>
    requestJson(`/api/games/${id}/lobby/invite-code`, { method: "POST" }),
  startLobby: (id) => requestJson(`/api/games/${id}/start`, { method: "POST" }),
  submitTurn: (id, payload = {}) =>
    requestJson(`/api/games/${id}/submit-turn`, { method: "POST", body: payload }),
  forceTurn: (id) => requestJson(`/api/games/${id}/force-turn`, { method: "POST" }),
  getTurnStatus: (id) => requestJson(`/api/games/${id}/turn-status`),
  createFromScenario: (payload) =>
    requestJson("/api/games/from-scenario", { method: "POST", body: payload }),
  getGame: (id) => requestJson(`/api/games/${id}`),
  deleteGame: (id) => requestJson(`/api/games/${id}`, { method: "DELETE" }),
  putOrders: (id, orders, turnId = null) =>
    requestJson(
      turnId != null
        ? `/api/games/${id}/orders?turn_id=${encodeURIComponent(turnId)}`
        : `/api/games/${id}/orders`,
      { method: "PUT", body: orders }
    ),
  previewDesign: (id, design) =>
    requestJson(`/api/games/${id}/designs/preview`, { method: "POST", body: design }),
  createDesign: (id, design) =>
    requestJson(`/api/games/${id}/designs`, { method: "POST", body: design }),
  deleteDesign: (id, designId) =>
    requestJson(`/api/games/${id}/designs/${designId}`, { method: "DELETE" }),
  mergeFleets: (id, payload) =>
    requestJson(`/api/games/${id}/fleets/merge`, { method: "POST", body: payload }),
  splitFleet: (id, payload) =>
    requestJson(`/api/games/${id}/fleets/split`, { method: "POST", body: payload }),
  transferCargo: (id, payload) =>
    requestJson(`/api/games/${id}/fleets/cargo`, { method: "POST", body: payload }),
  transferSalvage: (id, payload) =>
    requestJson(`/api/games/${id}/fleets/salvage`, { method: "POST", body: payload }),
  transferFuel: (id, payload) =>
    requestJson(`/api/games/${id}/fleets/fuel`, { method: "POST", body: payload }),
  renameFleet: (id, fleetId, name) =>
    requestJson(`/api/games/${id}/fleets/${fleetId}/rename`, {
      method: "PUT",
      body: { name },
    }),
  advanceTurn: (id, orders, branchName = null) => {
    const body = {};
    if (orders) body.orders = orders;
    if (branchName) body.branch_name = branchName;
    return requestJson(`/api/games/${id}/turn`, {
      method: "POST",
      body,
    });
  },
  getHistory: (id) => requestJson(`/api/games/${id}/history`),
  getTurnReplays: (id, turnId) =>
    requestJson(`/api/games/${id}/history/${turnId}/replays`),
  getScoreHistory: (id, branch = null, fullBranch = false) => {
    const params = new URLSearchParams();
    if (branch) params.set("branch", branch);
    if (fullBranch) params.set("full_branch", "true");
    const qs = params.toString();
    return requestJson(
      qs ? `/api/games/${id}/score-history?${qs}` : `/api/games/${id}/score-history`
    );
  },
  checkoutTurn: (id, turnId) =>
    requestJson(`/api/games/${id}/checkout`, {
      method: "POST",
      body: { turn_id: turnId },
    }),
  renameBranch: (id, oldName, newName) =>
    requestJson(`/api/games/${id}/branches/rename`, {
      method: "PUT",
      body: { old_name: oldName, new_name: newName },
    }),
  exportGame: (id) => requestJson(`/api/games/${id}/export`),
  importGame: (payload) => requestJson("/api/games/import", { method: "POST", body: payload }),
  renameGame: (id, name) =>
    requestJson(`/api/games/${id}/rename`, { method: "PUT", body: { name } }),
  setGameSpectate: (id, publicSpectate) =>
    requestJson(`/api/games/${id}/spectate`, {
      method: "PUT",
      body: { public_spectate: Boolean(publicSpectate) },
    }),
  listPublicGames: ({ status = null, type = null } = {}) => {
    const params = new URLSearchParams();
    if (status && status !== "all") params.set("status", status);
    if (type && type !== "all") params.set("type", type);
    const qs = params.toString();
    return requestJson(qs ? `/api/public/games?${qs}` : "/api/public/games", { auth: false });
  },
  getPublicGame: (id, { turnId = null, pov = null, empireId = null, signal = null } = {}) => {
    const params = new URLSearchParams();
    if (turnId != null) params.set("turn_id", String(turnId));
    if (pov) params.set("pov", String(pov));
    if (empireId != null) params.set("empire_id", String(empireId));
    const qs = params.toString();
    return requestJson(qs ? `/api/public/games/${id}?${qs}` : `/api/public/games/${id}`, {
      auth: false,
      ...(signal ? { signal } : {}),
    });
  },
  getPublicGameStatus: (id) => requestJson(`/api/public/games/${id}/status`, { auth: false }),
  getPublicHistory: (id, { pov = null, empireId = null } = {}) => {
    const params = new URLSearchParams();
    if (pov) params.set("pov", String(pov));
    if (empireId != null) params.set("empire_id", String(empireId));
    const qs = params.toString();
    return requestJson(
      qs ? `/api/public/games/${id}/history?${qs}` : `/api/public/games/${id}/history`,
      { auth: false }
    );
  },
  getPublicTurnReplays: (id, turnId, { pov = null, empireId = null } = {}) => {
    const params = new URLSearchParams();
    if (pov) params.set("pov", String(pov));
    if (empireId != null) params.set("empire_id", String(empireId));
    const qs = params.toString();
    return requestJson(
      qs
        ? `/api/public/games/${id}/history/${turnId}/replays?${qs}`
        : `/api/public/games/${id}/history/${turnId}/replays`,
      { auth: false }
    );
  },
  getPublicScoreHistory: (id, { branch = null, fullBranch = false, turnId = null } = {}) => {
    const params = new URLSearchParams();
    if (branch) params.set("branch", branch);
    if (fullBranch) params.set("full_branch", "true");
    if (turnId != null) params.set("turn_id", String(turnId));
    const qs = params.toString();
    return requestJson(
      qs ? `/api/public/games/${id}/score-history?${qs}` : `/api/public/games/${id}/score-history`,
      { auth: false }
    );
  },
  arenaListMyBots: ({ includeRetired = false } = {}) =>
    requestJson(includeRetired ? "/api/arena/v1/bots?include_retired=true" : "/api/arena/v1/bots"),
  arenaGetBot: (botId) => requestJson(`/api/arena/v1/bots/${botId}`),
  arenaSaveBot: (payload) =>
    requestJson("/api/arena/v1/bots", { method: "POST", body: payload }),
  arenaUploadWasmBot: ({ name, prt, category = "algorithmic", file, idempotencyKey = null }) => {
    const params = new URLSearchParams();
    if (name != null) params.set("name", String(name));
    if (prt != null) params.set("prt", String(prt));
    if (category != null) params.set("category", String(category));
    const headers = idempotencyKey ? { "Idempotency-Key": idempotencyKey } : {};
    return requestBinary(`/api/arena/v1/bots/wasm?${params.toString()}`, {
      method: "POST",
      body: file,
      contentType: "application/wasm",
      headers,
    });
  },
  arenaUploadWasmVersion: (botId, { prt = null, file, idempotencyKey = null }) => {
    const params = new URLSearchParams();
    if (prt) params.set("prt", prt);
    const qs = params.toString();
    const headers = idempotencyKey ? { "Idempotency-Key": idempotencyKey } : {};
    return requestBinary(
      qs ? `/api/arena/v1/bots/${botId}/versions?${qs}` : `/api/arena/v1/bots/${botId}/versions`,
      {
        method: "POST",
        body: file,
        contentType: "application/wasm",
        headers,
      }
    );
  },
  arenaRetireBot: (botId) =>
    requestJson(`/api/arena/v1/bots/${botId}/retire`, { method: "POST" }),
  arenaStartRun: (payload) =>
    requestJson("/api/arena/v1/runs", { method: "POST", body: payload }),
  arenaLeaderboard: ({ division = "gauntlet", tier = null, prt = null, category = null, kind = null } = {}) => {
    const params = new URLSearchParams();
    if (division && division !== "gauntlet") params.set("division", String(division));
    if (tier && tier !== "all") params.set("tier", String(tier));
    if (prt && prt !== "all") params.set("prt", String(prt));
    if (category && category !== "all") params.set("category", String(category));
    if (kind && kind !== "all") params.set("kind", String(kind));
    const qs = params.toString();
    return requestJson(qs ? `/api/arena/v1/leaderboard?${qs}` : "/api/arena/v1/leaderboard", {
      auth: false,
    });
  },
  arenaPlayableBots: () => requestJson("/api/arena/v1/playable-bots", { auth: false }),
  arenaGetSeries: (seriesId, { signal = null } = {}) =>
    requestJson(`/api/arena/v1/series/${seriesId}`, {
      auth: false,
      ...(signal ? { signal } : {}),
    }),
  arenaAbandonRun: (seriesId) =>
    requestJson(`/api/arena/v1/runs/${seriesId}/abandon`, { method: "POST" }),
  arenaGetGame: (
    seriesId,
    gameIdx,
    { turnId = null, pov = null, empireId = null, signal = null } = {}
  ) => {
    const params = new URLSearchParams();
    if (turnId != null) params.set("turn_id", String(turnId));
    if (pov) params.set("pov", String(pov));
    if (empireId != null) params.set("empire_id", String(empireId));
    const qs = params.toString();
    const base = `/api/arena/v1/series/${seriesId}/games/${gameIdx}`;
    return requestJson(qs ? `${base}?${qs}` : base, {
      auth: false,
      ...(signal ? { signal } : {}),
    });
  },
  arenaGetHistory: (seriesId, gameIdx, { pov = null, signal = null } = {}) => {
    const params = new URLSearchParams();
    if (pov) params.set("pov", String(pov));
    const qs = params.toString();
    const base = `/api/arena/v1/series/${seriesId}/games/${gameIdx}/history`;
    return requestJson(qs ? `${base}?${qs}` : base, {
      auth: false,
      ...(signal ? { signal } : {}),
    });
  },
  arenaGetTurnReplays: (seriesId, gameIdx, turnId, { pov = null } = {}) => {
    const params = new URLSearchParams();
    if (pov) params.set("pov", String(pov));
    const qs = params.toString();
    const base = `/api/arena/v1/series/${seriesId}/games/${gameIdx}/history/${turnId}/replays`;
    return requestJson(qs ? `${base}?${qs}` : base, { auth: false });
  },
  arenaGetScoreHistory: (seriesId, gameIdx) =>
    requestJson(`/api/arena/v1/series/${seriesId}/games/${gameIdx}/score-history`, {
      auth: false,
    }),
};

export function arenaShareUrl(
  seriesId,
  gameIdx,
  origin = globalThis.location?.origin || "",
  turnId = null
) {
  const sNum = Number(seriesId);
  const gNum = Number(gameIdx);
  if (!Number.isInteger(sNum) || sNum <= 0 || !Number.isInteger(gNum) || gNum < 0) return "";
  const base = String(origin || "").replace(/\/+$/, "");
  let url = `${base}/?arena_series=${sNum}&arena_game=${gNum}`;
  if (turnId !== null && turnId !== undefined && turnId !== "") {
    const tNum = Number(turnId);
    if (Number.isSafeInteger(tNum) && tNum >= 0) {
      url += `&turn_id=${tNum}`;
    }
  }
  return url;
}

export function parseArenaParamsFromSearch(search = "") {
  const params = new URLSearchParams(String(search || ""));
  const rawSeries = params.get("arena_series");
  const rawGame = params.get("arena_game");
  if (!rawSeries || !/^\d+$/.test(rawSeries.trim())) return null;
  if (!rawGame || !/^\d+$/.test(rawGame.trim())) return null;
  const seriesId = Number(rawSeries.trim());
  const gameIndex = Number(rawGame.trim());
  if (!Number.isSafeInteger(seriesId) || seriesId <= 0) return null;
  if (!Number.isSafeInteger(gameIndex) || gameIndex < 0) return null;
  let turnId = null;
  const rawTurn = params.get("turn_id");
  if (rawTurn != null && /^\d+$/.test(rawTurn.trim())) {
    const parsed = Number(rawTurn.trim());
    if (Number.isSafeInteger(parsed) && parsed >= 0) turnId = parsed;
  }
  return { seriesId, gameIndex, turnId };
}

export function spectateShareUrl(gameId, origin = globalThis.location?.origin || "") {
  const idNum = Number(gameId);
  if (!Number.isInteger(idNum) || idNum <= 0) return "";
  const base = String(origin || "").replace(/\/+$/, "");
  return `${base}/?spectate=${idNum}`;
}

export function parseSpectateGameIdFromSearch(search = "") {
  const params = new URLSearchParams(String(search || ""));
  const raw = params.get("spectate");
  if (!raw || !/^\d+$/.test(raw.trim())) return null;
  const n = Number(raw.trim());
  return Number.isSafeInteger(n) && n > 0 ? n : null;
}

export function canTogglePublicSpectate(game) {
  if (!game) return { allowed: false, nextValue: false, reason: "Missing game" };
  const isPub = Boolean(game.public_spectate);
  const nextValue = !isPub;
  if (
    nextValue &&
    Number(game.human_count || 0) >= 2 &&
    game.status === "active"
  ) {
    return {
      allowed: false,
      nextValue,
      reason: "Cannot enable public spectating mid-match in a multiplayer game until it finishes.",
    };
  }
  return { allowed: true, nextValue, reason: "" };
}

export function buildOmniscientFocusedGameState(gs, empireId) {
  if (!gs?.spectator_omniscient || !gs?.omniscient) return gs;
  const omni = gs.omniscient;
  const empMap = omni.empires || {};
  const keys = Object.keys(empMap);
  const eidKey =
    empireId != null && (empMap[String(empireId)] || empMap[empireId])
      ? String(empireId)
      : keys[0];
  const emp = eidKey ? empMap[eidKey] || empMap[Number(eidKey)] : null;
  if (!emp) return gs;
  const eid = emp.id;
  const ownedPlanets = (omni.planets || []).filter((p) => p.owner === eid);
  const ownedFleets = (omni.fleets || []).filter((f) => f.owner === eid);
  const designStats =
    omni.design_stats_by_empire?.[String(eid)] ||
    omni.design_stats_by_empire?.[eid] ||
    {};
  const techCosts =
    omni.tech_costs_by_empire?.[String(eid)] ||
    omni.tech_costs_by_empire?.[eid] ||
    {};
  const turnLog =
    omni.turn_logs_by_empire?.[String(eid)] ||
    omni.turn_logs_by_empire?.[eid] ||
    [];
  return {
    ...gs,
    human_empire_id: eid,
    design_stats: designStats,
    tech_costs: techCosts,
    staged_orders: {},
    view: {
      ...gs.view,
      empire: emp,
      owned_planets: ownedPlanets,
      owned_fleets: ownedFleets,
      turn_log: turnLog,
    },
  };
}

const PHONE_QUERY = "(max-width: 860px), (max-width: 960px) and (max-height: 480px)";

/** True when the page shows its phone layout. Keep in step with the @media queries in styles.css. */
export function isPhoneLayout() {
  return typeof window !== "undefined" && Boolean(window.matchMedia?.(PHONE_QUERY).matches);
}

export function chartIconSvg(size = 13) {
  return `<svg width="${size}" height="${size}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true" style="vertical-align:-2px;margin-right:4px;"><path d="M2 13.5h12M4 11V8M8 11V4.5M12 11V6.5"/></svg>`;
}

export function escHtml(str) {
  return String(str ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/** Timeline header note. `branchName` is player-controlled, so it must stay escaped. */
export function timelineViewingNoteHtml(year, branchName) {
  return ` • Viewing Yr ${escHtml(year)} (${escHtml(branchName || "Main")})`;
}

export function armTwoClickConfirm(btn, confirmLabel = "Confirm?", timeoutMs = 3500) {
  if (!btn) return true;
  if (btn.dataset.armed === "1") {
    btn.textContent = btn.dataset.armPrevText ?? btn.textContent;
    btn.title = btn.dataset.armPrevTitle ?? "";
    if (btn.dataset.armHadDanger !== "1") {
      btn.classList.remove("btn-danger");
    }
    delete btn.dataset.armed;
    delete btn.dataset.armPrevText;
    delete btn.dataset.armPrevTitle;
    delete btn.dataset.armHadDanger;
    return true;
  }
  const seq = String((Number(btn.dataset.armSeq) || 0) + 1);
  btn.dataset.armSeq = seq;
  btn.dataset.armed = "1";
  btn.dataset.armPrevText = btn.textContent;
  btn.dataset.armPrevTitle = btn.title || "";
  btn.dataset.armHadDanger = btn.classList.contains("btn-danger") ? "1" : "0";
  btn.textContent = confirmLabel;
  btn.title = "Click again within 3.5s to confirm";
  btn.classList.add("btn-danger");
  setTimeout(() => {
    if (btn.isConnected && btn.dataset.armed === "1" && btn.dataset.armSeq === seq) {
      btn.textContent = btn.dataset.armPrevText ?? btn.textContent;
      btn.title = btn.dataset.armPrevTitle ?? "";
      if (btn.dataset.armHadDanger !== "1") {
        btn.classList.remove("btn-danger");
      }
      delete btn.dataset.armed;
      delete btn.dataset.armPrevText;
      delete btn.dataset.armPrevTitle;
      delete btn.dataset.armHadDanger;
    }
  }, timeoutMs);
  return false;
}

export function buildTimelineNavigation(nodes = [], currentTurnId = null, preferredBranch = null) {
  const ordered = [...(nodes || [])].sort((a, b) => a.id - b.id);
  if (!ordered.length) {
    return {
      current: null,
      activeBranch: "Main",
      branches: [],
      branchPath: [],
      currentIndexInPath: -1,
      latestTurnId: null,
      prevTurnId: null,
      nextTurnId: null,
    };
  }
  const byId = new Map();
  const childrenById = new Map();
  for (const n of ordered) {
    byId.set(n.id, n);
    if (!childrenById.has(n.id)) childrenById.set(n.id, []);
    if (n.parent_id != null) {
      if (!childrenById.has(n.parent_id)) childrenById.set(n.parent_id, []);
      childrenById.get(n.parent_id).push(n);
    }
  }

  const current = (currentTurnId != null ? byId.get(currentTurnId) : null) || ordered[ordered.length - 1];
  const branchGroups = new Map();
  for (const n of ordered) {
    const bName = n.branch_name || "Main";
    if (!branchGroups.has(bName)) branchGroups.set(bName, []);
    branchGroups.get(bName).push(n);
  }

  const branches = [];
  const tipByBranch = new Map();
  for (const [bName, bNodes] of branchGroups.entries()) {
    const first = bNodes[0];
    const last = bNodes[bNodes.length - 1];
    const forkParent = first.parent_id != null ? byId.get(first.parent_id) || null : null;
    tipByBranch.set(bName, last);
    branches.push({
      name: bName,
      minYear: first.year,
      maxYear: last.year,
      forkFromYear: forkParent ? forkParent.year : null,
      forkFromTurnId: forkParent ? forkParent.id : null,
      forkFromBranch: forkParent ? forkParent.branch_name || "Main" : null,
      latestTurnId: last.id,
      turnCount: bNodes.length,
      battleCount: bNodes.filter((n) => (n.battle_count ?? (n.has_battles ? 1 : 0)) > 0).length,
      isCurrent: current.branch_name === bName,
    });
  }

  const activeBranch =
    preferredBranch && tipByBranch.has(preferredBranch)
      ? preferredBranch
      : current.branch_name || branches[0]?.name || "Main";
  const tipNode = tipByBranch.get(activeBranch) || ordered[ordered.length - 1];

  const branchPath = [];
  const seen = new Set();
  let cursor = tipNode;
  while (cursor && !seen.has(cursor.id)) {
    seen.add(cursor.id);
    branchPath.push(cursor);
    cursor = cursor.parent_id != null ? byId.get(cursor.parent_id) || null : null;
  }
  branchPath.reverse();

  const pathSet = new Set(branchPath.map((n) => n.id));
  const currentIndexInPath = branchPath.findIndex((n) => n.id === current.id);
  const prevTurnId = current.parent_id != null && byId.has(current.parent_id) ? current.parent_id : null;
  const kids = childrenById.get(current.id) || [];
  let nextTurnId = null;
  if (kids.length > 0) {
    const preferredChild =
      kids.find((c) => pathSet.has(c.id)) ||
      kids.find((c) => c.branch_name === current.branch_name) ||
      kids[kids.length - 1];
    nextTurnId = preferredChild.id;
  }

  return {
    current,
    activeBranch,
    branches,
    branchPath,
    currentIndexInPath,
    latestTurnId: tipNode?.id ?? current.id,
    prevTurnId,
    nextTurnId,
  };
}

export function computeTimelineSparklineBars(branchPath = [], metric = "kt") {
  const useShips = metric === "ships";
  const raw = (branchPath || []).map((n, index) => {
    const battleCount = Number(n?.battle_count ?? (n?.has_battles ? 1 : 0)) || 0;
    const enemyShips = Number(n?.enemy_ships_lost || 0);
    const friendlyShips = Number(n?.friendly_ships_lost || 0);
    const enemyKt = Number(n?.enemy_kt_lost || 0);
    const friendlyKt = Number(n?.friendly_kt_lost || 0);
    const enemyVal = useShips ? enemyShips : enemyKt;
    const friendlyVal = useShips ? friendlyShips : friendlyKt;
    const starbaseLost = Array.isArray(n?.battles)
      ? n.battles.some((b) => Boolean(b?.friendly_starbase_lost || b?.enemy_starbase_lost))
      : false;
    return {
      index,
      id: n?.id ?? index,
      year: n?.year ?? 0,
      battleCount,
      enemyShips,
      friendlyShips,
      enemyKt,
      friendlyKt,
      enemyVal,
      friendlyVal,
      starbaseLost,
    };
  });

  let maxVal = 0;
  let totalBattleTurns = 0;
  let totalEnemyVal = 0;
  let totalFriendlyVal = 0;
  for (const r of raw) {
    if (r.battleCount > 0) totalBattleTurns++;
    totalEnemyVal += r.enemyVal;
    totalFriendlyVal += r.friendlyVal;
    if (r.enemyVal > maxVal) maxVal = r.enemyVal;
    if (r.friendlyVal > maxVal) maxVal = r.friendlyVal;
  }
  const denom = Math.max(1, maxVal);
  const norm = (val) => (val <= 0 ? 0 : Math.max(0.18, Math.min(1, Math.sqrt(val / denom))));

  return {
    metric: useShips ? "ships" : "kt",
    maxVal,
    totalBattleTurns,
    totalEnemyVal,
    totalFriendlyVal,
    bars: raw.map((r) => ({
      ...r,
      upFrac: norm(r.enemyVal),
      downFrac: norm(r.friendlyVal),
    })),
  };
}

export const SCORE_CHART_METRICS = [
  { key: "fleet_kt", label: "Army (Fleet kT)", unit: "kT" },
  { key: "annual_resources", label: "Economy (Res/yr)", unit: "res/yr" },
  { key: "annual_mining_kt", label: "Mining (kT/yr)", unit: "kT/yr" },
  { key: "score", label: "Score", unit: "pts" },
  { key: "planets", label: "Planets", unit: "worlds" },
  { key: "tech_levels", label: "Tech Levels", unit: "lvls" },
  { key: "total_ships", label: "Total Ships", unit: "ships" },
];

export function extractEmpireScoreMetric(stat, metricKey = "fleet_kt") {
  if (!stat) return 0;
  if (metricKey === "total_ships") {
    return (
      Number(stat.unarmed_ships || 0) +
      Number(stat.escort_ships || 0) +
      Number(stat.capital_ships || 0)
    );
  }
  return Number(stat[metricKey] || 0);
}

export function computeScoreChartSeries(
  points = [],
  empires = [],
  metricKey = "fleet_kt",
  hiddenEmpireIds = new Set()
) {
  const hidden =
    hiddenEmpireIds instanceof Set ? hiddenEmpireIds : new Set(hiddenEmpireIds || []);
  const visibleEmpires = (empires || []).filter((e) => !hidden.has(e.id));
  const nPts = (points || []).length;
  let rawMax = 0;

  const perEmpireRaw = new Map();
  for (const emp of visibleEmpires) {
    perEmpireRaw.set(emp.id, []);
  }

  for (let i = 0; i < nPts; i++) {
    const pt = points[i];
    const byEmp = new Map((pt.empires || []).map((s) => [s.empire_id, s]));
    for (const emp of visibleEmpires) {
      const val = extractEmpireScoreMetric(byEmp.get(emp.id), metricKey);
      if (val > rawMax) rawMax = val;
      perEmpireRaw.get(emp.id).push({
        index: i,
        turnId: pt.turn_id,
        year: pt.year,
        value: val,
      });
    }
  }

  // Round Y ceiling up to a clean 4-tick divisible number
  let yMax = Math.max(4, rawMax);
  if (rawMax > 4) {
    const mag = Math.pow(10, Math.max(0, Math.floor(Math.log10(rawMax)) - 1));
    const step = Math.max(1, Math.ceil(rawMax / 4 / mag) * mag);
    yMax = step * 4;
  }

  const lines = visibleEmpires.map((emp) => {
    const samples = perEmpireRaw.get(emp.id) || [];
    return {
      empire: emp,
      latestValue: samples.length ? samples[samples.length - 1].value : 0,
      peakValue: samples.reduce((m, s) => Math.max(m, s.value), 0),
      coords: samples.map((s, idx) => ({
        ...s,
        xFrac: nPts <= 1 ? 0.5 : idx / (nPts - 1),
        yFrac: yMax > 0 ? Math.max(0, Math.min(1, s.value / yMax)) : 0,
      })),
    };
  });

  return {
    metricKey,
    pointCount: nPts,
    rawMax,
    yMax,
    yTicks: [0, yMax * 0.25, yMax * 0.5, yMax * 0.75, yMax],
    minYear: nPts ? points[0].year : 2400,
    maxYear: nPts ? points[nPts - 1].year : 2400,
    lines,
  };
}

export function zeroCost() {
  return { resources: 0, minerals: { ironium: 0, boranium: 0, germanium: 0 } };
}

export function effectivePlanetQueue(gameState, planet) {
  const staged = gameState?.staged_orders?.planet_queues?.[String(planet.id)];
  return Array.isArray(staged) ? staged : planet.queue || [];
}

export function effectiveFleetWaypoints(gameState, fleet) {
  const staged = gameState?.staged_orders?.fleet_waypoints?.[String(fleet.id)];
  return Array.isArray(staged) ? staged : fleet.waypoints || [];
}

export function effectiveFleetBattlePlan(gameState, fleet) {
  const staged = gameState?.staged_orders?.fleet_battle_plans?.[String(fleet.id)];
  return staged || fleet.battle_plan;
}

export function effectiveFleetRepeatOrders(gameState, fleet) {
  const map = gameState?.staged_orders?.fleet_repeat_orders;
  if (map && Object.prototype.hasOwnProperty.call(map, String(fleet.id))) {
    return Boolean(map[String(fleet.id)]);
  }
  return Boolean(fleet.repeat_orders);
}

export function effectivePlanetRoute(gameState, planet) {
  const map = gameState?.staged_orders?.planet_routes;
  if (map && Object.prototype.hasOwnProperty.call(map, String(planet.id))) {
    return map[String(planet.id)];
  }
  return planet.route_target ?? null;
}

export function effectivePlanetPacketOrder(gameState, planet) {
  const map = gameState?.staged_orders?.planet_packet_orders;
  if (map && Object.prototype.hasOwnProperty.call(map, String(planet.id))) {
    return map[String(planet.id)];
  }
  return [planet.packet_dest ?? null, planet.packet_warp ?? 0];
}

export function estimatePacketLaunchTurns(dist, warp) {
  const w = Math.max(0, Number(warp) || 0);
  if (w <= 0) return 0;
  const d = Math.max(0, Number(dist) || 0);
  const fullYr = w * w;
  const launchHalf = fullYr * 0.5;
  if (d <= launchHalf + 0.5) return 1;
  return 1 + Math.ceil((d - launchHalf - 0.5) / fullYr);
}

export function effectiveNextResearch(gameState) {
  return (
    gameState?.staged_orders?.next_research ||
    gameState?.view?.empire?.next_research ||
    "SameField"
  );
}

export function fleetMaxWarp(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  let minWarp = 99;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did] && statsMap[did].warp_speed > 0) {
      minWarp = Math.min(minWarp, statsMap[did].warp_speed);
    }
  }
  return minWarp === 99 ? 5 : minWarp;
}

export function fleetCargoCapacity(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  let cap = 0;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      cap += (statsMap[did].cargo_capacity || 0) * count;
    }
  }
  return cap;
}

export function fleetUsedCargo(fleet) {
  const mins = fleet?.cargo_minerals || {};
  return (
    (mins.ironium || 0) +
    (mins.boranium || 0) +
    (mins.germanium || 0) +
    Math.ceil((fleet?.cargo_colonists || 0) / 100)
  );
}

export function fleetFuelCapacity(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  let cap = 0;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      cap += (statsMap[did].fuel_capacity || 0) * count;
    }
  }
  return cap;
}

export function fleetFreeWarp(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  let minFree = 99;
  let seen = false;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      seen = true;
      minFree = Math.min(minFree, statsMap[did].free_warp ?? 1);
    }
  }
  return seen ? Math.max(1, minFree) : 1;
}

export function isPlanetIdle(gameState, planet) {
  const q = effectivePlanetQueue(gameState, planet);
  return !q.some((item) => (item?.count || 0) > 0);
}

export function isFleetIdle(gameState, fl) {
  const wps = effectiveFleetWaypoints(gameState, fl);
  if (!wps.length) return true;
  return wps.every(
    (wp) =>
      Math.hypot(wp.x - fl.x, wp.y - fl.y) < 0.5 &&
      (wp.task === "None" || wp.task == null) &&
      wp.target_fleet_id == null
  );
}

export function isPatrolWaypoint(wp) {
  return Boolean(wp?.task && typeof wp.task === "object" && "Patrol" in wp.task);
}

export function isFleetGuarding(gameState, fl) {
  const wps = effectiveFleetWaypoints(gameState, fl);
  if (!wps.length) return false;
  const wp0 = wps[0];
  return (
    wp0?.task === "Hold" &&
    wp0?.target_fleet_id == null &&
    Math.hypot((wp0.x ?? fl.x) - fl.x, (wp0.y ?? fl.y) - fl.y) < 0.5
  );
}

export function buildHoldWaypoint(gameState, fl) {
  const orbitPlanet =
    (gameState?.view?.planet_reports || []).find(
      (p) => Math.hypot(p.x - fl.x, p.y - fl.y) < 0.5
    ) || null;
  const warp = Math.max(1, Math.min(10, fleetMaxWarp(gameState, fl) || 5));
  return {
    x: orbitPlanet ? orbitPlanet.x : fl.x,
    y: orbitPlanet ? orbitPlanet.y : fl.y,
    planet_id: orbitPlanet ? orbitPlanet.id : null,
    target_fleet_id: null,
    warp,
    task: "Hold",
  };
}

export function toggleFleetHoldWaypoints(gameState, fl, forceState = null) {
  const curGuarding = isFleetGuarding(gameState, fl);
  const wantGuard = forceState === null ? !curGuarding : Boolean(forceState);
  if (wantGuard) {
    return curGuarding ? effectiveFleetWaypoints(gameState, fl) : [buildHoldWaypoint(gameState, fl)];
  }
  return curGuarding
    ? effectiveFleetWaypoints(gameState, fl).slice(1)
    : effectiveFleetWaypoints(gameState, fl);
}

export function describeFleetMapStatus(gameState, fl) {
  if (isFleetIdle(gameState, fl)) {
    return { kind: "idle", label: "Idle — no orders" };
  }
  if (isFleetGuarding(gameState, fl)) {
    return { kind: "guard", label: "On Guard / Hold" };
  }
  const view = gameState?.view;
  const wps = effectiveFleetWaypoints(gameState, fl);
  const wpActive =
    wps.find(
      (w) =>
        Math.hypot(w.x - fl.x, w.y - fl.y) >= 0.5 ||
        (w.task && w.task !== "None") ||
        w.target_fleet_id != null
    ) || wps[0];
  if (!wpActive) {
    return { kind: "idle", label: "Idle — no orders" };
  }
  const reports = view?.planet_reports || [];
  const resolveDestName = (planetId, x, y) => {
    const pr = planetId != null ? reports.find((p) => p.id === planetId) : null;
    return pr ? pr.name : `(${Math.round(x)}, ${Math.round(y)})`;
  };
  if (wpActive.target_fleet_id != null) {
    const tid = wpActive.target_fleet_id;
    const isOwn = (view?.owned_fleets || []).some((f) => f.id === tid);
    if (isOwn) return { kind: "moving", label: `Rendezvous #${tid}` };
    const scanned = (view?.scanned_fleets || []).find((f) => f.id === tid);
    if (scanned && isTeammate(gameState, scanned.owner)) {
      return { kind: "moving", label: `Escort Ally #${tid}` };
    }
    return { kind: "moving", label: `Intercept #${tid}` };
  }
  if (wpActive.task && typeof wpActive.task === "object" && "Stargate" in wpActive.task) {
    const destId = wpActive.task.Stargate?.dest_planet_id ?? wpActive.planet_id;
    const dest = resolveDestName(destId, wpActive.x, wpActive.y);
    return { kind: "moving", label: `Stargate → ${dest}` };
  }
  if (wpActive.task && typeof wpActive.task === "object" && "InterceptTrader" in wpActive.task) {
    return { kind: "moving", label: "Intercept Mystery Trader" };
  }
  if (Math.hypot(wpActive.x - fl.x, wpActive.y - fl.y) >= 0.5) {
    const dest = resolveDestName(wpActive.planet_id, wpActive.x, wpActive.y);
    const warp = Math.max(1, wpActive.warp || 5);
    const suffix = wpActive.task === "Hold" ? " → Hold" : wpActive.task === "Wormhole" ? " → Wormhole" : "";
    return { kind: "moving", label: `Moving → ${dest} (W${warp})${suffix}` };
  }
  const t = wpActive.task;
  if (t && typeof t === "object") {
    if ("Patrol" in t) {
      return { kind: "task", label: `Patrol (${Math.round(Number(t.Patrol?.radius) || 100)} ly)` };
    }
    if ("LayMines" in t) {
      return { kind: "task", label: `Laying Mines (${t.LayMines?.pct ?? 100}%)` };
    }
    if ("Transport" in t || "LoadMinerals" in t || "CargoTransfer" in t) {
      return { kind: "task", label: "Cargo Transfer" };
    }
  }
  if (t === "Wormhole") return { kind: "moving", label: "Entering Wormhole" };
  if (t === "RemoteMine") return { kind: "task", label: "Remote Mining" };
  if (t === "Colonize") return { kind: "task", label: "Colonizing" };
  if (t === "Bombard") return { kind: "task", label: "Bombarding" };
  if (t === "Scrap") return { kind: "task", label: "Scrapping" };
  if (t === "StealCargo") return { kind: "task", label: "Stealing Cargo" };
  if (t === "UnloadAll") return { kind: "task", label: "Cargo Transfer" };
  if (t === "Route") return { kind: "task", label: "Auto-Routing" };
  return { kind: "task", label: "Orders Active" };
}

/**
 * Inserts a plotted fleet waypoint cleanly: manual Intercept/Rendezvous orders
 * (`target_fleet_id != null`) are placed just ahead of the first standing Patrol
 * waypoint so the fleet returns to patrol duty after the intercept completes.
 */
export function insertWaypointInOrder(curWps = [], newWp, fleetPos = null) {
  const isDummyHold =
    fleetPos != null &&
    curWps.length === 1 &&
    curWps[0]?.target_fleet_id == null &&
    (curWps[0]?.task === "None" || curWps[0]?.task === "Hold" || curWps[0]?.task == null) &&
    Math.hypot(Number(curWps[0].x) - Number(fleetPos.x), Number(curWps[0].y) - Number(fleetPos.y)) < 0.5;
  const baseWps = isDummyHold ? [] : curWps;
  if (newWp?.target_fleet_id != null) {
    const firstPatrolIdx = baseWps.findIndex(isPatrolWaypoint);
    if (firstPatrolIdx !== -1) {
      return [...baseWps.slice(0, firstPatrolIdx), newWp, ...baseWps.slice(firstPatrolIdx)];
    }
  }
  return [...baseWps, newWp];
}

export function moveWaypoint(wps = [], fromIdx, toIdx) {
  if (
    fromIdx < 0 ||
    fromIdx >= wps.length ||
    toIdx < 0 ||
    toIdx >= wps.length ||
    fromIdx === toIdx
  ) {
    return [...wps];
  }
  const next = [...wps];
  [next[fromIdx], next[toIdx]] = [next[toIdx], next[fromIdx]];
  return next;
}

export function resolveWaypointTarget(gameState, wp) {
  const tid = wp?.target_fleet_id;
  if (tid != null) {
    const view = gameState?.view;
    const own = (view?.owned_fleets || []).find((f) => f.id === tid);
    if (own) return { x: own.x, y: own.y, fleet: own, isOwned: true };
    const enemy = (view?.scanned_fleets || []).find((f) => f.id === tid);
    if (enemy) return { x: enemy.x, y: enemy.y, fleet: enemy, isOwned: false };
  }
  return { x: Number(wp?.x || 0), y: Number(wp?.y || 0), fleet: null, isOwned: false };
}

export function isOrderWarningLog(entry) {
  return entry?.category === "Warning";
}

export function isInvasionSuccessLog(entry) {
  return entry?.category === "Success";
}

/**
 * Resolve a structured turn log entry to an actionable navigation target.
 * Returns null if the entry has no target.
 */
export function formatGravTick(tick) {
  const t = Math.max(0, Math.min(100, Number(tick ?? 50)));
  // Smooth Stars!-style 0.12g..8.00g exponential scale with 50 == 1.00g
  const g = Math.pow(2, (t - 50) / 16.2);
  return `${g.toFixed(2)}g`;
}

export function formatTempTick(tick) {
  const t = Math.max(0, Math.min(100, Number(tick ?? 50)));
  return `${Math.round((t - 50) * 4)}°C`;
}

export function formatRadTick(tick) {
  const t = Math.max(0, Math.min(100, Number(tick ?? 50)));
  return `${Math.round(t)}mR`;
}

export function formatEnvSummary(env) {
  if (!env) return "";
  return `${formatGravTick(env.grav)} • ${formatTempTick(env.temp)} • ${formatRadTick(env.rad)}`;
}

export function resolveLogEntryTarget(gameState, entry) {
  const tgt = entry?.target;
  if (!tgt) return null;

  if (tgt === "Tech") {
    return { kind: "tech", label: "Tech Tree" };
  }
  if (typeof tgt === "object" && tgt.Fleet != null) {
    const fid = Number(tgt.Fleet);
    const fleet = (gameState?.view?.owned_fleets || []).find((f) => Number(f.id) === fid);
    if (fleet) {
      return { kind: "fleet", fleetId: fleet.id, x: fleet.x, y: fleet.y, label: fleet.name };
    }
    return null;
  }
  if (typeof tgt === "object" && tgt.Planet != null) {
    const pid = Number(tgt.Planet);
    const planets = gameState?.view?.planet_reports || gameState?.view?.owned_planets || [];
    const planet = planets.find((p) => Number(p.id) === pid);
    if (planet) {
      return { kind: "planet", planetId: planet.id, x: planet.x, y: planet.y, label: planet.name };
    }
    return null;
  }
  if (typeof tgt === "object" && tgt.Coords) {
    const x = Number(tgt.Coords.x);
    const y = Number(tgt.Coords.y);
    if (Number.isFinite(x) && Number.isFinite(y)) {
      return { kind: "coords", x, y, label: `(${Math.round(x)}, ${Math.round(y)})` };
    }
  }
  return null;
}

export function starbaseUpgradeCost(gameState, oldDesignId, newDesignId) {
  if (newDesignId == null) return null;
  const statsMap = gameState?.design_stats || {};
  const newStats = statsMap[String(newDesignId)];
  if (!newStats?.cost) return null;
  if (oldDesignId == null) return newStats.cost;
  if (Number(oldDesignId) === Number(newDesignId)) return zeroCost();
  const oldRow = gameState?.starbase_upgrade_costs?.[String(oldDesignId)];
  if (oldRow && oldRow[String(newDesignId)]) {
    return oldRow[String(newDesignId)];
  }
  return newStats.cost;
}

export function colonyGrossRes(planet, empire, report = null) {
  if (!planet) return 0;
  const race = empire?.race;
  const tech = empire?.tech;
  const cpr = Math.max(100, race?.colonists_per_res ?? 1000);
  const pop = Number(planet.population || 0);
  if (pop <= 0) return 0;
  const isAr = race?.prt === "Ar" && Boolean(planet.is_orbital_colony);
  if (isAr) {
    const habEff = Math.max(25, Number(report?.hab_now ?? planet.hab_now ?? 100));
    const maxPop = Number(report?.max_pop ?? planet.max_pop ?? 0);
    const prodPop =
      maxPop > 0 && pop > maxPop
        ? Math.min(maxPop * 2, maxPop + Math.floor((pop - maxPop) / 2))
        : pop;
    const energy = Math.max(1, tech?.energy ?? 1);
    return Math.max(1, Math.ceil((habEff / 10) * Math.sqrt((prodPop * energy) / cpr)));
  }
  const facOp = race?.factory_operable ?? 10;
  const facOut = race?.factory_output ?? 10;
  const maxFacOps = Math.max(1, Math.floor((pop * facOp) / 10_000));
  const opFac = Math.min(planet.factories || 0, maxFacOps);
  const popRes = Math.max(1, Math.floor(pop / cpr));
  const facRes = Math.floor((opFac * facOut) / 10);
  return popRes + facRes;
}

export function fleetMiningRate(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  let rate = 0;
  for (const [did, count] of Object.entries(fleet?.ships || {})) {
    if (count > 0 && statsMap[did]) {
      rate += (statsMap[did].mining_rate || 0) * count;
    }
  }
  return rate;
}

export function planetMiningRate(gameState, planet) {
  const zero = {
    ironium: 0,
    boranium: 0,
    germanium: 0,
    total: 0,
    surface: { ironium: 0, boranium: 0, germanium: 0, total: 0 },
    remote: { ironium: 0, boranium: 0, germanium: 0, total: 0, fleetCount: 0, rawRate: 0 },
  };
  if (!planet) return zero;
  const conc = planet.concentrations || planet.intel?.concentrations;
  if (!conc) return zero;

  const view = gameState?.view;
  const race = view?.empire?.race;
  const humanId = gameState?.human_empire_id ?? view?.empire?.id ?? 1;
  const isPlanetReport = !("mines" in planet) && "intel" in planet;
  const planetOwner = isPlanetReport ? (planet.intel?.owner ?? null) : (planet.owner ?? humanId);
  const isOwnedByHuman = !isPlanetReport && planetOwner === humanId;
  const isArEmpire = race?.prt === "Ar";
  const isArOrbital = isArEmpire && Boolean(planet.is_orbital_colony);
  const isHw = Boolean(planet.is_homeworld);
  const effConc = (c) => (isHw ? Math.max(30, c || 0) : (c || 0));

  let si = 0;
  let sb = 0;
  let sg = 0;
  if (isOwnedByHuman && isArOrbital) {
    const innateMines = Math.floor(Math.sqrt((planet.population || 0) / 100));
    si = Math.floor((innateMines * 10 * effConc(conc.ironium)) / 1000);
    sb = Math.floor((innateMines * 10 * effConc(conc.boranium)) / 1000);
    sg = Math.floor((innateMines * 10 * effConc(conc.germanium)) / 1000);
  } else if (isOwnedByHuman) {
    const maxMineOps = Math.max(
      1,
      Math.floor(((planet.population || 0) * (race?.mine_operable ?? 10)) / 10_000)
    );
    const opMines = Math.min(planet.mines || 0, maxMineOps);
    const mineOut = race?.mine_output ?? 10;
    si = Math.floor((opMines * mineOut * effConc(conc.ironium)) / 1000);
    sb = Math.floor((opMines * mineOut * effConc(conc.boranium)) / 1000);
    sg = Math.floor((opMines * mineOut * effConc(conc.germanium)) / 1000);
  }

  let ri = 0;
  let rb = 0;
  let rg = 0;
  let remoteFleets = 0;
  let remoteRawRate = 0;
  const remoteAllowed = planetOwner == null || (isArEmpire && planetOwner === humanId);
  if (
    remoteAllowed &&
    Array.isArray(view?.owned_fleets) &&
    Number.isFinite(planet.x) &&
    Number.isFinite(planet.y)
  ) {
    const pKey = `${Math.round(planet.x * 2)},${Math.round(planet.y * 2)}`;
    for (const fl of view.owned_fleets) {
      if (!Number.isFinite(fl?.x) || !Number.isFinite(fl?.y)) continue;
      const rate = fleetMiningRate(gameState, fl);
      if (rate <= 0) continue;
      let fx = fl.x;
      let fy = fl.y;
      const list = [...effectiveFleetWaypoints(gameState, fl)];
      const repeat = effectiveFleetRepeatOrders(gameState, fl);
      const maxWps = list.length;
      let rotations = 0;
      while (list.length > 0) {
        const wp = list[0];
        if (!Number.isFinite(wp?.x) || !Number.isFinite(wp?.y)) {
          list.shift();
          continue;
        }
        const dist = Math.hypot(wp.x - fx, wp.y - fy);
        if (dist < 0.5) {
          fx = wp.x;
          fy = wp.y;
          const nextIsPatrol =
            list[1]?.task && typeof list[1].task === "object" && "Patrol" in list[1].task;
          if (wp.task === "None" && wp.planet_id == null && nextIsPatrol) {
            list.shift();
            rotations++;
            continue;
          }
          if ((wp.task === "None" || wp.task == null) && list.length > 1 && rotations < maxWps) {
            const done = list.shift();
            if (repeat) list.push(done);
            rotations++;
            continue;
          }
        }
        break;
      }
      const activeWp = list[0];
      if (
        activeWp &&
        activeWp.task === "RemoteMine" &&
        Math.abs(fx - activeWp.x) <= 0.5 &&
        Math.abs(fy - activeWp.y) <= 0.5 &&
        `${Math.round(fx * 2)},${Math.round(fy * 2)}` === pKey
      ) {
        remoteFleets++;
        remoteRawRate += rate;
      }
    }
    if (remoteRawRate > 0) {
      const extOne = (c) => {
        const ec = effConc(c);
        return ec === 0 ? 0 : Math.floor((remoteRawRate * ec) / 100);
      };
      ri = extOne(conc.ironium);
      rb = extOne(conc.boranium);
      rg = extOne(conc.germanium);
    }
  }

  const surfaceTotal = si + sb + sg;
  const remoteTotal = ri + rb + rg;
  const ironium = si + ri;
  const boranium = sb + rb;
  const germanium = sg + rg;
  return {
    ironium,
    boranium,
    germanium,
    total: ironium + boranium + germanium,
    surface: { ironium: si, boranium: sb, germanium: sg, total: surfaceTotal },
    remote: {
      ironium: ri,
      boranium: rb,
      germanium: rg,
      total: remoteTotal,
      fleetCount: remoteFleets,
      rawRate: remoteRawRate,
    },
  };
}

export function raceQueueUnitCost(kind, catalog, empire) {
  const race = empire?.race;
  const parsed = parseQueueKind(kind);
  const t = parsed.type;
  if (t === "Mine" || t === "AutoMine") {
    return {
      resources: race?.mine_cost ?? catalog?.mine_cost?.resources ?? 5,
      minerals: { ironium: 0, boranium: 0, germanium: 0 },
    };
  }
  if (t === "Factory" || t === "AutoFactory") {
    const germ = race?.factory_less_germ ? 3 : 4;
    return {
      resources: race?.factory_cost ?? catalog?.factory_cost?.resources ?? 10,
      minerals: { ironium: 0, boranium: 0, germanium: germ },
    };
  }
  if (t === "Defense" || t === "AutoDefense") {
    if (race?.prt === "Is") {
      return { resources: 9, minerals: { ironium: 3, boranium: 3, germanium: 3 } };
    }
    return catalog?.defense_cost || { resources: 15, minerals: { ironium: 5, boranium: 5, germanium: 5 } };
  }
  if (t === "Scanner") {
    return catalog?.planet_scanner_cost || { resources: 50, minerals: { ironium: 10, boranium: 10, germanium: 70 } };
  }
  if (t === "Terraform" || t === "AutoTerraform") {
    const hasTt = Array.isArray(race?.lrts) && race.lrts.includes("Tt");
    return hasTt
      ? { resources: 70, minerals: { ironium: 0, boranium: 0, germanium: 0 } }
      : catalog?.terraform_cost || { resources: 100, minerals: { ironium: 0, boranium: 0, germanium: 0 } };
  }
  if (t === "MineralAlchemy") {
    const hasMa = Array.isArray(race?.lrts) && race.lrts.includes("Ma");
    return hasMa
      ? { resources: 25, minerals: { ironium: 0, boranium: 0, germanium: 0 } }
      : catalog?.alchemy_cost || { resources: 100, minerals: { ironium: 0, boranium: 0, germanium: 0 } };
  }
  if (t.startsWith("Packet") || t.startsWith("AutoPacket")) {
    const pktKey = t.startsWith("AutoPacket") ? t.slice(4) : t;
    const isPp = race?.prt === "Pp";
    if (pktKey === "PacketIronium") return { resources: 10, minerals: { ironium: isPp ? 100 : 110, boranium: 0, germanium: 0 } };
    if (pktKey === "PacketBoranium") return { resources: 10, minerals: { ironium: 0, boranium: isPp ? 100 : 110, germanium: 0 } };
    if (pktKey === "PacketGermanium") return { resources: 10, minerals: { ironium: 0, boranium: 0, germanium: isPp ? 100 : 110 } };
    if (pktKey === "PacketMixed") {
      const m = isPp ? 40 : 44;
      return { resources: 10, minerals: { ironium: m, boranium: m, germanium: m } };
    }
  }
  return null;
}

export function estimatedResearchRpYr(gameState) {
  const view = gameState?.view;
  if (!view?.owned_planets) return 0;
  const rawPct =
    gameState?.staged_orders?.research_pct ?? view.empire?.research_pct ?? 0;
  const resPct = Math.min(100, Math.max(0, Number(rawPct) || 0));
  const race = view.empire?.race;
  const reportsById = new Map((view.planet_reports || []).map((pr) => [pr.id, pr]));
  const statsMap = gameState?.design_stats || {};
  let total = 0;
  for (const p of view.owned_planets) {
    const rep = reportsById.get(p.id);
    const gross = colonyGrossRes(p, view.empire, rep);
    const cut = Math.floor((gross * resPct) / 100);
    const isAr = race?.prt === "Ar" && p.is_orbital_colony;
    const maxAutoM = Math.max(10, Math.floor((p.population * (race?.mine_operable ?? 10)) / 10_000));
    const maxAutoF = Math.max(10, Math.floor((p.population * (race?.factory_operable ?? 10)) / 10_000));
    const drvW = p.starbase ? statsMap[String(p.starbase)]?.driver_warp || 0 : 0;
    const [pktDest] = effectivePlanetPacketOrder(gameState, p);
    const hasWork = effectivePlanetQueue(gameState, p).some((item) => {
      if (!item || item.count <= 0) return false;
      if (item.kind === "AutoMine") return !isAr && (p.mines || 0) < maxAutoM;
      if (item.kind === "AutoFactory") return !isAr && (p.factories || 0) < maxAutoF;
      if (item.kind === "AutoDefense") return !isAr && (p.defenses || 0) < 100;
      if (item.kind === "AutoTerraform") {
        return rep?.hab_after_terraform != null && rep?.hab_now != null
          ? rep.hab_after_terraform > rep.hab_now
          : true;
      }
      if (typeof item.kind === "string" && item.kind.startsWith("AutoPacket")) {
        if (drvW <= 0 || pktDest == null) return false;
        const c = raceQueueUnitCost(item.kind, null, view.empire);
        if (!c) return false;
        const s = p.surface || {};
        return (
          (s.ironium || 0) >= (c.minerals?.ironium || 0) &&
          (s.boranium || 0) >= (c.minerals?.boranium || 0) &&
          (s.germanium || 0) >= (c.minerals?.germanium || 0)
        );
      }
      return true;
    });
    total += hasWork ? cut : gross;
  }
  return total;
}

export function cloakPctFromPoints(pts) {
  if (!pts || pts <= 0) return 0;
  if (pts <= 100) return pts / 2;
  if (pts <= 300) return 50 + (pts - 100) / 8;
  if (pts <= 612) return 75 + (pts - 300) / 24;
  if (pts <= 1124) return 88 + (pts - 612) / 64;
  return Math.min(98, 96 + (pts - 1124) / 128);
}

export function fleetCloakPct(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  const isSs = gameState?.view?.empire?.race?.prt === "Ss";
  let weightedPts = 0;
  let hullMass = 0;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      const m = statsMap[did].mass || 0;
      hullMass += m * count;
      weightedPts += (statsMap[did].cloak_pts || 0) * m * count;
    }
  }
  const cargoMass = isSs ? 0 : fleetUsedCargo(fleet);
  const totalMass = hullMass + cargoMass;
  if (totalMass <= 0 || weightedPts <= 0) return 0;
  return Math.round(cloakPctFromPoints(weightedPts / totalMass));
}

export function fleetTotalMass(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  let hullMass = 0;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      hullMass += (statsMap[did].mass || 0) * count;
    }
  }
  return hullMass + fleetUsedCargo(fleet);
}

export function estimateLegFuel(gameState, fleet, dist, warp, carriedCargoKt = null) {
  if (!fleet || !dist || dist <= 0 || !warp || warp <= 0) return 0;
  const statsMap = gameState?.design_stats || {};
  const lrts = gameState?.view?.empire?.race?.lrts;
  const hasIfe = Array.isArray(lrts) && lrts.includes("Ife");
  const wIdx = Math.max(0, Math.min(9, Math.round(warp) - 1));
  let totalCargoCap = 0;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      totalCargoCap += (statsMap[did].cargo_capacity || 0) * count;
    }
  }
  const cargo =
    carriedCargoKt != null ? Math.max(0, Number(carriedCargoKt) || 0) : fleetUsedCargo(fleet);
  let totalFuel = 0;
  for (const [did, count] of Object.entries(fleet.ships || {})) {
    if (count > 0 && statsMap[did]) {
      const st = statsMap[did];
      const eff = st.fuel_eff?.[wIdx] ?? 100;
      const stackCap = (st.cargo_capacity || 0) * count;
      const cargoShare =
        totalCargoCap > 0 && stackCap > 0
          ? Math.round((cargo * stackCap) / totalCargoCap)
          : 0;
      const stackMass = (st.mass || 0) * count + cargoShare;
      totalFuel += Math.ceil((stackMass * eff * dist) / 20000);
    }
  }
  if (hasIfe) {
    totalFuel = Math.floor((totalFuel * 85 + 50) / 100);
  }
  return totalFuel;
}

export function planetScannerRanges(tech, race = null) {
  const elec = tech?.electronics ?? tech?.Electronics ?? 0;
  const energy = tech?.energy ?? tech?.Energy ?? 0;
  const bio = tech?.biotechnology ?? tech?.Biotechnology ?? 0;
  const isSsNonNas =
    race?.prt === "Ss" && !(Array.isArray(race?.lrts) && race.lrts.includes("Nas"));
  if (isSsNonNas && elec >= 23 && energy >= 7 && bio >= 9) return { normal: 620, pen: 310 };
  if (elec >= 16 && energy >= 5 && bio >= 7) return { normal: 500, pen: 250 };
  if (elec >= 13 && energy >= 4 && bio >= 6) return { normal: 400, pen: 200 };
  if (elec >= 10 && energy >= 3 && bio >= 3) return { normal: 320, pen: 160 };
  if (elec >= 8) return { normal: 280, pen: 0 };
  if (elec >= 6) return { normal: 220, pen: 0 };
  if (elec >= 3) return { normal: 150, pen: 0 };
  if (elec >= 1) return { normal: 90, pen: 0 };
  return { normal: 50, pen: 0 };
}

export function planetScannerCombinedRanges(gameState, planet) {
  const emp = gameState?.view?.empire;
  const tech = emp?.tech;
  const isNas = Array.isArray(emp?.race?.lrts) && emp.race.lrts.includes("Nas");
  const statsMap = gameState?.design_stats || {};
  let norm4 = 0;
  let pen4 = 0;
  if (planet?.has_scanner) {
    const base = planetScannerRanges(tech, emp?.race);
    const pNorm = isNas ? base.normal * 2 : base.normal;
    const pPen = isNas ? 0 : base.pen;
    if (pNorm > 0) norm4 += Math.pow(pNorm, 4);
    if (pPen > 0) pen4 += Math.pow(pPen, 4);
  }
  if (planet?.starbase && statsMap[String(planet.starbase)]) {
    const st = statsMap[String(planet.starbase)];
    const sbNorm = isNas ? (st.scanner_range || 0) * 2 : (st.scanner_range || 0);
    if (sbNorm > 0) norm4 += Math.pow(sbNorm, 4);
    if (st.pen_scanner_range > 0) pen4 += Math.pow(st.pen_scanner_range, 4);
  }
  if (emp?.race?.prt === "Ar" && planet?.is_orbital_colony && planet?.starbase && (planet?.population || 0) > 0) {
    const baseArNorm = Math.floor(Math.sqrt((planet.population || 0) / 10));
    const arNorm = isNas ? Math.floor((baseArNorm * 1412) / 1000) : baseArNorm;
    const sbDesign = (emp.designs || []).find((d) => d.id === planet.starbase);
    const arPen =
      !isNas && sbDesign && (sbDesign.hull === "UltraStation" || sbDesign.hull === "DeathStar")
        ? Math.floor(baseArNorm / 2)
        : 0;
    if (arNorm > 0) norm4 += Math.pow(arNorm, 4);
    if (arPen > 0) pen4 += Math.pow(arPen, 4);
  }
  return {
    normal: norm4 > 0 ? Math.pow(norm4, 0.25) : 0,
    pen: pen4 > 0 ? Math.pow(pen4, 0.25) : 0,
  };
}

export function fleetScannerCombinedRanges(gameState, fleet) {
  const emp = gameState?.view?.empire;
  const isNas = Array.isArray(emp?.race?.lrts) && emp.race.lrts.includes("Nas");
  const statsMap = gameState?.design_stats || {};
  let normal = 0;
  let pen = 0;
  // A fleet scans as well as its best scanning design. More ships of a kind add nothing.
  for (const [did, count] of Object.entries(fleet?.ships || {})) {
    if (count > 0 && statsMap[did]) {
      const st = statsMap[did];
      normal = Math.max(normal, (st.scanner_range || 0) * (isNas ? 2 : 1));
      pen = Math.max(pen, st.pen_scanner_range || 0);
    }
  }
  return { normal, pen };
}

export function defenseCoveragePct(defenses, race = null, tech = null) {
  if (!defenses || defenses <= 0) return 0;
  const energy = tech?.energy ?? 5;
  let step = 0.0199;
  if (race?.prt === "Wm") step = 0.0099;
  else if (energy >= 23) step = 0.0379;
  else if (energy >= 16) step = 0.0299;
  else if (energy >= 10) step = 0.0239;
  else if (energy >= 5) step = 0.0199;
  else step = 0.0099;
  return Math.min(98, Math.round((1 - Math.pow(1 - step, Math.min(100, defenses))) * 100));
}

export function parseQueueKind(kind) {
  if (kind === "Mine") return { type: "Mine", label: "Manual Mine" };
  if (kind === "Factory") return { type: "Factory", label: "Manual Factory" };
  if (kind === "Defense") return { type: "Defense", label: "Planetary Defense" };
  if (kind === "Scanner") return { type: "Scanner", label: "Planetary Scanner" };
  if (kind === "Terraform") return { type: "Terraform", label: "Terraform +1%" };
  if (kind === "MineralAlchemy") return { type: "MineralAlchemy", label: "Mineral Alchemy" };
  if (kind === "AutoMine") return { type: "AutoMine", label: "Auto Mine", isAuto: true };
  if (kind === "AutoFactory") return { type: "AutoFactory", label: "Auto Factory", isAuto: true };
  if (kind === "AutoDefense") return { type: "AutoDefense", label: "Auto Defense", isAuto: true };
  if (kind === "AutoTerraform") return { type: "AutoTerraform", label: "Auto Terraform", isAuto: true };
  if (kind === "PacketIronium") return { type: "PacketIronium", label: "Packet: 100kT Ironium", isPacket: true };
  if (kind === "PacketBoranium") return { type: "PacketBoranium", label: "Packet: 100kT Boranium", isPacket: true };
  if (kind === "PacketGermanium") return { type: "PacketGermanium", label: "Packet: 100kT Germanium", isPacket: true };
  if (kind === "PacketMixed") return { type: "PacketMixed", label: "Packet: 120kT Mixed (40/40/40)", isPacket: true };
  if (kind === "AutoPacketIronium") return { type: "AutoPacketIronium", label: "Auto Packet: 100kT Ironium", isAuto: true, isPacket: true };
  if (kind === "AutoPacketBoranium") return { type: "AutoPacketBoranium", label: "Auto Packet: 100kT Boranium", isAuto: true, isPacket: true };
  if (kind === "AutoPacketGermanium") return { type: "AutoPacketGermanium", label: "Auto Packet: 100kT Germanium", isAuto: true, isPacket: true };
  if (kind === "AutoPacketMixed") return { type: "AutoPacketMixed", label: "Auto Packet: 120kT Mixed (40/40/40)", isAuto: true, isPacket: true };
  if (kind && typeof kind === "object" && "Ship" in kind) {
    return { type: "Ship", designId: kind.Ship };
  }
  if (kind && typeof kind === "object" && "Starbase" in kind) {
    return { type: "Starbase", designId: kind.Starbase };
  }
  return { type: "Unknown", label: "Unknown" };
}

const ALLOWED_SIMPLE_QUEUE_KINDS = new Set([
  "Mine",
  "Factory",
  "Defense",
  "Scanner",
  "Terraform",
  "MineralAlchemy",
  "AutoMine",
  "AutoFactory",
  "AutoDefense",
  "AutoTerraform",
  "PacketIronium",
  "PacketBoranium",
  "PacketGermanium",
  "PacketMixed",
  "AutoPacketIronium",
  "AutoPacketBoranium",
  "AutoPacketGermanium",
  "AutoPacketMixed",
]);

export function sanitizeQueueTemplate(template, validDesignIds, isAr, hasScanner) {
  if (!Array.isArray(template)) return [];
  const designSet = validDesignIds instanceof Set ? validDesignIds : new Set(validDesignIds || []);
  const manual = [];
  const auto = [];
  for (const item of template) {
    const rawCnt = Number(item?.count);
    if (!Number.isFinite(rawCnt) || rawCnt <= 0) continue;
    const clampedCnt = Math.max(1, Math.min(999, Math.floor(rawCnt)));
    const k = item.kind;
    let isSingleton = false;
    let isAuto = false;
    if (typeof k === "string") {
      if (!ALLOWED_SIMPLE_QUEUE_KINDS.has(k)) continue;
      if (isAr && ["Mine", "Factory", "Defense", "Scanner", "AutoMine", "AutoFactory", "AutoDefense"].includes(k)) {
        continue;
      }
      if (k === "Scanner" && hasScanner) continue;
      isSingleton = k === "Scanner";
      isAuto = k.startsWith("Auto");
    } else if (k && typeof k === "object") {
      const hasShip = Object.prototype.hasOwnProperty.call(k, "Ship");
      const hasSb = Object.prototype.hasOwnProperty.call(k, "Starbase");
      if (hasShip === hasSb) continue;
      const did = hasShip ? k.Ship : k.Starbase;
      if (!designSet.has(did)) continue;
      isSingleton = hasSb;
    } else {
      continue;
    }
    const cleanItem = {
      kind: k,
      count: isSingleton ? 1 : clampedCnt,
      partial_paid: zeroCost(),
    };
    if (isAuto) auto.push(cleanItem);
    else manual.push(cleanItem);
  }
  return [...manual, ...auto];
}

export function componentStatsSummary(comp) {
  const k = comp?.kind;
  if (!k) return "";
  if (k === "ColonyPod") return "Enables planet colonization";
  if (k === "OrbitalConstructionPod") return "AR Orbital Station Colonizer";
  if (k.Sharmor) return `Shield +${k.Sharmor.shields} / Armor +${k.Sharmor.armor}`;
  if (k.ShieldWithCloak) return `Shield +${k.ShieldWithCloak.shields} / Cloak +${k.ShieldWithCloak.cloak_pts} pts`;
  if (k.ArmorWithCloak) return `Armor +${k.ArmorWithCloak.armor} / Cloak +${k.ArmorWithCloak.cloak_pts} pts`;
  if (k.CapacitorWithInit) {
    return `Beam +${Math.round(k.CapacitorWithInit.beam_mult_bonus * 100)}% Init +${k.CapacitorWithInit.initiative_bonus}`;
  }
  if (k.ScannerWithStealAndCloak) {
    const s = k.ScannerWithStealAndCloak;
    const tags = [
      s.cloak_pts > 0 ? `Cloak +${s.cloak_pts}` : null,
      s.steal_cargo ? "Steal Fleet" : null,
      s.steal_planet ? "Steal Planet" : null,
    ]
      .filter(Boolean)
      .join(", ");
    return `Scan ${s.normal_range ?? 0} / Pen ${s.pen_range ?? 0} ly${tags ? ` (${tags})` : ""}`;
  }
  if (k.Miner) return `Remote Mine ${k.Miner.mining_rate} kT/yr`;
  if (k.OrbitalTerraform) return `Orbital Adjust ${k.OrbitalTerraform.terraform_rate}%/yr`;
  if (k.Stargate) {
    const m = k.Stargate.max_mass >= 1e9 ? "Any" : `${k.Stargate.max_mass}kT`;
    const r = k.Stargate.max_range >= 1e9 ? "∞" : `${k.Stargate.max_range}ly`;
    return `Stargate ${m} / ${r}`;
  }
  if (k.Engine) {
    const tags = [
      k.Engine.is_ramscoop ? "Ramscoop" : null,
      k.Engine.is_radiating ? "Radiating" : null,
    ]
      .filter(Boolean)
      .join(" ");
    return `Ideal W${k.Engine.ideal_warp}, Free W${k.Engine.free_warp ?? 0}${tags ? ` (${tags})` : ""}`;
  }
  if (k.Beam) {
    const tags = [k.Beam.is_gatling ? "Gatling" : null, k.Beam.is_sapper ? "Sapper" : null]
      .filter(Boolean)
      .join("/");
    return `Beam Dmg ${k.Beam.damage} R${k.Beam.range} Init ${k.Beam.initiative}${tags ? ` (${tags})` : ""}`;
  }
  if (k.Torpedo) {
    return `Torp Dmg ${k.Torpedo.damage} R${k.Torpedo.range} ${Math.round(k.Torpedo.accuracy * 100)}%${k.Torpedo.is_capital_missile ? " 2xUnshd" : ""}`;
  }
  if (k.Shield) return `Shield +${k.Shield.shields}`;
  if (k.Armor) return `Armor +${k.Armor.armor}`;
  if (k.Computer) return `Torp +${Math.round(k.Computer.accuracy_bonus * 100)}% Init +${k.Computer.initiative_bonus}`;
  if (k.Capacitor) return `Beam +${Math.round(k.Capacitor.beam_mult_bonus * 100)}%`;
  if (k.Deflector) return `Beam Defl -${Math.round(k.Deflector.damage_reduction * 100)}%`;
  if (k.Jammer) return `Jam -${Math.round(k.Jammer.jammer_pct * 100)}%`;
  if (k.Thruster) return `Battle Spd +${(k.Thruster.speed_quarters_bonus * 0.25).toFixed(2)}`;
  if (k.Scanner) return `Scan ${k.Scanner.normal_range ?? 0} / Pen ${k.Scanner.pen_range ?? 0} ly`;
  if (k.Cloak) return `Cloak +${k.Cloak.cloak_pts ?? 0} pts${k.Cloak.unarmed_only ? " (unarmed ships only)" : ""}`;
  if (k === "TachyonDetector") return "Anti-Cloak Detector (enemy cloaks -5%, up to -19% with more on one ship)";
  if (k.MineLayer) return `${k.MineLayer.mine_type} Mines ${k.MineLayer.mines_per_year ?? 0}/yr`;
  if (k.FuelTank) return `Fuel +${k.FuelTank.capacity} mg`;
  if (k.FuelGenerator) {
    return `Fuel +${k.FuelGenerator.capacity} mg (+${k.FuelGenerator.fuel_gen_per_year} mg/yr)`;
  }
  if (k.MassDriver) return `Mass Driver W${k.MassDriver.warp_rating ?? 0}`;
  if (k.Cargo) return `Cargo +${k.Cargo.capacity} kT`;
  if (k.Bomb) {
    if (k.Bomb.retro_terraform > 0) return `Retro Bomb -${k.Bomb.retro_terraform}% terraform/hit`;
    if (k.Bomb.is_smart) return `Smart Bomb Pop ${k.Bomb.bomb_power} (spares fac)`;
    return `Bomb Pop ${k.Bomb.bomb_power} Inst ${k.Bomb.inst_power}`;
  }
  return "";
}

export function hasQueuePartialProgress(item) {
  const paid = item?.partial_paid;
  if (!paid) return false;
  const mins = paid.minerals || {};
  return (
    (paid.resources || 0) > 0 ||
    (mins.ironium || 0) > 0 ||
    (mins.boranium || 0) > 0 ||
    (mins.germanium || 0) > 0
  );
}

export function adjustQueueItemCount(queue, idx, delta) {
  if (!Array.isArray(queue) || idx < 0 || idx >= queue.length || !delta) {
    return queue;
  }
  const item = queue[idx];
  if (delta > 0) {
    const isSingleton =
      item.kind === "Scanner" ||
      (typeof item.kind === "object" && item.kind !== null && "Starbase" in item.kind);
    if (isSingleton) return queue;
    const copy = [...queue];
    copy[idx] = { ...item, count: Math.min(999, item.count + delta) };
    return copy;
  }
  const step = Math.abs(delta);
  const nextCount = item.count - step;
  if (step > 1 && hasQueuePartialProgress(item) && item.count > 1 && nextCount < 1) {
    const copy = [...queue];
    copy[idx] = { ...item, count: 1 };
    return copy;
  }
  if (nextCount <= 0) {
    return queue.filter((_, i) => i !== idx);
  }
  const copy = [...queue];
  copy[idx] = { ...item, count: nextCount };
  return copy;
}

export function fleetDesignGroupKey(fleet) {
  return Object.entries(fleet?.ships || {})
    .filter(([, count]) => count > 0)
    .map(([did]) => String(did))
    .sort()
    .join(",");
}

export function computeDesignMergeGroups(idleFleets) {
  const buckets = new Map();
  for (const fl of idleFleets || []) {
    const key = fleetDesignGroupKey(fl);
    if (!key) continue;
    if (!buckets.has(key)) buckets.set(key, []);
    buckets.get(key).push(fl);
  }
  return [...buckets.values()].filter((grp) => grp.length >= 2);
}

export function sameQueueKind(a, b) {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if ("Ship" in a && "Ship" in b) return a.Ship === b.Ship;
  if ("Starbase" in a && "Starbase" in b) return a.Starbase === b.Starbase;
  return false;
}

export function appendQueueItem(queue, kind, count = 1) {
  const list = Array.isArray(queue) ? [...queue] : [];
  const isSingleton =
    kind === "Scanner" ||
    (typeof kind === "object" && kind !== null && "Starbase" in kind);
  const addCnt = isSingleton ? 1 : Math.max(1, Math.round(Number(count || 1)));
  if (list.length > 0 && sameQueueKind(list[list.length - 1].kind, kind)) {
    if (isSingleton) return list;
    const last = list[list.length - 1];
    list[list.length - 1] = {
      ...last,
      count: Math.min(999, last.count + addCnt),
    };
    return list;
  }
  list.push({ kind, count: addCnt, partial_paid: zeroCost() });
  return list;
}

export function computeProportionalCargoSplit(gameState, fleet, moveShips) {
  const srcMin = fleet?.cargo_minerals || {};
  const srcI = Math.max(0, Math.floor(Number(srcMin.ironium || 0)));
  const srcB = Math.max(0, Math.floor(Number(srcMin.boranium || 0)));
  const srcG = Math.max(0, Math.floor(Number(srcMin.germanium || 0)));
  const srcCol = Math.max(0, Math.floor(Number(fleet?.cargo_colonists || 0)));

  const remShips = {};
  const validMove = {};
  for (const [did, rawCnt] of Object.entries(fleet?.ships || {})) {
    const avail = Math.max(0, Math.floor(Number(rawCnt || 0)));
    const req = Math.max(0, Math.floor(Number(moveShips?.[did] || 0)));
    const take = Math.min(req, avail);
    if (take > 0) validMove[did] = take;
    if (avail - take > 0) remShips[did] = avail - take;
  }

  const newCap = fleetCargoCapacity(gameState, { ships: validMove });
  const remCap = fleetCargoCapacity(gameState, { ships: remShips });
  const totCap = newCap + remCap;

  if (totCap === 0 || newCap === 0) {
    const remUsed = srcI + srcB + srcG + Math.ceil(srcCol / 100);
    return {
      cargo_minerals: { ironium: 0, boranium: 0, germanium: 0 },
      cargo_colonists: 0,
      newCap,
      remCap,
      newUsed: 0,
      remUsed,
    };
  }

  const propShare = (amt) => Math.floor((amt * newCap + Math.floor(totCap / 2)) / totCap);
  let mvI = Math.min(srcI, propShare(srcI));
  let mvB = Math.min(srcB, propShare(srcB));
  let mvG = Math.min(srcG, propShare(srcG));

  const colKt = Math.ceil(srcCol / 100);
  const targetColKt = propShare(colKt);
  let mvCol =
    targetColKt >= colKt ? srcCol : Math.min(srcCol, targetColKt * 100);

  let newUsed = mvI + mvB + mvG + Math.ceil(mvCol / 100);
  if (newUsed > newCap) {
    let excess = newUsed - newCap;
    if (excess > 0 && mvCol > 0) {
      const mvColKt = Math.ceil(mvCol / 100);
      const dropKt = Math.min(excess, mvColKt);
      mvCol = dropKt === mvColKt ? 0 : Math.max(0, mvCol - dropKt * 100);
      excess -= dropKt;
    }
    const gDrop = Math.min(excess, mvG);
    mvG -= gDrop;
    excess -= gDrop;
    const bDrop = Math.min(excess, mvB);
    mvB -= bDrop;
    excess -= bDrop;
    const iDrop = Math.min(excess, mvI);
    mvI -= iDrop;
  }

  const remI = srcI - mvI;
  const remB = srcB - mvB;
  const remG = srcG - mvG;
  const remCol = srcCol - mvCol;
  const remUsedBefore = remI + remB + remG + Math.ceil(remCol / 100);
  if (remUsedBefore > remCap) {
    let overflow = remUsedBefore - remCap;
    let freeNew = Math.max(0, newCap - (mvI + mvB + mvG + Math.ceil(mvCol / 100)));
    const takeI = Math.min(remI, overflow, freeNew);
    mvI += takeI;
    overflow -= takeI;
    freeNew -= takeI;
    const takeB = Math.min(remB, overflow, freeNew);
    mvB += takeB;
    overflow -= takeB;
    freeNew -= takeB;
    const takeG = Math.min(remG, overflow, freeNew);
    mvG += takeG;
    overflow -= takeG;
    freeNew -= takeG;
    if (overflow > 0 && freeNew > 0 && remCol > 0) {
      const remColKt = Math.ceil(remCol / 100);
      const takeKt = Math.min(overflow, freeNew, remColKt);
      mvCol += takeKt === remColKt ? remCol : takeKt * 100;
    }
  }

  const finalRemI = srcI - mvI;
  const finalRemB = srcB - mvB;
  const finalRemG = srcG - mvG;
  const finalRemCol = srcCol - mvCol;
  return {
    cargo_minerals: { ironium: mvI, boranium: mvB, germanium: mvG },
    cargo_colonists: mvCol,
    newCap,
    remCap,
    newUsed: mvI + mvB + mvG + Math.ceil(mvCol / 100),
    remUsed: finalRemI + finalRemB + finalRemG + Math.ceil(finalRemCol / 100),
  };
}

export function teamOf(gameState, empireId) {
  if (empireId == null) return null;
  const teams = gameState?.view?.teams;
  if (teams) {
    const val = teams[String(empireId)] ?? teams[empireId];
    if (val != null) return Number(val);
  }
  return Number(empireId);
}

export function isTeammate(gameState, empireId) {
  if (empireId == null) return false;
  const myId = gameState?.human_empire_id ?? gameState?.view?.empire?.id;
  if (myId == null) return false;
  if (Number(empireId) === Number(myId)) return true;
  return teamOf(gameState, empireId) === teamOf(gameState, myId);
}

export function isHostileEmpire(gameState, empireId) {
  return empireId != null && !isTeammate(gameState, empireId);
}

export function getPlanetStargateCap(gameState, planetId) {
  if (planetId == null) return null;
  const owned = (gameState?.view?.owned_planets || []).find((p) => p.id === planetId);
  if (owned) {
    const st = owned.starbase ? gameState?.design_stats?.[String(owned.starbase)] : null;
    if (st && (st.stargate_mass || 0) > 0 && (st.stargate_range || 0) > 0) {
      return { mass: st.stargate_mass, range: st.stargate_range, isAlly: false };
    }
    return null;
  }
  const allyMap = gameState?.view?.ally_stargates;
  const entry = allyMap?.[String(planetId)] ?? allyMap?.[planetId];
  if (Array.isArray(entry) && entry.length >= 2 && entry[0] > 0 && entry[1] > 0) {
    return { mass: Number(entry[0]), range: Number(entry[1]), isAlly: true };
  }
  return null;
}

export function listStargatePlanets(gameState) {
  const view = gameState?.view;
  if (!view) return [];
  const statsMap = gameState?.design_stats || {};
  const reportsById = new Map((view.planet_reports || []).map((pr) => [pr.id, pr]));
  const out = [];
  for (const gp of view.owned_planets || []) {
    const st = gp.starbase ? statsMap[String(gp.starbase)] : null;
    if ((st?.stargate_range || 0) > 0 && (st?.stargate_mass || 0) > 0) {
      out.push({
        id: gp.id,
        name: gp.name,
        x: gp.x,
        y: gp.y,
        mass: st.stargate_mass,
        range: st.stargate_range,
        isAlly: false,
      });
    }
  }
  for (const [pidStr, cap] of Object.entries(view.ally_stargates || {})) {
    const pid = Number(pidStr);
    if (!Array.isArray(cap) || cap.length < 2 || cap[0] <= 0 || cap[1] <= 0) continue;
    const rep = reportsById.get(pid);
    if (!rep) continue;
    out.push({
      id: pid,
      name: rep.name,
      x: rep.x,
      y: rep.y,
      mass: Number(cap[0]),
      range: Number(cap[1]),
      isAlly: true,
    });
  }
  return out;
}

export function findStargatePlanetAt(gameState, x, y) {
  const kx = Math.round(x * 2);
  const ky = Math.round(y * 2);
  return (
    listStargatePlanets(gameState).find(
      (p) => Math.round(p.x * 2) === kx && Math.round(p.y * 2) === ky
    ) || null
  );
}

export function computeOrbitalCargoPlan(fleet, planet, cargoCap, draftKt = null, changedKey = null) {
  const keys = ["ironium", "boranium", "germanium", "colonists"];
  const isUnowned = Boolean(planet?.is_unowned);
  const isForeign = Boolean(planet?.is_foreign);
  const noColCargo = isUnowned || isForeign;
  const curIron = Math.max(0, Math.floor(Number(fleet?.cargo_minerals?.ironium || 0)));
  const curBor = Math.max(0, Math.floor(Number(fleet?.cargo_minerals?.boranium || 0)));
  const curGerm = Math.max(0, Math.floor(Number(fleet?.cargo_minerals?.germanium || 0)));
  const curCol = Math.max(0, Math.floor(Number(fleet?.cargo_colonists || 0)));
  const curColKt = Math.ceil(curCol / 100);
  const curKt = {
    ironium: curIron,
    boranium: curBor,
    germanium: curGerm,
    colonists: curColKt,
  };
  const initUsedKt = curIron + curBor + curGerm + curColKt;
  const effectiveCap = Math.max(0, Math.floor(Number(cargoCap || 0)), initUsedKt);

  const surfIron = Math.max(0, Math.floor(Number(planet?.surface?.ironium || 0)));
  const surfBor = Math.max(0, Math.floor(Number(planet?.surface?.boranium || 0)));
  const surfGerm = Math.max(0, Math.floor(Number(planet?.surface?.germanium || 0)));
  const planetPop = Math.max(0, Math.floor(Number(planet?.population || 0)));
  const maxLoadableCol = noColCargo ? 0 : Math.max(0, planetPop - 1000);

  const maxSupplyKt = {
    ironium: isForeign ? curIron : curIron + surfIron,
    boranium: isForeign ? curBor : curBor + surfBor,
    germanium: isForeign ? curGerm : curGerm + surfGerm,
    colonists: noColCargo ? curColKt : curColKt + Math.ceil(maxLoadableCol / 100),
  };

  const raw = draftKt || curKt;
  const activeKeys = noColCargo ? ["ironium", "boranium", "germanium"] : keys;
  const order =
    changedKey && activeKeys.includes(changedKey)
      ? [...activeKeys.filter((k) => k !== changedKey), changedKey]
      : activeKeys;
  const targetKt = {
    ironium: 0,
    boranium: 0,
    germanium: 0,
    colonists: noColCargo ? curColKt : 0,
  };
  let usedSoFar = noColCargo ? curColKt : 0;
  for (const k of order) {
    const requested = Math.max(0, Math.floor(Number(raw[k] ?? curKt[k]) || 0));
    const room = Math.max(0, effectiveCap - usedSoFar);
    const clamped = Math.min(requested, maxSupplyKt[k], room);
    targetKt[k] = clamped;
    usedSoFar += clamped;
  }

  const totalDraftKt = targetKt.ironium + targetKt.boranium + targetKt.germanium + targetKt.colonists;
  const maxKt = {};
  for (const k of keys) {
    if (noColCargo && k === "colonists") {
      maxKt[k] = curColKt;
    } else {
      const otherKt = totalDraftKt - targetKt[k];
      maxKt[k] = Math.min(maxSupplyKt[k], Math.max(0, effectiveCap - otherKt));
    }
  }

  const deltaIron = targetKt.ironium - curIron;
  const deltaBor = targetKt.boranium - curBor;
  const deltaGerm = targetKt.germanium - curGerm;
  let targetCol = curCol;
  let deltaCol = 0;
  if (!noColCargo) {
    if (targetKt.colonists === curColKt) {
      targetCol = curCol;
      deltaCol = 0;
    } else if (targetKt.colonists === 0) {
      targetCol = 0;
      deltaCol = -curCol;
    } else if (targetKt.colonists < curColKt) {
      targetCol = targetKt.colonists * 100;
      deltaCol = targetCol - curCol;
    } else if (targetKt.colonists > curColKt) {
      const addedCol = Math.min(maxLoadableCol, (targetKt.colonists - curColKt) * 100);
      targetCol = curCol + addedCol;
      deltaCol = addedCol;
    }
  }

  return {
    effectiveCap,
    initUsedKt,
    totalDraftKt,
    freeKt: Math.max(0, effectiveCap - totalDraftKt),
    curKt,
    curCol,
    targetKt,
    targetCol,
    maxKt,
    maxSupplyKt,
    maxLoadableCol,
    deltas: {
      ironium: deltaIron,
      boranium: deltaBor,
      germanium: deltaGerm,
      colonists: deltaCol,
    },
    beforePlanet: {
      ironium: surfIron,
      boranium: surfBor,
      germanium: surfGerm,
      population: planetPop,
    },
    afterPlanet: {
      ironium: surfIron - deltaIron,
      boranium: surfBor - deltaBor,
      germanium: surfGerm - deltaGerm,
      population: planetPop - deltaCol,
    },
    hasChanges: deltaIron !== 0 || deltaBor !== 0 || deltaGerm !== 0 || deltaCol !== 0,
  };
}

export function traitReqLabels(tr) {
  if (!tr) return [];
  const out = [];
  if (tr.req_prt) out.push(`PRT:${tr.req_prt}`);
  if (Array.isArray(tr.forbidden_prts) && tr.forbidden_prts.length) {
    out.push(`!${tr.forbidden_prts.join(",")}`);
  }
  if (tr.req_lrt) {
    out.push(tr.or_prt ? `LRT:${tr.req_lrt}|${tr.or_prt}` : `LRT:${tr.req_lrt}`);
  } else if (tr.or_prt) {
    out.push(`PRT:${tr.or_prt}`);
  }
  if (tr.forbidden_lrt) out.push(`!${tr.forbidden_lrt}`);
  return out;
}

export function traitReqStatus(tr, race) {
  if (!tr || !race) return { allowed: true, reason: "" };
  const prt = race.prt;
  const lrts = Array.isArray(race.lrts) ? race.lrts : [];
  if (Array.isArray(tr.forbidden_prts) && tr.forbidden_prts.includes(prt)) {
    return { allowed: false, reason: `Blocked for ${prt}` };
  }
  if (tr.forbidden_lrt && lrts.includes(tr.forbidden_lrt)) {
    return { allowed: false, reason: `Blocked by ${tr.forbidden_lrt}` };
  }
  if (tr.or_prt && prt === tr.or_prt) {
    return { allowed: true, reason: "" };
  }
  if (tr.req_prt && prt !== tr.req_prt) {
    return { allowed: false, reason: `Requires ${tr.req_prt}` };
  }
  if (tr.req_lrt && !lrts.includes(tr.req_lrt)) {
    return {
      allowed: false,
      reason: tr.or_prt ? `Requires ${tr.req_lrt} or ${tr.or_prt}` : `Requires ${tr.req_lrt}`,
    };
  }
  return { allowed: true, reason: "" };
}

export function headingCompassLabel(dx, dy) {
  const vx = Number(dx || 0);
  const vy = Number(dy || 0);
  if (!Number.isFinite(vx) || !Number.isFinite(vy) || Math.hypot(vx, vy) < 0.01) {
    return null;
  }
  const deg = ((Math.atan2(vx, -vy) * 180) / Math.PI + 360) % 360;
  const dirs = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
  const degRounded = Math.round(deg) % 360;
  const cardinal = dirs[Math.round(degRounded / 45) % 8];
  return { deg: degRounded, cardinal };
}

export function formatScannedFleetMotion(fl) {
  const warp = Number(fl?.warp || 0);
  const heading = headingCompassLabel(fl?.heading_dx, fl?.heading_dy);
  if (!(warp > 0) || !heading) {
    return {
      moving: false,
      warp: 0,
      deg: null,
      cardinal: null,
      reach: 0,
      shortText: "Stationary",
      detailText: "Stationary (Warp 0)",
    };
  }
  const reach = warp * warp;
  const degStr = String(heading.deg).padStart(3, "0");
  return {
    moving: true,
    warp,
    deg: heading.deg,
    cardinal: heading.cardinal,
    reach,
    shortText: `W${warp} ${heading.cardinal}`,
    detailText: `Warp ${warp} • Heading ${degStr}° (${heading.cardinal}) • ${reach} ly/yr`,
  };
}

export function resolveBattleLocationTarget(gameState, replay, fallbackTarget = null) {
  const reports = gameState?.view?.planet_reports || [];
  if (replay?.planet_name) {
    const planet = reports.find((p) => p.name === replay.planet_name);
    if (planet) {
      return {
        kind: "planet",
        planetId: planet.id,
        x: planet.x,
        y: planet.y,
        label: planet.name,
      };
    }
  }
  if (fallbackTarget && (fallbackTarget.kind === "planet" || fallbackTarget.kind === "coords")) {
    return fallbackTarget;
  }
  if (Number.isFinite(replay?.location_x) && Number.isFinite(replay?.location_y)) {
    const rx = Math.round(replay.location_x);
    const ry = Math.round(replay.location_y);
    return {
      kind: "coords",
      x: replay.location_x,
      y: replay.location_y,
      label: replay.planet_name || `(${rx}, ${ry})`,
    };
  }
  return null;
}

export function resolveFleetLocationLabel(gameState, x, y, { prefixOrbit = false } = {}) {
  const rx = Math.round(Number(x || 0));
  const ry = Math.round(Number(y || 0));
  const reports = gameState?.view?.planet_reports || [];
  const near = reports.find((p) => Math.hypot(p.x - x, p.y - y) < 1.5);
  if (near) {
    return `${prefixOrbit ? "Orbiting " : ""}${near.name} (${rx}, ${ry})`;
  }
  return `${prefixOrbit ? "Deep Space " : ""}(${rx}, ${ry})`;
}

export function estimatePlanetPopDelta(gameState, planet, report = null) {
  if (!planet || planet.owner == null) return 0;
  const emp = gameState?.view?.empire;
  const race = emp?.race;
  const pop = Number(planet.population || 0);
  if (pop <= 0) return 0;
  const hab = Number(report?.hab_now ?? 100);
  const isAr = race?.prt === "Ar" && Boolean(planet.is_orbital_colony);
  if (hab <= 0) {
    const deaths = Math.max(100, Math.ceil((pop * Math.abs(hab)) / 1000));
    return -Math.min(pop, deaths);
  }
  const maxPop = Number(
    report?.max_pop ?? (isAr ? 1_000_000 : hab > 0 ? Math.max(1000, Math.floor((hab / 100) * 1_000_000)) : 1000)
  );
  if (!(maxPop > 0)) return 0;
  const capFrac = pop / maxPop;
  const growthMult = race?.prt === "He" ? 2.0 : 1.0;
  const baseRate = (((race?.growth_rate ?? 15) * growthMult) / 100) * (hab / 100);
  if (capFrac <= 0.25) {
    const nextPop = Math.min(maxPop, pop + Math.max(0, Math.round(pop * baseRate)));
    return nextPop - pop;
  }
  if (capFrac <= 1.0) {
    const crowding = (16 / 9) * Math.pow(1 - capFrac, 2);
    const nextPop = Math.min(maxPop, pop + Math.max(0, Math.round(pop * baseRate * crowding)));
    return nextPop - pop;
  }
  const excess = pop - maxPop;
  const deaths = Math.ceil(excess * 0.04);
  const nextPop = Math.max(maxPop, Math.max(0, pop - deaths));
  return nextPop - pop;
}

export function componentTechMeets(have, req) {
  if (!have || !req) return true;
  return (
    (have.energy ?? 0) >= (req.energy ?? 0) &&
    (have.weapons ?? 0) >= (req.weapons ?? 0) &&
    (have.propulsion ?? 0) >= (req.propulsion ?? 0) &&
    (have.construction ?? 0) >= (req.construction ?? 0) &&
    (have.electronics ?? 0) >= (req.electronics ?? 0) &&
    (have.biotechnology ?? 0) >= (req.biotechnology ?? 0)
  );
}

export function isMysteryTraderComponent(catalog, cid) {
  return (
    Array.isArray(catalog?.mystery_trader_components) &&
    catalog.mystery_trader_components.includes(cid)
  );
}

export function isComponentUnlockedForEmpire(catalog, emp, comp) {
  if (!comp) return false;
  if (isMysteryTraderComponent(catalog, comp.id)) {
    return Array.isArray(emp?.unlocked_mt_parts) && emp.unlocked_mt_parts.includes(comp.id);
  }
  return componentTechMeets(emp?.tech, comp.req_tech);
}

function sameAllowedSlots(a, b) {
  const sa = a?.allowed_slots || [];
  const sb = b?.allowed_slots || [];
  if (sa.length !== sb.length) return false;
  return sa.every((s, idx) => s === sb[idx]);
}

function componentDominatesSingleFamily(a, b) {
  if (!a || !b || a.id === b.id) return false;
  if (!sameAllowedSlots(a, b)) return false;
  if ((b.mass ?? 0) > (a.mass ?? 0)) return false;
  const ka = a.kind;
  const kb = b.kind;
  if (!ka || !kb) return false;
  if (ka.Shield && kb.Shield) return kb.Shield.shields > ka.Shield.shields;
  if (ka.Armor && kb.Armor) return kb.Armor.armor > ka.Armor.armor;
  if (ka.Scanner && kb.Scanner) {
    return (
      (kb.Scanner.normal_range ?? 0) >= (ka.Scanner.normal_range ?? 0) &&
      (kb.Scanner.pen_range ?? 0) >= (ka.Scanner.pen_range ?? 0) &&
      ((kb.Scanner.normal_range ?? 0) > (ka.Scanner.normal_range ?? 0) ||
        (kb.Scanner.pen_range ?? 0) > (ka.Scanner.pen_range ?? 0))
    );
  }
  if (ka.Jammer && kb.Jammer) return kb.Jammer.jammer_pct > ka.Jammer.jammer_pct;
  if (ka.Cloak && kb.Cloak && Boolean(ka.Cloak.unarmed_only) === Boolean(kb.Cloak.unarmed_only)) {
    return (kb.Cloak.cloak_pts ?? 0) > (ka.Cloak.cloak_pts ?? 0);
  }
  if (ka.MineLayer && kb.MineLayer && ka.MineLayer.mine_type === kb.MineLayer.mine_type) {
    return (kb.MineLayer.mines_per_year ?? 0) > (ka.MineLayer.mines_per_year ?? 0);
  }
  if (ka.Miner && kb.Miner) return kb.Miner.mining_rate > ka.Miner.mining_rate;
  if (ka.MassDriver && kb.MassDriver) return (kb.MassDriver.warp_rating ?? 0) > (ka.MassDriver.warp_rating ?? 0);
  if (ka.Cargo && kb.Cargo) return kb.Cargo.capacity > ka.Cargo.capacity;
  if (ka.FuelTank && kb.FuelTank) return kb.FuelTank.capacity > ka.FuelTank.capacity;
  if (ka.Computer && kb.Computer) {
    return (
      kb.Computer.accuracy_bonus >= ka.Computer.accuracy_bonus &&
      kb.Computer.initiative_bonus >= ka.Computer.initiative_bonus &&
      (kb.Computer.accuracy_bonus > ka.Computer.accuracy_bonus ||
        kb.Computer.initiative_bonus > ka.Computer.initiative_bonus)
    );
  }
  return false;
}

export function computeSupersededComponentIds(
  components,
  tech,
  race,
  componentTraits = {},
  options = {}
) {
  const pseudoCatalog = {
    mystery_trader_components: options.mysteryTraderComponents || [],
  };
  const pseudoEmp = {
    tech,
    unlocked_mt_parts: options.unlockedMtParts || [],
  };
  const usable = (components || []).filter(
    (c) =>
      isComponentUnlockedForEmpire(pseudoCatalog, pseudoEmp, c) &&
      traitReqStatus(componentTraits?.[c.id], race).allowed
  );
  const superseded = new Set();
  for (const a of usable) {
    if (usable.some((b) => componentDominatesSingleFamily(a, b))) {
      superseded.add(a.id);
    }
  }
  return superseded;
}

export function fleetCanColonize(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  return Object.entries(fleet?.ships || {}).some(
    ([did, cnt]) => cnt > 0 && Boolean(statsMap[did]?.can_colonize)
  );
}

export function fleetHasRadiatingEngine(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  return Object.entries(fleet?.ships || {}).some(
    ([did, cnt]) => cnt > 0 && Boolean(statsMap[did]?.is_radiating)
  );
}

export function fleetHasBombs(gameState, fleet) {
  const statsMap = gameState?.design_stats || {};
  return Object.entries(fleet?.ships || {}).some(([did, cnt]) => {
    if (cnt <= 0) return false;
    const st = statsMap[did];
    if (!st) return false;
    return (
      (st.bomb_power || 0) +
        (st.bomb_installations || 0) +
        (st.bomb_smart_pop || 0) +
        (st.bomb_retro || 0) >
      0
    );
  });
}

export function evaluateStargateJump(
  gameState,
  fleet,
  srcX,
  srcY,
  destPlanetId,
  carriedCargoKt = null,
  carriedColonists = null
) {
  const ownedPlanets = gameState?.view?.owned_planets || [];
  const reports = gameState?.view?.planet_reports || [];
  const statsMap = gameState?.design_stats || {};
  const race = gameState?.view?.empire?.race;
  const matchCoord = (px, py, x, y) =>
    Math.round(px * 2) === Math.round(x * 2) && Math.round(py * 2) === Math.round(y * 2);
  const srcGatePlanet = findStargatePlanetAt(gameState, srcX, srcY);
  const srcPlanet =
    srcGatePlanet ||
    ownedPlanets.find((p) => matchCoord(p.x, p.y, srcX, srcY)) ||
    reports.find((p) => matchCoord(p.x, p.y, srcX, srcY) && isTeammate(gameState, p.intel?.owner)) ||
    null;
  const dstGateCap = getPlanetStargateCap(gameState, destPlanetId);
  const destPlanet =
    listStargatePlanets(gameState).find((p) => p.id === destPlanetId) ||
    ownedPlanets.find((p) => p.id === destPlanetId) ||
    reports.find((p) => p.id === destPlanetId && isTeammate(gameState, p.intel?.owner)) ||
    null;
  const srcHasGate = Boolean(srcGatePlanet && srcGatePlanet.mass > 0 && srcGatePlanet.range > 0);
  const dstHasGate = Boolean(dstGateCap && dstGateCap.mass > 0 && dstGateCap.range > 0);
  const heBlocked = race?.prt === "He";
  const missingOriginGate = !srcPlanet || !srcHasGate;
  const missingDestGate = !destPlanet || !dstHasGate;
  const selfGate = Boolean(srcPlanet && destPlanet && srcPlanet.id === destPlanet.id);
  const safeMass =
    srcHasGate && dstHasGate ? Math.min(srcGatePlanet.mass, dstGateCap.mass) : 0;
  const safeRange =
    srcHasGate && dstHasGate ? Math.min(srcGatePlanet.range, dstGateCap.range) : 0;
  const jumpDist =
    srcPlanet && destPlanet
      ? Math.hypot(destPlanet.x - srcPlanet.x, destPlanet.y - srcPlanet.y)
      : 0;
  const vanishes = Boolean(
    !heBlocked &&
      !missingOriginGate &&
      !missingDestGate &&
      !selfGate &&
      safeRange < 100_000 &&
      jumpDist > safeRange * 5.0
  );

  let anyDesignCrushed = false;
  let maxOverloadPct = 0;
  if (!heBlocked && !missingOriginGate && !missingDestGate && !selfGate && !vanishes) {
    const rangeFrac =
      safeRange < 100_000 && jumpDist > safeRange
        ? (jumpDist - safeRange) / (4.0 * safeRange)
        : 0;
    for (const [did, rawCnt] of Object.entries(fleet?.ships || {})) {
      if (Number(rawCnt || 0) <= 0) continue;
      const st = statsMap[String(did)];
      if (!st) continue;
      if (safeMass < 100_000 && st.mass > safeMass * 5) {
        anyDesignCrushed = true;
      } else {
        const massFrac =
          safeMass < 100_000 && st.mass > safeMass ? (st.mass - safeMass) / (4.0 * safeMass) : 0;
        const overloadFrac = Math.max(0, Math.min(0.99, rangeFrac + massFrac));
        if (overloadFrac > 0) {
          maxOverloadPct = Math.max(maxOverloadPct, Math.round(overloadFrac * 100));
        }
      }
    }
  }

  const cargoKt =
    carriedCargoKt != null ? Math.max(0, Number(carriedCargoKt) || 0) : fleetUsedCargo(fleet);
  const cols =
    carriedColonists != null
      ? Math.max(0, Number(carriedColonists) || 0)
      : Math.max(0, Number(fleet?.cargo_colonists || 0));
  const allyColonistsBlocked = Boolean(srcGatePlanet?.isAlly && race?.prt !== "It" && cols > 0);
  const dumpsCargo = Boolean(
    !heBlocked &&
      !missingOriginGate &&
      !missingDestGate &&
      !selfGate &&
      !allyColonistsBlocked &&
      race?.prt !== "It" &&
      (cargoKt > 0 || cols > 0)
  );
  const ok =
    !heBlocked && !missingOriginGate && !missingDestGate && !selfGate && !allyColonistsBlocked;
  return {
    ok,
    heBlocked,
    missingOriginGate,
    missingDestGate,
    selfGate,
    allyColonistsBlocked,
    vanishes,
    anyDesignCrushed,
    maxOverloadPct,
    dumpsCargo,
    safeMass,
    safeRange,
    jumpDist,
    srcPlanet,
    destPlanet,
  };
}

function parseSimCargoAction(action) {
  if (!action) return { mode: "NoAction", amount: 0 };
  if (typeof action === "string") return { mode: action, amount: 0 };
  const [mode, val] = Object.entries(action)[0] || ["NoAction", 0];
  return { mode, amount: Number(val || 0) };
}

export function simulateFleetRouteFuel(gameState, fleet, waypoints = null) {
  const wps = waypoints ?? effectiveFleetWaypoints(gameState, fleet);
  const statsMap = gameState?.design_stats || {};
  const fuelCap = fleetFuelCapacity(gameState, fleet);
  const cargoCap = fleetCargoCapacity(gameState, fleet);
  const freeWarp = fleetFreeWarp(gameState, fleet);
  const repeat = effectiveFleetRepeatOrders(gameState, fleet);
  const ownedPlanets = gameState?.view?.owned_planets || [];
  const allPlanets = gameState?.view?.planet_reports || [];

  const ownedPlanetAt = (x, y) =>
    ownedPlanets.find((p) => Math.hypot(p.x - x, p.y - y) < 0.75) || null;
  const unownedReportAt = (x, y) =>
    allPlanets.find(
      (p) => p.intel && p.intel.owner == null && Math.hypot(p.x - x, p.y - y) < 0.75
    ) || null;
  const anyPlanetAt = (x, y) =>
    ownedPlanetAt(x, y) || allPlanets.find((p) => Math.hypot(p.x - x, p.y - y) < 0.75) || null;
  const atOwnedStarbase = (x, y) =>
    Boolean(ownedPlanetAt(x, y)?.starbase != null) ||
    allPlanets.some(
      (p) =>
        Math.hypot(p.x - x, p.y - y) < 0.75 &&
        isTeammate(gameState, p.intel?.owner) &&
        p.intel?.has_starbase
    );

  const annualFuelGen = (usedW) => {
    let gen = 0;
    for (const [did, rawCnt] of Object.entries(fleet?.ships || {})) {
      const cnt = Number(rawCnt || 0);
      if (cnt <= 0 || !statsMap[did]) continue;
      const st = statsMap[did];
      gen += (st.fuel_gen_per_year || 0) * cnt;
      if (st.is_ramscoop && usedW < (st.free_warp ?? 1)) {
        gen += 10 * ((st.free_warp ?? 1) - usedW) * cnt * Math.max(1, st.engine_count || 1);
      }
    }
    return gen;
  };

  let curX = Number(fleet?.x || 0);
  let curY = Number(fleet?.y || 0);
  let fuel = Math.min(fuelCap, Math.max(0, Number(fleet?.fuel ?? 0)));
  const startFuel = fuel;
  const mins = {
    ironium: Math.max(0, Number(fleet?.cargo_minerals?.ironium || 0)),
    boranium: Math.max(0, Number(fleet?.cargo_minerals?.boranium || 0)),
    germanium: Math.max(0, Number(fleet?.cargo_minerals?.germanium || 0)),
  };
  let cols = Math.max(0, Number(fleet?.cargo_colonists || 0));
  const simCargoKt = () => mins.ironium + mins.boranium + mins.germanium + Math.ceil(cols / 100);
  const simFleetSnapshot = () => ({
    ...fleet,
    cargo_minerals: { ...mins },
    cargo_colonists: cols,
  });

  const applyTransportSim = (wp, wpIdx) => {
    const task = wp?.task;
    if (task !== "UnloadAll" && !(task && typeof task === "object" && task.Transport)) return;
    const atAny = anyPlanetAt(curX, curY);
    if (!atAny) return;
    const atOwn = ownedPlanetAt(curX, curY);
    if (task === "UnloadAll") {
      mins.ironium = 0;
      mins.boranium = 0;
      mins.germanium = 0;
      cols = 0;
      return;
    }
    const order = task.Transport;
    // Unload pass
    for (const ch of ["ironium", "boranium", "germanium"]) {
      const { mode, amount } = parseSimCargoAction(order[ch]);
      if (mode === "UnloadAll") mins[ch] = 0;
      else if (mode === "UnloadAmount") mins[ch] = Math.max(0, mins[ch] - amount);
      else if (mode === "SetAmountTo" && mins[ch] > amount) mins[ch] = amount;
    }
    const colAct = parseSimCargoAction(order.colonists);
    if (colAct.mode === "UnloadAll") cols = 0;
    else if (colAct.mode === "UnloadAmount") cols = Math.max(0, cols - colAct.amount);
    else if (colAct.mode === "SetAmountTo" && cols > colAct.amount) cols = colAct.amount;

    // Load pass (owned planets or unowned planet surface minerals)
    const atUnowned = !atOwn ? unownedReportAt(curX, curY) : null;
    if (atOwn || atUnowned) {
      const surfSrc = atOwn ? atOwn.surface : atUnowned.intel?.surface;
      let freeKt = Math.max(0, cargoCap - simCargoKt());
      const remAvail = {};
      for (const ch of ["ironium", "boranium", "germanium"]) {
        const { mode, amount } = parseSimCargoAction(order[ch]);
        const avail = Math.max(0, Number(surfSrc?.[ch] ?? 0));
        let req = 0;
        if (mode === "LoadAll") req = avail;
        else if (mode === "LoadAmount") req = amount;
        else if (mode === "SetAmountTo") req = Math.max(0, amount - mins[ch]);
        else if (mode === "SetWaypointTo") req = Math.max(0, avail - amount);
        else if (mode === "FillPct" || mode === "WaitForPct") {
          const tgt = Math.floor((cargoCap * Math.min(100, amount)) / 100);
          req = Math.max(0, tgt - mins[ch]);
        }
        const take = Math.min(req, avail, freeKt);
        mins[ch] += take;
        remAvail[ch] = avail - take;
        freeKt = Math.max(0, freeKt - take);
      }
      if (atOwn) {
        const availPop = Math.max(0, Number(atOwn.population || 0) - 1000);
        const colCap = cargoCap * 100;
        let colReq = 0;
        if (colAct.mode === "LoadAll") colReq = availPop;
        else if (colAct.mode === "LoadAmount") colReq = colAct.amount;
        else if (colAct.mode === "SetAmountTo") colReq = Math.max(0, colAct.amount - cols);
        else if (colAct.mode === "SetWaypointTo") colReq = Math.max(0, Number(atOwn.population || 0) - Math.max(1000, colAct.amount));
        else if (colAct.mode === "FillPct" || colAct.mode === "WaitForPct") {
          const tgt = Math.floor((colCap * Math.min(100, colAct.amount)) / 100);
          colReq = Math.max(0, tgt - cols);
        }
        const takeCol = Math.min(colReq, availPop, freeKt * 100);
        cols += takeCol;
        freeKt = Math.max(0, cargoCap - simCargoKt());
      }
      // Pass 3: LoadDunnage into remaining free cargo hold
      for (const ch of ["ironium", "boranium", "germanium"]) {
        if (freeKt <= 0) break;
        const { mode } = parseSimCargoAction(order[ch]);
        if (mode === "LoadDunnage") {
          const take = Math.min(remAvail[ch], freeKt);
          mins[ch] += take;
          freeKt -= take;
        }
      }
      if (atOwn && colAct.mode === "LoadDunnage" && freeKt > 0) {
        const availPop = Math.max(0, Number(atOwn.population || 0) - 1000);
        const takeCol = Math.min(availPop, freeKt * 100);
        cols += takeCol;
      }
    }

    // Fuel channel (owned Starbase only, matching turn.rs:2910)
    if (atOwn?.starbase != null) {
      const fAct = parseSimCargoAction(order.fuel);
      if (fAct.mode === "LoadAll") fuel = fuelCap;
      else if (fAct.mode === "UnloadAll") fuel = 0;
      else if (fAct.mode === "LoadAmount") fuel = Math.min(fuelCap, fuel + fAct.amount);
      else if (fAct.mode === "UnloadAmount") fuel = Math.max(0, fuel - fAct.amount);
      else if (fAct.mode === "SetAmountTo") fuel = Math.min(fuelCap, Math.max(0, fAct.amount));
      else if (fAct.mode === "FillPct" || fAct.mode === "WaitForPct") {
        const tgt = Math.floor((fuelCap * Math.min(100, fAct.amount)) / 100);
        fuel = Math.min(fuelCap, Math.max(fuel, tgt));
      } else if (fAct.mode === "LoadOptimal") {
        const nextWp = wps[wpIdx + 1] ?? (repeat && wps.length > 1 ? wps[0] : null);
        if (nextWp) {
          const nextTgt = resolveWaypointTarget(gameState, nextWp);
          const nextD = Math.hypot(nextTgt.x - curX, nextTgt.y - curY);
          const nextReqW = Math.max(1, Math.min(10, Number(nextWp.warp || 5)));
          fuel = Math.min(fuelCap, estimateLegFuel(gameState, simFleetSnapshot(), nextD, nextReqW, simCargoKt()));
        } else {
          fuel = 0;
        }
      }
    }
  };

  let totalBurned = 0;
  let cumEtaYr = 0;
  const legs = [];
  let firstDryLegIdx = -1;
  let haltedOnHold = false;

  const runPass = (recordLegs) => {
    let passDry = false;
    for (let idx = 0; idx < wps.length; idx++) {
      const wp = wps[idx];
      const liveTgt = resolveWaypointTarget(gameState, wp);
      const cargoKtNow = simCargoKt();
      const snap = simFleetSnapshot();
      const isGate = Boolean(wp.task && typeof wp.task === "object" && wp.task.Stargate);
      let legDist = Math.hypot(liveTgt.x - curX, liveTgt.y - curY);
      const reqWarp = Math.max(1, Math.min(10, Number(wp.warp || 5)));
      let legFuel = 0;
      let etaYr = 0;
      let runsDry = false;
      let refueled = false;
      let gate = null;

      if (isGate) {
        gate = evaluateStargateJump(
          gameState,
          snap,
          curX,
          curY,
          wp.task.Stargate.dest_planet_id,
          cargoKtNow,
          cols
        );
        legDist = gate.jumpDist;
        etaYr = 1;
        fuel = Math.min(fuelCap, fuel + annualFuelGen(0));
        if (gate.ok && !gate.vanishes && !gate.anyDesignCrushed && gate.destPlanet) {
          curX = gate.destPlanet.x;
          curY = gate.destPlanet.y;
          if (gate.dumpsCargo) {
            mins.ironium = 0;
            mins.boranium = 0;
            mins.germanium = 0;
            cols = 0;
          }
          if (atOwnedStarbase(curX, curY)) {
            fuel = fuelCap;
            refueled = true;
          }
        }
      } else if (legDist >= 0.5) {
        let rem = legDist;
        while (rem > 0.05 && etaYr < 250) {
          const usedW = fuel <= 0 && reqWarp > freeWarp ? freeWarp : reqWarp;
          if (reqWarp > freeWarp && fuel <= 0) {
            runsDry = true;
          }
          const maxStep = Math.max(1, usedW * usedW);
          const planned = Math.min(rem, maxStep);
          const stepFuel = estimateLegFuel(gameState, snap, planned, usedW, cargoKtNow);
          let moved = planned;
          if (fuel >= stepFuel) {
            fuel -= stepFuel;
            legFuel += stepFuel;
            if (recordLegs) totalBurned += stepFuel;
          } else if (stepFuel > 0) {
            const dPow = planned * (fuel / stepFuel);
            legFuel += fuel;
            if (recordLegs) totalBurned += fuel;
            fuel = 0;
            runsDry = true;
            const fracRem = Math.max(0, Math.min(1, 1 - dPow / maxStep));
            moved = Math.min(rem, dPow + fracRem * freeWarp * freeWarp);
          }
          if (rem <= moved + 0.05) {
            rem = 0;
          } else {
            rem -= moved;
          }
          etaYr += 1;
          fuel = Math.min(fuelCap, fuel + annualFuelGen(usedW));
        }
        curX = liveTgt.x;
        curY = liveTgt.y;
        if (etaYr > 0 && atOwnedStarbase(curX, curY)) {
          fuel = fuelCap;
          refueled = true;
        }
        applyTransportSim(wp, idx);
      } else {
        curX = liveTgt.x;
        curY = liveTgt.y;
        const isTransportTask =
          wp.task === "UnloadAll" || Boolean(wp.task && typeof wp.task === "object" && wp.task.Transport);
        if (isTransportTask) {
          applyTransportSim(wp, idx);
        } else if (idx < wps.length - 1 && wp.task && wp.task !== "None" && wp.task !== "Hold") {
          etaYr = 1;
          fuel = Math.min(fuelCap, fuel + annualFuelGen(0));
          if (atOwnedStarbase(curX, curY)) {
            fuel = fuelCap;
            refueled = true;
          }
        }
      }

      if (runsDry) {
        passDry = true;
        if (recordLegs && firstDryLegIdx === -1) firstDryLegIdx = idx;
      }
      if (recordLegs) {
        cumEtaYr += etaYr;
        legs.push({
          legDist,
          legFuel,
          etaYr,
          cumEtaYr,
          fuelAfter: fuel,
          runsDry,
          refueled,
          isStargate: isGate,
          gate,
        });
      }
      if (wp.task === "Hold") {
        if (recordLegs) haltedOnHold = true;
        break;
      }
    }
    return passDry;
  };

  runPass(true);
  const pass1EndFuel = fuel;
  const runsDryOnRepeat =
    repeat && !haltedOnHold && wps.length >= 2 && firstDryLegIdx === -1 ? runPass(false) : false;

  return {
    startFuel,
    fuelCap,
    freeWarp,
    totalEtaYr: cumEtaYr,
    totalBurned,
    endFuel: pass1EndFuel,
    runsDry: firstDryLegIdx !== -1,
    runsDryOnRepeat,
    firstDryLegIdx,
    legs,
  };
}

/** `newColonyIds`: colonies still without a first build queue, which are reported together. */
export function computePreTurnAlerts(gameState, catalog = null, newColonyIds = []) {
  const view = gameState?.view;
  if (!view) return { alerts: [], dangerCount: 0, warnCount: 0, infoCount: 0 };
  const alerts = [];
  const ownedPlanets = view.owned_planets || [];
  const ownedFleets = view.owned_fleets || [];
  const reportsById = new Map((view.planet_reports || []).map((r) => [r.id, r]));
  const ownedById = new Map(ownedPlanets.map((p) => [p.id, p]));
  const statsMap = gameState.design_stats || {};

  // Danger 1: Moving fleets whose plotted route runs out of fuel or hits Stargate hazards
  for (const fl of ownedFleets) {
    const wps = effectiveFleetWaypoints(gameState, fl);
    if (!wps.length) continue;
    const sim = simulateFleetRouteFuel(gameState, fl, wps);
    if (sim.runsDry) {
      alerts.push({
        severity: "danger",
        label: fl.name,
        detail: `Route runs out of fuel on leg #${sim.firstDryLegIdx + 1} (slows to W${sim.freeWarp})`,
        target: { type: "fleet", id: fl.id },
      });
    } else if (sim.runsDryOnRepeat) {
      alerts.push({
        severity: "warn",
        label: fl.name,
        detail: `Repeating route runs out of fuel on cycle #2 (slows to W${sim.freeWarp})`,
        target: { type: "fleet", id: fl.id },
      });
    }
    const gateLeg = sim.legs.find((l) => l.isStargate && l.gate);
    if (gateLeg?.gate) {
      const g = gateLeg.gate;
      if (g.heBlocked || g.missingOriginGate || g.missingDestGate || g.selfGate) {
        alerts.push({
          severity: "danger",
          label: fl.name,
          detail: g.heBlocked
            ? "HE race cannot use Stargates"
            : g.selfGate
              ? "Stargate points to origin planet"
              : g.missingOriginGate
                ? "Stargate jump aborted: no Starbase gate at origin"
                : "Stargate jump aborted: destination has no Starbase gate",
          target: { type: "fleet", id: fl.id },
        });
      } else if (g.vanishes || g.anyDesignCrushed) {
        alerts.push({
          severity: "danger",
          label: fl.name,
          detail: g.vanishes
            ? "Stargate jump >5× range — fleet will vanish!"
            : "Stargate mass >5× limit — heavy ships will be crushed!",
          target: { type: "fleet", id: fl.id },
        });
      } else if (g.maxOverloadPct > 0 || g.dumpsCargo) {
        alerts.push({
          severity: "warn",
          label: fl.name,
          detail: g.maxOverloadPct > 0
            ? `Stargate overload: ~${g.maxOverloadPct}% hull armor damage`
            : "Non-IT Stargate jump will dump cargo at origin",
          target: { type: "fleet", id: fl.id },
        });
      }
    }
  }

  // Danger 2: Colonists aboard radiating engine fleet
  for (const fl of ownedFleets) {
    if ((fl.cargo_colonists || 0) > 0 && fleetHasRadiatingEngine(gameState, fl)) {
      alerts.push({
        severity: "danger",
        label: fl.name,
        detail: `Radiating engine kills 50% of ${fl.cargo_colonists.toLocaleString()} colonists/yr`,
        target: { type: "fleet", id: fl.id },
      });
    }
  }

  // Colony checks: overdriven packet -> own world, blocked ship/packet queue, overcrowding, idle
  const idlePlanets = [];
  const newColonySet = new Set(newColonyIds);
  for (const p of ownedPlanets) {
    const q = effectivePlanetQueue(gameState, p);
    const hasManualSb = q.some((it) => parseQueueKind(it.kind).type === "Starbase");
    let sbScheduled = Boolean(p.starbase);
    let drvW = p.starbase ? statsMap[String(p.starbase)]?.driver_warp || 0 : 0;
    const [pktDest, pktWarp] = effectivePlanetPacketOrder(gameState, p);
    const minDrvW = drvW > 0 ? Math.min(drvW, 5) : 0;
    const effPktW = drvW > 0
      ? pktWarp > 0
        ? Math.max(minDrvW, Math.min(drvW + 3, pktWarp))
        : drvW
      : 0;

    for (const it of q) {
      const parsed = parseQueueKind(it.kind);
      if (parsed.type === "Starbase") {
        sbScheduled = true;
        drvW = Math.max(drvW, statsMap[String(parsed.designId)]?.driver_warp || 0);
      }
      if (parsed.type === "Ship" && !sbScheduled && !hasManualSb) {
        alerts.push({
          severity: "warn",
          label: p.name,
          detail: "Ship queued with no Starbase in orbit",
          target: { type: "planet", id: p.id },
        });
        break;
      }
      if (parsed.isPacket) {
        if (drvW <= 0) {
          alerts.push({
            severity: "warn",
            label: p.name,
            detail: "Packet queued without a Mass Driver Starbase",
            target: { type: "planet", id: p.id },
          });
          break;
        } else if (!pktDest) {
          alerts.push({
            severity: "warn",
            label: p.name,
            detail: "Packet queued with no launch destination",
            target: { type: "planet", id: p.id },
          });
          break;
        }
        const ownDest = ownedById.get(pktDest);
        if (ownDest) {
          const rcvDrv = ownDest.starbase ? statsMap[String(ownDest.starbase)]?.driver_warp || 0 : 0;
          if (effPktW > rcvDrv) {
            alerts.push({
              severity: "danger",
              label: p.name,
              detail: `Packet W${effPktW} exceeds ${ownDest.name} Driver W${rcvDrv} (kinetic impact!)`,
              target: { type: "planet", id: p.id },
            });
            break;
          }
        }
      }
    }

    const rep = reportsById.get(p.id);
    const maxPop = rep?.max_pop ?? 0;
    if (maxPop > 0 && p.population >= maxPop) {
      const capPct = Math.round((p.population / maxPop) * 100);
      alerts.push({
        severity: "warn",
        label: p.name,
        detail: `${capPct}% capacity — crowded (${capPct > 100 ? "losing pop" : "0% growth"})`,
        target: { type: "planet", id: p.id },
      });
    }
    if (isPlanetIdle(gameState, p) && !newColonySet.has(p.id)) {
      idlePlanets.push(p);
    }
  }

  // Idle colony ships (high value warn) & remaining idle fleets summary
  const idleOtherFleets = [];
  for (const fl of ownedFleets) {
    if (!isFleetIdle(gameState, fl)) continue;
    if (fleetCanColonize(gameState, fl)) {
      alerts.push({
        severity: "warn",
        label: fl.name,
        detail: `Idle colonizer (${(fl.cargo_colonists || 0).toLocaleString()} col aboard)`,
        target: { type: "fleet", id: fl.id },
      });
    } else {
      idleOtherFleets.push(fl);
    }
  }

  // Info: unviewed current-turn battles + idle colonies + idle fleet summary
  const replays = view.recent_replays || [];
  if (replays.length > 0) {
    alerts.push({
      severity: "info",
      label: `${replays.length} Battle Replay${replays.length > 1 ? "s" : ""}`,
      detail: "Current turn 10×10 tactical VCR ready",
      target: { type: "vcr", index: 0 },
    });
  }
  if (newColonyIds.length > 0) {
    alerts.push({
      severity: "info",
      label: newColonyIds.length === 1 ? "New colony" : `${newColonyIds.length} new colonies`,
      detail: "Nothing to build yet",
      target: { type: "new_colonies" },
    });
  }
  const showIdleCap = idlePlanets.length > 6 ? 5 : idlePlanets.length;
  for (let i = 0; i < showIdleCap; i++) {
    const p = idlePlanets[i];
    alerts.push({
      severity: "info",
      label: p.name,
      detail: "Idle build queue (100% net res -> Research)",
      target: { type: "planet", id: p.id },
    });
  }
  if (idlePlanets.length > 6) {
    alerts.push({
      severity: "info",
      label: `+${idlePlanets.length - 5} more idle colonies`,
      detail: "Open Planet tab -> Idle filter",
      target: { type: "planet_idle_filter", id: idlePlanets[5].id },
    });
  }
  if (idleOtherFleets.length > 0) {
    alerts.push({
      severity: "info",
      label: `${idleOtherFleets.length} Idle Fleet${idleOtherFleets.length > 1 ? "s" : ""}`,
      detail: `e.g. ${idleOtherFleets[0].name}`,
      keyHint: "press N to cycle",
      target: { type: "fleet", id: idleOtherFleets[0].id },
    });
  }

  const order = { danger: 0, warn: 1, info: 2 };
  alerts.sort((a, b) => (order[a.severity] ?? 9) - (order[b.severity] ?? 9));
  let dangerCount = 0;
  let warnCount = 0;
  let infoCount = 0;
  for (const al of alerts) {
    if (al.severity === "danger") dangerCount++;
    else if (al.severity === "warn") warnCount++;
    else infoCount++;
  }
  return { alerts, dangerCount, warnCount, infoCount };
}

/** Deterministically filters a bot's match history by mode and optional 0-game failed/cancelled runs. */
export function filterBotSeriesHistory(
  seriesList,
  { hideEmptyFailed = true, modeFilter = "all" } = {}
) {
  const rows = Array.isArray(seriesList) ? seriesList : [];
  const modeMatched = rows.filter((s) => {
    const mode = String(s?.mode || "");
    if (modeFilter === "league_1v1") return mode === "league_1v1";
    if (modeFilter === "gauntlet") {
      return mode === "calibration" || mode.startsWith("gauntlet_");
    }
    return true;
  });
  let hiddenEmptyCount = 0;
  const visible = [];
  for (const s of modeMatched) {
    const isEmptyFailed =
      Number(s?.games_completed || 0) === 0 &&
      ["failed", "cancelled", "abandoned"].includes(String(s?.status || ""));
    if (hideEmptyFailed && isEmptyFailed) {
      hiddenEmptyCount++;
      continue;
    }
    visible.push(s);
  }
  return { visible, hiddenEmptyCount };
}

/** Computes previous/next/first battle turn pointers along a timeline branchPath. */
export function findBattleNavigation(branchPath, currentTurnId) {
  const path = Array.isArray(branchPath) ? branchPath : [];
  const battleIndices = [];
  for (let i = 0; i < path.length; i++) {
    const n = path[i];
    if (Boolean(n?.has_battles || Number(n?.battle_count || 0) > 0)) {
      battleIndices.push(i);
    }
  }
  const curIdx = path.findIndex((n) => n?.id === currentTurnId);
  const firstIdx = battleIndices.length ? battleIndices[0] : -1;
  let prevIdx = -1;
  let nextIdx = -1;
  for (const bi of battleIndices) {
    if (curIdx >= 0 && bi < curIdx) prevIdx = bi;
    if (curIdx >= 0 && bi > curIdx && nextIdx < 0) nextIdx = bi;
  }
  return {
    battleCount: battleIndices.length,
    firstBattleId: firstIdx >= 0 ? path[firstIdx].id : null,
    firstBattleYear: firstIdx >= 0 ? path[firstIdx].year : null,
    prevBattleId: prevIdx >= 0 ? path[prevIdx].id : null,
    prevBattleYear: prevIdx >= 0 ? path[prevIdx].year : null,
    nextBattleId: nextIdx >= 0 ? path[nextIdx].id : null,
    nextBattleYear: nextIdx >= 0 ? path[nextIdx].year : null,
    currentHasBattles: curIdx >= 0 && battleIndices.includes(curIdx),
  };
}

/** Steps currentTurnId by delta within branchPath, clamping to bounds and returning null if unchanged. */
export function findStepTurnId(branchPath, currentTurnId, delta) {
  const path = Array.isArray(branchPath) ? branchPath : [];
  if (!path.length) return null;
  const curIdx = path.findIndex((n) => n?.id === currentTurnId);
  if (curIdx < 0) return null;
  const nextIdx = Math.max(0, Math.min(path.length - 1, curIdx + Number(delta || 0)));
  if (nextIdx === curIdx) return null;
  return path[nextIdx].id;
}

const HULL_ABBREV = {
  Dreadnought: "DN",
  Battleship: "BB",
  BattleCruiser: "BC",
  Cruiser: "CA",
  Destroyer: "DD",
  Frigate: "FF",
  Rogue: "RG",
  Privateer: "PV",
  Bomber: "BM",
  B17: "B17",
  StealthBomber: "SB",
  B52: "B52",
  Scout: "SC",
  ColonyShip: "CS",
  MiniColonyShip: "MC",
  SmallFreighter: "SF",
  MediumFreighter: "MF",
  LargeFreighter: "LF",
  SuperFreighter: "XF",
  FuelTransport: "FT",
  SuperFuelXport: "XFT",
  MidgetMiner: "MM",
  MiniMiner: "mM",
  Miner: "MN",
  MaxiMiner: "MX",
  UltraMiner: "UM",
  MiniMineLayer: "ML",
  SuperMineLayer: "SML",
};

/** Computes omniscient per-empire head-to-head telemetry snapshot (null on single-empire POV). */
export function computeHeadToHeadSnapshot(gameState, _catalog = null) {
  if (!gameState?.spectator_omniscient || !gameState?.omniscient) return null;
  const omni = gameState.omniscient;
  const empiresMap = omni.empires || {};
  const planets = Array.isArray(omni.planets) ? omni.planets : [];
  const fleets = Array.isArray(omni.fleets) ? omni.fleets : [];
  const statsByEmp = omni.design_stats_by_empire || {};
  const specMetaById = new Map(
    (gameState.spectator_empires || []).map((se) => [Number(se.id), se])
  );

  const empireIds = Object.keys(empiresMap)
    .map((k) => Number(k))
    .filter((id) => Number.isFinite(id))
    .sort((a, b) => a - b);

  return empireIds.map((eid) => {
    const emp = empiresMap[String(eid)] || empiresMap[eid];
    const specMeta = specMetaById.get(eid);
    const designById = new Map((emp?.designs || []).map((d) => [Number(d.id), d]));
    const empStats = statsByEmp[String(eid)] || statsByEmp[eid] || {};

    let ownedPlanets = 0;
    let starbases = 0;
    let pop = 0;
    let factories = 0;
    let mines = 0;
    let fallbackResYr = 0;
    for (const p of planets) {
      if (Number(p?.owner) !== eid) continue;
      ownedPlanets++;
      if (p?.starbase != null) starbases++;
      pop += Number(p?.population || 0);
      factories += Number(p?.factories || 0);
      mines += Number(p?.mines || 0);
      const eff = Number(emp?.race?.factory_output ?? 10);
      fallbackResYr +=
        Math.floor(Number(p?.population || 0) / 1000) +
        Math.floor((Number(p?.factories || 0) * eff) / 10);
    }
    const resYr = Number.isFinite(Number(specMeta?.annual_resources))
      ? Number(specMeta.annual_resources)
      : fallbackResYr;

    const t = emp?.tech || {};
    const e = Number(t.energy || 0);
    const w = Number(t.weapons || 0);
    const pr = Number(t.propulsion || 0);
    const c = Number(t.construction || 0);
    const el = Number(t.electronics || 0);
    const b = Number(t.biotechnology || 0);
    const techSum = e + w + pr + c + el + b;
    const techStr = `E${e} W${w} P${pr} C${c} El${el} B${b}`;

    const hullAgg = new Map();
    let totalShips = 0;
    for (const fl of fleets) {
      if (Number(fl?.owner) !== eid) continue;
      const shipsObj = fl?.ships || {};
      for (const [didStr, rawCnt] of Object.entries(shipsObj)) {
        const cnt = Number(rawCnt || 0);
        if (cnt <= 0) continue;
        totalShips += cnt;
        const did = Number(didStr);
        const design = designById.get(did);
        const hull = String(design?.hull || "Unknown");
        const st = empStats[didStr] || empStats[did] || null;
        const isCombat = Boolean(
          (Array.isArray(st?.weapons) && st.weapons.length > 0) ||
            Number(st?.bomb_power || 0) > 0 ||
            Number(st?.bomb_smart_pop || 0) > 0
        );
        const prev = hullAgg.get(hull) || { hull, count: 0, isCombat: false };
        prev.count += cnt;
        if (isCombat) prev.isCombat = true;
        hullAgg.set(hull, prev);
      }
    }
    const sortedHulls = [...hullAgg.values()].sort((a, b) => {
      if (a.isCombat !== b.isCombat) return a.isCombat ? -1 : 1;
      if (b.count !== a.count) return b.count - a.count;
      return a.hull.localeCompare(b.hull);
    });
    const hullSummary = sortedHulls
      .slice(0, 4)
      .map((h) => `${h.count} ${HULL_ABBREV[h.hull] || h.hull}`)
      .join(" • ");

    return {
      id: eid,
      name: specMeta?.name || emp?.name || `Empire ${eid}`,
      prt: specMeta?.prt_label || String(emp?.race?.prt || ""),
      planets: ownedPlanets,
      starbases,
      pop,
      factories,
      mines,
      resYr,
      techSum,
      techStr,
      totalShips,
      hullSummary: hullSummary || "—",
    };
  });
}
