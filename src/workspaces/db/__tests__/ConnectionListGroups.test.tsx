import {
  fireEvent,
  render,
  screen,
  within,
  act,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ConnectionList } from "../components/connection/ConnectionList";
import { DbConnectionHub } from "../components/connection/DbConnectionHub";
import { useConnectionStore } from "../stores/connectionStore";
import * as api from "../services/tauriCommands";
import { getSortableGroupSectionStyle } from "../utils/connectionGroups";
import type { ConnectionConfig } from "../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../services/tauriCommands", () => ({
  listSavedConnections: vi.fn().mockResolvedValue([]),
  listConnectionGroups: vi.fn().mockResolvedValue([]),
  getDecryptedConnection: vi.fn(),
  saveConnection: vi.fn(),
  deleteSavedConnection: vi.fn(),
  reorderConnections: vi.fn(),
  createConnectionGroup: vi.fn(),
  renameConnectionGroup: vi.fn(),
  deleteConnectionGroup: vi.fn(),
  setConnectionGroupCollapsed: vi.fn(),
  reorderConnectionGroups: vi.fn(),
  moveConnectionToGroup: vi.fn(),
  testConnection: vi.fn(),
  connect: vi.fn(),
  disconnect: vi.fn(),
  forceDisconnect: vi.fn(),
  pingConnection: vi.fn(),
  getSessionInfo: vi.fn(),
  getSessionInfoCached: vi.fn(),
  invalidateSessionInfoCache: vi.fn(),
}));

vi.mock("../stores/tableDataStore", () => ({
  useTableDataStore: {
    getState: () => ({ removeConnectionCache: vi.fn() }),
  },
}));

vi.mock("../stores/databaseStore", () => ({
  useDatabaseStore: {
    getState: () => ({
      connectionStates: {},
      switchToConnection: vi.fn(),
      removeConnectionState: vi.fn(),
    }),
  },
}));

describe("ConnectionList groups", () => {
  const connections = [
    {
      id: "conn-1",
      name: "Local",
      host: "localhost",
      port: 3306,
      username: "root",
    },
    {
      id: "conn-2",
      name: "Dev",
      host: "dev.mysql",
      port: 3306,
      username: "root",
      group_id: "group-1",
    },
  ];
  const groups = [{ id: "group-1", name: "开发库" }];

  beforeEach(() => {
    vi.mocked(api.listSavedConnections).mockResolvedValue(connections);
    vi.mocked(api.listConnectionGroups).mockResolvedValue(groups);
    useConnectionStore.setState({
      savedConnections: connections,
      connectionGroups: groups,
      activeConnections: {},
      activeConnId: null,
      activeConnection: null,
      loading: false,
      error: null,
      showConnectionForm: false,
      editingConnection: null,
    });
    vi.clearAllMocks();
    vi.mocked(api.listSavedConnections).mockResolvedValue(connections);
    vi.mocked(api.listConnectionGroups).mockResolvedValue(groups);
  });

  it("渲染未分组、自定义组和新建分组入口", () => {
    render(<ConnectionList />);

    expect(screen.getByText("未分组")).toBeInTheDocument();
    expect(screen.getByText("开发库")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "新建分组" })
    ).toBeInTheDocument();
  });

  it("标题栏图标按钮仅显示图标并保留可访问名称", () => {
    render(<ConnectionList />);

    expect(
      screen.queryByRole("button", { name: "导入连接" })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "导出连接" })
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "新建分组" })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "新建连接" })
    ).toBeInTheDocument();
    expect(screen.getByTestId("create-connection-group")).toHaveTextContent("");
    expect(screen.getByTestId("create-connection")).toHaveTextContent("");
  });

  it("连接名称过长时应允许省略", () => {
    const connectionName = "very_long_connection_name_that_must_be_truncated";
    useConnectionStore.setState({
      savedConnections: [{ ...connections[0], name: connectionName }],
      connectionGroups: [],
    });

    render(<ConnectionList />);

    const title = screen.getByText(connectionName);
    expect(title).toHaveClass("truncate", "min-w-0", "flex-1");
    expect(title).toHaveAttribute("title", connectionName);
  });

  it("为当前支持的连接类型渲染数据库类型主图标并保留 SSH 辅助图标", () => {
    const typedConnections: ConnectionConfig[] = [
      {
        id: "mysql",
        name: "MySQL Dev",
        database_type: "mysql",
        host: "mysql.local",
        port: 3306,
        username: "root",
      },
      {
        id: "postgres",
        name: "PostgreSQL SSH",
        database_type: "postgres",
        host: "pg.local",
        port: 5432,
        username: "postgres",
        ssh: {
          host: "jump.local",
          port: 22,
          username: "deploy",
        },
      },
      {
        id: "sqlite",
        name: "SQLite Local",
        database_type: "sqlite",
        host: "",
        port: 0,
        username: "",
        sqlite_path: "/tmp/app.db",
      },
      {
        id: "sqlserver",
        name: "SQL Server Dev",
        database_type: "sqlserver",
        host: "mssql.local",
        port: 1433,
        username: "sa",
      },
      {
        id: "clickhouse",
        name: "ClickHouse Dev",
        database_type: "clickhouse",
        host: "click.local",
        port: 8123,
        username: "default",
      },
    ];
    vi.mocked(api.listSavedConnections).mockResolvedValue(typedConnections);
    useConnectionStore.setState({ savedConnections: typedConnections });

    render(<ConnectionList />);

    expect(screen.getByLabelText("数据库类型：MySQL")).toBeInTheDocument();
    expect(screen.getByLabelText("数据库类型：PostgreSQL")).toBeInTheDocument();
    expect(screen.getByLabelText("数据库类型：SQLite")).toBeInTheDocument();
    expect(screen.getByLabelText("数据库类型：SQL Server")).toBeInTheDocument();
    expect(screen.getByLabelText("数据库类型：ClickHouse")).toBeInTheDocument();
    expect(screen.getByText("PostgreSQL SSH")).toBeInTheDocument();
    expect(screen.getByLabelText("SSH 隧道：PostgreSQL SSH")).toBeInTheDocument();
    expect(screen.queryByText("pg.local:5432")).not.toBeInTheDocument();
    expect(screen.queryByText("SSH: jump.local:22")).not.toBeInTheDocument();
  });

  it("删除分组需要二次确认后才调用 store action", async () => {
    const deleteConnectionGroup = vi.fn().mockResolvedValue(undefined);
    useConnectionStore.setState({ deleteConnectionGroup });
    render(<ConnectionList />);
    await screen.findByText("开发库");

    fireEvent.click(screen.getByTestId("delete-group-group-1"));
    let dialog = screen.getByRole("dialog", { name: "删除分组？" });
    expect(dialog).toHaveTextContent("组内连接会回到未分组");
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(deleteConnectionGroup).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("delete-group-group-1"));
    dialog = screen.getByRole("dialog", { name: "删除分组？" });
    fireEvent.click(within(dialog).getByRole("button", { name: "删除" }));
    expect(deleteConnectionGroup).toHaveBeenCalledExactlyOnceWith("group-1");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each([
    ["连接列表", ConnectionList],
    ["连接首页", DbConnectionHub],
  ])("%s删除连接前二次确认，且点击按钮不会打开连接", async (_name, View) => {
    const deleteSavedConnection = vi.fn().mockResolvedValue(undefined);
    const connect = vi.fn().mockResolvedValue(undefined);
    useConnectionStore.setState({ deleteSavedConnection, connect });
    render(<View />);
    await screen.findByText("开发库");

    fireEvent.click(screen.getByRole("button", { name: "删除 Dev" }));
    const dialog = screen.getByRole("dialog", { name: "删除连接？" });
    expect(dialog).toHaveTextContent("“Dev”");
    expect(deleteSavedConnection).not.toHaveBeenCalled();

    fireEvent.click(within(dialog).getByRole("button", { name: "删除" }));
    expect(deleteSavedConnection).toHaveBeenCalledExactlyOnceWith("conn-2");
    expect(connect).not.toHaveBeenCalled();
  });

  it("新建与重命名分组：名称去除首尾空格，保存期间不重复提交", async () => {
    let finish!: () => void;
    const createConnectionGroup = vi.fn(
      () => new Promise<void>((resolve) => (finish = resolve))
    );
    const renameConnectionGroup = vi.fn().mockResolvedValue(undefined);
    useConnectionStore.setState({
      createConnectionGroup,
      renameConnectionGroup,
    });
    render(<ConnectionList />);
    await screen.findByText("开发库");

    fireEvent.click(screen.getByRole("button", { name: "新建分组" }));
    const input = screen.getByRole("textbox", { name: "分组名称" });
    expect(screen.getByRole("button", { name: "创建" })).toBeDisabled();
    fireEvent.change(input, { target: { value: " 测试库 " } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(createConnectionGroup).toHaveBeenCalledExactlyOnceWith("测试库");
    await act(async () => finish());
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "重命名分组 开发库" }));
    const rename = screen.getByRole("textbox", { name: "分组名称" });
    expect(rename).toHaveValue("开发库");
    fireEvent.change(rename, { target: { value: "预发库" } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "保存" }));
    });
    expect(renameConnectionGroup).toHaveBeenCalledExactlyOnceWith(
      "group-1",
      "预发库"
    );
  });

  it("分组拖动时当前项不缩放且不对 transform 做兜底过渡", () => {
    expect(
      getSortableGroupSectionStyle({
        transform: "translate3d(0px, 40px, 0)",
        transition: undefined,
        isDragging: true,
      })
    ).toMatchObject({
      transform: "translate3d(0px, 40px, 0)",
      transition: "opacity 120ms ease, box-shadow 120ms ease",
      opacity: 0.9,
      zIndex: 2,
      boxShadow: "0 8px 18px rgba(0, 0, 0, 0.16)",
    });

    expect(
      getSortableGroupSectionStyle({
        transform: "translate3d(0px, -36px, 0)",
        transition: "transform 200ms ease",
        isDragging: false,
      })
    ).toMatchObject({
      transform: "translate3d(0px, -36px, 0)",
      transition: "transform 200ms ease",
      opacity: 1,
    });
  });


});
