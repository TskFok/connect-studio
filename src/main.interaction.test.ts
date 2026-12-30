import { fireEvent, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterAll, beforeAll, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceId } from "./types";
import type { WorkspaceController, WorkspaceHost } from "./views/workspace";

/* 外壳控件的标签、键盘与焦点行为。 */

const mocks = vi.hoisted(() => ({
  hosts: {} as Record<string, unknown>,
  toggles: {} as Record<string, import("vitest").Mock<() => void>>,
  reload: undefined as undefined | (() => Promise<void>),
  /** 工作台挂载时在 document 上注册的监听。 */
  workspaceKeydown: vi.fn(),
}));

function workspace(id: WorkspaceId) {
  return (host: WorkspaceHost) => {
    mocks.hosts[id] = host;
    if (id === "db") document.addEventListener("keydown", mocks.workspaceKeydown);
    mocks.toggles[id] = vi.fn<() => void>();
    return {
      setActive: vi.fn(), setTheme: vi.fn(), destroy: vi.fn(), openConnection: vi.fn(),
      toggleSidebar: () => mocks.toggles[id](), reload: () => mocks.reload?.(),
    } satisfies WorkspaceController;
  };
}

vi.mock("./views/terminal", () => ({ initTerminalWorkspace: workspace("term") }));
vi.mock("./views/db", () => ({ initDbWorkspace: workspace("db") }));
vi.mock("./views/redis", () => ({ initRedisWorkspace: workspace("redis") }));
vi.mock("./views/es", () => ({ initEsWorkspace: workspace("es") }));
vi.mock("./views/api", () => ({ initApiWorkspace: workspace("api") }));
vi.mock("@tauri-apps/api/app", () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }));
vi.mock("./services/localPaths", () => ({
  pickSavePath: async () => "backup.json", pickOpenFile: async () => "/tmp/backup.json",
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));

const $ = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const host = (id: WorkspaceId) => mocks.hosts[id] as WorkspaceHost;
const current = () => $('#wsNav [aria-current="page"]').dataset.ws;
const select = (id: WorkspaceId) => fireEvent.click($(`#wsNav [data-ws="${id}"]`));
const paletteOpen = () => $("#palMask").classList.contains("is-on");
const type = (selector: string, value: string) => fireEvent.input($(selector), { target: { value } });
const texts = (selector: string) => Array.from(document.querySelectorAll(selector), (item) => item.textContent);

const COUNTS = {
  terminal_connections: 1, terminal_groups: 2, database_connections: 3, database_groups: 4,
  redis_profiles: 5, redis_tags: 6, es_connections: 7, es_ssh_profiles: 8, es_requests: 9,
  api_projects: 10, api_modules: 11, api_endpoints: 12, api_favorites: 13,
};
let replies: Record<string, () => unknown> = {};

beforeAll(async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  Object.assign(HTMLDialogElement.prototype, {
    showModal(this: HTMLDialogElement) { this.open = true; },
    close(this: HTMLDialogElement) { this.open = false; this.dispatchEvent(new Event("close")); },
  });
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command in replies) return replies[command]();
    if (command === "get_startup_failures") return [];
    throw new Error("没有数据");
  });
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  await import("./main");
  for (const button of document.querySelectorAll("#wsNav button")) fireEvent.click(button);
  await waitFor(() => expect(Object.keys(mocks.hosts)).toHaveLength(5));
});

beforeEach(() => {
  replies = {};
  mocks.reload = undefined;
  select("term");
  mocks.workspaceKeydown.mockClear();
  Object.values(mocks.toggles).forEach((toggle) => toggle.mockClear());
});

afterAll(() => {
  document.removeEventListener("keydown", mocks.workspaceKeydown);
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("顶栏的提示文字、可拖动区域与无障碍名称", () => {
  expect(Array.from(document.querySelectorAll("#wsNav button"), (button) => button.getAttribute("title"))).toEqual([
    "终端工作台 (1)", "数据库工作台 (2)", "Redis 工作台 (3)", "Elasticsearch 工作台 (4)", "接口工作台 (5)",
  ]);
  // Tauri 按属性值区分拖动范围：空值只响应元素自身，deep 包含子元素。
  expect(Array.from(document.querySelectorAll("[data-tauri-drag-region]"), (element) =>
    [element.className, element.getAttribute("data-tauri-drag-region")])).toEqual([
    ["app-titlebar", ""], ["tb-left", ""], ["tb-brand", "deep"], ["tb-center", ""], ["tb-right", ""],
  ]);
  expect(Array.from(document.querySelectorAll(".app-titlebar > div > button"), (button) =>
    [button.id, button.getAttribute("title"), button.getAttribute("aria-label")])).toEqual([
    ["sidebarToggleBtn", "切换侧边栏 (⌘B)", "切换侧边栏"],
    ["cmdBtn", "全局搜索 (⌘K)", "全局搜索"],
    ["envBtn", "当前环境：prod", null],
    ["introBtn", "功能介绍", "功能介绍"],
    ["backupBtn", "整体导入 / 导出", "整体导入 / 导出"],
    ["themeBtn", "切换为深色主题", "切换主题"],
  ]);
});

it("全局搜索按工作台分组，可按名称或说明过滤，内容按纯文本显示", async () => {
  const item = (workspace: "db" | "redis", name: string, hint: string) =>
    ({ group: workspace === "db" ? "数据库连接" : "Redis 连接", name, hint, workspace, connectionId: name });
  host("redis").onConnectionsChange([item("redis", "缓存", "10.0.0.9")]);
  host("db").onConnectionsChange([item("db", "<b>订单</b>", "MySQL"), item("db", "用户", "PostgreSQL")]);
  fireEvent.click($("#cmdBtn"));
  await waitFor(() => expect($("#palInput")).toHaveFocus());
  expect(texts("#palList > *")).toEqual(["数据库连接", "<b>订单</b>MySQL", "用户PostgreSQL", "Redis 连接", "缓存10.0.0.9"]);
  type("#palInput", " postgres ");
  expect(texts("#palList > *")).toEqual(["数据库连接", "用户PostgreSQL"]);
  // 打开期间数据变化时保留关键字。
  host("db").onConnectionsChange([item("db", "用户二", "PostgreSQL")]);
  await waitFor(() => expect(texts("#palList .pal-item")).toEqual(["用户二PostgreSQL"]));
  type("#palInput", "不存在");
  expect(texts("#palList > *")).toEqual(["没有匹配项"]);

  fireEvent.click($("#palInput"));
  expect(paletteOpen()).toBe(true);
  fireEvent.click($("#palMask"));
  expect(paletteOpen()).toBe(false);
  fireEvent.click($("#cmdBtn"));
  expect($<HTMLInputElement>("#palInput").value).toBe("");
  expect(texts("#palList .pal-item")).toHaveLength(2);
  fireEvent.keyDown($("#palInput"), { key: "Escape" });
});

it("Escape 先由外壳处理，工作台注册的监听收不到；没有外壳弹层时交给工作台", () => {
  fireEvent.click($("#cmdBtn"));
  fireEvent.keyDown($("#palInput"), { key: "Escape", isComposing: true });
  expect(paletteOpen()).toBe(true);
  mocks.workspaceKeydown.mockClear();
  fireEvent.keyDown($("#palInput"), { key: "Escape" });
  expect(paletteOpen()).toBe(false);
  expect(mocks.workspaceKeydown).not.toHaveBeenCalled();
  expect(fireEvent.keyDown(document.body, { key: "Escape" })).toBe(true);
  expect(mocks.workspaceKeydown).toHaveBeenCalledOnce();
});

it("输入框、终端、Monaco 与输入法组合输入时，外壳让出按键", () => {
  const target = (html: string) => {
    const container = document.createElement("div");
    container.innerHTML = html;
    document.body.append(container);
    return container.querySelector<HTMLElement>("[data-target]")!;
  };
  const input = target("<input data-target>");
  const xterm = target('<div class="xterm"><span data-target></span></div>');
  const monaco = target('<div class="monaco-editor"><span data-target></span></div>');
  for (const element of [input, xterm, monaco]) fireEvent.keyDown(element, { key: "2" });
  fireEvent.keyDown(document.body, { key: "2", isComposing: true });
  fireEvent.keyDown(document.body, { key: "2", ctrlKey: true });
  expect(current()).toBe("term");

  for (const [element, init] of [[xterm, { ctrlKey: true }], [monaco, { metaKey: true }]] as const) {
    expect(fireEvent.keyDown(element, { key: "k", ...init })).toBe(true);
    expect(paletteOpen()).toBe(false);
  }
  expect(fireEvent.keyDown(xterm, { key: "k", metaKey: true })).toBe(false);
  expect(paletteOpen()).toBe(true);
  fireEvent.keyDown(document.body, { key: "Escape" });

  // macOS 终端工作台只响应 Cmd+B，Ctrl+B 留给 tmux；其他工作台两者都响应。
  expect(fireEvent.keyDown(xterm, { key: "b", ctrlKey: true })).toBe(true);
  expect(mocks.toggles.term).not.toHaveBeenCalled();
  expect(fireEvent.keyDown(xterm, { key: "b", metaKey: true })).toBe(false);
  expect(mocks.toggles.term).toHaveBeenCalledOnce();
  select("redis");
  fireEvent.keyDown(document.body, { key: "b", ctrlKey: true });
  expect(mocks.toggles.redis).toHaveBeenCalledOnce();
  for (const element of [input, xterm, monaco]) element.closest("body > div")!.remove();
});

it.each([
  ["#introBtn", "#introDialog", "#introClose", "#introTab-term"],
  ["#backupBtn", "#backupDialog", "#backupClose", "#backupExportPassword"],
])("%s 打开弹窗后聚焦首个控件，关闭后焦点回到按钮", (button, dialog, close, first) => {
  fireEvent.click($(button));
  expect($<HTMLDialogElement>(dialog).open).toBe(true);
  expect($(first)).toHaveFocus();
  fireEvent.click($(close));
  expect($<HTMLDialogElement>(dialog).open).toBe(false);
  expect($(button)).toHaveFocus();
});

it("备份弹窗校验密码，方向键切换页签，并显示导出数量", async () => {
  replies.export_global_backup = () => COUNTS;
  fireEvent.click($("#backupBtn"));
  type("#backupExportPassword", "abc");
  type("#backupExportConfirm", "abd");
  fireEvent.submit($("#backupExportForm"));
  await waitFor(() => expect($("#backupError")).toHaveTextContent("两次输入的密码不一致。"));
  type("#backupExportConfirm", "abc");
  fireEvent.submit($("#backupExportForm"));
  await waitFor(() => expect($("#backupStatus")).toHaveTextContent("备份已导出"));
  expect($("#backupError")).toBeEmptyDOMElement();
  expect(texts("#backupCounts li")).toEqual([
    "终端 · 1 个连接，2 个分组", "数据库 · 3 个连接，4 个分组", "Redis · 5 个连接，6 个标签",
    "Elasticsearch · 7 个连接，8 个 SSH 通道，9 条保存请求", "接口 · 10 个项目，11 个模块，12 个接口，13 条收藏",
  ]);
  expect($<HTMLInputElement>("#backupExportPassword").value).toBe("");

  fireEvent.keyDown($("#backupExportTab"), { key: "ArrowRight" });
  expect($("#backupImportTab")).toHaveFocus();
  expect($("#backupImportTab")).toHaveAttribute("aria-selected", "true");
  expect($("#backupExportForm")).not.toBeVisible();
  // 切换页签会清除上一次操作的结果。
  expect($("#backupStatus")).toBeEmptyDOMElement();
  expect($("#backupCounts")).not.toBeVisible();
  fireEvent.click($("#backupClose"));
});

it("导入期间不能关闭备份弹窗，刷新失败时说明数据已写入", async () => {
  let finish = () => {};
  replies.prepare_global_backup = () => new Promise((resolve) => { finish = () => resolve("token"); });
  replies.apply_global_backup = () => COUNTS;
  mocks.reload = async () => { throw new Error("读取失败"); };
  fireEvent.click($("#backupBtn"));
  fireEvent.click($("#backupImportTab"));
  fireEvent.click($("#backupChooseFile"));
  await waitFor(() => expect($("#backupSelectedFile")).toHaveTextContent("/tmp/backup.json"));
  expect($("#backupSelectedFile").title).toBe("/tmp/backup.json");
  type("#backupImportPassword", "abc");
  // 切换导入模式后要重新确认覆盖。
  fireEvent.click($("#backupReplace"));
  fireEvent.click($("#backupConfirmReplace"));
  expect($("#backupImportSubmit")).toBeEnabled();
  fireEvent.click($("#backupMerge"));
  fireEvent.click($("#backupReplace"));
  expect($("#backupImportSubmit")).toBeDisabled();
  fireEvent.click($("#backupMerge"));
  fireEvent.submit($("#backupImportForm"));
  expect($("#backupStatus")).toHaveTextContent("正在校验并还原备份…");
  expect($("#backupClose")).toBeDisabled();
  fireEvent.keyDown($("#backupDialog"), { key: "Escape" });
  fireEvent($("#backupDialog"), new Event("cancel", { cancelable: true }));
  expect($<HTMLDialogElement>("#backupDialog").open).toBe(true);
  await waitFor(() => expect(vi.mocked(invoke).mock.calls.some(([command]) => command === "prepare_global_backup")).toBe(true));
  finish();
  await waitFor(() => expect($("#backupStatus")).toHaveTextContent("备份已导入"));
  expect($("#backupError").textContent).toContain("备份已写入，工作台刷新遇到问题。");
  expect($("#backupError").textContent).toContain("读取失败");
  fireEvent.keyDown($("#backupDialog"), { key: "Escape" });
  expect($<HTMLDialogElement>("#backupDialog").open).toBe(false);
});
