import { beforeEach, describe, expect, it, vi } from "vitest";
import { useConnectionStore } from "../stores/connectionStore";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import type { ConnectionConfig } from "../types";
import * as api from "../services/tauriCommands";

vi.mock("../services/tauriCommands");

const mockApi = vi.mocked(api);

function config(
  id: string,
  extra: Partial<ConnectionConfig> = {}
): ConnectionConfig {
  return {
    id,
    database_type: "mysql",
    name: id,
    host: `${id}-host`,
    port: 3306,
    username: "root",
    password: "pass",
    ...extra,
  };
}

const connIdOf = (id: string) => `conn-${id}`;
const connections = () => useConnectionStore.getState().activeConnections;

/** 后端持有的连接：connId -> 实际生效的配置。 */
let backend: Record<string, ConnectionConfig>;
/** 已保存的配置：id -> 配置。 */
let saved: Record<string, ConnectionConfig>;

/** 建立若干已连接的连接，各带一个 SQL 草稿和一条待提交编辑；首个为当前连接。 */
function connected(...configs: ConnectionConfig[]) {
  const active = Object.fromEntries(
    configs.map((item) => [
      connIdOf(item.id!),
      { connId: connIdOf(item.id!), config: item, sessionGrantWriteCapable: true },
    ])
  );
  for (const item of configs) {
    backend[connIdOf(item.id!)] = item;
    saved[item.id!] = item;
  }
  const current = connIdOf(configs[0].id!);
  useConnectionStore.setState({
    activeConnections: active,
    activeConnId: current,
    activeConnection: active[current],
  });
  useDatabaseStore.setState({
    connectionStates: Object.fromEntries(
      configs.map((item) => [
        connIdOf(item.id!),
        {
          ...emptyConnState(),
          databases: ["app"],
          openTabs: [{ type: "sql" as const, id: `sql-${item.id}` }],
          sqlTabContents: { [`sql-${item.id}`]: `SELECT '${item.id}'` },
        },
      ])
    ),
  });
  useDatabaseStore.getState().switchToConnection(current);
  for (const item of configs) {
    useTableDataStore
      .getState()
      .setPendingChange(connIdOf(item.id!), "app", "users", "1|name", {
        type: "update",
      } as never);
  }
}

function expectWorkKept(id: string) {
  expect(
    useDatabaseStore.getState().connectionStates[connIdOf(id)]?.sqlTabContents
  ).toEqual({ [`sql-${id}`]: `SELECT '${id}'` });
  expect(
    useTableDataStore.getState().pendingChangesCache[
      `${connIdOf(id)}|app|users`
    ]
  ).toHaveProperty(["1|name"]);
}

/** 界面持有的连接与后端一一对应，影响后端的设置也一致。 */
function expectInSyncWithBackend() {
  expect(Object.keys(connections()).sort()).toEqual(
    Object.keys(backend).sort()
  );
  for (const [connId, actual] of Object.entries(backend)) {
    const shown = connections()[connId].config;
    expect([shown.host, shown.database, shown.read_only === true]).toEqual([
      actual.host,
      actual.database,
      actual.read_only === true,
    ]);
  }
}

async function saveAndConnect(next: ConnectionConfig) {
  await useConnectionStore.getState().saveConnection(next);
  await useConnectionStore.getState().connect(next);
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

beforeEach(() => {
  vi.resetAllMocks();
  backend = {};
  saved = {};
  useDatabaseStore.getState().reset();
  useTableDataStore.getState().reset();
  useConnectionStore.setState(useConnectionStore.getInitialState(), true);

  let nextId = 0;
  mockApi.connect.mockImplementation(async (requested) => {
    const connId = `new-${++nextId}`;
    backend[connId] = requested;
    return connId;
  });
  mockApi.reconnect.mockImplementation(async (connId, requested) => {
    backend[connId] = requested;
  });
  mockApi.disconnect.mockImplementation(async (connId) => {
    delete backend[connId];
  });
  mockApi.forceDisconnect.mockImplementation(async (connId) => {
    delete backend[connId];
  });
  mockApi.saveConnection.mockImplementation(async (next) => {
    saved[next.id!] = next;
  });
  mockApi.deleteSavedConnection.mockImplementation(async (id) => {
    delete saved[id];
  });
  mockApi.listSavedConnections.mockImplementation(async () =>
    Object.values(saved)
  );
  mockApi.getDecryptedConnection.mockImplementation(async (id) => saved[id]);
  mockApi.getSessionInfoCached.mockResolvedValue({
    grant_write_capable: true,
  } as never);
  mockApi.listDatabases.mockResolvedValue(["app"]);
  mockApi.listTablesBatch.mockResolvedValue([]);
});

describe("编辑已连接的配置", () => {
  it.each([
    ["主机", { host: "new-host" }],
    ["密码", { password: "changed" }],
    ["只读", { read_only: true }],
    ["默认数据库", { database: "app" }],
    [
      "SSH 隧道",
      { ssh: { host: "jump", port: 22, username: "deploy" } },
    ],
  ])("%s变化时保存并连接会重连，并保留草稿和待提交编辑", async (_, change) => {
    connected(config("a"), config("b"));

    await saveAndConnect(config("a", change));

    expect(mockApi.reconnect).toHaveBeenCalledExactlyOnceWith(
      "conn-a",
      expect.objectContaining(change)
    );
    expect(mockApi.connect).not.toHaveBeenCalled();
    expect(useConnectionStore.getState().activeConnection?.config).toMatchObject(
      change
    );
    expectInSyncWithBackend();
    expectWorkKept("a");
    expectWorkKept("b");
  });

  it("编辑非当前但已连接的连接时同样重连并切换过去", async () => {
    connected(config("a"), config("b"));

    await saveAndConnect(config("b", { host: "new-host", read_only: true }));

    expect(mockApi.reconnect).toHaveBeenCalledTimes(1);
    expect(useConnectionStore.getState().activeConnId).toBe("conn-b");
    expect(useDatabaseStore.getState().activeConnId).toBe("conn-b");
    expectInSyncWithBackend();
    expectWorkKept("b");
  });

  it("SQLite 换文件时重连原连接，而不是另开一个", async () => {
    const sqlite = (sqlite_path: string) =>
      config("a", { database_type: "sqlite", host: "", port: 0, sqlite_path });
    connected(sqlite("/tmp/old.db"));

    await saveAndConnect(sqlite("/tmp/new.db"));

    expect(mockApi.reconnect).toHaveBeenCalledTimes(1);
    expect(Object.keys(connections())).toEqual(["conn-a"]);
    expect(connections()["conn-a"].config.sqlite_path).toBe("/tmp/new.db");
    expectWorkKept("a");
  });

  it("重连失败时原连接、草稿和待提交编辑都保留", async () => {
    connected(config("a"), config("b"));
    mockApi.reconnect.mockRejectedValue("连接 MySQL 失败: Connection refused");

    await saveAndConnect(config("a", { host: "bad-host" }));

    const state = useConnectionStore.getState();
    expect(state.error).toContain("连接 MySQL 失败: Connection refused");
    expect(state.errorConnId).toBeNull();
    expect(state.loading).toBe(false);
    expect(state.activeConnection?.config.host).toBe("a-host");
    expectInSyncWithBackend();
    expectWorkKept("a");
  });

  it.each(["a", "b"])(
    "只保存连接参数时，已连接的 %s 仍显示实际生效的配置",
    async (id) => {
      connected(config("a"), config("b"));

      await useConnectionStore
        .getState()
        .saveConnection(
          config(id, { name: "新名称", host: "new-host", read_only: true })
        );

      expect(connections()[connIdOf(id)].config.name).toBe("新名称");
      expect(mockApi.reconnect).not.toHaveBeenCalled();
      expectInSyncWithBackend();
    }
  );

  it("只改名称、分组和前端确认选项时不重连", async () => {
    // 后端把未填写的可选项返回为 null，不能算作参数变化。
    connected(config("a", { ssl_mode: null, database: null } as never));

    await saveAndConnect(
      config("a", {
        name: "新名称",
        group_id: "g1",
        skip_dangerous_sql_confirm: true,
        read_only: false,
      })
    );

    expect(mockApi.reconnect).not.toHaveBeenCalled();
    expect(mockApi.connect).not.toHaveBeenCalled();
    expect(useConnectionStore.getState().activeConnection?.config).toMatchObject(
      { name: "新名称", group_id: "g1", skip_dangerous_sql_confirm: true }
    );
  });

  it("换服务器后重新加载对象树，已缓存的表数据标记为过期", async () => {
    connected(config("a"));
    mockApi.listDatabases.mockResolvedValue(["other"]);

    await saveAndConnect(config("a", { host: "new-host" }));

    await vi.waitFor(() =>
      expect(useDatabaseStore.getState().databases).toEqual(["other"])
    );
    expect(useTableDataStore.getState().staleTableKeys).toHaveProperty([
      "conn-a|app|users",
    ]);
  });

  it("保存失败时返回 false", async () => {
    mockApi.saveConnection.mockRejectedValue("磁盘已满");
    expect(
      await useConnectionStore.getState().saveConnection(config("a"))
    ).toBe(false);
    expect(useConnectionStore.getState().error).toBe("磁盘已满");
  });
});

it("删除当前连接的配置后，对象树切换到剩余连接", async () => {
  connected(config("a"), config("b"));

  await useConnectionStore.getState().deleteSavedConnection("a");

  expect(useConnectionStore.getState().activeConnId).toBe("conn-b");
  expect(useDatabaseStore.getState().activeConnId).toBe("conn-b");
  expect(useDatabaseStore.getState().sqlTabContents).toEqual({
    "sql-b": "SELECT 'b'",
  });
});

describe("并发的连接操作", () => {
  it("同时连接两个配置时都保留", async () => {
    saved = { x: config("x"), y: config("y") };
    mockApi.connect.mockImplementation(async (requested) => {
      await wait(requested.id === "x" ? 30 : 5);
      const connId = connIdOf(requested.id!);
      backend[connId] = requested;
      return connId;
    });

    await Promise.all([
      useConnectionStore.getState().connect(saved.x),
      useConnectionStore.getState().connect(saved.y),
    ]);

    expect(Object.keys(connections()).sort()).toEqual(["conn-x", "conn-y"]);
    expectInSyncWithBackend();
  });

  it.each([
    ["已保存", config("x")],
    ["未保存", config("x", { id: undefined })],
  ])("同一%s配置并发连接只建立一个后端连接", async (_, requested) => {
    saved = { x: config("x") };

    await Promise.all([
      useConnectionStore.getState().connect(requested),
      useConnectionStore.getState().connect(requested),
    ]);

    expect(mockApi.connect).toHaveBeenCalledTimes(1);
    expect(Object.keys(connections())).toHaveLength(1);
    expectInSyncWithBackend();
  });

  it("前一次连接失败不影响同一配置再次连接", async () => {
    saved = { x: config("x") };
    mockApi.connect.mockRejectedValueOnce("超时");

    await Promise.all([
      useConnectionStore.getState().connect(saved.x),
      useConnectionStore.getState().connect(saved.x),
    ]);

    expect(Object.keys(connections())).toHaveLength(1);
    expectInSyncWithBackend();
  });

  it.each([
    ["disconnect", () => useConnectionStore.getState().disconnect("conn-a")],
    [
      "forceCleanupConnection",
      () => useConnectionStore.getState().forceCleanupConnection("conn-a"),
    ],
    [
      "deleteSavedConnection",
      () => useConnectionStore.getState().deleteSavedConnection("a"),
    ],
  ])("%s 等待后端期间建立的连接不会丢失", async (_, remove) => {
    connected(config("a"));
    saved.x = config("x");
    const slowly = async (connId: string) => {
      await wait(20);
      delete backend[connId];
    };
    mockApi.disconnect.mockImplementation(slowly);
    mockApi.forceDisconnect.mockImplementation(slowly);

    await Promise.all([
      remove(),
      useConnectionStore.getState().connect(saved.x),
    ]);

    expect(Object.keys(connections())).toEqual(["new-1"]);
    expect(useConnectionStore.getState().activeConnId).toBe("new-1");
    expect(useDatabaseStore.getState().activeConnId).toBe("new-1");
    expectInSyncWithBackend();
  });

  it("重连期间断开该连接时不会把它加回来", async () => {
    connected(config("a"), config("b"));
    mockApi.reconnect.mockImplementation(async () => {
      await wait(20);
      throw "原连接已断开，请重新连接";
    });
    saved.a = config("a", { host: "new-host" });

    await Promise.all([
      useConnectionStore.getState().connect(saved.a),
      useConnectionStore.getState().disconnect("conn-a"),
    ]);

    expect(Object.keys(connections())).toEqual(["conn-b"]);
    expect(useConnectionStore.getState().error).toBeNull();
    expect(useConnectionStore.getState().activeConnId).toBe("conn-b");
    expect(useDatabaseStore.getState().activeConnId).toBe("conn-b");
  });
});

it("断开失败的错误带上所属连接，建连失败的错误不带", async () => {
  connected(config("a"));
  mockApi.disconnect.mockRejectedValue("Broken pipe");
  await useConnectionStore.getState().disconnect("conn-a");
  expect(useConnectionStore.getState()).toMatchObject({
    error: "Broken pipe",
    errorConnId: "conn-a",
  });

  saved.x = config("x");
  mockApi.connect.mockRejectedValue("Connection refused");
  await useConnectionStore.getState().connect(saved.x);
  expect(useConnectionStore.getState()).toMatchObject({
    error: "Connection refused",
    errorConnId: null,
  });
});
