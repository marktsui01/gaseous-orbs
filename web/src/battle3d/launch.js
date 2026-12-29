// Opens the 3D battle viewer over the game. A modal dialog keeps the keyboard, focus and screen readers
// inside it, and leaves the game underneath exactly as it was. The viewer itself, with its 3D library, is
// only downloaded once someone opens it.

/**
 * Shows battle `index` of `battles`; `names` maps empire ids to names. onClose(index) is called once,
 * with the battle last watched, however the viewer goes away. onError(message) reports a failed download.
 * Returns { close }.
 */
export function openBattle3d({ battles, index, catalog, names, onClose, onError }) {
  const dialog = document.createElement("dialog");
  dialog.className = "battle3d-dialog";
  dialog.setAttribute("aria-label", "3D battle replay");
  const host = document.createElement("div");
  host.textContent = "Loading 3D view…";
  dialog.append(host);
  document.body.append(dialog);

  let watching = index;
  let viewer = null;
  let done = false;
  const close = () => {
    if (done) return;
    done = true;
    if (document.fullscreenElement === host) document.exitFullscreen();
    viewer?.close();
    dialog.close();
    dialog.remove();
    onClose?.(watching);
  };
  // Escape and the phone's Back button arrive as "cancel".
  dialog.addEventListener("cancel", (e) => {
    e.preventDefault();
    close();
  });
  dialog.addEventListener("close", close);
  // Keys pressed while the battle loads must not reach the game.
  dialog.addEventListener("keydown", (e) => e.stopPropagation());
  dialog.showModal();

  import("./viewer.js").then(({ mountBattleViewer }) => {
    if (done) return null;
    viewer = mountBattleViewer(host, {
      battles, catalog, index, names,
      quality: new URLSearchParams(location.search).get("q"), // ?q=low on the game's address, for slow devices
      onExit: close,
      onBattle: (i) => (watching = i),
    });
    return viewer.ready;
  }).catch((err) => {
    console.warn("3D battle viewer:", err);
    if (viewer) return; // it is up, and says what went wrong itself
    close();
    onError?.(`Couldn't open the 3D replay: ${err.message}`);
  });
  return { close };
}
