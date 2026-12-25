import { describe, it, expect, vi, beforeEach } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class {
    constructor(public onmessage: (message: unknown) => void) {}
  },
}));

import { invoke } from "@tauri-apps/api/core";
import * as api from "../services/tauriCommands";

describe("tauriCommands SQL 执行与取消", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("executeSql 不传 executionId 时 executionId 为 null", async () => {
    vi.mocked(invoke).mockResolvedValue({} as never);
    await api.executeSql("cid", "db", "SELECT 1");
    expect(invoke).toHaveBeenCalledWith("execute_sql", {
      connId: "cid",
      database: "db",
      sql: "SELECT 1",
      executionId: null,
    }, undefined);
  });

  it("executeSql 透传 executionId", async () => {
    vi.mocked(invoke).mockResolvedValue({} as never);
    await api.executeSql("cid", null, "SELECT 2", "exec-123");
    expect(invoke).toHaveBeenCalledWith("execute_sql", {
      connId: "cid",
      database: null,
      sql: "SELECT 2",
      executionId: "exec-123",
    }, undefined);
  });

  it("executeSqlScript 等全部结果送达后才完成，即使命令先返回", async () => {
    let channel!: { onmessage: (message: unknown) => void };
    vi.mocked(invoke).mockImplementation(async (_command, args) => {
      channel = (args as { onResult: typeof channel }).onResult;
      channel.onmessage("r1");
      return { completed: 2, error: "失败", notice: null };
    });
    const received: unknown[] = [];
    const run = api.executeSqlScript(
      "cid",
      "db",
      ["SELECT 1", "SELECT 2", "SELECT x"],
      "exec-1",
      (result) => received.push(result)
    );
    let finished = false;
    void run.then(() => {
      finished = true;
    });
    await new Promise((resolve) => setTimeout(resolve));
    expect(finished).toBe(false);

    channel.onmessage("r2");
    expect(await run).toMatchObject({ completed: 2, error: "失败" });
    expect(received).toEqual(["r1", "r2"]);
    expect(invoke).toHaveBeenCalledWith(
      "execute_sql_script",
      {
        connId: "cid",
        database: "db",
        statements: ["SELECT 1", "SELECT 2", "SELECT x"],
        executionId: "exec-1",
        onResult: channel,
      },
      undefined
    );
  });

  it("cancelQuery 调用 cancel_query 命令", async () => {
    vi.mocked(invoke).mockResolvedValue(true as never);
    const r = await api.cancelQuery("cid", "exec-123");
    expect(invoke).toHaveBeenCalledWith("cancel_query", {
      connId: "cid",
      executionId: "exec-123",
    }, undefined);
    expect(r).toBe(true);
  });

  it("导入和中断命令使用相同的 importId，并按需透传 transactional", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({})
      .mockResolvedValueOnce({})
      .mockResolvedValueOnce(true);
    await api.importSqlFile("cid", "db", "/tmp/test.sql", "import-123");
    expect(invoke).toHaveBeenCalledWith("import_sql_file", {
      connId: "cid",
      database: "db",
      filePath: "/tmp/test.sql",
      importId: "import-123",
      transactional: null,
    }, undefined);
    await api.importSqlFile("cid", "db", "/tmp/test.sql", "import-124", true);
    expect(invoke).toHaveBeenCalledWith("import_sql_file", {
      connId: "cid",
      database: "db",
      filePath: "/tmp/test.sql",
      importId: "import-124",
      transactional: true,
    }, undefined);
    expect(await api.cancelSqlImport("import-123")).toBe(true);
    expect(invoke).toHaveBeenCalledWith("cancel_sql_import", {
      importId: "import-123",
    }, undefined);
  });

  it("getSqlCompletionMetadata 调用批量补全元数据命令", async () => {
    vi.mocked(invoke).mockResolvedValue({
      databases: ["public"],
      tables: [{ name: "users" }],
      columns: [{ table: "users", name: "id", type: "integer" }],
    } as never);
    const r = await api.getSqlCompletionMetadata("cid", "public");
    expect(invoke).toHaveBeenCalledWith("get_sql_completion_metadata", {
      connId: "cid",
      database: "public",
    }, undefined);
    expect(r.columns[0].name).toBe("id");
  });

  it("getSessionInfo 透传 SQLite database 名称", async () => {
    vi.mocked(invoke).mockResolvedValue({
      version: "3.45.0",
      hostname: "local",
      server_read_only: false,
      max_execution_time_ms: 0,
      time_zone: "local",
      database: "main",
      connection_id: 0,
      grant_write_capable: true,
    } as never);
    const r = await api.getSessionInfo("cid", "main");
    expect(invoke).toHaveBeenCalledWith("get_session_info", {
      connId: "cid",
      database: "main",
    }, undefined);
    expect(r.hostname).toBe("local");
  });

  it("explainSql 透传 analyze 参数", async () => {
    vi.mocked(invoke).mockResolvedValue({
      result_type: "select",
      columns: ["detail"],
      rows: [["SCAN users"]],
      affected_rows: null,
      message: "返回 1 行 (耗时 1ms)",
      execution_time_ms: 1,
    } as never);
    await api.explainSql("cid", "main", "SELECT * FROM users", false);
    expect(invoke).toHaveBeenCalledWith("explain_sql", {
      connId: "cid",
      database: "main",
      sql: "SELECT * FROM users",
      analyze: false,
    }, undefined);
  });

  it("batchUpdateRows 调用 batch_update_rows 命令并透传行集", async () => {
    vi.mocked(invoke).mockResolvedValue(2 as never);
    const rows = [
      { primaryKeys: { id: 1 }, updates: { name: "a" } },
      { primaryKeys: { id: 2 }, updates: { name: "b" } },
    ];
    const r = await api.batchUpdateRows("cid", "db", "t", rows);
    expect(invoke).toHaveBeenCalledWith("batch_update_rows", {
      connId: "cid",
      database: "db",
      table: "t",
      rows: [
        { primary_keys: { id: 1 }, updates: { name: "a" } },
        { primary_keys: { id: 2 }, updates: { name: "b" } },
      ],
    }, undefined);
    expect(r).toBe(2);
  });

  it("deleteRows 调用 delete_rows 命令并透传完整主键行集", async () => {
    vi.mocked(invoke).mockResolvedValue(2 as never);
    const r = await api.deleteRows("cid", "db", "order_items", [
      { order_id: 1, product_id: 10 },
      { order_id: 1, product_id: 11 },
    ]);
    expect(invoke).toHaveBeenCalledWith("delete_rows", {
      connId: "cid",
      database: "db",
      table: "order_items",
      primaryKeys: [
        { order_id: 1, product_id: 10 },
        { order_id: 1, product_id: 11 },
      ],
    }, undefined);
    expect(r).toBe(2);
  });
});
