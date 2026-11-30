import { useEffect, useLayoutEffect, useRef } from "react";
import { homeDir } from "@tauri-apps/api/path";
import { updateReply } from "./api/tauri";
import { Button } from "./components/Button";
import { ConnectionsScreen } from "./connections/ConnectionsScreen";
import { setHomeDir } from "./connections/profile";
import { CommandPaletteHost } from "./palette/CommandPalette";
import { useWindowEvents } from "./shell/useWindowEvents";
import { LeaveGuard } from "./shell/LeaveGuard";
import { Workspace } from "./shell/Workspace";
import { startTabPersistence } from "./state/persist";
import { useApp } from "./state/store";

function App() {
  const screen = useApp((s) => s.screen);
  const loadConnections = useApp((s) => s.loadConnections);

  const attempt = useApp((s) => s.updateAttempt);
  const installing = useApp((s) => s.updateInstalling);
  const leave = useApp((s) => s.leave);
  const content = useRef<HTMLElement>(null);
  const download = useWindowEvents();
  useLayoutEffect(() => {
    if (content.current) content.current.inert = attempt !== null;
    const portal = document.getElementById("portal");
    if (portal) portal.inert = attempt !== null;
    if (attempt === null) return;
    // Native keyboard shortcuts and document/window listeners can fire even when
    // focus is outside an inert element. Keep normal button navigation in the sheet.
    const intercept = (event: KeyboardEvent) => {
      event.stopImmediatePropagation();
      if (event.key === "Escape") {
        const cancel = document.querySelector<HTMLButtonElement>(".leave-actions button");
        cancel?.click();
      }
      if (event.metaKey || event.ctrlKey || event.altKey ||
          !["Tab", "Enter", " "].includes(event.key)) event.preventDefault();
    };
    window.addEventListener("keydown", intercept, true);
    return () => window.removeEventListener("keydown", intercept, true);
  }, [attempt]);

  useEffect(() => startTabPersistence(), []);

  // For showing file paths with `~`. Not available in a plain browser (`?mock`) or in tests.
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    homeDir().then(setHomeDir).catch(() => {});
  }, []);

  useEffect(() => {
    loadConnections().catch(() => {});
  }, [loadConnections]);

  return (
    <>
      <main ref={content}>
        {screen === "connections" ? <ConnectionsScreen /> : <Workspace />}
        <CommandPaletteHost />
      </main>
      {download && <div className="update-download" role="status">{download}</div>}
      {screen === "workspace" && <LeaveGuard />}
      {attempt !== null && !leave && (
        <div className="leave-scrim">
          <div className="leave-sheet" role="dialog" aria-label="Update restart">
            <p role="status">{installing ? "Installing the update…" : "Waiting for Porthole windows and active work before restarting…"}</p>
            <div className="leave-actions">
              <Button variant="secondary" disabled={installing} label="Cancel update" onClick={() => void updateReply(attempt, { kind: "cancelled" }).catch(() => {})} />
            </div>
          </div>
        </div>
      )}
    </>
  );
}

export default App;
