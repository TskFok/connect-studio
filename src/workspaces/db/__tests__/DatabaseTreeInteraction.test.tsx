import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DatabaseTree } from "../components/database/DatabaseTree";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useFavoriteStore } from "../stores/favoriteStore";
import type { TableInfo } from "../types";

vi.mock("../services/tauriCommands");

function table(name: string): TableInfo {
  return {
    name,
    table_type: "TABLE",
    engine: "InnoDB",
    rows: 1,
    data_length: null,
    index_length: null,
    comment: "",
  };
}

const nodes = () =>
  screen.getAllByRole("treeitem").map((node) => node.textContent);
const tree = () => screen.getByRole("tree");
const activeNode = () =>
  document.getElementById(tree().getAttribute("aria-activedescendant")!)
    ?.textContent;

describe("DatabaseTree 交互", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(api.getTableStructure).mockResolvedValue([]);
    vi.mocked(api.listTables).mockResolvedValue([table("logs")]);
    useFavoriteStore.setState({ favorites: [] });
    const connection = {
      connId: "mysql-1",
      config: {
        id: "mysql-profile",
        name: "MySQL",
        host: "localhost",
        port: 3306,
        username: "root",
        database_type: "mysql" as const,
      },
    };
    useConnectionStore.setState({
      activeConnections: { "mysql-1": connection },
      activeConnId: "mysql-1",
      activeConnection: connection,
    });
    useDatabaseStore.getState().reset();
    useDatabaseStore.setState({
      connectionStates: {
        "mysql-1": {
          ...emptyConnState(),
          databases: ["app", "audit"],
          tables: { app: [table("users"), table("orders")] },
          expandedKeys: ["db:app"],
        },
      },
    });
    useDatabaseStore.getState().switchToConnection("mysql-1");
  });

  it("展开未加载的数据库时加载表列表，失败后不反复请求", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.mocked(api.listTables).mockRejectedValueOnce(new Error("超时"));
    render(<DatabaseTree />);
    expect(api.listTables).not.toHaveBeenCalled();

    const expand = () => fireEvent.click(screen.getByTitle("展开"));
    await act(async () => expand());
    expect(api.listTables).toHaveBeenCalledTimes(1);
    expect(api.listTables).toHaveBeenCalledWith("mysql-1", "audit");

    // 收起后重新展开可以重试。
    fireEvent.click(screen.getAllByTitle("收起")[1]!);
    await act(async () => expand());
    expect(api.listTables).toHaveBeenCalledTimes(2);
    expect(await screen.findByText("logs")).toBeInTheDocument();
  });

  it("方向键移动、展开与收起，回车打开表", async () => {
    render(<DatabaseTree />);
    const press = (key: string) => fireEvent.keyDown(tree(), { key });
    expect(nodes()).toEqual(["app", "orders", "users", "audit"]);

    press("ArrowDown");
    press("ArrowDown");
    expect(activeNode()).toBe("users");
    await act(async () => press("Enter"));
    expect(useDatabaseStore.getState().selectedTable).toBe("users");

    press("ArrowLeft");
    expect(activeNode()).toBe("app");
    press("ArrowLeft");
    expect(nodes()).toEqual(["app", "audit"]);
    press("ArrowRight");
    expect(nodes()).toEqual(["app", "orders", "users", "audit"]);
    press("End");
    expect(activeNode()).toBe("audit");
  });

  it("按库名或表名筛选，并可清空", () => {
    render(<DatabaseTree />);
    fireEvent.change(screen.getByRole("textbox", { name: "筛选数据库或表" }), {
      target: { value: "user" },
    });
    expect(nodes()).toEqual(["app", "users"]);
    expect(screen.getByText("匹配 1 / 2")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "清空搜索内容" }));
    expect(nodes()).toHaveLength(4);
  });

  it("Shift+点击已打开的表时关闭它的标签", async () => {
    render(<DatabaseTree />);
    await act(async () => fireEvent.click(screen.getByText("users")));
    expect(useDatabaseStore.getState().openTabs).toHaveLength(1);
    await act(async () =>
      fireEvent.click(screen.getByText("users"), { shiftKey: true })
    );
    expect(useDatabaseStore.getState().openTabs).toHaveLength(0);
  });

  it("右键数据库可打开编辑弹窗", async () => {
    vi.mocked(api.getDatabaseInfo).mockResolvedValue({
      name: "audit",
      character_set: "utf8mb3",
      collation: "utf8mb3_general_ci",
    });
    render(<DatabaseTree />);
    fireEvent.contextMenu(screen.getByRole("treeitem", { name: "audit" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "编辑数据库" }));

    expect(
      await screen.findByRole("dialog", { name: "编辑数据库 - audit" })
    ).toBeInTheDocument();
    // 不在常用列表中的字符集也应原样显示。
    await waitFor(() =>
      expect(screen.getByRole("combobox", { name: "字符集" })).toHaveTextContent(
        "utf8mb3"
      )
    );
  });
});
