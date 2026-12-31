import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { queryClient } from "../lib/queryClient";
import { fakeView } from "./testing/fakeView";
import { renderShell } from "./testing/renderShell";

/* 在完整外壳中使用真实的接口工作台，检查弹窗只属于接口工作台、草稿不因切换丢失、宿主弹层优先。 */

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock, isTauri: () => true }));
vi.mock("./db", () => ({
  DbView: fakeView({ handle: () => ({ toggleSidebar: () => undefined }), children: "数据库内容" }),
}));

const common = { sort_order: 0, created_at: 0, updated_at: 0 };
const project = { ...common, id: 1, name: "订单项目", global_config: "{}" };

const responses: Record<string, unknown> = {
  api_count_endpoints: 1,
  api_list_projects: [project],
  api_get_project: project,
  api_list_modules: { 1: [{ ...common, id: 1, project_id: 1, name: "订单模块" }] },
  api_list_endpoints: {
    1: [{
      ...common, id: 1, module_id: 1, name: "查询订单", protocol: "http", method: "GET",
      url: "https://example.test/orders", headers: "{}", params: null, body: null,
    }],
  },
  api_get_history: [],
  api_get_favorites: [],
};

beforeEach(() => {
  queryClient.clear();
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
const press = (key: string, options = {}) =>
  fireEvent.keyDown(document.activeElement ?? document.body, { key, ...options });

async function openApi() {
  const { shell } = await renderShell({ params: "" });
  select("api");
  await within(pane("api")).findByText("订单项目");
  return shell;
}

async function openRename() {
  fireEvent.click(within(pane("api")).getByRole("button", { name: "重命名项目" }));
  const dialog = await screen.findByRole("dialog", { name: "重命名项目" });
  const input = within(dialog).getByPlaceholderText("项目名称");
  expect(input).toHaveFocus();
  fireEvent.change(input, { target: { value: "尚未保存" } });
  return dialog;
}

it("弹窗只属于接口工作台：切换后草稿保留，其他工作台的 Escape 不会关闭它", async () => {
  await openApi();
  const dialog = await openRename();
  expect(pane("api")).toContainElement(dialog);

  select("db");
  expect(pane("api")).not.toHaveClass("is-on");
  expect(fireEvent.keyDown(document.body, { key: "Escape" })).toBe(true);
  select("api");

  expect(screen.getByRole("dialog", { name: "重命名项目" })).toBe(dialog);
  expect(within(dialog).getByPlaceholderText("项目名称")).toHaveValue("尚未保存");
  press("Escape", { keyCode: 229 });
  expect(dialog).toBeInTheDocument();
  press("Escape");
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  expect(commands()).not.toContain("api_update_project");
});

it("命令面板叠在弹窗上时，Escape 先关闭命令面板，再关闭弹窗", async () => {
  const shell = await openApi();
  const dialog = await openRename();
  act(() => shell.setSearch(""));

  press("Escape");
  expect(shell.store.getState().search).toBeNull();
  expect(dialog).toBeInTheDocument();
  press("Escape");
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
});

it("原生的宿主弹窗打开时，Escape 不关闭接口工作台的弹窗，也不能发送请求", async () => {
  await openApi();
  fireEvent.change(screen.getByRole("textbox", { name: "请求地址" }), { target: { value: "https://example.test" } });
  const dialog = await openRename();
  fireEvent.click(screen.getByRole("button", { name: "整体导入 / 导出" }));
  const backup = document.querySelector<HTMLDialogElement>("#backupDialog")!;
  expect(backup).toHaveAttribute("open");

  fireEvent.keyDown(backup, { key: "Escape" });
  expect(dialog).toBeInTheDocument();
  fireEvent.keyDown(backup, { key: "Enter", metaKey: true });
  expect(commands()).not.toContain("http_request");

  act(() => backup.close());
  press("Escape");
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  await act(async () => { fireEvent.keyDown(document.body, { key: "Enter", metaKey: true }); });
  await waitFor(() => expect(commands()).toContain("http_request"));
});

it("弹窗打开时数字键不切换工作台，关闭后恢复", async () => {
  const shell = await openApi();
  const dialog = await openRename();
  fireEvent.keyDown(dialog, { key: "1" });
  expect(shell.store.getState().current.id).toBe("api");
  press("Escape");
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  fireEvent.keyDown(document.body, { key: "1" });
  expect(shell.store.getState().current.id).not.toBe("api");
});

it("删除确认取消后不删除，切换工作台后仍待确认", async () => {
  await openApi();
  fireEvent.click(within(pane("api")).getByRole("button", { name: "删除项目" }));
  const dialog = await screen.findByRole("dialog", { name: "删除项目" });
  select("db");
  fireEvent.keyDown(document.body, { key: "Enter" });
  select("api");
  expect(screen.getByRole("dialog", { name: "删除项目" })).toBe(dialog);

  fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  expect(commands()).not.toContain("api_delete_project");
});

it("切换工作台后保留未发送的请求与所在标签页", async () => {
  await openApi();
  const api = within(pane("api"));
  const tabs = within(api.getByRole("tablist", { name: "请求内容" }));
  fireEvent.change(api.getByRole("textbox", { name: "请求地址" }), { target: { value: "https://example.test/draft" } });
  fireEvent.mouseDown(tabs.getByRole("tab", { name: "Headers" }));
  fireEvent.change(api.getAllByPlaceholderText("Header")[0]!, { target: { value: "X-Draft" } });

  select("db");
  select("api");

  expect(api.getByRole("textbox", { name: "请求地址" })).toHaveValue("https://example.test/draft");
  expect(tabs.getByRole("tab", { name: "Headers" })).toHaveAttribute("aria-selected", "true");
  expect(api.getAllByPlaceholderText("Header")[0]).toHaveValue("X-Draft");
});

it("没有可编辑的环境时给出提示，连续触发只显示一条", async () => {
  const shell = await openApi();
  const open = () => act(async () => shell.slot("api")!.run((handle) => handle.openEnvironment?.()));
  await open();
  await screen.findByText(/再编辑环境变量/);
  await open();
  expect(screen.getAllByText(/再编辑环境变量/)).toHaveLength(1);
});
