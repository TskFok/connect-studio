import { act, cleanup, waitFor } from "@testing-library/react";
import { render } from "../test/renderWithQueries";
import { createElement } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceId } from "../types";
import { useConnectionStore } from "../workspaces/db/stores/connectionStore";
import { invalidateConnectionCatalog } from "../workspaces/terminal/lib/connectionCatalog";
import { useAppStore } from "../workspaces/terminal/store";
import { WORKSPACES } from "./registry";
import type { WorkspaceHandle, WorkspaceHost } from "./workspace";

/* 用真实工作台检查外壳依赖的约定：挂载后立即执行的操作不丢失，上报的数据与目录查询一致。 */

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => undefined }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ onCloseRequested: async () => () => undefined }),
}));

const time = "2026-01-01T00:00:00Z";
const esConnection = (id: string, lastUsedAt: string, sshProfileId: string | null) => ({
  id, name: `集群 ${id}`, baseUrl: `http://${id}.example:9200`, username: "", auth: { type: "basic" },
  tls: { mode: "default", caPath: null, fingerprint: null }, environment: "dev", readonly: false, insecureTls: false,
  sshProfileId, createdAt: time, updatedAt: time, lastUsedAt, secret: "saved",
});
const replies: Record<string, unknown> = {
  list_connection_summaries: [{
    id: "h1", name: "跳板机", host: "10.0.0.1", port: 22, username: "root", authType: "password", groupId: null,
    keepaliveIntervalSecs: 30, keepaliveMax: 3, isImportant: false, createdAt: 1, updatedAt: 1, sortOrder: 0,
  }],
  list_groups: [],
  ssh_host_key_pending: [],
  list_saved_connections: ["d1", "d2"].map((id, index) => ({
    id, name: `库 ${id}`, host: "db.example", port: 3306, username: "root", password: "saved",
    database_type: index ? "postgres" : "mysql", database: null, ssh: null, group_id: null, sort_order: index,
  })),
  list_connection_groups: [],
  list_bulk_tasks: [],
  get_runtime_info: { os_name: "macos", os_version: "0", webkit_version: null, arch: "aarch64" },
  list_connections: ["r1", "r2"].map((id) => ({
    id, name: `缓存 ${id}`, host: "redis.example", port: 6379, username: null, database: 0, has_password: true,
    tls: false, verify_server_cert: true, has_ca_certificate: false, has_client_certificate: false,
  })),
  list_connection_tags: {},
  get_app_settings: { version: 1, theme: "system", result_format: "auto", scan_count: 100, continue_on_error: false },
  load_es_connections: {
    connections: [esConnection("e1", "2026-01-01", null), esConnection("e2", "2026-02-01", "h1")],
    sshProfiles: [], secretsAvailable: true,
  },
  get_ai_api_key_status: "none",
  mark_es_connection_used: null,
  "plugin:store|load": 1,
  "plugin:store|get": [null, false],
  "plugin:store|has": false,
  "plugin:store|set": null,
  "plugin:store|save": null,
  api_init: null,
  api_list_projects: [{ id: 1, name: "项目", sort_order: 0, global_config: "{}", created_at: 1, updated_at: 1 }],
  api_list_modules: { 1: [{ id: 1, project_id: 1, name: "模块", sort_order: 0, created_at: 1, updated_at: 1 }] },
  api_list_endpoints: { 1: [1, 2, 3].map((id) => ({
    id, module_id: 1, name: `接口 ${id}`, protocol: "http", method: "GET", url: "/", headers: "{}", params: null,
    body: null, sort_order: id, created_at: 1, updated_at: 1,
  })) },
  api_count_endpoints: 3,
};

const invoke = vi.fn<(command: string, args?: unknown) => Promise<unknown>>();

/** 渲染工作台，并在得到 ref 时立即执行操作，与外壳执行排队操作的时机一致。 */
async function open(id: WorkspaceId, action: (handle: WorkspaceHandle) => void = () => {}) {
  const workspace = WORKSPACES.find((item) => item.id === id)!;
  const View = await workspace.load();
  const host: WorkspaceHost = {
    onThemeChange: vi.fn(), onCountChange: vi.fn(), onConnectionsChange: vi.fn(),
    onSshHostsChange: vi.fn(), onOpenSshHosts: vi.fn(), onEnvironmentChange: vi.fn(),
  };
  let attached = false;
  const ref = (handle: WorkspaceHandle | null) => {
    if (!handle || attached) return;
    attached = true;
    action(handle);
  };
  await act(async () => { render(createElement(View, { active: true, theme: "light", host, ref })); });
  return { workspace, host };
}

const invocations = (command: string) =>
  invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);

beforeEach(() => {
  vi.stubGlobal("isTauri", true);
  // 插件自带的 Tauri 接口不经过模块 mock，因此在最底层模拟。
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke, transformCallback: () => 0 });
  invoke.mockReset().mockImplementation(async (command) => {
    if (command in replies) return structuredClone(replies[command]);
    throw new Error(`未模拟的命令：${command}`);
  });
  for (const method of ["error", "warn"] as const) vi.spyOn(console, method).mockImplementation(() => undefined);
});

afterEach(async () => {
  await act(async () => cleanup());
  // 终端和数据库的状态在模块中，恢复为刚启动时的样子。
  useConnectionStore.setState(useConnectionStore.getInitialState(), true);
  invalidateConnectionCatalog();
  useAppStore.setState(useAppStore.getInitialState(), true);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it.each(WORKSPACES.map(({ id }) => id))("%s 加载后上报的数据与目录查询一致", async (id) => {
  const { workspace, host } = await open(id);
  const { count, connections } = await workspace.directory();
  expect(count).toBeGreaterThan(0);
  await waitFor(() => expect(host.onCountChange).toHaveBeenLastCalledWith(count));
  if (connections) await waitFor(() => expect(host.onConnectionsChange).toHaveBeenLastCalledWith(connections));
  else expect(host.onConnectionsChange).not.toHaveBeenCalled();
});

it.each(["term", "redis", "es", "api"] as const)("%s 读取数据之前不上报数量，避免覆盖目录中的数量", async (id) => {
  // 本地存储插件的句柄由模块缓存，不能让它一直等待，否则影响后面的测试。
  invoke.mockImplementation((command) =>
    command.startsWith("plugin:") ? Promise.resolve(replies[command]) : new Promise(() => {}));
  const { host } = await open(id);
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(host.onCountChange).not.toHaveBeenCalled();
});

it.each([
  { id: "db", command: "connect", args: { id: "d2" } },
  { id: "redis", command: "open_connection", args: { connection_id: "r2" } },
] as const)("$id 刚挂载时打开连接，等列表读取后执行", async ({ id, command, args }) => {
  await open(id, (workspace) => workspace.openConnection?.(Object.values(args)[0]));
  await waitFor(() => expect(invocations(command)).toEqual([args]));
});

it("es 刚挂载时打开连接，不会被随后读取的本地数据覆盖", async () => {
  await open("es", (workspace) => workspace.openConnection?.("e1"));
  const saved = () => invocations("plugin:store|set")
    .flatMap((args) => (args as { value?: { currentConnectionId?: string } }).value?.currentConnectionId ?? []);
  await waitFor(() => expect(saved().at(-1)).toBe("e1"));
  await waitFor(() => expect(document.querySelector(".es-workspace-root")!.textContent).toContain("集群 e1"));
});

it("term 刚挂载时可以跳转到主机管理", async () => {
  await open("term", (workspace) => workspace.openSshHosts?.());
  await waitFor(() => expect(document.querySelector('aside a[aria-current="page"]')?.textContent).toContain("连接管理"));
});
