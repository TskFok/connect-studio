import { act, fireEvent, waitFor } from "@testing-library/react";
import { afterAll, beforeAll, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceId } from "./types";
import { fakeView } from "./views/testing/fakeView";
import type { WorkspaceHandle, WorkspaceHost, WorkspaceViewProps } from "./views/workspace";

const mocks = vi.hoisted(() => ({
  hosts: {} as Record<string, unknown>,
  handles: {} as Record<string, unknown>,
  /** 最近一次渲染使用的主题。 */
  themes: {} as Record<string, WorkspaceViewProps["theme"]>,
}));

/** 记录外壳传入的属性，并提供基本操作和指定能力。 */
function workspace(id: WorkspaceId, abilities: (keyof WorkspaceHandle)[]) {
  return fakeView({
    handle(host) {
      mocks.hosts[id] = host;
      const names = ["toggleSidebar", "reload", ...abilities];
      return mocks.handles[id] = Object.fromEntries(names.map((name) => [name, vi.fn()]));
    },
    onRender: ({ theme }) => { mocks.themes[id] = theme; },
  });
}

const CONNECTIONS = ["openConnections", "openNewConnection", "openConnection", "refreshTerminalSshHosts"] as const;

vi.mock("./services/backend", () => ({ getAppInfo: vi.fn(), getStartupFailures: async () => [] }));
vi.mock("./views/terminal", () => ({ TerminalView: workspace("term", ["openSshHosts"]) }));
vi.mock("./views/db", () => ({ DbView: workspace("db", [...CONNECTIONS]) }));
vi.mock("./views/redis", () => ({ RedisView: workspace("redis", [...CONNECTIONS]) }));
vi.mock("./views/es", () => ({ EsView: workspace("es", [...CONNECTIONS]) }));
vi.mock("./views/api", () => ({ ApiView: workspace("api", ["openEnvironment"]) }));
vi.mock("@tauri-apps/api/app", () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }));

const IDS: WorkspaceId[] = ["term", "db", "redis", "es", "api"];
const host = (id: WorkspaceId) => mocks.hosts[id] as WorkspaceHost;
const handle = (id: WorkspaceId) =>
  mocks.handles[id] as Record<keyof WorkspaceHandle, ReturnType<typeof vi.fn>>;
const current = () => document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws");
const select = (id: WorkspaceId) => fireEvent.click(document.querySelector(`#wsNav [data-ws="${id}"]`)!);

beforeAll(async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  await act(async () => { await import("./main"); });
  // 工作台在首次打开时才加载，先全部打开。
  for (const button of document.querySelectorAll("#wsNav button")) fireEvent.click(button);
  await waitFor(() => expect(Object.keys(mocks.handles)).toHaveLength(IDS.length));
});

beforeEach(() => {
  for (const id of IDS) Object.values(handle(id)).forEach((method) => method.mockClear());
});

afterAll(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

it("任一工作台切换主题后，顶栏与全部工作台保持一致", () => {
  act(() => host("term").onThemeChange("dark"));
  expect(document.documentElement.dataset.theme).toBe("dark");
  for (const id of IDS) expect(mocks.themes[id]).toBe("dark");

  fireEvent.click(document.querySelector("#themeBtn")!);
  expect(document.documentElement.dataset.theme).toBe("light");
  for (const id of IDS) expect(mocks.themes[id]).toBe("light");
});

it("SSH 主机变化后刷新所有使用它的工作台", () => {
  act(() => host("term").onSshHostsChange());
  for (const id of ["db", "redis", "es"] as const) {
    expect(handle(id).refreshTerminalSshHosts).toHaveBeenCalledOnce();
  }
});

it("从其他工作台跳转到 SSH 主机管理", () => {
  select("redis");
  act(() => host("redis").onOpenSshHosts());
  expect(current()).toBe("term");
  expect(handle("term").openSshHosts).toHaveBeenCalledOnce();
});

it("徽标随数量更新，全局搜索打开对应工作台中的连接", () => {
  act(() => host("es").onCountChange(3));
  const badge = document.querySelector('#wsNav [data-ws="es"] .ws-count')!;
  expect(badge.textContent).toBe("3");
  expect(badge.hasAttribute("data-empty")).toBe(false);
  act(() => host("es").onCountChange(0));
  expect(badge.hasAttribute("data-empty")).toBe(true);

  act(() => host("es").onConnectionsChange([
    { group: "Elasticsearch 连接", name: "日志集群", hint: "本地直连", workspace: "es", connectionId: "logs" },
  ]));
  select("term");
  fireEvent.click(document.querySelector("#cmdBtn")!);
  fireEvent.click(document.querySelector('#palList [data-connection-id="logs"]')!);
  expect(current()).toBe("es");
  expect(handle("es").openConnection).toHaveBeenCalledWith("logs");
});

it("环境按钮只在支持环境的工作台中可用，并显示其当前环境", () => {
  const button = document.querySelector<HTMLElement>("#envBtn")!;
  select("db");
  expect(button.textContent?.trim()).toBe("prod");

  select("api");
  expect(button.textContent?.trim()).toBe("未选项目");
  act(() => host("api").onEnvironmentChange({ label: "测试环境", title: "当前环境：测试环境" }));
  expect(button.textContent?.trim()).toBe("测试环境");
  expect(button.title).toBe("当前环境：测试环境");
  fireEvent.click(button);
  expect(handle("api").openEnvironment).toHaveBeenCalledOnce();

  act(() => host("api").onEnvironmentChange(null));
  expect(button.textContent?.trim()).toBe("未选项目");
});

it("有内置命令面板或侧栏快捷键的工作台，外壳不重复处理", () => {
  const palette = document.querySelector("#palMask")!;
  for (const id of ["db", "redis"] as const) {
    select(id);
    fireEvent.keyDown(document.body, { key: "k", ctrlKey: true });
    expect(palette.classList.contains("is-on")).toBe(false);
  }
  select("es");
  fireEvent.keyDown(document.body, { key: "b", ctrlKey: true });
  expect(handle("es").toggleSidebar).not.toHaveBeenCalled();
});
