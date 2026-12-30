import { fireEvent, waitFor } from "@testing-library/dom";
import { invoke } from "@tauri-apps/api/core";
import { afterAll, beforeAll, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceId } from "./types";
import type { WorkspaceController, WorkspaceHost } from "./views/workspace";

/** 后端数据；各工作台在挂载时读取，与真实工作台一致。 */
const backend = vi.hoisted(() => ({
  names: { redis: ["缓存"], es: ["日志"] } as Record<string, string[]>,
  endpoints: 4,
}));
const mocks = vi.hoisted(() => ({
  inits: {} as Record<string, ReturnType<typeof import("vitest").vi.fn>>,
  hosts: {} as Record<string, unknown>,
  controllers: {} as Record<string, unknown>,
  /** 挂载时读到的数据。 */
  read: {} as Record<string, unknown>,
}));

function workspace(id: WorkspaceId, abilities: Partial<WorkspaceController> = {}) {
  return mocks.inits[id] = vi.fn((host: WorkspaceHost) => {
    mocks.hosts[id] = host;
    mocks.read[id] = [...(backend.names[id] ?? [])];
    document.querySelector(`.view[data-ws="${id}"] > div`)!.innerHTML = `<input aria-label="${id} 草稿">`;
    return mocks.controllers[id] = {
      setActive: vi.fn(), setTheme: vi.fn(), toggleSidebar: vi.fn(), reload: vi.fn(), destroy: vi.fn(),
      openConnection: vi.fn(), openConnections: vi.fn(), refreshSshHosts: vi.fn(), ...abilities,
    };
  });
}

vi.mock("./views/terminal", () => ({ initTerminalWorkspace: workspace("term") }));
vi.mock("./views/db", () => ({ initDbWorkspace: workspace("db") }));
vi.mock("./views/redis", () => ({ initRedisWorkspace: workspace("redis") }));
vi.mock("./views/es", () => ({ initEsWorkspace: workspace("es") }));
vi.mock("./views/api", () => ({ initApiWorkspace: workspace("api") }));
vi.mock("@tauri-apps/api/app", () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }));
vi.mock("./services/localPaths", () => ({
  pickSavePath: async () => "backup.json", pickOpenFile: async () => "backup.json",
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));

const controller = (id: WorkspaceId) =>
  mocks.controllers[id] as Record<keyof WorkspaceController, ReturnType<typeof vi.fn>>;
const host = (id: WorkspaceId) => mocks.hosts[id] as WorkspaceHost;
const mounted = () => Object.keys(mocks.controllers);
const select = (id: WorkspaceId) => fireEvent.click(document.querySelector(`#wsNav [data-ws="${id}"]`)!);
const badge = (id: WorkspaceId) => document.querySelector(`#wsNav [data-ws="${id}"] .ws-count`)!.textContent;
const calls = () => vi.mocked(invoke).mock.calls.map(([command]) => command);

function searchResults(): string[] {
  fireEvent.click(document.querySelector("#cmdBtn")!);
  return Array.from(document.querySelectorAll("#palList .pal-item"), (item) => item.firstChild!.textContent!);
}

/** 处理指定命令；其余命令返回后端数据。 */
let intercept: Record<string, () => unknown> = {};

function deferred() {
  let resolve = () => {};
  const promise = new Promise<void>((done) => { resolve = done; });
  return { promise, resolve };
}

function submitExport(): void {
  fireEvent.click(document.querySelector("#backupBtn")!);
  for (const id of ["backupExportPassword", "backupExportConfirm"]) {
    fireEvent.input(document.getElementById(id)!, { target: { value: "abc" } });
  }
  fireEvent.submit(document.querySelector("#backupExportForm")!);
}

async function submitImport(mode: "merge" | "replace"): Promise<void> {
  fireEvent.click(document.querySelector("#backupBtn")!);
  fireEvent.click(document.querySelector("#backupChooseFile")!);
  await waitFor(() => expect(document.querySelector("#backupImportForm")!.textContent).toContain("backup.json"));
  fireEvent.input(document.querySelector("#backupImportPassword")!, { target: { value: "abc" } });
  fireEvent.click(document.querySelector(`#backupImportForm input[value="${mode}"]`)!);
  if (mode === "replace") fireEvent.click(document.querySelector("#backupConfirmReplace")!);
  fireEvent.submit(document.querySelector("#backupImportForm")!);
}

beforeAll(async () => {
  document.body.innerHTML = '<div id="app"></div>';
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command in intercept) return intercept[command]();
    switch (command) {
      case "get_startup_failures": return [];
      case "list_connection_summaries": return [{ id: "h1", name: "跳板机" }, { id: "h2", name: "备用" }];
      case "list_saved_connections": return [{}, {}, {}];
      case "list_connections":
        return backend.names.redis.map((name) => ({ id: name, name, host: "redis.example", port: 6379 }));
      case "load_es_connections":
        return {
          connections: backend.names.es.map((name) => ({ id: name, name, baseUrl: "http://es.example", lastUsedAt: "" })),
          sshProfiles: [], secretsAvailable: true,
        };
      case "api_count_endpoints": return backend.endpoints;
      case "prepare_global_backup": return "token";
      case "export_global_backup": case "apply_global_backup": return {};
      default: return null;
    }
  });
  await import("./main");
  const dialog = document.querySelector<HTMLDialogElement>("#backupDialog")!;
  dialog.showModal = () => { dialog.open = true; };
  dialog.close = () => { dialog.open = false; };
});

beforeEach(() => { intercept = {}; });

afterAll(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

it("启动时只加载当前工作台，其余工作台的数量和搜索结果来自目录查询", async () => {
  await waitFor(() => expect(mounted()).toEqual(["db"]));
  await waitFor(() => expect([badge("term"), badge("redis"), badge("es"), badge("api")]).toEqual(["2", "1", "1", "4"]));
  // 当前工作台上报数据之前（或加载失败时）同样使用目录中的数量。
  expect(badge("db")).toBe("3");
  expect(searchResults()).toEqual(["缓存", "日志"]);
  expect(mounted()).toEqual(["db"]);
});

it("SSH 主机变化时刷新已加载的工作台，并重新查询未加载的", async () => {
  backend.names.es = ["日志", "新增"];
  host("db").onSshHostsChange();
  expect(controller("db").refreshSshHosts).toHaveBeenCalledOnce();
  await waitFor(() => expect(badge("es")).toBe("2"));
  expect(mounted()).toEqual(["db"]);
});

it("工作台都未加载时导出备份，不需要先落盘", async () => {
  submitExport();
  await waitFor(() => expect(calls()).toContain("export_global_backup"));
  expect(mounted()).toEqual(["db"]);
});

it.each([
  { mode: "merge", redis: ["缓存", "合并"], endpoints: 6 },
  { mode: "replace", redis: ["覆盖"], endpoints: 1 },
] as const)("未加载时$mode 导入后，数量和搜索结果立即更新", async ({ mode, redis, endpoints }) => {
  intercept.apply_global_backup = () => {
    backend.names.redis = [...redis];
    backend.endpoints = endpoints;
    return {};
  };
  await submitImport(mode);
  await waitFor(() => expect(controller("db").reload).toHaveBeenLastCalledWith(mode));
  await waitFor(() => expect([badge("redis"), badge("api")]).toEqual([String(redis.length), String(endpoints)]));
  expect(searchResults()).toEqual([...redis, "日志", "新增"]);
  expect(mounted()).toEqual(["db"]);
});

it("加载期间发起导入时，工作台等导入完成后再挂载并读取新数据", async () => {
  const importing = deferred();
  intercept.apply_global_backup = async () => {
    await importing.promise;
    backend.names.redis = ["导入后"];
    return {};
  };
  // 上一次导入结束后按钮才可用。
  await submitImport("merge");
  await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "apply_global_backup")).toHaveLength(3));
  select("redis");
  await vi.dynamicImportSettled();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(mounted()).toEqual(["db"]);
  importing.resolve();
  await waitFor(() => expect(mounted()).toEqual(["db", "redis"]));
  expect(mocks.read.redis).toEqual(["导入后"]);
});

it("落盘失败后仍可打开其他工作台", async () => {
  controller("db").flushBackupState = vi.fn().mockRejectedValue(new Error("保存失败"));
  const exports = () => calls().filter((command) => command === "export_global_backup").length;
  const before = exports();
  submitExport();
  await waitFor(() => expect(document.querySelector("#backupDialog")!.textContent).toContain("保存失败"));
  expect(exports()).toBe(before);
  select("term");
  await waitFor(() => expect(mounted()).toContain("term"));
});

it("工作台上报的数据优先于目录查询", async () => {
  host("redis").onCountChange(9);
  host("redis").onConnectionsChange([
    { group: "Redis 连接", name: "工作台内新增", hint: "", workspace: "redis", connectionId: "new" },
  ]);
  host("term").onSshHostsChange();
  await waitFor(() => expect(badge("es")).toBe("2"));
  expect(badge("redis")).toBe("9");
  expect(searchResults()).toContain("工作台内新增");
});

it("从搜索打开未加载工作台的连接，加载期间切走也不会丢失", async () => {
  searchResults();
  fireEvent.click(document.querySelector('#palList [data-connection-id="新增"]')!);
  fireEvent.click(document.querySelector("#themeBtn")!);
  select("db");
  await waitFor(() => expect(controller("es")?.openConnection).toHaveBeenCalledWith("新增"));
  // 挂载时使用当时的主题和激活状态。
  expect(host("es")).toMatchObject({ initialActive: false, initialTheme: "dark" });
  expect(document.querySelector('#wsNav [aria-current="page"]')?.getAttribute("data-ws")).toBe("db");
});

it("加载后保持挂载，切换工作台不会重建", async () => {
  select("api");
  await waitFor(() => expect(mounted()).toHaveLength(5));
  const inputs = [...document.querySelectorAll<HTMLInputElement>(".stage input[aria-label$=草稿]")];
  expect(inputs).toHaveLength(5);
  inputs.forEach((input, index) => { input.value = `未保存 ${index}`; });
  for (const id of ["term", "db", "redis", "es", "api", "db"] as const) select(id);
  await vi.dynamicImportSettled();
  for (const [id, init] of Object.entries(mocks.inits)) {
    expect(init, id).toHaveBeenCalledOnce();
    expect(controller(id as WorkspaceId).destroy).not.toHaveBeenCalled();
  }
  expect([...document.querySelectorAll<HTMLInputElement>(".stage input[aria-label$=草稿]")]).toEqual(inputs);
  expect(inputs.map((input) => input.value)).toEqual(["未保存 0", "未保存 1", "未保存 2", "未保存 3", "未保存 4"]);
});
