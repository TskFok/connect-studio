import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { getRuntimeInfo } from "../workspaces/db/services/tauriCommands";
import { useConnectionStore } from "../workspaces/db/stores/connectionStore";
import { useDatabaseStore } from "../workspaces/db/stores/databaseStore";
import { useTableUiStore } from "../workspaces/db/stores/tableUiStore";
import { fakeView } from "./testing/fakeView";
import { renderShell } from "./testing/renderShell";

/* 在完整外壳中使用真实的数据库工作台，检查切换和其他工作台出错都不会丢失未保存的内容。 */

const editor = vi.hoisted(() => ({ mounts: 0, unmounts: 0 }));

function Breakable() {
  const [broken, setBroken] = useState(false);
  if (broken) throw new Error("出错");
  return <button type="button" onClick={() => setBroken(true)}>使 Redis 出错</button>;
}

vi.mock("./redis", () => ({
  RedisView: fakeView({ handle: () => ({ toggleSidebar: () => undefined }), children: <Breakable /> }),
}));
vi.mock("../workspaces/db/services/tauriCommands");
vi.mock("../workspaces/db/components/database/DatabaseTree", () => ({ DatabaseTree: () => null }));
vi.mock("../workspaces/db/components/sql/SqlEditorLazy", () => ({
  SqlEditor: function SqlEditor({ tabId }: { tabId: string }) {
    useEffect(() => {
      editor.mounts += 1;
      return () => { editor.unmounts += 1; };
    }, []);
    return <textarea data-testid="sql-editor" aria-label={tabId} />;
  },
}));

afterEach(() => {
  cleanup();
  useConnectionStore.setState(useConnectionStore.getInitialState(), true);
  useDatabaseStore.setState(useDatabaseStore.getInitialState(), true);
  useTableUiStore.setState(useTableUiStore.getInitialState(), true);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("切换工作台、切换主题和 Redis 出错都不影响数据库的 SQL 标签、草稿与未提交编辑", async () => {
  vi.stubGlobal("localStorage", { getItem: () => "light", setItem: vi.fn() });
  vi.spyOn(console, "error").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.mocked(getRuntimeInfo).mockRejectedValue(new Error("没有数据"));
  const connection = {
    connId: "conn-1",
    config: { id: "conn-1", name: "测试", host: "localhost", port: 1, username: "u", database_type: "mysql" as const },
  };
  useConnectionStore.setState({
    activeConnections: { "conn-1": connection }, activeConnId: "conn-1", activeConnection: connection,
  });
  useDatabaseStore.setState({ activeConnId: "conn-1" });
  const database = useDatabaseStore.getState();
  database.openSqlTab("conn-1", "SELECT 1");
  const { openTabs, activeTabIndex } = useDatabaseStore.getState();
  const tabId = openTabs[0]!.type === "sql" ? openTabs[0]!.id : "";
  database.setSqlTabContent("conn-1", tabId, "SELECT 未保存的草稿");
  const change = { rowKey: 0, colName: "name", oldValue: "旧", newValue: "新", primaryKeys: { id: 1 } };
  useTableUiStore.getState().setPendingChange("conn-1", "库", "表", "0:name", change);

  const { shell } = await renderShell({ params: "" });
  const input = await screen.findByTestId<HTMLTextAreaElement>("sql-editor");
  fireEvent.change(input, { target: { value: "SELECT 正在输入" } });

  const select = (id: string) => fireEvent.click(document.querySelector(`#wsNav [data-ws="${id}"]`)!);
  select("redis");
  fireEvent.click(await screen.findByText("使 Redis 出错"));
  await waitFor(() => expect(screen.getByText("Redis工作台遇到了错误")).toBeInTheDocument());
  act(() => shell.setTheme("dark"));
  select("db");
  await act(async () => undefined);

  expect(screen.getByTestId("sql-editor")).toBe(input);
  expect(input.value).toBe("SELECT 正在输入");
  expect(editor).toEqual({ mounts: 1, unmounts: 0 });
  const state = useDatabaseStore.getState();
  expect(state.openTabs).toEqual(openTabs);
  expect(state.activeTabIndex).toBe(activeTabIndex);
  expect(state.sqlTabContents[tabId]).toBe("SELECT 未保存的草稿");
  expect(useTableUiStore.getState().getPendingChangesForTable("conn-1", "库", "表"))
    .toEqual(new Map([["0:name", change]]));
});
