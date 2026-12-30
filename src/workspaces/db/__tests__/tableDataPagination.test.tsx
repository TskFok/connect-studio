import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  screen,
  act,
  fireEvent,
  waitFor,
} from "@testing-library/react";
import { TableData } from "../components/table/TableData";
import { resetTableSlotHeightModuleCacheForTests } from "../components/table/tableDataUtils";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";
import { useTableColumnSettingsStore } from "../stores/tableColumnSettingsStore";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import * as api from "../services/tauriCommands";
import { renderToaster } from "./renderToaster";

vi.mock("../services/tauriCommands", () => ({
  queryTableData: vi.fn(),
  queryTableCount: vi.fn(),
  cancelTableQuery: vi.fn(),
  queryFullRows: vi.fn(),
  insertRow: vi.fn(),
  updateRow: vi.fn(),
  deleteRows: vi.fn(),
  getTableColumnSettings: vi.fn(),
  saveTableColumnSettings: vi.fn(),
  deleteTableColumnSettings: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn().mockResolvedValue(undefined),
}));

const mockActiveConnection = {
  connId: "conn-1",
  config: {
    id: "saved-conn-1",
    name: "测试连接",
    host: "localhost",
    port: 3306,
    username: "root",
  },
};

const usersStructure = [
  {
    name: "id",
    column_type: "bigint",
    nullable: false,
    key: "PRI",
    default_value: null,
    extra: "",
    comment: "",
  },
];

const usersSnapshot = {
  columns: ["id"],
  rows: [[1]],
  total: 100,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataError: null,
  executionTime: 10,
  lastSelectColumns: undefined,
};

const refreshedUsers = {
  columns: ["id"],
  rows: [[2]],
  total: 0,
  execution_time_ms: 1,
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resolvePromise) => {
    resolve = resolvePromise;
  });
  return { promise, resolve };
}

function seedStores(
  overrides: Partial<ReturnType<typeof useTableDataStore.getState>> = {}
) {
  useConnectionStore.setState({
    savedConnections: [],
    activeConnections: { "conn-1": mockActiveConnection },
    activeConnId: "conn-1",
    activeConnection: mockActiveConnection,
    loading: false,
    error: null,
    showConnectionForm: false,
    editingConnection: null,
  });

  useDatabaseStore.getState().reset();
  useDatabaseStore.setState({
    activeConnId: "conn-1",
    selectedDatabase: "mydb",
    selectedTable: "users",
    tableStructure: usersStructure,
    selectedTableInfo: {
      name: "users",
      table_type: "TABLE",
      engine: "InnoDB",
      rows: 1,
      data_length: 0,
      index_length: null,
      comment: "",
    },
    tableContentActiveTab: "data",
  });

  useTableDataStore.getState().reset();
  useTableDataStore.setState({
    activeTableKey: "conn-1|mydb|users",
    tableDataCache: { "conn-1|mydb|users": usersSnapshot },
    countCache: { "conn-1|mydb|users|": 100 },
    columns: usersSnapshot.columns,
    rows: usersSnapshot.rows,
    total: usersSnapshot.total,
    page: usersSnapshot.page,
    pageSize: usersSnapshot.pageSize,
    sortFields: usersSnapshot.sortFields,
    whereClause: usersSnapshot.whereClause,
    filterRows: usersSnapshot.filterRows,
    dataLoading: false,
    totalCountLoading: false,
    totalCountStale: false,
    dataError: usersSnapshot.dataError,
    executionTime: usersSnapshot.executionTime,
    lastSelectColumns: usersSnapshot.lastSelectColumns,
    _filterTrigger: 0,
    ...overrides,
  });

  useTableColumnSettingsStore.setState({ settings: {} });
}

const clickButton = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));

describe("TableData 分页栏", () => {
  const resizeObserverBeforeTest = globalThis.ResizeObserver;
  const { setPage: originalSetPage, setPageSize: originalSetPageSize } =
    useTableDataStore.getState();

  beforeEach(() => {
    renderToaster();
    vi.resetAllMocks();
    vi.mocked(api.cancelTableQuery).mockResolvedValue(true);
    vi.mocked(writeText).mockResolvedValue(undefined);
    useTableDataStore.setState({
      setPage: originalSetPage,
      setPageSize: originalSetPageSize,
    });
    localStorage.clear();

    globalThis.ResizeObserver = class {
      observe = vi.fn();
      unobserve = vi.fn();
      disconnect = vi.fn();
      constructor(_cb: ResizeObserverCallback) {}
    } as unknown as typeof ResizeObserver;

    if (!window.matchMedia) {
      vi.stubGlobal("matchMedia", () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: vi.fn(),
        removeListener: vi.fn(),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        dispatchEvent: vi.fn(),
      }));
    }

    vi.spyOn(window, "getComputedStyle").mockImplementation((elt: Element) => {
      const style =
        elt instanceof HTMLElement ? elt.style : ({} as CSSStyleDeclaration);
      return {
        ...style,
        getPropertyValue: vi.fn(() => ""),
      } as CSSStyleDeclaration;
    });
  });

  afterEach(() => {
    useTableDataStore.setState({
      setPage: originalSetPage,
      setPageSize: originalSetPageSize,
    });
    globalThis.ResizeObserver = resizeObserverBeforeTest;
    resetTableSlotHeightModuleCacheForTests();
    vi.restoreAllMocks();
  });

  it("totalCountStale 时应显示总数可能已变化提示", () => {
    seedStores({
      totalCountStale: true,
      tableDataCache: {
        "conn-1|mydb|users": { ...usersSnapshot, totalCountStale: true },
      },
    });
    render(<TableData />);
    expect(
      screen.getByText("总数可能已变化，点击刷新分页更新")
    ).toBeInTheDocument();
  });

  it("totalCountLoading 时应显示正在统计行数", async () => {
    seedStores();
    render(<TableData />);
    await act(async () => {
      useTableDataStore.setState({ totalCountLoading: true });
    });
    expect(screen.getByText("正在统计行数…")).toBeInTheDocument();
  });

  it("统计失败时显示总数未知而不是 0，仍可翻页，并能重新统计", async () => {
    seedStores({ tableDataCache: {}, countCache: {} });
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.mocked(api.queryTableData).mockResolvedValue({
      ...refreshedUsers,
      rows: Array.from({ length: 50 }, (_, i) => [i + 1]),
    });
    vi.mocked(api.queryTableCount).mockRejectedValueOnce("timeout");
    render(<TableData />);

    expect(
      await screen.findByText("总行数未知，点击刷新分页重新统计")
    ).toBeInTheDocument();
    expect(screen.getByText("总数未知")).toBeInTheDocument();
    expect(screen.queryByText("共 0 行")).toBeNull();
    expect(screen.queryByText(/共 0 页/)).toBeNull();
    // 本页已满，后面可能还有数据。
    expect(screen.getByRole("button", { name: "下一页" })).toBeEnabled();

    vi.mocked(api.queryTableCount).mockResolvedValueOnce(5000);
    clickButton("刷新分页");
    expect(await screen.findByText("共 5,000 行")).toBeInTheDocument();
    expect(screen.queryByText(/总行数未知/)).toBeNull();
  });

  it("总数未知且本页未满时，不能继续向后翻页", () => {
    seedStores({
      page: 3,
      total: 0,
      totalCountUnknown: true,
      tableDataCache: {
        "conn-1|mydb|users": {
          ...usersSnapshot,
          page: 3,
          total: 0,
          totalCountUnknown: true,
        },
      },
    });
    render(<TableData />);
    expect(screen.getByRole("button", { name: "第 3 页" })).toHaveAttribute(
      "aria-current",
      "page"
    );
    expect(screen.getByRole("button", { name: "上一页" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "下一页" })).toBeDisabled();
  });

  it("首次统计时主动中断，显示总数未知且不提示失败", async () => {
    seedStores({ tableDataCache: {}, countCache: {} });
    vi.mocked(api.queryTableData).mockResolvedValue(refreshedUsers);
    vi.mocked(api.queryTableCount).mockReturnValue(new Promise(() => {}));
    render(<TableData />);
    fireEvent.click(await screen.findByRole("button", { name: "刷新数据" }));
    await waitFor(() =>
      expect(useTableDataStore.getState().rows).toEqual([[2]])
    );
    fireEvent.click(screen.getByRole("button", { name: "中断加载" }));
    expect(await screen.findByText("总数未知")).toBeInTheDocument();
    expect(screen.queryByText(/失败/)).toBeNull();
  });

  it("刷新分页失败时保留总数并提示可能不准", async () => {
    seedStores();
    vi.spyOn(console, "error").mockImplementation(() => {});
    vi.mocked(api.queryTableCount).mockRejectedValueOnce("timeout");
    render(<TableData />);
    clickButton("刷新分页");
    expect(await screen.findByText("刷新分页失败")).toBeInTheDocument();
    expect(screen.getByText("共 100 行")).toBeInTheDocument();
    expect(
      screen.getByText("总数可能已变化，点击刷新分页更新")
    ).toBeInTheDocument();
  });

  it("上一页和下一页标记导航方向，数字页跳转保持 OFFSET", () => {
    const setPage = vi.fn();
    const snapshot = { ...usersSnapshot, page: 2, total: 500 };
    seedStores({
      page: 2,
      total: 500,
      setPage,
      tableDataCache: { "conn-1|mydb|users": snapshot },
    });
    render(<TableData />);
    clickButton("下一页");
    expect(setPage).toHaveBeenLastCalledWith(3, "next");
    clickButton("上一页");
    expect(setPage).toHaveBeenLastCalledWith(1, "previous");
    clickButton("第 3 页");
    expect(setPage).toHaveBeenLastCalledWith(3);
    expect(setPage).toHaveBeenCalledTimes(3);

    const jumpInput = screen.getByRole("textbox", { name: "跳至页码" });
    fireEvent.change(jumpInput, { target: { value: "4" } });
    fireEvent.keyDown(jumpInput, { key: "Enter" });
    expect(setPage).toHaveBeenLastCalledWith(4);
    expect(jumpInput).toHaveValue("");

    // 超出范围时跳到最后一页；空输入不跳转。
    fireEvent.change(jumpInput, { target: { value: "999" } });
    fireEvent.keyDown(jumpInput, { key: "Enter" });
    expect(setPage).toHaveBeenLastCalledWith(10);
    fireEvent.keyDown(jumpInput, { key: "Enter" });
    expect(setPage).toHaveBeenCalledTimes(5);
  });

  it("每页行数在有效范围内即时生效，超出范围时离开输入框后收敛", () => {
    const setPageSize = vi.fn();
    seedStores({ setPageSize });
    render(<TableData />);
    const input = screen.getByRole("spinbutton", { name: "每页行数" });
    expect(input).toHaveValue(50);
    fireEvent.change(input, { target: { value: "200" } });
    expect(setPageSize).toHaveBeenLastCalledWith(200);

    setPageSize.mockClear();
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.change(input, { target: { value: "99999" } });
    expect(setPageSize).not.toHaveBeenCalled();
    fireEvent.blur(input);
    expect(setPageSize).toHaveBeenCalledExactlyOnceWith(10000);
    expect(input).toHaveValue(50);
  });

  it("加载期间禁用翻页，避免新页码使用旧边界", async () => {
    const setPage = vi.fn();
    seedStores({ setPage });
    render(<TableData />);
    await act(async () => useTableDataStore.setState({ dataLoading: true }));
    for (const name of ["上一页", "下一页", "第 2 页"]) {
      expect(screen.getByRole("button", { name })).toBeDisabled();
    }
    expect(screen.getByRole("textbox", { name: "跳至页码" })).toBeDisabled();
    clickButton("下一页");
    expect(setPage).not.toHaveBeenCalled();
  });

  it("中断刷新立即结束加载，忽略迟到结果，并允许继续翻页", async () => {
    seedStores();
    const data = deferred<typeof refreshedUsers>();
    const cancellation = deferred<boolean>();
    vi.mocked(api.queryTableData)
      .mockReturnValueOnce(data.promise)
      .mockResolvedValue(refreshedUsers);
    vi.mocked(api.cancelTableQuery).mockReturnValue(cancellation.promise);
    render(<TableData />);

    fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    const cancelButton = await screen.findByRole("button", {
      name: "中断加载",
    });
    expect(useTableDataStore.getState().dataLoading).toBe(true);
    fireEvent.click(cancelButton);

    expect(useTableDataStore.getState().dataLoading).toBe(false);
    expect(screen.queryByRole("button", { name: "中断加载" })).toBeNull();
    expect(screen.getByRole("button", { name: "刷新数据" })).toBeEnabled();
    await act(async () => {
      data.resolve(refreshedUsers);
      cancellation.resolve(true);
    });
    expect(useTableDataStore.getState().rows).toEqual([[1]]);
    expect(api.queryTableData).toHaveBeenCalledTimes(1);
    expect(await screen.findByText("已中断加载")).toBeInTheDocument();

    clickButton("下一页");
    await waitFor(() =>
      expect(useTableDataStore.getState().rows).toEqual([[2]])
    );
    expect(api.queryTableData).toHaveBeenCalledTimes(2);
  });

  it("中断翻页恢复已加载页且不自动重新查询", async () => {
    seedStores();
    const data = deferred<typeof refreshedUsers>();
    vi.mocked(api.queryTableData).mockReturnValue(data.promise);
    render(<TableData />);

    clickButton("下一页");
    fireEvent.click(await screen.findByRole("button", { name: "中断加载" }));

    await waitFor(() =>
      expect(useTableDataStore.getState().dataLoading).toBe(false)
    );
    expect(useTableDataStore.getState().page).toBe(1);
    expect(useTableDataStore.getState().rows).toEqual([[1]]);
    expect(screen.getByRole("button", { name: "第 1 页" })).toHaveAttribute(
      "aria-current",
      "page"
    );
    await act(async () => data.resolve(refreshedUsers));
    expect(api.queryTableData).toHaveBeenCalledTimes(1);
    expect(useTableDataStore.getState().rows).toEqual([[1]]);
    expect(screen.queryByRole("button", { name: "中断加载" })).toBeNull();
  });

  it("数据已完成但仍在统计行数时可以中断", async () => {
    seedStores();
    const count = deferred<number>();
    vi.mocked(api.queryTableData).mockResolvedValue(refreshedUsers);
    vi.mocked(api.queryTableCount).mockReturnValue(count.promise);
    render(<TableData />);
    act(() => useTableDataStore.setState({ countCache: {} }));

    fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    await waitFor(() =>
      expect(useTableDataStore.getState().dataLoading).toBe(false)
    );
    expect(screen.getByText("正在统计行数…")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "中断加载" }));

    expect(useTableDataStore.getState().totalCountLoading).toBe(false);
    expect(screen.queryByText("正在统计行数…")).toBeNull();
    await act(async () => count.resolve(500));
    expect(useTableDataStore.getState().total).toBe(100);
    expect(useTableDataStore.getState().rows).toEqual([[2]]);
    expect(screen.queryByRole("button", { name: "中断加载" })).toBeNull();
  });

  it("正常加载完成后隐藏中断按钮", async () => {
    seedStores();
    const data = deferred<typeof refreshedUsers>();
    vi.mocked(api.queryTableData).mockReturnValue(data.promise);
    render(<TableData />);

    fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    expect(
      await screen.findByRole("button", { name: "中断加载" })
    ).toBeInTheDocument();
    await act(async () => data.resolve(refreshedUsers));

    expect(useTableDataStore.getState().rows).toEqual([[2]]);
    expect(screen.queryByRole("button", { name: "中断加载" })).toBeNull();
  });

  it("慢查询切到结构再回数据后仍可中断且不重复请求", async () => {
    seedStores();
    const data = deferred<typeof refreshedUsers>();
    vi.mocked(api.queryTableData).mockReturnValue(data.promise);
    render(<TableData />);

    fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    expect(
      await screen.findByRole("button", { name: "中断加载" })
    ).toBeInTheDocument();
    act(() =>
      useDatabaseStore.setState({ tableContentActiveTab: "structure" })
    );
    act(() => useDatabaseStore.setState({ tableContentActiveTab: "data" }));

    expect(useTableDataStore.getState().dataLoading).toBe(true);
    expect(api.queryTableData).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "中断加载" }));
    await act(async () => data.resolve(refreshedUsers));

    expect(useTableDataStore.getState().dataLoading).toBe(false);
    expect(useTableDataStore.getState().rows).toEqual([[1]]);
    expect(api.queryTableData).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("button", { name: "中断加载" })).toBeNull();
  });

  it("中断刷新分页后不显示刷新成功提示", async () => {
    seedStores();
    const count = deferred<number>();
    vi.mocked(api.queryTableCount).mockReturnValue(count.promise);
    render(<TableData />);

    fireEvent.click(screen.getByRole("button", { name: "刷新分页" }));
    fireEvent.click(await screen.findByRole("button", { name: "中断加载" }));
    await act(async () => count.resolve(500));

    expect(useTableDataStore.getState().totalCountLoading).toBe(false);
    expect(useTableDataStore.getState().total).toBe(100);
    expect(screen.queryByText("分页已刷新")).toBeNull();
    expect(api.queryTableData).not.toHaveBeenCalled();
  });

  it("后端中断失败时停止界面加载并展示原因", async () => {
    seedStores();
    const data = deferred<typeof refreshedUsers>();
    vi.mocked(api.queryTableData).mockReturnValue(data.promise);
    vi.mocked(api.cancelTableQuery).mockRejectedValue(new Error("连接已断开"));
    render(<TableData />);

    fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    fireEvent.click(await screen.findByRole("button", { name: "中断加载" }));

    expect(await screen.findByText(/连接已断开/)).toBeInTheDocument();
    expect(screen.queryByText("已中断加载")).toBeNull();
    expect(useTableDataStore.getState().dataLoading).toBe(false);
    await act(async () => data.resolve(refreshedUsers));
    expect(useTableDataStore.getState().rows).toEqual([[1]]);
  });

  it("正在执行写入操作时不显示中断加载按钮", async () => {
    seedStores();
    const mutation = deferred<number>();
    vi.mocked(api.insertRow).mockReturnValue(mutation.promise);
    vi.mocked(api.queryTableData).mockResolvedValue(refreshedUsers);
    render(<TableData />);
    let writing!: Promise<void>;

    act(() => {
      writing = useTableDataStore
        .getState()
        .insertRow("conn-1", "mydb", "users", { id: 2 });
    });

    expect(useTableDataStore.getState().dataLoading).toBe(true);
    expect(screen.queryByRole("button", { name: "中断加载" })).toBeNull();
    await act(async () => {
      mutation.resolve(1);
      await writing;
    });
  });

  it("真实 Store 串联前进、后退和跳页后的继续翻页", async () => {
    seedStores({ total: 150, countCache: { "conn-1|mydb|users|": 150 } });
    vi.mocked(api.queryTableData).mockImplementation(async (...args) => {
      const requestedPage = args[3];
      return {
        columns: ["id"],
        rows: Array.from({ length: 50 }, (_, i) => [
          (requestedPage - 1) * 50 + i + 1,
        ]),
        total: 0,
        execution_time_ms: 1,
        pagination: {
          mode: args[9] ? "keyset" : "offset",
          sort_column: "id",
          sort_order: "ASC",
          next_cursor: `page${requestedPage}-after`,
          previous_cursor: `page${requestedPage}-before`,
        },
        executed_sql: `SELECT * FROM users ORDER BY id LIMIT 50 OFFSET ${(requestedPage - 1) * 50}`,
      };
    });
    await act(async () => {
      await useTableDataStore.getState().loadData("conn-1", "mydb", "users");
    });
    render(<TableData />);

    clickButton("下一页");
    await waitFor(() =>
      expect(useTableDataStore.getState().rows[0]).toEqual([51])
    );
    expect(vi.mocked(api.queryTableData).mock.lastCall?.[9]).toEqual({
      direction: "next",
      cursor: "page1-after",
    });

    clickButton("上一页");
    await waitFor(() =>
      expect(useTableDataStore.getState().rows[0]).toEqual([1])
    );
    expect(vi.mocked(api.queryTableData).mock.lastCall?.[9]).toEqual({
      direction: "previous",
      cursor: "page2-before",
    });

    clickButton("第 2 页");
    await waitFor(() =>
      expect(useTableDataStore.getState().rows[0]).toEqual([51])
    );
    expect(vi.mocked(api.queryTableData).mock.lastCall?.[9]).toBeUndefined();

    clickButton("下一页");
    await waitFor(() =>
      expect(useTableDataStore.getState().rows[0]).toEqual([101])
    );
    expect(vi.mocked(api.queryTableData).mock.lastCall?.[9]).toEqual({
      direction: "next",
      cursor: "page2-after",
    });
    expect(useTableDataStore.getState().page).toBe(3);
    expect(api.queryTableCount).not.toHaveBeenCalled();
  });

  it("无筛选时也能查看并复制后端返回的实际游标 SQL", async () => {
    const executedSql =
      "SELECT * FROM `mydb`.`users` WHERE `id` > 9007199254740993 ORDER BY `id` ASC LIMIT 50";
    seedStores({
      executedSql,
      tableDataCache: {
        "conn-1|mydb|users": { ...usersSnapshot, executedSql },
      },
    });
    render(<TableData />);
    fireEvent.click(screen.getByLabelText("查看当前查询 SQL"));
    expect(screen.getByRole("dialog")).toHaveTextContent(executedSql);
    fireEvent.click(screen.getByRole("button", { name: "复制 SQL" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(executedSql));
  });

  it("筛选按钮显示已启用的条件数", () => {
    const filterRows = [{ column: "id", operator: "=" as const, value: "1" }];
    const filteredSnapshot = {
      ...usersSnapshot,
      whereClause: "`id` = 1",
      filterRows,
    };
    seedStores({
      whereClause: filteredSnapshot.whereClause,
      filterRows,
      tableDataCache: { "conn-1|mydb|users": filteredSnapshot },
    });

    render(<TableData />);
    const filterButton = screen.getByRole("button", { name: "筛选" });
    expect(filterButton.closest(".relative")).toHaveTextContent(/^1$/);
    expect(filterButton.parentElement).toHaveAttribute(
      "title",
      "筛选（已启用 1 条条件）"
    );
  });

  it("提交修改按钮显示待提交数", () => {
    seedStores();
    useTableUiStore.setState({
      pendingChangesCache: {
        "conn-1|mydb|users": {
          'id=1|col="name"': {
            rowKey: 0,
            colName: "name",
            oldValue: "Alice",
            newValue: "Alicia",
            primaryKeys: { id: 1 },
          },
        },
      },
    });

    render(<TableData />);
    const submitButton = screen.getByRole("button", { name: "提交修改" });
    expect(submitButton.closest(".relative")).toHaveTextContent("提交修改1");
  });
});
