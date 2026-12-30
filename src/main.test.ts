import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { createElement } from "react";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import { fakeView } from "./views/testing/fakeView";

const mocks = vi.hoisted(() => ({
  mountedApi: vi.fn(), resumeApi: vi.fn(), resumeEs: vi.fn(), flushEs: vi.fn(),
  termSidebar: vi.fn(), dbSidebar: vi.fn(), redisSidebar: vi.fn(), esSidebar: vi.fn(), apiSidebar: vi.fn(),
}));
vi.mock("./services/backend", () => ({ getAppInfo: vi.fn(), getStartupFailures: async () => [] }));
vi.mock("./views/terminal", () => ({ TerminalView: fakeView({ handle: () => ({ toggleSidebar: mocks.termSidebar }) }) }));
vi.mock("./views/db", () => ({ DbView: fakeView({ handle: () => ({ toggleSidebar: mocks.dbSidebar }) }) }));
vi.mock("./views/redis", () => ({ RedisView: fakeView({ handle: () => ({ toggleSidebar: mocks.redisSidebar }) }) }));
vi.mock("./views/es", () => ({
  EsView: fakeView({ handle: () => ({ flushBackupState: mocks.flushEs, toggleSidebar: mocks.esSidebar }) }),
}));
vi.mock("./views/api", () => ({
  ApiView: fakeView({
    handle: () => ({ flushBackupState: async () => mocks.resumeApi, toggleSidebar: mocks.apiSidebar }),
    effect: mocks.mountedApi,
  }),
}));
vi.mock("@tauri-apps/api/app", () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: async () => "backup.json" }));
vi.mock("./services/localPaths", () => ({ pickSavePath: async () => "backup.json", pickOpenFile: async () => null }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async (command: string) => command === "api_count_endpoints" ? 0 : {}) }));

beforeAll(async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: vi.fn(), setItem: vi.fn() });
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  await act(async () => { await import("./main"); });
  // 工作台在首次打开时才加载，先全部打开。
  for (const button of document.querySelectorAll("#wsNav button")) fireEvent.click(button);
  await waitFor(() => expect(mocks.mountedApi).toHaveBeenCalled());
  await vi.dynamicImportSettled();
  vi.mocked(invoke).mockClear();
});

afterAll(() => {
  document.body.replaceChildren();
  document.documentElement.classList.remove("is-mac-tauri");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("一体化顶栏把侧栏按钮路由到激活的工作台，并保留数字键和 Cmd+B", () => {
  expect(document.documentElement.classList.contains("is-mac-tauri")).toBe(true);
  const toggle = document.querySelector(".app-titlebar #sidebarToggleBtn")!;
  const workspaces = [
    ["term", mocks.termSidebar], ["db", mocks.dbSidebar], ["redis", mocks.redisSidebar],
    ["es", mocks.esSidebar], ["api", mocks.apiSidebar],
  ] as const;
  workspaces.forEach(([workspace, toggleSidebar], index) => {
    fireEvent.keyDown(document.body, { key: String(index + 1) });
    expect(document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws")).toBe(workspace);
    fireEvent.click(toggle);
    expect(toggleSidebar).toHaveBeenCalledOnce();
  });
  fireEvent.keyDown(document.body, { key: "b", metaKey: true });
  expect(mocks.apiSidebar).toHaveBeenCalledTimes(2);
});

it("五个宿主工作台容器都由内部工作台渲染悬浮画布", () => {
  expect(Array.from(document.querySelectorAll<HTMLElement>("section.view[data-ws]"), (view) => view.dataset.ws))
    .toEqual(["term", "db", "redis", "es", "api"]);
  expect(document.querySelector("section.view.cs-sheet")).toBeNull();
});

it("可从数据库工作台的搜索胶囊打开全局 Spotlight，也可用 Cmd+K 和 Escape 操作", () => {
  fireEvent.click(document.querySelector('#wsNav [data-ws="db"]')!);
  const search = document.querySelector(".app-titlebar #cmdBtn")!;
  const palette = document.querySelector("#palMask")!;
  expect(search.textContent).toContain("⌘K");
  fireEvent.click(search);
  expect(palette.classList.contains("is-on")).toBe(true);
  const input = document.querySelector("#palInput")!;
  const workspaceShortcut = vi.fn();
  window.addEventListener("keydown", workspaceShortcut);
  try {
    fireEvent.keyDown(input, { key: "k", metaKey: true });
    expect(workspaceShortcut).not.toHaveBeenCalled();
  } finally {
    window.removeEventListener("keydown", workspaceShortcut);
  }
  expect(palette.classList.contains("is-on")).toBe(true);
  fireEvent.keyDown(input, { key: "Escape" });
  expect(palette.classList.contains("is-on")).toBe(false);

  fireEvent.keyDown(document.body, { key: "1" });
  fireEvent.keyDown(document.body, { key: "k", metaKey: true });
  expect(palette.classList.contains("is-on")).toBe(true);
  fireEvent.keyDown(document.body, { key: "Escape" });
  expect(palette.classList.contains("is-on")).toBe(false);
});

it("功能介绍打开时屏蔽宿主快捷键，Escape 只关闭弹窗", () => {
  const underlying = vi.fn();
  document.addEventListener("keydown", underlying);
  try {
    const dialog = document.querySelector<HTMLDialogElement>("#introDialog")!;
    dialog.showModal = () => { dialog.open = true; };
    dialog.close = () => { dialog.open = false; };
    const current = () => document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws");
    fireEvent.keyDown(document.body, { key: "2" });
    fireEvent.click(document.querySelector("#introBtn")!);
    fireEvent.keyDown(dialog, { key: "3" });
    expect(current()).toBe("db");
    underlying.mockClear();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(dialog.open).toBe(false);
    expect(underlying).not.toHaveBeenCalled();
  } finally {
    document.removeEventListener("keydown", underlying);
  }
});

it.each([
  ["工作台弹窗", () => createElement(WorkspaceDialog, { open: true, title: "弹窗", onClose: vi.fn(), children: null })],
  ["下拉菜单", () => createElement(
    DropdownMenu,
    { open: true, modal: false },
    createElement(DropdownMenuTrigger, null, "菜单"),
    createElement(DropdownMenuContent, null, createElement(DropdownMenuItem, null, "选项")),
  )],
])("共享%s打开时数字键不切换工作台，关闭后恢复", (_name, element) => {
  const current = () => document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws");
  fireEvent.keyDown(document.body, { key: "2" });
  render(element());
  fireEvent.keyDown(document.body, { key: "3" });
  expect(current()).toBe("db");
  cleanup();
  fireEvent.keyDown(document.body, { key: "3" });
  expect(current()).toBe("redis");
});

it("宿主优先处理备份 Escape，备份结束或 ES 保存失败都释放 API 写队列", async () => {
  const underlying = vi.fn();
  document.addEventListener("keydown", underlying);
  try {
    const dialog = document.querySelector<HTMLDialogElement>("#backupDialog")!;
    dialog.showModal = () => { dialog.open = true; };
    dialog.close = () => { dialog.open = false; };
    fireEvent.click(document.querySelector("#backupBtn")!);
    fireEvent.keyDown(dialog, { key: "Escape", isComposing: true });
    expect(dialog.open).toBe(true);
    expect(fireEvent.keyDown(dialog, { key: "Escape" })).toBe(false);
    expect(dialog.open).toBe(false);
    expect(underlying).not.toHaveBeenCalled();

    fireEvent.click(document.querySelector("#backupBtn")!);
    const submit = () => {
      for (const id of ["backupExportPassword", "backupExportConfirm"]) {
        fireEvent.input(document.getElementById(id)!, { target: { value: "abc" } });
      }
      fireEvent.submit(document.querySelector("#backupExportForm")!);
    };
    mocks.flushEs.mockRejectedValueOnce(new Error("保存失败")).mockResolvedValueOnce(mocks.resumeEs);
    submit();
    await waitFor(() => expect(mocks.resumeApi).toHaveBeenCalledOnce());
    expect(invoke).not.toHaveBeenCalled();
    submit();
    await waitFor(() => expect(mocks.resumeApi).toHaveBeenCalledTimes(2));
    expect(invoke).toHaveBeenCalledOnce();
    expect(mocks.resumeEs).toHaveBeenCalledOnce();
  } finally {
    document.removeEventListener("keydown", underlying);
  }
});
