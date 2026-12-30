import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { WorkspaceId } from "../types";
import { createDirectoryLoader } from "./directory";
import { WORKSPACES } from "./registry";
import type { WorkspaceDefinition, WorkspaceDirectory } from "./workspace";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));

const host = (id: string, name: string) => ({ id, name, host: "10.0.0.1", port: 22, username: "root" });
const esConnection = (id: string, name: string, lastUsedAt: string, sshProfileId: string | null = null) =>
  ({ id, name, baseUrl: "https://es.example:9243", lastUsedAt, sshProfileId, secret: "saved" });

const replies: Record<string, unknown> = {
  list_connection_summaries: [host("h1", "跳板机"), host("h2", "备用")],
  list_saved_connections: [
    { id: "d1", name: "订单库", host: "db.example", port: 5432, database_type: "postgres", password: "saved", ssh: null },
  ],
  list_connections: [{ id: "r1", name: "缓存", host: "redis.example", port: 6379, has_password: true }],
  load_es_connections: {
    connections: [esConnection("e1", "旧集群", "2026-01-01"), esConnection("e2", "日志 password=hunter2", "2026-02-01", "h1")],
    // 同一 ID 以终端主机的名称为准。
    sshProfiles: [{ id: "h1", name: "过期名称" }],
    secretsAvailable: true,
  },
  api_count_endpoints: 7,
};
const directory = (id: WorkspaceId) => WORKSPACES.find((workspace) => workspace.id === id)!.directory();

beforeEach(() => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (!(command in replies)) throw new Error(`未预期的命令：${command}`);
    return replies[command];
  });
});
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("不加载工作台即可得到各工作台的数量和可打开的连接", async () => {
  expect(await directory("term")).toEqual({ count: 2 });
  expect(await directory("api")).toEqual({ count: 7 });
  expect(await directory("db")).toEqual({ count: 1, connections: [{
    group: "数据库连接", name: "订单库", hint: "PostgreSQL · 本地直连 · db.example:5432", workspace: "db", connectionId: "d1",
  }] });
  expect(await directory("redis")).toEqual({ count: 1, connections: [{
    group: "Redis 连接", name: "缓存", hint: "Redis · 本地直连 · redis.example:6379", workspace: "redis", connectionId: "r1",
  }] });
});

it("ES 连接的顺序、名称脱敏与隧道名称和工作台一致", async () => {
  const { count, connections } = await directory("es");
  expect(count).toBe(2);
  expect(connections?.map(({ name, hint }) => [name, hint])).toEqual([
    ["日志 password=[REDACTED]", "Elasticsearch · 经 跳板机 隧道 · es.example:9243"],
    ["旧集群", "Elasticsearch · 本地直连 · es.example:9243"],
  ]);
});

it("读取不到终端主机时仍列出 ES 连接", async () => {
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "list_connection_summaries") throw "终端数据库不可用";
    return replies[command];
  });
  expect((await directory("es")).connections?.[0].hint).toContain("经 过期名称 隧道");
});

it("只采用最后一次查询，工作台自行上报后不再覆盖", async () => {
  const pending: ((directory: WorkspaceDirectory) => void)[] = [];
  const workspace = {
    ...WORKSPACES[2], directory: () => new Promise<WorkspaceDirectory>((resolve) => pending.push(resolve)),
  } satisfies WorkspaceDefinition;
  const onLoad = vi.fn();
  const loader = createDirectoryLoader(onLoad);

  const first = loader.refresh(workspace);
  const second = loader.refresh(workspace);
  pending[1]({ count: 2 });
  await second;
  pending[0]({ count: 1 });
  await first;
  expect(onLoad.mock.calls).toEqual([["redis", { count: 2 }]]);

  const third = loader.refresh(workspace);
  loader.stop("redis");
  pending[2]({ count: 3 });
  await third;
  await loader.refresh(workspace);
  expect(pending).toHaveLength(3);
  expect(onLoad).toHaveBeenCalledOnce();
});

it("查询失败时保留现有内容，之后可再次查询", async () => {
  const log = vi.spyOn(console, "error").mockImplementation(() => undefined);
  const onLoad = vi.fn();
  const loader = createDirectoryLoader(onLoad);
  const workspace = { ...WORKSPACES[2], directory: vi.fn().mockRejectedValueOnce("失败").mockResolvedValue({ count: 1 }) };
  await loader.refresh(workspace);
  expect(onLoad).not.toHaveBeenCalled();
  expect(log).toHaveBeenCalledOnce();
  await loader.refresh(workspace);
  expect(onLoad).toHaveBeenCalledWith("redis", { count: 1 });
});
