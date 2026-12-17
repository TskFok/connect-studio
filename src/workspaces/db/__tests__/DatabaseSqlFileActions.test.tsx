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
import { Modal } from "antd";
import type { ModalFuncProps } from "antd/es/modal/interface";
import { DatabaseSqlFileActions } from "../components/database/DatabaseSqlFileActions";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useConnectionStore } from "../stores/connectionStore";
import * as api from "../services/tauriCommands";
import type { ActiveConnection, SqlExecuteResult } from "../types";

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

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
  save: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(vi.fn())),
}));

const mockApi = vi.mocked(api);

import { open, save } from "@tauri-apps/plugin-dialog";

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
    vi.spyOn(Modal, "confirm").mockImplementation((opts: ModalFuncProps) => {
      void Promise.resolve().then(() => {
        opts.onOk?.();
        opts.afterClose?.();
      });
      return { destroy: vi.fn(), update: vi.fn() };
    });
    const modalResult = { destroy: vi.fn(), update: vi.fn() };
    vi.spyOn(Modal, "success").mockReturnValue(modalResult);
    vi.spyOn(Modal, "warning").mockReturnValue(modalResult);
    vi.spyOn(Modal, "error").mockReturnValue(modalResult);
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
      failures: [{ statement_index: 2, error: "syntax" }],
      elapsed_ms: 10,
    });
    mockApi.exportDatabaseToFile.mockResolvedValue({
      tables_exported: 1,
      views_exported: 0,
      triggers_exported: 0,
      events_exported: 0,
      insert_rows: 0,
      file_path: "/tmp/export.sql",
      elapsed_ms: 10,
    });
    mockApi.cancelSqlExport.mockResolvedValue(true);
    mockApi.listTables.mockResolvedValue([]);
    mockApi.listDatabases.mockResolvedValue(["mydb"]);
    vi.mocked(open).mockResolvedValue("/tmp/fake.sql" as unknown as string);
    vi.mocked(save).mockResolvedValue("/tmp/export.sql" as unknown as string);
  });

  afterEach(() => {
    Modal.destroyAll();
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

    fireEvent.click(screen.getByRole("button", { name: "导入 SQL 文件" }));

    await waitFor(() => {
      expect(mockApi.importSqlFile).toHaveBeenCalledWith(
        "conn-1",
        "main",
        "/tmp/fake.sql"
      );
    });
    expect(open).toHaveBeenCalledWith({
      multiple: false,
      directory: false,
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

    await waitFor(() => {
      expect(Modal.error).toHaveBeenCalledWith(
        expect.objectContaining({
          content: expect.stringContaining("只读探测连接超时"),
        })
      );
    });
    expect(open).not.toHaveBeenCalled();
    expect(mockPreviewSqlFileImport).not.toHaveBeenCalled();
    expect(Modal.confirm).not.toHaveBeenCalled();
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

  it("开始导入后关闭高危和导入确认框，仅显示正在更新的进度弹窗", async () => {
    vi.mocked(Modal.confirm).mockRestore();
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
        finishImport = () => resolve({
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
    const progress = await screen.findByRole("dialog", { name: "正在导入 SQL" });
    expect(progress).toBeVisible();
    const bar = within(progress).getByRole("progressbar");
    expect(bar).toBeVisible();
    expect(bar).toHaveAttribute("aria-valuenow", "50");
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(Modal.success).not.toHaveBeenCalled();
    expect(importBtn).toBeDisabled();
    fireEvent.click(importBtn);

    await act(async () => finishImport());
    expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1);
    expect(Modal.success).toHaveBeenCalledTimes(1);
    expect(progress).not.toBeInTheDocument();
    expect(importBtn).toBeEnabled();
  });

  it("连续点击只启动一次导入预检，取消选文件后可重试", async () => {
    vi.mocked(open).mockResolvedValueOnce(null);
    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);
    const importBtn = screen.getByRole("button", { name: "导入 SQL 文件" });
    fireEvent.click(importBtn);
    fireEvent.click(importBtn);
    await waitFor(() => expect(open).toHaveBeenCalledTimes(1));
    expect(mockPreviewSqlFileImport).not.toHaveBeenCalled();

    fireEvent.click(importBtn);
    await waitFor(() => expect(mockApi.importSqlFile).toHaveBeenCalledTimes(1));
    expect(open).toHaveBeenCalledTimes(2);
  });

  it("导入结束后（含部分失败）会刷新当前库表列表并刷新连接视图", async () => {
    const loadTablesSpy = vi.spyOn(useDatabaseStore.getState(), "loadTables");
    const refreshSpy = vi.spyOn(useDatabaseStore.getState(), "refresh");

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);

    const importBtn = screen.getAllByRole("button")[0];
    fireEvent.click(importBtn);

    await waitFor(() => {
      expect(mockApi.importSqlFile).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "/tmp/fake.sql"
      );
    });

    await waitFor(() => {
      expect(loadTablesSpy).toHaveBeenCalledWith("conn-1", "mydb");
      expect(refreshSpy).toHaveBeenCalledWith("conn-1");
    });
    Modal.destroyAll();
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
    vi.mocked(Modal.confirm).mockImplementationOnce((opts: ModalFuncProps) => {
      opts.onCancel?.();
      opts.afterClose?.();
      return { destroy: vi.fn(), update: vi.fn() };
    });

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);

    const importBtn = screen.getAllByRole("button")[0];
    fireEvent.click(importBtn);

    await waitFor(() => {
      expect(mockPreviewSqlFileImport).toHaveBeenCalledWith(
        "mysql",
        "/tmp/fake.sql"
      );
    });
    await waitFor(() => {
      expect(mockApi.importSqlFile).not.toHaveBeenCalled();
    });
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

    const exportBtn = screen.getAllByRole("button")[1];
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

    const buttons = screen.getAllByRole("button");
    fireEvent.click(buttons[0]);

    await waitFor(() => {
      expect(mockPreviewSqlFileImport).toHaveBeenCalledWith(
        "clickhouse",
        "/tmp/fake.sql"
      );
    });

    fireEvent.click(buttons[1]);
    expect(screen.getByText(/ClickHouse/)).toBeInTheDocument();
    expect(screen.getByText(/system\.tables/)).toBeInTheDocument();
    expect(screen.getAllByText(/FORMAT Values/).length).toBeGreaterThanOrEqual(
      2
    );
  });

  it("导出进行中可使用同一个 exportId 取消", async () => {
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
    let finishExport: (() => void) | undefined;
    mockApi.exportDatabaseToFile.mockReturnValue(
      new Promise((resolve) => {
        finishExport = () =>
          resolve({
            tables_exported: 1,
            views_exported: 0,
            triggers_exported: 0,
            events_exported: 0,
            insert_rows: 0,
            file_path: "/tmp/export.sql",
            elapsed_ms: 10,
          });
      })
    );

    render(<DatabaseSqlFileActions connId="conn-1" database="mydb" />);

    fireEvent.click(screen.getAllByRole("button")[1]);
    fireEvent.click(screen.getByRole("button", { name: "选择保存路径" }));

    await waitFor(() => {
      expect(mockApi.exportDatabaseToFile).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "/tmp/export.sql",
        false,
        100_000,
        expect.any(String),
        undefined
      );
    });
    const exportId = mockApi.exportDatabaseToFile.mock.calls[0]?.[5];

    fireEvent.click(screen.getByRole("button", { name: "取消导出" }));

    await waitFor(() => {
      expect(mockApi.cancelSqlExport).toHaveBeenCalledWith(exportId);
    });

    finishExport?.();
  });
});
