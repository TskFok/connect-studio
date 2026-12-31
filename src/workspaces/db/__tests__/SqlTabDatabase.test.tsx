import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { OnMount } from "@monaco-editor/react";
import { SqlEditor } from "../components/sql/SqlEditor";
import { useConnectionStore } from "../stores/connectionStore";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import * as api from "../services/tauriCommands";
import { loadSqlCompletionSchema } from "../utils/sqlCompletionSchema";
import { mockSqlScript } from "./mocks/sqlScript";
import { renderToaster } from "./renderToaster";
import { selectOption } from "../../../test/selectOption";

// bug 回归：SQL 标签所选的数据库在切换标签后丢失，SQL 在全局当前库执行。

vi.mock("../services/tauriCommands");
vi.mock("../utils/monacoSetup", () => ({ setupMonacoEditor: () => undefined }));
vi.mock("../utils/sqlCompletionSchema", () => ({
  loadSqlCompletionSchema: vi
    .fn()
    .mockResolvedValue({ databases: [], tables: [], columns: [] }),
}));
vi.mock("@monaco-editor/react", async () => {
  const React = await import("react");
  const monaco = await import("monaco-editor");
  return {
    default: function TestEditor({
      value,
      onMount,
    }: {
      value?: string;
      onMount: OnMount;
    }) {
      const textarea = React.useRef<HTMLTextAreaElement>(null);
      React.useEffect(() => {
        onMount(
          {
            getValue: () => textarea.current?.value ?? "",
            getSelection: () => null,
            getModel: () => null,
            trigger: () => undefined,
            onDidChangeModel: () => ({ dispose: () => undefined }),
            onDidFocusEditorText: () => ({ dispose: () => undefined }),
            onDidBlurEditorText: () => ({ dispose: () => undefined }),
            addAction: () => ({ dispose: () => undefined }),
          } as unknown as Parameters<OnMount>[0],
          monaco
        );
      }, [onMount]);
      return React.createElement("textarea", {
        ref: textarea,
        "aria-label": "SQL 内容",
        ...(value === undefined
          ? { defaultValue: "SELECT 1" }
          : { value, readOnly: true }),
      });
    },
  };
});

const connection = (connId: string) => ({
  connId,
  config: {
    id: connId,
    name: connId,
    host: "localhost",
    port: 3306,
    username: "root",
    database_type: "mysql" as const,
    skip_dangerous_sql_confirm: true,
  },
});

let clock = 1000;
/** 打开 SQL 标签；标签 id 取自毫秒时间，这里保证互不相同。 */
function openSqlTab(connId = "conn-1", sql = "DELETE FROM t"): string {
  vi.spyOn(Date, "now").mockReturnValueOnce(++clock);
  useDatabaseStore.getState().openSqlTab(connId, sql);
  const tab = useDatabaseStore
    .getState()
    .connectionStates[connId].openTabs.at(-1);
  if (tab?.type !== "sql") throw new Error("未创建 SQL 标签");
  return tab.id;
}

const openTable = (database: string) =>
  useDatabaseStore
    .getState()
    .openTableTabs("conn-1", [{ database, table: "t" }]);

function activateConnection(connId: string) {
  useConnectionStore.setState({
    activeConnId: connId,
    activeConnection: connection(connId),
  });
  useDatabaseStore.getState().switchToConnection(connId);
}

const databaseSelect = () =>
  screen.getByRole("combobox", { name: "执行 SQL 的数据库" });
const clickExecute = () =>
  fireEvent.click(screen.getByRole("button", { name: "执行" }));

/** 点击执行，返回后端收到的数据库。 */
async function executedDatabase() {
  const calls = vi.mocked(api.executeSqlScript).mock.calls;
  const before = calls.length;
  clickExecute();
  await waitFor(() => expect(calls).toHaveLength(before + 1));
  await screen.findByRole("button", { name: "执行" });
  return calls[before][1];
}

describe("SQL 标签的数据库", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockSqlScript();
    const result = {
      result_type: "modify",
      columns: null,
      rows: null,
      affected_rows: 1,
      message: "",
      execution_time_ms: 1,
    };
    vi.mocked(api.executeSql).mockResolvedValue(result);
    vi.mocked(api.explainSql).mockResolvedValue(result);
    vi.mocked(api.listTables).mockResolvedValue([]);
    vi.mocked(api.getSqlCompletionForeignKeys).mockResolvedValue({
      status: "ready",
      foreignKeys: [],
    });
    vi.mocked(api.getSessionInfoCached).mockResolvedValue({
      version: "8.0.30",
      hostname: "localhost",
      server_read_only: false,
      grant_write_capable: true,
      max_execution_time_ms: 0,
      time_zone: "SYSTEM",
      database: null,
      default_schema: null,
      connection_id: 1,
    });
    renderToaster();
    useDatabaseStore.getState().reset();
    useDatabaseStore.setState({
      connectionStates: {
        "conn-1": {
          ...emptyConnState(),
          databases: ["dbA", "dbB", "dbC"],
          selectedDatabase: "dbA",
        },
        "conn-2": {
          ...emptyConnState(),
          databases: ["dbA", "dbB", "other"],
          selectedDatabase: "other",
        },
      },
    });
    useConnectionStore.setState({
      activeConnections: {
        "conn-1": connection("conn-1"),
        "conn-2": connection("conn-2"),
      },
    });
    activateConnection("conn-1");
  });

  it("切走打开其他库的表再切回，仍在下拉框所选的库执行", async () => {
    const tabId = openSqlTab();
    const first = render(<SqlEditor tabId={tabId} />);
    await selectOption("执行 SQL 的数据库", "dbB");
    expect(await executedDatabase()).toBe("dbB");
    first.unmount();

    openTable("dbA");
    useDatabaseStore.getState().switchTab("conn-1", 0);
    render(<SqlEditor tabId={tabId} />);

    expect(databaseSelect()).toHaveTextContent("dbB");
    expect(await executedDatabase()).toBe("dbB");
  });

  it("新标签取打开时的当前库，之后不随当前库变化", async () => {
    const tabId = openSqlTab();
    openTable("dbC");
    const laterTabId = openSqlTab();

    const first = render(<SqlEditor tabId={tabId} />);
    expect(await executedDatabase()).toBe("dbA");
    first.unmount();
    render(<SqlEditor tabId={laterTabId} />);
    expect(await executedDatabase()).toBe("dbC");
  });

  it("两个 SQL 标签的选择互不影响", async () => {
    const firstId = openSqlTab();
    const secondId = openSqlTab();
    const first = render(<SqlEditor tabId={firstId} />);
    await selectOption("执行 SQL 的数据库", "dbB");
    first.unmount();
    const second = render(<SqlEditor tabId={secondId} />);
    await selectOption("执行 SQL 的数据库", "dbC");
    second.unmount();

    const again = render(<SqlEditor tabId={firstId} />);
    expect(await executedDatabase()).toBe("dbB");
    again.unmount();
    render(<SqlEditor tabId={secondId} />);
    expect(await executedDatabase()).toBe("dbC");
  });

  it("切换到其他连接再回来，选择不变", async () => {
    const tabId = openSqlTab();
    const first = render(<SqlEditor tabId={tabId} />);
    await selectOption("执行 SQL 的数据库", "dbB");
    first.unmount();

    activateConnection("conn-2");
    const other = render(<SqlEditor tabId={openSqlTab("conn-2")} />);
    expect(await executedDatabase()).toBe("other");
    other.unmount();

    activateConnection("conn-1");
    render(<SqlEditor tabId={tabId} />);
    expect(await executedDatabase()).toBe("dbB");
  });

  it("清除选择后保持不指定，不回退到当前库", async () => {
    const tabId = openSqlTab();
    const first = render(<SqlEditor tabId={tabId} />);
    await selectOption("执行 SQL 的数据库", "不指定数据库");
    first.unmount();

    render(<SqlEditor tabId={tabId} />);
    expect(await executedDatabase()).toBeNull();
  });

  it("EXPLAIN、补全和版本探测使用标签的库", async () => {
    const tabId = openSqlTab();
    const first = render(<SqlEditor tabId={tabId} />);
    await selectOption("执行 SQL 的数据库", "dbB");
    first.unmount();
    openTable("dbC");
    vi.mocked(api.getSessionInfoCached).mockClear();

    render(<SqlEditor tabId={tabId} />);
    fireEvent.click(
      screen.getByRole("button", { name: "EXPLAIN 当前语句或选中内容" })
    );

    await waitFor(() =>
      expect(api.explainSql).toHaveBeenCalledWith(
        "conn-1",
        "dbB",
        "DELETE FROM t",
        false
      )
    );
    expect(vi.mocked(api.getSessionInfoCached).mock.calls).toEqual([
      ["conn-1", "dbB"],
    ]);
    const completionDatabases = vi
      .mocked(loadSqlCompletionSchema)
      .mock.calls.map(([, , database]) => database);
    expect(completionDatabases).not.toContain("dbC");
  });

  describe("所选库失效", () => {
    async function openTabOn(database: string) {
      const tabId = openSqlTab();
      const view = render(<SqlEditor tabId={tabId} />);
      await selectOption("执行 SQL 的数据库", database);
      view.unmount();
      return tabId;
    }

    it("库被删除后保留原选择并拒绝执行和 EXPLAIN，重新选择后恢复", async () => {
      const tabId = await openTabOn("dbB");
      vi.mocked(api.dropDatabase).mockResolvedValue(undefined);
      vi.mocked(api.listDatabases).mockResolvedValue(["dbA", "dbC"]);
      await useDatabaseStore.getState().dropDatabase("conn-1", "dbB");

      render(<SqlEditor tabId={tabId} />);
      expect(databaseSelect()).toHaveTextContent("dbB");
      expect(databaseSelect()).toBeInvalid();
      expect(screen.getByText("所选数据库已不存在")).toBeInTheDocument();
      clickExecute();
      expect(
        await screen.findByText("数据库「dbB」已不存在，请重新选择后再执行")
      ).toBeInTheDocument();
      fireEvent.click(
        screen.getByRole("button", { name: "EXPLAIN 当前语句或选中内容" })
      );
      expect(api.executeSqlScript).not.toHaveBeenCalled();
      expect(api.explainSql).not.toHaveBeenCalled();

      await selectOption("执行 SQL 的数据库", "dbC");
      expect(databaseSelect()).not.toBeInvalid();
      expect(await executedDatabase()).toBe("dbC");
    });

    it("在别处删除的库，刷新列表后同样拒绝执行", async () => {
      const tabId = await openTabOn("dbB");
      vi.mocked(api.listDatabases).mockResolvedValue(["dbA", "dbC"]);
      vi.mocked(api.listTablesBatch).mockResolvedValue([]);
      await useDatabaseStore.getState().refresh("conn-1");

      render(<SqlEditor tabId={tabId} />);
      clickExecute();
      expect(await screen.findByText(/「dbB」已不存在/)).toBeInTheDocument();
      expect(api.executeSqlScript).not.toHaveBeenCalled();
    });

    it("在应用内重命名后标签跟随到新库名，其他标签不变", async () => {
      const tabId = await openTabOn("dbB");
      const otherId = openSqlTab();
      vi.mocked(api.renameDatabase).mockResolvedValue(undefined);
      vi.mocked(api.listDatabases).mockResolvedValue(["dbA", "dbC", "dbNew"]);
      await useDatabaseStore
        .getState()
        .renameDatabase("conn-1", "dbB", "dbNew", "", "");

      const view = render(<SqlEditor tabId={tabId} />);
      expect(await executedDatabase()).toBe("dbNew");
      view.unmount();
      render(<SqlEditor tabId={otherId} />);
      expect(await executedDatabase()).toBe("dbA");
    });

    it("数据库列表未加载时不误判为已删除", async () => {
      const tabId = await openTabOn("dbB");
      vi.mocked(api.listDatabases).mockResolvedValue([]);
      await useDatabaseStore.getState().loadDatabases("conn-1");

      render(<SqlEditor tabId={tabId} />);
      expect(await executedDatabase()).toBe("dbB");
    });
  });

  describe("SQL Server 所选 schema 与账号默认 schema 不同", () => {
    const sessionInfo = (default_schema: string | null) => ({
      version: "16.0",
      hostname: "localhost",
      server_read_only: false,
      grant_write_capable: true,
      max_execution_time_ms: 0,
      time_zone: "+00:00",
      database: "app",
      default_schema,
      connection_id: 1,
    });
    const dialog = () =>
      screen.findByRole("dialog", { name: "所选 schema 不会生效" });
    const explain = () =>
      fireEvent.click(
        screen.getByRole("button", { name: "EXPLAIN 当前语句或选中内容" })
      );

    function openEditor(sql: string) {
      const base = connection("conn-1");
      useConnectionStore.setState({
        activeConnection: {
          ...base,
          config: { ...base.config, database_type: "sqlserver" },
        },
      });
      return render(<SqlEditor tabId={openSqlTab("conn-1", sql)} />);
    }

    beforeEach(() => {
      vi.mocked(api.getSessionInfoCached).mockResolvedValue(sessionInfo("dbo"));
    });

    it("未写 schema 的语句先确认；取消不执行，确认后执行", async () => {
      openEditor("DELETE FROM orders");
      clickExecute();
      const first = await dialog();
      expect(first).toHaveTextContent("默认 schema「dbo」");
      expect(first).toHaveTextContent("dbA.名称");
      expect(within(first).getByRole("listitem")).toHaveTextContent("orders");
      fireEvent.click(within(first).getByRole("button", { name: "取消" }));
      await waitFor(() =>
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      );
      expect(api.executeSqlScript).not.toHaveBeenCalled();

      clickExecute();
      fireEvent.click(
        within(await dialog()).getByRole("button", {
          name: "仍在默认 schema「dbo」中执行",
        })
      );
      await waitFor(() =>
        expect(api.executeSqlScript).toHaveBeenCalledTimes(1)
      );
    });

    it("EXPLAIN 同样先确认", async () => {
      openEditor("SELECT * FROM orders");
      explain();
      await dialog();
      expect(api.explainSql).not.toHaveBeenCalled();
    });

    it("读不到默认 schema 时也先确认", async () => {
      vi.mocked(api.getSessionInfoCached).mockRejectedValue("断开");
      openEditor("DELETE FROM orders");
      clickExecute();
      expect(await dialog()).toHaveTextContent("账号的默认 schema");
      expect(api.executeSqlScript).not.toHaveBeenCalled();
    });

    it.each([
      ["已写 schema", "DELETE FROM dbA.orders", "dbo"],
      ["所选就是默认 schema", "DELETE FROM orders", "dbA"],
    ])("%s时直接执行", async (_, sql, defaultSchema) => {
      vi.mocked(api.getSessionInfoCached).mockResolvedValue(
        sessionInfo(defaultSchema)
      );
      openEditor(sql);
      expect(await executedDatabase()).toBe("dbA");
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });

    it("不指定 schema 时直接执行", async () => {
      openEditor("DELETE FROM orders");
      const select = screen.getByRole("combobox", {
        name: "执行 SQL 的schema",
      });
      expect(select).toHaveTextContent("dbA");
      await selectOption("执行 SQL 的schema", "不指定schema");
      expect(await executedDatabase()).toBeNull();
    });

    it("读取默认 schema 期间再次点击，只执行一次", async () => {
      let resolve!: (info: ReturnType<typeof sessionInfo>) => void;
      vi.mocked(api.getSessionInfoCached).mockReturnValue(
        new Promise((done) => (resolve = done))
      );
      openEditor("DELETE FROM orders");
      clickExecute();
      clickExecute();
      resolve(sessionInfo("dbA"));
      await waitFor(() => expect(api.executeSqlScript).toHaveBeenCalled());
      await screen.findByRole("button", { name: "执行" });
      expect(api.executeSqlScript).toHaveBeenCalledTimes(1);
    });
  });

  it("没有 tabId 时取挂载时的当前库，选择仅在本次挂载内有效", async () => {
    const first = render(<SqlEditor />);
    await selectOption("执行 SQL 的数据库", "dbB");
    expect(await executedDatabase()).toBe("dbB");
    first.unmount();

    render(<SqlEditor />);
    expect(await executedDatabase()).toBe("dbA");
  });
});
