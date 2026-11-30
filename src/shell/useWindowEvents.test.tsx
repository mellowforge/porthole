import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../api/tauri", () => ({
  endTransaction: vi.fn(async () => "idle"),
  closeQuerySession: vi.fn(async () => undefined),
  updateWindowIdle: vi.fn(async () => true),
  updateReply: vi.fn(async () => true),
  saveUpdateTabs: vi.fn(async () => "committed"),
  saveTabState: vi.fn(async () => undefined),
  quitContinue: vi.fn(async () => undefined),
  reportQuitPrompt: vi.fn(async () => undefined),
  quitCancel: vi.fn(async () => undefined),
}));
const globalHandlers: Record<string, (e: { payload: unknown }) => void> = {};
const webviewHandlers: Record<string, () => void> = {};
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (n: string, h: (e: { payload: unknown }) => void) => {
    globalHandlers[n] = h;
    return () => {};
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    listen: vi.fn(async (n: string, h: () => void) => {
      webviewHandlers[n] = h;
      return () => {};
    }),
  }),
}));
const closeHandlers: Array<(e: { preventDefault: () => void }) => void> = [];
const destroy = vi.fn();
const setTitle = vi.fn();
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onCloseRequested: vi.fn(async (h: (e: { preventDefault: () => void }) => void) => {
      closeHandlers.push(h);
      return () => {};
    }),
    destroy,
    setTitle,
  }),
}));

import * as api from "../api/tauri";
import { type QueryTab, useApp } from "../state/store";
import { LeaveGuard } from "./LeaveGuard";
import { useWindowEvents } from "./useWindowEvents";

function Harness() {
  const { cancelUpdate } = useWindowEvents();
  return <><button onClick={cancelUpdate}>Stop update</button><LeaveGuard /></>;
}
const qtab = (txStatus: QueryTab["txStatus"]): QueryTab => ({
  kind: "query", id: "q1", title: "Query 1", sql: "", savedQueryId: null, savedSql: null, params: {}, schema: null, database: null,
  run: { status: "idle", results: [], selected: 0, startedAt: null, sqlAtRun: null, pending: null, error: null, statementCount: null },
  txStatus, note: null,
});
const conn = { id: "c1", name: "Local Postgres", kind: "postgres", transport: "network", host: "localhost", port: 5432, user: "u", database: "app_dev" };
const info = { profile: conn as never, serverVersion: "17", schemas: ["public"], schema: "public" };

beforeEach(() => {
  vi.clearAllMocks();
  for (const k of Object.keys(globalHandlers)) delete globalHandlers[k];
  for (const k of Object.keys(webviewHandlers)) delete webviewHandlers[k];
  closeHandlers.length = 0;
  destroy.mockResolvedValue(undefined);
  setTitle.mockResolvedValue(undefined);
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
  useApp.setState({ screen: "connections", active: null, tabs: [], activeTabId: null, leave: null, leaveError: null, updateAttempt: null });
});

const ready = async () => {
  render(<Harness />);
  await waitFor(() => expect(webviewHandlers["quit-requested"]).toBeDefined());
  await waitFor(() => expect(globalHandlers["saved-queries-changed"]).toBeDefined());
  await waitFor(() => expect(closeHandlers).toHaveLength(1));
};
const withOpenTx = () => useApp.setState({ screen: "workspace", tabs: [qtab("open")], activeTabId: "q1" });

describe("quit-requested", () => {
  it("quit asks, then continues", async () => {
    withOpenTx();
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    expect(useApp.getState().leave?.reason).toBe("quit");
    expect(api.quitContinue).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Roll back" }));
    await waitFor(() => expect(api.quitContinue).toHaveBeenCalledTimes(1));
    expect(api.quitCancel).not.toHaveBeenCalled();
    expect(vi.mocked(api.saveTabState).mock.invocationCallOrder[0]).toBeLessThan(vi.mocked(api.quitContinue).mock.invocationCallOrder[0]);
  });

  it("retains a promoted window’s unsaved draft on Quit and window close", async () => {
    useApp.setState({ screen: "workspace", active: info, tabs: [{ ...qtab("idle"), sql: "promoted draft" }] });
    vi.mocked(api.saveTabState).mockResolvedValueOnce("notOwner").mockResolvedValue("conflict");
    const { flushTabState } = await import("../state/persist");
    await ready();
    await act(async () => { await flushTabState(); });
    expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(true);
    await act(async () => webviewHandlers["quit-requested"]());
    expect(api.quitCancel).toHaveBeenCalled();
    expect(api.quitContinue).not.toHaveBeenCalled();
    await act(async () => closeHandlers[0]({ preventDefault: vi.fn() }));
    expect(destroy).not.toHaveBeenCalled();
    expect(useApp.getState().tabsNotice).toMatch(/save your drafts/i);
    vi.mocked(api.saveTabState).mockResolvedValue(undefined);
    act(() => useApp.setState({ tabs: [] }));
    await act(async () => closeHandlers[0]({ preventDefault: vi.fn() }));
    expect(destroy).toHaveBeenCalled();
  });

  it("quit cancel tells Rust", async () => {
    withOpenTx();
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(api.quitCancel).toHaveBeenCalledTimes(1);
    expect(api.quitContinue).not.toHaveBeenCalled();
  });

  it("quit replaced by window close cancels the quit, then the window is destroyed without continuing", async () => {
    withOpenTx();
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    act(() => closeHandlers[0]({ preventDefault: vi.fn() }));
    expect(api.quitCancel).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole("button", { name: "Roll back" }));
    await waitFor(() => expect(destroy).toHaveBeenCalledTimes(1));
    expect(api.quitContinue).not.toHaveBeenCalled();
  });

  it("a second quit-requested while the quit prompt is up changes nothing", async () => {
    withOpenTx();
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    const first = useApp.getState().leave;
    act(() => webviewHandlers["quit-requested"]());
    expect(useApp.getState().leave).toBe(first);
    expect(api.quitCancel).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Roll back" }));
    await waitFor(() => expect(api.quitContinue).toHaveBeenCalledTimes(1));
  });

  it("a second quit-requested after a failed quit_continue asks again", async () => {
    vi.mocked(api.quitContinue).mockRejectedValueOnce(new Error("ipc down"));
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    await waitFor(() => expect(api.quitContinue).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(error).toHaveBeenCalled());
    act(() => webviewHandlers["quit-requested"]());
    await waitFor(() => expect(api.quitContinue).toHaveBeenCalledTimes(2));
    error.mockRestore();
  });

  it("a second quit-requested after another prompt was answered starts the quit prompt again", async () => {
    withOpenTx();
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(useApp.getState().leave).toBeNull();
    act(() => webviewHandlers["quit-requested"]());
    expect(useApp.getState().leave?.reason).toBe("quit");
  });

  it("quit off the workspace continues at once", async () => {
    await ready();
    act(() => webviewHandlers["quit-requested"]());
    await waitFor(() => expect(api.quitContinue).toHaveBeenCalledTimes(1));
  });
});

describe("open-window-failed", () => {
  it("shows the menu's New Window failure as the workspace notice", async () => {
    await ready();
    const handler = webviewHandlers["open-window-failed"] as unknown as (e: { payload: string }) => void;
    act(() => handler({ payload: "the window system said no" }));
    expect(useApp.getState().notice).toBe("Couldn't open a new window: the window system said no");
  });
});

describe("cross-window refresh", () => {
  it("connections-changed reloads connections", async () => {
    const loadConnections = vi.fn(async () => {});
    useApp.setState({ loadConnections });
    await ready();
    act(() => globalHandlers["connections-changed"]({ payload: null }));
    expect(loadConnections).toHaveBeenCalledTimes(1);
  });

  it("saved-queries-changed for another connection is ignored; for this one it reloads", async () => {
    const loadSavedQueries = vi.fn(async () => {});
    useApp.setState({ loadSavedQueries, active: info });
    await ready();
    act(() => globalHandlers["saved-queries-changed"]({ payload: { connectionId: "other" } }));
    expect(loadSavedQueries).not.toHaveBeenCalled();
    act(() => globalHandlers["saved-queries-changed"]({ payload: { connectionId: "c1" } }));
    expect(loadSavedQueries).toHaveBeenCalledTimes(1);
  });
});

describe("window title", () => {
  it("follows the connection", async () => {
    await ready();
    expect(setTitle).not.toHaveBeenCalled();
    act(() => useApp.setState({ active: info }));
    expect(setTitle).toHaveBeenLastCalledWith("Local Postgres · app_dev");
    act(() => useApp.setState({ tabs: [], activeTabId: null }));
    expect(setTitle).toHaveBeenCalledTimes(1);
    act(() => useApp.setState({ active: null, screen: "connections" }));
    expect(setTitle).toHaveBeenLastCalledWith("Porthole");
  });
});

describe("window title on a SQLite connection", () => {
  it("is {connection} · {file name}", async () => {
    await ready();
    const profile = { id: "s1", name: "Local SQLite", kind: "sqlite", transport: "file", filePath: "/Users/me/data/app.sqlite" };
    act(() => useApp.setState({ active: { profile: profile as never, serverVersion: "SQLite 3.50.4", schemas: ["main"], schema: "main" } }));
    expect(setTitle).toHaveBeenLastCalledWith("Local SQLite · app.sqlite");
  });
});

describe("quit prompt report", () => {
  it("tells Rust whether quitting would ask, only when it changes", async () => {
    await ready();
    // Connections screen: nothing to ask.
    await waitFor(() => expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(false));
    const calls = vi.mocked(api.reportQuitPrompt).mock.calls.length;
    act(() => withOpenTx());
    await waitFor(() => expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(true));
    act(() => useApp.setState({ tabs: [qtab("idle")] }));
    await waitFor(() => expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(false));
    // An unrelated change sends nothing.
    const before = vi.mocked(api.reportQuitPrompt).mock.calls.length;
    act(() => useApp.setState({ activeTabId: "q1" }));
    expect(vi.mocked(api.reportQuitPrompt).mock.calls.length).toBe(before);
    expect(before).toBeGreaterThan(calls);
  });

  it("sends the value again after a failed report", async () => {
    await ready();
    await waitFor(() => expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(false));
    vi.mocked(api.reportQuitPrompt).mockRejectedValueOnce(new Error("ipc"));
    act(() => withOpenTx());
    await waitFor(() => expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(true));
    const failed = vi.mocked(api.reportQuitPrompt).mock.calls.length;
    // An unrelated change resends the value Rust may not have.
    await act(async () => useApp.setState({ activeTabId: "q1" }));
    expect(vi.mocked(api.reportQuitPrompt).mock.calls.length).toBe(failed + 1);
    expect(api.reportQuitPrompt).toHaveBeenLastCalledWith(true);
  });
});

describe("verified update approval", () => {
  const event = (attempt: number, action: "begin" | "prepare" | "end") =>
    act(() => (webviewHandlers["update-restart"] as unknown as (e: { payload: unknown }) => void)({ payload: { attempt, action } }));

  it("keeps the transaction interactive after failed rollback and thaws only for the matching attempt", async () => {
    withOpenTx();
    useApp.setState({ active: info });
    await ready();
    expect(webviewHandlers["update-restart"]).toBeDefined();
    event(4, "begin");
    await screen.findByRole("button", { name: "Roll back" });
    expect(api.updateReply).toHaveBeenCalledWith(4, { kind: "received" });
    vi.mocked(api.endTransaction).mockRejectedValueOnce(new Error("transaction still open"));
    await userEvent.click(screen.getByRole("button", { name: "Roll back" }));
    expect((await screen.findByRole("alert")).textContent).toContain("transaction still open");
    expect(api.updateReply).not.toHaveBeenCalledWith(4, { kind: "approved" });
    await userEvent.click(screen.getByRole("button", { name: "Roll back" }));
    await waitFor(() => expect(api.updateReply).toHaveBeenCalledWith(4, { kind: "approved" }));
    expect(api.saveUpdateTabs).toHaveBeenCalledTimes(1);
    event(3, "end");
    expect(useApp.getState().updateAttempt).toBe(4);
    event(4, "end");
    expect(useApp.getState().updateAttempt).toBeNull();
  });

  it("revokes a confirmed snapshot if a late callback changes a draft while another window is deciding", async () => {
    useApp.setState({ screen: "workspace", active: info, tabs: [qtab("idle")] });
    await ready();
    event(7, "begin");
    await waitFor(() => expect(api.updateReply).toHaveBeenCalledWith(7, { kind: "approved" }));
    act(() => useApp.getState().updateQueryTab("q1", { sql: "late edit" }));
    await waitFor(() => expect(api.updateReply).toHaveBeenCalledWith(7, { kind: "blocked", message: expect.stringMatching(/changed/i) }));
    event(7, "end");
  });

  it("latches a cancel before receipt and never confirms a later prepare", async () => {
    let received!: (value: boolean) => void;
    vi.mocked(api.updateReply).mockImplementationOnce(() => new Promise(resolve => { received = resolve; }));
    await ready();
    event(11, "begin");
    fireEvent.click(screen.getByText("Stop update"));
    expect(api.updateReply).toHaveBeenCalledWith(11, { kind: "cancelled" });
    await act(async () => received(true));
    event(11, "prepare");
    expect(api.updateReply).not.toHaveBeenCalledWith(11, { kind: "approved" });
    expect(api.updateReply).not.toHaveBeenCalledWith(11, { kind: "ready" });
    event(11, "end");
  });

  it.each(["idle", "save"] as const)("times out an unresponsive %s check and ignores its late completion", async (phase) => {
    useApp.setState({ screen: "workspace", active: info, tabs: [qtab("idle")] });
    let finish!: () => void;
    if (phase === "idle") vi.mocked(api.updateWindowIdle).mockImplementationOnce(() => new Promise(r => { finish = () => r(true); }));
    else vi.mocked(api.saveUpdateTabs).mockImplementationOnce(() => new Promise(r => { finish = () => r("committed"); }));
    await ready();
    vi.useFakeTimers();
    try {
      event(15, "begin");
      await act(async () => vi.advanceTimersByTimeAsync(0));
      expect(api.updateReply).not.toHaveBeenCalledWith(15, { kind: "approved" });
      await act(async () => vi.advanceTimersByTimeAsync(30_001));
      expect(api.updateReply).toHaveBeenCalledWith(15, { kind: "blocked", message: expect.any(String) });
    } finally {
      await act(async () => finish());
      event(15, "end");
      vi.useRealTimers();
    }
    expect(api.updateReply).not.toHaveBeenCalledWith(15, { kind: "approved" });
  });

  it("thaws after the receipt and end event are both lost", async () => {
    await ready();
    vi.useFakeTimers();
    vi.mocked(api.updateReply).mockImplementation(() => new Promise(() => {}));
    try {
      event(16, "begin");
      await act(async () => vi.advanceTimersByTimeAsync(56_000));
      expect(useApp.getState().updateAttempt).toBeNull();
      expect(api.updateReply).not.toHaveBeenCalledWith(16, { kind: "approved" });
    } finally {
      event(16, "end");
      vi.mocked(api.updateReply).mockResolvedValue(true);
      vi.useRealTimers();
    }
  });

  it("keeps a rejected cancellation latched while native work is busy and retries", async () => {
    vi.mocked(api.updateWindowIdle).mockResolvedValueOnce(false);
    await ready();
    vi.useFakeTimers();
    try {
      event(17, "begin");
      await act(async () => vi.advanceTimersByTimeAsync(0));
      vi.mocked(api.updateReply).mockRejectedValueOnce(new Error("lost cancellation"));
      fireEvent.click(screen.getByText("Stop update"));
      await act(async () => vi.advanceTimersByTimeAsync(1_100));
      expect(vi.mocked(api.updateReply).mock.calls.filter(([id, r]) => id === 17 && r.kind === "cancelled")).toHaveLength(2);
      expect(api.saveUpdateTabs).not.toHaveBeenCalled();
      expect(api.updateReply).not.toHaveBeenCalledWith(17, { kind: "approved" });
    } finally {
      event(17, "end");
      vi.useRealTimers();
    }
  });

  it("blocks on a failed strict write", async () => {
    useApp.setState({ screen: "workspace", active: info, tabs: [qtab("idle")] });
    vi.mocked(api.saveUpdateTabs).mockRejectedValueOnce(new Error("disk full"));
    await ready();
    event(20, "begin");
    await waitFor(() => expect(api.updateReply).toHaveBeenCalledWith(20, { kind: "blocked", message: "disk full" }));
    expect(api.updateReply).not.toHaveBeenCalledWith(20, { kind: "approved" });
    event(20, "end");
  });

  it("seals after the strict write and refuses a subsequent cancel", async () => {
    useApp.setState({ screen: "workspace", active: info, tabs: [qtab("idle")] });
    let saved!: () => void;
    vi.mocked(api.saveUpdateTabs).mockImplementationOnce(() => new Promise(r => { saved = () => r("committed"); }));
    await ready();
    event(22, "begin");
    await waitFor(() => expect(api.saveUpdateTabs).toHaveBeenCalled());
    expect(api.updateReply).not.toHaveBeenCalledWith(22, { kind: "approved" });
    await act(async () => saved());
    expect(api.updateReply).toHaveBeenCalledWith(22, { kind: "approved" });
    event(22, "prepare");
    expect(api.updateReply).toHaveBeenCalledWith(22, { kind: "ready" });
    fireEvent.click(screen.getByText("Stop update"));
    expect(api.updateReply).not.toHaveBeenCalledWith(22, { kind: "cancelled" });
    event(22, "end");
  });

  it("waits for a running query before saving and approving", async () => {
    const tab = qtab("idle");
    tab.run.status = "running";
    useApp.setState({ screen: "workspace", active: info, tabs: [tab] });
    await ready();
    expect(webviewHandlers["update-restart"]).toBeDefined();
    event(9, "begin");
    await waitFor(() => expect(api.updateReply).toHaveBeenCalledWith(9, { kind: "received" }));
    expect(api.saveUpdateTabs).not.toHaveBeenCalled();
    act(() => useApp.setState({ tabs: [qtab("idle")] }));
    await waitFor(() => expect(api.updateReply).toHaveBeenCalledWith(9, { kind: "approved" }));
    event(9, "end");
  });
});
