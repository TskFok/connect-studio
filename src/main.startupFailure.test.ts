import { act, fireEvent, waitFor } from "@testing-library/react";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { fakeView } from "./views/testing/fakeView";

const mocks = vi.hoisted(() => ({
  initTerm: vi.fn(), initDb: vi.fn(), initRedis: vi.fn(), initEs: vi.fn(), initApi: vi.fn(),
}));
const REASON = "无法访问系统凭据库，请解锁系统钥匙串 <b>后重新启动</b>";

vi.mock("./views/terminal", () => ({ TerminalView: mocks.initTerm }));
vi.mock("./views/db", () => ({ DbView: mocks.initDb }));
vi.mock("./views/redis", () => ({ RedisView: mocks.initRedis }));
vi.mock("./views/es", () => ({ EsView: fakeView({ handle: mocks.initEs }) }));
vi.mock("./views/api", () => ({ ApiView: mocks.initApi }));
vi.mock("@tauri-apps/api/app", () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));

beforeAll(async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: vi.fn(), setItem: vi.fn() });
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  mocks.initEs.mockReturnValue({ toggleSidebar: vi.fn() });
  vi.mocked(invoke).mockImplementation(async (command) => command === "get_startup_failures"
    ? ["term", "db", "redis", "api"].map((workspace) => ({ workspace, message: REASON }))
    : null);
  await act(async () => { await import("./main"); });
});

afterAll(() => {
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("只挂载可用的工作台，停用的工作台展示原因", async () => {
  for (const button of document.querySelectorAll("#wsNav button")) fireEvent.click(button);
  await waitFor(() => expect(mocks.initEs).toHaveBeenCalled());
  await vi.dynamicImportSettled();
  for (const init of [mocks.initTerm, mocks.initDb, mocks.initRedis, mocks.initApi]) {
    expect(init).not.toHaveBeenCalled();
  }
  expect(mocks.initEs).toHaveBeenCalledOnce();

  const panel = document.querySelector('.view[data-ws="db"] [role="alert"]')!;
  expect(panel.textContent).toContain("数据库工作台未能启动");
  expect(panel.textContent).toContain(REASON);
  fireEvent.click(panel.querySelector("button")!);
  expect(vi.mocked(invoke).mock.calls.map(([command]) => command)).toContain("open_log_directory");
  expect(document.querySelector('.view[data-ws="es"] [role="alert"]')).toBeNull();
  expect(Array.from(document.querySelectorAll<HTMLElement>("#wsNav [data-unavailable]"), (b) => b.dataset.ws))
    .toEqual(["term", "db", "redis", "api"]);
});

it("停用的工作台仍可切换查看原因，宿主操作不报错", () => {
  const current = () => document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws");
  for (const [index, workspace] of ["term", "db", "redis", "es", "api"].entries()) {
    fireEvent.keyDown(document.body, { key: String(index + 1) });
    expect(current()).toBe(workspace);
    fireEvent.click(document.querySelector("#sidebarToggleBtn")!);
    fireEvent.click(document.querySelector("#envBtn")!);
  }
  fireEvent.click(document.querySelector("#themeBtn")!);
});
