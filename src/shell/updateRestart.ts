import * as api from "../api/tauri";
import { flushUpdateTabs } from "../state/persist";
import { errorMessage, leaveTabIds, useApp, workspaceBusy } from "../state/store";

export interface RestartEvent { attempt: number; action: "begin" | "prepare" | "end" }

const WORK_TIMEOUT = 30_000;
const delay = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));

async function within<T>(operation: Promise<T>, ms: number, message: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([operation, new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(message)), ms);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

/** One listener handles both directions so an early cancellation cannot miss the thaw. */
export function restartListener() {
  let latest = 0;
  let approved = false;
  let stopWatching: (() => void) | undefined;
  let thaw: ReturnType<typeof setTimeout> | undefined;
  let heartbeat: ReturnType<typeof setInterval> | undefined;
  const current = (id: number) => useApp.getState().updateAttempt === id;
  const waiting = (id: number) => current(id) && useApp.getState().updateStage === "waiting";
  const release = (id: number) => {
    if (!current(id)) return;
    clearInterval(heartbeat);
    clearTimeout(thaw);
    stopWatching?.();
    stopWatching = undefined;
    approved = false;
    const { leave } = useApp.getState();
    useApp.setState({ updateAttempt: null, updateStage: "waiting", ...(leave?.reason === "update" && { leave: null, leaveError: null }) });
  };
  const reply = async (id: number, answer: api.RestartReply) => {
    const relevant = () => current(id) &&
      ((answer.kind !== "received" && answer.kind !== "approved") || waiting(id)) &&
      (answer.kind !== "heartbeat" || useApp.getState().updateStage !== "stopping") &&
      (answer.kind !== "ready" || useApp.getState().updateStage === "installing");
    while (relevant()) {
      try {
        if (await within(api.updateReply(id, answer), 2_000, "No restart acknowledgement.")) return true;
        if (relevant()) release(id);
        return false;
      } catch {
        if (answer.kind === "heartbeat") break;
        // Retry the same attempt and caller. Native deadlines cover delivery and liveness.
        await delay(1_000);
      }
    }
    return false;
  };
  const stop = (id: number, message?: string) => {
    if (!current(id) || useApp.getState().updateStage === "stopping") return;
    // Stop heartbeats too: a lost blocking reply must ultimately abort the native attempt.
    clearInterval(heartbeat);
    const sealed = useApp.getState().updateStage === "installing";
    useApp.setState({ updateStage: "stopping" });
    // Without this window’s final Ready, native cannot install, even if its end event is lost.
    clearTimeout(thaw);
    if (!sealed) thaw = setTimeout(() => release(id), 45_000);
    const answer: api.RestartReply = message ? { kind: "blocked", message } : { kind: "cancelled" };
    void (async () => {
      while (current(id) && await reply(id, answer)) {
        if (!sealed) return release(id);
        // A sealed window can invalidate just as native starts installing. Keep it frozen
        // until native reports the attempt ended, even when the end event was lost.
        await delay(1_000);
      }
    })();
  };
  const cancel = () => { if (waiting(latest)) stop(latest); };

  const approve = async (id: number) => {
    if (!waiting(id)) return;
    const atRest = useApp.getState();
    stopWatching = useApp.subscribe((s) => {
      if (!current(id) || s.updateStage === "stopping") return;
      if (s.connectionFormDirty === atRest.connectionFormDirty && s.screen === atRest.screen && s.active?.profile.id === atRest.active?.profile.id &&
          s.tabs === atRest.tabs && s.activeTabId === atRest.activeTabId && s.tabsSaveBlocked === atRest.tabsSaveBlocked) return;
      stop(id, "The workspace changed while saving. Check for updates again.");
    });
    try {
      await flushUpdateTabs(id, () => waiting(id));
      if (waiting(id)) {
        approved = true;
        await reply(id, { kind: "approved" });
      }
    } catch (error) {
      stop(id, errorMessage(error));
    }
  };
  const begin = async (id: number) => {
    if (document.querySelector(".gdg-clip-region")) {
      // Keep focus in Glide’s cell editor. Moving it into an inert subtree could discard its input.
      void api.updateReply(id, { kind: "blocked", message: "Finish editing the current cell, then check for updates again." }).catch(() => {});
      return;
    }
    useApp.setState({ updateAttempt: id, updateStage: "waiting" });
    // Until we send Ready, an unresponsive native coordinator can safely be abandoned locally.
    const watch = (ms: number) => {
      clearTimeout(thaw);
      thaw = setTimeout(() => {
        if (!waiting(id)) return;
        stop(id, "Lost contact with the restart coordinator. Check again.");
        release(id);
      }, ms);
    };
    watch(10_000);
    if (!(await reply(id, { kind: "received" })) || !waiting(id)) return;
    watch(45_000);
    heartbeat = setInterval(() => {
      void reply(id, { kind: "heartbeat" }).then(ok => { if (ok && waiting(id)) watch(45_000); });
    }, 2_000);
    if (useApp.getState().leave) {
      stop(id, "Finish the current prompt, then check for updates again.");
      return;
    }
    // The deadline covers outstanding work, including an unresponsive idle IPC, and ends before the leave sheet.
    const deadline = performance.now() + WORK_TIMEOUT;
    const busyMessage = "Finish or cancel the active query, export or connection operation, then check again.";
    try {
      while (waiting(id)) {
        const remaining = deadline - performance.now();
        if (remaining <= 0) throw new Error(busyMessage);
        const busy = workspaceBusy() || useApp.getState().tabs.some((t) => t.kind === "query" && t.run.status === "running");
        if (!busy && await within(api.updateWindowIdle(id), remaining, busyMessage)) break;
        await delay(Math.min(200, remaining));
      }
    } catch (error) {
      stop(id, errorMessage(error));
      return;
    }
    if (!waiting(id)) return;
    const { screen, tabs, requestLeave, connectionFormDirty } = useApp.getState();
    if (screen === "workspace") {
      requestLeave("update", leaveTabIds(tabs), () => void approve(id), () => { if (waiting(id)) stop(id); });
    } else if (connectionFormDirty) {
      stop(id, "Finish the connection form or dismiss its SSH prompt, then check for updates again.");
    } else {
      await approve(id);
    }
  };
  return {
    cancel,
    handle({ attempt, action }: RestartEvent) {
      if (!Number.isSafeInteger(attempt) || attempt < latest) return;
      if (action === "end") {
        release(latest);
        latest = attempt;
      } else if (action === "prepare" && approved && current(attempt) && useApp.getState().updateStage !== "stopping") {
        // Seal the local Cancel decision before acknowledging. Repeated events/replies are harmless.
        useApp.setState({ updateStage: "installing" });
        void reply(attempt, { kind: "ready" });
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
