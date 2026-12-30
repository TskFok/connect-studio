import { beforeEach, describe, expect, it, vi } from "vitest";
import { useConnectionStore } from "../stores/connectionStore";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";
import type { ConnectionConfig, ConnectionInput } from "../types";
import * as api from "../services/tauriCommands";

vi.mock("../services/tauriCommands");

const mockApi = vi.mocked(api);

function config(
  id: string,
  extra: Partial<ConnectionConfig> = {},
): ConnectionConfig {
  return {
    id,
    database_type: "mysql",
    name: id,
    host: `${id}-host`,
    port: 3306,
    username: "root",
    password: "saved",
    ...extra,
  };
}

const connIdOf = (id: string) => `conn-${id}`;
const connections = () => useConnectionStore.getState().activeConnections;

/** 后端持有的配置。密码原文只存在于这里，不会返回给前端。 */
interface Stored {
  config: ConnectionConfig;
  password: string;
}
/** 后端持有的连接：connId -> 实际生效的配置。 */
let backend: Record<string, Stored>;
/** 已保存的配置：id -> 配置。 */
let saved: Record<string, Stored>;
/** 实际重新建立过的连接。 */
let reopened: string[];

const stored = (config: ConnectionConfig, password = "old"): Stored => ({
  config,
  password,
});

/** 模拟后端的比较；完整规则由 `connection_change.rs` 的测试覆盖。 */
function changeBetween(
  active: Stored,
  next: Stored,
): api.ReconnectResult["change"] {
  const target = ({ config: c }: Stored) =>
    JSON.stringify([
      c.host,
      c.port,
      c.ssh?.host,
      c.sqlite_path,
      c.database_type === "mysql" ? null : c.database,
    ]);
  const settings = ({ config: c, password }: Stored) =>
    JSON.stringify([c.username, c.database, password]);
  if (target(active) !== target(next)) return "target";
  if (settings(active) !== settings(next)) return "settings";
  return active.config.read_only === true || next.config.read_only === true
    ? active.config.read_only === next.config.read_only
      ? "none"
      : "read_only"
    : "none";
}

/** 建立若干已连接的连接，各带一个 SQL 草稿和一条待提交编辑；首个为当前连接。 */
function connected(...configs: ConnectionConfig[]) {
  const active = Object.fromEntries(
    configs.map((item) => [
      connIdOf(item.id!),
      {
        connId: connIdOf(item.id!),
        config: item,
        sessionGrantWriteCapable: true,
      },
    ]),
  );
  for (const item of configs) {
    backend[connIdOf(item.id!)] = stored(item);
    saved[item.id!] = stored(item);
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
      ]),
    ),
  });
  useDatabaseStore.getState().switchToConnection(current);
  for (const item of configs) {
    useTableUiStore
      .getState()
      .setPendingChange(connIdOf(item.id!), "app", "users", "1|name", {
        type: "update",
      } as never);
  }
}

function expectWorkKept(id: string) {
  expect(
    useDatabaseStore.getState().connectionStates[connIdOf(id)]?.sqlTabContents,
  ).toEqual({ [`sql-${id}`]: `SELECT '${id}'` });
  expect(
    useTableUiStore.getState().pendingChangesCache[
      `${connIdOf(id)}|app|users`
    ],
  ).toHaveProperty(["1|name"]);
}

/** 撤销 `connected` 建立的待提交编辑。 */
const discardEdits = (id: string) =>
  useTableUiStore
    .getState()
    .clearPendingChanges(connIdOf(id), "app", "users");

/** 界面持有的连接与后端一一对应，影响后端的设置也一致。 */
function expectInSyncWithBackend() {
  expect(Object.keys(connections()).sort()).toEqual(
    Object.keys(backend).sort(),
  );
  for (const [connId, actual] of Object.entries(backend)) {
    const shown = connections()[connId].config;
    const { config } = actual;
    expect([shown.host, shown.database, shown.read_only === true]).toEqual([
      config.host,
      config.database,
      config.read_only === true,
    ]);
  }
}

/** 表单提交的内容；不传新密码时沿用已保存的密码。 */
function input(next: ConnectionConfig, password?: string): ConnectionInput {
  return {
    ...next,
    password:
      password === undefined
        ? { action: "keep" }
        : { action: "set", value: password },
    ssl_pkcs12_password: { action: "clear" },
    ssh: next.ssh && { ...next.ssh, password: { action: "clear" } },
  } as ConnectionInput;
}

/** 与连接表单的“保存并连接”一致：保存后按返回的 ID 连接。 */
async function saveAndConnect(next: ConnectionConfig, password?: string) {
  const store = useConnectionStore.getState();
  const result = await store.saveConnection(input(next, password));
  if (result) await store.connect(result.id);
}

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

beforeEach(() => {
  vi.resetAllMocks();
  backend = {};
  saved = {};
  reopened = [];
  useDatabaseStore.getState().reset();
  useTableDataStore.getState().reset();
  useConnectionStore.setState(useConnectionStore.getInitialState(), true);

  let nextId = 0;
  mockApi.connect.mockImplementation(async (id) => {
    if (!saved[id]) throw "连接配置不存在，可能已被删除";
    const connId = `new-${++nextId}`;
    backend[connId] = saved[id];
    return { connId, config: saved[id].config };
  });
  mockApi.reconnect.mockImplementation(async (connId, allowTargetChange) => {
    const active = backend[connId];
    const next = saved[active.config.id!];
    const change = changeBetween(active, next);
    const reconnected =
      change !== "none" && (change !== "target" || allowTargetChange);
    if (reconnected) {
      backend[connId] = next;
      reopened.push(connId);
    }
    return { config: next.config, change, reconnected };
  });
  mockApi.disconnect.mockImplementation(async (connId) => {
    delete backend[connId];
  });
  mockApi.forceDisconnect.mockImplementation(async (connId) => {
    delete backend[connId];
  });
  mockApi.saveConnection.mockImplementation(async (next) => {
    const id = next.id ?? "generated";
    const { password, ssl_pkcs12_password: _, ssh, ...rest } = next;
    saved[id] = stored(
      {
        ...rest,
        id,
        password: "saved",
        ...(ssh ? { ssh: { ...ssh, password: "none" } } : {}),
      } as ConnectionConfig,
      password.action === "set" ? password.value : saved[id]?.password,
    );
    const active = Object.values(backend).find(
      ({ config }) => config.id === id,
    );
    return {
      id,
      needs_reconnect: !!active && changeBetween(active, saved[id]) !== "none",
    };
  });
  mockApi.deleteSavedConnection.mockImplementation(async (id) => {
    delete saved[id];
  });
  mockApi.listSavedConnections.mockImplementation(async () =>
    Object.values(saved).map(({ config }) => config),
  );
  mockApi.getSessionInfoCached.mockResolvedValue({
    grant_write_capable: true,
  } as never);
  mockApi.listDatabases.mockResolvedValue(["app"]);
  mockApi.listTablesBatch.mockResolvedValue([]);
});

describe("编辑已连接的配置", () => {
  it.each<[string, Partial<ConnectionConfig>, string?]>([
    ["用户名", { username: "app" }],
    ["密码", {}, "changed"],
    ["只读", { read_only: true }],
    ["默认数据库", { database: "app" }],
  ])(
    "%s变化时保存并连接会重连，并保留草稿和待提交编辑",
    async (_, change, password) => {
      connected(config("a"), config("b"));

      await saveAndConnect(config("a", change), password);

      expect(reopened).toEqual(["conn-a"]);
      expect(mockApi.connect).not.toHaveBeenCalled();
      expect(backend["conn-a"].password).toBe(password ?? "old");
      expect(
        useConnectionStore.getState().activeConnection?.config,
      ).toMatchObject(change);
      expectInSyncWithBackend();
      expectWorkKept("a");
      expectWorkKept("b");
    },
  );

  it("密码原文不进入前端状态", async () => {
    connected(config("a"));

    await saveAndConnect(config("a"), "typed-secret");

    expect(backend["conn-a"].password).toBe("typed-secret");
    expect(JSON.stringify(useConnectionStore.getState())).not.toContain(
      "typed-secret",
    );
  });

  it("新建的配置按后端返回的 ID 连接，且只建立一个连接", async () => {
    await saveAndConnect(config("x", { id: undefined }), "new");

    expect(mockApi.connect).toHaveBeenCalledExactlyOnceWith("generated");
    expect(Object.keys(backend)).toEqual(["new-1"]);
    expect(connections()["new-1"].config.id).toBe("generated");
    expectInSyncWithBackend();
  });

  const sqlite = (sqlite_path: string): Partial<ConnectionConfig> => ({
    database_type: "sqlite",
    host: "",
    port: 0,
    sqlite_path,
  });
  const postgres = { database_type: "postgres", database: "app" } as const;
  const sqlserver = { database_type: "sqlserver", database: "app" } as const;

  it.each<[string, Partial<ConnectionConfig>, Partial<ConnectionConfig>]>([
    ["主机", {}, { host: "new-host" }],
    ["端口", {}, { port: 3307 }],
    ["SSH 隧道", {}, { ssh: { host: "jump", port: 22, username: "deploy", password: "none" } }],
    ["SQLite 文件", sqlite("/tmp/old.db"), sqlite("/tmp/new.db")],
    ["PostgreSQL 数据库", postgres, { ...postgres, database: "other" }],
    ["SQL Server 数据库", sqlserver, { ...sqlserver, database: "other" }],
  ])(
    "%s变化且有待提交编辑时不重连，撤销后才能重连",
    async (_, before, after) => {
      connected(config("a", before), config("b"));

      await saveAndConnect(config("a", after));

      expect(reopened).toEqual([]);
      expect(mockApi.reconnect).toHaveBeenLastCalledWith("conn-a", false);
      const state = useConnectionStore.getState();
      expect(state.error).toContain("app.users 有未提交的编辑");
      expect(state.errorConnId).toBeNull();
      expect(state.loading).toBe(false);
      expect(connections()["conn-a"].config).toMatchObject(config("a", before));
      expectWorkKept("a");

      // 其他连接的待提交编辑不影响重连。
      discardEdits("a");
      await saveAndConnect(config("a", after));

      expect(reopened).toEqual(["conn-a"]);
      expect(connections()["conn-a"].config).toMatchObject(after);
      expect(useConnectionStore.getState().error).toBeNull();
      expectInSyncWithBackend();
      expectWorkKept("b");
    },
  );

  it("编辑非当前但已连接的连接时同样重连并切换过去", async () => {
    connected(config("a"), config("b"));

    await saveAndConnect(config("b", { read_only: true }), "new");

    expect(reopened).toEqual(["conn-b"]);
    expect(useConnectionStore.getState().activeConnId).toBe("conn-b");
    expect(useDatabaseStore.getState().activeConnId).toBe("conn-b");
    expectInSyncWithBackend();
    expectWorkKept("b");
  });

  it("SQLite 换文件时重连原连接，而不是另开一个", async () => {
    connected(config("a", sqlite("/tmp/old.db")));
    discardEdits("a");

    await saveAndConnect(config("a", sqlite("/tmp/new.db")));

    expect(reopened).toEqual(["conn-a"]);
    expect(Object.keys(connections())).toEqual(["conn-a"]);
    expect(connections()["conn-a"].config.sqlite_path).toBe("/tmp/new.db");
  });

  it("重连失败时原连接、草稿和待提交编辑都保留", async () => {
    connected(config("a"), config("b"));
    mockApi.reconnect.mockRejectedValue("连接 MySQL 失败: Connection refused");

    await saveAndConnect(config("a", { read_only: true }));

    const state = useConnectionStore.getState();
    expect(state.error).toContain("连接 MySQL 失败: Connection refused");
    expect(state.errorConnId).toBeNull();
    expect(state.loading).toBe(false);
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
          input(
            config(id, { name: "新名称", host: "new-host", read_only: true }),
          ),
        );

      expect(connections()[connIdOf(id)].config.name).toBe("新名称");
      expect(mockApi.reconnect).not.toHaveBeenCalled();
      expectInSyncWithBackend();
    },
  );

  it("只改名称、分组和前端确认选项时不重连", async () => {
    connected(config("a"));

    await saveAndConnect(
      config("a", {
        name: "新名称",
        group_id: "g1",
        skip_dangerous_sql_confirm: true,
        read_only: false,
      }),
    );

    expect(reopened).toEqual([]);
    expect(mockApi.connect).not.toHaveBeenCalled();
    expect(
      useConnectionStore.getState().activeConnection?.config,
    ).toMatchObject({
      name: "新名称",
      group_id: "g1",
      skip_dangerous_sql_confirm: true,
    });
  });

  it("换服务器后重新加载对象树", async () => {
    connected(config("a"));
    discardEdits("a");
    mockApi.listDatabases.mockResolvedValue(["other"]);

    await saveAndConnect(config("a", { host: "new-host" }));

    await vi.waitFor(() =>
      expect(useDatabaseStore.getState().databases).toEqual(["other"]),
    );
  });

  it("未换库的重连保留表数据并标记为过期", async () => {
    connected(config("a"));

    await saveAndConnect(config("a"), "changed");

    expect(useTableDataStore.getState().staleTableKeys).toHaveProperty([
      "conn-a|app|users",
    ]);
  });

  it("保存失败时返回 null", async () => {
    mockApi.saveConnection.mockRejectedValue("磁盘已满");
    expect(
      await useConnectionStore.getState().saveConnection(input(config("a"))),
    ).toBeNull();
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
    saved = { x: stored(config("x")), y: stored(config("y")) };
    mockApi.connect.mockImplementation(async (id) => {
      await wait(id === "x" ? 30 : 5);
      const connId = connIdOf(id);
      backend[connId] = saved[id];
      return { connId, config: saved[id].config };
    });

    await Promise.all([
      useConnectionStore.getState().connect("x"),
      useConnectionStore.getState().connect("y"),
    ]);

    expect(Object.keys(connections()).sort()).toEqual(["conn-x", "conn-y"]);
    expectInSyncWithBackend();
  });

  it("同一配置并发连接只建立一个后端连接", async () => {
    saved = { x: stored(config("x")) };

    await Promise.all([
      useConnectionStore.getState().connect("x"),
      useConnectionStore.getState().connect("x"),
    ]);

    expect(mockApi.connect).toHaveBeenCalledTimes(1);
    expect(Object.keys(connections())).toHaveLength(1);
    expectInSyncWithBackend();
  });

  it("前一次连接失败不影响同一配置再次连接", async () => {
    saved = { x: stored(config("x")) };
    mockApi.connect.mockRejectedValueOnce("超时");

    await Promise.all([
      useConnectionStore.getState().connect("x"),
      useConnectionStore.getState().connect("x"),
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
    saved.x = stored(config("x"));
    const slowly = async (connId: string) => {
      await wait(20);
      delete backend[connId];
    };
    mockApi.disconnect.mockImplementation(slowly);
    mockApi.forceDisconnect.mockImplementation(slowly);

    await Promise.all([remove(), useConnectionStore.getState().connect("x")]);

    expect(Object.keys(connections())).toEqual(["new-1"]);
    expect(useConnectionStore.getState().activeConnId).toBe("new-1");
    expect(useDatabaseStore.getState().activeConnId).toBe("new-1");
    expectInSyncWithBackend();
  });

  it("重连期间断开该连接时不会把它加回来", async () => {
    connected(config("a"), config("b"));
    discardEdits("a");
    mockApi.reconnect.mockImplementation(async () => {
      await wait(20);
      throw "原连接已断开，请重新连接";
    });
    saved.a = stored(config("a", { host: "new-host" }));

    await Promise.all([
      useConnectionStore.getState().connect("a"),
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

  saved.x = stored(config("x"));
  mockApi.connect.mockRejectedValue("Connection refused");
  await useConnectionStore.getState().connect("x");
  expect(useConnectionStore.getState()).toMatchObject({
    error: "Connection refused",
    errorConnId: null,
  });
});
