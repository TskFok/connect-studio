import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TableContent } from "../components/table/TableContent";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import type { ColumnInfo, ConnectionConfig, ConnectionInput, TableInfo } from "../types";

vi.mock("../services/tauriCommands");
const mockApi = vi.mocked(api);

const config = (sqlite_path: string): ConnectionConfig => ({
  id: "saved",
  database_type: "sqlite",
  name: "临时库",
  host: "",
  port: 0,
  username: "",
  sqlite_path,
});
const column = (name: string, key = ""): ColumnInfo => ({
  name,
  column_type: "text",
  nullable: true,
  key,
  default_value: null,
  extra: "",
  comment: "",
});
const tableInfo = (name: string): TableInfo => ({
  name,
  table_type: "TABLE",
  engine: null,
  rows: null,
  data_length: null,
  index_length: null,
  comment: "",
});

/** 后端当前连接的文件；两个库有同名的表，但主键列和内容都不同。 */
let file: string;
const isOld = () => file === "/old.db";

const visibleRows = () => useTableDataStore.getState().rows;
const primaryKeys = (table: string) =>
  useDatabaseStore
    .getState()
    .connectionStates.c?.tableStructures[`main|${table}`]?.filter(
      ({ key }) => key === "PRI"
    )
    .map(({ name }) => name);

async function reconnectTo(path: string) {
  await act(async () => {
    const next = config(path);
    const store = useConnectionStore.getState();
    const result = await store.saveConnection({
      ...next,
      password: { action: "clear" },
      ssl_pkcs12_password: { action: "clear" },
    } as ConnectionInput);
    await store.connect(result!.id);
  });
}

describe("换库重连后已打开的表", () => {
  beforeEach(async () => {
    vi.resetAllMocks();
    file = "/old.db";
    let saved = config(file);
    mockApi.saveConnection.mockImplementation(async (next) => {
      saved = config(next.sqlite_path!);
      return { id: "saved", needs_reconnect: true };
    });
    mockApi.listSavedConnections.mockImplementation(async () => [saved]);
    mockApi.getSessionInfoCached.mockResolvedValue({
      grant_write_capable: true,
    } as never);
    mockApi.reconnect.mockImplementation(async () => {
      file = saved.sqlite_path!;
      return { config: saved, change: "target", reconnected: true };
    });
    mockApi.listDatabases.mockResolvedValue(["main"]);
    const tables = ["users", "codes"].map(tableInfo);
    mockApi.listTables.mockResolvedValue(tables);
    mockApi.listTablesBatch.mockResolvedValue([{ database: "main", tables }]);
    mockApi.getTableStructure.mockImplementation(async () =>
      isOld()
        ? [column("id", "PRI"), column("code")]
        : [column("id"), column("code", "PRI")]
    );
    mockApi.queryTableData.mockImplementation(async (_conn, _db, table) => ({
      columns: ["id", "code"],
      rows: [["1", `${isOld() ? "旧" : "新"}-${table}`]],
      total: 1,
      execution_time_ms: 1,
    }));
    mockApi.queryTableCount.mockResolvedValue(1);

    useDatabaseStore.getState().reset();
    useTableDataStore.getState().reset();
    useConnectionStore.setState(useConnectionStore.getInitialState(), true);
    const connection = { connId: "c", config: saved };
    useConnectionStore.setState({
      activeConnections: { c: connection },
      activeConnId: "c",
      activeConnection: connection,
    });
    useDatabaseStore.setState({
      connectionStates: {
        c: { ...emptyConnState(), databases: ["main"], tables: { main: tables } },
      },
    });
    useDatabaseStore.getState().switchToConnection("c");
    useDatabaseStore.getState().openTableTabs("c", [
      { database: "main", table: "codes" },
      { database: "main", table: "users" },
    ]);
    useDatabaseStore.setState({ tableContentActiveTab: "data" });
    render(<TableContent />);
    await waitFor(() => expect(visibleRows()).toEqual([["1", "旧-users"]]));
    // 两张表都打开过，再停在 users。
    for (const table of ["codes", "users"]) {
      await act(() =>
        useDatabaseStore.getState().openOrSwitchToTable("c", "main", table)
      );
      await waitFor(() =>
        expect(visibleRows()).toEqual([["1", `旧-${table}`]])
      );
    }
  });
  afterEach(cleanup);

  it("当前表自动重新加载，并使用新库的主键", async () => {
    await reconnectTo("/new.db");

    await waitFor(() => expect(visibleRows()).toEqual([["1", "新-users"]]));
    expect(primaryKeys("users")).toEqual(["code"]);
    expect(useTableDataStore.getState().dataError).toBeNull();
  });

  it("切换到其他已打开的表时同样重新加载", async () => {
    await reconnectTo("/new.db");
    await act(() =>
      useDatabaseStore.getState().openOrSwitchToTable("c", "main", "codes")
    );

    await waitFor(() => expect(visibleRows()).toEqual([["1", "新-codes"]]));
    expect(primaryKeys("codes")).toEqual(["code"]);
  });

  it("新库读取失败时不再显示旧库的行", async () => {
    mockApi.getTableStructure.mockRejectedValue("no such table");
    mockApi.queryTableData.mockRejectedValue("no such table");

    await reconnectTo("/new.db");

    expect(await screen.findByText("无法加载 main.users")).toBeInTheDocument();
    expect(visibleRows()).toEqual([]);
  });
});
