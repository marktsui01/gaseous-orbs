import {
  api,
  arenaShareUrl,
  armTwoClickConfirm,
  buildTimelineNavigation,
  canTogglePublicSpectate,
  chartIconSvg,
  computeHeadToHeadSnapshot,
  computePreTurnAlerts,
  computeTimelineSparklineBars,
  escHtml,
  estimatedResearchRpYr,
  findBattleNavigation,
  findStepTurnId,
  fleetCanColonize,
  fleetMaxWarp,
  getActiveAuthToken,
  insertWaypointInOrder,
  isFleetIdle,
  isInvasionSuccessLog,
  isOrderWarningLog,
  isPhoneLayout,
  isPlanetIdle,
  isTeammate,
  lastGameStorageKey,
  loadSavedAccounts,
  parseArenaParamsFromSearch,
  parseSpectateGameIdFromSearch,
  removeSavedAccount,
  resolveBattleLocationTarget,
  resolveLogEntryTarget,
  setActiveAuthToken,
  spectateShareUrl,
  timelineViewingNoteHtml,
  upsertSavedAccount,
} from "./api.js";
import { ArenaModalController } from "./arena.js";
import { ColonyTemplates, describeTemplate, newColonies, templateForPlanet, templateItemsFrom } from "./colony_template.js";
import { DesignerController } from "./designer.js";
import { describeMapHit } from "./map_touch.js";
import { shipIconSvg, shipLegendHtml, SHIP_TYPES } from "./ship_icons.js";
import { renderInspector, spectatorColonies, spectatorFleets } from "./planet_panel.js";
import { ReportsController } from "./reports.js";
import { DEFAULT_MAP_LAYERS, formatCompactMass, formatCompactPop, StarmapView } from "./starmap.js";
import { RaceWizardController } from "./race_wizard.js";
import { TechTreeController } from "./tech_tree.js";
import { VcrViewerController } from "./vcr_viewer.js";
import { VictoryModalController } from "./victory_modal.js";

function fmtCompactHud(n) {
  const v = Math.round(Number(n || 0));
  if (v >= 1_000_000) return `${(v / 1_000_000).toFixed(1)}M`;
  if (v >= 10_000) return `${Math.round(v / 1000)}k`;
  if (v >= 1_000) return `${(v / 1000).toFixed(1)}k`;
  return String(v);
}

const TEXT_SCALES = [85, 100, 115, 130];
const MAP_SIZE_LABELS = { small: "Small", normal: "Normal", large: "Large" };
const MAP_SIZES = {
  text: { label: "Map text", scale: { small: 0.78, normal: 1, large: 1.22 } },
  icons: { label: "Map icons", scale: { small: 0.68, normal: 1, large: 1.3 } },
};
const THEMES = ["soft", "warm", "classic"];
const THEME_LABELS = { soft: "Soft", warm: "Warm", classic: "Classic" };
const SCANNER_MODES = ["coverage", "selected", "off"];
const SCANNER_LABELS = { coverage: "Scanners", selected: "Scan: Sel", off: "Scan: Off" };
const UNIVERSE_SIZE_PRESETS = {
  tiny: { label: "Tiny", w: 400, h: 400, counts: { sparse: 24, normal: 32, dense: 48, packed: 64 } },
  small: { label: "Small", w: 800, h: 800, counts: { sparse: 60, normal: 96, dense: 140, packed: 192 } },
  medium: { label: "Medium", w: 1200, h: 1200, counts: { sparse: 135, normal: 216, dense: 300, packed: 432 } },
  large: { label: "Large", w: 1600, h: 1600, counts: { sparse: 240, normal: 384, dense: 540, packed: 720 } },
  huge: { label: "Huge", w: 2000, h: 2000, counts: { sparse: 380, normal: 600, dense: 800, packed: 960 } },
};

function loadSavedMapLayers() {
  try {
    const raw = localStorage.getItem("stars_map_layers_v1");
    if (!raw) return { ...DEFAULT_MAP_LAYERS };
    const parsed = JSON.parse(raw);
    return Object.fromEntries(Object.keys(DEFAULT_MAP_LAYERS).map((key) => [key, parsed[key] !== false]));
  } catch {
    return { ...DEFAULT_MAP_LAYERS };
  }
}

const state = {
  catalog: null,
  gameState: null,
  activeTab: "planet",
  selection: { type: null, id: null },
  lastPlanetId: null,
  planetFilter: "all",
  fleetFilter: "all",
  planetSearchQuery: "",
  fleetSearchQuery: "",
  orbitSelectedFleetIds: new Set(),
  unreadLogWarnings: 0,
  mobileSheet: "closed",
  scannedFleet: null,
  saveTimer: null,
  saveChain: Promise.resolve(),
  saveSeq: 0,
  mutating: false,
  prevFocus: null,
  planetDesignMemory: new Map(),
  queueTemplate: [],
  splitDetailsOpen: false,
  mobileQueueX10: false,
  pickerOpen: false,
  lastMobileQueueViewport: false,
  cargoDraft: null,
  textScale: Number(localStorage.getItem("stars_text_scale") || 100),
  theme: localStorage.getItem("stars_theme") || "soft",
  scannerMode: localStorage.getItem("stars_scanner_mode") || "coverage",
  mapLayers: loadSavedMapLayers(),
  mapSizes: {
    text: localStorage.getItem("stars_map_text_size"),
    icons: localStorage.getItem("stars_map_icon_size"),
  },
  historyNodes: [],
  historyGameId: null,
  historyPov: null,
  historyReqSeq: 0,
  preferredBranch: null,
  timelineMetric: "kt",
  timelineFilter: "all",
  timelineExpandedTurnId: null,
  turnReplaysCache: new Map(),
  loadingTurnVcrKey: null,
  checkingOut: false,
  replayActive: false,
  replayPaused: false,
  replayScrubbing: false,
  replayTimer: null,
  replaySpeedMs: 800,
  replayOriginTurnId: null,
  replayOriginBranch: null,
  renamingBranch: null,
  resolvingTurn: false,
  lastAlertsDigest: null,
  syncText: "Ready",
  authUser: null,
  authToken: null,
  authModalMode: "register",
  accountTokenRevealed: false,
  authBusy: false,
  lobbyState: null,
  lobbyPollTimer: null,
  lobbyRaceOpen: false,
  lobbyMapOpen: false,
  lobbyConfigDirty: false,
  lobbyConfigTimer: null,
  lobbyMapSaveState: "",
  lobbyRaceDirty: false,
  lobbyRaceTimer: null,
  lobbyRaceSaveState: "",
  lobbyStarting: false,
  lobbyBusy: false,
  lobbyPendingOps: 0,
  lobbyQueue: Promise.resolve(),
  mpPollTimer: null,
  mpPollBusy: false,
  wasmPollTimer: null,
  wasmPollBusy: false,
  playableWasmBots: [],
  arenaWorkerEnabled: false,
  gamesModalTab: "my",
  renamingGameId: null,
  publicFilterStatus: "all",
  publicFilterType: "all",
  publicGamesLoading: false,
  spectatorGameId: null,
  spectatorArena: null,
  spectatorPov: "omniscient",
  spectatorFocusEmpireId: 1,
  spectatorListFilter: "all",
  spectatorFollowLive: false,
  spectatorPollTimer: null,
  spectatorPollBusy: false,
  spectatorPendingLatest: null,
  spectatorNavSeq: 0,
  spectatorCheckoutAbort: null,
  prefetchAbort: null,
  prefetchInFlightKey: null,
  spectatorTurnCache: new Map(),
  spectatorCompareOpen: false,
};

const els = {
  hudGameName: document.getElementById("hud-game-name"),
  hudPublicBadge: document.getElementById("hud-public-badge"),
  mobPublicBadge: document.getElementById("mob-public-badge"),
  hudResearchBox: document.getElementById("hud-research-box"),
  hudSpectatorBox: document.getElementById("hud-spectator-box"),
  hudArenaGameSelect: document.getElementById("hud-arena-game-select"),
  hudSpectatorPov: document.getElementById("hud-spectator-pov"),
  btnSpectatorCompare: document.getElementById("btn-spectator-compare"),
  hudSpectatorFollowWrap: document.getElementById("hud-spectator-follow-wrap"),
  hudSpectatorFollow: document.getElementById("hud-spectator-follow"),
  btnSpectatorCopyLink: document.getElementById("btn-spectator-copy-link"),
  btnSpectatorScores: document.getElementById("btn-spectator-scores"),
  btnSpectatorExit: document.getElementById("btn-spectator-exit"),
  mobileSpectatorBar: document.getElementById("mobile-spectator-bar"),
  mobBarSpectatorBadge: document.getElementById("mob-bar-spectator-badge"),
  mobBarSpectatorPov: document.getElementById("mob-bar-spectator-pov"),
  btnMobBarSpectatorExit: document.getElementById("btn-mob-bar-spectator-exit"),
  spectatorNewTurnBanner: document.getElementById("spectator-new-turn-banner"),
  spectatorNewTurnText: document.getElementById("spectator-new-turn-text"),
  btnSpectatorJumpLive: document.getElementById("btn-spectator-jump-live"),
  spectatorCompareStrip: document.getElementById("spectator-compare-strip"),
  mobResearchBox: document.getElementById("mob-research-box"),
  mobSpectatorControls: document.getElementById("mob-spectator-controls"),
  mobArenaGameWrap: document.getElementById("mob-arena-game-wrap"),
  mobArenaGameSelect: document.getElementById("mob-arena-game-select"),
  btnMobSpectatorCompare: document.getElementById("btn-mob-spectator-compare"),
  mobMenuSpectatorPov: document.getElementById("mob-menu-spectator-pov"),
  mobSpectatorFollowWrap: document.getElementById("mob-spectator-follow-wrap"),
  mobSpectatorFollow: document.getElementById("mob-spectator-follow"),
  btnMobSpectatorCopyLink: document.getElementById("btn-mob-spectator-copy-link"),
  btnMobSpectatorExit: document.getElementById("btn-mob-spectator-exit"),
  gamesModalTabs: document.getElementById("games-modal-tabs"),
  gamesTabMy: document.getElementById("games-tab-my"),
  gamesTabNew: document.getElementById("games-tab-new"),
  gamesTabPublic: document.getElementById("games-tab-public"),
  newGamePublicSpectate: document.getElementById("new-game-public-spectate"),
  publicGamesList: document.getElementById("public-games-list"),
  btnRefreshPublicGames: document.getElementById("btn-refresh-public-games"),
  btnAuthWatchPublic: document.getElementById("btn-auth-watch-public"),
  hudStatYear: document.getElementById("hud-stat-year"),
  hudBranchLbl: document.getElementById("hud-branch-lbl"),
  hudYear: document.getElementById("hud-year"),
  btnTurnPrev: document.getElementById("btn-turn-prev"),
  btnTimelineToggle: document.getElementById("btn-timeline-toggle"),
  btnTurnNext: document.getElementById("btn-turn-next"),
  pastTurnBanner: document.getElementById("past-turn-banner"),
  pastTurnText: document.getElementById("past-turn-text"),
  btnJumpLatest: document.getElementById("btn-jump-latest"),
  replayBar: document.getElementById("replay-bar"),
  btnReplayStart: document.getElementById("btn-replay-start"),
  btnReplayPrevBattle: document.getElementById("btn-replay-prev-battle"),
  btnReplayBack5: document.getElementById("btn-replay-back5"),
  btnReplayPlay: document.getElementById("btn-replay-play"),
  btnReplayPrev: document.getElementById("btn-replay-prev"),
  btnReplayNext: document.getElementById("btn-replay-next"),
  btnReplayFwd5: document.getElementById("btn-replay-fwd5"),
  btnReplayNextBattle: document.getElementById("btn-replay-next-battle"),
  replayScrubber: document.getElementById("replay-scrubber"),
  replayStatus: document.getElementById("replay-status"),
  btnReplaySpeed: document.getElementById("btn-replay-speed"),
  btnReplayVcr: document.getElementById("btn-replay-vcr"),
  btnReplayStay: document.getElementById("btn-replay-stay"),
  btnReplayExit: document.getElementById("btn-replay-exit"),
  timelineModalBody: document.getElementById("timeline-modal-body"),
  hudPlanets: document.getElementById("hud-planets"),
  hudPop: document.getElementById("hud-pop"),
  hudShips: document.getElementById("hud-ships"),
  hudRes: document.getElementById("hud-res"),
  hudVictoryBadge: document.getElementById("hud-victory-badge"),
  hudResearchField: document.getElementById("hud-research-field"),
  hudResearchPct: document.getElementById("hud-research-pct"),
  hudResearchPctVal: document.getElementById("hud-research-pct-val"),
  hudResearchProgress: document.getElementById("hud-research-progress"),
  hudSyncStatus: document.getElementById("hud-sync-status"),
  btnHudAlerts: document.getElementById("btn-hud-alerts"),
  hudAlertsPopover: document.getElementById("hud-alerts-popover"),
  mobAlertsList: document.getElementById("mob-alerts-list"),
  vcrCountBadge: document.getElementById("vcr-count-badge"),
  techLogWarnBadge: document.getElementById("tech-log-warn-badge"),
  mobTechWarnBadge: document.getElementById("mob-tech-warn-badge"),
  mobVcrBadge: document.getElementById("mob-vcr-badge"),
  mobVcrDot: document.getElementById("mobile-vcr-dot"),
  mobSyncStatus: document.getElementById("mob-sync-status"),
  hudMpStatus: document.getElementById("hud-mp-status"),
  btnForceTurn: document.getElementById("btn-force-turn"),
  mobMpControls: document.getElementById("mob-mp-controls"),
  mobMpStatus: document.getElementById("mob-mp-status"),
  btnMobForceTurn: document.getElementById("btn-mob-force-turn"),
  mobStatsGrid: document.getElementById("mob-stats-grid"),
  mobResearchField: document.getElementById("mob-research-field"),
  mobResearchPct: document.getElementById("mob-research-pct"),
  mobResearchPctVal: document.getElementById("mob-research-pct-val"),
  mobResearchProgress: document.getElementById("mob-research-progress"),
  btnMobTextScale: document.getElementById("btn-mob-text-scale"),
  btnMobTheme: document.getElementById("btn-mob-theme"),
  inspectorDock: document.querySelector(".inspector-dock"),
  mobileSheetTitle: document.getElementById("mobile-sheet-title"),
  btnSheetExpand: document.getElementById("btn-sheet-expand"),
  mobilePlotBanner: document.getElementById("mobile-plot-banner"),
  mobilePlotLabel: document.getElementById("mobile-plot-label"),
  inspectorContent: document.getElementById("inspector-content"),
  inspectorScroll: document.getElementById("inspector-scroll"),
  btnEndTurn: document.getElementById("btn-end-turn"),
  btnPlotMode: document.getElementById("btn-plot-mode"),
  btnToggleScanners: document.getElementById("btn-toggle-scanners"),
  btnRulerMode: document.getElementById("btn-ruler-mode"),
  mapOverlayMode: document.getElementById("map-overlay-mode"),
  btnMapLayers: document.getElementById("btn-map-layers"),
  mapLayersPopover: document.getElementById("map-layers-popover"),
  layerMinefields: document.getElementById("layer-minefields"),
  layerFriendlyFleets: document.getElementById("layer-friendly-fleets"),
  layerEnemyFleets: document.getElementById("layer-enemy-fleets"),
  layerPatrolZones: document.getElementById("layer-patrol-zones"),
  layerIdleFleets: document.getElementById("layer-idle-fleets"),
  layerShipTypes: document.getElementById("layer-ship-types"),
  btnTextScale: document.getElementById("btn-text-scale"),
  btnTheme: document.getElementById("btn-theme"),
  savedGamesList: document.getElementById("saved-games-list"),
  btnAccount: document.getElementById("btn-account"),
  btnMobAccount: document.getElementById("btn-mob-account"),
  gamesAccountLabel: document.getElementById("games-account-label"),
  btnGamesSwitchAccount: document.getElementById("btn-games-switch-account"),
  authModalTitle: document.getElementById("auth-modal-title"),
  btnAuthClose: document.getElementById("btn-auth-close"),
  authModeTabs: document.getElementById("auth-mode-tabs"),
  btnAuthTabChoose: document.getElementById("btn-auth-tab-choose"),
  btnAuthTabRegister: document.getElementById("btn-auth-tab-register"),
  btnAuthTabLogin: document.getElementById("btn-auth-tab-login"),
  authErrorBanner: document.getElementById("auth-error-banner"),
  authPanelChoose: document.getElementById("auth-panel-choose"),
  authSavedAccountsList: document.getElementById("auth-saved-accounts-list"),
  authPanelRegister: document.getElementById("auth-panel-register"),
  authRegisterForm: document.getElementById("auth-register-form"),
  authRegisterUsername: document.getElementById("auth-register-username"),
  btnAuthRegisterSubmit: document.getElementById("btn-auth-register-submit"),
  authPanelLogin: document.getElementById("auth-panel-login"),
  authLoginForm: document.getElementById("auth-login-form"),
  authLoginToken: document.getElementById("auth-login-token"),
  btnAuthLoginSubmit: document.getElementById("btn-auth-login-submit"),
  authPanelCreated: document.getElementById("auth-panel-created"),
  authCreatedUsername: document.getElementById("auth-created-username"),
  authCreatedTokenValue: document.getElementById("auth-created-token-value"),
  btnAuthCopyCreatedToken: document.getElementById("btn-auth-copy-created-token"),
  btnAuthContinue: document.getElementById("btn-auth-continue"),
  accountCurrentUsername: document.getElementById("account-current-username"),
  btnAccountSignout: document.getElementById("btn-account-signout"),
  accountTokenDisplay: document.getElementById("account-token-display"),
  btnAccountToggleToken: document.getElementById("btn-account-toggle-token"),
  btnAccountCopyToken: document.getElementById("btn-account-copy-token"),
  btnAccountAddRegister: document.getElementById("btn-account-add-register"),
  btnAccountAddLogin: document.getElementById("btn-account-add-login"),
  accountSavedList: document.getElementById("account-saved-list"),
  gamesRaceWizardHost: document.getElementById("games-race-wizard-host"),
  raceWizardRoot: document.getElementById("race-wizard-root"),
  btnCreateMpLobby: document.getElementById("btn-create-mp-lobby"),
  joinInviteCode: document.getElementById("join-invite-code"),
  btnJoinLobby: document.getElementById("btn-join-lobby"),
  lobbyTitle: document.getElementById("lobby-title"),
  lobbyInviteRow: document.getElementById("lobby-invite-row"),
  lobbyInviteCode: document.getElementById("lobby-invite-code"),
  btnLobbyCopyCode: document.getElementById("btn-lobby-copy-code"),
  btnLobbyRegenCode: document.getElementById("btn-lobby-regen-code"),
  lobbyStatusNote: document.getElementById("lobby-status-note"),
  lobbyMapPanel: document.getElementById("lobby-map-panel"),
  lobbyMapSaveState: document.getElementById("lobby-map-save-state"),
  btnLobbyToggleMap: document.getElementById("btn-lobby-toggle-map"),
  lobbyMapSummary: document.getElementById("lobby-map-summary"),
  lobbyMapEditor: document.getElementById("lobby-map-editor"),
  lobbyCfgName: document.getElementById("lobby-cfg-name"),
  lobbyCfgSize: document.getElementById("lobby-cfg-size"),
  lobbyCfgDensity: document.getElementById("lobby-cfg-density"),
  lobbyCfgPlanets: document.getElementById("lobby-cfg-planets"),
  lobbyCfgNameTheme: document.getElementById("lobby-cfg-name-theme"),
  lobbyCfgSeed: document.getElementById("lobby-cfg-seed"),
  lobbyCfgPublicScores: document.getElementById("lobby-cfg-public-scores"),
  lobbyCfgPublicSpectate: document.getElementById("lobby-cfg-public-spectate"),
  lobbyCfgWormholes: document.getElementById("lobby-cfg-wormholes"),
  lobbyCfgMysteryTrader: document.getElementById("lobby-cfg-mystery-trader"),
  newGameWormholes: document.getElementById("new-game-wormholes"),
  newGameMysteryTrader: document.getElementById("new-game-mystery-trader"),
  lobbyTeamsSummary: document.getElementById("lobby-teams-summary"),
  btnLobbyAddHuman: document.getElementById("btn-lobby-add-human"),
  btnLobbyAddSeat: document.getElementById("btn-lobby-add-seat"),
  lobbySeatsList: document.getElementById("lobby-seats-list"),
  lobbyMyRaceLabel: document.getElementById("lobby-my-race-label"),
  lobbyRaceSaveState: document.getElementById("lobby-race-save-state"),
  btnLobbyToggleRace: document.getElementById("btn-lobby-toggle-race"),
  btnLobbySaveRace: document.getElementById("btn-lobby-save-race"),
  lobbyRaceWizardBox: document.getElementById("lobby-race-wizard-box"),
  lobbyError: document.getElementById("lobby-error"),
  btnLobbyReady: document.getElementById("btn-lobby-ready"),
  btnLobbyStart: document.getElementById("btn-lobby-start"),
  btnLobbyLeave: document.getElementById("btn-lobby-leave"),
  btnLobbyDelete: document.getElementById("btn-lobby-delete"),
  btnLobbyClose: document.getElementById("btn-lobby-close"),
  toastContainer: document.getElementById("toast-container"),
};

// A phone held sideways: larger models are wider than 860px there but still under 480px tall.
// Keep in step with the @media queries in styles.css, like isPhoneLayout.
const PHONE_LANDSCAPE_QUERY = "(max-width: 960px) and (max-height: 480px) and (orientation: landscape)";
const PHONE_TEXT_SCALES = { 85: 1, 100: 1, 115: 1.12, 130: 1.25 };

/** Sideways, height is scarce and the top bar has a gap: Find, View and Tools go there if they fit. */
function placeMapToolbar() {
  const toolbar = document.getElementById("map-toolbar");
  const shown = (side) => [...document.querySelectorAll(`.${side} > :not(#btn-end-turn)`)].filter((el) => el.offsetWidth > 0);
  const sideways = window.matchMedia(PHONE_LANDSCAPE_QUERY).matches;
  // The bar and the toolbar are both away while a panel is open sideways
  if (sideways && document.body.classList.contains("mobile-sheet-open")) return;
  const from = sideways ? Math.max(0, ...shown("hud-left").map((el) => el.getBoundingClientRect().right)) + 8 : 0;
  const to = sideways ? Math.min(window.innerWidth, ...shown("hud-right").map((el) => el.getBoundingClientRect().left)) - 8 : 0;
  const fits = to - from >= 150;
  toolbar.classList.toggle("in-hud", fits);
  toolbar.classList.toggle("in-hud-tight", fits && to - from < 290);
  toolbar.style.setProperty("--hud-gap-left", `${from}px`);
  toolbar.style.setProperty("--hud-gap-right", `${window.innerWidth - to}px`);
}

/** Phones: nothing but the map, until something on it is opened. */
function setMapFull(full) {
  document.body.classList.toggle("map-full", full);
  const btn = document.getElementById("btn-map-full");
  btn?.classList.toggle("active", full);
  btn?.setAttribute("aria-pressed", String(full));
  setMapToolsOpen(false);
  syncMapLayout();
  starmap.resize();
  starmap.fitGalaxy();
}

/** Tells the map how to draw itself and which part of it panels leave visible. */
function syncMapLayout() {
  if (!starmap) return;
  const phone = isPhoneLayout();
  starmap.setCompact(phone, PHONE_TEXT_SCALES[state.textScale] || 1);
  placeMapToolbar();
  const canvas = document.getElementById("starmap-canvas")?.getBoundingClientRect();
  if (!phone || !canvas) {
    starmap.setInsets();
    return;
  }
  const sideways = window.matchMedia(PHONE_LANDSCAPE_QUERY).matches;
  const open = (state.mobileSheet || "closed") !== "closed";
  if (sideways) {
    // Too short to spare any height; the sheet covers the right-hand side instead
    const dockW = els.inspectorDock?.offsetWidth || 0;
    starmap.setInsets({ right: open ? Math.min(dockW, canvas.width * 0.6) : 0 });
  } else if (open) {
    // The toolbar and zoom buttons are hidden while the sheet is up
    const sheetTop = window.innerHeight / 2 - (document.getElementById("mobile-bottom-nav")?.offsetHeight || 0);
    starmap.setInsets({ bottom: Math.max(0, canvas.bottom - canvas.top - Math.max(120, sheetTop - canvas.top)) });
  } else {
    const toolbarH = document.getElementById("map-toolbar")?.offsetHeight || 0;
    starmap.setInsets({ top: document.body.classList.contains("map-full") ? 0 : toolbarH + 8, bottom: 60 });
  }
}

function setMobileSheet(mode) {
  const valid = mode === "half" || mode === "full" ? mode : "closed";
  const [opens, closes] = [state.mobileSheet === "closed" && valid !== "closed", state.mobileSheet !== "closed" && valid === "closed"];
  const fitted = starmap.isFitted();
  const centered = starmap.isWhereCentered();
  if (opens) {
    state.mapBeforeSheet = { x: starmap.camX, y: starmap.camY, scale: starmap.scale, fitted };
    starmap.centered = null;
  }
  state.mobileSheet = valid;
  applyMobileSheetState();
  if (closes && isPhoneLayout()) restoreMapAfterSheet(fitted, centered);
  closeMapChooser();
}

/** A panel pushes the map aside to show its subject. Undo that, unless the player has moved the map since. */
function restoreMapAfterSheet(fitted, centered) {
  const before = state.mapBeforeSheet;
  if (!before || (!fitted && !centered)) return;
  if (fitted || before.fitted) {
    starmap.fitGalaxy();
    return;
  }
  starmap.camX = before.x;
  starmap.camY = before.y;
  starmap.scale = before.scale;
  starmap.render();
  revealSheetSubject();
}

function applyMobileSheetState() {
  const sheet = state.mobileSheet || "closed";
  if (els.inspectorDock) {
    els.inspectorDock.setAttribute("data-sheet", sheet);
  }
  const showPlot = isPhoneLayout() && Boolean(starmap?.plotMode) && state.selection.type === "fleet";
  document.body.classList.toggle("mobile-sheet-open", sheet !== "closed");
  document.body.classList.toggle("mobile-plot-active", showPlot);
  // Bars come and go with the panel, which changes the map's size
  if (isPhoneLayout()) starmap.resizeInPlace();
  syncMapLayout();
  if (els.btnSheetExpand) {
    els.btnSheetExpand.textContent = sheet === "full" ? "▼" : "▲";
    els.btnSheetExpand.setAttribute("aria-label", sheet === "full" ? "Shrink panel to half" : "Expand panel");
  }
  const activeNav = sheet === "closed" ? "map" : state.activeTab;
  document.querySelectorAll("[data-mobile-nav]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.mobileNav === activeNav);
  });
  renderSheetHeader();
  if (els.mobilePlotBanner) {
    els.mobilePlotBanner.classList.toggle("hidden", !showPlot);
    if (showPlot && els.mobilePlotLabel) {
      const fl = state.gameState?.view?.owned_fleets?.find((f) => f.id === state.selection.id);
      els.mobilePlotLabel.textContent = fl
        ? `Tap stars or space to plot: ${fl.name}`
        : "Tap stars or space to plot waypoint";
    }
  }
}

/** What the sheet's ‹ › buttons step through: your planets or your fleets, and the one showing. */
function sheetPicker() {
  const view = state.gameState?.view;
  if (!view || state.activeTab === "tech") return null;
  const { type, id } = state.selection;
  const isFleet = state.activeTab === "fleet";
  const omni = state.gameState.spectator_omniscient;
  const listFilter = state.spectatorListFilter ?? "all";
  const items = omni
    ? isFleet
      ? spectatorFleets(state.gameState, listFilter, state.fleetSearchQuery)
      : spectatorColonies(state.gameState, listFilter, state.planetSearchQuery)
    : (isFleet ? view.owned_fleets : view.owned_planets) || [];
  const isIdle = isFleet ? isFleetIdle : isPlanetIdle;
  return {
    items,
    // The panels show the first one when nothing of that type is selected
    currentId: isFleet && state.scannedFleet ? (omni ? state.scannedFleet.id : null) : type === state.activeTab ? id : items[0]?.id,
    idle: omni ? 0 : items.filter((it) => isIdle(state.gameState, it)).length,
    noun: isFleet ? ["fleet", "fleets"] : ["colony", "colonies"],
    select: isFleet ? (fid) => focusFleet(fid) : (pid) => focusPlanet(pid),
  };
}

function renderSheetHeader() {
  if (!els.mobileSheetTitle) return;
  const view = state.gameState?.view;
  const picker = sheetPicker();
  let title = "Tech & Turn Log";
  if (state.activeTab === "fleet") {
    title = state.scannedFleet?.name || picker?.items.find((f) => f.id === picker.currentId)?.name || "Fleets";
  } else if (state.activeTab === "planet") {
    const pid = state.selection.type === "planet" ? state.selection.id : picker?.currentId ?? state.lastPlanetId;
    title = view?.planet_reports?.find((p) => p.id === pid)?.name || "Colonies";
  }
  els.mobileSheetTitle.textContent = title;
  const sub = document.getElementById("mobile-sheet-sub");
  const count = picker?.items.length || 0;
  const idleTxt = picker?.idle ? ` • ${picker.idle} idle` : "";
  sub.textContent = picker ? `${count} ${picker.noun[count === 1 ? 0 : 1]}${idleTxt} ${state.pickerOpen ? "▴" : "▾"}` : "";
  const toggle = document.getElementById("btn-sheet-picker");
  toggle.disabled = !picker;
  toggle.setAttribute("aria-expanded", picker && state.pickerOpen ? "true" : "false");
  for (const id of ["btn-sheet-prev", "btn-sheet-next"]) {
    const btn = document.getElementById(id);
    btn.classList.toggle("hidden", !picker);
    btn.disabled = count < 2;
  }
}

function stepSheet(step) {
  const picker = sheetPicker();
  if (!picker?.items.length) return;
  const at = picker.items.findIndex((it) => it.id === picker.currentId);
  const next = at < 0 ? (step > 0 ? 0 : picker.items.length - 1) : (at + step + picker.items.length) % picker.items.length;
  // Stepping keeps your place, to compare the same thing across colonies
  state.inspectorSubject = inspectorSubject(picker.items[next].id);
  picker.select(picker.items[next].id);
}

/** Shows on the map whatever the sheet is about. */
function revealSheetSubject() {
  const picker = sheetPicker();
  const view = state.gameState?.view;
  if (state.scannedFleet && state.activeTab === "fleet") revealOnMap(state.scannedFleet);
  else if (state.activeTab === "planet" && state.selection.type === "planet") {
    revealOnMap(view?.planet_reports?.find((p) => p.id === state.selection.id));
  } else revealOnMap(picker?.items.find((it) => it.id === picker.currentId));
}

function setMapToolsOpen(open) {
  document.getElementById("map-toolbar")?.classList.toggle("tools-open", open);
  document.getElementById("btn-map-tools")?.setAttribute("aria-expanded", open ? "true" : "false");
  if (!open) closeLayersPopover();
}

function closeMapChooser() {
  document.getElementById("map-chooser")?.classList.add("hidden");
}

/** Several things sit under the finger: list them and let the player say which. */
function openMapChooser(hits, onPick, { forPlot = false } = {}) {
  const box = document.getElementById("map-chooser");
  const list = document.getElementById("map-chooser-list");
  if (!box || !list) return;
  // An open sheet would cover the list
  if (isPhoneLayout()) setMobileSheet("closed");
  // It also takes the place of the replay controls, and the ships would move on under it
  if (state.replayActive && !state.replayPaused) {
    state.replayPaused = true;
    syncTimelineControls();
  }
  document.getElementById("map-chooser-title").textContent = forPlot ? "Send the fleet to…" : "Which one?";
  list.innerHTML = hits
    .map((hit, idx) => {
      const d = describeMapHit(state.gameState, hit);
      const type = d.icon === "fleet" ? starmap.shipTypeOf([hit.item]) : "unknown";
      const icon =
        d.icon === "fleet"
          ? `<i class="map-choice-ship" aria-hidden="true">${shipIconSvg(type)}</i>`
          : `<i class="map-choice-icon icon-${d.icon}" aria-hidden="true"></i>`;
      const detail = type === "unknown" ? d.detail : `${SHIP_TYPES[type].label} • ${d.detail}`;
      return `<button type="button" class="map-choice tone-${d.tone}" data-choice="${idx}">
        ${icon}
        <span><strong>${escHtml(d.title)}</strong><span class="map-choice-detail">${escHtml(detail)}</span></span>
      </button>`;
    })
    .join("");
  list.querySelectorAll("[data-choice]").forEach((btn) =>
    btn.addEventListener("click", () => {
      closeMapChooser();
      onPick(hits[Number(btn.dataset.choice)]);
    })
  );
  list.scrollTop = 0;
  box.classList.remove("hidden");
}

/** On phones, brings the selected object out from behind the sheet that just opened. */
function revealOnMap(item) {
  if (isPhoneLayout() && item) starmap.ensureVisible(item.x, item.y);
}

function syncMapModeButtons() {
  els.btnPlotMode?.classList.toggle("active", Boolean(starmap.plotMode));
  els.btnRulerMode?.classList.toggle("active", Boolean(starmap.rulerMode));
  applyMobileSheetState();
}

function closeAlertsPopover() {
  els.hudAlertsPopover?.classList.add("hidden");
  els.btnHudAlerts?.setAttribute("aria-expanded", "false");
}

function handleAlertTargetClick(alertItem) {
  const t = alertItem?.target;
  if (!t || !state.gameState) return;
  closeAlertsPopover();
  closeModal("modal-mobile-menu");
  if (t.type === "vcr") {
    openModal("modal-vcr");
    vcrViewer.open(state.gameState?.view?.recent_replays || [], t.index || 0, state.catalog, empireNames());
  } else if (t.type === "new_colonies") {
    openColoniesModal();
  } else if (t.type === "planet") {
    focusPlanet(t.id, { center: true, openSheetHalf: true });
  } else if (t.type === "planet_idle_filter") {
    state.planetFilter = "idle";
    focusPlanet(t.id, { center: true, openSheetHalf: true });
  } else if (t.type === "fleet") {
    focusFleet(t.id, { center: true, openSheetHalf: true });
  }
}

const colonyTemplates = new ColonyTemplates(localStorage);
const colonyTemplateKey = () => [state.authUser?.id ?? 0, state.gameState?.game_id];
const colonyTemplateItems = () => colonyTemplates.items(...colonyTemplateKey());

/** New colonies still waiting for a first build queue. */
function waitingColonies() {
  const gs = state.gameState;
  if (!gs || gs.spectator) return [];
  return newColonies(gs, colonyTemplates.handled(...colonyTemplateKey()));
}

function markColoniesHandled(ids) {
  const owned = state.gameState.view.owned_planets.map((p) => p.id);
  colonyTemplates.markHandled(...colonyTemplateKey(), ids, owned);
}

function saveColonyTemplate(queue) {
  const emp = state.gameState?.view?.empire;
  const items = templateItemsFrom(queue, emp?.designs, emp?.race?.prt === "Ar");
  if (!items.length) return;
  if (!colonyTemplates.save(...colonyTemplateKey(), items)) {
    toast("This browser would not save the template.", true);
    return;
  }
  renderHud();
  renderCurrentInspector();
  const leftOut = items.length < queue.length ? " Ships and packets were left out: a new colony can't build them." : "";
  toast(`Saved for new colonies.${leftOut}`);
}

/** Fills the empty queues among these planets from the template. */
function applyColonyTemplate(planetIds) {
  if (isServerBusy() || isSpectating()) return;
  const gs = state.gameState;
  const queues = gs.view.owned_planets
    .filter((p) => planetIds.includes(p.id) && isPlanetIdle(gs, p))
    .map((p) => [p, templateForPlanet(gs, colonyTemplateItems(), p)])
    .filter(([, queue]) => queue.length);
  if (!queues.length) {
    toast("Nothing in the template can be built there.", true);
    return;
  }
  markColoniesHandled(queues.map(([p]) => p.id));
  updateOrders((orders) => {
    orders.planet_queues = orders.planet_queues || {};
    for (const [p, queue] of queues) orders.planet_queues[String(p.id)] = queue;
  });
  toast(queues.length === 1 ? `${queues[0][0].name} uses your template.` : `${queues.length} colonies use your template.`);
}

function renderColonyCard() {
  const card = document.getElementById("colony-card");
  if (!card) return;
  const colonies = waitingColonies();
  const tl = state.gameState?.timeline;
  const isPast = state.gameState?.mode !== "multi" && tl && !tl.is_leaf;
  const show = colonies.length > 0 && !isPast && !state.replayActive && !state.gameState.viewer_submitted;
  card.classList.toggle("hidden", !show);
  document.body.classList.toggle("colony-card-open", show);
  if (!show) {
    syncToastBottom();
    return;
  }
  const items = colonyTemplateItems();
  const usable = templateForPlanet(state.gameState, items, colonies[0]);
  const one = colonies.length === 1;
  document.getElementById("colony-card-title").textContent = one
    ? `New colony: ${colonies[0].name}`
    : `${colonies.length} new colonies`;
  document.getElementById("colony-card-detail").textContent = usable.length
    ? `Your template: ${describeTemplate(usable, state.gameState.view.empire.designs)}`
    : "Nothing to build yet.";
  const use = document.getElementById("btn-colony-card-use");
  const choose = document.getElementById("btn-colony-card-choose");
  use.textContent = !usable.length ? "Make a template" : one ? "Use template" : "Use for all";
  choose.textContent = one ? "Open colony" : "Choose";
  use.onclick = () => (usable.length ? applyColonyTemplate(colonies.map((p) => p.id)) : openColoniesModal());
  choose.onclick = () => (one ? focusPlanet(colonies[0].id, { openSheetHalf: true }) : openColoniesModal());
  document.getElementById("btn-colony-card-skip").onclick = () => {
    markColoniesHandled(colonies.map((p) => p.id));
    renderHud();
  };
  syncToastBottom();
}

/** The saved template, and which of the waiting colonies should get it. */
function openColoniesModal() {
  const body = document.getElementById("colonies-body");
  if (!body || !state.gameState) return;
  const items = colonyTemplateItems();
  const colonies = waitingColonies();
  const reports = new Map(state.gameState.view.planet_reports.map((r) => [r.id, r]));
  const isAuto = (item) => String(item.kind).startsWith("Auto");
  const holdsUp = items.some(isAuto) && !items.every(isAuto);
  const template = items.length
    ? `<p><strong>${escHtml(describeTemplate(items, state.gameState.view.empire.designs))}</strong></p>
       ${holdsUp ? `<p>The items not marked Auto are built first. On a small colony that can hold up the rest for years.</p>` : ""}
       <p class="muted">To change it, set up the build queue on any planet and press “Use for new colonies”. It is kept in this browser.</p>
       <button id="btn-colonies-delete" type="button" class="btn btn-sm">Delete template</button>`
    : `<p>You have no template yet. Set up the build queue on any planet, then press <strong>Use for new colonies</strong> above the queue. From then on it is offered for each colony you found.</p>
       <p class="muted">Auto Mine and Auto Factory suit most colonies, because they keep going.</p>`;
  const rows = colonies
    .map((p) => {
      const hab = reports.get(p.id)?.hab_now;
      const detail = `${formatCompactPop(p.population)} people${hab == null ? "" : ` • ${hab}% habitable`}`;
      return `<div class="colony-row">
        ${items.length ? `<label><input type="checkbox" data-colony="${p.id}" checked /><span><strong>${escHtml(p.name)}</strong><span class="muted">${escHtml(detail)}</span></span></label>` : `<span><strong>${escHtml(p.name)}</strong><span class="muted">${escHtml(detail)}</span></span>`}
        <button type="button" class="btn btn-sm" data-open-colony="${p.id}">Open</button>
      </div>`;
    })
    .join("");
  body.innerHTML = `${template}${colonies.length ? `<h3>Waiting for a build queue</h3>${rows}` : ""}
    ${items.length && colonies.length ? `<button id="btn-colonies-apply" type="button" class="btn btn-primary"></button>` : ""}`;

  const picked = () => [...body.querySelectorAll("[data-colony]:checked")].map((el) => Number(el.dataset.colony));
  const apply = body.querySelector("#btn-colonies-apply");
  const syncApply = () => {
    if (!apply) return;
    const n = picked().length;
    apply.disabled = n === 0;
    apply.textContent = n === 1 ? "Use template on 1 colony" : `Use template on ${n} colonies`;
  };
  syncApply();
  body.querySelectorAll("[data-colony]").forEach((el) => el.addEventListener("change", syncApply));
  apply?.addEventListener("click", () => {
    const ids = picked();
    closeModal("modal-colonies");
    applyColonyTemplate(ids);
  });
  body.querySelectorAll("[data-open-colony]").forEach((btn) =>
    btn.addEventListener("click", () => {
      closeModal("modal-colonies");
      focusPlanet(Number(btn.dataset.openColony), { openSheetHalf: true });
    })
  );
  body.querySelector("#btn-colonies-delete")?.addEventListener("click", (ev) => {
    if (!armTwoClickConfirm(ev.currentTarget, "Delete it?")) return;
    colonyTemplates.save(...colonyTemplateKey(), []);
    renderHud();
    renderCurrentInspector();
    openColoniesModal();
  });
  openModal("modal-colonies");
}

function renderAlertsContainers() {
  const digest = state.lastAlertsDigest || { alerts: [], dangerCount: 0, warnCount: 0, infoCount: 0 };
  const alerts = digest.alerts || [];
  const renderRowsInto = (container) => {
    if (!container) return;
    if (!alerts.length) {
      container.innerHTML = `<div class="muted small-note">No pending alerts — ready for End Turn.</div>`;
      return;
    }
    container.innerHTML = alerts
      .map(
        (al, idx) => `<button type="button" class="hud-alert-row ${escHtml(al.severity)}" data-alert-idx="${idx}">
          <div class="row-between" style="width:100%;gap:6px;">
            <strong style="font-size:max(var(--fs-min), calc(12.5px * var(--fs-scale)));">${escHtml(al.label)}</strong>
            <span class="badge ${al.severity === "danger" ? "badge-danger" : al.severity === "warn" ? "badge-warn" : "badge-info"}" style="font-size:max(var(--fs-min), calc(10.5px * var(--fs-scale)));">${al.severity === "danger" ? "Risk" : al.severity === "warn" ? "Check" : "Info"}</span>
          </div>
          <span class="muted small-note">${escHtml(al.detail)}${al.keyHint ? `<span class="key-hint"> (${escHtml(al.keyHint)})</span>` : ""}</span>
        </button>`
      )
      .join("");
    container.querySelectorAll("[data-alert-idx]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const al = alerts[Number(btn.dataset.alertIdx)];
        if (al) handleAlertTargetClick(al);
      })
    );
  };
  if (els.hudAlertsPopover && !els.hudAlertsPopover.classList.contains("hidden")) {
    renderRowsInto(els.hudAlertsPopover);
  }
  if (els.mobAlertsList) {
    renderRowsInto(els.mobAlertsList);
  }
}

function clearPlotMode() {
  starmap.setPlotMode(false);
  syncMapModeButtons();
}

function syncToastBottom() {
  const pane = document.querySelector(".starmap-pane");
  const mm = document.getElementById("starmap-minimap");
  const legendH = document.querySelector(".map-legend")?.getBoundingClientRect().height || 0;
  const toolbarH = document.querySelector(".map-toolbar")?.getBoundingClientRect().height || 0;
  if (pane) {
    pane.style.setProperty("--map-legend-h", `${Math.ceil(legendH || 42)}px`);
    pane.style.setProperty("--map-toolbar-h", `${Math.ceil(toolbarH || 40)}px`);
  }
  if (isPhoneLayout()) {
    const specBar = els.mobileSpectatorBar;
    const replayBar = els.replayBar;
    const specVisible = Boolean(specBar && !specBar.classList.contains("hidden"));
    const specH = specVisible ? Math.ceil(specBar.getBoundingClientRect().height) : 0;
    const replayVisible = Boolean(replayBar && !replayBar.classList.contains("hidden"));
    // Sideways the two stand side by side when there is room
    const beside =
      specVisible && replayVisible && specBar.getBoundingClientRect().right <= replayBar.getBoundingClientRect().left;
    const replayBottom = specVisible && specH > 0 && !beside ? specH + 16 : 10;
    if (pane) {
      pane.style.setProperty("--mob-replay-bottom", `${replayBottom}px`);
    }
    const replayH = replayVisible ? Math.ceil(replayBar.getBoundingClientRect().height) : 0;
    let stackH = 0;
    if (specVisible && specH > 0) stackH += specH + 10;
    if (beside) stackH = Math.max(stackH, replayH + 10);
    else if (replayVisible && replayH > 0) stackH += replayH + 6 + (specVisible ? 0 : 4);
    const cardH = document.getElementById("colony-card")?.offsetHeight || 0;
    if (cardH) stackH += cardH + 4;
    if (pane) {
      pane.style.setProperty("--mob-bottom-stack-h", `${stackH}px`);
    }
    if (els.toastContainer) {
      els.toastContainer.style.bottom = "";
      els.toastContainer.style.left = "";
    }
    if (mm) mm.style.bottom = "";
    return;
  }
  const bot = legendH > 0 ? `${Math.ceil(legendH + 22)}px` : "76px";
  const mmVisible = Boolean(mm && getComputedStyle(mm).display !== "none");
  if (els.toastContainer) {
    els.toastContainer.style.bottom = bot;
    els.toastContainer.style.left = mmVisible ? "168px" : "16px";
  }
  if (mm) mm.style.bottom = bot;
}

function applyTextScale(scale) {
  const valid = TEXT_SCALES.includes(scale) ? scale : 100;
  state.textScale = valid;
  document.documentElement.dataset.textScale = String(valid);
  localStorage.setItem("stars_text_scale", String(valid));
  if (els.btnTextScale) els.btnTextScale.textContent = `Text: ${valid}%`;
  if (els.btnMobTextScale) els.btnMobTextScale.textContent = `Text: ${valid}%`;
  syncMapLayout();
  starmap?.resize?.();
  syncToastBottom();
}

/** Size of the names or the markers on the map, apart from the size of all other text. */
function applyMapSize(kind, size) {
  const valid = size in MAP_SIZE_LABELS ? size : "normal";
  state.mapSizes[kind] = valid;
  localStorage.setItem(kind === "text" ? "stars_map_text_size" : "stars_map_icon_size", valid);
  starmap.setMapSizes({
    text: MAP_SIZES.text.scale[state.mapSizes.text],
    icons: MAP_SIZES.icons.scale[state.mapSizes.icons],
  });
  document.querySelectorAll(`[data-map-size-group="${kind}"] [data-size]`).forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.size === valid);
    btn.setAttribute("aria-pressed", String(btn.dataset.size === valid));
  });
  document.querySelectorAll(`[data-map-size-cycle="${kind}"]`).forEach((btn) => {
    btn.textContent = `${MAP_SIZES[kind].label}: ${MAP_SIZE_LABELS[valid]}`;
  });
}

function wireMapSizes() {
  document.querySelectorAll("[data-map-size-group]").forEach((group) => {
    group.innerHTML = Object.entries(MAP_SIZE_LABELS)
      .map(([size, label]) => `<button type="button" class="quick-chip" data-size="${size}">${label}</button>`)
      .join("");
    group.addEventListener("click", (e) => {
      const size = e.target.closest("[data-size]")?.dataset.size;
      if (size) applyMapSize(group.dataset.mapSizeGroup, size);
    });
  });
  document.querySelectorAll("[data-map-size-cycle]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const kind = btn.dataset.mapSizeCycle;
      const sizes = Object.keys(MAP_SIZE_LABELS);
      applyMapSize(kind, sizes[(sizes.indexOf(state.mapSizes[kind]) + 1) % sizes.length]);
    })
  );
  document.querySelectorAll("[data-ship-legend]").forEach((el) => {
    el.innerHTML = shipLegendHtml();
  });
  applyMapSize("text", state.mapSizes.text);
  applyMapSize("icons", state.mapSizes.icons);
}

function applyTheme(theme) {
  const valid = THEMES.includes(theme) ? theme : "soft";
  state.theme = valid;
  document.documentElement.dataset.theme = valid;
  localStorage.setItem("stars_theme", valid);
  const label = `Theme: ${THEME_LABELS[valid] || "Soft"}`;
  if (els.btnTheme) els.btnTheme.textContent = label;
  if (els.btnMobTheme) els.btnMobTheme.textContent = label;
  starmap?.render?.();
  if (!document.getElementById("modal-vcr")?.classList.contains("hidden")) {
    vcrViewer?.drawBoard?.();
    vcrViewer?.updateStepUi?.();
  }
}

function applyScannerMode(mode) {
  const valid = SCANNER_MODES.includes(mode) ? mode : "coverage";
  state.scannerMode = valid;
  localStorage.setItem("stars_scanner_mode", valid);
  starmap?.setScannerMode?.(valid);
  if (els.btnToggleScanners) {
    els.btnToggleScanners.textContent = SCANNER_LABELS[valid] || "Scanners";
    els.btnToggleScanners.classList.toggle("active", valid !== "off");
  }
}

function cycleScannerMode() {
  const idx = SCANNER_MODES.indexOf(state.scannerMode);
  const next = SCANNER_MODES[(idx + 1) % SCANNER_MODES.length];
  applyScannerMode(next);
}

function closeLayersPopover() {
  els.mapLayersPopover?.classList.add("hidden");
  els.btnMapLayers?.setAttribute("aria-expanded", "false");
}

function applyMapLayers(nextLayers = {}) {
  state.mapLayers = { ...DEFAULT_MAP_LAYERS, ...nextLayers };
  try {
    localStorage.setItem("stars_map_layers_v1", JSON.stringify(state.mapLayers));
  } catch {
    // Ignore quota errors
  }
  starmap?.setLayers?.(state.mapLayers);
  if (els.layerMinefields) els.layerMinefields.checked = state.mapLayers.minefields !== false;
  if (els.layerFriendlyFleets) els.layerFriendlyFleets.checked = state.mapLayers.friendlyFleets !== false;
  if (els.layerEnemyFleets) els.layerEnemyFleets.checked = state.mapLayers.enemyFleets !== false;
  if (els.layerPatrolZones) els.layerPatrolZones.checked = state.mapLayers.patrolZones !== false;
  if (els.layerIdleFleets) els.layerIdleFleets.checked = state.mapLayers.idleFleets !== false;
  if (els.layerShipTypes) els.layerShipTypes.checked = state.mapLayers.shipTypes !== false;
  if (els.btnMapLayers) {
    const keys = Object.keys(DEFAULT_MAP_LAYERS);
    const activeCount = keys.filter((k) => state.mapLayers[k] !== false).length;
    els.btnMapLayers.textContent = activeCount < keys.length ? `Layers (${activeCount}/${keys.length})` : "Layers";
    els.btnMapLayers.classList.toggle("active", activeCount < keys.length);
  }
}

function setScannedFleet(fl) {
  state.scannedFleet = fl || null;
  starmap?.setInspectedScannedFleet?.(state.scannedFleet?.id ?? null);
}

function clearAllToasts() {
  els.toastContainer?.querySelectorAll(".toast").forEach((t) => t.remove());
}

function jumpToResolvedTarget(target) {
  if (!target || !state.gameState) return;
  if (target.kind === "tech") {
    techTree.open(state.gameState, state.catalog);
    openModal("modal-tech");
  } else if (target.kind === "fleet") {
    focusFleet(target.fleetId, { center: true, openSheetHalf: true });
  } else if (target.kind === "planet") {
    focusPlanet(target.planetId, { center: true, openSheetHalf: true });
  } else if (target.kind === "vcr") {
    if (Number.isFinite(target.x) && Number.isFinite(target.y)) {
      starmap.centerOn(target.x, target.y);
    }
    openModal("modal-vcr");
    vcrViewer.open(state.gameState?.view?.recent_replays || [], target.replayIdx || 0, state.catalog, empireNames());
  } else if (target.kind === "coords") {
    starmap.centerOn(target.x, target.y);
    if (isPhoneLayout()) setMobileSheet("closed");
  }
}

function toast(msg, isError = false, jumpTarget = null, options = null) {
  if (!els.toastContainer) return;
  syncToastBottom();
  const selector = isError ? ".toast.error" : ".toast:not(.error)";
  els.toastContainer.querySelectorAll(selector).forEach((t) => t.remove());
  const actions = Array.isArray(options?.actions) ? options.actions : [];
  const target =
    actions.length > 0
      ? null
      : jumpTarget || (state.gameState ? resolveLogEntryTarget(state.gameState, msg) : null);
  const div = document.createElement("div");
  div.className = `toast ${isError ? "error" : ""}`;
  if (actions.length > 0) {
    const textEl = document.createElement("div");
    textEl.textContent = msg;
    div.appendChild(textEl);
    const bar = document.createElement("div");
    bar.className = "toast-actions";
    for (const act of actions) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `btn btn-sm ${act.primary ? "btn-primary" : ""}`.trim();
      if (act.actionId) btn.dataset.toastAction = act.actionId;
      btn.textContent = act.label;
      if (act.title) btn.title = act.title;
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        div.remove();
        act.onClick?.();
      });
      bar.appendChild(btn);
    }
    div.appendChild(bar);
    div.title = "Choose an action or click outside buttons to dismiss";
  } else {
    div.textContent = target?.label ? `${msg} → ${target.label}` : msg;
    if (target) {
      div.style.cursor = "pointer";
      div.title = `Click to jump to ${target.label || "location"}`;
    } else {
      div.title = "Click to dismiss";
    }
  }
  div.addEventListener("click", () => {
    div.remove();
    if (target) jumpToResolvedTarget(target);
  });
  els.toastContainer.appendChild(div);
  const ttl = options?.durationMs ?? (isError ? 5200 : 2600);
  setTimeout(() => div.remove(), ttl);
}

function setSync(text, mode = "") {
  state.syncText = text;
  els.hudSyncStatus.textContent = text;
  els.hudSyncStatus.className = `sync-pill ${mode}`;
  if (els.mobSyncStatus) {
    els.mobSyncStatus.textContent = text;
    els.mobSyncStatus.className = `sync-pill ${mode}`;
  }
}

function emptyOrders() {
  return {
    research_field: null,
    research_pct: null,
    next_research: null,
    planet_queues: {},
    planet_routes: {},
    planet_packet_orders: {},
    fleet_waypoints: {},
    fleet_repeat_orders: {},
    fleet_battle_plans: {},
    fleet_ops: [],
    fleet_renames: {},
    new_designs: [],
    delete_designs: [],
    detonate_minefields: [],
  };
}

function cancelPendingSave() {
  if (state.saveTimer) {
    clearTimeout(state.saveTimer);
    state.saveTimer = null;
  }
}

function isServerBusy() {
  return Boolean(state.resolvingTurn || state.checkingOut || state.mutating);
}

function enqueueOrdersSave(gameId, turnId, payload, seq) {
  state.saveChain = state.saveChain
    .catch(() => {})
    .then(async () => {
      if (!state.gameState || state.gameState.game_id !== gameId) return;
      if (turnId != null && state.gameState.timeline?.current_turn_id !== turnId) return;
      try {
        await api.putOrders(gameId, payload, turnId);
        if (
          state.gameState?.game_id === gameId &&
          (turnId == null || state.gameState.timeline?.current_turn_id === turnId) &&
          seq === state.saveSeq
        ) {
          setSync("Staged", "");
        }
      } catch (err) {
        if (err?.status === 409) {
          if (state.gameState?.mode === "multi") {
            pollMpTurnStatus().catch(() => {});
          }
          return;
        }
        if (state.gameState?.game_id === gameId && seq === state.saveSeq) {
          setSync("Sync Err", "error");
          toast(`Failed to save orders: ${err.message}`, true);
        }
        throw err;
      }
    });
  return state.saveChain;
}

function updateOrders(mutator) {
  if (!state.gameState || isServerBusy() || isSpectating()) return;
  const orders = state.gameState.staged_orders || emptyOrders();
  mutator(orders);
  state.gameState.staged_orders = orders;
  if (state.gameState.mode === "multi" && state.gameState.viewer_submitted) {
    state.gameState.viewer_submitted = false;
    const ownSeat = state.gameState.seats?.find(
      (s) => s.empire_id === state.gameState.human_empire_id
    );
    if (ownSeat) ownSeat.submitted = false;
    syncTimelineControls();
  }

  setSync("Staging...", "dirty");
  renderHud();
  renderCurrentInspector();
  starmap.render();
  if (!document.getElementById("modal-tech")?.classList.contains("hidden")) {
    techTree.open(state.gameState, state.catalog);
  }
  if (!document.getElementById("modal-reports")?.classList.contains("hidden")) {
    reports.open(state.gameState, state.catalog);
  }

  cancelPendingSave();
  const gameId = state.gameState.game_id;
  const turnId = state.gameState.timeline?.current_turn_id ?? null;
  const payload = structuredClone(orders);
  const seq = ++state.saveSeq;
  state.saveTimer = setTimeout(() => {
    state.saveTimer = null;
    enqueueOrdersSave(gameId, turnId, payload, seq).catch(() => {});
  }, 220);
}

async function flushPendingOrders() {
  if (isSpectating()) return;
  if (state.saveTimer && state.gameState) {
    cancelPendingSave();
    const gameId = state.gameState.game_id;
    const turnId = state.gameState.timeline?.current_turn_id ?? null;
    const payload = structuredClone(state.gameState.staged_orders || emptyOrders());
    const seq = ++state.saveSeq;
    await enqueueOrdersSave(gameId, turnId, payload, seq);
    return;
  }
  await state.saveChain;
}

async function runMutation(fn) {
  if (isServerBusy()) return;
  state.mutating = true;
  try {
    return await fn();
  } finally {
    state.mutating = false;
  }
}

function plotFleetWaypoint(fleetId, pt) {
  if (isSpectating()) return;
  const fleet = state.gameState?.view?.owned_fleets?.find((f) => f.id === fleetId);
  if (!fleet) return;
  const curWps =
    state.gameState.staged_orders?.fleet_waypoints?.[String(fleetId)] ??
    fleet.waypoints ??
    [];
  const maxWarp = fleetMaxWarp(state.gameState, fleet);
  // Suggest Colonize automatically only if fleet actually has a Colony / Orbital Construction pod
  let defaultTask = pt.task ?? "None";
  if (
    pt.task == null &&
    pt.target_fleet_id == null &&
    pt.planet_id != null &&
    fleet.cargo_colonists > 0 &&
    fleetCanColonize(state.gameState, fleet)
  ) {
    const pr = state.gameState.view.planet_reports.find((p) => p.id === pt.planet_id);
    if (pr && (!pr.intel || !pr.intel.owner)) defaultTask = "Colonize";
  }
  const newWp = {
    x: pt.x,
    y: pt.y,
    planet_id: pt.planet_id ?? null,
    target_fleet_id: pt.target_fleet_id ?? null,
    warp: maxWarp,
    task: defaultTask,
  };
  updateOrders((orders) => {
    orders.fleet_waypoints = {
      ...(orders.fleet_waypoints || {}),
      [String(fleetId)]: insertWaypointInOrder(curWps, newWp, fleet),
    };
  });
}

const starmap = new StarmapView(
  document.getElementById("starmap-canvas"),
  document.getElementById("map-tooltip"),
  document.getElementById("map-cursor-coords"),
  {
    onSelectPlanet: (planetId) => {
      state.pickerOpen = false;
      if (state.lastPlanetId !== planetId) state.orbitSelectedFleetIds.clear();
      state.selection = { type: "planet", id: planetId };
      state.lastPlanetId = planetId;
      setScannedFleet(null);
      setTab("planet");
      if (isPhoneLayout() && state.mobileSheet === "closed") setMobileSheet("half");
      starmap.setSelection(state.selection);
      revealOnMap(state.gameState?.view?.planet_reports?.find((p) => p.id === planetId));
    },
    onSelectFleet: (fleetId) => {
      state.pickerOpen = false;
      state.selection = { type: "fleet", id: fleetId };
      setScannedFleet(null);
      setTab("fleet");
      if (isPhoneLayout() && state.mobileSheet === "closed") setMobileSheet("half");
      starmap.setSelection(state.selection);
      revealOnMap(state.gameState?.view?.owned_fleets?.find((f) => f.id === fleetId));
    },
    onInspectScannedFleet: (fl) => {
      state.pickerOpen = false;
      setScannedFleet(fl);
      setTab("fleet");
      if (isPhoneLayout() && state.mobileSheet === "closed") setMobileSheet("half");
      revealOnMap(fl);
    },
    onChooseHit: openMapChooser,
    onPlotWaypoint: plotFleetWaypoint,
  }
);

const designer = new DesignerController(document.getElementById("designer-body"), {
  beforeMutate: async () => {
    if (isSpectating()) {
      throw new Error("Blueprint editing is disabled in Spectator Mode.");
    }
    if (isServerBusy()) {
      throw new Error("Another turn or fleet operation is in progress.");
    }
    await flushPendingOrders();
  },
  onStateUpdated: (nextState) => applyLoadedGame(nextState, true),
  onToast: toast,
  getSpectatorFocusEmpireId: () => state.spectatorFocusEmpireId,
  onSelectSpectatorFocusEmpire: (eid) => {
    state.spectatorFocusEmpireId = eid;
    if (state.gameState) designer.open(state.gameState, state.catalog);
  },
});

const vcrViewer = new VcrViewerController(document.getElementById("vcr-body"), {
  onError: (message) => toast(message, true),
});

/** Names for the empires of the open game, where it has them: players, or everyone when spectating. */
function empireNames() {
  const gs = state.gameState;
  const names = new Map((gs?.spectator_empires || []).map((e) => [e.id, e.name]));
  for (const s of gs?.seats || []) if (s.username) names.set(s.empire_id, s.username);
  return names;
}

function mountRaceWizard(target) {
  if (els.raceWizardRoot && target && els.raceWizardRoot.parentElement !== target) {
    target.appendChild(els.raceWizardRoot);
  }
}

const raceWizard = new RaceWizardController(document.getElementById("race-wizard-root"), {
  onValidityChange: (valid, bd) => {
    const btn = document.getElementById("btn-create-game");
    const btnMp = document.getElementById("btn-create-mp-lobby");
    const btnSaveLobby = document.getElementById("btn-lobby-save-race");
    const warn = document.getElementById("new-game-ap-warn");
    if (btn) btn.disabled = !valid;
    if (btnMp) btnMp.disabled = !valid;
    if (btnSaveLobby) btnSaveLobby.disabled = !valid;
    if (warn) {
      warn.textContent = valid
        ? ""
        : `Custom race over 1,650 AP budget (${bd?.remaining ?? 0} AP remaining).`;
    }
    if (state.lobbyRaceOpen && state.lobbyState) {
      if (!valid) {
        setLobbySaveBadge(els.lobbyRaceSaveState, "Over 1,650 AP");
      } else if (state.lobbyRaceSaveState === "Over 1,650 AP") {
        setLobbySaveBadge(els.lobbyRaceSaveState, state.lobbyRaceDirty ? "Unsaved" : "Saved");
      }
      syncLobbyActionButtons();
    }
  },
  onChange: (race) => {
    if (!state.lobbyRaceOpen || !state.lobbyState) return;
    state.lobbyRaceDirty = true;
    if (els.lobbyMyRaceLabel && race) {
      els.lobbyMyRaceLabel.textContent = `${race.name || "Custom"} (${race.prt})`;
    }
    setLobbySaveBadge(els.lobbyRaceSaveState, "Unsaved");
    lobbyRaceAutoSave();
  },
  onToast: (msg, isErr) => toast(msg, isErr),
});

let lobbyRaceAutoSave = () => {};

const techTree = new TechTreeController(document.getElementById("tech-modal-body"), {
  updateOrders,
  onToast: toast,
  getSpectatorFocusEmpireId: () => state.spectatorFocusEmpireId,
  onSelectSpectatorFocusEmpire: (eid) => {
    state.spectatorFocusEmpireId = eid;
    if (state.gameState) techTree.open(state.gameState, state.catalog);
  },
});

const reports = new ReportsController(document.getElementById("reports-modal-body"), {
  updateOrders,
  onJumpPlanet: (planetId) => {
    closeModal("modal-reports");
    focusPlanet(planetId, { center: true });
  },
  onJumpFleet: (fleetId) => {
    closeModal("modal-reports");
    focusFleet(fleetId, { center: true });
  },
  onJumpCoords: (x, y) => {
    closeModal("modal-reports");
    starmap.centerOn(x, y);
  },
  onOpenScores: () => {
    closeModal("modal-reports");
    openVictoryModal();
  },
  getSpectatorListFilter: () => state.spectatorListFilter,
  onSpectatorListFilter: (val) => {
    state.spectatorListFilter = val;
    if (state.gameState) renderCurrentInspector();
  },
});

const victoryModal = new VictoryModalController(document.getElementById("victory-modal-body"), {
  onWatchHistoricalVcr: (turnId, replayIdx, arenaCtx = null) => {
    openHistoricalTurnVcr(turnId, replayIdx, arenaCtx);
  },
  onOpenTimeline: async () => {
    closeModal("modal-victory");
    if (!state.gameState) return;
    state.renamingBranch = null;
    await refreshTimelineHistory();
    renderTimelineModal();
    openModal("modal-timeline");
  },
  onToggleFullBranch: (fullBranch) => {
    openVictoryModal({ branch: victoryModal.data?.branch_name || null, fullBranch });
  },
  onClose: () => {
    closeModal("modal-victory");
  },
});

const arenaModal = new ArenaModalController(
  document.getElementById("arena-modal-body"),
  {
    getAuthUser: () => state.authUser,
    onWatchGame: (seriesId, gameIndex) => {
      enterArenaSpectatorMode(seriesId, gameIndex, { startAtFirstTurn: true });
    },
    onOpenScoreGraph: async (seriesId, gameIndex) => {
      victoryModal.setLoading(`Arena Series #${seriesId} Game ${gameIndex + 1}`);
      openModal("modal-victory");
      try {
        const scoreData = await api.arenaGetScoreHistory(seriesId, gameIndex);
        victoryModal.open(scoreData, {
          focusVictoryTab: false,
          isMultiplayer: false,
          arenaContext: { seriesId: Number(seriesId), gameIndex: Number(gameIndex) },
        });
      } catch (err) {
        toast(`Failed to load Arena score graph: ${err.message}`, true);
        closeModal("modal-victory");
      }
    },
    onRequireAuth: () => {
      closeModal("modal-arena", { force: true });
      openAuthModal(loadSavedAccounts().length > 0 ? "choose" : "register", "Sign in to register and run your own Arena bots.");
    },
    onToast: (msg, isErr = false) => toast(msg, isErr),
    onCopyText: (text, btn) => copyTextWithFeedback(text, btn),
    onPlayVsBot: async (bot) => {
      if (!state.authUser) {
        closeModal("modal-arena", { force: true });
        openAuthModal(
          loadSavedAccounts().length > 0 ? "choose" : "register",
          `Sign in to play a game against ${bot.name}.`
        );
        return;
      }
      try {
        const lobby = await api.createLobby({
          name: `vs ${bot.name}`.slice(0, 60),
          num_planets: 96,
          universe_size: "small",
          seats: [
            { is_human: true, team_id: 1 },
            { is_human: false, team_id: 2, ai_difficulty: `wasm:${bot.id}` },
          ],
        });
        closeModal("modal-arena", { force: true });
        await openLobbyModal(lobby.game_id);
      } catch (err) {
        toast(`Could not create game vs ${bot.name}: ${err.message}`, true);
      }
    },
  }
);

async function openArenaModal(tab = null, seriesId = null) {
  openModal("modal-arena");
  await arenaModal.open({ tab, seriesId });
}

async function openVictoryModal({ focusVictoryTab = false, branch = null, fullBranch = false } = {}) {
  const gs = state.gameState;
  if (!gs) return;
  closeModal("modal-reports");
  closeModal("modal-timeline");
  closeModal("modal-mobile-menu");
  victoryModal.setLoading(gs.name);
  openModal("modal-victory");
  try {
    const activeBranch = branch || state.preferredBranch || gs.timeline?.branch_name || null;
    const scoreData = state.spectatorArena
      ? await api.arenaGetScoreHistory(
          state.spectatorArena.seriesId,
          state.spectatorArena.gameIndex
        )
      : isSpectating()
        ? await api.getPublicScoreHistory(gs.game_id, {
            branch: activeBranch,
            fullBranch,
            turnId: gs.timeline?.current_turn_id ?? null,
          })
        : await api.getScoreHistory(gs.game_id, activeBranch, fullBranch);
    if (state.gameState?.game_id !== gs.game_id) return;
    victoryModal.open(scoreData, {
      focusVictoryTab,
      isMultiplayer: !state.spectatorArena && gs.mode === "multi",
      arenaContext: state.spectatorArena
        ? { seriesId: state.spectatorArena.seriesId, gameIndex: state.spectatorArena.gameIndex }
        : null,
    });
  } catch (err) {
    toast(`Failed to load score graphs: ${err.message}`, true);
    closeModal("modal-victory");
  }
}

function focusPlanet(planetId, { center = true, openSheetHalf = false } = {}) {
  state.pickerOpen = false;
  if (state.lastPlanetId !== planetId) state.orbitSelectedFleetIds.clear();
  state.selection = { type: "planet", id: planetId };
  state.lastPlanetId = planetId;
  setScannedFleet(null);
  setTab("planet");
  if (openSheetHalf && isPhoneLayout()) setMobileSheet("half");
  starmap.setSelection(state.selection);
  if (center) {
    const p =
      state.gameState?.view?.owned_planets?.find((x) => x.id === planetId) ||
      state.gameState?.view?.planet_reports?.find((x) => x.id === planetId);
    if (p) starmap.centerOn(p.x, p.y);
  }
}

function focusFleet(fleetId, { center = true, openSheetHalf = false } = {}) {
  state.pickerOpen = false;
  state.selection = { type: "fleet", id: fleetId };
  setScannedFleet(null);
  setTab("fleet");
  if (openSheetHalf && isPhoneLayout()) setMobileSheet("half");
  starmap.setSelection(state.selection);
  if (center) {
    const f =
      state.gameState?.view?.owned_fleets?.find((x) => x.id === fleetId) ||
      state.gameState?.omniscient?.fleets?.find((x) => x.id === fleetId);
    if (f) starmap.centerOn(f.x, f.y);
  }
}

function openModal(id) {
  clearAllToasts();
  if (!anyModalOpen()) {
    state.prevFocus = document.activeElement;
  }
  const el = document.getElementById(id);
  if (!el) return;
  el.classList.remove("hidden");
  el.querySelector(".modal-close")?.focus?.();
}

function isReplayBarVisible() {
  return Boolean(
    state.gameState &&
      (state.replayActive || (isSpectating() && getTimelineNav().branchPath.length >= 2))
  );
}

function spectatorYearLabel(year, latest) {
  return isPhoneLayout() ? `${year}/${latest}` : `Yr ${year} / ${latest}`;
}

function syncBottomOverlayClasses() {
  document.body.classList.toggle("mobile-spectating", isSpectating());
  document.body.classList.toggle("mobile-replay-active", isReplayBarVisible());
  syncToastBottom();
}

function syncExportButtonState() {
  const exportBtn = document.getElementById("btn-export-game");
  if (exportBtn) {
    exportBtn.disabled = !state.gameState || isSpectating();
  }
}

function promptSignInFromGamesModal(reason) {
  if (state.authUser) return false;
  closeModal("modal-games", { force: true });
  openAuthModal(loadSavedAccounts().length > 0 ? "choose" : "register", reason);
  return true;
}

function closeModal(id, { force = false } = {}) {
  if (
    !force &&
    id === "modal-auth" &&
    ((!state.authUser && !state.gameState) || state.authModalMode === "created")
  ) {
    return;
  }
  if (id === "modal-vcr") vcrViewer.stop();
  if (id === "modal-designer") designer?.close?.();
  if (id === "modal-lobby") {
    const activeLobby = state.lobbyState;
    const pendingCfg =
      activeLobby?.is_host && state.lobbyConfigDirty ? readLobbyMapPayloadIfChanged(activeLobby) : null;
    const pendingRace =
      activeLobby && state.lobbyRaceOpen && state.lobbyRaceDirty && raceWizard.isRaceValid()
        ? raceWizard.getRaceConfig()
        : null;
    const pendingGameId = activeLobby?.game_id ?? null;
    clearLobbyTimers();
    stopLobbyPolling();
    state.lobbyRaceOpen = false;
    state.lobbyRaceDirty = false;
    state.lobbyConfigDirty = false;
    state.lobbyMapSaveState = "";
    state.lobbyRaceSaveState = "";
    els.lobbyRaceWizardBox?.classList.add("hidden");
    els.btnLobbySaveRace?.classList.add("hidden");
    if (els.btnLobbyToggleRace) els.btnLobbyToggleRace.textContent = "Customize Race";
    mountRaceWizard(els.gamesRaceWizardHost);
    if (pendingGameId != null) {
      if (pendingCfg) {
        api.updateLobbyConfig(pendingGameId, pendingCfg).catch(() => {});
      }
      if (pendingRace) {
        api.updateLobbySeat(pendingGameId, { action: "self", race: pendingRace }).catch(() => {});
      }
    }
  }
  const el = document.getElementById(id);
  if (!el || el.classList.contains("hidden")) return;
  el.classList.add("hidden");
  if (
    !force &&
    (id === "modal-games" || id === "modal-arena") &&
    !state.authUser &&
    !state.gameState
  ) {
    openAuthModal(loadSavedAccounts().length > 0 ? "choose" : "register");
    return;
  }
  if (!anyModalOpen() && state.prevFocus?.isConnected) {
    state.prevFocus.focus();
    state.prevFocus = null;
  }
}

function anyModalOpen() {
  return Boolean(document.querySelector(".modal-backdrop:not(.hidden)"));
}

function syncTechWarnBadge() {
  const n = state.unreadLogWarnings || 0;
  for (const el of [els.techLogWarnBadge, els.mobTechWarnBadge]) {
    if (!el) continue;
    el.textContent = String(n);
    el.classList.toggle("hidden", n <= 0);
  }
}

function setTab(tab) {
  state.activeTab = tab;
  if (tab !== "fleet") clearPlotMode();
  if (tab === "tech" && state.unreadLogWarnings > 0) {
    state.unreadLogWarnings = 0;
    syncTechWarnBadge();
  }
  document.querySelectorAll(".dock-tab").forEach((b) => {
    const active = b.dataset.tab === tab;
    b.classList.toggle("active", active);
    b.setAttribute("aria-selected", active ? "true" : "false");
  });
  renderCurrentInspector();
  applyMobileSheetState();
}

function getTimelineNav() {
  return buildTimelineNavigation(
    state.historyNodes,
    state.gameState?.timeline?.current_turn_id ?? null,
    state.preferredBranch
  );
}

const REPLAY_SPEEDS = [800, 400, 180, 80];
const REPLAY_SPEED_LABELS = { 800: "1x", 400: "2x", 180: "4x", 80: "8x" };
const SPECTATOR_TURN_CACHE_MAX = 32;

function abortSpectatorRequests() {
  if (state.spectatorCheckoutAbort) {
    state.spectatorCheckoutAbort.abort();
    state.spectatorCheckoutAbort = null;
  }
  if (state.prefetchAbort) {
    state.prefetchAbort.abort();
    state.prefetchAbort = null;
  }
  state.prefetchInFlightKey = null;
}

function spectatorCacheKey(turnId, pov = state.spectatorPov) {
  if (turnId == null) return null;
  if (state.spectatorArena) {
    return `arena:${state.spectatorArena.seriesId}:${state.spectatorArena.gameIndex}:${pov}:${turnId}`;
  }
  if (state.gameState?.status === "finished" && state.spectatorGameId != null) {
    return `pub:${state.spectatorGameId}:${pov}:${turnId}`;
  }
  return null;
}

function lruCacheGet(key) {
  if (!key || !state.spectatorTurnCache.has(key)) return undefined;
  const val = state.spectatorTurnCache.get(key);
  state.spectatorTurnCache.delete(key);
  state.spectatorTurnCache.set(key, val);
  return val;
}

function lruCacheSet(key, val) {
  if (!key || !val) return;
  if (state.spectatorTurnCache.has(key)) {
    state.spectatorTurnCache.delete(key);
  }
  state.spectatorTurnCache.set(key, val);
  while (state.spectatorTurnCache.size > SPECTATOR_TURN_CACHE_MAX) {
    const oldestKey = state.spectatorTurnCache.keys().next().value;
    state.spectatorTurnCache.delete(oldestKey);
  }
}

function hasImmutableHistoryReady() {
  const gs = state.gameState;
  if (!gs) return false;
  const immutable = Boolean(state.spectatorArena) || gs.status === "finished";
  return (
    immutable &&
    state.historyGameId === gs.game_id &&
    state.historyPov === state.spectatorPov &&
    state.historyNodes.length > 0
  );
}

function prefetchSpectatorTurn() {
  if (!isSpectating() || !state.replayActive || state.replayPaused || state.replayScrubbing) return;
  const nav = getTimelineNav();
  const nextTid = nav.nextTurnId;
  if (nextTid == null) return;
  const pov = state.spectatorPov;
  const key = spectatorCacheKey(nextTid, pov);
  if (!key || state.spectatorTurnCache.has(key) || state.prefetchInFlightKey === key) return;
  if (state.prefetchAbort) {
    state.prefetchAbort.abort();
    state.prefetchAbort = null;
  }
  const ac = new AbortController();
  const seq = state.spectatorNavSeq;
  const arenaCtx = state.spectatorArena
    ? { seriesId: state.spectatorArena.seriesId, gameIndex: state.spectatorArena.gameIndex }
    : null;
  const gid = state.spectatorGameId || state.gameState?.game_id;
  state.prefetchAbort = ac;
  state.prefetchInFlightKey = key;
  const req = arenaCtx
    ? api.arenaGetGame(arenaCtx.seriesId, arenaCtx.gameIndex, {
        turnId: nextTid,
        pov,
        signal: ac.signal,
      })
    : api.getPublicGame(gid, { turnId: nextTid, pov, signal: ac.signal });
  req
    .then((gs) => {
      if (seq !== state.spectatorNavSeq || pov !== state.spectatorPov) return;
      lruCacheSet(key, gs);
    })
    .catch(() => {})
    .finally(() => {
      if (state.prefetchInFlightKey === key) state.prefetchInFlightKey = null;
      if (state.prefetchAbort === ac) state.prefetchAbort = null;
    });
}

function syncArenaUrlTurn() {
  if (state.spectatorArena && state.gameState?.timeline?.current_turn_id != null) {
    setArenaUrlParams(
      state.spectatorArena.seriesId,
      state.spectatorArena.gameIndex,
      state.gameState.timeline.current_turn_id
    );
  }
}

function stopReplay(render = true) {
  if (state.replayTimer) {
    clearTimeout(state.replayTimer);
    state.replayTimer = null;
  }
  if (state.prefetchAbort) {
    state.prefetchAbort.abort();
    state.prefetchAbort = null;
    state.prefetchInFlightKey = null;
  }
  state.replayActive = false;
  state.replayPaused = false;
  syncArenaUrlTurn();
  if (render) syncTimelineControls();
}

async function exitReplay({ restoreOrigin = true } = {}) {
  const originTid = state.replayOriginTurnId;
  const originBranch = state.replayOriginBranch;
  stopReplay(false);
  state.replayOriginTurnId = null;
  state.replayOriginBranch = null;
  if (
    restoreOrigin &&
    originTid != null &&
    state.gameState &&
    state.gameState.timeline?.current_turn_id !== originTid
  ) {
    await checkoutTurnId(originTid, { keepBranch: originBranch, updateUrl: true });
    return;
  }
  syncTimelineControls();
}

function scheduleReplayTick() {
  if (state.replayTimer) {
    clearTimeout(state.replayTimer);
    state.replayTimer = null;
  }
  if (!state.replayActive || state.replayPaused) return;
  prefetchSpectatorTurn();
  state.replayTimer = setTimeout(async () => {
    state.replayTimer = null;
    if (!state.replayActive || state.replayPaused || state.replayScrubbing || !state.gameState) return;
    const nav = getTimelineNav();
    if (!nav.nextTurnId) {
      state.replayPaused = true;
      syncArenaUrlTurn();
      syncTimelineControls();
      toast(`Replay reached end of ${nav.activeBranch} (Yr ${nav.current?.year ?? state.gameState.view.year}).`);
      return;
    }
    await checkoutTurnId(nav.nextTurnId, { keepReplay: true, updateUrl: false });
    if (state.replayActive && !state.replayPaused) {
      scheduleReplayTick();
    }
  }, state.replaySpeedMs);
}

async function startReplay(fromTurnId = null, branchName = null) {
  if (!state.gameState) return;
  if (!state.replayActive) {
    state.replayOriginTurnId = state.gameState.timeline?.current_turn_id ?? null;
    state.replayOriginBranch =
      state.preferredBranch || state.gameState.timeline?.branch_name || null;
  }
  if (!hasImmutableHistoryReady()) {
    await refreshTimelineHistory();
  }
  if (branchName) state.preferredBranch = branchName;
  const nav = getTimelineNav();
  state.replayActive = true;
  state.replayPaused = false;
  closeModal("modal-timeline");
  const startId = fromTurnId ?? nav.branchPath[0]?.id ?? null;
  if (startId != null && startId !== state.gameState.timeline?.current_turn_id) {
    await checkoutTurnId(startId, { keepReplay: true, keepBranch: nav.activeBranch, updateUrl: false });
  } else {
    syncTimelineControls();
  }
  if (state.replayActive && !state.replayPaused) {
    scheduleReplayTick();
  }
}

async function refreshTimelineHistory() {
  const gid = state.gameState?.game_id;
  const pov = state.spectatorPov;
  const reqSeq = ++state.historyReqSeq;
  if (!gid) {
    state.historyNodes = [];
    state.historyGameId = null;
    state.historyPov = null;
    syncTimelineControls();
    return;
  }
  try {
    const res = state.spectatorArena
      ? await api.arenaGetHistory(
          state.spectatorArena.seriesId,
          state.spectatorArena.gameIndex,
          { pov: pov === "omniscient" ? null : pov }
        )
      : isSpectating()
        ? await api.getPublicHistory(gid, {
            pov: pov === "omniscient" ? null : pov,
          })
        : await api.getHistory(gid);
    if (reqSeq !== state.historyReqSeq || state.gameState?.game_id !== gid) return;
    state.historyGameId = gid;
    state.historyPov = isSpectating() ? pov : null;
    state.historyNodes = res.nodes || [];
    syncTimelineControls();
    if (!document.getElementById("modal-timeline")?.classList.contains("hidden")) {
      renderTimelineModal();
    }
  } catch {
    if (reqSeq === state.historyReqSeq) syncTimelineControls();
  }
}

function isSpectating() {
  return Boolean(state.gameState?.spectator);
}

function stopSpectatorPolling() {
  if (state.spectatorPollTimer != null) {
    clearInterval(state.spectatorPollTimer);
    state.spectatorPollTimer = null;
  }
  state.spectatorPollBusy = false;
}

function renderSpectatorNewTurnBanner() {
  const pending = state.spectatorPendingLatest;
  const show = Boolean(isSpectating() && pending && !state.replayActive);
  els.spectatorNewTurnBanner?.classList.toggle("hidden", !show);
  if (show && els.spectatorNewTurnText) {
    els.spectatorNewTurnText.textContent = `New turn resolved (Yr ${pending.year})`;
  }
}

function setSpectateUrlParam(gameId) {
  try {
    const url = new URL(window.location.href);
    if (gameId != null) {
      url.searchParams.set("spectate", String(gameId));
      url.searchParams.delete("arena_series");
      url.searchParams.delete("arena_game");
    } else {
      url.searchParams.delete("spectate");
    }
    window.history.replaceState({}, "", url.pathname + url.search + url.hash);
  } catch {
    // ignore restricted history environments
  }
}

function setArenaUrlParams(seriesId, gameIndex, turnId = null) {
  try {
    const url = new URL(window.location.href);
    if (seriesId != null && gameIndex != null) {
      url.searchParams.set("arena_series", String(seriesId));
      url.searchParams.set("arena_game", String(gameIndex));
      url.searchParams.delete("spectate");
      if (turnId != null && Number.isSafeInteger(Number(turnId)) && Number(turnId) >= 0) {
        url.searchParams.set("turn_id", String(Number(turnId)));
      } else {
        url.searchParams.delete("turn_id");
      }
    } else {
      url.searchParams.delete("arena_series");
      url.searchParams.delete("arena_game");
      url.searchParams.delete("turn_id");
    }
    window.history.replaceState({}, "", url.pathname + url.search + url.hash);
  } catch {
    // ignore restricted history environments
  }
}

function startSpectatorPolling() {
  stopSpectatorPolling();
  if (!isSpectating() || state.gameState?.status !== "active") return;
  state.spectatorPollTimer = window.setInterval(() => {
    pollSpectatorStatus().catch(() => {});
  }, 8000);
}

async function pollSpectatorStatus() {
  if (!isSpectating() || state.spectatorPollBusy) return;
  if (document.visibilityState !== "visible") return;
  const gid = state.spectatorGameId || state.gameState?.game_id;
  if (!gid) return;
  state.spectatorPollBusy = true;
  try {
    const st = await api.getPublicGameStatus(gid);
    if (!isSpectating() || (state.spectatorGameId || state.gameState?.game_id) !== gid) return;
    const curTid = state.gameState?.timeline?.current_turn_id ?? 0;
    if (st.latest_turn_id && st.latest_turn_id !== curTid) {
      state.spectatorTurnCache.clear();
      const canAutoAdvance =
        state.spectatorFollowLive &&
        !state.replayActive &&
        !anyModalOpen() &&
        Boolean(state.gameState?.timeline?.is_leaf);
      if (canAutoAdvance) {
        state.spectatorPendingLatest = null;
        renderSpectatorNewTurnBanner();
        await checkoutTurnId(st.latest_turn_id, { keepReplay: false });
        toast(`Live update: Year ${st.year}`);
      } else {
        state.spectatorPendingLatest = st;
        renderSpectatorNewTurnBanner();
      }
    }
    if (st.status === "finished" && state.gameState?.status !== "finished") {
      state.gameState.status = "finished";
      stopSpectatorPolling();
      renderHud();
    }
  } catch (err) {
    if (err?.status === 404) {
      await exitSpectatorMode();
      toast("This sector is no longer publicly viewable.", true);
    }
  } finally {
    state.spectatorPollBusy = false;
  }
}

async function enterSpectatorMode(
  gameId,
  { startReplayFromBeginning = false, pov = "omniscient", turnId = null } = {}
) {
  const seq = ++state.spectatorNavSeq;
  abortSpectatorRequests();
  state.spectatorTurnCache.clear();
  const ac = new AbortController();
  state.spectatorCheckoutAbort = ac;
  try {
    try {
      await flushPendingOrders();
    } catch {}
    if (seq !== state.spectatorNavSeq) return;
    cancelPendingSave();
    stopMpPolling();
    stopLobbyPolling();
    stopSpectatorPolling();
    stopReplay(false);
    let initialTurnId = turnId;
    let prefetchedHistory = null;
    if (startReplayFromBeginning && initialTurnId == null) {
      prefetchedHistory = await api.getPublicHistory(gameId, {
        pov: pov === "omniscient" ? null : pov,
      });
      if (seq !== state.spectatorNavSeq) return;
      initialTurnId = prefetchedHistory?.nodes?.[0]?.id ?? null;
    }
    const gs = await api.getPublicGame(gameId, {
      pov,
      turnId: initialTurnId,
      signal: ac.signal,
    });
    if (seq !== state.spectatorNavSeq) return;
    state.spectatorArena = null;
    state.spectatorGameId = Number(gameId);
    state.spectatorPov = pov;
    state.spectatorCompareOpen = false;
    state.spectatorFocusEmpireId = gs.spectator_empires?.[0]?.id ?? 1;
    state.spectatorListFilter = "all";
    state.spectatorFollowLive = false;
    state.spectatorPendingLatest = null;
    state.turnReplaysCache.clear();
    if (prefetchedHistory?.nodes) {
      state.historyGameId = Number(gameId);
      state.historyPov = pov;
      state.historyNodes = prefetchedHistory.nodes;
    }
    setSpectateUrlParam(gameId);
    closeModal("modal-auth", { force: true });
    closeModal("modal-games", { force: true });
    closeModal("modal-arena", { force: true });
    closeModal("modal-lobby");
    applyLoadedGame(gs, false, {
      clearLastGame: false,
      skipHistoryRefresh: Boolean(prefetchedHistory?.nodes?.length),
    });
    if (prefetchedHistory?.nodes) {
      syncTimelineControls();
    }
    if (gs.status === "finished" && gs.timeline?.current_turn_id != null) {
      lruCacheSet(spectatorCacheKey(gs.timeline.current_turn_id, pov), gs);
    }
    startSpectatorPolling();
    if (startReplayFromBeginning) {
      await startReplay(initialTurnId);
    } else {
      toast(`Spectating "${gs.name}" (Yr ${gs.game_status.year})`);
    }
  } catch (err) {
    if (err?.name === "AbortError" || seq !== state.spectatorNavSeq) return;
    setSpectateUrlParam(null);
    const errMsg = `Cannot spectate game: ${err.message}`;
    if (!state.gameState) {
      closeModal("modal-auth", { force: true });
      if (state.authUser) {
        try {
          await loadInitialGameForCurrentUser();
          toast(errMsg, true);
          return;
        } catch {}
      }
      await openGamesModal("public");
    }
    toast(errMsg, true);
  } finally {
    if (state.spectatorCheckoutAbort === ac) state.spectatorCheckoutAbort = null;
  }
}

async function enterArenaSpectatorMode(
  seriesId,
  gameIndex,
  { startAtFirstTurn = true, startReplayFromBeginning = false, pov = "omniscient", turnId = null } = {}
) {
  const sNum = Number(seriesId);
  const gNum = Number(gameIndex);
  const cachedSeriesDetail =
    state.spectatorArena?.seriesId === sNum ? state.spectatorArena.seriesDetail || null : null;
  const seq = ++state.spectatorNavSeq;
  abortSpectatorRequests();
  state.spectatorTurnCache.clear();
  const ac = new AbortController();
  state.spectatorCheckoutAbort = ac;
  try {
    try {
      await flushPendingOrders();
    } catch {}
    if (seq !== state.spectatorNavSeq) return;
    cancelPendingSave();
    stopMpPolling();
    stopLobbyPolling();
    stopSpectatorPolling();
    stopReplay(false);
    const histPromise = api.arenaGetHistory(sNum, gNum, {
      pov: pov === "omniscient" ? null : pov,
      signal: ac.signal,
    });
    const seriesPromise = cachedSeriesDetail
      ? Promise.resolve(cachedSeriesDetail)
      : api.arenaGetSeries(sNum, { signal: ac.signal }).catch(() => null);
    const [prefetchedHistory, seriesDetail] = await Promise.all([histPromise, seriesPromise]);
    if (seq !== state.spectatorNavSeq) return;
    const nodes = prefetchedHistory?.nodes || [];
    let initialTurnId = turnId;
    if (initialTurnId != null && nodes.length > 0 && !nodes.some((n) => n.id === initialTurnId)) {
      toast(`Turn #${initialTurnId} not found in this replay — opened Yr ${nodes[0].year}.`);
      initialTurnId = nodes[0].id;
    } else if (initialTurnId == null && (startAtFirstTurn || startReplayFromBeginning)) {
      initialTurnId = nodes[0]?.id ?? null;
    }
    const gs = await api.arenaGetGame(sNum, gNum, {
      pov,
      turnId: initialTurnId,
      signal: ac.signal,
    });
    if (seq !== state.spectatorNavSeq) return;
    state.spectatorArena = {
      seriesId: sNum,
      gameIndex: gNum,
      title: gs.name,
      seriesDetail: seriesDetail || null,
    };
    state.spectatorGameId = Number(gs.game_id);
    state.spectatorPov = pov;
    state.spectatorCompareOpen = Boolean(gs.spectator_omniscient && !isPhoneLayout());
    state.spectatorFocusEmpireId = gs.spectator_empires?.[0]?.id ?? 1;
    state.spectatorListFilter = "all";
    state.spectatorFollowLive = false;
    state.spectatorPendingLatest = null;
    state.turnReplaysCache.clear();
    const resolvedTid = gs.timeline?.current_turn_id ?? initialTurnId;
    lruCacheSet(spectatorCacheKey(resolvedTid, pov), gs);
    state.historyGameId = Number(gs.game_id);
    state.historyPov = pov;
    state.historyNodes = nodes;
    setArenaUrlParams(sNum, gNum, resolvedTid);
    closeModal("modal-auth", { force: true });
    closeModal("modal-games", { force: true });
    closeModal("modal-arena", { force: true });
    closeModal("modal-lobby");
    applyLoadedGame(gs, false, {
      clearLastGame: false,
      skipHistoryRefresh: nodes.length > 0,
    });
    syncTimelineControls();
    renderSpectatorCompareStrip();
    if (startReplayFromBeginning) {
      await startReplay(resolvedTid);
    } else {
      toast(`Spectating Arena "${gs.name}" (Yr ${gs.game_status.year})`);
    }
  } catch (err) {
    if (err?.name === "AbortError" || seq !== state.spectatorNavSeq) return;
    setArenaUrlParams(null, null, null);
    const errMsg = `Cannot open Arena replay: ${err.message}`;
    if (!state.gameState) {
      closeModal("modal-auth", { force: true });
      await openArenaModal("leaderboard", sNum);
    }
    toast(errMsg, true);
  } finally {
    if (state.spectatorCheckoutAbort === ac) state.spectatorCheckoutAbort = null;
  }
}

async function switchSpectatorPov(nextPov) {
  if (!isSpectating()) return;
  const gid = state.spectatorGameId || state.gameState?.game_id;
  const turnId = state.gameState?.timeline?.current_turn_id ?? null;
  const arenaCtx = state.spectatorArena
    ? { seriesId: state.spectatorArena.seriesId, gameIndex: state.spectatorArena.gameIndex }
    : null;
  if (!gid) return;
  const seq = ++state.spectatorNavSeq;
  abortSpectatorRequests();
  state.spectatorTurnCache.clear();
  const ac = new AbortController();
  state.spectatorCheckoutAbort = ac;
  try {
    const gs = arenaCtx
      ? await api.arenaGetGame(arenaCtx.seriesId, arenaCtx.gameIndex, {
          pov: nextPov,
          turnId,
          signal: ac.signal,
        })
      : await api.getPublicGame(gid, { pov: nextPov, turnId, signal: ac.signal });
    if (seq !== state.spectatorNavSeq) return;
    state.spectatorPov = nextPov;
    state.spectatorCompareOpen =
      nextPov === "omniscient" && Boolean(state.spectatorArena) && !isPhoneLayout();
    state.turnReplaysCache.clear();
    if (nextPov.startsWith("empire:")) {
      state.spectatorFocusEmpireId = Number(nextPov.slice(7)) || 1;
    }
    const resolvedTid = gs.timeline?.current_turn_id ?? turnId;
    if (arenaCtx || gs.status === "finished") {
      lruCacheSet(spectatorCacheKey(resolvedTid, nextPov), gs);
    }
    applyLoadedGame(gs, false, { clearLastGame: false });
    renderSpectatorCompareStrip();
    await refreshTimelineHistory();
  } catch (err) {
    if (err?.name === "AbortError" || seq !== state.spectatorNavSeq) return;
    toast(`Failed to switch perspective: ${err.message}`, true);
  } finally {
    if (state.spectatorCheckoutAbort === ac) state.spectatorCheckoutAbort = null;
  }
}

async function exitSpectatorMode() {
  const prevArenaSeriesId = state.spectatorArena?.seriesId ?? null;
  state.spectatorNavSeq++;
  abortSpectatorRequests();
  state.spectatorTurnCache.clear();
  stopSpectatorPolling();
  stopReplay(false);
  vcrViewer.stop();
  setSpectateUrlParam(null);
  setArenaUrlParams(null, null, null);
  state.spectatorArena = null;
  state.spectatorGameId = null;
  state.spectatorPov = "omniscient";
  state.spectatorCompareOpen = false;
  state.spectatorPendingLatest = null;
  state.spectatorFollowLive = false;
  state.historyPov = null;
  renderSpectatorNewTurnBanner();
  renderSpectatorCompareStrip();
  applyLoadedGame(null, false, { clearLastGame: false });
  if (prevArenaSeriesId != null) {
    await openArenaModal("leaderboard", prevArenaSeriesId);
    return;
  }
  if (state.authUser) {
    try {
      await loadInitialGameForCurrentUser();
      return;
    } catch {}
  }
  await openGamesModal("public");
}

function setGamesModalTab(tab) {
  const valid = tab === "new" || tab === "public" ? tab : "my";
  state.gamesModalTab = valid;
  els.gamesModalTabs?.querySelectorAll("[data-games-tab]").forEach((btn) => {
    const act = btn.dataset.gamesTab === valid;
    btn.classList.toggle("active", act);
    btn.setAttribute("aria-selected", String(act));
  });
  els.gamesTabMy?.classList.toggle("hidden", valid !== "my");
  els.gamesTabNew?.classList.toggle("hidden", valid !== "new");
  els.gamesTabPublic?.classList.toggle("hidden", valid !== "public");
}

async function openGamesModal(defaultTab = null) {
  mountRaceWizard(els.gamesRaceWizardHost);
  syncAuthUi();
  syncExportButtonState();
  const nextTab = defaultTab || (state.authUser ? "my" : "public");
  setGamesModalTab(nextTab);
  openModal("modal-games");
  if (nextTab === "public") {
    await refreshPublicGamesList();
  }
  await refreshScenariosList();
  if (state.authUser) {
    await refreshSavedGamesList();
  } else if (els.savedGamesList) {
    els.savedGamesList.innerHTML = `<div class="muted">Sign in to view, create, or manage your saved sectors. Guests can browse the <strong>Public Games</strong> tab anytime!</div>`;
  }
}

function formatPublicUpdatedLabel(ts) {
  if (!ts) return "";
  const iso = String(ts).includes("T") ? String(ts) : `${String(ts).replace(" ", "T")}Z`;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return String(ts);
  return d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

async function refreshPublicGamesList() {
  if (!els.publicGamesList) return;
  state.publicGamesLoading = true;
  els.publicGamesList.innerHTML = `<div class="muted">Loading public games...</div>`;
  try {
    const list = await api.listPublicGames({
      status: state.publicFilterStatus,
      type: state.publicFilterType,
    });
    if (!list.length) {
      els.publicGamesList.innerHTML = `<div class="muted">No public games match the current filters.</div>`;
      return;
    }
    els.publicGamesList.innerHTML = list
      .map((g) => {
        const isFinished = g.status === "finished";
        const statusBadge = isFinished
          ? `<span class="badge badge-ok">Finished • Yr ${g.year}</span>`
          : `<span class="badge badge-info">Ongoing • Yr ${g.year}</span>`;
        const typeBadge =
          Number(g.human_count || 0) >= 2
            ? `<span class="badge">Multiplayer (${g.human_count}H)</span>`
            : `<span class="badge">Solo vs AI</span>`;
        const players = (g.human_players || []).length
          ? g.human_players.join(", ")
          : g.host_username || "Unknown";
        const updated = formatPublicUpdatedLabel(g.updated_at);
        return `<div class="public-game-row">
          <div class="public-game-meta">
            <div class="public-game-title-line">
              <strong>${escHtml(g.name)}</strong>
              ${statusBadge}
              ${typeBadge}
            </div>
            <div class="muted small-note mono">
              Players: ${escHtml(players)} • ${g.num_empires} empires • ${g.turn_count} turns${updated ? ` • Updated ${escHtml(updated)}` : ""}
            </div>
          </div>
          <div class="row-actions" style="gap:6px;flex-wrap:wrap;">
            <button type="button" class="btn btn-sm btn-primary" data-pub-spectate="${g.id}">Spectate</button>
            ${isFinished ? `<button type="button" class="btn btn-sm btn-secondary" data-pub-replay="${g.id}">▶ Replay</button>` : ""}
            <button type="button" class="btn btn-sm btn-secondary" data-pub-copy="${g.id}">Copy Link</button>
          </div>
        </div>`;
      })
      .join("");

    els.publicGamesList.querySelectorAll("[data-pub-spectate]").forEach((btn) =>
      btn.addEventListener("click", () => {
        enterSpectatorMode(Number(btn.dataset.pubSpectate));
      })
    );
    els.publicGamesList.querySelectorAll("[data-pub-replay]").forEach((btn) =>
      btn.addEventListener("click", () => {
        enterSpectatorMode(Number(btn.dataset.pubReplay), { startReplayFromBeginning: true });
      })
    );
    els.publicGamesList.querySelectorAll("[data-pub-copy]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const url = spectateShareUrl(Number(btn.dataset.pubCopy), window.location.origin);
        copyTextWithFeedback(url, btn);
      })
    );
  } catch (err) {
    els.publicGamesList.innerHTML = `<div class="muted">Failed to load public games: ${escHtml(err.message)}</div>`;
  } finally {
    state.publicGamesLoading = false;
  }
}

function syncTimelineControls() {
  const gs = state.gameState;
  if (!gs) {
    if (els.btnTurnPrev) {
      els.btnTurnPrev.disabled = true;
      els.btnTurnPrev.classList.remove("hidden");
    }
    if (els.btnTurnNext) {
      els.btnTurnNext.disabled = true;
      els.btnTurnNext.classList.remove("hidden");
    }
    els.btnEndTurn?.classList.remove("btn-submitted");
    els.hudStatYear?.classList.remove("past-mode");
    els.pastTurnBanner?.classList.add("hidden");
    els.replayBar?.classList.add("hidden");
    syncBottomOverlayClasses();
    renderMpHud();
    return;
  }
  const isSpec = isSpectating();
  const isMp = gs.mode === "multi" && !isSpec;
  const tl = gs.timeline;
  const nav = getTimelineNav();
  const busy = state.resolvingTurn || state.checkingOut;
  const hasPrev = Boolean(nav.prevTurnId ?? tl?.parent_turn_id);
  const hasNext = Boolean(nav.nextTurnId ?? tl?.child_turn_ids?.length);
  if (els.btnTurnPrev) {
    els.btnTurnPrev.disabled = isMp || busy || !hasPrev;
    els.btnTurnPrev.classList.toggle("hidden", isMp);
  }
  if (els.btnTurnNext) {
    els.btnTurnNext.disabled = isMp || busy || !hasNext;
    els.btnTurnNext.classList.toggle("hidden", isMp);
  }
  const bName = tl?.branch_name || "Main";
  if (els.hudBranchLbl) {
    els.hudBranchLbl.textContent = bName === "Main" ? "Year" : bName.slice(0, 12);
    els.hudBranchLbl.title = `Active timeline branch: ${bName}`;
  }
  const isPast = !isMp && !isSpec && (tl ? !tl.is_leaf : false);
  els.hudStatYear?.classList.toggle("past-mode", isPast);
  if (els.btnEndTurn) {
    els.btnEndTurn.classList.toggle("hidden", isSpec);
    if (!isSpec) {
      const wasmWaiting =
        gs.wasm_turn_status === "pending" || gs.wasm_turn_status === "running";
      if (wasmWaiting) {
        els.btnEndTurn.disabled = true;
        els.btnEndTurn.classList.remove("btn-submitted");
        els.btnEndTurn.textContent = "Bots Thinking…";
        els.btnEndTurn.title = "Waiting for Arena WASM bot worker to resolve this turn";
      } else if (isMp) {
        els.btnEndTurn.disabled = state.resolvingTurn;
        const sub = Boolean(gs.viewer_submitted);
        els.btnEndTurn.textContent = sub ? "Submitted ✓" : "Submit Turn";
        els.btnEndTurn.classList.toggle("btn-submitted", sub);
        els.btnEndTurn.title = sub
          ? "Orders submitted — click to unsubmit before turn resolves"
          : "Submit Orders & Mark Turn Ready (Space)";
      } else {
        els.btnEndTurn.disabled = state.resolvingTurn;
        els.btnEndTurn.classList.remove("btn-submitted");
        els.btnEndTurn.textContent = isPast ? "Fork Turn +" : "End Turn ▶";
        els.btnEndTurn.title = isPast
          ? "Resolve turn from this past year as a new non-destructive fork"
          : "Submit Orders & Advance Year (Space)";
      }
    }
  }
  renderSpectatorNewTurnBanner();
  if (els.pastTurnBanner) {
    const showBanner = isPast && !state.replayActive;
    els.pastTurnBanner.classList.toggle("hidden", !showBanner);
    if (showBanner && els.pastTurnText) {
      els.pastTurnText.textContent = `Viewing Yr ${gs.game_status.year} (${bName}) • End Turn creates a new fork`;
    }
  }
  if (els.replayBar) {
    const showBar = isReplayBarVisible();
    els.replayBar.classList.toggle("hidden", !showBar);
    if (showBar) {
      const bNav = findBattleNavigation(nav.branchPath, gs.timeline?.current_turn_id ?? null);
      const lastNode = nav.branchPath[nav.branchPath.length - 1];
      const latestYear = lastNode?.year ?? gs.game_status.year;
      const isPlaying = state.replayActive && !state.replayPaused;
      if (els.replayStatus && !state.replayScrubbing) {
        els.replayStatus.textContent = isSpec
          ? spectatorYearLabel(gs.game_status.year, latestYear)
          : `Yr ${gs.game_status.year}${isPhoneLayout() ? "" : ` (${bName})`}`;
      }
      if (els.btnReplayPlay) {
        els.btnReplayPlay.textContent = isPlaying ? "||" : "▶";
        els.btnReplayPlay.title = isPlaying ? "Pause Replay (Space)" : "Play Replay (Space)";
      }
      if (els.btnReplaySpeed) {
        els.btnReplaySpeed.textContent = REPLAY_SPEED_LABELS[state.replaySpeedMs] || "1x";
      }
      if (els.btnReplayStart) {
        els.btnReplayStart.disabled = !nav.branchPath.length || nav.currentIndexInPath <= 0;
      }
      if (els.btnReplayPrevBattle) {
        els.btnReplayPrevBattle.disabled = bNav.prevBattleId == null;
        els.btnReplayPrevBattle.title =
          bNav.prevBattleYear != null
            ? `Previous Battle: Yr ${bNav.prevBattleYear} ([)`
            : "No earlier battle turn ([)";
      }
      if (els.btnReplayNextBattle) {
        els.btnReplayNextBattle.disabled = bNav.nextBattleId == null;
        els.btnReplayNextBattle.title =
          bNav.nextBattleYear != null
            ? `Next Battle: Yr ${bNav.nextBattleYear} (])`
            : "No later battle turn (])";
      }
      if (els.btnReplayBack5) els.btnReplayBack5.disabled = !hasPrev;
      if (els.btnReplayPrev) els.btnReplayPrev.disabled = (!isSpec && busy) || !hasPrev;
      if (els.btnReplayNext) els.btnReplayNext.disabled = (!isSpec && busy) || !hasNext;
      if (els.btnReplayFwd5) els.btnReplayFwd5.disabled = !hasNext;
      if (els.replayScrubber && !state.replayScrubbing) {
        const maxIdx = Math.max(0, nav.branchPath.length - 1);
        els.replayScrubber.max = String(maxIdx);
        els.replayScrubber.value = String(Math.max(0, nav.currentIndexInPath));
        els.replayScrubber.disabled = maxIdx === 0;
      }
      if (els.btnReplayVcr) {
        els.btnReplayVcr.classList.toggle("hidden", !bNav.currentHasBattles);
      }
      els.btnReplayStay?.classList.toggle("hidden", isSpec);
      els.btnReplayExit?.classList.toggle("hidden", isSpec);
    }
  }
  syncBottomOverlayClasses();
  renderMpHud();
}

async function checkoutTurnId(
  turnId,
  { keepReplay = false, keepBranch = null, updateUrl = false } = {}
) {
  const gs = state.gameState;
  if (!gs || turnId == null) return;
  const isSpec = isSpectating();
  if (!isSpec && isServerBusy()) return;
  if (!keepReplay && state.replayActive) stopReplay(false);
  if (keepBranch) state.preferredBranch = keepBranch;

  const pov = state.spectatorPov;
  const arenaCtx = state.spectatorArena
    ? { seriesId: state.spectatorArena.seriesId, gameIndex: state.spectatorArena.gameIndex }
    : null;
  const gid = gs.game_id;
  const cacheKey = isSpec ? spectatorCacheKey(turnId, pov) : null;
  const cached = cacheKey ? lruCacheGet(cacheKey) : undefined;
  const skipHist = hasImmutableHistoryReady();

  if (cached) {
    if (isSpec && cached.timeline?.is_leaf) state.spectatorPendingLatest = null;
    if (updateUrl && arenaCtx) setArenaUrlParams(arenaCtx.seriesId, arenaCtx.gameIndex, turnId);
    applyLoadedGame(cached, true, { clearLastGame: false, skipHistoryRefresh: skipHist });
    renderSpectatorCompareStrip();
    if (isSpec && state.replayActive && !state.replayPaused) prefetchSpectatorTurn();
    return;
  }

  let seq = null;
  let ac = null;
  if (isSpec) {
    seq = ++state.spectatorNavSeq;
    abortSpectatorRequests();
    ac = new AbortController();
    state.spectatorCheckoutAbort = ac;
  }
  state.checkingOut = true;
  syncTimelineControls();
  setSync("Loading turn...", "dirty");
  try {
    if (!isSpec) {
      if (gs.timeline?.is_leaf) {
        try {
          await flushPendingOrders();
        } catch {
          // Proceed with checkout even if leaf flush fails
        }
      } else {
        cancelPendingSave();
        await state.saveChain.catch(() => {});
      }
    }
    const nextState = arenaCtx
      ? await api.arenaGetGame(arenaCtx.seriesId, arenaCtx.gameIndex, {
          turnId,
          pov,
          signal: ac?.signal || null,
        })
      : isSpec
        ? await api.getPublicGame(gid, {
            turnId,
            pov,
            signal: ac?.signal || null,
          })
        : await api.checkoutTurn(gid, turnId);
    if (isSpec && seq !== state.spectatorNavSeq) return;
    if (cacheKey) lruCacheSet(cacheKey, nextState);
    if (isSpec && nextState.timeline?.is_leaf) {
      state.spectatorPendingLatest = null;
    }
    if (!keepBranch && nextState.timeline?.branch_name) {
      const navAfter = buildTimelineNavigation(
        state.historyNodes,
        nextState.timeline.current_turn_id,
        state.preferredBranch
      );
      if (!navAfter.branchPath.some((n) => n.id === nextState.timeline.current_turn_id)) {
        state.preferredBranch = nextState.timeline.branch_name;
      }
    }
    if (updateUrl && arenaCtx) {
      setArenaUrlParams(
        arenaCtx.seriesId,
        arenaCtx.gameIndex,
        nextState.timeline?.current_turn_id ?? turnId
      );
    }
    applyLoadedGame(nextState, true, {
      clearLastGame: false,
      skipHistoryRefresh: skipHist,
    });
    renderSpectatorCompareStrip();
    if (isSpec && state.replayActive && !state.replayPaused) prefetchSpectatorTurn();
  } catch (err) {
    if (err?.name === "AbortError" || (isSpec && seq !== state.spectatorNavSeq)) return;
    if (state.replayActive) stopReplay();
    setSync("Error", "error");
    toast(`Checkout failed: ${err.message}`, true);
  } finally {
    if (!isSpec || seq === state.spectatorNavSeq) {
      state.checkingOut = false;
      if (state.spectatorCheckoutAbort === ac) state.spectatorCheckoutAbort = null;
      syncTimelineControls();
    }
  }
}

function formatSparkReadout(bar, metric, sparkLabels = null) {
  if (!bar) return "No turns recorded";
  if (!bar.battleCount) return `Yr ${bar.year} • Quiet turn (0 battles)`;
  const bWord = bar.battleCount === 1 ? "1 battle" : `${bar.battleCount} battles`;
  if (sparkLabels?.mode === "public_omni") {
    if (metric === "ships") {
      return `Yr ${bar.year} • ${bWord} • Total Lost ${bar.friendlyShips + bar.enemyShips} ships`;
    }
    return `Yr ${bar.year} • ${bWord} • Total Lost ${formatCompactMass(bar.friendlyKt + bar.enemyKt)}`;
  }
  if (sparkLabels?.mode === "arena_omni") {
    if (metric === "ships") {
      return `Yr ${bar.year} • ${bWord} • ${sparkLabels.botBName} Lost ${bar.enemyShips} / ${sparkLabels.botAName} Lost ${bar.friendlyShips} ships`;
    }
    return `Yr ${bar.year} • ${bWord} • ${sparkLabels.botBName} Lost ${formatCompactMass(bar.enemyKt)} / ${sparkLabels.botAName} Lost ${formatCompactMass(bar.friendlyKt)}`;
  }
  if (metric === "ships") {
    return `Yr ${bar.year} • ${bWord} • Killed ${bar.enemyShips} / Lost ${bar.friendlyShips} ships`;
  }
  return `Yr ${bar.year} • ${bWord} • Killed ${formatCompactMass(bar.enemyKt)} / Lost ${formatCompactMass(bar.friendlyKt)}`;
}

async function openHistoricalTurnVcr(turnId, replayIndex = 0, arenaCtxOverride = null) {
  const gs = state.gameState;
  const arenaCtx = arenaCtxOverride || state.spectatorArena;
  if ((!gs && !arenaCtx) || turnId == null) return;
  const povParam = arenaCtxOverride
    ? null
    : state.spectatorPov === "omniscient"
      ? null
      : state.spectatorPov;
  const povKey = arenaCtx
    ? (povParam ?? "omni")
    : isSpectating()
      ? (povParam ?? "omni")
      : "self";
  const cacheKey = `${arenaCtx ? `arena:${arenaCtx.seriesId}:${arenaCtx.gameIndex}` : gs.game_id}:${turnId}:${povKey}`;
  let replays = state.turnReplaysCache.get(cacheKey);
  if (!replays) {
    if (state.loadingTurnVcrKey === cacheKey) return;
    state.loadingTurnVcrKey = cacheKey;
    try {
      const res = arenaCtx
        ? await api.arenaGetTurnReplays(arenaCtx.seriesId, arenaCtx.gameIndex, turnId, {
            pov: povParam,
          })
        : isSpectating()
          ? await api.getPublicTurnReplays(gs.game_id, turnId, {
              pov: povParam,
            })
          : await api.getTurnReplays(gs.game_id, turnId);
      replays = res.replays || [];
      state.turnReplaysCache.set(cacheKey, replays);
    } catch (err) {
      toast(`Failed to load battle VCR: ${err.message}`, true);
      return;
    } finally {
      state.loadingTurnVcrKey = null;
    }
  }
  if (!replays.length) {
    toast("No player-visible battle replays recorded on that turn.", true);
    return;
  }
  if (!state.catalog) {
    try {
      state.catalog = await api.getCatalog();
    } catch {}
  }
  openModal("modal-vcr");
  // Battles from an arena game that isn't the one on screen have no names to go with them.
  const onScreen =
    !arenaCtxOverride ||
    (state.spectatorArena?.seriesId === arenaCtxOverride.seriesId &&
      state.spectatorArena?.gameIndex === arenaCtxOverride.gameIndex);
  vcrViewer.open(replays, replayIndex, state.catalog, onScreen ? empireNames() : null);
}

function renderTimelineModal() {
  const body = els.timelineModalBody;
  const gs = state.gameState;
  if (!body || !gs) return;
  const isSpec = isSpectating();
  const isMp = gs.mode === "multi" && !isSpec;
  const prevNodesScroll = body.querySelector(".timeline-nodes-list")?.scrollTop ?? null;
  const nav = getTimelineNav();
  const path = nav.branchPath || [];
  const curId = gs.timeline?.current_turn_id ?? nav.current?.id;
  const sliderMax = Math.max(0, path.length - 1);
  const sliderVal = nav.currentIndexInPath >= 0 ? nav.currentIndexInPath : sliderMax;
  const canLatest = nav.latestTurnId != null && nav.latestTurnId !== curId;
  const metric = state.timelineMetric === "ships" ? "ships" : "kt";
  const sparkLabels = gs.spectator_omniscient
    ? state.spectatorArena
      ? {
          mode: "arena_omni",
          botAName: gs.seats?.[0]?.username || "Bot A",
          botBName: gs.seats?.[1]?.username || "Bot B",
        }
      : { mode: "public_omni" }
    : null;
  const spark = computeTimelineSparklineBars(path, metric);
  const activeSparkBar =
    spark.bars.find((b) => b.id === state.timelineExpandedTurnId) ||
    spark.bars[sliderVal] ||
    spark.bars[spark.bars.length - 1] ||
    null;

  const vw = Math.max(360, Math.max(1, spark.bars.length) * 6);
  const colW = vw / Math.max(1, spark.bars.length);
  const barW = Math.max(1.4, colW * 0.76);
  const sparkBarsSvg = spark.bars
    .map((b, i) => {
      const x = i * colW;
      const bx = x + (colW - barW) / 2;
      const isViewing = i === sliderVal;
      const isInspected = b.id === state.timelineExpandedTurnId;
      const bgHighlight = isInspected
        ? `<rect x="${x.toFixed(2)}" y="0" width="${colW.toFixed(2)}" height="46" fill="rgba(230, 180, 80, 0.18)" />`
        : isViewing
          ? `<rect x="${x.toFixed(2)}" y="0" width="${colW.toFixed(2)}" height="46" fill="rgba(116, 179, 199, 0.16)" />`
          : "";
      const upH = b.upFrac > 0 ? Math.max(2.5, b.upFrac * 19.5) : 0;
      const dnH = b.downFrac > 0 ? Math.max(2.5, b.downFrac * 19.5) : 0;
      const upRect =
        upH > 0
          ? `<rect x="${bx.toFixed(2)}" y="${(23 - upH).toFixed(2)}" width="${barW.toFixed(2)}" height="${upH.toFixed(2)}" fill="var(--accent)" rx="0.7" />`
          : "";
      const dnRect =
        dnH > 0
          ? `<rect x="${bx.toFixed(2)}" y="23" width="${barW.toFixed(2)}" height="${dnH.toFixed(2)}" fill="var(--danger-text)" rx="0.7" />`
          : "";
      const standoffDot =
        b.battleCount > 0 && upH === 0 && dnH === 0
          ? `<rect x="${bx.toFixed(2)}" y="21.5" width="${barW.toFixed(2)}" height="3" fill="var(--accent)" opacity="0.65" rx="0.7" />`
          : "";
      const titleTxt = formatSparkReadout(b, metric, sparkLabels);
      return `<g>
        ${bgHighlight}${upRect}${dnRect}${standoffDot}
        <rect data-spark-idx="${i}" x="${x.toFixed(2)}" y="0" width="${colW.toFixed(2)}" height="46" fill="transparent"><title>${escHtml(titleTxt)}</title></rect>
      </g>`;
    })
    .join("");

  const branchesHtml = (nav.branches || [])
    .map((b) => {
      const isActive = b.name === nav.activeBranch;
      const forkMeta =
        b.forkFromYear != null
          ? `Forked from ${escHtml(b.forkFromBranch)} @ Yr ${b.forkFromYear}`
          : "Original timeline";
      const renameBlock = isMp
        ? `<span class="badge">Locked</span>`
        : isSpec
          ? `<span class="row-actions" style="gap:4px;">
              <button type="button" class="btn btn-sm ${isActive ? "btn-primary" : ""}" data-switch-branch="${escHtml(b.name)}" data-branch-tip="${b.latestTurnId}">${isActive ? "Active" : "Switch"}</button>
            </span>`
          : state.renamingBranch === b.name
          ? `<span class="row-actions" style="gap:4px;">
              <input id="rename-branch-input" type="text" value="${escHtml(b.name)}" maxlength="48" class="input-sm" style="width:130px;" />
              <button type="button" class="btn btn-sm btn-primary" data-save-branch="${escHtml(b.name)}">Save</button>
              <button type="button" class="btn btn-sm" data-cancel-branch="1">Cancel</button>
            </span>`
          : `<span class="row-actions" style="gap:4px;">
              <button type="button" class="btn btn-sm ${isActive ? "btn-primary" : ""}" data-switch-branch="${escHtml(b.name)}" data-branch-tip="${b.latestTurnId}">${isActive ? "Active" : "Switch"}</button>
              <button type="button" class="btn btn-sm" data-start-rename="${escHtml(b.name)}">Rename</button>
            </span>`;
      return `<div class="timeline-branch-row ${isActive ? "active" : ""}">
        <div>
          <strong>${escHtml(b.name)}</strong> ${b.isCurrent ? '<span class="badge">HEAD</span>' : ""}
          <div class="muted small-note">Yr ${b.minYear}–${b.maxYear} (${b.turnCount} turns${b.battleCount ? ` • ${b.battleCount} battle yrs` : ""}) • ${forkMeta}</div>
        </div>
        ${renameBlock}
      </div>`;
    })
    .join("");

  const allDesc = [...path].reverse();
  const battleTurnCount = allDesc.filter((n) => (n.battle_count ?? (n.has_battles ? 1 : 0)) > 0).length;
  const nodesDesc =
    state.timelineFilter === "battles"
      ? allDesc.filter((n) => (n.battle_count ?? (n.has_battles ? 1 : 0)) > 0)
      : allDesc;

  const nodesHtml = nodesDesc.length
    ? nodesDesc
        .map((n) => {
          const isCur = n.id === curId;
          const bCount = Number(n.battle_count ?? (n.has_battles ? 1 : 0)) || 0;
          const isExpanded = bCount > 0 && state.timelineExpandedTurnId === n.id;
          const fKt = Number(n.friendly_kt_lost || 0);
          const eKt = Number(n.enemy_kt_lost || 0);
          const fSh = Number(n.friendly_ships_lost || 0);
          const eSh = Number(n.enemy_ships_lost || 0);
          const pillLoss =
            sparkLabels?.mode === "public_omni" || sparkLabels?.mode === "arena_omni"
              ? metric === "ships"
                ? `${fSh + eSh} ships lost`
                : `${formatCompactMass(fKt + eKt)} lost`
              : metric === "ships"
                ? `-${fSh}/+${eSh} ships`
                : `-${formatCompactMass(fKt)} / +${formatCompactMass(eKt)}`;
          const battleBadge =
            bCount > 0
              ? `<button type="button" class="badge badge-warn timeline-battle-pill" data-toggle-turn-battles="${n.id}" title="Preview battles and watch 10×10 VCR without switching turns">⚔ ${bCount} • ${escHtml(pillLoss)} ${isExpanded ? "▴" : "▾"}</button>`
              : "";

          let drawerHtml = "";
          if (isExpanded) {
            const sites = Array.isArray(n.battles) && n.battles.length > 0 ? n.battles : null;
            const empNameMap = new Map((gs.spectator_empires || []).map((e) => [e.id, e.name]));
            const sitesRows = sites
              ? sites
                  .map((s) => {
                    let outcomeBadge;
                    let sbTags;
                    let detailLine;
                    if (gs.spectator_omniscient) {
                      const winnerName =
                        s.winner_empire != null
                          ? empNameMap.get(s.winner_empire) || `Empire #${s.winner_empire}`
                          : null;
                      outcomeBadge = winnerName
                        ? `<span class="badge badge-ok">Winner: ${escHtml(winnerName)}</span>`
                        : '<span class="badge">Draw</span>';
                      sbTags =
                        s.enemy_starbase_lost || s.friendly_starbase_lost
                          ? '<span class="badge badge-warn">Starbase Destroyed</span>'
                          : "";
                      detailLine =
                        sparkLabels?.mode === "arena_omni"
                          ? `${s.initial_friendly_ships + s.initial_enemy_ships} ships engaged • ${escHtml(sparkLabels.botAName)} Lost <span class="${s.friendly_ships_lost > 0 ? "danger-txt" : "muted"}">${s.friendly_ships_lost} (${escHtml(formatCompactMass(s.friendly_kt_lost))})</span> • ${escHtml(sparkLabels.botBName)} Lost <span class="${s.enemy_ships_lost > 0 ? "accent" : "muted"}">${s.enemy_ships_lost} (${escHtml(formatCompactMass(s.enemy_kt_lost))})</span>`
                          : `${s.initial_friendly_ships + s.initial_enemy_ships} ships engaged • Total Lost ${s.friendly_ships_lost + s.enemy_ships_lost} (${escHtml(formatCompactMass(s.friendly_kt_lost + s.enemy_kt_lost))})`;
                    } else {
                      const won = isTeammate(gs, s.winner_empire);
                      outcomeBadge = won
                        ? '<span class="badge badge-ok">Won</span>'
                        : s.winner_empire == null
                          ? '<span class="badge">Draw</span>'
                          : '<span class="badge badge-danger">Lost</span>';
                      sbTags = [
                        s.enemy_starbase_lost ? '<span class="badge badge-ok">+SB Kill</span>' : "",
                        s.friendly_starbase_lost ? '<span class="badge badge-danger">-SB Lost</span>' : "",
                      ]
                        .filter(Boolean)
                        .join(" ");
                      detailLine = `${s.initial_friendly_ships} vs ${s.initial_enemy_ships} ships • Lost <span class="${s.friendly_ships_lost > 0 ? "danger-txt" : "muted"}">${s.friendly_ships_lost} (${escHtml(formatCompactMass(s.friendly_kt_lost))})</span> • Killed <span class="${s.enemy_ships_lost > 0 ? "accent" : "muted"}">${s.enemy_ships_lost} (${escHtml(formatCompactMass(s.enemy_kt_lost))})</span>`;
                    }
                    return `<div class="timeline-vcr-site">
                      <div>
                        <div class="row-actions" style="gap:6px;">
                          ${outcomeBadge}
                          <strong>${escHtml(s.location_label)}</strong>
                          ${sbTags}
                        </div>
                        <div class="mono small-note muted" style="margin-top:2px;">
                          ${detailLine}
                        </div>
                      </div>
                      <button type="button" class="btn btn-sm btn-primary" data-watch-turn-vcr="${n.id}:${s.replay_index}">Watch VCR</button>
                    </div>`;
                  })
                  .join("")
              : `<div class="timeline-vcr-site">
                  <span class="muted small-note">Tactical battle replay recorded for Yr ${n.year}</span>
                  <button type="button" class="btn btn-sm btn-primary" data-watch-turn-vcr="${n.id}:0">Watch VCR</button>
                </div>`;
            drawerHtml = `<div class="timeline-vcr-drawer">${sitesRows}</div>`;
          }

          return `<div class="timeline-node-card ${isCur ? "active" : ""} ${isExpanded ? "expanded" : ""}" data-timeline-row="${n.id}">
            <div class="timeline-node-row">
              <div class="row-actions" style="gap:6px;">
                <strong class="mono">Yr ${n.year}</strong>
                <span class="badge">${escHtml(n.branch_name)}</span>
                ${battleBadge}
                ${isCur ? '<span class="accent small-note">• Viewing</span>' : ""}
              </div>
              <div class="row-actions" style="gap:4px;">
                ${bCount > 0 ? `<button type="button" class="btn btn-sm" data-toggle-turn-battles="${n.id}">${isExpanded ? "Hide VCR ▴" : "VCR Peek ▾"}</button>` : ""}
                ${
                  isMp
                    ? ""
                    : `<button type="button" class="btn btn-sm" data-replay-from="${n.id}">Replay ▶</button>
                       <button type="button" class="btn btn-sm ${isCur ? "" : "btn-primary"}" data-checkout-tid="${n.id}" ${isCur ? "disabled" : ""}>${isCur ? "Current" : "Load"}</button>`
                }
              </div>
            </div>
            ${drawerHtml}
          </div>`;
        })
        .join("")
    : `<div class="muted small-note" style="padding:8px;">No battle turns recorded on this branch yet.</div>`;

  body.innerHTML = `
    ${isMp ? '<div class="muted small-note" style="margin-bottom:6px;">Multiplayer Timeline Lock: History, battle VCRs, and score graphs remain readable; checkout and branching are disabled.</div>' : ""}
    <div class="timeline-scrub-box">
      <div class="row-between" style="flex-wrap:wrap;gap:8px;margin-bottom:6px;">
        <div>
          <strong>Branch: ${escHtml(nav.activeBranch)}</strong>
          <span class="muted small-note">${timelineViewingNoteHtml(gs.game_status.year, gs.timeline?.branch_name)}</span>
        </div>
        <div class="row-actions" style="gap:6px;">
          <button type="button" id="btn-modal-scores" class="btn btn-sm" title="Open SC2 Power &amp; Economy Graphs + Turning-Point Battle (F10)">${chartIconSvg()}<span>Graphs<span class="key-hint"> (F10)</span></span></button>
          ${isMp ? "" : `<button type="button" id="btn-modal-replay" class="btn btn-sm btn-primary" ${path.length < 2 ? "disabled" : ""}>▶ Watch Replay</button>`}
          ${isMp ? "" : `<button type="button" id="btn-modal-jump-latest" class="btn btn-sm" ${canLatest ? "" : "disabled"}>Jump to Latest</button>`}
        </div>
      </div>
      <div class="timeline-sparkline-head">
        <span class="small-note muted">
          ${
            sparkLabels?.mode === "public_omni"
              ? `Attrition (Total Lost):`
              : sparkLabels?.mode === "arena_omni"
                ? `Attrition (<span class="accent">▲ ${escHtml(sparkLabels.botBName)} Lost</span> / <span class="danger-txt">▼ ${escHtml(sparkLabels.botAName)} Lost</span>):`
                : `Attrition (<span class="accent">▲ Killed</span> / <span class="danger-txt">▼ Lost</span>):`
          }
          <strong id="timeline-spark-readout" class="mono" style="color:var(--text);">${escHtml(formatSparkReadout(activeSparkBar, metric, sparkLabels))}</strong>
        </span>
        <div class="quick-list">
          <button type="button" class="quick-chip ${metric === "kt" ? "active" : ""}" data-spark-metric="kt">Tonnage (kT)</button>
          <button type="button" class="quick-chip ${metric === "ships" ? "active" : ""}" data-spark-metric="ships">Ships</button>
        </div>
      </div>
      <div style="display:flex;flex-direction:column;gap:4px;">
        <svg id="timeline-sparkline" class="timeline-sparkline-svg" viewBox="0 0 ${vw} 46" preserveAspectRatio="none" role="img" aria-label="Turn attrition sparkline">
          <line x1="0" y1="23" x2="${vw}" y2="23" stroke="var(--border)" stroke-width="1" />
          ${sparkBarsSvg}
        </svg>
        <input id="timeline-scrubber" type="range" min="0" max="${sliderMax}" value="${sliderVal}" style="width:100%;" ${(sliderMax === 0 || isMp) ? "disabled" : ""} />
        <div class="row-between" style="gap:6px;">
          <span class="mono small-note muted">Yr ${path[0]?.year ?? gs.game_status.year}</span>
          <span id="timeline-scrub-preview" class="mono accent small-note">Yr ${path[sliderVal]?.year ?? gs.game_status.year}</span>
          <span class="mono small-note muted">Yr ${path[sliderMax]?.year ?? gs.game_status.year}</span>
        </div>
      </div>
    </div>
    <div class="timeline-section">
      <div class="layers-pop-title" style="margin-bottom:6px;">Branches &amp; Forks (${nav.branches.length})</div>
      ${branchesHtml || '<div class="muted">No history snapshots recorded yet.</div>'}
    </div>
    <div class="timeline-section" style="margin-bottom:0;">
      <div class="row-between" style="flex-wrap:wrap;gap:6px;margin-bottom:6px;">
        <div class="layers-pop-title" style="margin:0;">Turns on ${escHtml(nav.activeBranch)} (${path.length})</div>
        <div class="quick-list">
          <button type="button" class="quick-chip ${state.timelineFilter === "all" ? "active" : ""}" data-tl-filter="all">All (${path.length})</button>
          <button type="button" class="quick-chip ${state.timelineFilter === "battles" ? "active" : ""}" data-tl-filter="battles">Battles (${battleTurnCount})</button>
        </div>
      </div>
      <div class="timeline-nodes-list">${nodesHtml}</div>
    </div>
  `;

  const nodesListEl = body.querySelector(".timeline-nodes-list");
  if (nodesListEl && prevNodesScroll != null) {
    nodesListEl.scrollTop = prevNodesScroll;
  }

  const scrubber = body.querySelector("#timeline-scrubber");
  const scrubPreview = body.querySelector("#timeline-scrub-preview");
  const sparkReadout = body.querySelector("#timeline-spark-readout");
  scrubber?.addEventListener("input", () => {
    const idx = Number(scrubber.value);
    const picked = path[idx];
    if (picked && scrubPreview) scrubPreview.textContent = `Yr ${picked.year}`;
    if (spark.bars[idx] && sparkReadout) {
      sparkReadout.textContent = formatSparkReadout(spark.bars[idx], metric, sparkLabels);
    }
  });
  scrubber?.addEventListener("change", async () => {
    const picked = path[Number(scrubber.value)];
    if (picked && picked.id !== curId) {
      await checkoutTurnId(picked.id, { keepBranch: nav.activeBranch });
      renderTimelineModal();
    }
  });
  body.querySelectorAll("[data-spark-metric]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.timelineMetric = btn.dataset.sparkMetric === "ships" ? "ships" : "kt";
      renderTimelineModal();
    })
  );
  body.querySelectorAll("[data-tl-filter]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.timelineFilter = btn.dataset.tlFilter === "battles" ? "battles" : "all";
      renderTimelineModal();
    })
  );
  body.querySelectorAll("[data-spark-idx]").forEach((rect) => {
    const idx = Number(rect.dataset.sparkIdx);
    const bar = spark.bars[idx];
    rect.addEventListener("mouseenter", () => {
      if (bar && sparkReadout) sparkReadout.textContent = formatSparkReadout(bar, metric, sparkLabels);
    });
    rect.addEventListener("click", () => {
      const node = path[idx];
      if (!node) return;
      const bCount = Number(node.battle_count ?? (node.has_battles ? 1 : 0)) || 0;
      if (bCount === 0 && state.timelineFilter === "battles") {
        state.timelineFilter = "all";
      }
      state.timelineExpandedTurnId = bCount > 0 ? node.id : null;
      renderTimelineModal();
      const rowEl = body.querySelector(`[data-timeline-row="${node.id}"]`);
      rowEl?.scrollIntoView?.({ block: "nearest" });
    });
  });
  body.querySelectorAll("[data-toggle-turn-battles]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const tid = Number(btn.dataset.toggleTurnBattles);
      const opening = state.timelineExpandedTurnId !== tid;
      state.timelineExpandedTurnId = opening ? tid : null;
      renderTimelineModal();
      if (opening) {
        body.querySelector(`[data-timeline-row="${tid}"]`)?.scrollIntoView?.({ block: "nearest" });
      }
    })
  );
  body.querySelectorAll("[data-watch-turn-vcr]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const [tidStr, idxStr] = (btn.dataset.watchTurnVcr || "").split(":");
      const tid = Number(tidStr);
      const rIdx = Number(idxStr) || 0;
      if (Number.isFinite(tid)) {
        await openHistoricalTurnVcr(tid, rIdx);
      }
    })
  );
  body.querySelector("#btn-modal-scores")?.addEventListener("click", () => {
    openVictoryModal({ branch: nav.activeBranch });
  });
  body.querySelector("#btn-modal-replay")?.addEventListener("click", () => {
    startReplay(path[0]?.id ?? null, nav.activeBranch);
  });
  body.querySelector("#btn-modal-jump-latest")?.addEventListener("click", async () => {
    if (nav.latestTurnId) {
      await checkoutTurnId(nav.latestTurnId, { keepBranch: nav.activeBranch });
      renderTimelineModal();
    }
  });
  body.querySelectorAll("[data-switch-branch]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const bName = btn.dataset.switchBranch;
      const tipId = Number(btn.dataset.branchTip);
      state.preferredBranch = bName;
      await checkoutTurnId(tipId, { keepBranch: bName });
      renderTimelineModal();
    })
  );
  body.querySelectorAll("[data-start-rename]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.renamingBranch = btn.dataset.startRename;
      renderTimelineModal();
      body.querySelector("#rename-branch-input")?.focus();
    })
  );
  body.querySelectorAll("[data-cancel-branch]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.renamingBranch = null;
      renderTimelineModal();
    })
  );
  body.querySelectorAll("[data-save-branch]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const oldName = btn.dataset.saveBranch;
      const newName = body.querySelector("#rename-branch-input")?.value?.trim();
      if (!newName) return;
      try {
        const res = await api.renameBranch(gs.game_id, oldName, newName);
        state.historyNodes = res.nodes || state.historyNodes;
        if (state.preferredBranch === oldName) state.preferredBranch = newName;
        if (state.gameState?.timeline?.branch_name === oldName) {
          state.gameState.timeline.branch_name = newName;
        }
        state.renamingBranch = null;
        syncTimelineControls();
        renderTimelineModal();
      } catch (err) {
        toast(`Rename failed: ${err.message}`, true);
      }
    })
  );
  body.querySelectorAll("[data-checkout-tid]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const tid = Number(btn.dataset.checkoutTid);
      await checkoutTurnId(tid, { keepBranch: nav.activeBranch });
      closeModal("modal-timeline");
    })
  );
  body.querySelectorAll("[data-replay-from]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const tid = Number(btn.dataset.replayFrom);
      startReplay(tid, nav.activeBranch);
    })
  );
}

function renderArenaGameSelects() {
  const games = state.spectatorArena?.seriesDetail?.games;
  const show = Boolean(state.spectatorArena && Array.isArray(games) && games.length > 0);
  els.hudArenaGameSelect?.classList.toggle("hidden", !show);
  els.mobArenaGameWrap?.classList.toggle("hidden", !show);
  if (!show) return;
  const optsHtml = games
    .map((g) => {
      const unlocked = Boolean(g.replay_unlocked && g.has_turn_chunks);
      let label;
      if (!unlocked) {
        label = `G${g.game_index + 1} • Locked`;
      } else if (g.status !== "completed") {
        label = `G${g.game_index + 1} • Live`;
      } else {
        const res =
          g.winner_empire == null
            ? "Draw"
            : g.winner_empire === g.bot_empire_id
              ? "Win"
              : "Loss";
        label = `G${g.game_index + 1} • ${res} Yr ${g.final_year}`;
      }
      return `<option value="${g.game_index}" ${unlocked ? "" : "disabled"}>${escHtml(label)}</option>`;
    })
    .join("");
  const curIdx = String(state.spectatorArena.gameIndex);
  for (const sel of [els.hudArenaGameSelect, els.mobArenaGameSelect]) {
    if (!sel) continue;
    if (sel.innerHTML !== optsHtml) sel.innerHTML = optsHtml;
    sel.value = curIdx;
  }
}

function renderSpectatorCompareStrip() {
  const gs = state.gameState;
  const isOmni = Boolean(gs?.spectator && gs?.spectator_omniscient && gs?.omniscient);
  els.btnSpectatorCompare?.classList.toggle("hidden", !isOmni);
  els.btnMobSpectatorCompare?.classList.toggle("hidden", !isOmni);
  els.btnSpectatorCompare?.classList.toggle("active", Boolean(isOmni && state.spectatorCompareOpen));
  els.btnMobSpectatorCompare?.classList.toggle("active", Boolean(isOmni && state.spectatorCompareOpen));
  const strip = els.spectatorCompareStrip;
  if (!strip) return;
  if (!isOmni || !state.spectatorCompareOpen) {
    strip.classList.add("hidden");
    return;
  }
  const rows = computeHeadToHeadSnapshot(gs, state.catalog);
  if (!rows || !rows.length) {
    strip.classList.add("hidden");
    return;
  }
  strip.classList.remove("hidden");
  strip.innerHTML = rows
    .map((r) => {
      const focused = Number(state.spectatorFocusEmpireId) === r.id;
      return `
        <button type="button" class="compare-strip-row${focused ? " focused" : ""}" data-compare-empire="${r.id}">
          <span class="mono"><strong>E${r.id}</strong> ${escHtml(r.name)} (${escHtml(r.prt)})</span>
          <span class="mono" title="Planets / Starbases">${r.planets}p/${r.starbases}sb</span>
          <span class="mono" title="Annual Resources">${fmtCompactHud(r.resYr)} r/y</span>
          <span class="mono" title="Population">${formatCompactPop(r.pop)}</span>
          <span class="mono" title="Total Tech Sum">T${r.techSum}</span>
          <span class="mono" title="Ships">${r.totalShips} sh</span>
          <span class="compare-strip-sub mono">${escHtml(r.techStr)} • ${escHtml(r.hullSummary)} • ${r.factories}f/${r.mines}m</span>
        </button>
      `;
    })
    .join("");
  strip.querySelectorAll("[data-compare-empire]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const eid = Number(btn.dataset.compareEmpire);
      if (!Number.isInteger(eid) || eid <= 0) return;
      state.spectatorFocusEmpireId = eid;
      renderSpectatorCompareStrip();
      renderCurrentInspector();
      if (!document.getElementById("modal-tech")?.classList.contains("hidden")) {
        techTree.open(state.gameState, state.catalog);
      }
      if (!document.getElementById("modal-reports")?.classList.contains("hidden")) {
        reports.open(state.gameState, state.catalog);
      }
      if (!document.getElementById("modal-designer")?.classList.contains("hidden")) {
        designer.open(state.gameState, state.catalog);
      }
    })
  );
}

function renderHud() {
  const gs = state.gameState;
  if (!gs) return;
  const emp = gs.view.empire;
  const st = gs.game_status;

  const isSpec = Boolean(gs.spectator);
  els.hudGameName.textContent = gs.name;
  els.hudGameName.title = gs.name;
  const showPubBadge = !isSpec && Boolean(gs.public_spectate);
  els.hudPublicBadge?.classList.toggle("hidden", !showPubBadge);
  els.mobPublicBadge?.classList.toggle("hidden", !showPubBadge);

  els.hudResearchBox?.classList.toggle("hidden", isSpec);
  els.hudSpectatorBox?.classList.toggle("hidden", !isSpec);
  els.btnSpectatorScores?.classList.toggle("hidden", !isSpec);
  els.btnSpectatorExit?.classList.toggle("hidden", !isSpec);
  els.mobileSpectatorBar?.classList.toggle("hidden", !isSpec);
  els.mobResearchBox?.classList.toggle("hidden", isSpec);
  els.mobSpectatorControls?.classList.toggle("hidden", !isSpec);
  syncBottomOverlayClasses();
  syncExportButtonState();
  if (isSpec) {
    if (els.mobBarSpectatorBadge) {
      els.mobBarSpectatorBadge.textContent = state.spectatorArena
        ? "ARENA"
        : gs.status === "finished"
          ? "REPLAY"
          : "LIVE";
    }
    const povOptions = [
      `<option value="omniscient">Omniscient (All Empires)</option>`,
      ...(gs.spectator_empires || []).map(
        (e) =>
          `<option value="empire:${e.id}">E${e.id}: ${escHtml(e.name)} (${escHtml(e.prt_label)})</option>`
      ),
    ].join("");
    const curPov = state.spectatorPov || "omniscient";
    for (const sel of [els.hudSpectatorPov, els.mobBarSpectatorPov, els.mobMenuSpectatorPov]) {
      if (!sel) continue;
      if (sel.innerHTML !== povOptions) sel.innerHTML = povOptions;
      sel.value = curPov;
    }
    const showFollow = gs.status === "active";
    els.hudSpectatorFollowWrap?.classList.toggle("hidden", !showFollow);
    els.mobSpectatorFollowWrap?.classList.toggle("hidden", !showFollow);
    if (els.hudSpectatorFollow) els.hudSpectatorFollow.checked = Boolean(state.spectatorFollowLive);
    if (els.mobSpectatorFollow) els.mobSpectatorFollow.checked = Boolean(state.spectatorFollowLive);
    els.btnForceTurn?.classList.add("hidden");
    els.hudMpStatus?.classList.add("hidden");
    els.mobMpControls?.classList.add("hidden");
    els.btnEndTurn?.classList.add("hidden");
  }
  renderArenaGameSelects();
  renderSpectatorCompareStrip();

  els.hudYear.textContent = String(st.year);
  els.hudPlanets.textContent = String(st.owned_planets);
  els.hudPop.textContent = formatCompactPop(st.total_pop);
  els.hudPop.title = `${st.total_pop.toLocaleString()} colonists`;
  els.hudShips.textContent = String(st.total_ships);
  els.hudRes.textContent = fmtCompactHud(st.annual_resources_est);
  els.hudRes.title = `${st.annual_resources_est.toLocaleString()} res/yr`;

  if (st.victory_state !== "Playing") {
    els.hudVictoryBadge.textContent =
      st.victory_state === "Victory" ? "★ Victory ▾" : "✖ Defeat ▾";
    els.hudVictoryBadge.title = "View Victory & Galactic Score Graphs (F10)";
    els.hudVictoryBadge.setAttribute("role", "button");
    els.hudVictoryBadge.setAttribute("tabindex", "0");
    els.hudVictoryBadge.className = `badge ${st.victory_state === "Victory" ? "badge-ok" : "badge-danger"}`;
  } else {
    els.hudVictoryBadge.className = "badge hidden";
  }

  const activeField = gs.staged_orders?.research_field || emp.research_field;
  const activePct = gs.staged_orders?.research_pct ?? emp.research_pct;
  const nextCost = gs.tech_costs?.[activeField] || 0;

  if (!els.hudResearchField.options.length && state.catalog?.tech_fields) {
    els.hudResearchField.innerHTML = state.catalog.tech_fields
      .map((f) => `<option value="${f}">${f}</option>`)
      .join("");
  }
  els.hudResearchField.value = activeField;
  els.hudResearchPct.value = String(activePct);
  els.hudResearchPct.title = "Share of each colony's gross resources allocated to Research (unspent colony resources also spill into Research)";
  els.hudResearchPctVal.textContent = `${activePct}%`;
  const progressMap = emp.research_progress || {};
  const prog =
    progressMap[activeField] ??
    (Object.keys(progressMap).length === 0 && activeField === emp.research_field ? (emp.research_invested ?? 0) : 0);
  const rpYr = estimatedResearchRpYr(gs);
  els.hudResearchProgress.textContent = `${fmtCompactHud(prog)}/${fmtCompactHud(nextCost)} (+${fmtCompactHud(rpYr)}/yr)`;
  els.hudResearchProgress.title = `${prog.toLocaleString()} / ${nextCost.toLocaleString()} RP (+${rpYr.toLocaleString()} RP/yr)`;
  syncToastBottom();

  const nBattles = gs.view.recent_replays?.length || 0;
  els.vcrCountBadge.textContent = String(nBattles);
  els.vcrCountBadge.classList.toggle("hidden", nBattles === 0);
  if (els.mobVcrBadge) {
    els.mobVcrBadge.textContent = String(nBattles);
    els.mobVcrBadge.classList.toggle("hidden", nBattles === 0);
  }
  if (els.mobVcrDot) {
    els.mobVcrDot.textContent = String(nBattles);
    els.mobVcrDot.classList.toggle("hidden", nBattles === 0);
  }
  if (els.mobResearchField) {
    if (!els.mobResearchField.options.length && state.catalog?.tech_fields) {
      els.mobResearchField.innerHTML = state.catalog.tech_fields
        .map((f) => `<option value="${f}">${f}</option>`)
        .join("");
    }
    els.mobResearchField.value = activeField;
  }
  if (els.mobResearchPct) els.mobResearchPct.value = String(activePct);
  if (els.mobResearchPctVal) els.mobResearchPctVal.textContent = `${activePct}%`;
  if (els.mobResearchProgress) els.mobResearchProgress.textContent = `${prog} / ${nextCost} (+${rpYr}/yr)`;
  if (els.mobStatsGrid) {
    els.mobStatsGrid.innerHTML = `
      <div class="stat-cell"><div class="lbl">Colonies</div><div class="val">${st.owned_planets}</div></div>
      <div class="stat-cell"><div class="lbl">Population</div><div class="val">${st.total_pop.toLocaleString()}</div></div>
      <div class="stat-cell"><div class="lbl">Ships</div><div class="val">${st.total_ships}</div></div>
      <div class="stat-cell"><div class="lbl">Res / Year</div><div class="val res-color">${st.annual_resources_est}</div></div>
    `;
  }

  if (isSpec) {
    if (els.btnHudAlerts) els.btnHudAlerts.classList.add("hidden");
    closeAlertsPopover();
    if (els.mobAlertsList) els.mobAlertsList.innerHTML = "";
  } else {
    const alertsDigest = computePreTurnAlerts(gs, state.catalog, waitingColonies().map((p) => p.id));
    state.lastAlertsDigest = alertsDigest;
    if (els.btnHudAlerts) {
      const nAl = alertsDigest.alerts.length;
      els.btnHudAlerts.textContent = `! ${nAl}`;
      els.btnHudAlerts.title =
        nAl > 0
          ? `${nAl} pre-turn alert(s): ${alertsDigest.dangerCount} risk, ${alertsDigest.warnCount} check, ${alertsDigest.infoCount} info`
          : "No pending pre-turn alerts";
      els.btnHudAlerts.classList.toggle("hidden", nAl === 0);
      els.btnHudAlerts.classList.toggle("alert-danger", alertsDigest.dangerCount > 0);
      els.btnHudAlerts.classList.toggle(
        "alert-warn",
        alertsDigest.dangerCount === 0 && alertsDigest.warnCount > 0
      );
      if (nAl === 0) closeAlertsPopover();
    }
    renderAlertsContainers();
  }
  renderColonyCard();
  applyMobileSheetState();
  placeMapToolbar();
}

function inspectorSubject(id) {
  return `${state.activeTab}:${id ?? ""}`;
}

function captureInspectorUiState() {
  const root = els.inspectorContent;
  if (!root) return {};
  const scrollTop = els.inspectorScroll.scrollTop;
  const splitEl = root.querySelector("#fleet-split-details");
  if (splitEl) state.splitDetailsOpen = splitEl.open;
  const designSel = root.querySelector("#planet-design-select");
  const designQty = root.querySelector("#planet-design-qty");
  if (state.activeTab === "planet" && state.selection.type === "planet" && designSel) {
    state.planetDesignMemory.set(state.selection.id, {
      sel: designSel.value,
      qty: designQty?.value || "1",
    });
  }
  const active = document.activeElement;
  let focusInfo = null;
  if (active && root.contains(active)) {
    let selector = null;
    if (active.id) selector = `#${CSS.escape(active.id)}`;
    else {
      for (const attr of ["data-q-step", "data-cargo-slider", "data-cargo-num", "data-wp-up", "data-wp-dn", "data-wp-tr-mode", "data-wp-tr-amt", "data-wp-tr-slider", "data-wp-task", "data-wp-warp", "data-wp-lay-pct", "data-wp-patrol-rad", "data-wp-patrol-warp", "data-orbit-select"]) {
        const val = active.getAttribute(attr);
        if (val != null) {
          selector = `[${attr}="${CSS.escape(val)}"]`;
          break;
        }
      }
    }
    if (selector) {
      focusInfo = {
        selector,
        selStart: typeof active.selectionStart === "number" ? active.selectionStart : null,
        selEnd: typeof active.selectionEnd === "number" ? active.selectionEnd : null,
      };
    }
  }
  return { scrollTop, focusInfo };
}

function restoreInspectorUiState(snap) {
  const root = els.inspectorContent;
  if (!root || !snap) return;
  const splitEl = root.querySelector("#fleet-split-details");
  if (splitEl && state.splitDetailsOpen) splitEl.open = true;
  if (state.activeTab === "planet" && state.selection.type === "planet") {
    const saved = state.planetDesignMemory.get(state.selection.id);
    const designSel = root.querySelector("#planet-design-select");
    const designQty = root.querySelector("#planet-design-qty");
    if (saved && designSel && [...designSel.options].some((o) => o.value === saved.sel)) {
      designSel.value = saved.sel;
    }
    if (saved && designQty) {
      designQty.value = saved.qty;
    }
  }
  // On phones a panel fills the screen: another subject starts at its top
  const { type, id } = state.selection;
  const subject = inspectorSubject(state.activeTab === "fleet" && state.scannedFleet ? state.scannedFleet.id : type === state.activeTab ? id : null);
  const sameSubject = !isPhoneLayout() || subject === state.inspectorSubject;
  state.inspectorSubject = subject;
  els.inspectorScroll.scrollTop = sameSubject ? snap.scrollTop || 0 : 0;
  if (snap.focusInfo?.selector) {
    const target = root.querySelector(snap.focusInfo.selector);
    if (target && typeof target.focus === "function") {
      target.focus({ preventScroll: true });
      if (snap.focusInfo.selStart != null && typeof target.setSelectionRange === "function") {
        try {
          target.setSelectionRange(snap.focusInfo.selStart, snap.focusInfo.selEnd);
        } catch {
          // number/select inputs ignore selectionRange
        }
      }
    }
  }
}

function renderCurrentInspector() {
  const uiSnap = captureInspectorUiState();
  renderInspector(els.inspectorContent, {
    gameState: state.gameState,
    catalog: state.catalog,
    activeTab: state.activeTab,
    selection: state.selection,
    lastPlanetId: state.lastPlanetId,
    planetFilter: state.planetFilter,
    fleetFilter: state.fleetFilter,
    planetSearchQuery: state.planetSearchQuery,
    fleetSearchQuery: state.fleetSearchQuery,
    orbitSelectedFleetIds: state.orbitSelectedFleetIds,
    scannedFleet: state.scannedFleet,
    plotMode: starmap.plotMode,
    queueTemplate: state.queueTemplate,
    colonyTemplate: colonyTemplateItems(),
    onSaveColonyTemplate: saveColonyTemplate,
    onUseColonyTemplate: applyColonyTemplate,
    onShowColonyTemplate: openColoniesModal,
    isMobileQueue: isPhoneLayout(),
    hidePicker: isPhoneLayout() && !state.pickerOpen,
    mobileQueueX10: isPhoneLayout() && state.mobileQueueX10,
    onToggleMobileQueueX10: () => {
      state.mobileQueueX10 = !state.mobileQueueX10;
      renderCurrentInspector();
    },
    cargoDraft: state.cargoDraft,
    onSetCargoDraft: (draft) => {
      state.cargoDraft = draft;
    },
    onCopyQueueTemplate: (q) => {
      state.queueTemplate = JSON.parse(JSON.stringify(q || []));
      renderCurrentInspector();
      toast(`Copied ${state.queueTemplate.length} queue item(s) to template.`);
    },
    updateOrders,
    onToast: toast,
    onSelectPlanet: (pid) => {
      state.pickerOpen = false;
      if (state.lastPlanetId !== pid) state.orbitSelectedFleetIds.clear();
      clearPlotMode();
      state.selection = { type: "planet", id: pid };
      state.lastPlanetId = pid;
      setScannedFleet(null);
      starmap.setSelection(state.selection);
      const p =
        state.gameState?.view?.owned_planets?.find((x) => x.id === pid) ||
        state.gameState?.view?.planet_reports?.find((x) => x.id === pid);
      if (p) starmap.centerOn(p.x, p.y);
      renderCurrentInspector();
    },
    onSelectFleet: (fid) => {
      state.pickerOpen = false;
      state.selection = { type: "fleet", id: fid };
      setScannedFleet(null);
      starmap.setSelection(state.selection);
      const f =
        state.gameState?.view?.owned_fleets?.find((x) => x.id === fid) ||
        state.gameState?.omniscient?.fleets?.find((x) => x.id === fid);
      if (f) starmap.centerOn(f.x, f.y);
      renderCurrentInspector();
    },
    spectatorFocusEmpireId: state.spectatorFocusEmpireId,
    spectatorListFilter: state.spectatorListFilter,
    onSelectSpectatorFocusEmpire: (eid) => {
      state.spectatorFocusEmpireId = eid;
      renderCurrentInspector();
    },
    onSpectatorListFilter: (val) => {
      state.spectatorListFilter = val;
      renderCurrentInspector();
    },
    onOpenTechTree: () => {
      if (!state.gameState) return;
      techTree.open(state.gameState, state.catalog);
      openModal("modal-tech");
    },
    onJumpToFleet: (fid) => focusFleet(fid, { center: true }),
    onClearScannedFleet: () => {
      setScannedFleet(null);
      renderCurrentInspector();
    },
    onInspectEnemyDesign: (seenKey) => {
      if (!state.gameState || !seenKey) return;
      designer.openSeenDesign(state.gameState, state.catalog, seenKey);
      openModal("modal-designer");
    },
    onJumpLogTarget: (target) => {
      if (!target || !state.gameState) return;
      jumpToResolvedTarget(target);
      if (target.kind === "coords") {
        toast(`Centered map on ${target.label}.`);
      }
    },
    onSetFleetFilter: (mode) => {
      state.fleetFilter = mode || "all";
      renderCurrentInspector();
    },
    onSetPlanetFilter: (mode) => {
      state.planetFilter = mode || "all";
      renderCurrentInspector();
    },
    onSetPlanetSearch: (q) => {
      state.planetSearchQuery = q || "";
      renderCurrentInspector();
    },
    onSetFleetSearch: (q) => {
      state.fleetSearchQuery = q || "";
      renderCurrentInspector();
    },
    onCycleIdlePlanet: () => {
      const gs = state.gameState;
      const owned = gs?.view?.owned_planets || [];
      if (!owned.length) return;
      const idle = owned.filter((p) => isPlanetIdle(gs, p));
      if (!idle.length) {
        toast("All colonies currently have active build queues.");
        return;
      }
      const curId = state.selection.type === "planet" ? state.selection.id : state.lastPlanetId;
      const idx = idle.findIndex((p) => p.id === curId);
      const next = idle[(idx + 1) % idle.length];
      if (state.lastPlanetId !== next.id) state.orbitSelectedFleetIds.clear();
      state.selection = { type: "planet", id: next.id };
      state.lastPlanetId = next.id;
      setScannedFleet(null);
      starmap.setSelection(state.selection);
      starmap.centerOn(next.x, next.y);
      renderCurrentInspector();
    },
    onCycleIdleFleet: () => {
      const gs = state.gameState;
      const owned = gs?.view?.owned_fleets || [];
      if (!owned.length) return;
      const idle = owned.filter((f) => isFleetIdle(gs, f));
      if (!idle.length) {
        toast("All fleets currently have orders.");
        return;
      }
      const curId = state.selection.type === "fleet" ? state.selection.id : null;
      const idx = idle.findIndex((f) => f.id === curId);
      const next = idle[(idx + 1) % idle.length];
      state.selection = { type: "fleet", id: next.id };
      setScannedFleet(null);
      starmap.setSelection(state.selection);
      starmap.centerOn(next.x, next.y);
      renderCurrentInspector();
    },
    onToggleOrbitSelect: (fid, checked) => {
      if (checked) state.orbitSelectedFleetIds.add(fid);
      else state.orbitSelectedFleetIds.delete(fid);
      renderCurrentInspector();
    },
    onPlotWaypoint: plotFleetWaypoint,
    onMergeSelectedAtPlanet: (planetId, fleetIds) =>
      runMutation(async () => {
        if (!state.gameState || !fleetIds || fleetIds.length < 2) return;
        let lastGood = null;
        try {
          await flushPendingOrders();
          const targetId = fleetIds[0];
          let next = state.gameState;
          for (let i = 1; i < fleetIds.length; i++) {
            next = await api.mergeFleets(next.game_id, {
              source_fleet_id: fleetIds[i],
              target_fleet_id: targetId,
            });
            lastGood = next;
          }
          state.orbitSelectedFleetIds.clear();
          applyLoadedGame(next, true);
          state.selection = { type: "planet", id: planetId };
          state.lastPlanetId = planetId;
          starmap.setSelection(state.selection);
          renderCurrentInspector();
          toast(`Merged ${fleetIds.length} selected fleets at orbit.`);
        } catch (err) {
          if (lastGood) {
            state.orbitSelectedFleetIds.clear();
            applyLoadedGame(lastGood, true);
          }
          toast(err.message, true);
        }
      }),
    onGroupIdleByDesignAtPlanet: (planetId, groups) =>
      runMutation(async () => {
        if (!state.gameState || !groups || !groups.length) return;
        let lastGood = null;
        try {
          await flushPendingOrders();
          let next = state.gameState;
          let totalMerged = 0;
          let groupsMerged = 0;
          for (const group of groups) {
            if (!group || group.length < 2) continue;
            const targetId = group[0];
            for (let i = 1; i < group.length; i++) {
              next = await api.mergeFleets(next.game_id, {
                source_fleet_id: group[i],
                target_fleet_id: targetId,
              });
              lastGood = next;
            }
            totalMerged += group.length;
            groupsMerged += 1;
          }
          state.orbitSelectedFleetIds.clear();
          applyLoadedGame(next, true);
          state.selection = { type: "planet", id: planetId };
          state.lastPlanetId = planetId;
          starmap.setSelection(state.selection);
          renderCurrentInspector();
          toast(`Grouped ${totalMerged} idle fleets into ${groupsMerged} design fleet(s).`);
        } catch (err) {
          if (lastGood) {
            state.orbitSelectedFleetIds.clear();
            applyLoadedGame(lastGood, true);
          }
          toast(err.message, true);
        }
      }),
    onTogglePlotMode: (flag, fid) => {
      if (fid) state.selection = { type: "fleet", id: fid };
      starmap.setSelection(state.selection);
      starmap.setPlotMode(flag);
      if (flag && isPhoneLayout()) setMobileSheet("closed");
      syncMapModeButtons();
      renderCurrentInspector();
    },
    onOpenVcr: (idx = 0, focusTarget = null) => {
      if (focusTarget && Number.isFinite(focusTarget.x) && Number.isFinite(focusTarget.y)) {
        starmap.centerOn(focusTarget.x, focusTarget.y);
      }
      openModal("modal-vcr");
      vcrViewer.open(state.gameState?.view?.recent_replays || [], idx, state.catalog, empireNames());
    },
    onOpenTechTree: () => {
      if (!state.gameState) return;
      techTree.open(state.gameState, state.catalog);
      openModal("modal-tech");
    },
    onRenameFleet: (fleetId, name) =>
      runMutation(async () => {
        try {
          await flushPendingOrders();
          const next = await api.renameFleet(state.gameState.game_id, fleetId, name);
          applyLoadedGame(next, true);
          toast(`Renamed fleet to "${name}".`);
        } catch (err) {
          toast(err.message, true);
        }
      }),
    onMergeFleets: (req) =>
      runMutation(async () => {
        try {
          await flushPendingOrders();
          const next = await api.mergeFleets(state.gameState.game_id, req);
          applyLoadedGame(next, true);
          toast("Fleets merged.");
        } catch (err) {
          toast(err.message, true);
        }
      }),
    onSplitFleet: (req) =>
      runMutation(async () => {
        try {
          await flushPendingOrders();
          const res = await api.splitFleet(state.gameState.game_id, req);
          applyLoadedGame(res.state, true);
          toast(`Split off Fleet #${res.new_fleet_id}.`);
        } catch (err) {
          toast(err.message, true);
        }
      }),
    onTransferCargo: (req) =>
      runMutation(async () => {
        try {
          await flushPendingOrders();
          const next = await api.transferCargo(state.gameState.game_id, req);
          applyLoadedGame(next, true);
          toast("Cargo transferred.");
        } catch (err) {
          toast(err.message, true);
        }
      }),
    onTransferSalvage: (req) =>
      runMutation(async () => {
        try {
          await flushPendingOrders();
          const next = await api.transferSalvage(state.gameState.game_id, req);
          applyLoadedGame(next, true);
          toast("Salvage loaded.");
        } catch (err) {
          toast(err.message, true);
        }
      }),
    onTransferFuel: (req) =>
      runMutation(async () => {
        try {
          await flushPendingOrders();
          const next = await api.transferFuel(state.gameState.game_id, req);
          applyLoadedGame(next, true);
          toast("Fuel transferred.");
        } catch (err) {
          toast(err.message, true);
        }
      }),
  });
  restoreInspectorUiState(uiSnap);
  applyMobileSheetState();
}

function applyLoadedGame(
  nextState,
  keepSelection = false,
  { clearLastGame = true, keepSpectateUrl = false, skipHistoryRefresh = false } = {}
) {
  cancelPendingSave();
  if (!nextState) {
    stopReplay(false);
    vcrViewer.stop();
    state.gameState = null;
    state.spectatorGameId = null;
    state.spectatorArena = null;
    state.spectatorPendingLatest = null;
    state.spectatorFollowLive = false;
    if (!keepSpectateUrl) {
      setSpectateUrlParam(null);
      setArenaUrlParams(null, null);
    }
    state.replayOriginTurnId = null;
    state.replayOriginBranch = null;
    state.historyNodes = [];
    state.historyGameId = null;
    state.historyPov = null;
    state.preferredBranch = null;
    state.timelineExpandedTurnId = null;
    state.turnReplaysCache.clear();
    state.selection = { type: null, id: null };
    state.lastPlanetId = null;
    setScannedFleet(null);
    state.orbitSelectedFleetIds.clear();
    state.planetDesignMemory.clear();
    state.splitDetailsOpen = false;
    state.cargoDraft = null;
    starmap.setPlotMode(false);
    starmap.setRulerMode(false);
    syncMapModeButtons();
    if (clearLastGame && state.authUser) {
      localStorage.removeItem(lastGameStorageKey(state.authUser.id));
    }
    els.hudGameName.textContent = "No Sector Loaded";
    els.hudYear.textContent = "—";
    els.hudPlanets.textContent = "0";
    els.hudPop.textContent = "0";
    els.hudShips.textContent = "0";
    els.hudRes.textContent = "0";
    els.hudVictoryBadge.className = "badge hidden";
    els.hudPublicBadge?.classList.add("hidden");
    els.mobPublicBadge?.classList.add("hidden");
    els.hudResearchBox?.classList.add("hidden");
    els.hudSpectatorBox?.classList.add("hidden");
    els.btnSpectatorScores?.classList.add("hidden");
    els.btnSpectatorExit?.classList.add("hidden");
    els.mobileSpectatorBar?.classList.add("hidden");
    els.mobResearchBox?.classList.add("hidden");
    els.mobSpectatorControls?.classList.add("hidden");
    els.spectatorNewTurnBanner?.classList.add("hidden");
    els.spectatorCompareStrip?.classList.add("hidden");
    els.btnSpectatorCompare?.classList.add("hidden");
    els.btnMobSpectatorCompare?.classList.add("hidden");
    els.hudArenaGameSelect?.classList.add("hidden");
    els.mobArenaGameWrap?.classList.add("hidden");
    els.btnEndTurn?.classList.add("hidden");
    els.btnHudAlerts?.classList.add("hidden");
    closeAlertsPopover();
    els.vcrCountBadge.classList.add("hidden");
    stopMpPolling();
    stopSpectatorPolling();
    syncTimelineControls();
    syncExportButtonState();
    syncAuthUi();
    starmap.setState(null, state.selection);
    renderCurrentInspector();
    setSync("Ready", "");
    return;
  }

  const prevId = state.gameState?.game_id;
  const prevTurnId = state.gameState?.timeline?.current_turn_id ?? null;
  const nextTurnId = nextState.timeline?.current_turn_id ?? null;
  if (prevId !== nextState.game_id || prevTurnId !== nextTurnId) {
    state.cargoDraft = null;
  }
  if (prevId !== nextState.game_id) {
    stopReplay(false);
    state.replayOriginTurnId = null;
    state.replayOriginBranch = null;
    const keepPrefetchedHistory =
      skipHistoryRefresh &&
      state.historyGameId === Number(nextState.game_id) &&
      state.historyNodes.length > 0;
    if (!keepPrefetchedHistory) {
      state.historyNodes = [];
      state.historyGameId = null;
      state.historyPov = null;
    }
    state.preferredBranch = nextState.timeline?.branch_name || null;
    state.timelineExpandedTurnId = null;
    state.turnReplaysCache.clear();
  } else if (nextState.timeline?.branch_name) {
    if (!state.preferredBranch) state.preferredBranch = nextState.timeline.branch_name;
  }
  state.gameState = nextState;
  if (!nextState.spectator) {
    stopSpectatorPolling();
    state.spectatorGameId = null;
    state.spectatorArena = null;
    state.spectatorPendingLatest = null;
    setSpectateUrlParam(null);
    setArenaUrlParams(null, null);
    if (state.authUser) {
      localStorage.setItem(lastGameStorageKey(state.authUser.id), String(nextState.game_id));
    }
  }

  if (!keepSelection || prevId !== nextState.game_id) {
    vcrViewer.stop();
    const home =
      nextState.view.owned_planets.find((p) => p.is_homeworld) || nextState.view.owned_planets[0];
    state.selection = home ? { type: "planet", id: home.id } : { type: null, id: null };
    state.lastPlanetId = home?.id ?? null;
    state.planetFilter = "all";
    state.fleetFilter = "all";
    state.planetSearchQuery = "";
    state.fleetSearchQuery = "";
    state.unreadLogWarnings = 0;
    state.mobileSheet = "closed";
    syncTechWarnBadge();
    applyMobileSheetState();
    state.activeTab = "planet";
    setScannedFleet(null);
    state.orbitSelectedFleetIds.clear();
    state.planetDesignMemory.clear();
    state.splitDetailsOpen = false;
    state.cargoDraft = null;
    starmap.setPlotMode(false);
    starmap.setRulerMode(false);
    syncMapModeButtons();
    if (prevId !== nextState.game_id) clearAllToasts();
    document.querySelectorAll(".dock-tab").forEach((b) => {
      const active = b.dataset.tab === "planet";
      b.classList.toggle("active", active);
      b.setAttribute("aria-selected", active ? "true" : "false");
    });
  } else {
    if (
      state.selection.type === "fleet" &&
      !nextState.view.owned_fleets.some((f) => f.id === state.selection.id)
    ) {
      const firstFleet = nextState.view.owned_fleets[0];
      state.selection = firstFleet
        ? { type: "fleet", id: firstFleet.id }
        : { type: "planet", id: nextState.view.owned_planets[0]?.id ?? null };
    }
    if (state.selection.type !== "fleet") {
      clearPlotMode();
    }
    if (state.scannedFleet) {
      setScannedFleet(
        (nextState.view.scanned_fleets || []).find((f) => f.id === state.scannedFleet.id) || null
      );
    }
    const ownedIds = new Set(nextState.view.owned_fleets.map((f) => f.id));
    for (const id of [...state.orbitSelectedFleetIds]) {
      if (!ownedIds.has(id)) state.orbitSelectedFleetIds.delete(id);
    }
  }

  starmap.setState(nextState, state.selection);
  if (prevId !== nextState.game_id) {
    closeMapChooser();
    syncMapLayout();
    starmap.fitGalaxy();
  }
  renderHud();
  syncTimelineControls();
  syncAuthUi();
  renderCurrentInspector();
  if (!skipHistoryRefresh) {
    refreshTimelineHistory();
  }
  if (!document.getElementById("modal-tech")?.classList.contains("hidden")) {
    techTree.open(nextState, state.catalog);
  }
  if (!document.getElementById("modal-reports")?.classList.contains("hidden")) {
    reports.open(nextState, state.catalog);
  }
  if (!document.getElementById("modal-designer")?.classList.contains("hidden")) {
    designer.open(nextState, state.catalog);
  }
  setSync("Synced", "");
  if (nextState.mode === "multi" && nextState.status === "active") {
    startMpPolling();
  } else {
    stopMpPolling();
  }
  if (
    nextState.wasm_turn_status === "pending" ||
    nextState.wasm_turn_status === "running"
  ) {
    setSync("Bots thinking…", "dirty");
    startWasmTurnPolling();
  } else {
    stopWasmTurnPolling();
  }
}

async function refreshScenariosList() {
  const scenEl = document.getElementById("scenarios-list");
  if (!scenEl) return;
  try {
    const scenarios = await api.listScenarios();
    scenEl.innerHTML = scenarios
      .map(
        (s) => `<div class="saved-game-row" style="align-items:flex-start;">
          <div style="flex:1;padding-right:8px;">
            <div><span class="badge">${escHtml(s.milestone)}</span> <strong>${escHtml(s.name)}</strong> <span class="mono muted">• Yr ${s.year}</span></div>
            <div class="muted" style="font-size:max(var(--fs-min), calc(12.5px * var(--fs-scale)));margin-top:3px;">${escHtml(s.description)}</div>
          </div>
          <button class="btn btn-sm btn-primary" data-launch-scen="${escHtml(s.id)}">Launch</button>
        </div>`
      )
      .join("");
    scenEl.querySelectorAll("[data-launch-scen]").forEach((btn) =>
      btn.addEventListener("click", () => {
        if (promptSignInFromGamesModal("Sign in or create an account to launch a scenario.")) return;
        return runMutation(async () => {
          try {
            try { await flushPendingOrders(); } catch {}
            const gs = await api.createFromScenario({ scenario_id: btn.dataset.launchScen });
            applyLoadedGame(gs, false);
            closeModal("modal-games");
            toast(`Launched scenario "${gs.name}" (Yr ${gs.view.year}).`);
          } catch (err) {
            toast(err.message, true);
          }
        });
      })
    );
  } catch (err) {
    scenEl.innerHTML = `<div class="muted">Failed to load scenarios: ${escHtml(err.message)}</div>`;
  }
}

async function refreshSavedGamesList() {
  try {
    const list = await api.listGames();
    if (!list.length) {
      els.savedGamesList.innerHTML = `<div class="muted">No saved sectors yet. Create one above!</div>`;
      return;
    }
    els.savedGamesList.innerHTML = list
      .map((g) => {
        const isMp = g.mode === "multi";
        const isLobby = g.status === "lobby";
        const isHost = g.is_host !== false;
        const isPub = Boolean(g.public_spectate);
        const badge = isLobby
          ? g.human_count === 1
            ? `<span class="badge badge-info">Custom Setup</span>`
            : `<span class="badge badge-warn">Lobby ${g.filled_human_count}/${g.human_count}</span>`
          : isMp
            ? `<span class="badge">${g.status === "finished" ? "MP Done" : `MP ${g.submitted_count}/${g.human_count}`}</span>`
            : "";
        const pubBadge = isPub
          ? `<span class="badge badge-info">Public</span>`
          : `<span class="badge">Private</span>`;
        const actionBtn = isLobby
          ? `<button class="btn btn-sm btn-primary" data-open-lobby="${g.id}">${g.human_count === 1 ? "Open Setup" : "Open Lobby"}</button>`
          : `<button class="btn btn-sm btn-primary" data-load-gid="${g.id}">Load</button>`;
        const toggleInfo = canTogglePublicSpectate(g);
        const spectateBtn = isHost
          ? `<button class="btn btn-sm btn-secondary" data-toggle-spec-gid="${g.id}" data-spec-next="${toggleInfo.nextValue ? "1" : "0"}" ${!toggleInfo.allowed ? `disabled title="${escHtml(toggleInfo.reason)}"` : `title="${isPub ? "Set Private (hide from Public Games)" : "Publish to Public Games"}"`}>${isPub ? "Make Private" : "Make Public"}</button>`
          : "";
        const copyLinkBtn =
          !isLobby && isPub
            ? `<button class="btn btn-sm btn-secondary" data-copy-spec-gid="${g.id}" title="Copy shareable spectate link">Copy Link</button>`
            : "";
        const renameBtn =
          isHost && state.renamingGameId !== g.id
            ? `<button class="btn btn-sm btn-secondary" data-start-rename-gid="${g.id}">Rename</button>`
            : "";
        const delBtn = isHost
          ? `<button class="btn btn-sm btn-danger" data-del-gid="${g.id}">Delete</button>`
          : isLobby
            ? `<button class="btn btn-sm btn-danger" data-leave-lobby="${g.id}">Leave</button>`
            : "";
        const titleBlock =
          state.renamingGameId === g.id
            ? `<div class="game-rename-inline">
                <input id="rename-game-input-${g.id}" type="text" maxlength="60" value="${escHtml(g.name)}" class="input-sm" />
                <button type="button" class="btn btn-sm btn-primary" data-save-rename-gid="${g.id}">Save</button>
                <button type="button" class="btn btn-sm btn-secondary" data-cancel-rename-gid="1">Cancel</button>
              </div>`
            : `<strong>${escHtml(g.name)}</strong> ${badge} ${pubBadge}`;
        return `<div class="saved-game-row">
          <div>
            ${titleBlock}
            <span class="mono muted"> • Yr ${g.year} • Seed ${g.seed} • ${g.num_empires} Empires</span>
          </div>
          <div class="row-actions" style="flex-wrap:wrap;gap:6px;">
            ${actionBtn}
            ${spectateBtn}
            ${copyLinkBtn}
            ${renameBtn}
            ${delBtn}
          </div>
        </div>`;
      })
      .join("");

    els.savedGamesList.querySelectorAll("[data-start-rename-gid]").forEach((btn) =>
      btn.addEventListener("click", () => {
        state.renamingGameId = Number(btn.dataset.startRenameGid);
        refreshSavedGamesList().then(() => {
          document.getElementById(`rename-game-input-${state.renamingGameId}`)?.focus();
        });
      })
    );
    els.savedGamesList.querySelectorAll("[data-cancel-rename-gid]").forEach((btn) =>
      btn.addEventListener("click", () => {
        state.renamingGameId = null;
        refreshSavedGamesList();
      })
    );
    els.savedGamesList.querySelectorAll("[data-save-rename-gid]").forEach((btn) =>
      btn.addEventListener("click", async () => {
        const gid = Number(btn.dataset.saveRenameGid);
        const nextName = document.getElementById(`rename-game-input-${gid}`)?.value?.trim() || "";
        if (!nextName) {
          toast("Game name cannot be empty.", true);
          return;
        }
        try {
          const res = await api.renameGame(gid, nextName);
          state.renamingGameId = null;
          if (state.gameState?.game_id === gid) {
            state.gameState.name = res.name;
            renderHud();
          }
          toast(`Renamed sector to "${res.name}".`);
          await refreshSavedGamesList();
        } catch (err) {
          toast(`Rename failed: ${err.message}`, true);
        }
      })
    );
    els.savedGamesList.querySelectorAll("[data-toggle-spec-gid]").forEach((btn) =>
      btn.addEventListener("click", async () => {
        const gid = Number(btn.dataset.toggleSpecGid);
        const nextVal = btn.dataset.specNext === "1";
        try {
          const res = await api.setGameSpectate(gid, nextVal);
          if (state.gameState?.game_id === gid) {
            state.gameState.public_spectate = Boolean(res.public_spectate);
            renderHud();
          }
          toast(
            res.public_spectate
              ? "Public spectating enabled."
              : "Sector set to private (hidden from Public Games)."
          );
          await refreshSavedGamesList();
        } catch (err) {
          toast(err.message, true);
        }
      })
    );
    els.savedGamesList.querySelectorAll("[data-copy-spec-gid]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const url = spectateShareUrl(Number(btn.dataset.copySpecGid), window.location.origin);
        copyTextWithFeedback(url, btn);
      })
    );

    els.savedGamesList.querySelectorAll("[data-open-lobby]").forEach((btn) =>
      btn.addEventListener("click", () =>
        runMutation(async () => {
          try {
            try { await flushPendingOrders(); } catch {}
            closeModal("modal-games");
            await openLobbyModal(Number(btn.dataset.openLobby));
          } catch (err) {
            toast(err.message, true);
          }
        })
      )
    );
    els.savedGamesList.querySelectorAll("[data-load-gid]").forEach((btn) =>
      btn.addEventListener("click", () =>
        runMutation(async () => {
          try {
            try { await flushPendingOrders(); } catch {}
            const gs = await api.getGame(Number(btn.dataset.loadGid));
            applyLoadedGame(gs, false);
            closeModal("modal-games");
          } catch (err) {
            toast(err.message, true);
          }
        })
      )
    );
    els.savedGamesList.querySelectorAll("[data-del-gid]").forEach((btn) =>
      btn.addEventListener("click", () => {
        if (isServerBusy()) return;
        if (!armTwoClickConfirm(btn)) return;
        const delId = Number(btn.dataset.delGid);
        return runMutation(async () => {
          try {
            const wasActive = state.gameState?.game_id === delId;
            if (wasActive) cancelPendingSave();
            await api.deleteGame(delId);
            toast("Deleted saved sector.");
            const remaining = await api.listGames();
            if (wasActive) {
              const nextActive = remaining.find((g) => g.status !== "lobby");
              if (nextActive) {
                applyLoadedGame(await api.getGame(nextActive.id), false);
              } else {
                applyLoadedGame(null, false);
              }
            }
            await refreshSavedGamesList();
          } catch (err) {
            toast(err.message, true);
          }
        });
      })
    );
    els.savedGamesList.querySelectorAll("[data-leave-lobby]").forEach((btn) =>
      btn.addEventListener("click", () => {
        if (isServerBusy()) return;
        if (!armTwoClickConfirm(btn, "Leave?", 3500)) return;
        const leaveId = Number(btn.dataset.leaveLobby);
        return runMutation(async () => {
          try {
            await api.leaveLobby(leaveId);
            if (state.authUser) {
              const key = lastGameStorageKey(state.authUser.id);
              if (localStorage.getItem(key) === String(leaveId)) {
                localStorage.removeItem(key);
              }
            }
            if (state.lobbyState?.game_id === leaveId) {
              clearLobbyTimers();
              stopLobbyPolling();
              state.lobbyState = null;
              closeModal("modal-lobby");
            }
            toast("Left lobby.");
            await refreshSavedGamesList();
          } catch (err) {
            toast(err.message, true);
          }
        });
      })
    );
  } catch (err) {
    els.savedGamesList.innerHTML = `<div class="muted">Error loading list: ${escHtml(err.message)}</div>`;
  }
}

function renderMpHud() {
  const gs = state.gameState;
  const isMp = Boolean(gs && gs.mode === "multi");
  if (!isMp) {
    els.hudMpStatus?.classList.add("hidden");
    els.btnForceTurn?.classList.add("hidden");
    els.mobMpControls?.classList.add("hidden");
    els.btnMobForceTurn?.classList.add("hidden");
    return;
  }
  const humanSeats = (gs.seats || []).filter((s) => s.is_human);
  const subCount = humanSeats.filter((s) => s.submitted).length;
  const totalCount = humanSeats.length;
  const allSub = totalCount > 0 && subCount === totalCount;
  const seatSummary = humanSeats
    .map((s) => `${s.username || `Seat #${s.empire_id}`}: ${s.submitted ? "Submitted" : "Pending"}`)
    .join(" | ");
  const text = `${subCount}/${totalCount}`;

  if (els.hudMpStatus) {
    els.hudMpStatus.textContent = text;
    els.hudMpStatus.title = seatSummary || "Multiplayer seat submissions";
    els.hudMpStatus.classList.remove("hidden");
    els.hudMpStatus.classList.toggle("all-ready", allSub);
  }
  if (els.btnForceTurn) {
    els.btnForceTurn.classList.toggle("hidden", !gs.is_host);
    if (els.btnForceTurn.dataset.armed !== "1") {
      els.btnForceTurn.textContent = "Force";
      els.btnForceTurn.title = "Host: resolve turn immediately without waiting";
      els.btnForceTurn.classList.remove("btn-danger");
    }
  }
  if (els.mobMpControls) {
    els.mobMpControls.classList.remove("hidden");
  }
  if (els.mobMpStatus) {
    els.mobMpStatus.textContent = `Turn Submissions: ${text}`;
    els.mobMpStatus.title = seatSummary || "Multiplayer seat submissions";
    els.mobMpStatus.classList.toggle("all-ready", allSub);
  }
  if (els.btnMobForceTurn) {
    els.btnMobForceTurn.classList.toggle("hidden", !gs.is_host);
    if (els.btnMobForceTurn.dataset.armed !== "1") {
      els.btnMobForceTurn.textContent = "Force Generate";
    }
  }
}

function stopMpPolling() {
  if (state.mpPollTimer != null) {
    clearInterval(state.mpPollTimer);
    state.mpPollTimer = null;
  }
  state.mpPollBusy = false;
}

async function pollMpTurnStatus() {
  const gs = state.gameState;
  if (!gs || gs.mode !== "multi" || gs.status !== "active") return;
  if (document.visibilityState !== "visible") return;
  if (state.resolvingTurn || state.mpPollBusy) return;
  const gid = gs.game_id;
  const curTurnId = gs.timeline?.current_turn_id ?? null;
  state.mpPollBusy = true;
  try {
    const ts = await api.getTurnStatus(gid);
    if (!state.gameState || state.gameState.game_id !== gid) return;
    if (ts.current_turn_id != null && ts.current_turn_id !== curTurnId) {
      cancelPendingSave();
      const prevVictoryState = state.gameState.game_status?.victory_state || "Playing";
      const nextState = await api.getGame(gid);
      if (!state.gameState || state.gameState.game_id !== gid) return;
      handleTurnResolvedNotifications(prevVictoryState, nextState, { fromPoll: true });
      return;
    }
    let changed = false;
    const byEid = new Map((ts.seats || []).map((s) => [s.empire_id, Boolean(s.submitted)]));
    for (const s of state.gameState.seats || []) {
      const nextSub = byEid.get(s.empire_id) ?? false;
      if (Boolean(s.submitted) !== nextSub) {
        s.submitted = nextSub;
        changed = true;
      }
    }
    const viewerSub = byEid.get(state.gameState.human_empire_id) ?? false;
    if (Boolean(state.gameState.viewer_submitted) !== viewerSub) {
      state.gameState.viewer_submitted = viewerSub;
      changed = true;
    }
    if (changed) {
      syncTimelineControls();
    }
  } catch {
    // Silent retry on next 5s poll tick
  } finally {
    state.mpPollBusy = false;
  }
}

function stopWasmTurnPolling() {
  if (state.wasmPollTimer != null) {
    clearInterval(state.wasmPollTimer);
    state.wasmPollTimer = null;
  }
  state.wasmPollBusy = false;
}

async function pollWasmTurnStatus() {
  const gs = state.gameState;
  if (!gs || gs.status !== "active") {
    stopWasmTurnPolling();
    return;
  }
  if (state.wasmPollBusy) return;
  const gid = gs.game_id;
  const curTurnId = gs.timeline?.current_turn_id ?? null;
  state.wasmPollBusy = true;
  try {
    const ts = await api.getTurnStatus(gid);
    if (!state.gameState || state.gameState.game_id !== gid) return;
    if (ts.current_turn_id != null && ts.current_turn_id !== curTurnId) {
      stopWasmTurnPolling();
      cancelPendingSave();
      const prevVictoryState = state.gameState.game_status?.victory_state || "Playing";
      const nextState = await api.getGame(gid);
      if (!state.gameState || state.gameState.game_id !== gid) return;
      handleTurnResolvedNotifications(prevVictoryState, nextState, { fromPoll: true });
      return;
    }
    if (ts.wasm_turn_status === "failed") {
      stopWasmTurnPolling();
      state.gameState.wasm_turn_status = "failed";
      state.gameState.wasm_turn_error = ts.wasm_turn_error || "WorkerError";
      syncTimelineControls();
      setSync("Error", "error");
      toast(
        `WASM bot turn failed (${ts.wasm_turn_error || "WorkerError"}). You can retry End Turn.`,
        true
      );
      return;
    }
    if (!ts.wasm_turn_status || ts.wasm_turn_status === "completed") {
      stopWasmTurnPolling();
      state.gameState.wasm_turn_status = null;
      syncTimelineControls();
      setSync("Synced", "");
      return;
    }
    state.gameState.wasm_turn_status = ts.wasm_turn_status;
    syncTimelineControls();
    setSync("Bots thinking…", "dirty");
  } catch {
    // Retry on next tick
  } finally {
    state.wasmPollBusy = false;
  }
}

function startWasmTurnPolling() {
  stopWasmTurnPolling();
  if (!state.gameState || state.gameState.status !== "active") return;
  state.wasmPollTimer = window.setInterval(() => {
    pollWasmTurnStatus().catch(() => {});
  }, 1500);
}

function startMpPolling() {
  stopMpPolling();
  if (!state.gameState || state.gameState.mode !== "multi" || state.gameState.status !== "active") {
    return;
  }
  state.mpPollTimer = window.setInterval(() => {
    pollMpTurnStatus().catch(() => {});
  }, 5000);
}

function stopLobbyPolling() {
  if (state.lobbyPollTimer != null) {
    clearInterval(state.lobbyPollTimer);
    state.lobbyPollTimer = null;
  }
}

function clearLobbyTimers() {
  if (state.lobbyConfigTimer != null) {
    clearTimeout(state.lobbyConfigTimer);
    state.lobbyConfigTimer = null;
  }
  if (state.lobbyRaceTimer != null) {
    clearTimeout(state.lobbyRaceTimer);
    state.lobbyRaceTimer = null;
  }
}

function setLobbySaveBadge(el, label) {
  const isMap = el === els.lobbyMapSaveState;
  if (isMap) state.lobbyMapSaveState = label || "";
  else state.lobbyRaceSaveState = label || "";
  if (!el) return;
  if (!label) {
    el.textContent = "";
    el.className = "badge hidden";
    return;
  }
  let cls = "badge";
  if (label === "Saved") cls += " badge-ok";
  else if (label === "Unsaved") cls += " badge-warn";
  else if (label === "Saving...") cls += " badge-info";
  else cls += " badge-danger";
  el.textContent = label;
  el.className = cls;
}

function handleLobbyRemoved(lobbyName, gameId) {
  clearLobbyTimers();
  stopLobbyPolling();
  state.lobbyState = null;
  state.lobbyRaceDirty = false;
  state.lobbyConfigDirty = false;
  state.lobbyStarting = false;
  if (state.authUser && gameId != null) {
    const key = lastGameStorageKey(state.authUser.id);
    if (localStorage.getItem(key) === String(gameId)) {
      localStorage.removeItem(key);
    }
  }
  closeModal("modal-lobby");
  const gamesModal = document.getElementById("modal-games");
  if (gamesModal && !gamesModal.classList.contains("hidden")) {
    refreshSavedGamesList().catch(() => {});
  }
  toast(
    `You were removed from lobby "${lobbyName || "Unknown"}" (kicked by host or lobby cancelled).`,
    true
  );
}

function startLobbyPolling() {
  stopLobbyPolling();
  state.lobbyPollTimer = window.setInterval(() => {
    pollLobbyState().catch(() => {});
  }, 2500);
}

async function pollLobbyState() {
  const lobby = state.lobbyState;
  if (!lobby) return;
  if (document.visibilityState !== "visible") return;
  const modalEl = document.getElementById("modal-lobby");
  if (!modalEl || modalEl.classList.contains("hidden")) return;
  if (
    state.lobbyBusy ||
    state.lobbyPendingOps > 0 ||
    state.lobbyStarting ||
    document.querySelector('#modal-lobby [data-armed="1"]')
  ) {
    return;
  }
  const prevSeat = lobby.seats.find((s) => s.empire_id === lobby.viewer_empire_id);
  const prevViewerReady = !lobby.is_host && Boolean(prevSeat?.ready);
  try {
    const fresh = await api.getLobby(lobby.game_id);
    if (!state.lobbyState || state.lobbyState.game_id !== lobby.game_id) return;
    if (state.lobbyBusy || state.lobbyPendingOps > 0 || state.lobbyStarting) return;
    state.lobbyState = fresh;
    if (fresh.status !== "lobby") {
      clearLobbyTimers();
      stopLobbyPolling();
      state.lobbyState = null;
      closeModal("modal-lobby");
      const gs = await api.getGame(fresh.game_id);
      applyLoadedGame(gs, false);
      toast(`Multiplayer game "${gs.name}" started!`);
      return;
    }
    const freshViewerSeat = fresh.seats.find((s) => s.empire_id === fresh.viewer_empire_id);
    if (prevViewerReady && !freshViewerSeat?.ready) {
      toast("Host updated sector settings — please review and click Mark Ready again.");
    }
    renderLobbyModal();
  } catch (err) {
    if (err?.status === 404 || err?.status === 403) {
      handleLobbyRemoved(lobby.name, lobby.game_id);
    }
  }
}

function setLobbyError(msg = "") {
  if (!els.lobbyError) return;
  els.lobbyError.textContent = msg;
  els.lobbyError.classList.toggle("hidden", !msg);
}

const AI_STANDARD_STRATEGIES = [
  { value: "Passive", label: "Passive" },
  { value: "Easy", label: "Easy" },
  { value: "Standard", label: "Standard" },
  { value: "Hard", label: "Hard" },
  { value: "Expert", label: "Expert" },
];

const AI_CHEESE_STRATEGIES = [
  { value: "FrigateRush", label: "Frigate Rush" },
  { value: "EcoTurtle", label: "Eco Turtle" },
  { value: "PacketSpam", label: "Packet Spam (PP)" },
  { value: "MineWall", label: "Mine Wall (SD)" },
];

const AI_RACE_PRESET_OPTIONS = [
  { value: "random", label: "Random" },
  { value: "Joat", label: "JOAT" },
  { value: "He", label: "HE" },
  { value: "Ss", label: "SS" },
  { value: "Wm", label: "WM" },
  { value: "Ca", label: "CA" },
  { value: "Is", label: "IS" },
  { value: "Sd", label: "SD" },
  { value: "Pp", label: "PP" },
  { value: "It", label: "IT" },
  { value: "Ar", label: "AR" },
];

function parseWasmStrategyBotId(val) {
  const s = String(val || "");
  if (!s.startsWith("wasm:")) return null;
  const id = Number(s.slice(5));
  return Number.isInteger(id) && id > 0 ? id : null;
}

function formatAiStrategyLabel(val) {
  const bid = parseWasmStrategyBotId(val);
  if (bid != null) {
    const hit = (state.playableWasmBots || []).find((b) => Number(b.id) === bid);
    return hit ? `WASM: ${hit.name} (v${hit.version})` : `WASM Bot #${bid}`;
  }
  const all = [...AI_STANDARD_STRATEGIES, ...AI_CHEESE_STRATEGIES];
  const hit = all.find((x) => x.value === val);
  return hit ? hit.label : String(val || "Standard");
}

function lockedPrtForAiStrategy(val) {
  if (val === "PacketSpam") return "Pp";
  if (val === "MineWall") return "Sd";
  const bid = parseWasmStrategyBotId(val);
  if (bid != null) {
    const hit = (state.playableWasmBots || []).find((b) => Number(b.id) === bid);
    return hit?.prt || "Joat";
  }
  return null;
}

const THEME_DISPLAY_LABELS = {
  astronomical: "Astronomical",
  sci_fi_survey: "Sci-Fi Survey",
  whimsical: "Whimsical",
};

const DENSITY_DISPLAY_LABELS = {
  sparse: "Sparse",
  normal: "Normal",
  dense: "Dense",
  packed: "Packed",
};

function formatLobbyMapSummary(cfg) {
  if (!cfg) return "";
  const sz = cfg.universe_size ? cfg.universe_size[0].toUpperCase() + cfg.universe_size.slice(1) : "Small";
  const dims = `${Math.round(cfg.width || 800)}×${Math.round(cfg.height || 800)} ly`;
  const den = DENSITY_DISPLAY_LABELS[cfg.universe_density] || cfg.universe_density || "Normal";
  const theme = THEME_DISPLAY_LABELS[cfg.name_theme] || cfg.name_theme || "Astronomical";
  const seed = cfg.seed != null ? `Seed ${cfg.seed}` : "Random seed";
  const scores = cfg.public_scores !== false ? "Public Scores" : "Private Scores";
  const spec = cfg.public_spectate !== false ? "Public Spectate" : "Private Spectate";
  const extras = [];
  if (cfg.enable_wormholes) extras.push("Wormholes");
  if (cfg.enable_mystery_trader) extras.push("Mystery Trader");
  const extraTxt = extras.length ? ` • ${extras.join(" + ")}` : "";
  return `${sz} (${dims}) • ${den} • ${cfg.num_planets} planets • ${theme} • ${seed} • ${scores} • ${spec}${extraTxt}`;
}

function syncLobbyMapInputsFromState(lobby, { force = false } = {}) {
  if (!lobby || !els.lobbyCfgSize) return;
  if (!force && (state.lobbyConfigDirty || els.lobbyMapEditor?.contains(document.activeElement))) {
    return;
  }
  const cfg = lobby.config || {};
  if (els.lobbyCfgName) els.lobbyCfgName.value = lobby.name || "";
  if (els.lobbyCfgSize) els.lobbyCfgSize.value = cfg.universe_size || "small";
  if (els.lobbyCfgDensity) els.lobbyCfgDensity.value = cfg.universe_density || "normal";
  if (els.lobbyCfgPlanets) els.lobbyCfgPlanets.value = String(cfg.num_planets ?? 96);
  if (els.lobbyCfgNameTheme) els.lobbyCfgNameTheme.value = cfg.name_theme || "astronomical";
  if (els.lobbyCfgSeed) els.lobbyCfgSeed.value = cfg.seed != null ? String(cfg.seed) : "";
  if (els.lobbyCfgPublicScores) els.lobbyCfgPublicScores.checked = cfg.public_scores !== false;
  if (els.lobbyCfgPublicSpectate) els.lobbyCfgPublicSpectate.checked = cfg.public_spectate !== false;
  if (els.lobbyCfgWormholes) els.lobbyCfgWormholes.checked = Boolean(cfg.enable_wormholes);
  if (els.lobbyCfgMysteryTrader) els.lobbyCfgMysteryTrader.checked = Boolean(cfg.enable_mystery_trader);
}

function readLobbyMapPayloadFromDom() {
  const nameRaw = els.lobbyCfgName?.value?.trim() || "";
  const universe_size = els.lobbyCfgSize?.value || "small";
  const universe_density = els.lobbyCfgDensity?.value || "normal";
  const name_theme = els.lobbyCfgNameTheme?.value || "astronomical";
  const rawPlanets = Number(els.lobbyCfgPlanets?.value || 96);
  const num_planets = Number.isFinite(rawPlanets)
    ? Math.max(12, Math.min(1000, Math.round(rawPlanets)))
    : 96;
  const seedStr = els.lobbyCfgSeed?.value?.trim() || "";
  const parsedSeed = seedStr ? Number(seedStr) : NaN;
  const clear_seed = seedStr === "";
  const seed = !clear_seed && Number.isFinite(parsedSeed) ? Math.max(0, Math.floor(parsedSeed)) : undefined;
  const public_scores = Boolean(els.lobbyCfgPublicScores?.checked);
  const public_spectate = Boolean(els.lobbyCfgPublicSpectate?.checked);
  const enable_wormholes = Boolean(els.lobbyCfgWormholes?.checked);
  const enable_mystery_trader = Boolean(els.lobbyCfgMysteryTrader?.checked);
  return {
    name: nameRaw || undefined,
    universe_size,
    universe_density,
    name_theme,
    num_planets,
    clear_seed,
    seed,
    public_scores,
    public_spectate,
    enable_wormholes,
    enable_mystery_trader,
  };
}

function readLobbyMapPayloadIfChanged(lobby) {
  if (!lobby) return null;
  const p = readLobbyMapPayloadFromDom();
  const cfg = lobby.config || {};
  const nextName = p.name || lobby.name;
  const nextSeed = p.clear_seed ? null : p.seed ?? cfg.seed ?? null;
  const changed =
    nextName !== lobby.name ||
    p.universe_size !== cfg.universe_size ||
    p.universe_density !== cfg.universe_density ||
    p.name_theme !== cfg.name_theme ||
    p.num_planets !== cfg.num_planets ||
    nextSeed !== (cfg.seed ?? null) ||
    p.public_scores !== (cfg.public_scores !== false) ||
    p.public_spectate !== (cfg.public_spectate !== false) ||
    p.enable_wormholes !== Boolean(cfg.enable_wormholes) ||
    p.enable_mystery_trader !== Boolean(cfg.enable_mystery_trader);
  return changed ? p : null;
}

function syncLobbyActionButtons() {
  const lobby = state.lobbyState;
  if (!lobby) return;
  const humanSeats = lobby.seats.filter((s) => s.is_human);
  const distinctTeams = new Set(lobby.seats.map((s) => Number(s.team_id))).size;
  const raceInvalid = state.lobbyRaceOpen && !raceWizard.isRaceValid();
  if (els.btnLobbyStart) {
    els.btnLobbyStart.classList.toggle("hidden", !lobby.is_host);
    const allFilled = humanSeats.every((s) => s.user_id != null);
    const othersReady = humanSeats.every((s) => s.empire_id === 1 || s.ready);
    els.btnLobbyStart.disabled =
      !allFilled || !othersReady || distinctTeams < 2 || state.lobbyStarting || raceInvalid;
  }
  if (els.btnLobbyReady) {
    const viewerSeat = lobby.seats.find((s) => s.empire_id === lobby.viewer_empire_id);
    const isHostViewer = Boolean(lobby.is_host || viewerSeat?.empire_id === 1);
    els.btnLobbyReady.classList.toggle("hidden", isHostViewer);
    if (!isHostViewer) {
      const isReady = Boolean(viewerSeat?.ready);
      els.btnLobbyReady.textContent = isReady ? "Ready ✓" : "Mark Ready";
      els.btnLobbyReady.classList.toggle("btn-primary", isReady);
      els.btnLobbyReady.disabled = state.lobbyStarting || raceInvalid;
    }
  }
}

function renderLobbyModal() {
  const lobby = state.lobbyState;
  if (!lobby) return;
  const humanSeats = lobby.seats.filter((s) => s.is_human);
  const isMultiHuman = humanSeats.length >= 2;
  if (els.lobbyTitle) {
    els.lobbyTitle.textContent = isMultiHuman
      ? `Multiplayer Lobby — ${lobby.name}`
      : `Custom Game — ${lobby.name}`;
  }
  if (els.lobbyInviteRow) {
    els.lobbyInviteRow.classList.toggle("hidden", !isMultiHuman);
  }
  if (els.lobbyInviteCode) {
    els.lobbyInviteCode.textContent = lobby.invite_code || "—";
  }
  if (els.btnLobbyRegenCode) {
    els.btnLobbyRegenCode.classList.toggle("hidden", !lobby.is_host || !isMultiHuman);
  }
  if (els.lobbyMapSummary) {
    els.lobbyMapSummary.textContent = formatLobbyMapSummary(lobby.config);
  }
  if (els.btnLobbyToggleMap) {
    els.btnLobbyToggleMap.classList.toggle("hidden", !lobby.is_host);
    els.btnLobbyToggleMap.textContent = state.lobbyMapOpen ? "Hide Map" : "Edit Map";
  }
  if (els.lobbyMapEditor) {
    els.lobbyMapEditor.classList.toggle("hidden", !lobby.is_host || !state.lobbyMapOpen);
  }
  if (lobby.is_host) {
    syncLobbyMapInputsFromState(lobby);
  }
  const filledHumans = humanSeats.filter((s) => s.user_id != null).length;
  const readyHumans = humanSeats.filter((s) => s.empire_id === 1 || s.ready).length;
  const teamGroups = new Map();
  for (const s of lobby.seats) {
    const tid = Number(s.team_id);
    if (!teamGroups.has(tid)) teamGroups.set(tid, []);
    const label = s.is_human
      ? `#${s.empire_id} ${s.username || "Open"}`
      : `#${s.empire_id} AI`;
    teamGroups.get(tid).push(label);
  }
  const sortedTeams = [...teamGroups.entries()].sort((a, b) => a[0] - b[0]);
  const distinctTeams = sortedTeams.length;
  if (els.lobbyStatusNote) {
    els.lobbyStatusNote.textContent = isMultiHuman
      ? `${filledHumans}/${humanSeats.length} humans joined • ${readyHumans}/${humanSeats.length} ready • ${distinctTeams} team${distinctTeams === 1 ? "" : "s"}`
      : `Solo Custom Game • ${lobby.seats.length} empires • ${distinctTeams} team${distinctTeams === 1 ? "" : "s"}`;
  }
  if (els.lobbyTeamsSummary) {
    const groupsTxt = sortedTeams
      .map(([tid, members]) => `T${tid}: ${members.join(", ")}`)
      .join("  •  ");
    els.lobbyTeamsSummary.textContent =
      distinctTeams < 2
        ? `Teams (${distinctTeams}): ${groupsTxt} — assign at least 2 distinct teams to start`
        : `Teams (${distinctTeams}): ${groupsTxt}`;
    els.lobbyTeamsSummary.classList.toggle("is-warn", distinctTeams < 2);
  }
  if (els.btnLobbyAddHuman) {
    els.btnLobbyAddHuman.classList.toggle("hidden", !lobby.is_host || lobby.seats.length >= 16);
  }
  if (els.btnLobbyAddSeat) {
    els.btnLobbyAddSeat.classList.toggle("hidden", !lobby.is_host || lobby.seats.length >= 16);
  }

  const viewerSeat = lobby.seats.find((s) => s.empire_id === lobby.viewer_empire_id);
  if (els.lobbyMyRaceLabel) {
    if (state.lobbyRaceOpen && raceWizard.race) {
      els.lobbyMyRaceLabel.textContent = `${raceWizard.race.name || "Custom"} (${raceWizard.race.prt})`;
    } else {
      const r = viewerSeat?.race;
      els.lobbyMyRaceLabel.textContent = r
        ? `${r.name || "Custom"} (${r.prt})`
        : "Default Human (JOAT)";
    }
  }
  if (els.btnLobbyLeave) {
    els.btnLobbyLeave.classList.toggle("hidden", Boolean(lobby.is_host));
  }
  if (els.btnLobbyDelete) {
    els.btnLobbyDelete.classList.toggle("hidden", !lobby.is_host);
    if (els.btnLobbyDelete.dataset.armed !== "1") {
      els.btnLobbyDelete.textContent = isMultiHuman ? "Delete Lobby" : "Delete Setup";
    }
  }
  syncLobbyActionButtons();

  if (els.lobbySeatsList) {
    const maxTeamOpt = Math.min(
      16,
      Math.max(8, lobby.seats.length, ...lobby.seats.map((seat) => Number(seat.team_id) || 1))
    );
    els.lobbySeatsList.innerHTML = lobby.seats
      .map((s) => {
        const isSelf = s.empire_id === lobby.viewer_empire_id;
        const lockedPrt = !s.is_human ? lockedPrtForAiStrategy(s.ai_difficulty) : null;
        const aiRaceVal = lockedPrt || s.race?.prt || "random";
        const aiRaceLabel = aiRaceVal === "random" ? "Random" : aiRaceVal.toUpperCase();
        const roleBadge = s.is_human
          ? `<span class="badge ${s.user_id != null ? "badge-ok" : "badge-warn"}">${s.empire_id === 1 ? "Host" : "Human"}</span>`
          : `<span class="badge">AI</span>`;
        const playerTxt = s.is_human
          ? s.username
            ? `<strong>${escHtml(s.username)}</strong>`
            : `<span class="muted">Open Slot (waiting for join)</span>`
          : `<span class="muted">AI Commander (${escHtml(formatAiStrategyLabel(s.ai_difficulty))})</span>`;
        const raceTxt =
          s.is_human && s.race
            ? `<span class="badge">${escHtml(s.race.prt)}</span>`
            : !s.is_human && !lobby.is_host
              ? `<span class="badge">${escHtml(aiRaceLabel)}</span>`
              : "";
        const readyBadge = s.is_human
          ? s.ready || s.empire_id === 1
            ? `<span class="badge badge-ok">Ready</span>`
            : `<span class="badge">Not Ready</span>`
          : "";
        const teamOpts = Array.from({ length: maxTeamOpt }, (_, idx) => idx + 1)
          .map(
            (t) =>
              `<option value="${t}" ${Number(s.team_id) === t ? "selected" : ""}>Team ${t}</option>`
          )
          .join("");
        const teamBadge = !lobby.is_host
          ? `<span class="badge badge-info">Team ${s.team_id}</span>`
          : "";

        let hostBtns = "";
        if (lobby.is_host) {
          const teamSel = `<select class="input-sm" data-seat-team="${s.empire_id}" aria-label="Team for Seat ${s.empire_id}" title="Empires on the same team share vision, co-defend, and win together">${teamOpts}</select>`;
          if (s.empire_id === 1) {
            hostBtns = `<div class="lobby-seat-actions">${teamSel}</div>`;
          } else if (s.is_human && s.user_id != null) {
            const kickBtn = `<button type="button" class="btn btn-sm btn-danger" data-seat-kick="${s.empire_id}" title="Kick this player (keeps the human slot open)">Kick</button>`;
            hostBtns = `<div class="lobby-seat-actions">${teamSel}${kickBtn}</div>`;
          } else {
            const toggleBtn = `<button type="button" class="btn btn-sm btn-secondary" data-seat-toggle="${s.empire_id}" data-next-human="${s.is_human ? "0" : "1"}">${s.is_human ? "Make AI" : "Make Human"}</button>`;
            const raceTitle = lockedPrt
              ? `Locked to ${lockedPrt.toUpperCase()} for ${formatAiStrategyLabel(s.ai_difficulty)}`
              : "Choose AI race preset or Random (distinct PRTs from seed)";
            const raceSel = !s.is_human
              ? `<select class="input-sm" data-seat-ai-race="${s.empire_id}" aria-label="AI Race for Seat ${s.empire_id}" title="${escHtml(raceTitle)}" ${lockedPrt ? "disabled" : ""}>${AI_RACE_PRESET_OPTIONS.map((r) => `<option value="${r.value}" ${aiRaceVal === r.value ? "selected" : ""}>${r.label}</option>`).join("")}</select>`
              : "";
            const wasmBots = state.arenaWorkerEnabled ? state.playableWasmBots || [] : [];
            const wasmCurId = parseWasmStrategyBotId(s.ai_difficulty);
            const wasmExtraOpt =
              wasmCurId != null && !wasmBots.some((b) => Number(b.id) === wasmCurId)
                ? `<option value="wasm:${wasmCurId}" selected>WASM Bot #${wasmCurId} (unavailable)</option>`
                : "";
            const wasmGroupHtml =
              wasmBots.length || wasmExtraOpt
                ? `<optgroup label="Arena WASM Bots">${wasmBots
                    .map(
                      (b) =>
                        `<option value="wasm:${b.id}" ${s.ai_difficulty === `wasm:${b.id}` ? "selected" : ""}>${escHtml(b.name)} (v${b.version} • ${escHtml(b.prt)})</option>`
                    )
                    .join("")}${wasmExtraOpt}</optgroup>`
                : "";
            const diffSel = !s.is_human
              ? `<select class="input-sm" data-seat-diff="${s.empire_id}" aria-label="AI Strategy for Seat ${s.empire_id}"><optgroup label="Difficulty">${AI_STANDARD_STRATEGIES.map((d) => `<option value="${d.value}" ${s.ai_difficulty === d.value ? "selected" : ""}>${d.label}</option>`).join("")}</optgroup><optgroup label="Cheese Strategies">${AI_CHEESE_STRATEGIES.map((c) => `<option value="${c.value}" ${s.ai_difficulty === c.value ? "selected" : ""}>${c.label}</option>`).join("")}</optgroup>${wasmGroupHtml}</select>`
              : "";
            const canRemove = lobby.seats.length > 2;
            const removeBtn = canRemove
              ? `<button type="button" class="btn btn-sm btn-danger" data-seat-remove="${s.empire_id}">Remove</button>`
              : "";
            hostBtns = `<div class="lobby-seat-actions">${teamSel}${raceSel}${diffSel}${toggleBtn}${removeBtn}</div>`;
          }
        }

        return `<div class="lobby-seat-row">
          <div class="lobby-seat-meta">
            <span class="mono muted">#${s.empire_id}</span>
            ${roleBadge}
            ${playerTxt}
            ${isSelf ? '<span class="badge">You</span>' : ""}
            ${teamBadge}
            ${raceTxt}
            ${readyBadge}
          </div>
          ${hostBtns}
        </div>`;
      })
      .join("");
  }
}

function initializeLobbyModalState(lobby) {
  if (isSpectating() || state.spectatorGameId != null) {
    applyLoadedGame(null, false, { clearLastGame: false });
  }
  setSpectateUrlParam(null);
  clearLobbyTimers();
  state.lobbyState = lobby;
  state.lobbyRaceOpen = false;
  state.lobbyRaceDirty = false;
  state.lobbyConfigDirty = false;
  state.lobbyStarting = false;
  state.lobbyMapOpen = Boolean(lobby.is_host && !window.matchMedia("(max-width: 600px)").matches);
  setLobbySaveBadge(els.lobbyMapSaveState, "");
  setLobbySaveBadge(els.lobbyRaceSaveState, "");
  setLobbyError("");
  els.lobbyRaceWizardBox?.classList.add("hidden");
  els.btnLobbySaveRace?.classList.add("hidden");
  if (els.btnLobbyToggleRace) els.btnLobbyToggleRace.textContent = "Customize Race";
  mountRaceWizard(els.gamesRaceWizardHost);
  syncLobbyMapInputsFromState(lobby, { force: true });
}

async function openLobbyModal(gameId) {
  setLobbyError("");
  const [lobby, playableRes] = await Promise.all([
    api.getLobby(gameId),
    api.arenaPlayableBots().catch(() => null),
  ]);
  if (playableRes) {
    state.arenaWorkerEnabled = Boolean(playableRes.worker_enabled);
    state.playableWasmBots = playableRes.bots || [];
  }
  if (lobby.status !== "lobby") {
    state.lobbyState = lobby;
    const gs = await api.getGame(gameId);
    applyLoadedGame(gs, false);
    return;
  }
  initializeLobbyModalState(lobby);
  renderLobbyModal();
  openModal("modal-lobby");
  startLobbyPolling();
}

function handleTurnResolvedNotifications(prevVictoryState, nextState, { fromPoll = false } = {}) {
  if (nextState.timeline?.branch_name) {
    state.preferredBranch = nextState.timeline.branch_name;
  }
  const battles = nextState.view.recent_replays?.length || 0;
  const orderWarnings = (nextState.view.turn_log || []).filter(isOrderWarningLog);
  const invasionWins = (nextState.view.turn_log || []).filter(isInvasionSuccessLog);
  applyLoadedGame(nextState, true);
  const nextVictoryState = nextState.game_status?.victory_state || "Playing";
  if (
    prevVictoryState === "Playing" &&
    (nextVictoryState === "Victory" || nextVictoryState === "Defeat")
  ) {
    openVictoryModal({ focusVictoryTab: true });
  }
  if (orderWarnings.length > 0) {
    if (state.activeTab !== "tech") {
      state.unreadLogWarnings = orderWarnings.length;
      syncTechWarnBadge();
    }
    if (orderWarnings.length === 1) {
      toast(orderWarnings[0].message, true, resolveLogEntryTarget(nextState, orderWarnings[0]));
    } else {
      toast(
        `Year ${nextState.view.year} — ${orderWarnings.length} alerts/warnings`,
        true,
        resolveLogEntryTarget(nextState, orderWarnings[0])
      );
    }
  }
  if (battles > 0) {
    const r0 = nextState.view.recent_replays[0];
    const locTarget = resolveBattleLocationTarget(nextState, r0);
    const battleTitle =
      battles === 1 && r0?.planet_name
        ? `Year ${nextState.view.year} — Battle at ${r0.planet_name}!`
        : `Year ${nextState.view.year} — ${battles} battle(s) fought!`;
    const actions = [
      {
        actionId: "vcr",
        label: "Open VCR",
        primary: true,
        title: "Watch tactical battle replay",
        onClick: () =>
          jumpToResolvedTarget({
            kind: "vcr",
            replayIdx: 0,
            x: r0?.location_x,
            y: r0?.location_y,
            label: r0?.planet_name || "Watch Battle",
          }),
      },
    ];
    if (locTarget) {
      actions.push({
        actionId: "location",
        label: `Go to ${locTarget.label}`,
        primary: false,
        title: `Center starmap on ${locTarget.label}`,
        onClick: () => {
          jumpToResolvedTarget(locTarget);
          if (locTarget.kind === "coords") {
            toast(`Centered map on ${locTarget.label}.`);
          }
        },
      });
    }
    toast(battleTitle, false, null, { actions, durationMs: 6500 });
  } else if (orderWarnings.length === 0 && invasionWins.length > 0) {
    toast(
      invasionWins.length === 1
        ? invasionWins[0].message
        : `Year ${nextState.view.year} — ${invasionWins.length} colonies captured!`,
      false,
      resolveLogEntryTarget(nextState, invasionWins[0])
    );
  } else if (fromPoll && orderWarnings.length === 0) {
    toast(`Turn resolved — welcome to Year ${nextState.view.year}.`);
  }
}

async function handleForceTurn(btn) {
  if (isServerBusy() || !state.gameState) return;
  if (state.gameState.mode !== "multi" || !state.gameState.is_host) return;
  if (!armTwoClickConfirm(btn, "Force?", 3500)) return;
  if (state.replayActive) stopReplay(false);
  const prevVictoryState = state.gameState.game_status?.victory_state || "Playing";
  state.resolvingTurn = true;
  if (els.btnEndTurn) els.btnEndTurn.disabled = true;
  if (els.btnForceTurn) els.btnForceTurn.disabled = true;
  if (els.btnMobForceTurn) els.btnMobForceTurn.disabled = true;
  setSync("Resolving...", "dirty");
  try {
    await flushPendingOrders();
    const res = await api.forceTurn(state.gameState.game_id);
    if (res.state) {
      closeModal("modal-mobile-menu");
      handleTurnResolvedNotifications(prevVictoryState, res.state);
    } else if (res.wasm_resolving) {
      closeModal("modal-mobile-menu");
      state.gameState.wasm_turn_status = res.turn_status?.wasm_turn_status || "pending";
      syncTimelineControls();
      setSync("Bots thinking…", "dirty");
      startWasmTurnPolling();
      toast("WASM bots are computing their turns — the map will refresh automatically.");
    }
  } catch (err) {
    setSync("Error", "error");
    toast(`Force turn failed: ${err.message}`, true);
  } finally {
    state.resolvingTurn = false;
    if (els.btnEndTurn) els.btnEndTurn.disabled = false;
    if (els.btnForceTurn) els.btnForceTurn.disabled = false;
    if (els.btnMobForceTurn) els.btnMobForceTurn.disabled = false;
  }
}

async function handleEndTurn() {
  if (isServerBusy() || !state.gameState || isSpectating()) return;
  if (state.replayActive) stopReplay(false);
  const prevVictoryState = state.gameState.game_status?.victory_state || "Playing";
  const isMp = state.gameState.mode === "multi";
  // Captured before any await so a turn that resolves meanwhile is rejected, not submitted to.
  const turnId = state.gameState.timeline?.current_turn_id ?? null;
  let turnMovedOn = false;
  state.resolvingTurn = true;
  els.btnEndTurn.disabled = true;
  setSync(isMp ? "Submitting..." : "Resolving...", "dirty");
  try {
    await flushPendingOrders();
    if (isMp) {
      const wantSub = !state.gameState.viewer_submitted;
      const res = await api.submitTurn(state.gameState.game_id, {
        submitted: wantSub,
        turn_id: turnId,
        orders: wantSub ? state.gameState.staged_orders : undefined,
      });
      if (res.resolved && res.state) {
        handleTurnResolvedNotifications(prevVictoryState, res.state);
      } else if (res.wasm_resolving) {
        state.gameState.wasm_turn_status = res.turn_status?.wasm_turn_status || "pending";
        syncTimelineControls();
        setSync("Bots thinking…", "dirty");
        startWasmTurnPolling();
        toast("All humans submitted — WASM bots are computing their turns…");
      } else {
        const byEid = new Map(
          (res.turn_status?.seats || []).map((s) => [s.empire_id, Boolean(s.submitted)])
        );
        for (const s of state.gameState.seats || []) {
          s.submitted = byEid.get(s.empire_id) ?? false;
        }
        state.gameState.viewer_submitted = wantSub;
        syncTimelineControls();
        setSync("Synced", "");
        toast(
          wantSub
            ? "Orders submitted — waiting for other players."
            : "Submission withdrawn — you can continue editing orders."
        );
      }
      return;
    }

    const nextState = await api.advanceTurn(
      state.gameState.game_id,
      state.gameState.staged_orders
    );
    if (nextState?.pending) {
      state.gameState.wasm_turn_status = nextState.status || "pending";
      syncTimelineControls();
      setSync("Bots thinking…", "dirty");
      startWasmTurnPolling();
      toast("WASM bots are computing their turns — the map will refresh automatically.");
      return;
    }
    handleTurnResolvedNotifications(prevVictoryState, nextState);
  } catch (err) {
    if (isMp && err?.status === 409) {
      turnMovedOn = true;
      setSync("Out of date", "error");
      toast("This turn has already been resolved — your orders were not submitted. Loading the new year...", true);
    } else {
      setSync("Error", "error");
      toast(`Turn failed: ${err.message}`, true);
    }
  } finally {
    state.resolvingTurn = false;
    const wasmWaiting =
      state.gameState?.wasm_turn_status === "pending" ||
      state.gameState?.wasm_turn_status === "running";
    if (els.btnEndTurn) els.btnEndTurn.disabled = wasmWaiting;
  }
  // Polling is suppressed while resolvingTurn is set, so refresh only once it has cleared.
  if (turnMovedOn) await pollMpTurnStatus();
}

function wireStaticControls() {
  window.addEventListener("resize", () => {
    syncToastBottom();
    applyMobileSheetState();
    const nowMobQ = isPhoneLayout();
    if (nowMobQ !== state.lastPhoneLayout) {
      state.lastPhoneLayout = nowMobQ;
      if (state.gameState) renderCurrentInspector();
    }
  });
  document.querySelectorAll(".dock-tab").forEach((btn) =>
    btn.addEventListener("click", () => setTab(btn.dataset.tab))
  );

  document.querySelectorAll(".modal-close").forEach((btn) =>
    btn.addEventListener("click", () => closeModal(btn.dataset.close))
  );

  document.querySelectorAll(".modal-backdrop").forEach((backdrop) =>
    backdrop.addEventListener("click", (e) => {
      if (e.target === backdrop) closeModal(backdrop.id);
    })
  );

  document.getElementById("btn-games-modal")?.addEventListener("click", async () => {
    await openGamesModal();
  });

  els.gamesModalTabs?.querySelectorAll("[data-games-tab]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const tab = btn.dataset.gamesTab;
      setGamesModalTab(tab);
      if (tab === "public") await refreshPublicGamesList();
      else if (tab === "my" && state.authUser) await refreshSavedGamesList();
    })
  );

  els.gamesTabPublic?.querySelectorAll("[data-pub-status]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.publicFilterStatus = btn.dataset.pubStatus || "all";
      els.gamesTabPublic?.querySelectorAll("[data-pub-status]").forEach((b) =>
        b.classList.toggle("active", b.dataset.pubStatus === state.publicFilterStatus)
      );
      refreshPublicGamesList();
    })
  );
  els.gamesTabPublic?.querySelectorAll("[data-pub-type]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.publicFilterType = btn.dataset.pubType || "all";
      els.gamesTabPublic?.querySelectorAll("[data-pub-type]").forEach((b) =>
        b.classList.toggle("active", b.dataset.pubType === state.publicFilterType)
      );
      refreshPublicGamesList();
    })
  );
  els.btnRefreshPublicGames?.addEventListener("click", () => refreshPublicGamesList());

  els.btnAuthWatchPublic?.addEventListener("click", async () => {
    closeModal("modal-auth", { force: true });
    await openGamesModal("public");
  });
  document.getElementById("btn-auth-open-arena")?.addEventListener("click", async () => {
    closeModal("modal-auth", { force: true });
    await openArenaModal("leaderboard");
  });
  document.getElementById("btn-games-open-arena")?.addEventListener("click", async () => {
    closeModal("modal-games", { force: true });
    await openArenaModal("leaderboard");
  });
  document.getElementById("btn-arena")?.addEventListener("click", async () => {
    await openArenaModal("leaderboard");
  });

  for (const sel of [els.hudSpectatorPov, els.mobBarSpectatorPov, els.mobMenuSpectatorPov]) {
    sel?.addEventListener("change", (e) => {
      switchSpectatorPov(e.target.value);
    });
  }
  for (const sel of [els.hudArenaGameSelect, els.mobArenaGameSelect]) {
    sel?.addEventListener("change", (e) => {
      if (!state.spectatorArena) return;
      const nextIdx = Number(e.target.value);
      if (!Number.isInteger(nextIdx) || nextIdx < 0) return;
      closeModal("modal-mobile-menu");
      enterArenaSpectatorMode(state.spectatorArena.seriesId, nextIdx, {
        startAtFirstTurn: true,
        pov: state.spectatorPov,
      });
    });
  }
  const toggleCompare = () => {
    state.spectatorCompareOpen = !state.spectatorCompareOpen;
    renderSpectatorCompareStrip();
  };
  els.btnSpectatorCompare?.addEventListener("click", toggleCompare);
  els.btnMobSpectatorCompare?.addEventListener("click", toggleCompare);
  for (const chk of [els.hudSpectatorFollow, els.mobSpectatorFollow]) {
    chk?.addEventListener("change", (e) => {
      state.spectatorFollowLive = Boolean(e.target.checked);
      if (els.hudSpectatorFollow) els.hudSpectatorFollow.checked = state.spectatorFollowLive;
      if (els.mobSpectatorFollow) els.mobSpectatorFollow.checked = state.spectatorFollowLive;
      if (state.spectatorFollowLive && state.spectatorPendingLatest) {
        const targetTid = state.spectatorPendingLatest.latest_turn_id;
        state.spectatorPendingLatest = null;
        renderSpectatorNewTurnBanner();
        checkoutTurnId(targetTid, { keepReplay: false });
      }
    });
  }
  els.btnSpectatorCopyLink?.addEventListener("click", () => {
    const curTid = state.gameState?.timeline?.current_turn_id ?? null;
    const link = state.spectatorArena
      ? arenaShareUrl(
          state.spectatorArena.seriesId,
          state.spectatorArena.gameIndex,
          window.location.origin,
          curTid
        )
      : spectateShareUrl(state.spectatorGameId || state.gameState?.game_id, window.location.origin);
    copyTextWithFeedback(link, els.btnSpectatorCopyLink);
  });
  els.btnMobSpectatorCopyLink?.addEventListener("click", () => {
    const curTid = state.gameState?.timeline?.current_turn_id ?? null;
    const link = state.spectatorArena
      ? arenaShareUrl(
          state.spectatorArena.seriesId,
          state.spectatorArena.gameIndex,
          window.location.origin,
          curTid
        )
      : spectateShareUrl(state.spectatorGameId || state.gameState?.game_id, window.location.origin);
    copyTextWithFeedback(link, els.btnMobSpectatorCopyLink);
  });
  els.btnSpectatorScores?.addEventListener("click", () => openVictoryModal());
  els.btnSpectatorExit?.addEventListener("click", () => exitSpectatorMode());
  els.btnMobBarSpectatorExit?.addEventListener("click", () => exitSpectatorMode());
  els.btnMobSpectatorExit?.addEventListener("click", () => {
    closeModal("modal-mobile-menu");
    exitSpectatorMode();
  });
  els.btnSpectatorJumpLive?.addEventListener("click", () => {
    if (!state.spectatorPendingLatest?.latest_turn_id) return;
    const tid = state.spectatorPendingLatest.latest_turn_id;
    state.spectatorPendingLatest = null;
    renderSpectatorNewTurnBanner();
    checkoutTurnId(tid, { keepReplay: false });
  });

  wireAuthAndAccountControls();
  wireMpControls();

  const syncNewPlanetCount = () => {
    const sz = document.getElementById("new-game-size")?.value || "small";
    const den = document.getElementById("new-game-density")?.value || "normal";
    const preset = UNIVERSE_SIZE_PRESETS[sz];
    const planetsInput = document.getElementById("new-game-planets");
    if (preset && planetsInput) {
      planetsInput.value = String(preset.counts[den] ?? preset.counts.normal);
    }
  };
  document.getElementById("new-game-size")?.addEventListener("change", syncNewPlanetCount);
  document.getElementById("new-game-density")?.addEventListener("change", syncNewPlanetCount);

  document.getElementById("btn-create-game")?.addEventListener("click", () => {
    if (promptSignInFromGamesModal("Sign in or create an account to launch a new sector.")) return;
    return runMutation(async () => {
      await raceWizard.ensureFreshPreview();
      if (!raceWizard.isRaceValid()) {
        toast("Custom race exceeds 1,650 Advantage Point budget.", true);
        return;
      }
      const name = document.getElementById("new-game-name").value.trim() || undefined;
      const seedVal = document.getElementById("new-game-seed").value.trim();
      const parsedSeed = seedVal ? Number(seedVal) : undefined;
      const seed = Number.isFinite(parsedSeed) ? Math.max(0, Math.floor(parsedSeed)) : undefined;
      const universe_size = document.getElementById("new-game-size")?.value || "small";
      const universe_density = document.getElementById("new-game-density")?.value || "normal";
      const name_theme = document.getElementById("new-game-name-theme")?.value || "astronomical";
      const num_planets = Number(document.getElementById("new-game-planets").value || 96);
      const num_empires = Number(document.getElementById("new-game-empires").value || 2);
      const ai_difficulty = document.getElementById("new-game-ai-difficulty")?.value || "standard";
      const race = raceWizard.getRaceConfig() || undefined;
      const public_spectate = els.newGamePublicSpectate ? Boolean(els.newGamePublicSpectate.checked) : true;
      const enable_wormholes = Boolean(els.newGameWormholes?.checked);
      const enable_mystery_trader = Boolean(els.newGameMysteryTrader?.checked);
      try {
        try { await flushPendingOrders(); } catch {}
        const gs = await api.createGame({
          name,
          seed,
          universe_size,
          universe_density,
          name_theme,
          num_planets,
          num_empires,
          ai_difficulty,
          race,
          public_spectate,
          enable_wormholes,
          enable_mystery_trader,
        });
        applyLoadedGame(gs, false);
        closeModal("modal-games");
        toast(
          `Created "${gs.name}" (${Math.round(gs.view.width)}×${Math.round(gs.view.height)} ly, Seed ${gs.seed}).`
        );
      } catch (err) {
        toast(err.message, true);
      }
    });
  });

  document.getElementById("btn-export-game")?.addEventListener("click", async () => {
    if (!state.gameState || isSpectating() || isServerBusy()) return;
    try {
      await flushPendingOrders();
      const payload = await api.exportGame(state.gameState.game_id);
      const blob = new Blob([JSON.stringify(payload, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `gaseous-orbs-${payload.name.replace(/\W+/g, "_")}-yr${payload.universe.year}.json`;
      a.click();
      URL.revokeObjectURL(url);
    } catch (err) {
      toast(err.message, true);
    }
  });

  document.getElementById("input-import-game")?.addEventListener("click", (e) => {
    if (promptSignInFromGamesModal("Sign in or create an account to import a saved game.")) {
      e.preventDefault();
    }
  });

  document.getElementById("input-import-game")?.addEventListener("change", (e) => {
    const file = e.target.files?.[0];
    if (!file) return;
    if (promptSignInFromGamesModal("Sign in or create an account to import a saved game.")) {
      e.target.value = "";
      return;
    }
    return runMutation(async () => {
      try {
        try { await flushPendingOrders(); } catch {}
        const json = JSON.parse(await file.text());
        const gs = await api.importGame(json);
        applyLoadedGame(gs, false);
        closeModal("modal-games");
        toast(`Imported "${gs.name}".`);
      } catch (err) {
        toast(`Import failed: ${err.message}`, true);
      } finally {
        e.target.value = "";
      }
    });
  });

  document.getElementById("btn-tech-tree")?.addEventListener("click", () => {
    if (!state.gameState) return;
    techTree.open(state.gameState, state.catalog);
    openModal("modal-tech");
  });

  document.getElementById("btn-reports")?.addEventListener("click", () => {
    if (!state.gameState) return;
    reports.open(state.gameState, state.catalog);
    openModal("modal-reports");
  });

  document.getElementById("btn-designer")?.addEventListener("click", () => {
    if (!state.gameState) return;
    designer.open(state.gameState, state.catalog);
    openModal("modal-designer");
  });

  document.getElementById("btn-vcr")?.addEventListener("click", () => {
    if (!state.gameState) return;
    openModal("modal-vcr");
    vcrViewer.open(state.gameState?.view?.recent_replays || [], 0, state.catalog, empireNames());
  });

  els.btnEndTurn?.addEventListener("click", handleEndTurn);
  els.btnForceTurn?.addEventListener("click", () => handleForceTurn(els.btnForceTurn));
  els.btnMobForceTurn?.addEventListener("click", () => handleForceTurn(els.btnMobForceTurn));

  els.hudResearchField?.addEventListener("change", (e) => {
    updateOrders((orders) => {
      orders.research_field = e.target.value;
    });
  });

  els.hudResearchPct?.addEventListener("input", (e) => {
    const val = Number(e.target.value);
    els.hudResearchPctVal.textContent = `${val}%`;
    if (state.gameState) {
      const orders = state.gameState.staged_orders || emptyOrders();
      orders.research_pct = val;
      state.gameState.staged_orders = orders;
      renderHud();
    }
  });

  els.hudResearchPct?.addEventListener("change", (e) => {
    const val = Number(e.target.value);
    updateOrders((orders) => {
      orders.research_pct = val;
    });
  });

  document.getElementById("btn-zoom-in")?.addEventListener("click", () => starmap.zoomBy(1.2));
  document.getElementById("btn-zoom-out")?.addEventListener("click", () => starmap.zoomBy(0.83));
  document.getElementById("btn-zoom-fit")?.addEventListener("click", () => starmap.fitGalaxy());
  document.getElementById("btn-map-full")?.addEventListener("click", () =>
    setMapFull(!document.body.classList.contains("map-full"))
  );

  els.btnToggleScanners?.addEventListener("click", cycleScannerMode);

  document.getElementById("btn-map-tools")?.addEventListener("click", () => {
    setMapToolsOpen(!document.getElementById("map-toolbar").classList.contains("tools-open"));
  });
  document.getElementById("btn-map-chooser-close")?.addEventListener("click", closeMapChooser);
  document.getElementById("starmap-canvas")?.addEventListener("touchstart", closeMapChooser, { passive: true });

  els.btnRulerMode?.addEventListener("click", () => {
    const wasPlot = starmap.plotMode;
    starmap.setRulerMode(!starmap.rulerMode);
    setMapToolsOpen(false);
    syncMapModeButtons();
    if (wasPlot && !starmap.plotMode) renderCurrentInspector();
  });

  els.mapOverlayMode?.addEventListener("change", (e) => {
    starmap.setOverlayMode(e.target.value);
  });

  els.btnMapLayers?.addEventListener("click", (e) => {
    e.stopPropagation();
    const open = els.mapLayersPopover?.classList.contains("hidden");
    els.mapLayersPopover?.classList.toggle("hidden", !open);
    els.btnMapLayers?.setAttribute("aria-expanded", open ? "true" : "false");
  });

  const wireLayerCheckbox = (checkbox, key) => {
    checkbox?.addEventListener("change", () => {
      applyMapLayers({ ...state.mapLayers, [key]: Boolean(checkbox.checked) });
    });
  };
  wireLayerCheckbox(els.layerMinefields, "minefields");
  wireLayerCheckbox(els.layerFriendlyFleets, "friendlyFleets");
  wireLayerCheckbox(els.layerEnemyFleets, "enemyFleets");
  wireLayerCheckbox(els.layerPatrolZones, "patrolZones");
  wireLayerCheckbox(els.layerIdleFleets, "idleFleets");
  wireLayerCheckbox(els.layerShipTypes, "shipTypes");
  wireMapSizes();

  els.btnHudAlerts?.addEventListener("click", (e) => {
    e.stopPropagation();
    const opening = els.hudAlertsPopover?.classList.contains("hidden");
    closeLayersPopover();
    els.hudAlertsPopover?.classList.toggle("hidden", !opening);
    els.btnHudAlerts?.setAttribute("aria-expanded", opening ? "true" : "false");
    if (opening) renderAlertsContainers();
  });

  document.addEventListener("click", (e) => {
    if (els.mapLayersPopover && !els.mapLayersPopover.classList.contains("hidden")) {
      if (!e.target?.closest?.(".layers-menu-wrap")) closeLayersPopover();
    }
    if (els.hudAlertsPopover && !els.hudAlertsPopover.classList.contains("hidden")) {
      if (!e.target?.closest?.(".hud-alerts-wrap")) closeAlertsPopover();
    }
  });

  els.btnTextScale?.addEventListener("click", () => {
    const idx = TEXT_SCALES.indexOf(state.textScale);
    const next = TEXT_SCALES[(idx + 1) % TEXT_SCALES.length];
    applyTextScale(next);
  });

  els.btnTheme?.addEventListener("click", () => {
    const idx = THEMES.indexOf(state.theme);
    const next = THEMES[(idx + 1) % THEMES.length];
    applyTheme(next);
  });

  els.btnPlotMode?.addEventListener("click", () => {
    if (state.selection.type !== "fleet" && state.gameState?.view?.owned_fleets?.[0]) {
      state.selection = { type: "fleet", id: state.gameState.view.owned_fleets[0].id };
      starmap.setSelection(state.selection);
      setTab("fleet");
    }
    const nextPlot = !starmap.plotMode;
    starmap.setPlotMode(nextPlot);
    setMapToolsOpen(false);
    if (nextPlot && isPhoneLayout()) setMobileSheet("closed");
    syncMapModeButtons();
    renderCurrentInspector();
  });

  // Mobile bottom nav, sheet controls, plot banner, and command menu
  document.querySelectorAll("[data-mobile-nav]").forEach((btn) =>
    btn.addEventListener("click", () => {
      const target = btn.dataset.mobileNav;
      if (target === "map") {
        setMobileSheet("closed");
        return;
      }
      if (state.activeTab !== target) {
        setTab(target);
      }
      if (state.mobileSheet === "closed") {
        setMobileSheet("half");
      } else {
        applyMobileSheetState();
      }
      revealSheetSubject();
    })
  );

  els.btnSheetExpand?.addEventListener("click", () => {
    setMobileSheet(state.mobileSheet === "full" ? "half" : "full");
  });

  document.getElementById("btn-sheet-close")?.addEventListener("click", () => setMobileSheet("closed"));
  document.getElementById("btn-sheet-prev")?.addEventListener("click", () => stepSheet(-1));
  document.getElementById("btn-sheet-next")?.addEventListener("click", () => stepSheet(1));
  document.getElementById("btn-sheet-picker")?.addEventListener("click", () => {
    state.pickerOpen = !state.pickerOpen;
    if (state.pickerOpen && state.activeTab === "fleet") setScannedFleet(null);
    renderCurrentInspector();
    els.inspectorScroll.scrollTop = 0;
  });

  const sheetHeaderEl = document.querySelector(".mobile-sheet-header");
  let sheetSwipeStartY = null;
  sheetHeaderEl?.addEventListener(
    "touchstart",
    (e) => {
      sheetSwipeStartY = e.touches[0]?.clientY ?? null;
    },
    { passive: true }
  );
  sheetHeaderEl?.addEventListener(
    "touchend",
    (e) => {
      if (sheetSwipeStartY == null) return;
      const endY = e.changedTouches[0]?.clientY ?? sheetSwipeStartY;
      const dy = endY - sheetSwipeStartY;
      sheetSwipeStartY = null;
      if (Math.abs(dy) < 24) return;
      if (dy < 0) {
        setMobileSheet(state.mobileSheet === "closed" ? "half" : "full");
      } else {
        setMobileSheet(state.mobileSheet === "full" ? "half" : "closed");
      }
    },
    { passive: true }
  );

  document.getElementById("btn-mobile-plot-done")?.addEventListener("click", () => {
    clearPlotMode();
    if (isPhoneLayout()) setMobileSheet("half");
    renderCurrentInspector();
    revealSheetSubject();
  });

  document.getElementById("btn-mobile-menu")?.addEventListener("click", () => {
    renderHud();
    openModal("modal-mobile-menu");
  });

  els.mobResearchField?.addEventListener("change", (e) => {
    updateOrders((orders) => {
      orders.research_field = e.target.value;
    });
  });

  els.mobResearchPct?.addEventListener("input", (e) => {
    const val = Number(e.target.value);
    if (els.mobResearchPctVal) els.mobResearchPctVal.textContent = `${val}%`;
    if (state.gameState) {
      const orders = state.gameState.staged_orders || emptyOrders();
      orders.research_pct = val;
      state.gameState.staged_orders = orders;
      renderHud();
    }
  });

  els.mobResearchPct?.addEventListener("change", (e) => {
    const val = Number(e.target.value);
    updateOrders((orders) => {
      orders.research_pct = val;
    });
  });

  const bindMobMenuModal = (btnId, fn) => {
    document.getElementById(btnId)?.addEventListener("click", () => {
      closeModal("modal-mobile-menu");
      fn();
    });
  };
  bindMobMenuModal("btn-mob-tech-tree", () => {
    if (!state.gameState) return;
    techTree.open(state.gameState, state.catalog);
    openModal("modal-tech");
  });
  bindMobMenuModal("btn-mob-reports", () => {
    if (!state.gameState) return;
    reports.open(state.gameState, state.catalog);
    openModal("modal-reports");
  });
  bindMobMenuModal("btn-mob-scores", () => {
    openVictoryModal();
  });
  bindMobMenuModal("btn-mob-designer", () => {
    if (!state.gameState) return;
    designer.open(state.gameState, state.catalog);
    openModal("modal-designer");
  });
  bindMobMenuModal("btn-mob-vcr", () => {
    if (!state.gameState) return;
    openModal("modal-vcr");
    vcrViewer.open(state.gameState?.view?.recent_replays || [], 0, state.catalog, empireNames());
  });
  bindMobMenuModal("btn-mob-games", async () => {
    await openGamesModal();
  });
  bindMobMenuModal("btn-mob-arena", async () => {
    await openArenaModal("leaderboard");
  });
  document.getElementById("btn-mob-text-scale")?.addEventListener("click", () => {
    const idx = TEXT_SCALES.indexOf(state.textScale);
    const next = TEXT_SCALES[(idx + 1) % TEXT_SCALES.length];
    applyTextScale(next);
  });
  document.getElementById("btn-mob-theme")?.addEventListener("click", () => {
    const idx = THEMES.indexOf(state.theme);
    const next = THEMES[(idx + 1) % THEMES.length];
    applyTheme(next);
  });

  window.addEventListener("keydown", (e) => {
    const active = document.activeElement;
    const tag = active?.tagName;

    if (e.key === "Escape") {
      if (tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA") {
        active.blur();
      }
      if (anyModalOpen()) {
        const openModals = [...document.querySelectorAll(".modal-backdrop:not(.hidden)")];
        if (
          openModals.length > 1 &&
          !document.getElementById("modal-vcr")?.classList.contains("hidden")
        ) {
          closeModal("modal-vcr");
        } else if (
          openModals.length > 1 &&
          !document.getElementById("modal-victory")?.classList.contains("hidden")
        ) {
          closeModal("modal-victory");
        } else {
          openModals.forEach((m) => closeModal(m.id));
        }
        return;
      }
      if (els.hudAlertsPopover && !els.hudAlertsPopover.classList.contains("hidden")) {
        closeAlertsPopover();
        return;
      }
      if (!els.mapLayersPopover?.classList.contains("hidden")) {
        closeLayersPopover();
        return;
      }
      if (state.replayActive && isSpectating()) {
        if (!state.replayPaused) {
          state.replayPaused = true;
          syncArenaUrlTurn();
          syncTimelineControls();
          return;
        }
      } else if (state.replayActive) {
        exitReplay({ restoreOrigin: true });
        return;
      }
      const changed = starmap.plotMode || starmap.rulerMode;
      starmap.setPlotMode(false);
      starmap.setRulerMode(false);
      syncMapModeButtons();
      if (changed) renderCurrentInspector();
      return;
    }

    const isVcrScrubber = document.activeElement?.id === "vcr-scrubber";
    if ((tag === "INPUT" && !isVcrScrubber) || tag === "SELECT" || tag === "TEXTAREA") return;

    const vcrOpen = !document.getElementById("modal-vcr")?.classList.contains("hidden");
    if (vcrOpen) {
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (isVcrScrubber && (e.key === "ArrowLeft" || e.key === "ArrowRight")) return;
      if (e.code === "Space") {
        e.preventDefault();
        if (!e.repeat) vcrViewer.togglePlay();
      } else if ((e.key === "ArrowLeft" && e.shiftKey) || e.key === "[") {
        e.preventDefault();
        vcrViewer.jumpRound(-1);
      } else if ((e.key === "ArrowRight" && e.shiftKey) || e.key === "]") {
        e.preventDefault();
        vcrViewer.jumpRound(1);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        vcrViewer.stepBy(-1);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        vcrViewer.stepBy(1);
      } else if (e.key === "Home") {
        e.preventDefault();
        vcrViewer.stop();
        vcrViewer.stepTo(0);
      } else if (e.key === "End") {
        e.preventDefault();
        vcrViewer.stop();
        vcrViewer.stepTo(Math.max(0, (vcrViewer.frames?.length || 1) - 1));
      } else if (e.key === "r" || e.key === "R") {
        e.preventDefault();
        if (!e.repeat) vcrViewer.toggleRange();
      }
      return;
    }
    const isReplayScrubber = active?.id === "replay-scrubber";
    if (isVcrScrubber) return;
    if (isReplayScrubber && ["ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key)) return;

    if (anyModalOpen()) return;

    if ((e.code === "Space" && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey)) {
      if (tag === "BUTTON" || tag === "SUMMARY" || tag === "A") return;
      e.preventDefault();
      if (state.replayActive) {
        state.replayPaused = !state.replayPaused;
        if (state.replayPaused) syncArenaUrlTurn();
        syncTimelineControls();
        if (!state.replayPaused) scheduleReplayTick();
      } else if (isSpectating() && getTimelineNav().branchPath.length >= 2) {
        const nav = getTimelineNav();
        const restartTid = nav.nextTurnId ? null : nav.branchPath[0]?.id ?? null;
        startReplay(restartTid ?? state.gameState?.timeline?.current_turn_id ?? null);
      } else if (!isSpectating()) {
        handleEndTurn();
      }
      return;
    }

    if (isReplayBarVisible() && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const nav = getTimelineNav();
      const curTid = state.gameState?.timeline?.current_turn_id ?? null;
      if (e.key === "[" || e.key === "]") {
        const bNav = findBattleNavigation(nav.branchPath, curTid);
        const tid = e.key === "[" ? bNav.prevBattleId : bNav.nextBattleId;
        if (tid != null) {
          e.preventDefault();
          state.replayPaused = true;
          checkoutTurnId(tid, { keepReplay: state.replayActive, updateUrl: true });
        }
        return;
      }
      if (!isReplayScrubber && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
        const delta = (e.key === "ArrowLeft" ? -1 : 1) * (e.shiftKey ? 10 : 1);
        const tid = findStepTurnId(nav.branchPath, curTid, delta);
        if (tid != null) {
          e.preventDefault();
          state.replayPaused = true;
          checkoutTurnId(tid, { keepReplay: state.replayActive, updateUrl: true });
        }
        return;
      }
      if (!isReplayScrubber && (e.key === "Home" || e.key === "End")) {
        const target = e.key === "Home" ? nav.branchPath[0]?.id : nav.latestTurnId;
        if (target != null && target !== curTid) {
          e.preventDefault();
          state.replayPaused = true;
          checkoutTurnId(target, { keepReplay: state.replayActive, updateUrl: true });
        }
        return;
      }
    }

    if (e.key === "Enter" && e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      if (!isSpectating()) handleEndTurn();
      return;
    }

    if (e.ctrlKey || e.metaKey || e.altKey) return;

    if (e.key === "d" || e.key === "D") {
      if (state.gameState) {
        designer.open(state.gameState, state.catalog);
        openModal("modal-designer");
      }
    } else if (e.key === "t" || e.key === "T") {
      if (state.gameState) {
        techTree.open(state.gameState, state.catalog);
        openModal("modal-tech");
      }
    } else if (e.key === "F3") {
      e.preventDefault();
      if (state.gameState) {
        reports.open(state.gameState, state.catalog);
        openModal("modal-reports");
      }
    } else if (e.key === "F10") {
      e.preventDefault();
      openVictoryModal();
    } else if (e.key === "b" || e.key === "B") {
      if (state.gameState) {
        openModal("modal-vcr");
        vcrViewer.open(state.gameState?.view?.recent_replays || [], 0, state.catalog, empireNames());
      }
    } else if (e.key === "r" || e.key === "R") {
      cycleScannerMode();
    } else if (e.key === "m" || e.key === "M") {
      els.btnRulerMode?.click();
    } else if (e.key === "p" || e.key === "P") {
      if (!isSpectating()) els.btnPlotMode?.click();
    } else if (e.key === "/") {
      e.preventDefault();
      openJumpPicker();
    } else if (e.key === "[" || e.key === "]") {
      const owned = state.gameState?.view?.owned_planets || [];
      if (!owned.length) return;
      const curId = state.selection.type === "planet" ? state.selection.id : state.lastPlanetId;
      const idx = owned.findIndex((p) => p.id === curId);
      const step = e.key === "]" ? 1 : -1;
      const next = owned[(Math.max(0, idx) + step + owned.length) % owned.length];
      focusPlanet(next.id, { center: true, openSheetHalf: true });
    } else if (e.key === "n" || e.key === "N") {
      const gs = state.gameState;
      const owned = gs?.view?.owned_fleets || [];
      const idle = owned.filter((f) => isFleetIdle(gs, f));
      const pool = idle.length ? idle : owned;
      if (!pool.length) return;
      const idx = pool.findIndex((f) => f.id === state.selection.id);
      const next = pool[(idx + 1) % pool.length];
      focusFleet(next.id, { center: true, openSheetHalf: true });
    } else if (e.key === "c" || e.key === "C") {
      const owned = state.gameState?.view?.owned_planets || [];
      const hw = owned.find((p) => p.is_homeworld) || owned[0];
      if (hw) focusPlanet(hw.id, { center: true, openSheetHalf: false });
    }
  });

  let jumpFilter = "all";
  let jumpActiveIdx = 0;

  const getFilteredJumpItems = (query) => {
    const view = state.gameState?.view;
    if (!view) return { total: 0, shown: [] };
    const q = String(query || "").trim().toLowerCase();
    const ownSet = new Set((view.owned_planets || []).map((p) => p.id));
    const all = [
      ...(view.planet_reports || []).map((p) => ({
        kind: "planet",
        id: p.id,
        name: p.name,
        meta: ownSet.has(p.id) ? "Colony" : p.intel ? "Surveyed" : "Star",
        x: p.x,
        y: p.y,
        rank: ownSet.has(p.id) ? 0 : p.intel ? 1 : 2,
      })),
      ...(view.owned_fleets || []).map((f) => ({
        kind: "fleet",
        id: f.id,
        name: f.name,
        meta: "Fleet",
        detail: describeMapHit(state.gameState, { kind: "owned_fleet", item: f }).detail,
        x: f.x,
        y: f.y,
        rank: 0,
      })),
    ];
    const matched = all
      .filter((it) => {
        if (jumpFilter === "colony" && it.meta !== "Colony") return false;
        if (jumpFilter === "fleet" && it.kind !== "fleet") return false;
        if (jumpFilter === "surveyed" && (it.kind !== "planet" || it.meta === "Star")) return false;
        return !q || it.name.toLowerCase().includes(q);
      })
      .sort((a, b) => a.rank - b.rank || a.name.localeCompare(b.name));
    return { total: matched.length, shown: matched.slice(0, 40) };
  };

  const renderJumpResults = (query, resetIdx = true) => {
    const resEl = document.getElementById("jump-results");
    const countEl = document.getElementById("jump-count");
    if (!resEl || !state.gameState?.view) return [];
    const { total, shown: items } = getFilteredJumpItems(query);
    if (resetIdx) jumpActiveIdx = 0;
    else if (items.length > 0) jumpActiveIdx = Math.max(0, Math.min(jumpActiveIdx, items.length - 1));
    else jumpActiveIdx = 0;
    if (countEl) {
      countEl.textContent = total > items.length ? `Showing ${items.length} of ${total}` : `${total} match${total === 1 ? "" : "es"}`;
    }

    resEl.innerHTML = items.length
      ? items
          .map(
            (it, idx) => `<button type="button" class="jump-row ${idx === jumpActiveIdx ? "active" : ""}" data-jump-pick="${idx}">
              <span><strong>${escHtml(it.name)}</strong> <span class="muted small-note ${it.detail ? "no-phone" : ""}">(${escHtml(it.meta)})</span>${it.detail ? `<span class="phone-text jump-detail">${escHtml(it.detail)}</span>` : ""}</span>
              <span class="mono muted small-note jump-coords">(${Math.round(it.x)}, ${Math.round(it.y)})</span>
            </button>`
          )
          .join("")
      : `<div class="muted">No planets or fleets match "${escHtml(query)}".</div>`;
    resEl.querySelectorAll("[data-jump-pick]").forEach((btn) =>
      btn.addEventListener("click", () => {
        const chosen = items[Number(btn.dataset.jumpPick)];
        if (!chosen) return;
        closeModal("modal-jump");
        if (chosen.kind === "planet") focusPlanet(chosen.id, { center: true, openSheetHalf: true });
        else focusFleet(chosen.id, { center: true, openSheetHalf: true });
      })
    );
    return items;
  };

  function openJumpPicker() {
    if (!state.gameState) return;
    jumpFilter = "all";
    jumpActiveIdx = 0;
    document.querySelectorAll("[data-jump-filter]").forEach((b) =>
      b.classList.toggle("active", b.dataset.jumpFilter === "all")
    );
    const inp = document.getElementById("jump-search-input");
    if (inp) {
      inp.value = "";
      inp.placeholder = isPhoneLayout() ? "Type a name…" : "Type planet or fleet name... (↑/↓ & Enter jumps)";
    }
    renderJumpResults("", true);
    openModal("modal-jump");
    // Sideways, the on-screen keyboard would cover the whole list
    if (!window.matchMedia(PHONE_LANDSCAPE_QUERY).matches) setTimeout(() => inp?.focus(), 0);
  }

  els.hudVictoryBadge?.addEventListener("click", () => {
    openVictoryModal({ focusVictoryTab: true });
  });
  els.hudVictoryBadge?.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.code === "Space") {
      e.preventDefault();
      openVictoryModal({ focusVictoryTab: true });
    }
  });
  els.btnTurnPrev?.addEventListener("click", () => {
    const nav = getTimelineNav();
    const pid = nav.prevTurnId ?? state.gameState?.timeline?.parent_turn_id;
    if (pid) checkoutTurnId(pid);
  });
  els.btnTurnNext?.addEventListener("click", () => {
    const nav = getTimelineNav();
    const cid = nav.nextTurnId ?? state.gameState?.timeline?.child_turn_ids?.[0];
    if (cid) checkoutTurnId(cid);
  });
  els.btnTimelineToggle?.addEventListener("click", async () => {
    if (!state.gameState) return;
    state.renamingBranch = null;
    await refreshTimelineHistory();
    renderTimelineModal();
    openModal("modal-timeline");
  });
  els.btnJumpLatest?.addEventListener("click", () => {
    const nav = getTimelineNav();
    if (nav.latestTurnId) checkoutTurnId(nav.latestTurnId, { keepBranch: nav.activeBranch });
  });
  const stepReplayBy = (delta) => {
    const nav = getTimelineNav();
    const tid = findStepTurnId(nav.branchPath, state.gameState?.timeline?.current_turn_id ?? null, delta);
    state.replayPaused = true;
    if (tid != null) checkoutTurnId(tid, { keepReplay: state.replayActive, updateUrl: true });
    else syncTimelineControls();
  };
  els.btnReplayStart?.addEventListener("click", () => {
    const nav = getTimelineNav();
    const firstId = nav.branchPath[0]?.id;
    state.replayPaused = true;
    if (firstId != null && firstId !== state.gameState?.timeline?.current_turn_id) {
      checkoutTurnId(firstId, { keepReplay: state.replayActive, updateUrl: true });
    } else {
      syncTimelineControls();
    }
  });
  els.btnReplayPrevBattle?.addEventListener("click", () => {
    const nav = getTimelineNav();
    const bNav = findBattleNavigation(nav.branchPath, state.gameState?.timeline?.current_turn_id ?? null);
    state.replayPaused = true;
    if (bNav.prevBattleId != null) {
      checkoutTurnId(bNav.prevBattleId, { keepReplay: state.replayActive, updateUrl: true });
    } else {
      syncTimelineControls();
    }
  });
  els.btnReplayNextBattle?.addEventListener("click", () => {
    const nav = getTimelineNav();
    const bNav = findBattleNavigation(nav.branchPath, state.gameState?.timeline?.current_turn_id ?? null);
    state.replayPaused = true;
    if (bNav.nextBattleId != null) {
      checkoutTurnId(bNav.nextBattleId, { keepReplay: state.replayActive, updateUrl: true });
    } else {
      syncTimelineControls();
    }
  });
  els.btnReplayBack5?.addEventListener("click", () => stepReplayBy(-5));
  els.btnReplayFwd5?.addEventListener("click", () => stepReplayBy(5));
  els.btnReplayPlay?.addEventListener("click", () => {
    if (!state.replayActive) {
      if (!isSpectating()) return;
      const nav = getTimelineNav();
      const startTid = nav.nextTurnId ? state.gameState?.timeline?.current_turn_id ?? null : nav.branchPath[0]?.id ?? null;
      startReplay(startTid);
      return;
    }
    state.replayPaused = !state.replayPaused;
    if (state.replayPaused) syncArenaUrlTurn();
    syncTimelineControls();
    if (!state.replayPaused) scheduleReplayTick();
  });
  els.btnReplayPrev?.addEventListener("click", () => stepReplayBy(-1));
  els.btnReplayNext?.addEventListener("click", () => stepReplayBy(1));
  els.btnReplaySpeed?.addEventListener("click", () => {
    const idx = REPLAY_SPEEDS.indexOf(state.replaySpeedMs);
    state.replaySpeedMs = REPLAY_SPEEDS[(idx + 1) % REPLAY_SPEEDS.length];
    syncTimelineControls();
    if (state.replayActive && !state.replayPaused) scheduleReplayTick();
  });
  els.btnReplayVcr?.addEventListener("click", () => {
    const curTid = state.gameState?.timeline?.current_turn_id ?? null;
    const replays = state.gameState?.view?.recent_replays;
    if (Array.isArray(replays) && replays.length > 0) {
      openModal("modal-vcr");
      vcrViewer.open(replays, 0, state.catalog);
      return;
    }
    if (curTid != null) openHistoricalTurnVcr(curTid, 0);
  });
  els.replayScrubber?.addEventListener("pointerdown", () => {
    state.replayScrubbing = true;
    if (state.replayActive && !state.replayPaused) {
      state.replayPaused = true;
      syncTimelineControls();
    }
  });
  els.replayScrubber?.addEventListener("input", (e) => {
    state.replayScrubbing = true;
    if (state.replayActive && !state.replayPaused) {
      state.replayPaused = true;
    }
    const nav = getTimelineNav();
    const idx = Math.max(0, Math.min(nav.branchPath.length - 1, Number(e.target.value) || 0));
    const node = nav.branchPath[idx];
    const lastNode = nav.branchPath[nav.branchPath.length - 1];
    if (node && els.replayStatus) {
      const hasB = Boolean(node.has_battles || Number(node.battle_count || 0) > 0);
      els.replayStatus.textContent = isSpectating()
        ? `${spectatorYearLabel(node.year, lastNode?.year ?? node.year)}${hasB ? " ⚔" : ""}`
        : `Yr ${node.year}${hasB ? " ⚔" : ""}`;
    }
  });
  els.replayScrubber?.addEventListener("change", (e) => {
    state.replayScrubbing = false;
    const nav = getTimelineNav();
    const idx = Math.max(0, Math.min(nav.branchPath.length - 1, Number(e.target.value) || 0));
    const node = nav.branchPath[idx];
    if (node && node.id !== state.gameState?.timeline?.current_turn_id) {
      checkoutTurnId(node.id, { keepReplay: state.replayActive, updateUrl: true });
    } else {
      syncTimelineControls();
    }
  });
  els.btnReplayStay?.addEventListener("click", () => stopReplay(true));
  els.btnReplayExit?.addEventListener("click", () => exitReplay({ restoreOrigin: true }));

  document.getElementById("btn-jump-picker")?.addEventListener("click", openJumpPicker);
  document.querySelectorAll("[data-jump-filter]").forEach((btn) =>
    btn.addEventListener("click", () => {
      jumpFilter = btn.dataset.jumpFilter || "all";
      document.querySelectorAll("[data-jump-filter]").forEach((b) =>
        b.classList.toggle("active", b.dataset.jumpFilter === jumpFilter)
      );
      const inp = document.getElementById("jump-search-input");
      renderJumpResults(inp?.value || "", true);
      if (!window.matchMedia(PHONE_LANDSCAPE_QUERY).matches) inp?.focus();
    })
  );
  document.getElementById("jump-search-input")?.addEventListener("input", (e) => {
    renderJumpResults(e.target.value, true);
  });
  document.getElementById("jump-search-input")?.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const inpVal = e.target.value || "";
      const { shown } = getFilteredJumpItems(inpVal);
      if (!shown.length) return;
      jumpActiveIdx =
        e.key === "ArrowDown"
          ? (jumpActiveIdx + 1) % shown.length
          : (jumpActiveIdx - 1 + shown.length) % shown.length;
      renderJumpResults(inpVal, false);
      const activeBtn = document.querySelector(`#jump-results [data-jump-pick='${jumpActiveIdx}']`);
      activeBtn?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter") {
      e.preventDefault();
      const targetBtn =
        document.querySelector(`#jump-results [data-jump-pick='${jumpActiveIdx}']`) ||
        document.querySelector("#jump-results [data-jump-pick='0']");
      targetBtn?.click();
    }
  });
}

async function copyTextWithFeedback(text, btn = null, label = "Token") {
  if (!text) return;
  let copied = false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      copied = true;
    }
  } catch {
    copied = false;
  }
  if (!copied) {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try {
      copied = document.execCommand("copy");
    } catch {
      copied = false;
    }
    ta.remove();
  }
  if (btn && copied) {
    const orig = btn.textContent;
    btn.textContent = "Copied!";
    setTimeout(() => {
      if (btn.isConnected) btn.textContent = orig;
    }, 1800);
  }
  const cleanLabel = String(label || "Token").trim() || "Token";
  const lower = cleanLabel.toLowerCase();
  toast(copied ? `${cleanLabel} copied to clipboard.` : `Select and copy the ${lower} manually.`, !copied);
}

function setAuthError(msg = "") {
  if (!els.authErrorBanner) return;
  const clean = String(msg || "").trim();
  els.authErrorBanner.textContent = clean;
  els.authErrorBanner.classList.toggle("hidden", !clean);
}

function syncAuthUi() {
  const uname = state.authUser?.username || "";
  if (els.btnAccount) {
    els.btnAccount.textContent = uname || "Sign In";
    els.btnAccount.title = uname
      ? `Signed in as ${uname} — Manage Account & Token`
      : "Sign In / Create Account";
  }
  if (els.btnMobAccount) {
    els.btnMobAccount.textContent = uname ? `Account (${uname})` : "Account";
  }
  if (els.gamesAccountLabel) {
    els.gamesAccountLabel.textContent = uname ? `Signed in as: ${uname}` : "Not signed in";
  }
  if (els.btnGamesSwitchAccount) {
    els.btnGamesSwitchAccount.textContent = uname ? "Switch / Token" : "Sign In";
  }
  if (els.btnAuthClose) {
    const canClose = (Boolean(state.authUser) || Boolean(state.gameState)) && state.authModalMode !== "created";
    els.btnAuthClose.classList.toggle("hidden", !canClose);
  }
  syncExportButtonState();
}

function renderSavedAccountRows(container, { allowSignInCurrent = false } = {}) {
  if (!container) return;
  const saved = loadSavedAccounts();
  if (!saved.length) {
    container.innerHTML = `<div class="muted small-note">No saved accounts stored on this browser yet.</div>`;
    return;
  }
  container.innerHTML = saved
    .map((acc) => {
      const isCurrent = Boolean(state.authToken && acc.token === state.authToken);
      const masked = `${acc.token.slice(0, 10)}…${acc.token.slice(-4)}`;
      return `<div class="saved-game-row">
        <div class="account-row-meta">
          <div><strong>${escHtml(acc.username)}</strong>${isCurrent ? ` <span class="badge badge-ok">Active</span>` : ""}</div>
          <div class="mono muted" style="font-size:max(var(--fs-min), calc(11.5px * var(--fs-scale)));">${escHtml(masked)}</div>
        </div>
        <div class="row-actions">
          ${
            !isCurrent || allowSignInCurrent
              ? `<button class="btn btn-sm btn-primary" type="button" data-auth-pick="${escHtml(acc.token)}">${isCurrent ? "Use" : "Switch"}</button>`
              : ""
          }
          <button class="btn btn-sm btn-danger" type="button" data-auth-forget="${escHtml(acc.token)}">Forget</button>
        </div>
      </div>`;
    })
    .join("");
}

function setAuthModalMode(mode, errorMsg = "") {
  const saved = loadSavedAccounts();
  const effective = mode === "choose" && saved.length === 0 ? "register" : mode;
  state.authModalMode = effective;
  setAuthError(errorMsg);

  const isCreated = effective === "created";
  els.authModeTabs?.classList.toggle("hidden", isCreated);
  els.btnAuthTabChoose?.classList.toggle("hidden", saved.length === 0);
  els.btnAuthTabChoose?.classList.toggle("active", effective === "choose");
  els.btnAuthTabRegister?.classList.toggle("active", effective === "register");
  els.btnAuthTabLogin?.classList.toggle("active", effective === "login");

  els.authPanelChoose?.classList.toggle("hidden", effective !== "choose");
  els.authPanelRegister?.classList.toggle("hidden", effective !== "register");
  els.authPanelLogin?.classList.toggle("hidden", effective !== "login");
  els.authPanelCreated?.classList.toggle("hidden", !isCreated);

  if (els.authModalTitle) {
    els.authModalTitle.textContent = isCreated
      ? "Account Created"
      : effective === "choose"
      ? "Choose Account"
      : "Sign In to Gaseous Orbs!";
  }
  syncAuthUi();

  if (effective === "choose") {
    renderSavedAccountRows(els.authSavedAccountsList, { allowSignInCurrent: true });
  } else if (effective === "register") {
    setTimeout(() => els.authRegisterUsername?.focus(), 0);
  } else if (effective === "login") {
    setTimeout(() => els.authLoginToken?.focus(), 0);
  }
}

function openAuthModal(mode = "register", errorMsg = "") {
  setAuthModalMode(mode, errorMsg);
  openModal("modal-auth");
}

function renderAccountModal() {
  if (els.accountCurrentUsername) {
    els.accountCurrentUsername.textContent = state.authUser?.username || "—";
  }
  if (els.accountTokenDisplay) {
    els.accountTokenDisplay.textContent =
      state.accountTokenRevealed && state.authToken ? state.authToken : "••••••••••••••••••••••••••••";
  }
  if (els.btnAccountToggleToken) {
    els.btnAccountToggleToken.textContent = state.accountTokenRevealed ? "Hide" : "Show";
  }
  renderSavedAccountRows(els.accountSavedList, { allowSignInCurrent: false });
}

function openAccountModal() {
  if (!state.authUser) {
    openAuthModal(loadSavedAccounts().length > 0 ? "choose" : "register");
    return;
  }
  state.accountTokenRevealed = false;
  renderAccountModal();
  openModal("modal-account");
}

async function loadInitialGameForCurrentUser() {
  if (!state.authUser) return;
  const games = await api.listGames();
  const lastId = Number(localStorage.getItem(lastGameStorageKey(state.authUser.id)));
  const lastMatch = lastId ? games.find((g) => g.id === lastId) : null;
  if (lastMatch) {
    if (lastMatch.status === "lobby") {
      await openLobbyModal(lastMatch.id);
    } else {
      applyLoadedGame(await api.getGame(lastMatch.id), false);
    }
    return;
  }
  const activeFirst = games.find((g) => g.status !== "lobby");
  if (activeFirst) {
    applyLoadedGame(await api.getGame(activeFirst.id), false);
  } else if (games.length > 0) {
    await openLobbyModal(games[0].id);
  } else {
    const gs = await api.createGame({
      name: "Sol Frontier",
      seed: 42,
      num_planets: 28,
      num_empires: 2,
    });
    applyLoadedGame(gs, false);
  }
}

async function completeSignIn(user, token, { showCreatedScreen = false, skipInitialLoad = false } = {}) {
  if (state.gameState && state.authToken && state.authToken !== token) {
    try {
      await flushPendingOrders();
    } catch {
      // Old session might be stale; do not block switching accounts
    }
  }
  if (state.authToken !== token || !state.gameState) {
    applyLoadedGame(null, false, { clearLastGame: false });
  }
  state.authUser = user;
  state.authToken = token;
  state.accountTokenRevealed = false;
  setActiveAuthToken(token);
  upsertSavedAccount({
    id: user.id,
    username: user.username,
    token,
    createdAt: user.created_at,
  });

  if (showCreatedScreen) {
    if (els.authCreatedUsername) els.authCreatedUsername.textContent = user.username;
    if (els.authCreatedTokenValue) els.authCreatedTokenValue.value = token;
    closeModal("modal-account");
    closeModal("modal-games");
    openAuthModal("created");
    return;
  }

  state.authModalMode = "login";
  syncAuthUi();
  if (skipInitialLoad) {
    closeModal("modal-account");
    closeModal("modal-auth", { force: true });
    closeModal("modal-games");
    return;
  }
  try {
    await loadInitialGameForCurrentUser();
  } finally {
    closeModal("modal-account");
    closeModal("modal-auth", { force: true });
    closeModal("modal-games");
  }
}

async function signInWithSavedToken(token, { fromModal = "auth" } = {}) {
  if (state.authBusy) return;
  state.authBusy = true;
  try {
    const { user } = await api.authMe(token);
    await completeSignIn(user, token);
    toast(`Signed in as ${user.username}.`);
  } catch (err) {
    if (err.status === 401) {
      const msg = "That saved token was rejected by the server. Click Forget to remove it, or sign in with a valid token.";
      if (fromModal === "account") {
        closeModal("modal-account");
      }
      openAuthModal("choose", msg);
    } else if (fromModal === "auth") {
      setAuthError(err.message);
    } else {
      toast(err.message, true);
    }
  } finally {
    state.authBusy = false;
  }
}

async function signOutThisTab() {
  stopMpPolling();
  clearLobbyTimers();
  stopLobbyPolling();
  state.lobbyState = null;
  state.lobbyRaceDirty = false;
  state.lobbyConfigDirty = false;
  state.lobbyMapOpen = false;
  state.lobbyStarting = false;
  if (state.gameState && state.authToken) {
    try {
      await flushPendingOrders();
    } catch {
      // ignore flush failure on sign out
    }
  }
  applyLoadedGame(null, false, { clearLastGame: false });
  state.authUser = null;
  state.authToken = null;
  state.accountTokenRevealed = false;
  setActiveAuthToken(null);
  syncAuthUi();
  for (const id of ["modal-account", "modal-games", "modal-lobby", "modal-tech", "modal-reports", "modal-designer", "modal-vcr", "modal-timeline", "modal-victory"]) {
    closeModal(id, { force: true });
  }
  openAuthModal(loadSavedAccounts().length > 0 ? "choose" : "register");
}

function wireMpControls() {
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      if (state.gameState?.mode === "multi" && state.gameState?.status === "active") {
        pollMpTurnStatus().catch(() => {});
      }
      if (state.lobbyState && !document.getElementById("modal-lobby")?.classList.contains("hidden")) {
        pollLobbyState().catch(() => {});
      }
    }
  });

  els.btnCreateMpLobby?.addEventListener("click", () => {
    if (promptSignInFromGamesModal("Sign in or create an account to create a custom lobby.")) return;
    return runMutation(async () => {
      await raceWizard.ensureFreshPreview();
      if (!raceWizard.isRaceValid()) {
        toast("Custom race exceeds 1,650 Advantage Point budget.", true);
        return;
      }
      const name = document.getElementById("new-game-name").value.trim() || undefined;
      const seedVal = document.getElementById("new-game-seed").value.trim();
      const parsedSeed = seedVal ? Number(seedVal) : undefined;
      const seed = Number.isFinite(parsedSeed) ? Math.max(0, Math.floor(parsedSeed)) : undefined;
      const universe_size = document.getElementById("new-game-size")?.value || "small";
      const universe_density = document.getElementById("new-game-density")?.value || "normal";
      const name_theme = document.getElementById("new-game-name-theme")?.value || "astronomical";
      const num_planets = Number(document.getElementById("new-game-planets").value || 96);
      const num_humans = 1;
      const rawEmpires = Number(document.getElementById("new-game-empires").value || 2);
      const num_empires = Math.max(2, Math.min(16, rawEmpires));
      const ai_difficulty = document.getElementById("new-game-ai-difficulty")?.value || "standard";
      const race = raceWizard.getRaceConfig() || undefined;
      const public_spectate = els.newGamePublicSpectate ? Boolean(els.newGamePublicSpectate.checked) : true;
      const enable_wormholes = Boolean(els.newGameWormholes?.checked);
      const enable_mystery_trader = Boolean(els.newGameMysteryTrader?.checked);
      try {
        try { await flushPendingOrders(); } catch {}
        const lobby = await api.createLobby({
          name,
          seed,
          universe_size,
          universe_density,
          name_theme,
          num_planets,
          num_humans,
          num_empires,
          ai_difficulty,
          race,
          public_spectate,
          enable_wormholes,
          enable_mystery_trader,
        });
        closeModal("modal-games");
        initializeLobbyModalState(lobby);
        renderLobbyModal();
        openModal("modal-lobby");
        startLobbyPolling();
        toast("Custom game setup created!");
      } catch (err) {
        toast(err.message, true);
      }
    });
  });

  els.btnJoinLobby?.addEventListener("click", () => {
    if (promptSignInFromGamesModal("Sign in or create an account to join a multiplayer lobby.")) return;
    return runMutation(async () => {
      const code = els.joinInviteCode?.value?.trim().toUpperCase() || "";
      if (!code) {
        toast("Enter an invite code to join.", true);
        return;
      }
      try {
        try { await flushPendingOrders(); } catch {}
        const res = await api.joinLobby(code);
        if (els.joinInviteCode) els.joinInviteCode.value = "";
        closeModal("modal-games");
        if (res.status === "active") {
          const gs = await api.getGame(res.game_id);
          applyLoadedGame(gs, false);
          toast(`Joined active multiplayer sector "${gs.name}".`);
        } else if (res.lobby) {
          if (state.authUser) {
            localStorage.setItem(lastGameStorageKey(state.authUser.id), String(res.lobby.game_id));
          }
          initializeLobbyModalState(res.lobby);
          renderLobbyModal();
          openModal("modal-lobby");
          startLobbyPolling();
          toast(`Joined lobby "${res.lobby.name}" as Empire #${res.lobby.viewer_empire_id}.`);
        }
      } catch (err) {
        toast(err.message, true);
      }
    });
  });

  els.btnLobbyCopyCode?.addEventListener("click", () => {
    copyTextWithFeedback(state.lobbyState?.invite_code || "", els.btnLobbyCopyCode, "Invite code");
  });

  els.btnLobbyClose?.addEventListener("click", () => closeModal("modal-lobby"));

  function enqueueLobbyMutation(fn) {
    state.lobbyPendingOps += 1;
    state.lobbyBusy = true;
    setLobbyError("");
    const run = state.lobbyQueue.then(async () => {
      try {
        await fn();
      } catch (err) {
        if (!state.lobbyState?.is_host && (err?.status === 404 || err?.status === 403)) {
          handleLobbyRemoved(state.lobbyState?.name, state.lobbyState?.game_id);
        } else {
          setLobbyError(err.message);
        }
      } finally {
        state.lobbyPendingOps = Math.max(0, state.lobbyPendingOps - 1);
        state.lobbyBusy = state.lobbyPendingOps > 0;
        if (state.lobbyPendingOps === 0 && state.lobbyState) {
          renderLobbyModal();
        }
      }
    });
    state.lobbyQueue = run.catch(() => {});
    return run;
  }

  els.btnLobbyRegenCode?.addEventListener("click", () => {
    const gameId = state.lobbyState?.game_id;
    if (!gameId || !state.lobbyState?.is_host) return;
    enqueueLobbyMutation(async () => {
      state.lobbyState = await api.regenerateLobbyCode(gameId);
      toast("Generated new invite code (old code invalidated).");
    });
  });

  els.btnLobbyToggleMap?.addEventListener("click", () => {
    if (!state.lobbyState?.is_host) return;
    state.lobbyMapOpen = !state.lobbyMapOpen;
    if (state.lobbyMapOpen) {
      syncLobbyMapInputsFromState(state.lobbyState);
    }
    renderLobbyModal();
  });

  function saveLobbyConfigNow() {
    const lobby = state.lobbyState;
    if (!lobby?.is_host) return;
    if (state.lobbyConfigTimer != null) {
      clearTimeout(state.lobbyConfigTimer);
      state.lobbyConfigTimer = null;
    }
    const payload = readLobbyMapPayloadIfChanged(lobby);
    if (!payload) {
      state.lobbyConfigDirty = false;
      setLobbySaveBadge(els.lobbyMapSaveState, state.lobbyMapSaveState === "Unsaved" ? "Saved" : state.lobbyMapSaveState);
      return;
    }
    setLobbySaveBadge(els.lobbyMapSaveState, "Saving...");
    enqueueLobbyMutation(async () => {
      const cur = state.lobbyState;
      if (!cur?.is_host) return;
      try {
        const freshPayload = readLobbyMapPayloadIfChanged(cur);
        if (!freshPayload) {
          state.lobbyConfigDirty = false;
          setLobbySaveBadge(els.lobbyMapSaveState, "Saved");
          return;
        }
        const updated = await api.updateLobbyConfig(cur.game_id, freshPayload);
        state.lobbyState = updated;
        state.lobbyConfigDirty = false;
        setLobbySaveBadge(els.lobbyMapSaveState, "Saved");
      } catch (err) {
        setLobbySaveBadge(els.lobbyMapSaveState, "Save failed");
        throw err;
      }
    });
  }

  function scheduleLobbyConfigSave() {
    if (state.lobbyConfigTimer != null) clearTimeout(state.lobbyConfigTimer);
    state.lobbyConfigDirty = true;
    setLobbySaveBadge(els.lobbyMapSaveState, "Unsaved");
    state.lobbyConfigTimer = window.setTimeout(() => {
      state.lobbyConfigTimer = null;
      saveLobbyConfigNow();
    }, 450);
  }

  const syncLobbyPlanetCount = () => {
    const sz = els.lobbyCfgSize?.value || "small";
    const den = els.lobbyCfgDensity?.value || "normal";
    const preset = UNIVERSE_SIZE_PRESETS[sz];
    if (preset && els.lobbyCfgPlanets) {
      els.lobbyCfgPlanets.value = String(preset.counts[den] ?? preset.counts.normal);
    }
  };
  els.lobbyCfgSize?.addEventListener("change", () => {
    syncLobbyPlanetCount();
    saveLobbyConfigNow();
  });
  els.lobbyCfgDensity?.addEventListener("change", () => {
    syncLobbyPlanetCount();
    saveLobbyConfigNow();
  });
  els.lobbyCfgNameTheme?.addEventListener("change", () => saveLobbyConfigNow());
  els.lobbyCfgPublicScores?.addEventListener("change", () => saveLobbyConfigNow());
  els.lobbyCfgPublicSpectate?.addEventListener("change", () => saveLobbyConfigNow());
  els.lobbyCfgWormholes?.addEventListener("change", () => saveLobbyConfigNow());
  els.lobbyCfgMysteryTrader?.addEventListener("change", () => saveLobbyConfigNow());
  els.lobbyCfgName?.addEventListener("input", scheduleLobbyConfigSave);
  els.lobbyCfgName?.addEventListener("change", saveLobbyConfigNow);
  els.lobbyCfgPlanets?.addEventListener("input", scheduleLobbyConfigSave);
  els.lobbyCfgPlanets?.addEventListener("change", saveLobbyConfigNow);
  els.lobbyCfgSeed?.addEventListener("input", scheduleLobbyConfigSave);
  els.lobbyCfgSeed?.addEventListener("change", saveLobbyConfigNow);

  async function flushLobbyConfigIfDirty() {
    if (state.lobbyConfigTimer != null) {
      clearTimeout(state.lobbyConfigTimer);
      state.lobbyConfigTimer = null;
    }
    await state.lobbyQueue;
    const lobby = state.lobbyState;
    if (!lobby?.is_host) return { ok: true };
    const payload = readLobbyMapPayloadIfChanged(lobby);
    if (!payload) {
      state.lobbyConfigDirty = false;
      return { ok: true };
    }
    setLobbySaveBadge(els.lobbyMapSaveState, "Saving...");
    try {
      const updated = await api.updateLobbyConfig(lobby.game_id, payload);
      state.lobbyState = updated;
      state.lobbyConfigDirty = false;
      setLobbySaveBadge(els.lobbyMapSaveState, "Saved");
      return { ok: true };
    } catch (err) {
      setLobbySaveBadge(els.lobbyMapSaveState, "Save failed");
      setLobbyError(err.message);
      return { ok: false };
    }
  }

  function scheduleLobbyRaceAutoSave() {
    if (state.lobbyRaceTimer != null) clearTimeout(state.lobbyRaceTimer);
    state.lobbyRaceTimer = window.setTimeout(() => {
      state.lobbyRaceTimer = null;
      if (!state.lobbyState || !state.lobbyRaceOpen || !state.lobbyRaceDirty) return;
      enqueueLobbyMutation(async () => {
        if (!state.lobbyState || !state.lobbyRaceOpen || !state.lobbyRaceDirty) return;
        await raceWizard.ensureFreshPreview();
        if (!raceWizard.isRaceValid()) {
          setLobbySaveBadge(els.lobbyRaceSaveState, "Over 1,650 AP");
          return;
        }
        const cfg = raceWizard.getRaceConfig();
        setLobbySaveBadge(els.lobbyRaceSaveState, "Saving...");
        try {
          state.lobbyState = await api.updateLobbySeat(state.lobbyState.game_id, {
            action: "self",
            race: cfg,
          });
          state.lobbyRaceDirty = false;
          setLobbySaveBadge(els.lobbyRaceSaveState, "Saved");
        } catch (err) {
          setLobbySaveBadge(els.lobbyRaceSaveState, "Save failed");
          throw err;
        }
      });
    }, 500);
  }
  lobbyRaceAutoSave = scheduleLobbyRaceAutoSave;

  async function flushLobbyRaceIfDirty({ force = false } = {}) {
    if (state.lobbyRaceTimer != null) {
      clearTimeout(state.lobbyRaceTimer);
      state.lobbyRaceTimer = null;
    }
    await state.lobbyQueue;
    const lobby = state.lobbyState;
    if (!lobby || (!force && (!state.lobbyRaceOpen || !state.lobbyRaceDirty))) {
      return { ok: true };
    }
    await raceWizard.ensureFreshPreview();
    if (!raceWizard.isRaceValid()) {
      setLobbySaveBadge(els.lobbyRaceSaveState, "Over 1,650 AP");
      setLobbyError("Custom race exceeds 1,650 Advantage Point budget — fix before continuing.");
      return { ok: false };
    }
    setLobbySaveBadge(els.lobbyRaceSaveState, "Saving...");
    try {
      state.lobbyState = await api.updateLobbySeat(lobby.game_id, {
        action: "self",
        race: raceWizard.getRaceConfig(),
      });
      state.lobbyRaceDirty = false;
      setLobbySaveBadge(els.lobbyRaceSaveState, "Saved");
      return { ok: true };
    } catch (err) {
      if (!lobby.is_host && (err?.status === 404 || err?.status === 403)) {
        handleLobbyRemoved(lobby.name, lobby.game_id);
      } else {
        setLobbySaveBadge(els.lobbyRaceSaveState, "Save failed");
        setLobbyError(err.message);
      }
      return { ok: false };
    }
  }

  els.btnLobbyAddHuman?.addEventListener("click", () => {
    const gameId = state.lobbyState?.game_id;
    if (!gameId) return;
    enqueueLobbyMutation(async () => {
      state.lobbyState = await api.updateLobbySeat(gameId, {
        action: "add",
        is_human: true,
      });
    });
  });

  els.btnLobbyAddSeat?.addEventListener("click", () => {
    const gameId = state.lobbyState?.game_id;
    if (!gameId) return;
    enqueueLobbyMutation(async () => {
      state.lobbyState = await api.updateLobbySeat(gameId, {
        action: "add",
        is_human: false,
        ai_difficulty: "standard",
      });
    });
  });

  els.lobbySeatsList?.addEventListener("click", (e) => {
    const gameId = state.lobbyState?.game_id;
    if (!gameId) return;
    const toggleBtn = e.target.closest("[data-seat-toggle]");
    const kickBtn = e.target.closest("[data-seat-kick]");
    const removeBtn = e.target.closest("[data-seat-remove]");
    if (!toggleBtn && !kickBtn && !removeBtn) return;

    if (kickBtn && !armTwoClickConfirm(kickBtn, "Kick?", 3500)) {
      return;
    }

    const payload = toggleBtn
      ? {
          action: "configure",
          empire_id: Number(toggleBtn.dataset.seatToggle),
          is_human: toggleBtn.dataset.nextHuman === "1",
        }
      : kickBtn
        ? {
            action: "configure",
            empire_id: Number(kickBtn.dataset.seatKick),
            kick: true,
          }
        : {
            action: "remove",
            empire_id: Number(removeBtn.dataset.seatRemove),
          };
    enqueueLobbyMutation(async () => {
      state.lobbyState = await api.updateLobbySeat(gameId, payload);
    });
  });

  els.lobbySeatsList?.addEventListener("change", (e) => {
    const gameId = state.lobbyState?.game_id;
    if (!gameId) return;
    const diffSel = e.target.closest("[data-seat-diff]");
    const raceSel = e.target.closest("[data-seat-ai-race]");
    const teamSel = e.target.closest("[data-seat-team]");
    if (!diffSel && !raceSel && !teamSel) return;

    const payload = diffSel
      ? {
          action: "configure",
          empire_id: Number(diffSel.dataset.seatDiff),
          ai_difficulty: diffSel.value,
        }
      : raceSel
        ? {
            action: "configure",
            empire_id: Number(raceSel.dataset.seatAiRace),
            ai_race_prt: raceSel.value,
          }
        : {
            action: "configure",
            empire_id: Number(teamSel.dataset.seatTeam),
            team_id: Number(teamSel.value),
          };
    enqueueLobbyMutation(async () => {
      state.lobbyState = await api.updateLobbySeat(gameId, payload);
    });
  });

  els.btnLobbyToggleRace?.addEventListener("click", async () => {
    if (!state.lobbyState) return;
    if (!state.lobbyRaceOpen) {
      state.lobbyRaceOpen = true;
      const seat = state.lobbyState.seats.find(
        (s) => s.empire_id === state.lobbyState.viewer_empire_id
      );
      if (seat?.race) {
        raceWizard.setRace(seat.race);
      } else if (raceWizard.presets?.length) {
        const joat = raceWizard.presets.find((p) => p.prt === "Joat") || raceWizard.presets[0];
        raceWizard.setRace(joat);
      }
      state.lobbyRaceDirty = false;
      setLobbySaveBadge(els.lobbyRaceSaveState, "");
      mountRaceWizard(els.lobbyRaceWizardBox);
      raceWizard.render();
      raceWizard.refreshPreviewImmediate();
      els.lobbyRaceWizardBox?.classList.remove("hidden");
      els.btnLobbySaveRace?.classList.remove("hidden");
      if (els.btnLobbyToggleRace) els.btnLobbyToggleRace.textContent = "Hide Editor";
      syncLobbyActionButtons();
    } else {
      const res = await flushLobbyRaceIfDirty();
      if (!res.ok) return;
      state.lobbyRaceOpen = false;
      els.lobbyRaceWizardBox?.classList.add("hidden");
      els.btnLobbySaveRace?.classList.add("hidden");
      mountRaceWizard(els.gamesRaceWizardHost);
      if (els.btnLobbyToggleRace) els.btnLobbyToggleRace.textContent = "Customize Race";
      renderLobbyModal();
    }
  });

  els.btnLobbySaveRace?.addEventListener("click", async () => {
    if (!state.lobbyState || state.lobbyStarting) return;
    setLobbyError("");
    const res = await flushLobbyRaceIfDirty({ force: true });
    if (!res.ok || !state.lobbyState) return;
    state.lobbyRaceOpen = false;
    els.lobbyRaceWizardBox?.classList.add("hidden");
    els.btnLobbySaveRace?.classList.add("hidden");
    mountRaceWizard(els.gamesRaceWizardHost);
    if (els.btnLobbyToggleRace) els.btnLobbyToggleRace.textContent = "Customize Race";
    toast("Saved race to lobby.");
    renderLobbyModal();
  });

  els.btnLobbyReady?.addEventListener("click", async () => {
    if (!state.lobbyState || state.lobbyStarting) return;
    if (state.lobbyRaceTimer != null) {
      clearTimeout(state.lobbyRaceTimer);
      state.lobbyRaceTimer = null;
    }
    await state.lobbyQueue;
    const lobby = state.lobbyState;
    if (!lobby) return;
    const seat = lobby.seats.find((s) => s.empire_id === lobby.viewer_empire_id);
    const nextReady = !seat?.ready;
    const payload = { action: "self", ready: nextReady };
    if (state.lobbyRaceOpen && state.lobbyRaceDirty) {
      await raceWizard.ensureFreshPreview();
      if (!raceWizard.isRaceValid()) {
        setLobbySaveBadge(els.lobbyRaceSaveState, "Over 1,650 AP");
        setLobbyError("Custom race exceeds 1,650 Advantage Point budget — fix before marking ready.");
        return;
      }
      payload.race = raceWizard.getRaceConfig();
    }
    state.lobbyBusy = true;
    setLobbyError("");
    try {
      state.lobbyState = await api.updateLobbySeat(lobby.game_id, payload);
      if (payload.race) {
        state.lobbyRaceDirty = false;
        setLobbySaveBadge(els.lobbyRaceSaveState, "Saved");
      }
    } catch (err) {
      if (!lobby.is_host && (err?.status === 404 || err?.status === 403)) {
        handleLobbyRemoved(lobby.name, lobby.game_id);
      } else {
        setLobbyError(err.message);
      }
    } finally {
      state.lobbyBusy = false;
      if (state.lobbyState) renderLobbyModal();
    }
  });

  els.btnLobbyLeave?.addEventListener("click", async () => {
    const lobby = state.lobbyState;
    if (!lobby || lobby.is_host || state.lobbyStarting) return;
    if (!armTwoClickConfirm(els.btnLobbyLeave, "Leave?", 3500)) return;
    clearLobbyTimers();
    stopLobbyPolling();
    const leaveId = lobby.game_id;
    const leaveName = lobby.name;
    try {
      await api.leaveLobby(leaveId);
      state.lobbyState = null;
      state.lobbyRaceDirty = false;
      state.lobbyConfigDirty = false;
      if (state.authUser) {
        const key = lastGameStorageKey(state.authUser.id);
        if (localStorage.getItem(key) === String(leaveId)) {
          localStorage.removeItem(key);
        }
      }
      closeModal("modal-lobby");
      const gamesModal = document.getElementById("modal-games");
      if (gamesModal && !gamesModal.classList.contains("hidden")) {
        refreshSavedGamesList().catch(() => {});
      }
      toast(`Left lobby "${leaveName}".`);
    } catch (err) {
      if (err?.status === 404 || err?.status === 403) {
        handleLobbyRemoved(leaveName, leaveId);
      } else {
        setLobbyError(err.message);
        startLobbyPolling();
      }
    }
  });

  els.btnLobbyDelete?.addEventListener("click", async () => {
    const lobby = state.lobbyState;
    if (!lobby || !lobby.is_host || state.lobbyStarting) return;
    if (!armTwoClickConfirm(els.btnLobbyDelete, "Delete?", 3500)) return;
    clearLobbyTimers();
    stopLobbyPolling();
    const delId = lobby.game_id;
    const delName = lobby.name;
    try {
      await api.deleteGame(delId);
      state.lobbyState = null;
      state.lobbyRaceDirty = false;
      state.lobbyConfigDirty = false;
      if (state.authUser) {
        const key = lastGameStorageKey(state.authUser.id);
        if (localStorage.getItem(key) === String(delId)) {
          localStorage.removeItem(key);
        }
      }
      closeModal("modal-lobby");
      const gamesModal = document.getElementById("modal-games");
      if (gamesModal && !gamesModal.classList.contains("hidden")) {
        refreshSavedGamesList().catch(() => {});
      }
      toast(`Deleted lobby "${delName}".`);
    } catch (err) {
      setLobbyError(err.message);
      startLobbyPolling();
    }
  });

  els.btnLobbyStart?.addEventListener("click", async () => {
    if (!state.lobbyState || state.lobbyStarting) return;
    state.lobbyStarting = true;
    setLobbyError("");
    renderLobbyModal();
    try {
      await state.lobbyQueue;
      const cfgRes = await flushLobbyConfigIfDirty();
      if (!cfgRes.ok) return;
      const raceRes = await flushLobbyRaceIfDirty();
      if (!raceRes.ok) return;
      const gs = await api.startLobby(state.lobbyState.game_id);
      clearLobbyTimers();
      stopLobbyPolling();
      state.lobbyState = null;
      state.lobbyRaceDirty = false;
      state.lobbyConfigDirty = false;
      closeModal("modal-lobby");
      applyLoadedGame(gs, false);
      toast(
        gs.mode === "multi"
          ? `Started multiplayer sector "${gs.name}"!`
          : `Started custom sector "${gs.name}"!`
      );
    } catch (err) {
      setLobbyError(err.message);
    } finally {
      state.lobbyStarting = false;
      if (state.lobbyState) renderLobbyModal();
    }
  });
}

function handleForgetSavedToken(token, source) {
  removeSavedAccount(token);
  if (state.authToken === token) {
    toast("Removed from this browser's saved accounts (this tab stays signed in until you sign out).");
  } else {
    toast("Removed saved account from this browser.");
  }
  if (source === "account") {
    renderAccountModal();
  } else {
    const rem = loadSavedAccounts();
    setAuthModalMode(rem.length > 0 ? "choose" : "register");
  }
}

function wireAuthAndAccountControls() {
  els.btnAccount?.addEventListener("click", openAccountModal);
  els.btnMobAccount?.addEventListener("click", () => {
    closeModal("modal-mobile-menu");
    openAccountModal();
  });
  els.btnGamesSwitchAccount?.addEventListener("click", () => {
    closeModal("modal-games", { force: true });
    openAccountModal();
  });

  els.btnAuthTabChoose?.addEventListener("click", () => setAuthModalMode("choose"));
  els.btnAuthTabRegister?.addEventListener("click", () => setAuthModalMode("register"));
  els.btnAuthTabLogin?.addEventListener("click", () => setAuthModalMode("login"));

  els.authRegisterForm?.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (state.authBusy) return;
    const username = els.authRegisterUsername?.value?.trim() || "";
    if (!username) return;
    state.authBusy = true;
    if (els.btnAuthRegisterSubmit) els.btnAuthRegisterSubmit.disabled = true;
    setAuthError("");
    try {
      const res = await api.authRegister(username);
      if (els.authRegisterUsername) els.authRegisterUsername.value = "";
      await completeSignIn(res.user, res.token, { showCreatedScreen: true });
    } catch (err) {
      setAuthError(err.message);
    } finally {
      state.authBusy = false;
      if (els.btnAuthRegisterSubmit) els.btnAuthRegisterSubmit.disabled = false;
    }
  });

  els.authLoginForm?.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (state.authBusy) return;
    const token = els.authLoginToken?.value?.trim() || "";
    if (!token) return;
    state.authBusy = true;
    if (els.btnAuthLoginSubmit) els.btnAuthLoginSubmit.disabled = true;
    setAuthError("");
    try {
      const res = await api.authLogin(token);
      if (els.authLoginToken) els.authLoginToken.value = "";
      await completeSignIn(res.user, token);
      toast(`Signed in as ${res.user.username}.`);
    } catch (err) {
      setAuthError(err.message);
    } finally {
      state.authBusy = false;
      if (els.btnAuthLoginSubmit) els.btnAuthLoginSubmit.disabled = false;
    }
  });

  els.btnAuthCopyCreatedToken?.addEventListener("click", () => {
    copyTextWithFeedback(els.authCreatedTokenValue?.value || state.authToken, els.btnAuthCopyCreatedToken);
  });

  els.btnAuthContinue?.addEventListener("click", async () => {
    if (state.authBusy || !state.authUser) return;
    state.authBusy = true;
    if (els.btnAuthContinue) els.btnAuthContinue.disabled = true;
    try {
      state.authModalMode = "register";
      syncAuthUi();
      closeModal("modal-auth");
      await loadInitialGameForCurrentUser();
    } catch (err) {
      toast(`Failed to load sector: ${err.message}`, true);
    } finally {
      state.authBusy = false;
      if (els.btnAuthContinue) els.btnAuthContinue.disabled = false;
    }
  });

  els.authSavedAccountsList?.addEventListener("click", (e) => {
    const pickBtn = e.target.closest("[data-auth-pick]");
    if (pickBtn) {
      signInWithSavedToken(pickBtn.dataset.authPick, { fromModal: "auth" });
      return;
    }
    const forgetBtn = e.target.closest("[data-auth-forget]");
    if (forgetBtn) {
      handleForgetSavedToken(forgetBtn.dataset.authForget, "auth");
    }
  });

  els.accountSavedList?.addEventListener("click", (e) => {
    const pickBtn = e.target.closest("[data-auth-pick]");
    if (pickBtn) {
      signInWithSavedToken(pickBtn.dataset.authPick, { fromModal: "account" });
      return;
    }
    const forgetBtn = e.target.closest("[data-auth-forget]");
    if (forgetBtn) {
      handleForgetSavedToken(forgetBtn.dataset.authForget, "account");
    }
  });

  els.btnAccountToggleToken?.addEventListener("click", () => {
    state.accountTokenRevealed = !state.accountTokenRevealed;
    renderAccountModal();
  });

  els.btnAccountCopyToken?.addEventListener("click", () => {
    copyTextWithFeedback(state.authToken, els.btnAccountCopyToken);
  });

  els.btnAccountAddRegister?.addEventListener("click", () => {
    closeModal("modal-account");
    openAuthModal("register");
  });

  els.btnAccountAddLogin?.addEventListener("click", () => {
    closeModal("modal-account");
    openAuthModal("login");
  });

  els.btnAccountSignout?.addEventListener("click", signOutThisTab);
}

async function bootAuth() {
  syncAuthUi();
  const arenaParams = parseArenaParamsFromSearch(window.location.search);
  const spectateId = parseSpectateGameIdFromSearch(window.location.search);
  const tabToken = getActiveAuthToken();
  if (arenaParams != null || spectateId != null) {
    const savedForSpec = !tabToken ? loadSavedAccounts() : [];
    const candidateToken = tabToken || (savedForSpec.length === 1 ? savedForSpec[0].token : null);
    if (candidateToken) {
      try {
        const { user } = await api.authMe(candidateToken);
        state.authUser = user;
        state.authToken = candidateToken;
        if (!tabToken) setActiveAuthToken(candidateToken);
        syncAuthUi();
      } catch {
        if (tabToken) setActiveAuthToken(null);
      }
    }
    if (arenaParams != null) {
      await enterArenaSpectatorMode(arenaParams.seriesId, arenaParams.gameIndex, {
        startAtFirstTurn: arenaParams.turnId == null,
        turnId: arenaParams.turnId,
      });
    } else {
      await enterSpectatorMode(spectateId);
    }
    return;
  }
  if (tabToken) {
    try {
      const { user } = await api.authMe(tabToken);
      await completeSignIn(user, tabToken);
      return;
    } catch (err) {
      setActiveAuthToken(null);
      if (err.status === 401) {
        const saved = loadSavedAccounts();
        openAuthModal(
          saved.length > 0 ? "choose" : "login",
          "Your previous session token was rejected or expired. Pick an account, forget it, or sign in again."
        );
        return;
      }
      throw err;
    }
  }

  const saved = loadSavedAccounts();
  if (saved.length === 0) {
    openAuthModal("register");
    return;
  }
  if (saved.length === 1) {
    try {
      const { user } = await api.authMe(saved[0].token);
      await completeSignIn(user, saved[0].token);
      return;
    } catch (err) {
      if (err.status === 401) {
        openAuthModal(
          "choose",
          `Saved token for "${saved[0].username}" is no longer valid on this server. Click Forget or sign in with a valid token.`
        );
        return;
      }
      throw err;
    }
  }

  openAuthModal("choose");
}

async function boot() {
  state.lastPhoneLayout = isPhoneLayout();
  applyTextScale(state.textScale);
  applyTheme(state.theme);
  applyScannerMode(state.scannerMode);
  applyMapLayers(state.mapLayers);
  starmap.setMinimapCanvas(document.getElementById("starmap-minimap"));
  window.addEventListener("resize", syncToastBottom);
  const phoneSideways = window.matchMedia(PHONE_LANDSCAPE_QUERY);
  window.addEventListener("resize", () => {
    syncMapLayout();
    starmap.resize();
  });
  // Turning the phone changes the map's shape too much to keep the old view
  phoneSideways.addEventListener("change", () => {
    if (!isPhoneLayout()) return;
    if (state.mapBeforeSheet) state.mapBeforeSheet.fitted = true;
    syncMapLayout();
    starmap.resize();
    starmap.fitGalaxy();
  });
  if (typeof ResizeObserver !== "undefined") {
    const ro = new ResizeObserver(() => syncToastBottom());
    const tb = document.querySelector(".map-toolbar");
    if (tb) ro.observe(tb);
    if (els.mobileSpectatorBar) ro.observe(els.mobileSpectatorBar);
    if (els.replayBar) ro.observe(els.replayBar);
    ro.observe(document.getElementById("colony-card"));
  }
  wireStaticControls();
  applyLoadedGame(null, false, { clearLastGame: false, keepSpectateUrl: true });
  try {
    state.catalog = await api.catalog();
    starmap.setCatalog(state.catalog);
    raceWizard.setCatalog(state.catalog);
    await bootAuth();
  } catch (err) {
    toast(`Startup failed: ${err.message}`, true);
  }
}

boot();
