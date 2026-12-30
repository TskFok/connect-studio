import { act, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { DbWorkspace } from "../DbWorkspace";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import { useTableUiStore } from "../stores/tableUiStore";

vi.mock("../services/tauriCommands");
vi.mock("../components/database/DatabaseTree", () => ({
  DatabaseTree: () => null,
}));
vi.mock("../components/sql/SqlEditorLazy", () => ({
  SqlEditor: ({ tabId }: { tabId: string }) => (
    <div data-testid="sql-editor">{tabId}</div>
  ),
}));

it("切到其他工作台再切回，SQL 标签、草稿和未提交的编辑保持不变", async () => {
  const connection = {
    connId: "conn-1",
    config: {
      id: "conn-1",
      name: "测试",
      host: "localhost",
      port: 1,
      username: "u",
      database_type: "mysql" as const,
    },
  };
  useConnectionStore.setState({
    activeConnections: { "conn-1": connection },
    activeConnId: "conn-1",
    activeConnection: connection,
  });
  useDatabaseStore.setState({ activeConnId: "conn-1" });
  const database = useDatabaseStore.getState();
  database.openSqlTab("conn-1", "SELECT 1");
  const { openTabs, activeTabIndex } = useDatabaseStore.getState();
  const tabId = openTabs[0]!.type === "sql" ? openTabs[0]!.id : "";
  database.setSqlTabContent("conn-1", tabId, "SELECT 未保存的草稿");
  const change = {
    rowKey: 0,
    colName: "name",
    oldValue: "旧",
    newValue: "新",
    primaryKeys: { id: 1 },
  };
  useTableUiStore
    .getState()
    .setPendingChange("conn-1", "库", "表", "0:name", change);

  const { rerender } = render(<DbWorkspace active theme="light" />);
  const editor = await screen.findByTestId("sql-editor");
  rerender(<DbWorkspace active={false} theme="light" />);
  rerender(<DbWorkspace active theme="light" />);
  await act(async () => undefined);

  expect(screen.getByTestId("sql-editor")).toBe(editor);
  const state = useDatabaseStore.getState();
  expect(state.openTabs).toEqual(openTabs);
  expect(state.activeTabIndex).toBe(activeTabIndex);
  expect(state.sqlTabContents[tabId]).toBe("SELECT 未保存的草稿");
  expect(
    useTableUiStore.getState().getPendingChangesForTable("conn-1", "库", "表")
  ).toEqual(new Map([["0:name", change]]));
});
