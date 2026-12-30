import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  screen,
  fireEvent,
  waitFor,
  within,
  act,
} from "@testing-library/react";
import { TableData } from "../components/table/TableData";
import { buildPendingChangeKey } from "../components/table/tableDataRowKeys";
import { resetTableSlotHeightModuleCacheForTests } from "../components/table/tableDataUtils";
import { TableContent } from "../components/table/TableContent";
import { useConnectionStore } from "../stores/connectionStore";
import { emptyConnState, useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";
import { useTableColumnSettingsStore } from "../stores/tableColumnSettingsStore";
import { renderToaster } from "./renderToaster";
import * as api from "../services/tauriCommands";

vi.mock("../services/tauriCommands", () => ({
  queryTableData: vi.fn(),
  queryTableCount: vi.fn(),
  queryFullRows: vi.fn(),
  insertRow: vi.fn(),
  updateRow: vi.fn(),
  batchUpdateRows: vi.fn(),
  deleteRows: vi.fn(),
  listDatabases: vi.fn(),
  listTables: vi.fn(),
  getTableStructure: vi.fn(),
  getDatabaseInfo: vi.fn(),
  executeSql: vi.fn(),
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
  getTableColumnSettings: vi.fn(),
  saveTableColumnSettings: vi.fn(),
  deleteTableColumnSettings: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn().mockResolvedValue(undefined),
}));

import { writeText } from "@tauri-apps/plugin-clipboard-manager";

const mockApi = vi.mocked(api);
const mockedWriteText = vi.mocked(writeText);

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
  {
    name: "name",
    column_type: "varchar(255)",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
];

const postsStructure = [
  {
    name: "id",
    column_type: "bigint",
    nullable: false,
    key: "PRI",
    default_value: null,
    extra: "",
    comment: "",
  },
  {
    name: "title",
    column_type: "varchar(255)",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
];

const commentsStructure = [
  {
    name: "content",
    column_type: "text",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
  {
    name: "category",
    column_type: "varchar(32)",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
];

const usersSnapshot = {
  columns: ["id", "name"],
  rows: [
    [1, "Alice"],
    [2, "Bob"],
  ],
  total: 2,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataError: null,
  executionTime: 10,
  lastSelectColumns: undefined,
};

const postsSnapshot = {
  columns: ["id", "title"],
  rows: [
    [1, "Post A"],
    [2, "Post B"],
  ],
  total: 2,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataError: null,
  executionTime: 12,
  lastSelectColumns: undefined,
};

const commentsSnapshot = {
  columns: ["content", "category"],
  rows: [
    ["Comment A", "audit"],
    ["Comment B", "event"],
  ],
  total: 2,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataError: null,
  executionTime: 14,
  lastSelectColumns: undefined,
};

function switchToTable(
  table: "users" | "posts" | "comments",
  structure:
    | typeof usersStructure
    | typeof postsStructure
    | typeof commentsStructure
) {
  useDatabaseStore.setState({
    selectedTable: table,
    tableStructure: structure,
    selectedTableInfo: {
      name: table,
      table_type: "TABLE",
      engine: "InnoDB",
      rows: 2,
      data_length: 0,
      index_length: null,
      comment: "",
    },
  });
}

/** 由测试决定何时完成的批量更新。 */
function deferBatchUpdate() {
  let resolve!: (affected: number) => void;
  let reject!: (reason: unknown) => void;
  mockApi.batchUpdateRows.mockReturnValueOnce(
    new Promise<number>((res, rej) => {
      resolve = res;
      reject = rej;
    })
  );
  return { resolve, reject };
}

/** 准备一条普通字段和一条日期时间字段的修改，并打开“确认提交修改”弹窗。 */
async function openReviewDialog() {
  useDatabaseStore.setState({
    tableStructure: [
      ...usersStructure,
      { ...usersStructure[1]!, name: "created_at", column_type: "datetime" },
    ],
  });
  const { setPendingChange } = useTableUiStore.getState();
  const base = { rowKey: 0, primaryKeys: { id: 1 } };
  // 与网格编辑使用同一种键，否则单元格不会显示这些修改。
  const changeKey = (column: string) =>
    buildPendingChangeKey(base.primaryKeys, column);
  setPendingChange("conn-1", "mydb", "users", changeKey("name"), {
    ...base,
    colName: "name",
    oldValue: "Alice",
    newValue: "Alicia",
  });
  setPendingChange("conn-1", "mydb", "users", changeKey("created_at"), {
    ...base,
    colName: "created_at",
    oldValue: "2026-09-21 13:14:15",
    newValue: "2026-09-22 13:14:15",
  });
  const { unmount } = render(<TableData />);
  fireEvent.click(await screen.findByRole("button", { name: /提交修改/ }));
  const dialog = await screen.findByRole("dialog", { name: /确认提交修改/ });
  const review = within(dialog);
  return {
    unmount,
    dialog,
    submit: review.getByRole("button", { name: "全部提交" }),
    /** 除“全部提交”外，提交期间不应再能操作的控件。 */
    controls: [
      review.getByRole("textbox", { name: "name" }),
      review.getByRole("textbox", { name: "created_at" }),
      review.getByRole("button", { name: /^created_at：选择/ }),
      ...review.getAllByRole("button", { name: "移除此项修改" }),
      review.getByRole("button", { name: "取消" }),
    ],
  };
}

const usersPendingChanges = () =>
  useTableUiStore
    .getState()
    .getPendingChangesForTable("conn-1", "mydb", "users");

/** 切到 posts 再切回 users。真实界面按表重建组件，这里用重新挂载模拟。 */
async function leaveUsers(unmount: () => void) {
  unmount();
  act(() => switchToTable("posts", postsStructure));
  const posts = render(<TableData />);
  await screen.findByText("Post A");
  return async () => {
    posts.unmount();
    act(() => switchToTable("users", usersStructure));
    render(<TableData />);
    await screen.findByText("Bob");
  };
}

/** 关闭 users 标签：组件卸载并清理该表缓存，与标签栏的关闭操作一致。 */
function closeUsersTab(unmount: () => void) {
  unmount();
  act(() =>
    useTableDataStore.getState().removeTableFromCache("conn-1", "mydb", "users")
  );
}

const submitEntry = () => screen.getByRole("button", { name: /提交修改/ });
const discardEntry = () => screen.getByRole("button", { name: /撤销全部/ });

const rowCheckboxes = () =>
  screen.getAllByRole<HTMLInputElement>("checkbox", { name: /^选择行 / });

describe("TableData 行勾选隔离", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();

    if (!("ResizeObserver" in globalThis)) {
      vi.stubGlobal(
        "ResizeObserver",
        class {
          observe() {}
          disconnect() {}
        }
      );
    }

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
        rows: 2,
        data_length: 0,
        index_length: null,
        comment: "",
      },
      tableContentActiveTab: "data",
    });

    useTableDataStore.getState().reset();
    useTableDataStore.setState({
      activeTableKey: "conn-1|mydb|users",
      tableDataCache: {
        "conn-1|mydb|users": usersSnapshot,
        "conn-1|mydb|posts": postsSnapshot,
        "conn-1|mydb|comments": commentsSnapshot,
      },
      countCache: {},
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
    });

    useTableColumnSettingsStore.setState({ settings: {} });

    // 筛选“保存并应用”会触发一次 loadData -> queryTableData；这里提供一个稳定的 mock，避免未处理 promise
    mockApi.queryTableData.mockImplementation(async (...args: unknown[]) => {
      const table =
        typeof args[0] === "object" && args[0] !== null
          ? (args[0] as { table?: string }).table
          : (args[2] as string | undefined);
      if (table === "users") return usersSnapshot as never;
      if (table === "posts") return postsSnapshot as never;
      if (table === "comments") return commentsSnapshot as never;
      return usersSnapshot as never;
    });
    mockApi.queryTableCount.mockResolvedValue(2 as never);
    mockApi.batchUpdateRows.mockResolvedValue(1 as never);
  });

  afterEach(() => {
    resetTableSlotHeightModuleCacheForTests();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("排序保留仍存在的主键选择，切页清除不存在的行", async () => {
    render(<TableData />);
    await screen.findByText("Alice");
    fireEvent.click(rowCheckboxes()[0]!);
    act(() =>
      useTableDataStore.setState({
        rows: [
          [2, "Bob"],
          [1, "Alice"],
        ],
        sortFields: [{ column: "id", order: "DESC" }],
      })
    );
    const inputs = rowCheckboxes();
    expect(inputs[0]).not.toBeChecked();
    expect(inputs[1]).toBeChecked();
    act(() => useTableDataStore.setState({ page: 2, rows: [[3, "新页"]] }));
    await waitFor(() => expect(rowCheckboxes()[0]).not.toBeChecked());
    expect(
      useTableUiStore.getState().rowSelectionCache["conn-1|mydb|users"] ?? []
    ).toEqual([]);
  });

  it("全选、取消和复合主键批量删除保持完整定位", async () => {
    useDatabaseStore.setState({
      tableStructure: [
        usersStructure[0],
        { ...usersStructure[0], name: "region" },
        usersStructure[1],
      ],
    });
    const compoundSnapshot = {
      ...usersSnapshot,
      columns: ["id", "region", "name"],
      rows: [
        [1, "西", "Alice"],
        [1, "东", "Bob"],
      ],
    };
    useTableDataStore.setState({
      ...compoundSnapshot,
      tableDataCache: { "conn-1|mydb|users": compoundSnapshot },
    });
    mockApi.deleteRows.mockResolvedValue(2);
    render(<TableData />);
    await screen.findByText("Alice");
    const selectAll = screen.getByRole("checkbox", { name: "全选当前页" });
    fireEvent.click(selectAll);
    expect(rowCheckboxes().every((input) => input.checked)).toBe(true);
    fireEvent.click(selectAll);
    expect(rowCheckboxes().every((input) => !input.checked)).toBe(true);
    fireEvent.click(selectAll);
    fireEvent.click(screen.getByRole("button", { name: "删除选中的 2 行" }));
    fireEvent.click(await screen.findByRole("button", { name: "删除" }));
    await waitFor(() =>
      expect(mockApi.deleteRows).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "users",
        [
          { id: 1, region: "西" },
          { id: 1, region: "东" },
        ]
      )
    );
  });

  it("删除失败时提示错误并保留勾选，不提示成功", async () => {
    renderToaster();
    mockApi.deleteRows.mockRejectedValue("外键约束");
    render(<TableData />);
    await screen.findByText("Alice");
    fireEvent.click(rowCheckboxes()[0]!);
    fireEvent.click(screen.getByRole("button", { name: "删除选中的 1 行" }));
    fireEvent.click(await screen.findByRole("button", { name: "删除" }));

    expect(await screen.findByText("删除失败：外键约束")).toBeInTheDocument();
    expect(screen.queryByText(/行成功/)).not.toBeInTheDocument();
    expect(rowCheckboxes()[0]).toBeChecked();
  });

  it("实际删除的行数少于勾选的行数时提示未删除的行数，不提示成功", async () => {
    renderToaster();
    mockApi.deleteRows.mockResolvedValue(1);
    render(<TableData />);
    await screen.findByText("Alice");
    fireEvent.click(screen.getByRole("checkbox", { name: "全选当前页" }));
    fireEvent.click(screen.getByRole("button", { name: "删除选中的 2 行" }));
    fireEvent.click(await screen.findByRole("button", { name: "删除" }));

    expect(
      await screen.findByText(/已删除 1 行，另有 1 行未删除/)
    ).toBeInTheDocument();
    expect(screen.queryByText(/行成功/)).not.toBeInTheDocument();
  });

  it("Tab 编辑导航按可见列和原始行索引保存修改", async () => {
    const { container } = render(<TableData />);
    await screen.findByText("Alice");
    fireEvent.doubleClick(container.querySelector('[data-cell-key="0:id"]')!);
    const grid = within(screen.getByTestId("table-vdt-mydb-users"));
    const firstInput = grid.getByRole("textbox");
    fireEvent.keyDown(firstInput, { key: "Tab" });
    const nextInput = grid.getByRole("textbox");
    expect(nextInput).toHaveValue("Alice");
    fireEvent.change(nextInput, { target: { value: "新名字" } });
    fireEvent.keyDown(nextInput, { key: "Tab", shiftKey: true });
    const changes = useTableUiStore
      .getState()
      .getPendingChangesForTable("conn-1", "mydb", "users");
    expect(Array.from(changes.values())).toEqual([
      expect.objectContaining({
        rowKey: 0,
        colName: "name",
        oldValue: "Alice",
        newValue: "新名字",
        primaryKeys: { id: 1 },
      }),
    ]);
    expect(useTableDataStore.getState().rows[0][1]).toBe("Alice");
    expect(grid.getByRole("textbox")).toHaveValue("1");
  });

  it("切换表后恢复各表的纵向和横向滚动位置", () => {
    useTableDataStore.setState({
      tableDataCache: {
        "conn-1|mydb|users": {
          ...usersSnapshot,
          rows: Array.from({ length: 50 }, (_, i) => [i, `User ${i}`]),
          total: 50,
        },
        "conn-1|mydb|posts": {
          ...postsSnapshot,
          rows: Array.from({ length: 30 }, (_, i) => [i, `Post ${i}`]),
          total: 30,
        },
      },
    });
    useTableColumnSettingsStore.setState({
      settings: {
        "saved-conn-1|mydb|users": {
          columnWidths: { id: 800, name: 800 },
          hiddenColumns: [],
        },
        "saved-conn-1|mydb|posts": {
          columnWidths: { id: 800, title: 800 },
          hiddenColumns: [],
        },
      },
    });
    const { getByTestId } = render(<TableContent />);
    const usersTable = getByTestId("table-vdt-mydb-users");
    fireEvent.scroll(usersTable, {
      target: { scrollTop: 960, scrollLeft: 240 },
    });

    act(() => switchToTable("posts", postsStructure));
    const postsTable = getByTestId("table-vdt-mydb-posts");
    expect(postsTable.scrollTop).toBe(0);
    expect(postsTable.scrollLeft).toBe(0);
    fireEvent.scroll(postsTable, {
      target: { scrollTop: 320, scrollLeft: 120 },
    });

    act(() => switchToTable("users", usersStructure));
    const restoredUsersTable = getByTestId("table-vdt-mydb-users");
    expect(restoredUsersTable).not.toBe(usersTable);
    expect(restoredUsersTable.scrollTop).toBe(960);
    expect(restoredUsersTable.scrollLeft).toBe(240);

    act(() => switchToTable("posts", postsStructure));
    expect(getByTestId("table-vdt-mydb-posts").scrollTop).toBe(320);
    expect(getByTestId("table-vdt-mydb-posts").scrollLeft).toBe(120);
  });

  it("切换到其他表标签时不应保留前一个表的勾选，切回后应恢复原勾选", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    await waitFor(() => {
      expect(rowCheckboxes().length).toBeGreaterThan(0);
    });

    fireEvent.click(rowCheckboxes()[0]!);

    await waitFor(() => {
      expect(screen.getByLabelText("删除选中的 1 行")).toBeInTheDocument();
    });

    act(() => switchToTable("posts", postsStructure));

    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
    });

    await waitFor(() => {
      expect(
        screen.queryByLabelText("删除选中的 1 行")
      ).not.toBeInTheDocument();
    });

    expect(rowCheckboxes().every((checkbox) => !checkbox.checked)).toBe(
      true
    );

    act(() => switchToTable("users", usersStructure));

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    await waitFor(() => {
      expect(screen.getByLabelText("删除选中的 1 行")).toBeInTheDocument();
    });

    expect(rowCheckboxes()[0]?.checked).toBe(true);
  });

  it("切换到其他表标签后再切回，应恢复原表未提交的单元格修改", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    fireEvent.doubleClick(screen.getByText("Alice"));
    const input = await screen.findByDisplayValue("Alice");
    fireEvent.change(input, { target: { value: "Alicia" } });
    fireEvent.blur(input);

    await waitFor(() => {
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });

    act(() => switchToTable("posts", postsStructure));

    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
      expect(screen.queryByText("Alicia")).not.toBeInTheDocument();
    });
    await waitFor(() => {
      expect(
        useTableUiStore
          .getState()
          .getPendingChangesForTable("conn-1", "mydb", "users").size
      ).toBe(1);
      expect(
        useTableUiStore
          .getState()
          .getPendingChangesForTable("conn-1", "mydb", "posts").size
      ).toBe(0);
    });

    act(() => switchToTable("users", usersStructure));

    await waitFor(() => {
      expect(
        useTableUiStore
          .getState()
          .getPendingChangesForTable("conn-1", "mydb", "users").size
      ).toBe(1);
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });
  });

  it("当前表已有筛选条件时，切换到其他表标签后再切回仍应保留未提交修改", async () => {
    const filteredRows = [
      { column: "id", operator: "=" as const, value: "1", enabled: true },
    ];
    const filteredUsersSnapshot = {
      ...usersSnapshot,
      total: 1,
      whereClause: "`id` = 1",
      filterRows: filteredRows,
    };
    useTableDataStore.setState((s) => {
      const tableDataCache = { ...s.tableDataCache };
      delete tableDataCache["conn-1|mydb|posts"];
      return {
        tableDataCache: {
          ...tableDataCache,
          "conn-1|mydb|users": filteredUsersSnapshot,
        },
        columns: filteredUsersSnapshot.columns,
        rows: filteredUsersSnapshot.rows,
        total: filteredUsersSnapshot.total,
        whereClause: filteredUsersSnapshot.whereClause,
        filterRows: filteredUsersSnapshot.filterRows,
      };
    });

    let view = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
      expect(screen.getByLabelText("查看筛选后的查询 SQL")).toBeInTheDocument();
    });

    fireEvent.doubleClick(screen.getByText("Alice"));
    const input = await screen.findByDisplayValue("Alice");
    fireEvent.change(input, { target: { value: "Alicia" } });
    fireEvent.blur(input);

    await waitFor(() => {
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });

    act(() => switchToTable("posts", postsStructure));
    view.unmount();
    view = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
      expect(screen.queryByText("Alicia")).not.toBeInTheDocument();
    });

    act(() => switchToTable("users", usersStructure));
    view.unmount();
    view = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByLabelText("查看筛选后的查询 SQL")).toBeInTheDocument();
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });
    view.unmount();
  });

  it("筛选结果未返回便切表，切回后按新条件重新加载并保留未提交修改", async () => {
    let view = render(<TableData />);
    await screen.findByText("Bob");

    mockApi.queryTableData.mockReturnValueOnce(new Promise(() => {}));
    act(() => useTableDataStore.getState().setWhereClause("`id` = 1"));
    expect(mockApi.queryTableData).toHaveBeenCalledTimes(1);
    act(() =>
      useTableUiStore
        .getState()
        .setPendingChange(
          "conn-1",
          "mydb",
          "users",
          buildPendingChangeKey({ id: 1 }, "name"),
          {
            rowKey: 0,
            colName: "name",
            oldValue: "Alice",
            newValue: "Alicia",
            primaryKeys: { id: 1 },
          }
        )
    );

    view.unmount();
    act(() => switchToTable("posts", postsStructure));
    view = render(<TableData />);
    await screen.findByText("Post A");
    expect(mockApi.queryTableData).toHaveBeenCalledTimes(1);

    mockApi.queryTableData.mockResolvedValueOnce({
      columns: ["id", "name"],
      rows: [[1, "Alice"]],
      total: 0,
      execution_time_ms: 1,
    });
    view.unmount();
    act(() => switchToTable("users", usersStructure));
    render(<TableData />);

    expect(await screen.findByText("Alicia")).toBeInTheDocument();
    expect(screen.queryByText("Bob")).not.toBeInTheDocument();
    expect(mockApi.queryTableData).toHaveBeenCalledTimes(2);
    const [, , table, , , , whereClause] =
      mockApi.queryTableData.mock.lastCall!;
    expect([table, whereClause]).toEqual(["users", "`id` = 1"]);
    expect(usersPendingChanges().size).toBe(1);
  });

  it("通过顶部表标签切换时，筛选状态下仍应恢复未提交修改", async () => {
    const filteredRows = [
      { column: "id", operator: "=" as const, value: "1", enabled: true },
    ];
    const filteredUsersSnapshot = {
      ...usersSnapshot,
      total: 1,
      whereClause: "`id` = 1",
      filterRows: filteredRows,
    };
    const tableInfos = {
      "mydb|users": {
        name: "users",
        table_type: "TABLE" as const,
        engine: "InnoDB",
        rows: 2,
        data_length: 0,
        index_length: null,
        comment: "",
      },
      "mydb|posts": {
        name: "posts",
        table_type: "TABLE" as const,
        engine: "InnoDB",
        rows: 2,
        data_length: 0,
        index_length: null,
        comment: "",
      },
    };

    useDatabaseStore.setState({
      connectionStates: {
        "conn-1": {
          ...emptyConnState(),
          tables: {
            mydb: [tableInfos["mydb|users"], tableInfos["mydb|posts"]],
          },
          openTabs: [
            { type: "table", database: "mydb", table: "users" },
            { type: "table", database: "mydb", table: "posts" },
          ],
          openTables: [
            { database: "mydb", table: "users" },
            { database: "mydb", table: "posts" },
          ],
          activeTabIndex: 0,
          activeTableTabIndex: 0,
          tableStructures: {
            "mydb|users": usersStructure,
            "mydb|posts": postsStructure,
          },
          tableInfos,
          selectedDatabase: "mydb",
          selectedTable: "users",
          tableStructure: usersStructure,
          selectedTableInfo: tableInfos["mydb|users"],
        },
      },
      openTabs: [
        { type: "table", database: "mydb", table: "users" },
        { type: "table", database: "mydb", table: "posts" },
      ],
      openTables: [
        { database: "mydb", table: "users" },
        { database: "mydb", table: "posts" },
      ],
      activeTabIndex: 0,
      activeTableTabIndex: 0,
      tableInfos,
    });
    useTableDataStore.setState({
      activeTableKey: "conn-1|mydb|users",
      tableDataCache: {
        "conn-1|mydb|users": filteredUsersSnapshot,
        "conn-1|mydb|posts": postsSnapshot,
      },
      columns: filteredUsersSnapshot.columns,
      rows: filteredUsersSnapshot.rows,
      total: filteredUsersSnapshot.total,
      page: filteredUsersSnapshot.page,
      pageSize: filteredUsersSnapshot.pageSize,
      sortFields: filteredUsersSnapshot.sortFields,
      whereClause: filteredUsersSnapshot.whereClause,
      filterRows: filteredUsersSnapshot.filterRows,
      _filterTrigger: 1,
    });

    render(<TableContent />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
      expect(screen.getByLabelText("查看筛选后的查询 SQL")).toBeInTheDocument();
    });

    fireEvent.doubleClick(screen.getByText("Alice"));
    const input = await screen.findByDisplayValue("Alice");
    fireEvent.change(input, { target: { value: "Alicia" } });
    fireEvent.blur(input);

    await waitFor(() => {
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
      expect(
        useTableUiStore
          .getState()
          .getPendingChangesForTable("conn-1", "mydb", "users").size
      ).toBe(1);
    });

    act(() => {
      useDatabaseStore.getState().switchTab("conn-1", 1);
    });

    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
      expect(screen.queryByText("Alicia")).not.toBeInTheDocument();
      expect(
        useTableUiStore
          .getState()
          .getPendingChangesForTable("conn-1", "mydb", "users").size
      ).toBe(1);
    });

    act(() => {
      useDatabaseStore.getState().switchTab("conn-1", 0);
    });

    await waitFor(() => {
      expect(screen.getByLabelText("查看筛选后的查询 SQL")).toBeInTheDocument();
      expect(
        useTableUiStore
          .getState()
          .getPendingChangesForTable("conn-1", "mydb", "users").size
      ).toBe(1);
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });
  });

  it("单元格仍在编辑中时直接切换表标签，也应保留输入中的修改", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    fireEvent.doubleClick(screen.getByText("Alice"));
    const input = await screen.findByDisplayValue("Alice");
    fireEvent.change(input, { target: { value: "Alicia" } });

    act(() => switchToTable("posts", postsStructure));

    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
      expect(screen.queryByText("Alicia")).not.toBeInTheDocument();
    });

    act(() => switchToTable("users", usersStructure));

    await waitFor(() => {
      expect(screen.getByText("Alicia")).toBeInTheDocument();
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });
  });

  it("提交成功后应清空当前表待提交修改缓存", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    fireEvent.doubleClick(screen.getByText("Alice"));
    const input = await screen.findByDisplayValue("Alice");
    fireEvent.change(input, { target: { value: "Alicia" } });
    fireEvent.blur(input);

    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: /提交修改/ })
      ).toBeInTheDocument();
    });

    fireEvent.click(screen.getByRole("button", { name: /提交修改/ }));

    await waitFor(() => {
      expect(screen.getByRole("dialog")).toHaveTextContent("Alicia");
    });

    fireEvent.click(screen.getByRole("button", { name: "全部提交" }));

    await waitFor(() => {
      expect(mockApi.batchUpdateRows).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "users",
        [{ primaryKeys: { id: 1 }, updates: { name: "Alicia" } }]
      );
      expect(
        screen.queryByRole("button", { name: /提交修改/ })
      ).not.toBeInTheDocument();
    });

    expect(
      useTableUiStore
        .getState()
        .getPendingChangesForTable("conn-1", "mydb", "users").size
    ).toBe(0);
  });

  it("提交期间锁定确认弹窗，不能修改、移除或关闭，成功后关闭", async () => {
    const write = deferBatchUpdate();
    const { dialog, submit, controls } = await openReviewDialog();
    controls.forEach((control) => expect(control).toBeEnabled());

    fireEvent.click(submit);
    expect(submit).toBeDisabled();
    expect(submit).toHaveAttribute("aria-busy", "true");
    controls.forEach((control) => expect(control).toBeDisabled());
    expect(
      within(dialog).queryByRole("button", { name: "关闭弹窗" })
    ).not.toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(dialog).toBeInTheDocument();

    await act(async () => write.resolve(1));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(usersPendingChanges().size).toBe(0);
  });

  it("重新渲染前连点两次“全部提交”只发出一次请求", async () => {
    const write = deferBatchUpdate();
    const { dialog, submit } = await openReviewDialog();

    // 同一个 act 内两次点击之间不会重新渲染，按钮尚未禁用。
    act(() => {
      submit.click();
      submit.click();
    });
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(1);

    await act(async () => write.resolve(1));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(1);
  });

  it("提交失败后解除锁定并保留待提交项，修改后可重试", async () => {
    renderToaster();
    const write = deferBatchUpdate();
    const { dialog, submit, controls } = await openReviewDialog();
    fireEvent.click(submit);
    controls.forEach((control) => expect(control).toBeDisabled());

    await act(async () => write.reject("连接超时"));
    expect(
      await screen.findByText("mydb.users 提交失败，已整批回滚：连接超时")
    ).toBeInTheDocument();
    expect(submit).toBeEnabled();
    controls.forEach((control) => expect(control).toBeEnabled());
    expect(usersPendingChanges().size).toBe(2);

    fireEvent.change(controls[0]!, { target: { value: "Alina" } });
    fireEvent.click(submit);
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(2);
    expect(mockApi.batchUpdateRows).toHaveBeenLastCalledWith(
      "conn-1",
      "mydb",
      "users",
      [
        {
          primaryKeys: { id: 1 },
          updates: { name: "Alina", created_at: "2026-09-22 13:14:15" },
        },
      ]
    );
    expect(usersPendingChanges().size).toBe(0);
  });

  it("没有命中任何行时提示未更新并保留待提交项", async () => {
    renderToaster();
    const write = deferBatchUpdate();
    const { dialog, submit } = await openReviewDialog();
    fireEvent.click(submit);
    await act(async () => write.resolve(0));

    expect(
      await screen.findByText(/mydb\.users 没有行被更新/)
    ).toBeInTheDocument();
    expect(screen.queryByText(/提交成功/)).not.toBeInTheDocument();
    expect(dialog).toBeInTheDocument();
    expect(usersPendingChanges().size).toBe(2);
  });

  it("只命中部分行时提示未更新的行数，不提示全部成功", async () => {
    renderToaster();
    const write = deferBatchUpdate();
    const { dialog, submit } = await openReviewDialog();
    act(() =>
      useTableUiStore
        .getState()
        .setPendingChange("conn-1", "mydb", "users", '{"id":2}:name', {
          rowKey: 1,
          colName: "name",
          oldValue: "Bob",
          newValue: "Bobby",
          primaryKeys: { id: 2 },
        })
    );
    fireEvent.click(submit);
    await act(async () => write.resolve(1));

    expect(
      await screen.findByText(/mydb\.users：1 行提交成功，1 行未更新/)
    ).toBeInTheDocument();
    expect(screen.queryByText(/全部 .* 提交成功/)).not.toBeInTheDocument();
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(usersPendingChanges().size).toBe(0);
  });

  it("提交期间切走再切回仍锁定该表的待提交项，成功后清除并解除", async () => {
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    const returnToUsers = await leaveUsers(unmount);
    await returnToUsers();

    // 复核弹窗只能从这里打开，禁用后也就无法移除、改值或再次提交。
    expect(submitEntry()).toBeDisabled();
    expect(submitEntry()).toHaveAttribute("aria-busy", "true");
    fireEvent.click(submitEntry());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(discardEntry()).toBeDisabled();
    fireEvent.click(discardEntry());
    // 单元格不能进入编辑，因此也不能改回原值。
    const cell = screen.getByText("Bob");
    fireEvent.doubleClick(cell);
    expect(screen.queryByDisplayValue("Bob")).not.toBeInTheDocument();
    expect(cell.closest("[data-cell-key]")).toHaveAttribute(
      "title",
      "正在提交修改，完成后可继续编辑"
    );
    expect(usersPendingChanges().size).toBe(2);
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(1);

    await act(async () => write.resolve(1));
    await waitFor(() => expect(usersPendingChanges().size).toBe(0));
    expect(
      screen.queryByRole("button", { name: /提交修改/ })
    ).not.toBeInTheDocument();
    fireEvent.doubleClick(screen.getByText("Bob"));
    expect(screen.getByDisplayValue("Bob")).toBeInTheDocument();
  });

  it("提交期间切走再切回并刷新，不会丢弃正在提交的项", async () => {
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    const returnToUsers = await leaveUsers(unmount);
    await returnToUsers();

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    });
    expect(usersPendingChanges().size).toBe(2);
    expect(submitEntry()).toBeDisabled();

    await act(async () => write.reject("连接超时"));
    expect(usersPendingChanges().size).toBe(2);
    expect(submitEntry()).toBeEnabled();
  });

  it("切走期间提交失败，切回后可移除、修改并重试", async () => {
    renderToaster();
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    const returnToUsers = await leaveUsers(unmount);

    await act(async () => write.reject("连接超时"));
    expect(
      await screen.findByText("mydb.users 提交失败，已整批回滚：连接超时")
    ).toBeInTheDocument();
    await returnToUsers();

    expect(usersPendingChanges().size).toBe(2);
    expect(discardEntry()).toBeEnabled();
    fireEvent.click(submitEntry());
    const review = within(await screen.findByRole("dialog"));
    fireEvent.click(review.getAllByRole("button", { name: "移除此项修改" })[1]!);
    fireEvent.change(review.getByRole("textbox", { name: "name" }), {
      target: { value: "Alina" },
    });
    fireEvent.click(review.getByRole("button", { name: "全部提交" }));
    await waitFor(() => expect(usersPendingChanges().size).toBe(0));
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(2);
    expect(mockApi.batchUpdateRows).toHaveBeenLastCalledWith(
      "conn-1",
      "mydb",
      "users",
      [{ primaryKeys: { id: 1 }, updates: { name: "Alina" } }]
    );
  });

  it("一张表提交期间，其他表仍可编辑、撤销和提交", async () => {
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    const returnToUsers = await leaveUsers(unmount);

    const editPost = async (from: string, to: string) => {
      fireEvent.doubleClick(screen.getByText(from));
      const input = await screen.findByDisplayValue(from);
      fireEvent.change(input, { target: { value: to } });
      fireEvent.blur(input);
      await screen.findByText(to);
    };
    await editPost("Post A", "Post C");
    fireEvent.click(discardEntry());
    await editPost("Post A", "Post D");
    fireEvent.click(submitEntry());
    fireEvent.click(await screen.findByRole("button", { name: "全部提交" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /提交修改/ })
      ).not.toBeInTheDocument()
    );
    expect(mockApi.batchUpdateRows).toHaveBeenLastCalledWith(
      "conn-1",
      "mydb",
      "posts",
      [{ primaryKeys: { id: 1 }, updates: { title: "Post D" } }]
    );

    // posts 提交完成不影响仍在提交的 users。
    await returnToUsers();
    expect(submitEntry()).toBeDisabled();
    await act(async () => write.resolve(1));
    await waitFor(() => expect(usersPendingChanges().size).toBe(0));
  });

  it("提交期间关闭标签再重新打开，仍显示并锁定正在提交的项，成功后清除并显示写入值", async () => {
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    closeUsersTab(unmount);
    render(<TableData />);

    // 重新打开时读到的是提交前的行，待提交项仍覆盖显示。
    await screen.findByText("Bob");
    expect(screen.getByText("Alicia")).toBeInTheDocument();
    expect(submitEntry()).toBeDisabled();
    expect(submitEntry()).toHaveAttribute("aria-busy", "true");
    fireEvent.click(submitEntry());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(discardEntry()).toBeDisabled();
    fireEvent.click(discardEntry());
    fireEvent.doubleClick(screen.getByText("Alicia"));
    expect(screen.queryByDisplayValue("Alicia")).not.toBeInTheDocument();
    expect(usersPendingChanges().size).toBe(2);
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(1);

    mockApi.queryTableData.mockResolvedValue({
      ...usersSnapshot,
      rows: [
        [1, "Alicia"],
        [2, "Bob"],
      ],
    } as never);
    await act(async () => write.resolve(1));
    await waitFor(() => expect(usersPendingChanges().size).toBe(0));
    expect(
      screen.queryByRole("button", { name: /提交修改/ })
    ).not.toBeInTheDocument();
    expect(await screen.findByText("Alicia")).toBeInTheDocument();
    expect(screen.queryByText("Alice")).not.toBeInTheDocument();
    fireEvent.doubleClick(screen.getByText("Alicia"));
    expect(screen.getByDisplayValue("Alicia")).toBeInTheDocument();
  });

  it("关闭标签后提交成功，重新打开不再有待提交项", async () => {
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    closeUsersTab(unmount);

    await act(async () => write.resolve(1));
    expect(usersPendingChanges().size).toBe(0);
    render(<TableData />);
    await screen.findByText("Bob");
    expect(
      screen.queryByRole("button", { name: /提交修改/ })
    ).not.toBeInTheDocument();
  });

  it("关闭标签后提交失败，提示指明表名，重新打开后可修改并重试", async () => {
    renderToaster();
    const write = deferBatchUpdate();
    const { submit, unmount } = await openReviewDialog();
    fireEvent.click(submit);
    closeUsersTab(unmount);

    await act(async () => write.reject("连接超时"));
    expect(
      await screen.findByText("mydb.users 提交失败，已整批回滚：连接超时")
    ).toBeInTheDocument();
    render(<TableData />);
    await screen.findByText("Bob");
    expect(usersPendingChanges().size).toBe(2);
    expect(discardEntry()).toBeEnabled();

    fireEvent.click(submitEntry());
    const review = within(await screen.findByRole("dialog"));
    fireEvent.change(review.getByRole("textbox", { name: "name" }), {
      target: { value: "Alina" },
    });
    fireEvent.click(review.getByRole("button", { name: "全部提交" }));
    await waitFor(() => expect(usersPendingChanges().size).toBe(0));
    expect(mockApi.batchUpdateRows).toHaveBeenCalledTimes(2);
    expect(mockApi.batchUpdateRows).toHaveBeenLastCalledWith(
      "conn-1",
      "mydb",
      "users",
      [
        {
          primaryKeys: { id: 1 },
          updates: { name: "Alina", created_at: "2026-09-22 13:14:15" },
        },
      ]
    );
  });

  it("重命名已打开的表后，待提交修改在新表名下仍显示并可提交", async () => {
    const connection = {
      ...emptyConnState(),
      databases: ["mydb"],
      selectedDatabase: "mydb",
      selectedTable: "users",
      tableStructure: usersStructure,
      openTabs: [
        { type: "table" as const, database: "mydb", table: "users" },
      ],
    };
    useDatabaseStore.setState({
      activeConnId: "conn-1",
      connectionStates: { "conn-1": connection },
    });
    mockApi.renameTable.mockResolvedValue(undefined);
    mockApi.listTables.mockResolvedValue([]);
    mockApi.getTableStructure.mockResolvedValue(usersStructure);
    render(<TableData />);
    fireEvent.doubleClick(await screen.findByText("Alice"));
    const input = await screen.findByDisplayValue("Alice");
    fireEvent.change(input, { target: { value: "Alicia" } });
    fireEvent.blur(input);
    await waitFor(() => expect(usersPendingChanges().size).toBe(1));

    await act(() =>
      useDatabaseStore
        .getState()
        .renameTable("conn-1", "mydb", "users", "members")
    );
    expect(useDatabaseStore.getState().selectedTable).toBe("members");
    expect(await screen.findByText("Alicia")).toBeInTheDocument();
    expect(usersPendingChanges().size).toBe(0);

    fireEvent.click(submitEntry());
    const review = within(await screen.findByRole("dialog"));
    fireEvent.click(review.getByRole("button", { name: "全部提交" }));
    await waitFor(() =>
      expect(mockApi.batchUpdateRows).toHaveBeenCalledWith(
        "conn-1",
        "mydb",
        "members",
        [{ primaryKeys: { id: 1 }, updates: { name: "Alicia" } }]
      )
    );
    await waitFor(() =>
      expect(useTableUiStore.getState().pendingChangesCache).toEqual({})
    );
  });

  it("经过表C和组件重挂载后，切回表A仍应恢复原勾选", async () => {
    let view = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
      expect(rowCheckboxes().length).toBeGreaterThan(0);
    });

    fireEvent.click(rowCheckboxes()[0]!);

    await waitFor(() => {
      expect(screen.getByLabelText("删除选中的 1 行")).toBeInTheDocument();
    });

    act(() => switchToTable("posts", postsStructure));
    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
    });

    view.unmount();
    view = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Post A")).toBeInTheDocument();
    });

    act(() => switchToTable("comments", commentsStructure));
    await waitFor(() => {
      expect(screen.getByText("Comment A")).toBeInTheDocument();
    });

    view.unmount();
    view = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Comment A")).toBeInTheDocument();
    });

    act(() => switchToTable("users", usersStructure));
    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
      expect(screen.getByLabelText("删除选中的 1 行")).toBeInTheDocument();
    });
    expect(screen.queryByText("Comment A")).not.toBeInTheDocument();

    expect(rowCheckboxes()[0]).toBeChecked();
  });

  it("数据表格高度可拖拽改变并持久化到 localStorage，双击 resize bar 重置", async () => {
    const { container } = render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    const resizeBar = container.querySelector(
      ".table-data-resize-bar"
    ) as HTMLElement;
    expect(resizeBar).toBeTruthy();

    // 拖拽：mousedown -> document mousemove(+120px) -> document mouseup
    fireEvent.mouseDown(resizeBar, { clientY: 100 });
    fireEvent(
      document,
      new MouseEvent("mousemove", { clientY: 220, bubbles: true })
    );
    fireEvent(
      document,
      new MouseEvent("mouseup", { clientY: 220, bubbles: true })
    );

    await waitFor(() => {
      const stored = localStorage.getItem("mysqlc:table-height-px");
      expect(stored).not.toBeNull();
      expect(Number.parseInt(stored!, 10)).toBeGreaterThanOrEqual(200);
    });

    // 拖拽后表格容器获得显式 height（手动模式）
    const tableContainer = container.querySelector(
      ".table-data-container"
    ) as HTMLElement;
    expect(tableContainer.style.height).not.toBe("");

    // 双击 resize bar 应重置为自动撑满（清除存储 + 容器去掉显式高度）
    fireEvent.doubleClick(resizeBar);
    await waitFor(() => {
      expect(localStorage.getItem("mysqlc:table-height-px")).toBeNull();
    });
    expect(tableContainer.style.height).toBe("");
  });

  it("筛选入口在列设置旁边：点击图标弹出筛选面板，保存后应用筛选", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    // 打开筛选弹窗
    fireEvent.click(screen.getByLabelText("筛选"));

    await waitFor(() => {
      expect(screen.getByText("添加条件")).toBeInTheDocument();
      expect(screen.getByText("保存并应用")).toBeInTheDocument();
    });

    // 不做修改直接保存：也应关闭弹窗（应用空筛选等价于不筛选）
    fireEvent.click(screen.getByText("保存并应用"));

    await waitFor(() => {
      expect(screen.queryByText("保存并应用")).not.toBeInTheDocument();
    });
  });

  it("新增行弹窗应固定高度，并让表单内容单独滚动", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    fireEvent.click(screen.getByLabelText("新增行"));

    await waitFor(() => {
      expect(screen.getByRole("dialog")).toHaveTextContent("新增行");
    });

    // jsdom 不做布局：固定高度与正文滚动由类名约定，表单字段须在滚动区内。
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveClass(
      "h-[calc(100dvh-2rem)]",
      "max-h-[720px]",
      "flex-col"
    );
    const body = within(dialog)
      .getByRole("textbox", { name: "name" })
      .closest(".overflow-y-auto");
    expect(dialog).toContainElement(body as HTMLElement);
    expect(body).not.toContainElement(
      within(dialog).getByRole("button", { name: "插入" })
    );
  });

  it("无主键表不开放新增行入口", async () => {
    useConnectionStore.setState({
      activeConnection: {
        ...mockActiveConnection,
        config: {
          ...mockActiveConnection.config,
          database_type: "sqlite" as const,
          sqlite_path: "/tmp/test.sqlite",
        },
      },
    });
    useDatabaseStore.setState({
      selectedTable: "comments",
      tableStructure: commentsStructure,
      selectedTableInfo: {
        name: "comments",
        table_type: "TABLE",
        engine: "InnoDB",
        rows: 2,
        data_length: 0,
        index_length: null,
        comment: "",
      },
    });
    useTableDataStore.setState({
      activeTableKey: "conn-1|mydb|comments",
      columns: commentsSnapshot.columns,
      rows: commentsSnapshot.rows,
      total: commentsSnapshot.total,
      page: commentsSnapshot.page,
      pageSize: commentsSnapshot.pageSize,
      sortFields: commentsSnapshot.sortFields,
      whereClause: commentsSnapshot.whereClause,
      filterRows: commentsSnapshot.filterRows,
      dataError: commentsSnapshot.dataError,
      executionTime: commentsSnapshot.executionTime,
      lastSelectColumns: commentsSnapshot.lastSelectColumns,
    });

    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Comment A")).toBeInTheDocument();
    });

    expect(screen.getByLabelText("新增行")).toBeDisabled();
  });

  it("ClickHouse 允许受控新增行但不显示行级删除入口", async () => {
    useConnectionStore.setState({
      activeConnection: {
        ...mockActiveConnection,
        config: {
          ...mockActiveConnection.config,
          database_type: "clickhouse" as const,
        },
      },
    });

    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    expect(screen.getByLabelText("新增行")).not.toBeDisabled();

    fireEvent.click(rowCheckboxes()[0]!);

    expect(screen.queryByLabelText(/删除选中的/)).not.toBeInTheDocument();
    expect(screen.queryByText("提交修改")).not.toBeInTheDocument();
  });

  it("有筛选条件时：查询 SQL 不在表格上方内联展示，可通过旁侧图标弹窗查看并复制", async () => {
    const filteredUsersSnapshot = {
      ...usersSnapshot,
      whereClause: "`id` = 1",
    };
    useTableDataStore.setState((s) => ({
      tableDataCache: {
        ...s.tableDataCache,
        "conn-1|mydb|users": filteredUsersSnapshot,
      },
      whereClause: "`id` = 1",
    }));

    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    expect(document.querySelector('[title="当前查询 SQL"]')).toBeNull();

    fireEvent.click(screen.getByLabelText("查看筛选后的查询 SQL"));

    await waitFor(() => {
      const dialog = screen.getByRole("dialog");
      expect(dialog).toHaveTextContent("WHERE `id` = 1");
      expect(dialog).toHaveTextContent("mydb");
      expect(dialog).toHaveTextContent("users");
    });

    mockedWriteText.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "复制 SQL" }));

    await waitFor(() => {
      expect(mockedWriteText).toHaveBeenCalledWith(
        expect.stringContaining("WHERE `id` = 1")
      );
    });
  });

  it("点击表头复制按钮可复制对应字段名", async () => {
    render(<TableData />);

    await waitFor(() => {
      expect(screen.getByText("Alice")).toBeInTheDocument();
    });

    mockedWriteText.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "复制字段名 name" }));

    await waitFor(() => {
      expect(mockedWriteText).toHaveBeenCalledWith("name");
    });
  });
});
