import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  act,
  render,
  screen,
  fireEvent,
  waitFor,
  within,
} from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { renderToaster } from "./renderToaster";
import { DatabaseSqlFileActions } from "../components/database/DatabaseSqlFileActions";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useConnectionStore } from "../stores/connectionStore";
import * as api from "../services/tauriCommands";
import type {
  ActiveConnection,
  ExportSqlFileResult,
  ImportSqlFileResult,
  SqlExecuteResult,
} from "../types";

const { mockPreviewSqlFileImport } = vi.hoisted(() => ({
  mockPreviewSqlFileImport: vi.fn(),
}));

vi.mock("../services/tauriCommands", () => ({
  listDatabases: vi.fn(),
  listTables: vi.fn(),
  listTablesBatch: vi.fn().mockResolvedValue([]),
  invalidateTableMetadataCache: vi.fn().mockResolvedValue(undefined),
  getTableStructure: vi.fn(),
  getDatabaseInfo: vi.fn(),
  executeSql: vi.fn(),
  previewSqlFileImport: mockPreviewSqlFileImport,
  importSqlFile: vi.fn(),
  cancelSqlImport: vi.fn(),
  exportDatabaseToFile: vi.fn(),
  cancelSqlExport: vi.fn(),
  alterDatabaseCharset: vi.fn(),
  createDatabase: vi.fn(),
  dropDatabase: vi.fn(),
  renameDatabase: vi.fn(),
  renameTable: vi.fn(),
  alterTableEngine: vi.fn(),
  alterColumn: vi.fn(),
  addColumn: vi.fn(),
  dropColumn: vi.fn(),
  createTable: vi.fn(),
  dropTable: vi.fn(),
  truncateTable: vi.fn(),
  getPrimaryKeys: vi.fn(),
  listSavedConnections: vi.fn(),
  saveConnection: vi.fn(),
  deleteSavedConnection: vi.fn(),
  testConnection: vi.fn(),
  connect: vi.fn(),
  disconnect: vi.fn(),
}));

vi.mock("../../../services/localPaths", () => ({
  pickOpenFile: vi.fn(),
  pickSavePath: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(vi.fn())),
}));

const mockApi = vi.mocked(api);

import { pickOpenFile as open, pickSavePath as save } from "../../../services/localPaths";

const notReadonlySelect: SqlExecuteResult = {
  result_type: "select",
  columns: ["ro", "sro"],
  rows: [[0, 0]],
  affected_rows: null,
  message: "",
  execution_time_ms: 0,
};

const mockActiveConnection: ActiveConnection = {
  connId: "conn-1",
  config: {
    id: "conn-1",
    database_type: "mysql",
    name: "MySQL 测试",
    host: "localhost",
    port: 3306,
    username: "root",
  },
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** 依次点击导入按钮与确认框中的「开始导入」。 */
async function clickImport() {
  fireEvent.click(screen.getByRole("button", { name: "导入 SQL 文件" }));
  fireEvent.click(await screen.findByRole("button", { name: "开始导入" }));
}

/** 结果弹窗应是当前唯一的弹窗。 */
function expectNotice(title: string) {
  const dialogs = screen.getAllByRole("dialog");
  expect(dialogs).toHaveLength(1);
  expect(dialogs[0]).toHaveAccessibleName(title);
  return dialogs[0]!;
}

async function startImport() {
  const task = deferred<ImportSqlFileResult>();
  mockApi.importSqlFile.mockReturnValueOnce(task.promise);
  const { unmount } = render(
    <DatabaseSqlFileActions connId="conn-1" database="mydb" />
  );
  await clickImport();
  await waitFor(() => expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1));
  const cancel = await screen.findByRole("button", { name: "中断导入" });
  return { ...task, cancel, unmount };
}

async function startExport(table?: string) {
  const task = deferred<ExportSqlFileResult>();
  mockApi.exportDatabaseToFile.mockReturnValueOnce(task.promise);
  const actions = <DatabaseSqlFileActions connId="conn-1" database="mydb" />;
  const { rerender } = render(
    <DatabaseSqlFileActions
      connId="conn-1"
      database="mydb"
      exportTable={table}
      onCloseTableExport={() => rerender(actions)}
    />
  );
  if (!table) {
    fireEvent.click(screen.getByRole("button", { name: "导出数据库为 SQL" }));
  }
  fireEvent.click(screen.getByRole("button", { name: "选择保存路径" }));
  await waitFor(() =>
    expect(mockApi.exportDatabaseToFile).toHaveBeenCalledTimes(1)
  );
  const cancel = await screen.findByRole("button", { name: "取消导出" });
  return { ...task, cancel };
}

function setupStoreWithDb(database: string) {
  useDatabaseStore.getState().reset();
  useDatabaseStore.setState({
    activeConnId: "conn-1",
    connectionStates: {
      "conn-1": {
        ...emptyConnState(),
        selectedDatabase: database,
      },
    },
  });
  useDatabaseStore.getState().switchToConnection("conn-1");
}

describe("DatabaseSqlFileActions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    setupStoreWithDb("mydb");
    useConnectionStore.setState({
      activeConnections: { "conn-1": mockActiveConnection },
      activeConnId: "conn-1",
      activeConnection: mockActiveConnection,
    });
    mockApi.executeSql.mockResolvedValue(notReadonlySelect);
    mockPreviewSqlFileImport.mockResolvedValue({
      statements_total: 2,
      dangerous_statements_total: 0,
      dangerous_statements: [],
    });
    mockApi.importSqlFile.mockResolvedValue({
      statements_total: 2,
      statements_ok: 1,
      statements_failed: 1,
      failures: [
        { statement_index: 2, statement_preview: "", error: "syntax" },
      ],
      elapsed_ms: 10,
    });
    mockApi.exportDatabaseToFile.mockResolvedValue({
      tables_exported: 1,
      views_exported: 0,
      routines_exported: 0,
      triggers_exported: 0,
      events_exported: 0,
      insert_rows: 0,
      file_path: "/tmp/export.sql",
      elapsed_ms: 10,
    });
    mockApi.cancelSqlImport.mockResolvedValue(true);
    mockApi.cancelSqlExport.mockResolvedValue(true);
    mockApi.listTables.mockResolvedValue([]);
    mockApi.listDatabases.mockResolvedValue(["mydb"]);
    vi.mocked(open).mockResolvedValue("/tmp/fake.sql" as unknown as string);
    vi.mocked(save).mockResolvedValue("/tmp/export.sql" as unknown as string);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("SQLite 导入跳过实例只读探测并完成文件选择、预检和导入", async () => {
    const sqliteConnection: ActiveConnection = {
      ...mockActiveConnection,
      config: {
        ...mockActiveConnection.config,
        database_type: "sqlite",
        name: "SQLite 测试",
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-1": sqliteConnection },
      activeConnId: "conn-1",
      activeConnection: sqliteConnection,
    });
    mockApi.executeSql.mockRejectedValue(new Error('unrecognized token: "@"'));

    render(<DatabaseSqlFileActions connId="conn-1" database="main" />);
    await clickImport();

    await waitFor(() => {
      expect(mockApi.importSqlFile).toHaveBeenCalledWith(
        "conn-1",
        "main",
        "/tmp/fake.sql",
        expect.any(String),
        false
      );
    });
    expect(open).toHaveBeenCalledWith({
      filters: [{ name: "SQL", extensions: ["sql"] }],
    });
    expect(mockPreviewSqlFileImport).toHaveBeenCalledWith(
      "sqlite",
      "/tmp/fake.sql"
    );
    expect(mockApi.executeSql).not.toHaveBeenCalled();
  });

  it("实例只读探测失败时提示错误并停止导入", async () => {
    mockApi.executeSql.mockRejectedValue(new Error("只读探测连接超时"));

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);

    fireEvent.click(screen.getByRole("button", { name: "导入 SQL 文件" }));

    await screen.findByRole("dialog");
    expect(expectNotice("无法导入")).toHaveTextContent("只读探测连接超时");
    expect(open).not.toHaveBeenCalled();
    expect(mockPreviewSqlFileImport).not.toHaveBeenCalled();
    expect(mockApi.importSqlFile).not.toHaveBeenCalled();
  });

  it("禁用时不执行只读探测、文件选择或导入", () => {
    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" disabled />);

    const importBtn = screen.getByRole("button", { name: "导入 SQL 文件" });
    expect(importBtn).toBeDisabled();
    fireEvent.click(importBtn);

    expect(mockApi.executeSql).not.toHaveBeenCalled();
    expect(open).not.toHaveBeenCalled();
    expect(mockPreviewSqlFileImport).not.toHaveBeenCalled();
    expect(mockApi.importSqlFile).not.toHaveBeenCalled();
  });

  it("同一批次的多条高危语句逐条显示", async () => {
    const consoleError = vi.spyOn(console, "error");
    mockPreviewSqlFileImport.mockResolvedValueOnce({
      statements_total: 1,
      dangerous_statements_total: 2,
      dangerous_statements: [
        { statement_index: 1, statement_preview: "TRUNCATE a" },
        { statement_index: 1, statement_preview: "DROP DATABASE b" },
      ],
    });
    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    fireEvent.click(screen.getByRole("button", { name: "导入 SQL 文件" }));

    const items = within(await screen.findByRole("dialog")).getAllByRole(
      "listitem"
    );
    expect(items.map((item) => item.textContent)).toEqual([
      "第 1 条/批：TRUNCATE a",
      "第 1 条/批：DROP DATABASE b",
    ]);
    expect(consoleError).not.toHaveBeenCalled();
    consoleError.mockRestore();
  });

  it("开始导入后关闭高危和导入确认框，仅显示正在更新的进度弹窗", async () => {
    mockPreviewSqlFileImport.mockResolvedValueOnce({
      statements_total: 2,
      dangerous_statements_total: 1,
      dangerous_statements: [
        { statement_index: 1, statement_preview: "TRUNCATE TABLE users" },
      ],
    });
    let finishImport!: () => void;
    mockApi.importSqlFile.mockReturnValueOnce(
      new Promise((resolve) => {
        finishImport = () =>
          resolve({
            statements_total: 2,
            statements_ok: 2,
            statements_failed: 0,
            failures: [],
            elapsed_ms: 10,
          });
      })
    );
    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    const importBtn = screen.getByRole("button", { name: "导入 SQL 文件" });
    fireEvent.click(importBtn);
    fireEvent.click(await screen.findByRole("button", { name: "仍要导入" }));
    const start = await screen.findByRole("button", { name: "开始导入" });
    const confirmation = screen.getByRole("dialog");
    expect(confirmation).toHaveTextContent("确认导入 SQL 文件");
    fireEvent.click(start);

    await waitFor(() => expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1));
    const [event, onProgress] = vi.mocked(listen).mock.calls[0];
    expect(event).toBe("sql-import-progress");
    act(() => onProgress({ event, id: 1, payload: { current: 1, total: 2 } }));
    expect(confirmation).not.toBeInTheDocument();
    const progress = await screen.findByRole("dialog", {
      name: "正在导入 SQL",
    });
    expect(progress).toBeVisible();
    const bar = within(progress).getByRole("progressbar");
    expect(bar).toBeVisible();
    expect(bar).toHaveAttribute("aria-valuenow", "50");
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(importBtn).toBeDisabled();
    fireEvent.click(importBtn);

    await act(async () => finishImport());
    expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1);
    expectNotice("导入完成");
    expect(progress).not.toBeInTheDocument();
    expect(importBtn).toBeEnabled();
  });

  it("中断导入时等待当前语句停止，刷新视图并展示未执行数量和失败详情", async () => {
    const loadTables = vi.spyOn(useDatabaseStore.getState(), "loadTables");
    const refresh = vi.spyOn(useDatabaseStore.getState(), "refresh");
    const task = await startImport();
    const importId = mockApi.importSqlFile.mock.calls[0][3];
    expect(importId).toEqual(expect.any(String));
    fireEvent.click(task.cancel);
    expect(mockApi.cancelSqlImport).toHaveBeenCalledWith(importId);
    expect(task.cancel).toBeDisabled();
    expect(screen.getByText("正在中断导入，等待当前语句停止…")).toBeVisible();
    expect(screen.getAllByRole("dialog")).toHaveLength(1);

    await act(async () =>
      task.resolve({
        cancelled: true,
        statements_total: 7,
        statements_ok: 2,
        statements_failed: 1,
        failures: [
          {
            statement_index: 3,
            statement_preview: "INSERT INTO t",
            error: "syntax",
          },
        ],
        elapsed_ms: 48,
      })
    );

    expect(loadTables).toHaveBeenCalledWith("conn-1", "mydb");
    expect(refresh).toHaveBeenCalledWith("conn-1");
    expect(task.cancel).not.toBeInTheDocument();
    const container = expectNotice("导入已中断");
    expect(container).toHaveTextContent(
      "共 7 条，成功 2，失败 1，未执行 4，耗时 48ms"
    );
    expect(container).toHaveTextContent("第 3 条：INSERT INTO t 错误：syntax");
  });

  it("导入执行结束后刷新表列表期间不再接受中断请求", async () => {
    const refreshing = deferred<void>();
    vi.spyOn(useDatabaseStore.getState(), "loadTables").mockReturnValueOnce(
      refreshing.promise
    );
    const task = await startImport();
    await act(async () =>
      task.resolve({
        statements_total: 1,
        statements_ok: 1,
        statements_failed: 0,
        failures: [],
        elapsed_ms: 12,
      })
    );
    expect(task.cancel).not.toBeInTheDocument();
    expectNotice("导入完成");
    await act(async () => refreshing.resolve());
    expectNotice("导入完成");
  });

  it("中断后无失败语句也提示中断，未执行条数不为负数", async () => {
    const task = await startImport();
    await act(async () =>
      task.resolve({
        cancelled: true,
        statements_total: 0,
        statements_ok: 1,
        statements_failed: 0,
        failures: [],
        elapsed_ms: 12,
      })
    );
    const container = expectNotice("导入已中断");
    expect(container).toHaveTextContent("未执行 0");
  });

  it("中断导入请求失败后可重试，后端抛出导入已中断时仅提示警告", async () => {
    mockApi.cancelSqlImport.mockRejectedValueOnce(new Error("中断请求失败"));
    const task = await startImport();
    fireEvent.click(task.cancel);
    expect(
      await screen.findByRole("dialog", { name: "中断导入失败" })
    ).toHaveTextContent("中断请求失败");
    await waitFor(() => expect(task.cancel).toBeEnabled());
    expect(screen.queryByText(/正在中断导入/)).not.toBeInTheDocument();
    fireEvent.click(task.cancel);
    expect(mockApi.cancelSqlImport).toHaveBeenCalledTimes(2);
    await act(async () => task.reject(new Error("导入已中断")));
    expectNotice("导入已中断");
  });

  it("连续点击只启动一次导入预检，取消选文件后可重试", async () => {
    vi.mocked(open).mockResolvedValueOnce(null);
    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    const importBtn = screen.getByRole("button", { name: "导入 SQL 文件" });
    fireEvent.click(importBtn);
    fireEvent.click(importBtn);
    await waitFor(() => expect(open).toHaveBeenCalledTimes(1));
    expect(mockPreviewSqlFileImport).not.toHaveBeenCalled();

    await clickImport();
    await waitFor(() => expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1));
    expect(open).toHaveBeenCalledTimes(2);
  });

  it("导入结束后（含部分失败）会刷新当前库表列表并刷新连接视图", async () => {
    const loadTablesSpy = vi.spyOn(useDatabaseStore.getState(), "loadTables");
    const refreshSpy = vi.spyOn(useDatabaseStore.getState(), "refresh");

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);

    await clickImport();

    await waitFor(() => {
      expect(mockApi.importSqlFile).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "/tmp/fake.sql",
        expect.any(String),
        false
      );
    });

    await waitFor(() => {
      expect(loadTablesSpy).toHaveBeenCalledWith("conn-1", "mydb");
      expect(refreshSpy).toHaveBeenCalledWith("conn-1");
    });
  });

  it("导入 SQL 文件发现高危语句且用户取消时不执行导入", async () => {
    mockPreviewSqlFileImport.mockResolvedValue({
      statements_total: 2,
      dangerous_statements_total: 1,
      dangerous_statements: [
        {
          statement_index: 1,
          statement_preview: "TRUNCATE TABLE [dbo].[users]",
        },
      ],
    });
    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    const importBtn = screen.getByRole("button", { name: "导入 SQL 文件" });
    fireEvent.click(importBtn);

    const dialog = await screen.findByRole("dialog", {
      name: "确认执行高危语句",
    });
    expect(dialog).toHaveTextContent("TRUNCATE TABLE [dbo].[users]");
    await act(async () =>
      fireEvent.click(within(dialog).getByRole("button", { name: "取消" }))
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(mockApi.importSqlFile).not.toHaveBeenCalled();

    // 取消后可以重新发起导入。
    fireEvent.click(importBtn);
    await waitFor(() => expect(open).toHaveBeenCalledTimes(2));
  });

  it("离开概览页后导入才结束时，以消息提示展示结果", async () => {
    renderToaster();
    const task = await startImport();
    task.unmount();
    await act(async () => task.reject(new Error("连接已断开")));
    // 提示插入页面时是透明的，下一次渲染后才可见。
    await waitFor(() =>
      expect(screen.getByText(/导入失败：.*连接已断开/)).toBeVisible()
    );
  });

  it("SQL Server 导出弹窗展示 schema/GO 说明且不出现 MySQL 专属文案", () => {
    useConnectionStore.setState({
      activeConnections: {
        "conn-1": {
          ...mockActiveConnection,
          config: {
            ...mockActiveConnection.config,
            database_type: "sqlserver",
            name: "SQL Server 测试",
            port: 1433,
          },
        },
      },
      activeConnId: "conn-1",
      activeConnection: {
        ...mockActiveConnection,
        config: {
          ...mockActiveConnection.config,
          database_type: "sqlserver",
          name: "SQL Server 测试",
          port: 1433,
        },
      },
    });

    render(<DatabaseSqlFileActions connId="conn-1" database="dbo" />);

    const exportBtn = screen.getByRole("button", {
      name: "导出数据库为 SQL",
    });
    fireEvent.click(exportBtn);

    expect(screen.getByText(/当前 schema/)).toBeInTheDocument();
    expect(screen.getByText(/GO/)).toBeInTheDocument();
    expect(screen.queryByText(/mysqldump/)).not.toBeInTheDocument();
    expect(screen.queryByText(/事件定义/)).not.toBeInTheDocument();
  });

  it("ClickHouse 导入预检传入 clickhouse 类型并展示专属导出说明", async () => {
    const clickhouseConnection: ActiveConnection = {
      ...mockActiveConnection,
      config: {
        ...mockActiveConnection.config,
        database_type: "clickhouse",
        name: "ClickHouse 测试",
        port: 8123,
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-1": clickhouseConnection },
      activeConnId: "conn-1",
      activeConnection: clickhouseConnection,
    });

    render(<DatabaseSqlFileActions connId="conn-1" database="analytics" />);

    await clickImport();

    await waitFor(() => {
      expect(mockPreviewSqlFileImport).toHaveBeenCalledWith(
        "clickhouse",
        "/tmp/fake.sql"
      );
    });

    fireEvent.click(
      await screen.findByRole("button", { name: "知道了" })
    );
    fireEvent.click(screen.getByRole("button", { name: "导出数据库为 SQL" }));
    expect(screen.getByText(/ClickHouse/)).toBeInTheDocument();
    expect(screen.getByText(/system\.tables/)).toBeInTheDocument();
    expect(screen.getAllByText(/FORMAT Values/).length).toBeGreaterThanOrEqual(
      2
    );
  });

  it.each([
    ["mysql", undefined],
    ["mysql", "users"],
    ["clickhouse", undefined],
  ] as const)(
    "%s 导出 %s 时可使用同一个 exportId 取消并提示未写入不完整文件",
    async (databaseType, table) => {
      useConnectionStore.setState({
        activeConnection: {
          ...mockActiveConnection,
          config: {
            ...mockActiveConnection.config,
            database_type: databaseType,
          },
        },
      });
      const task = await startExport(table);
      expect(mockApi.exportDatabaseToFile).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "/tmp/export.sql",
        false,
        100_000,
        expect.any(String),
        table
      );
      const exportId = mockApi.exportDatabaseToFile.mock.calls[0][5];
      fireEvent.click(task.cancel);
      expect(mockApi.cancelSqlExport).toHaveBeenCalledWith(exportId);
      expect(task.cancel).toBeDisabled();
      expect(screen.getByText("正在中断导出…")).toBeVisible();
      await act(async () => task.reject(new Error("导出已取消")));
      expect(task.cancel).not.toBeInTheDocument();
      expect(expectNotice("导出已取消")).toHaveTextContent(
        "已停止导出，未写入不完整的目标文件。"
      );
    }
  );

  it("后端未找到导入任务时允许重试，忽略任务结束后才到达的请求错误", async () => {
    const retry = deferred<boolean>();
    mockApi.cancelSqlImport
      .mockResolvedValueOnce(false)
      .mockReturnValueOnce(retry.promise);
    const task = await startImport();
    await act(async () => fireEvent.click(task.cancel));
    await waitFor(() => expect(task.cancel).toBeEnabled());
    expect(
      screen.getByRole("dialog", { name: "中断导入失败" })
    ).toBeVisible();
    fireEvent.click(task.cancel);
    await act(async () => task.reject(new Error("导入已中断")));
    await act(async () => retry.reject(new Error("迟到的请求错误")));
    expectNotice("导入已中断");
  });

  it("整库导出完成后列出各类对象的数量", async () => {
    const task = await startExport();
    await act(async () =>
      task.resolve({
        tables_exported: 1,
        views_exported: 2,
        routines_exported: 3,
        triggers_exported: 4,
        events_exported: 5,
        insert_rows: 6,
        file_path: "/tmp/export.sql",
        elapsed_ms: 7,
      })
    );
    expect(expectNotice("导出完成")).toHaveTextContent(
      "表 1、视图 2、例程 3、触发器 4、事件 5，INSERT 行数约 6"
    );
  });

  it("取消导出请求失败后恢复按钮并允许重试", async () => {
    mockApi.cancelSqlExport.mockRejectedValueOnce(new Error("取消请求失败"));
    const task = await startExport();
    fireEvent.click(task.cancel);
    expect(
      await screen.findByRole("dialog", { name: "取消导出失败" })
    ).toHaveTextContent("取消请求失败");
    await waitFor(() => expect(task.cancel).toBeEnabled());
    expect(screen.queryByText(/正在中断导出/)).not.toBeInTheDocument();
    fireEvent.click(task.cancel);
    expect(mockApi.cancelSqlExport).toHaveBeenCalledTimes(2);
    await act(async () => task.reject(new Error("导出已取消")));
  });

  it("勾选失败或中断时整体回滚后透传 transactional=true，中断时展示已整体回滚结果", async () => {
    const task = deferred<ImportSqlFileResult>();
    mockApi.importSqlFile.mockReturnValueOnce(task.promise);

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    fireEvent.click(screen.getByRole("button", { name: "导入 SQL 文件" }));

    const checkbox = await screen.findByRole("checkbox", {
      name: "失败或中断时整体回滚",
    });
    expect(checkbox).not.toBeChecked();
    expect(checkbox).toBeEnabled();
    fireEvent.click(checkbox);
    expect(checkbox).toBeChecked();
    expect(screen.getByRole("dialog")).toHaveTextContent("隐式提交");

    fireEvent.click(screen.getByRole("button", { name: "开始导入" }));
    await waitFor(() =>
      expect(mockApi.importSqlFile).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "/tmp/fake.sql",
        expect.any(String),
        true
      )
    );

    expect(
      await screen.findByText(
        "当前已开启整体事务：失败或中断时将整体回滚，请勿关闭应用。"
      )
    ).toBeVisible();

    const cancelBtn = await screen.findByRole("button", { name: "中断导入" });
    fireEvent.click(cancelBtn);
    expect(
      screen.getByText("正在中断导入并回滚事务，等待当前语句停止…")
    ).toBeVisible();

    await act(async () =>
      task.resolve({
        cancelled: true,
        rolled_back: true,
        statements_total: 5,
        statements_ok: 2,
        statements_failed: 0,
        failures: [],
        elapsed_ms: 35,
      })
    );

    const container = expectNotice("导入已中断（已整体回滚）");
    expect(container).toHaveTextContent(
      "共 5 条，成功 2，失败 0，未执行 3，耗时 35ms"
    );
    expect(container).toHaveTextContent(
      "已整体回滚本次事务，此前执行的语句未提交。"
    );
  });

  it("整体事务导入遇到语句失败并回滚时展示失败且已整体回滚弹窗", async () => {
    const task = await startImport();
    await act(async () =>
      task.resolve({
        cancelled: false,
        rolled_back: true,
        statements_total: 4,
        statements_ok: 2,
        statements_failed: 1,
        failures: [
          {
            statement_index: 3,
            statement_preview: "INSERT INTO missing VALUES (1)",
            error: "no such table: missing",
          },
        ],
        elapsed_ms: 21,
      })
    );

    const container = expectNotice("导入失败（已整体回滚）");
    expect(container).toHaveTextContent(
      "共 4 条，成功 2，失败 1，未执行 1，耗时 21ms"
    );
    expect(container).toHaveTextContent(
      "已整体回滚本次事务，此前执行的语句未提交。"
    );
    expect(container).toHaveTextContent("no such table: missing");
  });

  it.each([
    [0, 0, false, "导入未生效（事务未提交）", "共 2 条，成功 0，失败 0，未提交已回滚 2"],
    [3, 1, false, "导入完成（部分未提交）", "共 6 条，成功 3，失败 1，未提交已回滚 2"],
    [3, 0, true, "导入已中断", "共 5 条，成功 3，失败 0，未提交已回滚 2，未执行 0"],
  ])(
    "脚本自带的事务未提交时不显示为成功（成功 %i，失败 %i，中断 %s）",
    async (ok, failed, cancelled, title, summary) => {
      const task = await startImport();
      await act(async () =>
        task.resolve({
          cancelled,
          rolled_back: false,
          uncommitted_rolled_back: 2,
          statements_total: ok + failed + 2,
          statements_ok: ok,
          statements_failed: failed,
          failures: [],
          elapsed_ms: 9,
        })
      );

      const container = expectNotice(title);
      expect(container).toHaveTextContent(`${summary}，耗时 9ms`);
      expect(container).toHaveTextContent("事务未提交，已自动回滚");
    }
  );

  it("整体事务回滚失败时明确提示回滚错误详情", async () => {
    const task = await startImport();
    await act(async () =>
      task.resolve({
        cancelled: false,
        rolled_back: false,
        rollback_error: "回滚事务失败: connection closed",
        statements_total: 4,
        statements_ok: 1,
        statements_failed: 1,
        failures: [
          {
            statement_index: 2,
            statement_preview: "INSERT INTO bad VALUES (1)",
            error: "constraint error",
          },
        ],
        elapsed_ms: 18,
      })
    );

    const container = expectNotice("导入失败（回滚失败）");
    expect(container).toHaveTextContent(
      "事务回滚失败：回滚事务失败: connection closed"
    );
    expect(container).toHaveTextContent("constraint error");
  });

  it("ClickHouse 导入确认弹窗禁用整体事务回滚选项", async () => {
    const clickhouseConnection: ActiveConnection = {
      ...mockActiveConnection,
      config: {
        ...mockActiveConnection.config,
        database_type: "clickhouse",
        name: "ClickHouse 测试",
        port: 8123,
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-1": clickhouseConnection },
      activeConnId: "conn-1",
      activeConnection: clickhouseConnection,
    });

    render(<DatabaseSqlFileActions connId="conn-1" database="analytics" />);
    fireEvent.click(screen.getByRole("button", { name: "导入 SQL 文件" }));

    const checkbox = await screen.findByRole("checkbox", {
      name: "失败或中断时整体回滚",
    });
    expect(checkbox).toBeDisabled();
    expect(checkbox).not.toBeChecked();
    expect(screen.getByText("ClickHouse 不支持整体事务回滚。")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "开始导入" }));
    await waitFor(() =>
      expect(mockApi.importSqlFile).toHaveBeenCalledWith(
        "conn-1",
        "analytics",
        "/tmp/fake.sql",
        expect.any(String),
        false
      )
    );
  });

  it("流式导入时展示字节进度，提前中断且文件未读完时明确提示已处理条数", async () => {
    const task = await startImport();
    const [event, onProgress] = vi.mocked(listen).mock.calls[0];
    expect(event).toBe("sql-import-progress");

    act(() =>
      onProgress({
        event,
        id: 1,
        payload: {
          current: 50,
          total: 0,
          bytes_read: 2 * 1024 * 1024,
          bytes_total: 8 * 1024 * 1024,
        },
      })
    );

    const progress = await screen.findByRole("dialog", {
      name: "正在导入 SQL",
    });
    const bar = within(progress).getByRole("progressbar");
    expect(bar).toHaveAttribute("aria-valuenow", "25");
    expect(progress).toHaveTextContent(
      "已执行 50 条语句（已读取 2.0 MB / 8.0 MB）"
    );

    await act(async () =>
      task.resolve({
        cancelled: true,
        stopped_before_eof: true,
        statements_total: 50,
        statements_ok: 49,
        statements_failed: 1,
        failures: [
          {
            statement_index: 12,
            statement_preview: "INSERT INTO bad VALUES (1)",
            error: "syntax",
          },
        ],
        elapsed_ms: 120,
      })
    );

    const container = expectNotice("导入已中断");
    expect(container).toHaveTextContent(
      "已处理 50 条（文件未读完），成功 49，失败 1，耗时 120ms"
    );
    expect(container).not.toHaveTextContent("未执行 0");
  });

  it("连接配置跳过高危语句确认时直接进入导入确认而不额外扫描整文件", async () => {
    const skipConn: ActiveConnection = {
      ...mockActiveConnection,
      config: {
        ...mockActiveConnection.config,
        skip_dangerous_sql_confirm: true,
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-1": skipConn },
      activeConnId: "conn-1",
      activeConnection: skipConn,
    });

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    await clickImport();

    await waitFor(() =>
      expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1)
    );
    expect(mockPreviewSqlFileImport).not.toHaveBeenCalled();
  });
});
