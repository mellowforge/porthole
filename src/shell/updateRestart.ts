import * as api from "../api/tauri";
import { flushUpdateTabs } from "../state/persist";
import { errorMessage, leaveTabIds, useApp, workspaceBusy } from "../state/store";

export interface RestartEvent { attempt: number; action: "begin" | "install" | "end" }

/** One listener handles both directions so an early cancellation cannot miss the thaw. */
export function restartListener() {
  let latest = 0;
  let stopWatching: (() => void) | undefined;
  let heartbeat: ReturnType<typeof setInterval> | undefined;
  const current = (id: number) => useApp.getState().updateAttempt === id;
  const release = (id: number) => {
    if (!current(id)) return;
    clearInterval(heartbeat);
    stopWatching?.();
    stopWatching = undefined;
    const { leave } = useApp.getState();
    useApp.setState({ updateAttempt: null, updateInstalling: false, ...(leave?.reason === "update" && { leave: null, leaveError: null }) });
  };
  const reply = async (id: number, answer: api.RestartReply) => {
    while (current(id)) {
      try {
        if (await api.updateReply(id, answer)) return true;
        release(id); // The coordinator already ended this attempt.
        return false;
      } catch {
        if (answer.kind === "heartbeat") break;
        // Retry a lost response with the same attempt and caller. During an outage
        // the native receipt/liveness deadline aborts and releases the other windows.
        await new Promise((resolve) => setTimeout(resolve, 1000));
      }
    }
    return false;
  };
  const approve = async (id: number) => {
    if (!current(id)) return;
    const atRest = useApp.getState();
    // A late async callback that changes restorable state invalidates this approval,
    // including while a different window is showing its leave sheet.
    let changed = false;
    stopWatching = useApp.subscribe((s) => {
      if (changed || !current(id)) return;
      if (s.connectionFormDirty === atRest.connectionFormDirty && s.screen === atRest.screen && s.active?.profile.id === atRest.active?.profile.id &&
          s.tabs === atRest.tabs && s.activeTabId === atRest.activeTabId && s.tabsSaveBlocked === atRest.tabsSaveBlocked) return;
      changed = true;
      void reply(id, { kind: "blocked", message: "The workspace changed while saving. Check for updates again." });
    });
    try {
      await flushUpdateTabs();
    } catch (error) {
      await reply(id, { kind: "blocked", message: errorMessage(error) });
      return;
    }
    if (!changed) await reply(id, { kind: "approved" });
  };
  const begin = async (id: number) => {
    // Glide keeps the active cell editor outside the workspace, in its own portal.
    if (document.querySelector(".gdg-clip-region")) {
      // Keep focus in the editor. Moving it into an inert subtree could discard its input.
      try {
        if (await api.updateReply(id, { kind: "received" })) {
          await api.updateReply(id, { kind: "blocked", message: "Finish editing the current cell, then check for updates again." });
        }
      } catch { /* The native delivery deadline aborts this attempt. */ }
      return;
    }
    useApp.setState({ updateAttempt: id });
    heartbeat = setInterval(() => void reply(id, { kind: "heartbeat" }), 2_000);
    if (!(await reply(id, { kind: "received" })) || !current(id)) return;
    if (useApp.getState().leave) {
      await reply(id, { kind: "blocked", message: "Finish the current prompt, then check for updates again." });
      return;
    }
    // This deadline applies only to outstanding operations, never to the leave sheet.
    const deadline = Date.now() + 30_000;
    while (current(id)) {
      const busy = workspaceBusy() || useApp.getState().tabs.some((t) => t.kind === "query" && t.run.status === "running");
      try {
        if (!busy && await api.updateWindowIdle(id)) break;
      } catch {
        await reply(id, { kind: "blocked", message: "Could not confirm this window is idle. Check again." });
        return;
      }
      if (Date.now() >= deadline) {
        await reply(id, { kind: "blocked", message: "Finish or cancel the active query, export or connection operation, then check again." });
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    if (!current(id)) return;
    const { screen, tabs, requestLeave, connectionFormDirty } = useApp.getState();
    if (screen === "workspace") {
      requestLeave("update", leaveTabIds(tabs), () => void approve(id), () => void reply(id, { kind: "cancelled" }));
    } else if (connectionFormDirty) {
      await reply(id, { kind: "blocked", message: "Finish the connection form or dismiss its SSH prompt, then check for updates again." });
    } else {
      await approve(id);
    }
  };
  return {
    handle({ attempt, action }: RestartEvent) {
      if (!Number.isSafeInteger(attempt) || attempt < latest) return;
      if (action === "end") {
        latest = attempt;
        release(attempt);
      } else if (action === "install" && current(attempt)) {
        useApp.setState({ updateInstalling: true });
      } else if (action === "begin" && attempt > latest) {
        release(latest);
        latest = attempt;
        void begin(attempt);
      }
    },
    dispose() {
      if (current(latest)) void api.updateReply(latest, { kind: "cancelled" }).catch(() => {});
      release(latest);
    },
  };
}
