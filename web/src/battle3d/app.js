// The standalone page for the 3D battle viewer, which plays the sample battles.
//
// URL options: ?battle=N  ?t=SECONDS  ?paused  ?view=cinematic|balanced|tactical  ?q=high|medium|low
import { mountBattleViewer } from "./viewer.js";

const params = new URLSearchParams(location.search);
const host = document.getElementById("stage3d");

async function getJson(url) {
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url} returned ${res.status}`);
  return res.json();
}

async function boot() {
  let battles, catalog;
  try {
    [battles, catalog] = await Promise.all([getJson("/samples/battles.json"), getJson("/api/catalog")]);
  } catch (err) {
    host.textContent = `Couldn't load the battles: ${err.message}.`;
    return;
  }
  const viewer = mountBattleViewer(host, {
    battles,
    catalog,
    index: Number(params.get("battle")) || 0,
    view: params.get("view"),
    quality: params.get("q"),
  });
  window.battle3d = viewer; // used by automated checks to jump to exact moments
  await viewer.ready;
  if (params.has("t")) viewer.seek(Number(params.get("t")) || 0);
  if (params.has("paused")) viewer.setPlaying(false);
}

boot();
