import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import type { ColumnInfo, ConnectedInfo, ForeignKeyInfo, TablePage, TableStructure } from "../api/types";
import type { DataGridProps } from "./DataGrid";
import { Tabs } from "../shell/Tabs";
import { type TableTab, useApp } from "../state/store";
import { emptyPending } from "./pending";
import * as api from "../api/tauri";
import { TableView } from "./TableView";
import { mockInvoke } from "../api/devMock";

vi.mock("../api/tauri", () => ({ fetchPage: vi.fn(), tableStructure: vi.fn(), cancelPage: vi.fn() }));
const focusGrid = vi.fn();
let grid: DataGridProps;
vi.mock("./DataGrid", () => ({
  DataGrid: (p: DataGridProps) => {
    if (p.columns[1]?.name === "customer_id") grid = p;
    return <div data-testid="grid">{p.rows.map((r) => r.join("|")).join(",")}</div>;
  },
}));
const int = (name: string): ColumnInfo => ({
  name, dataType: "int4", fullType: "integer", castType: "integer", nullable: true, default: null,
  isPrimaryKey: name === "id", readOnly: false,
});
const target = { schema: "sales", name: "customers" };
const fk: ForeignKeyInfo = { name: "buyer_fk", columns: ["customer_id"], refTable: target, refColumns: ["id"] };
const page: TablePage = {
  columns: [int("id"), int("customer_id")], rows: [["101", "42"], ["102", null]], primaryKey: ["id"],
  foreignKeys: [fk], editing: { kind: "allowed" }, total: { kind: "exact", value: 2 }, matches: null, elapsedMs: 2,
};
const structure: TableStructure = { columns: [int("id")], foreignKeys: [], indexes: [], primaryKey: ["id"], relation: "table", editing: { kind: "allowed" } };
const source: TableTab = { kind: "table", id: "public.orders", table: { schema: "public", name: "orders" },
  view: { mode: "data", filter: null, sort: null }, pending: emptyPending };
const open = "Open referenced row";
function Live() {
  const tabs = useApp((s) => s.tabs);
  const active = useApp((s) => s.activeTabId);
  return <><Tabs />{tabs.map((t) => t.kind === "table" && <div key={t.id} hidden={active !== t.id}><TableView tab={t} /></div>)}</>;
}
const select = (row = 0, col = 1) => act(() => grid.onSelectedCell?.({ row, col }));
const menu = () => act(() => { grid.onCellMenu?.(0, 1, { x: 10, y: 20 }, focusGrid); });
const fetch = vi.mocked(api.fetchPage);
const catalog = vi.mocked(api.tableStructure);
const activeProfile = () => ({ profile: { id: "p", kind: "postgres", readOnly: false } } as ConnectedInfo);
beforeEach(() => {
  vi.resetAllMocks();
  useApp.setState({ ...useApp.getInitialState(), screen: "workspace", active: activeProfile(), tabs: [source], activeTabId: source.id }, true);
  fetch.mockResolvedValue(page);
  catalog.mockResolvedValue(structure);
});
async function start(rows = "101|42,102|") {
  render(<Live />);
  await screen.findByText(rows);
}
it("opens the verified qualified target with a filter on its first request, focuses it, and retries the same empty result", async () => {
  const child = { schema: "main", name: "orders" };
  const parent = { schema: "main", name: "customers" };
  const sourceTab = { ...source, id: "main.orders", table: child };
  useApp.setState({
    active: { ...activeProfile(), profile: { ...activeProfile().profile, kind: "sqlite" } },
    tabs: [sourceTab], activeTabId: sourceTab.id,
  });
  const parentColumn = { ...int("customer code"), dataType: "TEXT", fullType: "TEXT", castType: "text" };
  const exact = "`customer code` = 'O''Neil'";
  const targetColumns = [int("id"), parentColumn];
  catalog.mockResolvedValue({ ...structure, columns: targetColumns });
  fetch.mockResolvedValueOnce({
    ...page, columns: [int("id"), { ...parentColumn, name: "customer_id" }],
    foreignKeys: [{ ...fk, refTable: parent, refColumns: ["customer code"] }],
    cellTypes: ["it", "in"], rows: [["101", "O'Neil"], ["102", null]],
  }).mockRejectedValueOnce(new Error("offline")).mockResolvedValue({
    ...page, columns: targetColumns, rows: [], foreignKeys: [], matches: { kind: "exact", value: 0 },
  });
  await start("101|O'Neil,102|");
  act(() => grid.editable?.onEdit(0, 0, "111"));
  select();
  expect(catalog).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: open }));
  const ref = await screen.findByRole("tab", { name: /main.customers · `customer code` = 'O''Neil'/ });
  expect(document.activeElement).toBe(ref);
  expect(catalog).toHaveBeenCalledExactlyOnceWith(parent);
  expect(fetch.mock.calls.map(([r]) => [r.table, r.filter])).toEqual([[child, null], [parent, exact]]);
  expect((useApp.getState().tabs[0] as TableTab).pending.edits['[["101"],{"id":"i"}]'].values).toEqual({ id: "111" });
  expect((screen.getByRole("textbox", { name: "Filter" }) as HTMLInputElement).value).toBe(exact);
  fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
  await screen.findByText("0 rows · filtered from 2");
  expect(fetch.mock.calls[2][0]).toMatchObject({ table: parent, page: 0, filter: exact });
});
it("offers distinguishable read-only menu choices and restores focus only on Escape", async () => {
  useApp.setState({ active: { ...activeProfile(), profile: { ...activeProfile().profile, readOnly: true } } });
  const second = { ...fk, name: "payer_fk", refTable: { schema: "other", name: "customers" } };
  fetch.mockResolvedValueOnce({ ...page, foreignKeys: [fk, second] });
  await start();
  expect(grid.editable).toBeUndefined();
  menu();
  const choices = screen.getAllByRole("menuitem");
  expect(choices).toHaveLength(2);
  expect(choices[0].textContent).toContain("sales.customers");
  expect(choices[1].textContent).toContain("other.customers");
  fireEvent.keyDown(choices[0], { key: "Escape" });
  expect(focusGrid).toHaveBeenCalledTimes(1);
  menu();
  fireEvent.mouseDown(screen.getByRole("textbox"));
  expect(screen.queryByRole("menu")).toBeNull();
  expect(focusGrid).toHaveBeenCalledTimes(1);
  menu();
  fireEvent.click(screen.getByRole("menuitem", { name: /other.customers/ }));
  await waitFor(() => expect(fetch.mock.calls[1][0]).toMatchObject({ table: second.refTable, filter: "id = 42" }));
});
it("uses only a clean fetched cell, including its typed row identity", async () => {
  fetch.mockResolvedValueOnce({ ...page, cellTypes: ["ii", "in"] });
  await start();
  select();
  expect((screen.getByRole("button", { name: open }) as HTMLButtonElement).disabled).toBe(false);
  for (const [row, col] of [[1, 1], [2, 1], [0, 0]]) {
    select(row, col);
    expect(screen.queryByRole("button", { name: open })).toBeNull();
  }
  select();
  act(() => grid.editable!.onEdit(0, 1, "7"));
  expect(screen.queryByRole("button", { name: open })).toBeNull();
  act(() => useApp.getState().discardPending(source.id));
  expect((screen.getByRole("button", { name: open }) as HTMLButtonElement).disabled).toBe(false);
  act(() => grid.editable!.onDeleteRows([0]));
  expect(screen.queryByRole("button", { name: open })).toBeNull();
});
it.each(["reload", "session", "hidden", "return", "dirty", "update", "thaw", "structure"])("drops a catalog reply invalidated by %s", async (reason) => {
  let resolve!: (s: TableStructure) => void;
  catalog.mockReturnValueOnce(new Promise((r) => { resolve = r; }));
  await start();
  select();
  fireEvent.click(screen.getByRole("button", { name: open }));
  expect(catalog).toHaveBeenCalledTimes(1);
  act(() => {
    if (reason === "reload") grid.onHeaderClick!("id");
    if (reason === "session") useApp.setState({ active: activeProfile() });
    if (reason === "hidden") useApp.setState({ activeTabId: null });
    if (reason === "return") {
      useApp.setState({ activeTabId: null });
      useApp.setState({ activeTabId: source.id });
    }
    if (reason === "thaw") {
      useApp.setState({ updateAttempt: 2 });
      useApp.setState({ updateAttempt: null });
    }
    if (reason === "dirty") grid.editable!.onEdit(0, 1, "7");
    if (reason === "update") useApp.setState({ updateAttempt: 2 });
    if (reason === "structure") fireEvent.click(screen.getByRole("button", { name: "Structure" }));
  });
  await act(async () => resolve(structure));
  expect(useApp.getState().tabs).toHaveLength(1);
});
it("removes the previous page menu on reload", async () => {
  await start();
  menu();
  expect((screen.getByRole("menuitem", { name: open }) as HTMLButtonElement).disabled).toBe(false);
  act(() => grid.onHeaderClick!("id"));
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(catalog).not.toHaveBeenCalled();
});
it.each(["missing", "unsupported", "view", "error"])("keeps the source open and explains a %s target", async (reason) => {
  if (reason === "error") catalog.mockRejectedValueOnce(new Error("catalog offline"));
  else if (reason === "view") catalog.mockResolvedValueOnce({ ...structure, relation: "view" });
  else catalog.mockResolvedValueOnce({ ...structure, columns: reason === "missing" ? [] : [{ ...int("id"), castType: "numeric" }] });
  await start();
  select();
  fireEvent.click(screen.getByRole("button", { name: open }));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toMatch(reason === "error" ? /catalog offline/ : /column|exact|table/i);
  expect(alert.closest(".grid-area")).not.toBeNull();
  expect(useApp.getState().tabs).toHaveLength(1);
});
it("mock orders follow to exactly their customer among multiple customers", async () => {
  await mockInvoke("connect", { id: "m1" });
  const read = (name: string, filter: string | null = null) => mockInvoke("fetch_page", { req: {
    table: { schema: "public", name }, filter, page: 0, pageSize: 100,
  } }) as Promise<TablePage>;
  const orders = await read("orders");
  expect(orders.columns.map((c) => c.name)).toEqual(["id", "customer_id", "status"]);
  expect(orders.rows[0]).toEqual(["101", "42", "paid"]);
  expect(orders.foreignKeys?.[0].refTable).toEqual({ schema: "public", name: "customers" });
  expect((await read("customers")).rows.length).toBeGreaterThan(1);
  const customer = await read("customers", "id = 42");
  expect(customer.rows).toEqual([["42", "Ada", "active"]]);
  expect(customer.matches).toEqual({ kind: "exact", value: 1 });
  expect((await read("customers", "id = 404")).rows).toEqual([]);
});

it("keeps the displayed page's edit menu after an invalid filter while disabling stale navigation", async () => {
  await start();
  fetch.mockRejectedValueOnce({ kind: "filter", message: "Unknown column", position: 0 });
  const input = screen.getByRole("textbox", { name: "Filter" });
  fireEvent.change(input, { target: { value: "nope = 1" } });
  fireEvent.keyDown(input, { key: "Enter" });
  await screen.findByText("Unknown column");
  menu();
  expect(screen.queryByRole("menuitem", { name: open })).toBeNull();
  fireEvent.click(screen.getByRole("menuitem", { name: "Delete row" }));
  expect((useApp.getState().tabs[0] as TableTab).pending.deletes).toEqual({ '["101"]': ["101"] });
});

it("preserves both the source and an already open destination with its own filter and edits", async () => {
  const sibling: TableTab = { ...source, id: "sales.customers", table: target,
    view: { ...source.view, filter: "status = 'active'" } };
  useApp.setState({ tabs: [source, sibling] });
  useApp.getState().editCell(sibling.id, ["7"], "name", "Linda", "Lin");
  fetch.mockImplementation(async (r) => r.table.name === "orders" ? page :
    { ...page, columns: structure.columns, rows: [["42"]], foreignKeys: [] });
  await start();
  act(() => grid.editable!.onEdit(0, 0, "111"));
  const before = useApp.getState().tabs;
  menu();
  fireEvent.click(screen.getByRole("menuitem", { name: open }));
  await screen.findByRole("tab", { name: /sales.customers · id = 42/ });
  expect(useApp.getState().tabs.slice(0, 2)).toEqual(before);
  expect(fetch.mock.calls.map(([r]) => r.filter)).toEqual([null, "status = 'active'", "id = 42"]);
});

it.each(["saving", "hidden", "structure", "update"])("dismisses a menu permanently when %s interrupts it", async (reason) => {
  await start();
  menu();
  expect(screen.getByRole("menu")).toBeTruthy();
  const saving = (value: boolean) => useApp.setState((s) => ({ tabs: s.tabs.map((t) => ({ ...t, saving: value })) }));
  if (reason === "saving") act(() => saving(true));
  if (reason === "hidden") act(() => useApp.setState({ activeTabId: null }));
  if (reason === "update") act(() => useApp.setState({ updateAttempt: 1 }));
  if (reason === "structure") fireEvent.click(screen.getByRole("button", { name: "Structure" }));
  expect(screen.queryByRole("menu")).toBeNull();
  if (reason === "saving") act(() => saving(false));
  if (reason === "hidden") act(() => useApp.setState({ activeTabId: source.id }));
  if (reason === "update") act(() => useApp.setState({ updateAttempt: null }));
  if (reason === "structure") fireEvent.click(screen.getByRole("button", { name: "Data" }));
  expect(screen.queryByRole("menu")).toBeNull();
});

it("ignores a context menu requested during a save even after the save unlocks", async () => {
  await start();
  act(() => useApp.setState({ tabs: [{ ...source, saving: true }] }));
  menu();
  act(() => useApp.setState({ tabs: [source] }));
  expect(screen.queryByRole("menu")).toBeNull();
});


it("does not follow the first pair of a composite relationship", async () => {
  fetch.mockResolvedValueOnce({ ...page, foreignKeys: [{ ...fk, columns: ["customer_id", "id"], refColumns: ["id", "region"] }] });
  await start();
  select();
  expect(screen.queryByRole("button", { name: open })).toBeNull();
  menu();
  expect(screen.queryByRole("menuitem", { name: open })).toBeNull();
  expect(screen.getByRole("menuitem", { name: "Delete row" })).toBeTruthy();
  expect(catalog).not.toHaveBeenCalled();
});

it("discards a lookup after a dirty sort asks to leave and the user cancels", async () => {
  let finish!: (s: TableStructure) => void;
  catalog.mockReturnValueOnce(new Promise((r) => { finish = r; }));
  await start();
  act(() => grid.editable!.onEdit(0, 0, "111"));
  select();
  fireEvent.click(screen.getByRole("button", { name: open }));
  act(() => grid.onHeaderClick!("id"));
  expect(useApp.getState().leave?.stage).toBe("edits");
  await act(() => useApp.getState().resolveLeave("cancel"));
  await act(async () => finish(structure));
  expect(useApp.getState().tabs).toHaveLength(1);
  expect((useApp.getState().tabs[0] as TableTab).pending.edits['["101"]'].values).toEqual({ id: "111" });
});

it.each(["success", "error"])("honors the last target choice when the first replies with %s", async (outcome) => {
  const other = { schema: "other", name: "customers" };
  fetch.mockResolvedValueOnce({ ...page, foreignKeys: [fk, { ...fk, name: "payer_fk", refTable: other }] });
  let first!: () => void;
  let second!: (s: TableStructure) => void;
  catalog.mockReturnValueOnce(new Promise((resolve, reject) => {
    first = () => outcome === "success" ? resolve(structure) : reject(new Error("earlier failure"));
  })).mockReturnValueOnce(new Promise((r) => { second = r; }));
  await start();
  select();
  fireEvent.click(screen.getByRole("button", { name: /sales.customers/ }));
  fireEvent.click(screen.getByRole("button", { name: /other.customers/ }));
  await act(async () => first());
  expect(useApp.getState().tabs).toHaveLength(1);
  expect(screen.queryByRole("alert")).toBeNull();
  await act(async () => second({ ...structure, relation: "partitioned" }));
  expect(fetch.mock.lastCall?.[0]).toMatchObject({ table: other, filter: "id = 42" });
});
