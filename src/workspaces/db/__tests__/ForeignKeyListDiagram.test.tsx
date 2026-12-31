import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { act, screen, fireEvent, waitFor, within } from "@testing-library/react";
import { render } from "../../../test/renderWithQueries";
import { ForeignKeyList } from "../components/foreignKey/ForeignKeyList";
import { useDatabaseStore } from "../stores/databaseStore";
import { useConnectionStore } from "../stores/connectionStore";
import * as api from "../services/tauriCommands";
import { isConnectionGloballyReadOnly } from "../utils/sqlFileIoUi";
import { subscribeSqlCompletionInvalidation } from "../utils/sqlCompletionInvalidation";
import type { SqlCompletionInvalidation } from "../utils/sqlCompletionInvalidation";
import { renderToaster } from "./renderToaster";
import { openMenu } from "../../../test/selectOption";

vi.mock("../services/tauriCommands", () => ({
  listForeignKeys: vi.fn().mockResolvedValue([]),
  addForeignKey: vi.fn().mockResolvedValue(undefined),
  dropForeignKey: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../utils/sqlFileIoUi", () => ({
  isConnectionGloballyReadOnly: vi.fn().mockResolvedValue(false),
}));

const mockActiveConnection = {
  connId: "conn-1",
  config: {
    id: "conn-1",
    name: "测试连接",
    host: "localhost",
    port: 3306,
    username: "root",
  },
};

const mockPostgresConnection = {
  connId: "conn-1",
  config: {
    id: "conn-1",
    name: "PostgreSQL",
    host: "localhost",
    port: 5432,
    username: "postgres",
    database_type: "postgres" as const,
  },
};

const mockSqlServerConnection = {
  connId: "conn-1",
  config: {
    id: "conn-1",
    name: "SQL Server",
    host: "localhost",
    port: 1433,
    username: "sa",
    database_type: "sqlserver" as const,
  },
};

describe("ForeignKeyList 关系图", () => {
  let consoleErrorSpy: ReturnType<typeof vi.spyOn>;
  let events: SqlCompletionInvalidation[];
  let unsubscribe: () => void;

  beforeEach(() => {
    renderToaster();
    consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => {});

    vi.mocked(api.listForeignKeys).mockClear();
    vi.mocked(api.listForeignKeys).mockResolvedValue([]);
    vi.mocked(api.addForeignKey).mockReset().mockResolvedValue(undefined);
    vi.mocked(api.dropForeignKey).mockReset().mockResolvedValue(undefined);
    events = [];
    unsubscribe = subscribeSqlCompletionInvalidation((event) =>
      events.push(event)
    );
    vi.mocked(isConnectionGloballyReadOnly).mockClear();
    vi.mocked(isConnectionGloballyReadOnly).mockResolvedValue(false);

    useDatabaseStore.getState().reset();
    useConnectionStore.setState({
      activeConnections: { "conn-1": mockActiveConnection },
      activeConnId: "conn-1",
      activeConnection: mockActiveConnection,
    });
    useDatabaseStore.setState({
      activeConnId: "conn-1",
      selectedDatabase: "mydb",
      selectedTable: "orders",
      tableStructure: [
        {
          name: "id",
          column_type: "int",
          nullable: false,
          key: "PRI",
          default_value: null,
          extra: "",
          comment: "",
        },
      ],
      tableContentActiveTab: "foreignKeys",
    });
  });

  afterEach(() => {
    unsubscribe();
    const actWarnings = consoleErrorSpy.mock.calls.filter((call: unknown[]) =>
      String(call[0]).includes("not wrapped in act")
    );
    vi.restoreAllMocks();
    expect(actWarnings).toHaveLength(0);
  });

  const crossSchemaForeignKey = {
    constraint_name: "fk_orders_user",
    direction: "outgoing",
    table_schema: "sales",
    table_name: "orders",
    column_names: ["user_id"],
    referenced_table_schema: "auth",
    referenced_table_name: "users",
    referenced_column_names: ["id"],
    update_rule: "NO ACTION",
    delete_rule: "CASCADE",
  };

  it("SQLite 只展示外键，不提供新增和删除入口", async () => {
    const connection = {
      ...mockActiveConnection,
      config: {
        ...mockActiveConnection.config,
        database_type: "sqlite" as const,
      },
    };
    useConnectionStore.setState({
      activeConnections: { "conn-1": connection },
      activeConnection: connection,
    });
    vi.mocked(api.listForeignKeys).mockResolvedValue([crossSchemaForeignKey]);
    render(<ForeignKeyList />);

    expect(await screen.findByText("fk_orders_user")).toBeInTheDocument();
    expect(
      screen.getByText(
        "SQLite 外键可在此查看；新增或删除外键需要通过重建表结构完成。"
      )
    ).toBeInTheDocument();
    expect(screen.queryByText("添加外键向导")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /^删除外键/ })
    ).not.toBeInTheDocument();
  });

  async function submitCrossSchemaForeignKeyWizard() {
    fireEvent.click(screen.getByText("添加外键向导"));
    const dialog = await screen.findByRole("dialog", {
      name: "添加外键（向导）",
    });
    fireEvent.change(within(dialog).getByLabelText("约束名"), {
      target: { value: "fk_orders_user" },
    });
    openMenu(within(dialog).getByLabelText("本表列（顺序与引用列对应）"));
    fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: "id" }));
    fireEvent.change(within(dialog).getByLabelText("被引用表"), {
      target: { value: "auth.users" },
    });
    fireEvent.change(
      within(dialog).getByLabelText("引用列（逗号分隔，顺序与上面一致）"),
      {
        target: { value: "id" },
      }
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "生成并确认" }));
    const confirm = await screen.findByRole("dialog", {
      name: "确认执行以下 DDL？",
    });
    expect(confirm).toHaveTextContent("ADD CONSTRAINT");
    expect(api.addForeignKey).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(within(confirm).getByRole("button", { name: "执行" }));
    });
  }

  it("跨 schema 添加外键成功后广播整个连接的 schema 失效", async () => {
    useDatabaseStore.setState({ selectedDatabase: "sales" });
    await renderLoadedForeignKeyList();
    await submitCrossSchemaForeignKeyWizard();
    await screen.findByText("外键已添加");
    expect(api.addForeignKey).toHaveBeenCalledWith(
      "conn-1",
      "sales",
      "orders",
      {
        constraint_name: "fk_orders_user",
        columns: ["id"],
        referenced_table: "auth.users",
        referenced_columns: ["id"],
        on_update: "RESTRICT",
        on_delete: "RESTRICT",
      }
    );
    expect(events).toEqual([{ connId: "conn-1", reason: "schema-change" }]);
  });

  it("跨 schema 添加外键失败时不广播失效", async () => {
    useDatabaseStore.setState({ selectedDatabase: "sales" });
    vi.mocked(api.addForeignKey).mockRejectedValue(new Error("denied"));
    await renderLoadedForeignKeyList();
    await submitCrossSchemaForeignKeyWizard();
    await screen.findByText(/执行失败: Error: denied/);
    expect(
      screen.getByRole("dialog", { name: "确认执行以下 DDL？" })
    ).toBeInTheDocument();
    expect(events).toEqual([]);
  });

  it("跨 schema 删除外键成功后广播整个连接的 schema 失效", async () => {
    vi.mocked(api.listForeignKeys).mockResolvedValue([crossSchemaForeignKey]);
    useDatabaseStore.setState({ selectedDatabase: "sales" });
    await act(async () => {
      render(<ForeignKeyList />);
    });
    await screen.findByText("fk_orders_user");
    fireEvent.click(
      screen.getByRole("button", { name: "删除外键 fk_orders_user" })
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "删除" }));
    });
    await waitFor(() =>
      expect(api.dropForeignKey).toHaveBeenCalledWith(
        "conn-1",
        "sales",
        "orders",
        "fk_orders_user"
      )
    );
    await waitFor(() =>
      expect(events).toEqual([{ connId: "conn-1", reason: "schema-change" }])
    );
  });

  it("跨 schema 删除外键失败时不广播失效", async () => {
    vi.mocked(api.listForeignKeys).mockResolvedValue([crossSchemaForeignKey]);
    vi.mocked(api.dropForeignKey).mockRejectedValue(new Error("denied"));
    useDatabaseStore.setState({ selectedDatabase: "sales" });
    await act(async () => {
      render(<ForeignKeyList />);
    });
    await screen.findByText("fk_orders_user");
    fireEvent.click(
      screen.getByRole("button", { name: "删除外键 fk_orders_user" })
    );
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "删除" }));
    });
    await screen.findByText(/删除失败: Error: denied/);
    expect(events).toEqual([]);
  });

  async function renderLoadedForeignKeyList() {
    await act(async () => {
      render(<ForeignKeyList />);
    });
    await waitFor(() => expect(api.listForeignKeys).toHaveBeenCalledTimes(1));
  }

  it("关系图默认折叠，展开后显示关系图", async () => {
    await renderLoadedForeignKeyList();

    expect(screen.queryByTestId("fk-diagram")).not.toBeInTheDocument();
    expect(screen.getByText("外键列表")).toBeInTheDocument();

    fireEvent.click(screen.getByText("关系图"));

    expect(screen.getByTestId("fk-diagram")).toHaveTextContent("无外键关联");
  });

  it("展开关系图后外键列表仍可见且关系图区域可内部滚动", async () => {
    await renderLoadedForeignKeyList();

    fireEvent.click(screen.getByText("关系图"));

    const section = screen.getByTestId("fk-diagram-section");
    expect(section).toHaveClass("foreign-key-diagram-section--expanded");
    expect(section).toBeVisible();
    expect(screen.getByText("外键列表")).toBeVisible();
  });

  it("PostgreSQL 外键页按数据库类型做只读探测并使用中立错误文案", async () => {
    useConnectionStore.setState({
      activeConnections: { "conn-1": mockPostgresConnection },
      activeConnId: "conn-1",
      activeConnection: mockPostgresConnection,
    });

    await renderLoadedForeignKeyList();

    await waitFor(() =>
      expect(isConnectionGloballyReadOnly).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "postgres"
      )
    );

    fireEvent.click(screen.getByText("添加外键向导"));

    expect(screen.getByText(/数据库会返回具体错误/)).toBeInTheDocument();
    expect(screen.queryByText(/MySQL 会返回具体错误/)).not.toBeInTheDocument();
  });

  it("SQL Server 删除外键确认文案使用 DROP CONSTRAINT 术语", async () => {
    useConnectionStore.setState({
      activeConnections: { "conn-1": mockSqlServerConnection },
      activeConnId: "conn-1",
      activeConnection: mockSqlServerConnection,
    });
    vi.mocked(api.listForeignKeys).mockResolvedValue([
      {
        constraint_name: "fk_orders_user",
        direction: "outgoing",
        table_schema: "dbo",
        table_name: "orders",
        column_names: ["user_id"],
        referenced_table_schema: "dbo",
        referenced_table_name: "users",
        referenced_column_names: ["id"],
        update_rule: "NO ACTION",
        delete_rule: "CASCADE",
      },
    ]);

    await act(async () => {
      render(<ForeignKeyList />);
    });
    await waitFor(() =>
      expect(screen.getByText("fk_orders_user")).toBeInTheDocument()
    );

    fireEvent.click(
      screen.getByRole("button", { name: "删除外键 fk_orders_user" })
    );

    expect(await screen.findByText(/DROP CONSTRAINT/)).toBeInTheDocument();
    expect(screen.queryByText(/DROP FOREIGN KEY/)).not.toBeInTheDocument();
  });
});
