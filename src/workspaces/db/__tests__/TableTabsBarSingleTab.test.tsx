import { describe, it, expect, beforeEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { TableTabsBar } from "../components/table/TableTabsBar";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore, emptyConnState } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";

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

describe("TableTabsBar 仅一个表标签时", () => {
  beforeEach(() => {
    useTableDataStore.getState().reset();
    useDatabaseStore.getState().reset();
    useConnectionStore.setState({
      activeConnections: { "conn-1": mockActiveConnection },
      activeConnId: "conn-1",
      activeConnection: mockActiveConnection,
    });
  });

  it("仍渲染顶部标签栏，显示表名且有关闭按钮", () => {
    const solo = {
      ...emptyConnState(),
      openTabs: [{ type: "table" as const, database: "mydb", table: "only_table" }],
      activeTabIndex: 0,
      selectedDatabase: "mydb",
      selectedTable: "only_table",
      tableInfos: {
        "mydb|only_table": {
          name: "only_table",
          table_type: "TABLE",
          engine: "InnoDB",
          rows: 0,
          data_length: 0, index_length: null,
          comment: "",
        },
      },
    };
    useDatabaseStore.setState({
      connectionStates: { "conn-1": solo },
    });
    useDatabaseStore.getState().switchToConnection("conn-1");

    render(<TableTabsBar />);

    expect(screen.getByText("only_table")).toBeInTheDocument();
    expect(screen.getByTitle("关闭")).toBeInTheDocument();
  });

  it("仅一个 SQL 标签时仍有关闭控件", () => {
    const solo = {
      ...emptyConnState(),
      openTabs: [{ type: "sql" as const, id: "sql-tab-a" }],
      activeTabIndex: 0,
    };
    useDatabaseStore.setState({
      connectionStates: { "conn-1": solo },
    });
    useDatabaseStore.getState().switchToConnection("conn-1");

    render(<TableTabsBar />);

    expect(screen.getByText("SQL")).toBeInTheDocument();
    expect(screen.getAllByTitle("关闭").length).toBeGreaterThan(0);
  });
});

describe("TableTabsBar 切换与关闭", () => {
  const table = (name: string) => ({
    type: "table" as const,
    database: "mydb",
    table: name,
  });
  const openNames = () =>
    useDatabaseStore
      .getState()
      .openTabs.map((tab) => (tab.type === "table" ? tab.table : tab.id));
  const activeName = () => openNames()[useDatabaseStore.getState().activeTabIndex];

  beforeEach(() => {
    useTableDataStore.getState().reset();
    useDatabaseStore.getState().reset();
    useConnectionStore.setState({
      activeConnections: { "conn-1": mockActiveConnection },
      activeConnId: "conn-1",
      activeConnection: mockActiveConnection,
    });
    useDatabaseStore.setState({
      connectionStates: {
        "conn-1": {
          ...emptyConnState(),
          openTabs: [
            table("users"),
            table("orders"),
            { type: "sql", id: "sql-1" },
            { type: "sql", id: "sql-2" },
          ],
          activeTabIndex: 0,
          selectedDatabase: "mydb",
          selectedTable: "users",
        },
      },
    });
    useDatabaseStore.getState().switchToConnection("conn-1");
    render(<TableTabsBar />);
  });

  it("点击标签切换，多个 SQL 标签带序号", () => {
    expect(screen.getByRole("tab", { name: "users" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    fireEvent.mouseDown(screen.getByRole("tab", { name: "SQL 2" }));
    expect(useDatabaseStore.getState().activeTabIndex).toBe(3);
  });

  it("关闭按钮只关闭对应标签，不会先切换过去", () => {
    const button = screen.getByRole("button", { name: "关闭 orders" });
    fireEvent.mouseDown(button);
    expect(activeName()).toBe("users");
    fireEvent.click(button);
    expect(openNames()).toEqual(["users", "sql-1", "sql-2"]);
    expect(activeName()).toBe("users");
  });

  it("Shift+点击直接关闭标签并保持当前标签", () => {
    const tab = screen.getByRole("tab", { name: "orders" });
    fireEvent.mouseDown(tab, { shiftKey: true });
    fireEvent.click(tab, { shiftKey: true });
    expect(openNames()).toEqual(["users", "sql-1", "sql-2"]);
    expect(activeName()).toBe("users");
  });

  it("停留在数据库概览时，点击当前标签可返回标签内容", () => {
    act(() => useDatabaseStore.setState({ viewMode: "overview" }));
    const tab = screen.getByRole("tab", { name: "users" });
    fireEvent.mouseDown(tab);
    fireEvent.click(tab);
    expect(useDatabaseStore.getState().viewMode).toBe("tab");
  });
});
