import { fireEvent } from "@testing-library/dom";
import { afterAll, beforeAll, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceId } from "./types";
import type { WorkspaceController, WorkspaceHost } from "./views/workspace";

const mocks = vi.hoisted(() => ({
  hosts: {} as Record<string, unknown>,
  controllers: {} as Record<string, unknown>,
}));

/** 记录外壳传入的回调，并返回只带基本方法和指定能力的控制器。 */
function workspace(id: WorkspaceId, abilities: (keyof WorkspaceController)[]) {
  return (host: WorkspaceHost) => {
    mocks.hosts[id] = host;
    const names = ["setActive", "setTheme", "toggleSidebar", "reload", "destroy", ...abilities];
    return mocks.controllers[id] = Object.fromEntries(names.map((name) => [name, vi.fn()]));
  };
}

const CONNECTIONS = ["openConnections", "openNewConnection", "openConnection", "refreshSshHosts"] as const;

vi.mock("./services/backend", () => ({ getAppInfo: vi.fn(), getStartupFailures: async () => [] }));
vi.mock("./views/terminal", () => ({ initTerminalWorkspace: workspace("term", ["openSshHosts"]) }));
vi.mock("./views/db", () => ({ initDbWorkspace: workspace("db", [...CONNECTIONS]) }));
vi.mock("./views/redis", () => ({ initRedisWorkspace: workspace("redis", [...CONNECTIONS]) }));
vi.mock("./views/es", () => ({ initEsWorkspace: workspace("es", [...CONNECTIONS]) }));
vi.mock("./views/api", () => ({ initApiWorkspace: workspace("api", ["openEnvironment"]) }));
vi.mock("@tauri-apps/api/app", () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }));

const IDS: WorkspaceId[] = ["term", "db", "redis", "es", "api"];
const host = (id: WorkspaceId) => mocks.hosts[id] as WorkspaceHost;
const controller = (id: WorkspaceId) =>
  mocks.controllers[id] as Record<keyof WorkspaceController, ReturnType<typeof vi.fn>>;
const current = () => document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws");
const select = (id: WorkspaceId) => fireEvent.click(document.querySelector(`#wsNav [data-ws="${id}"]`)!);

beforeAll(async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  await import("./main");
  // 工作台在首次打开时才加载，先全部打开。
  for (const button of document.querySelectorAll("#wsNav button")) fireEvent.click(button);
  await vi.dynamicImportSettled();
});

beforeEach(() => {
  for (const id of IDS) Object.values(controller(id)).forEach((method) => method.mockClear());
});

afterAll(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

it("任一工作台切换主题后，顶栏与全部工作台保持一致", () => {
  host("term").onThemeChange("dark");
  expect(document.documentElement.dataset.theme).toBe("dark");
  for (const id of IDS) expect(controller(id).setTheme).toHaveBeenLastCalledWith("dark");

  fireEvent.click(document.querySelector("#themeBtn")!);
  expect(document.documentElement.dataset.theme).toBe("light");
  for (const id of IDS) expect(controller(id).setTheme).toHaveBeenLastCalledWith("light");
});

it("SSH 主机变化后刷新所有使用它的工作台", () => {
  host("term").onSshHostsChange();
  for (const id of ["db", "redis", "es"] as const) {
    expect(controller(id).refreshSshHosts).toHaveBeenCalledOnce();
  }
});

it("从其他工作台跳转到 SSH 主机管理", () => {
  select("redis");
  host("redis").onOpenSshHosts();
  expect(current()).toBe("term");
  expect(controller("term").openSshHosts).toHaveBeenCalledOnce();
});

it("徽标随数量更新，全局搜索打开对应工作台中的连接", () => {
  host("es").onCountChange(3);
  const badge = document.querySelector('#wsNav [data-ws="es"] .ws-count')!;
  expect(badge.textContent).toBe("3");
  expect(badge.hasAttribute("data-empty")).toBe(false);
  host("es").onCountChange(0);
  expect(badge.hasAttribute("data-empty")).toBe(true);

  host("es").onConnectionsChange([
    { group: "Elasticsearch 连接", name: "日志集群", hint: "本地直连", workspace: "es", connectionId: "logs" },
  ]);
  select("term");
  fireEvent.click(document.querySelector("#cmdBtn")!);
  fireEvent.click(document.querySelector('#palList [data-connection-id="logs"]')!);
  expect(current()).toBe("es");
  expect(controller("es").openConnection).toHaveBeenCalledWith("logs");
});

it("环境按钮只在支持环境的工作台中可用，并显示其当前环境", () => {
  const button = document.querySelector<HTMLElement>("#envBtn")!;
  select("db");
  expect(button.textContent?.trim()).toBe("prod");

  select("api");
  expect(button.textContent?.trim()).toBe("未选项目");
  host("api").onEnvironmentChange({ label: "测试环境", title: "当前环境：测试环境" });
  expect(button.textContent?.trim()).toBe("测试环境");
  expect(button.title).toBe("当前环境：测试环境");
  fireEvent.click(button);
  expect(controller("api").openEnvironment).toHaveBeenCalledOnce();

  host("api").onEnvironmentChange(null);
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
  expect(controller("es").toggleSidebar).not.toHaveBeenCalled();
});
