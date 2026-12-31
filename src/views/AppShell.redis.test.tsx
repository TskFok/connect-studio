import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { selectOption } from "../test/selectOption";
import { fakeView } from "./testing/fakeView";
import { renderShell } from "./testing/renderShell";

/* 在完整外壳中使用真实的 Redis 工作台，检查弹窗只属于 Redis，切换工作台不丢失未保存的内容。 */

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock, isTauri: () => true }));
vi.mock("./db", () => ({
  DbView: fakeView({ handle: () => ({ toggleSidebar: () => undefined }), children: "数据库内容" }),
}));

const profile = (id: string) => ({
  id, name: id, host: "10.0.0.10", port: 6379, username: null, database: 0, has_password: false, tls: false,
  verify_server_cert: true, ca_certificate_name: null, client_certificate_name: null,
  has_ca_certificate: false, has_client_certificate: false,
});

const responses: Record<string, unknown> = {
  list_connections: [profile("缓存甲"), profile("缓存乙")],
  list_connection_tags: {},
  list_bulk_tasks: [],
  list_connection_summaries: [],
  open_connection: { server_version: "8.0.0" },
  get_app_settings: { theme: "light", result_format: "json", scan_count: 100, continue_on_error: false },
  get_database_overview: [],
  scan_all_keys: [],
  get_module_capabilities: {
    modules: [], json_supported: false, json_version: null, search_supported: false, search_version: null,
    array_supported: false, vector_set_supported: false,
  },
};

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (command: string) => responses[command] ?? null);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const commands = () => invokeMock.mock.calls.map(([command]) => command as string);
const pane = (id: string) => document.querySelector<HTMLElement>(`.view[data-ws="${id}"]`)!;
const select = (id: string) => fireEvent.click(document.querySelector(`#wsNav [data-ws="${id}"]`)!);
const escape = () => fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });

async function openRedis() {
  const { shell } = await renderShell({ params: "" });
  select("redis");
  await within(pane("redis")).findAllByText("缓存甲");
  return shell;
}

async function openAddKey() {
  const redis = within(pane("redis"));
  fireEvent.click(redis.getAllByRole("button", { name: "连接" })[0]!);
  // 首次扫描会重置浏览器页，按钮在扫描结束后才可用。
  await waitFor(() => expect(commands()).toContain("scan_all_keys"));
  await waitFor(() => expect(redis.getByRole("button", { name: "新增键" })).toBeEnabled());
  fireEvent.click(redis.getByRole("button", { name: "新增键" }));
  const dialog = await screen.findByRole("dialog", { name: "新增键" });
  fireEvent.change(within(dialog).getByLabelText("键名"), { target: { value: "尚未创建" } });
  return dialog;
}

it("新增键弹窗只属于 Redis：切换工作台后草稿保留，其他工作台的 Escape 不会关闭它", async () => {
  await openRedis();
  const dialog = await openAddKey();
  expect(pane("redis")).toContainElement(dialog);

  select("db");
  expect(pane("redis")).not.toHaveClass("is-on");
  expect(fireEvent.keyDown(document.body, { key: "Escape" })).toBe(true);
  select("redis");

  expect(screen.getByRole("dialog", { name: "新增键" })).toBe(dialog);
  expect(within(dialog).getByLabelText("键名")).toHaveValue("尚未创建");
  escape();
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
});

it("命令面板叠在弹窗上时，Escape 先关闭命令面板，再关闭弹窗", async () => {
  const shell = await openRedis();
  const dialog = await openAddKey();
  act(() => shell.setSearch(""));

  escape();
  expect(shell.store.getState().search).toBeNull();
  expect(dialog).toBeInTheDocument();
  escape();
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
});

it("切换工作台后保留未保存的连接表单，包括下拉与复选框", async () => {
  await openRedis();
  fireEvent.click(within(pane("redis")).getByRole("button", { name: "新增连接" }));
  fireEvent.change(screen.getByLabelText("连接名称"), { target: { value: "未保存" } });
  await selectOption("连接拓扑", "Cluster");
  fireEvent.click(screen.getByLabelText(/启用 TLS/));

  select("db");
  select("redis");

  expect(screen.getByLabelText("连接名称")).toHaveValue("未保存");
  expect(screen.getByRole("combobox", { name: "连接拓扑" })).toHaveTextContent("Cluster");
  expect(screen.getByLabelText(/启用 TLS/)).toBeChecked();
});

it("待确认的删除在切换工作台后保留，打开其他连接则视为取消", async () => {
  const shell = await openRedis();
  fireEvent.click(within(pane("redis")).getByRole("button", { name: "删除 缓存甲" }));
  const dialog = await screen.findByRole("dialog");
  expect(pane("redis")).toContainElement(dialog);

  select("db");
  select("redis");
  expect(screen.getByRole("dialog")).toBe(dialog);

  await act(async () => shell.slot("redis")!.run((handle) => handle.openConnection?.("缓存乙")));
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  expect(commands()).not.toContain("delete_connection");
});
