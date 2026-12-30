import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import {
  resultCacheController,
  createResultCacheController,
} from "../utils/resultCacheBudget";
import { TableData } from "../components/table/TableData";
import { buildPendingChangeKey } from "../components/table/tableDataRowKeys";
import type { DatabaseType, QueryResult } from "../types";
import { resetTableSlotHeightModuleCacheForTests } from "../components/table/tableDataUtils";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableColumnSettingsStore } from "../stores/tableColumnSettingsStore";
import * as excelExport from "../utils/excelExport";

const { exportedSheets } = vi.hoisted(() => ({
  exportedSheets: [] as {
    sheet: string;
    data: readonly (readonly unknown[])[];
  }[][],
}));

vi.mock("../services/tauriCommands");
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("../utils/excelExport", () => ({
  assertCsvRowWithinLimit: vi.fn(),
  exportExcelWithDialog: vi.fn(),
}));

import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { pickSavePath as save } from "../../../services/localPaths";
import { renderToaster } from "./renderToaster";

vi.mock("../../../services/localPaths", () => ({ pickSavePath: vi.fn() }));

const mockApi = vi.mocked(api);
const mockedWriteText = vi.mocked(writeText);

const connId = "conn-deferred";
const database = "mydb";
const table = "articles";
const tableKey = `${connId}|${database}|${table}`;

const fullBody1 = `${"第一行完整正文".repeat(30)}-ONE`;
const fullBody2 = `${"第二行完整正文".repeat(30)}-TWO`;
const previewBody1 = "第一行预览…";
const previewBody2 = "第二行预览…";

const deferredBody1 = {
  __deferred_field: true as const,
  preview: previewBody1,
  byte_length: 8192,
  kind: "text" as const,
};
const deferredBody2 = {
  __deferred_field: true as const,
  preview: previewBody2,
  byte_length: 8192,
  kind: "text" as const,
};

const structure = [
  {
    name: "id",
    column_type: "bigint",
    nullable: false,
    key: "PRI",
    default_value: null,
    extra: "auto_increment",
    comment: "",
  },
  {
    name: "body",
    column_type: "longtext",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
  {
    name: "title",
    column_type: "varchar(255)",
    nullable: false,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
];

const snapshot = {
  columns: ["id", "body", "title"],
  rows: [
    [1, deferredBody1, "标题一"],
    [2, deferredBody2, "标题二"],
  ],
  total: 2,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataError: null,
  executionTime: 5,
  lastSelectColumns: undefined,
};

function fullRowsResult(rows: QueryResult["rows"]) {
  return {
    columns: ["id", "body"],
    rows,
    total: rows.length,
    execution_time_ms: 3,
  };
}

function getPendingChanges() {
  return useTableDataStore
    .getState()
    .getPendingChangesForTable(connId, database, table);
}

async function selectRows(count: number) {
  await screen.findByText(previewBody1);
  const checkboxes = screen.getAllByRole("checkbox", { name: /^选择行 / });
  expect(checkboxes.length).toBeGreaterThanOrEqual(count);
  for (let index = 0; index < count; index += 1) {
    fireEvent.click(checkboxes[index]!);
  }
}

describe("TableData 大字段按需加载", () => {
  beforeEach(() => {
    renderToaster();
    vi.clearAllMocks();
    localStorage.clear();
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));
    mockedWriteText.mockResolvedValue(undefined);
    exportedSheets.length = 0;
    vi.mocked(excelExport.exportExcelWithDialog).mockImplementation(
      async (_name, prepare) => {
        const prepared = await prepare();
        try {
          exportedSheets.push(prepared.sheets);
          return true;
        } finally {
          prepared.release();
        }
      }
    );

    useConnectionStore.setState({
      savedConnections: [],
      activeConnections: {
        [connId]: {
          connId,
          config: {
            id: "saved-deferred",
            name: "延迟字段测试",
            host: "localhost",
            port: 3306,
            username: "root",
            database_type: "mysql",
          },
        },
      },
      activeConnId: connId,
      activeConnection: {
        connId,
        config: {
          id: "saved-deferred",
          name: "延迟字段测试",
          host: "localhost",
          port: 3306,
          username: "root",
          database_type: "mysql",
        },
      },
      loading: false,
      error: null,
      showConnectionForm: false,
      editingConnection: null,
    });

    useDatabaseStore.getState().reset();
    useDatabaseStore.setState({
      activeConnId: connId,
      selectedDatabase: database,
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
      tableContentActiveTab: "data",
    });

    useTableDataStore.getState().reset();
    useTableDataStore.setState({
      ...snapshot,
      rows: snapshot.rows.map((row) => [...row]),
      activeTableKey: tableKey,
      tableDataCache: {
        [tableKey]: { ...snapshot, rows: snapshot.rows.map((row) => [...row]) },
      },
      rowSelectionCache: {},
      countCache: {},
      pendingChangesCache: {},
      dataLoading: false,
      totalCountLoading: false,
      totalCountStale: false,
      _filterTrigger: 0,
    });
    useTableColumnSettingsStore.setState({ settings: {} });

    mockApi.queryTableData.mockResolvedValue({
      ...snapshot,
      rows: snapshot.rows.map((row) => [...row]),
      execution_time_ms: 5,
    });
    mockApi.queryTableCount.mockResolvedValue(2);
    mockApi.batchUpdateRows.mockResolvedValue(1);
  });

  afterEach(() => {
    resetTableSlotHeightModuleCacheForTests();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it.each(["export", "json", "insert", "edit"])(
    "%s 完整值读取期间持有租约，卸载后的失败出口释放行载荷",
    async (operation) => {
      const cache = createResultCacheController(1000);
      for (const method of [
        "track",
        "transfer",
        "pin",
        "remove",
        "touch",
        "enforce",
      ] as const) {
        vi.spyOn(resultCacheController, method).mockImplementation(
          cache[method] as never
        );
      }
      // 通过正常加载建立 store 所有权和缓存身份。
      await useTableDataStore.getState().loadData(connId, database, table);
      let fail!: (error: Error) => void;
      mockApi.queryFullRows.mockImplementationOnce(
        () =>
          new Promise((_resolve, reject) => {
            fail = reject;
          })
      );
      const mounted = render(<TableData />);
      await screen.findByText(previewBody1);
      if (operation === "edit")
        fireEvent.doubleClick(screen.getByText(previewBody1));
      else if (operation === "export")
        fireEvent.click(
          screen.getByRole("button", { name: "导出本页为 Excel" })
        );
      else {
        await selectRows(1);
        fireEvent.click(
          screen.getByRole("button", {
            name:
              operation === "json" ? "复制为 JSON 数组" : "复制为 INSERT 语句",
          })
        );
        if (operation === "insert")
          fireEvent.click(
            within(
              await screen.findByRole("dialog", { name: "复制为 INSERT 语句" })
            ).getByRole("button", { name: "复制" })
          );
      }
      await waitFor(() =>
        expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1)
      );
      mounted.unmount();
      const release = cache.pin("pressure");
      cache.track({ key: "pressure", estimatedBytes: 1000, evict: () => {} });
      expect(useTableDataStore.getState().rows).toHaveLength(2);
      await act(async () => fail(new Error("完整值加载失败")));
      await waitFor(() =>
        expect(useTableDataStore.getState().rows).toEqual([])
      );
      expect(mockedWriteText).not.toHaveBeenCalled();
      release();
      cache.remove("pressure");
    }
  );

  it.each(["confirm", "cancel", "unmount"])(
    "编辑弹窗隐藏表页后仍保护结果，在 %s 后释放",
    async (outcome) => {
      const cache = createResultCacheController(1000);
      for (const method of [
        "track",
        "transfer",
        "pin",
        "remove",
        "touch",
        "enforce",
      ] as const) {
        vi.spyOn(resultCacheController, method).mockImplementation(
          cache[method] as never
        );
      }
      await useTableDataStore.getState().loadData(connId, database, table);
      mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
      const mounted = render(<TableData />);
      fireEvent.doubleClick(await screen.findByText(previewBody1));
      const dialog = await screen.findByRole("dialog", { name: "编辑：body" });
      await waitFor(() =>
        expect(within(dialog).getByRole("textbox")).toHaveValue(fullBody1)
      );
      act(() =>
        useDatabaseStore.setState({ tableContentActiveTab: "structure" })
      );
      const release = cache.pin("pressure");
      act(() =>
        cache.track({ key: "pressure", estimatedBytes: 1000, evict: () => {} })
      );
      expect(useTableDataStore.getState().rows).toHaveLength(2);
      if (outcome === "unmount") mounted.unmount();
      else
        fireEvent.click(
          within(dialog).getByRole("button", {
            name: outcome === "confirm" ? "确定" : "取消",
          })
        );
      await waitFor(() =>
        expect(useTableDataStore.getState().rows).toEqual([])
      );
      release();
      cache.remove("pressure");
    }
  );

  it.each(["json-success", "json-error", "export-cancel", "export-error"])(
    "%s 在完整值已取回后仍保护异步操作，结束后释放",
    async (outcome) => {
      const cache = createResultCacheController(1000);
      for (const method of [
        "track",
        "transfer",
        "pin",
        "remove",
        "touch",
        "enforce",
      ] as const) {
        vi.spyOn(resultCacheController, method).mockImplementation(
          cache[method] as never
        );
      }
      await useTableDataStore.getState().loadData(connId, database, table);
      mockApi.queryFullRows.mockResolvedValue(
        fullRowsResult([
          [1, fullBody1],
          [2, fullBody2],
        ])
      );
      let finish!: () => void;
      let fail!: (error: Error) => void;
      if (outcome.startsWith("json"))
        mockedWriteText.mockImplementationOnce(
          () =>
            new Promise((resolve, reject) => {
              finish = () => resolve();
              fail = reject;
            })
        );
      else
        vi.mocked(excelExport.exportExcelWithDialog).mockImplementationOnce(
          async (_name, prepare) => {
            const prepared = await prepare();
            try {
              return await new Promise<boolean>((resolve, reject) => {
                finish = () => resolve(false);
                fail = reject;
              });
            } finally {
              prepared.release();
            }
          }
        );
      const mounted = render(<TableData />);
      await screen.findByText(previewBody1);
      if (outcome.startsWith("json")) {
        await selectRows(1);
        fireEvent.click(
          screen.getByRole("button", { name: "复制为 JSON 数组" })
        );
        await waitFor(() => expect(mockedWriteText).toHaveBeenCalled());
      } else {
        fireEvent.click(
          screen.getByRole("button", { name: "导出本页为 Excel" })
        );
        await waitFor(() => expect(finish).toBeDefined());
      }
      mounted.unmount();
      const release = cache.pin("pressure");
      cache.track({ key: "pressure", estimatedBytes: 1000, evict: () => {} });
      expect(useTableDataStore.getState().rows).toHaveLength(2);
      await act(async () => {
        if (outcome.endsWith("error")) fail(new Error("操作失败"));
        else finish();
      });
      await waitFor(() =>
        expect(useTableDataStore.getState().rows).toEqual([])
      );
      release();
      cache.remove("pressure");
    }
  );

  it("隐藏表页可以回收，返回数据页恢复浏览并清除旧选择", async () => {
    const cache = createResultCacheController(1000);
    for (const method of [
      "track",
      "transfer",
      "pin",
      "remove",
      "touch",
      "enforce",
    ] as const) {
      vi.spyOn(resultCacheController, method).mockImplementation(
        cache[method] as never
      );
    }
    mockApi.queryTableData.mockImplementation(async () => ({
      ...snapshot,
      rows: snapshot.rows.map((row) => [...row]),
      execution_time_ms: 5,
    }));
    await useTableDataStore.getState().loadData(connId, database, table);
    render(<TableData />);
    await selectRows(1);
    act(() =>
      useDatabaseStore.setState({ tableContentActiveTab: "structure" })
    );
    const release = cache.pin("pressure");
    act(() =>
      cache.track({ key: "pressure", estimatedBytes: 1000, evict: () => {} })
    );
    expect(useTableDataStore.getState().rows).toEqual([]);
    expect(
      screen.getByText("结果已释放，请刷新以查看数据")
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "导出本页为 Excel" })
    ).toBeDisabled();
    release();
    cache.remove("pressure");
    act(() => useDatabaseStore.setState({ tableContentActiveTab: "data" }));
    expect(await screen.findByText(previewBody1)).toBeInTheDocument();
    expect(mockApi.queryTableData).toHaveBeenCalledTimes(2);
    expect(
      useTableDataStore.getState().rowSelectionCache[tableKey]
    ).toBeUndefined();
  });

  it("双击延迟字段先加载完整值，修改后以完整原值记录 pending", async () => {
    mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
    render(<TableData />);

    fireEvent.doubleClick(await screen.findByText(previewBody1));
    const dialog = await screen.findByRole("dialog", { name: "编辑：body" });
    const input = within(dialog).getByRole("textbox");
    expect(input).toHaveValue(fullBody1);

    fireEvent.change(input, { target: { value: `${fullBody1}-已修改` } });
    fireEvent.click(within(dialog).getByRole("button", { name: "确定" }));

    await waitFor(() => {
      expect(Array.from(getPendingChanges().values())).toEqual([
        expect.objectContaining({
          colName: "body",
          oldValue: fullBody1,
          newValue: `${fullBody1}-已修改`,
          primaryKeys: { id: 1 },
        }),
      ]);
    });
    expect(mockApi.queryFullRows.mock.calls).toEqual([
      [connId, database, table, "id", [1], undefined, ["body"]],
    ]);
  });

  it("完整值加载后未修改直接确认，不产生 pending", async () => {
    mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
    render(<TableData />);

    fireEvent.doubleClick(await screen.findByText(previewBody1));
    const dialog = await screen.findByRole("dialog", { name: "编辑：body" });
    expect(within(dialog).getByRole("textbox")).toHaveValue(fullBody1);
    fireEvent.click(within(dialog).getByRole("button", { name: "确定" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(getPendingChanges().size).toBe(0);
  });

  it("复制两行 JSON 只批量请求一次，剪贴板只包含完整值", async () => {
    mockApi.queryFullRows.mockResolvedValue(
      fullRowsResult([
        [1, fullBody1],
        [2, fullBody2],
      ])
    );
    render(<TableData />);
    await selectRows(2);

    fireEvent.click(screen.getByRole("button", { name: "复制为 JSON 数组" }));

    await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(1));
    expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1);
    expect(mockApi.queryFullRows.mock.calls[0]).toEqual([
      connId,
      database,
      table,
      "id",
      [1, 2],
      undefined,
      ["body"],
    ]);
    const copied = mockedWriteText.mock.calls[0]?.[0] ?? "";
    expect(JSON.parse(copied)).toEqual([
      { id: 1, body: fullBody1, title: "标题一" },
      { id: 2, body: fullBody2, title: "标题二" },
    ]);
    expect(copied).not.toContain("__deferred_field");
    expect(copied).not.toContain(previewBody1);
    expect(copied).not.toContain(previewBody2);
  });

  it("没有隐藏列时复制 INSERT 也加载完整大字段", async () => {
    mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "复制为 INSERT 语句" }));
    const dialog = await screen.findByRole("dialog", {
      name: "复制为 INSERT 语句",
    });
    expect(
      screen.queryByRole("button", { name: "复制为 INSERT 语句（不含主键）" })
    ).not.toBeInTheDocument();
    expect(within(dialog).getByRole("checkbox", { name: /id/ })).toBeChecked();
    expect(within(dialog).getByText("主键")).toBeInTheDocument();
    expect(
      within(dialog).queryByPlaceholderText("搜索列名...")
    ).not.toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "复制" }));

    await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(1));
    expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1);
    const copied = mockedWriteText.mock.calls[0]?.[0] ?? "";
    expect(copied).toContain(fullBody1);
    expect(copied).toContain("标题一");
    expect(copied).not.toContain("__deferred_field");
    expect(copied).not.toContain(previewBody1);
  });

  it("将勾选行的完整值和未提交编辑按所选列保存到 SQL 文件", async () => {
    vi.mocked(save).mockResolvedValue("/tmp/文章.sql");
    mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
    useDatabaseStore.setState({
      tableStructure: [
        ...structure,
        { ...structure[2], name: "generated_title", extra: "STORED GENERATED" },
      ],
    });
    useTableDataStore
      .getState()
      .setPendingChange(
        connId,
        database,
        table,
        buildPendingChangeKey({ id: 1 }, "title"),
        {
          rowKey: 0,
          primaryKeys: { id: 1 },
          colName: "title",
          oldValue: "标题一",
          newValue: "小明's 标题",
        }
      );
    render(<TableData />);
    expect(
      screen.queryByRole("button", { name: "导出选中行为 SQL" })
    ).toBeNull();
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "导出选中行为 SQL" }));
    const dialog = await screen.findByRole("dialog", {
      name: "导出选中行为 SQL",
    });
    expect(
      within(dialog).queryByRole("checkbox", { name: "generated_title" })
    ).toBeNull();
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /id/ }));
    fireEvent.click(
      within(dialog).getByRole("button", { name: "选择保存路径" })
    );

    await waitFor(() => {
      expect(mockApi.writeTextFile).toHaveBeenCalledWith(
        "/tmp/文章.sql",
        `INSERT INTO \`articles\` (\`body\`, \`title\`) VALUES ('${fullBody1}', '小明''s 标题');\n`
      );
    });
    expect(save).toHaveBeenCalledWith({
      defaultName: "articles_selected.sql",
      filters: [{ name: "SQL", extensions: ["sql"] }],
    });
    expect(mockApi.queryFullRows.mock.calls).toEqual([
      [connId, database, table, "id", [1], undefined, ["body"]],
    ]);
    expect(mockedWriteText).not.toHaveBeenCalled();
  });

  it("只读连接也能选中行导出，取消保存时不读取完整字段", async () => {
    vi.mocked(save).mockResolvedValue(null);
    const connection = useConnectionStore.getState().activeConnection!;
    useConnectionStore.setState({
      activeConnection: {
        ...connection,
        config: { ...connection.config, read_only: true },
      },
    });
    render(<TableData />);
    await selectRows(1);
    expect(screen.queryByRole("button", { name: /删除选中的/ })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "导出选中行为 SQL" }));
    const dialog = await screen.findByRole("dialog", {
      name: "导出选中行为 SQL",
    });
    await act(async () => {
      fireEvent.click(
        within(dialog).getByRole("button", { name: "选择保存路径" })
      );
    });

    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
    expect(mockApi.writeTextFile).not.toHaveBeenCalled();
  });

  it("等待保存路径时页面发生变化会取消选中行导出", async () => {
    let choosePath!: (path: string) => void;
    vi.mocked(save).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          choosePath = resolve;
        })
    );
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "导出选中行为 SQL" }));
    const dialog = await screen.findByRole("dialog", {
      name: "导出选中行为 SQL",
    });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "选择保存路径" })
    );

    await act(async () => {
      useTableDataStore.setState({ page: 2, rows: [[3, "另一页", "标题三"]] });
    });
    await act(async () => choosePath("/tmp/文章.sql"));

    expect(await screen.findByText(/页面或所选行已变化/)).toBeInTheDocument();
    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
    expect(mockApi.writeTextFile).not.toHaveBeenCalled();
  });

  it("选中行仅有二进制预览时拒绝将占位符保存为 SQL 值", async () => {
    vi.mocked(save).mockResolvedValue("/tmp/文章.sql");
    useDatabaseStore.setState({
      tableStructure: structure.map((column) =>
        column.name === "body" ? { ...column, column_type: "longblob" } : column
      ),
    });
    mockApi.queryFullRows.mockResolvedValue(
      fullRowsResult([[1, "[binary 3 bytes]"]])
    );
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "导出选中行为 SQL" }));
    const dialog = await screen.findByRole("dialog", {
      name: "导出选中行为 SQL",
    });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "选择保存路径" })
    );

    expect(
      await screen.findByText(/字段 body 仅有二进制预览/)
    ).toBeInTheDocument();
    expect(mockApi.writeTextFile).not.toHaveBeenCalled();
  });

  describe.each([
    ["复制为 INSERT 语句", "复制"],
    ["导出选中行为 SQL", "选择保存路径"],
  ])("二进制占位内容：%s", (action, confirm) => {
    const placeholder = "[binary 3 bytes]";

    async function output(databaseType: DatabaseType, columnType: string) {
      vi.mocked(save).mockResolvedValue("/tmp/文章.sql");
      useConnectionStore.setState((state) => ({
        activeConnection: {
          ...state.activeConnection!,
          config: {
            ...state.activeConnection!.config,
            database_type: databaseType,
          },
        },
      }));
      useDatabaseStore.setState({
        tableStructure: structure.map((column) =>
          column.name === "body"
            ? { ...column, column_type: columnType }
            : column
        ),
      });
      const rows = [[1, placeholder, "标题一"]];
      useTableDataStore.setState({
        rows,
        tableDataCache: { [tableKey]: { ...snapshot, rows } },
      });
      mockApi.queryTableData.mockResolvedValue({
        ...snapshot,
        rows,
        execution_time_ms: 5,
      });
      render(<TableData />);
      await screen.findByText(placeholder);
      mockApi.queryTableCount.mockClear();
      fireEvent.click(screen.getAllByRole("checkbox", { name: /^选择行 / })[0]!);
      fireEvent.click(screen.getByRole("button", { name: action }));
      const dialog = await screen.findByRole("dialog", { name: action });
      fireEvent.click(within(dialog).getByRole("button", { name: confirm }));
    }

    async function expectRejected() {
      expect(
        await screen.findByText(/字段 body 仅有二进制预览/)
      ).toBeInTheDocument();
      expect(mockedWriteText).not.toHaveBeenCalled();
      expect(mockApi.writeTextFile).not.toHaveBeenCalled();
    }

    async function expectWritten() {
      await waitFor(() =>
        expect([
          ...mockedWriteText.mock.calls.map(([sql]) => sql),
          ...mockApi.writeTextFile.mock.calls.map(([, sql]) => sql),
        ]).toEqual([expect.stringContaining(`'${placeholder}'`)])
      );
    }

    it.each<[DatabaseType, string]>([
      ["mysql", "longblob"],
      ["mysql", "varbinary(16)"],
      ["mysql", "point"],
      ["sqlserver", "varbinary(max)"],
      ["sqlserver", "hierarchyid"],
      ["sqlserver", "sql_variant"],
    ])("%s 的 %s 列不写入占位内容", async (databaseType, columnType) => {
      await output(databaseType, columnType);
      await expectRejected();
    });

    it.each<[DatabaseType, string]>([
      ["mysql", "longtext"],
      ["mysql", "varchar(255)"],
      ["mysql", "enum('[binary 3 bytes]')"],
      ["sqlserver", "nvarchar(max)"],
      ["sqlserver", "char(20)"],
      ["postgres", "text"],
      ["postgres", "citext"],
      ["clickhouse", "Nullable(String)"],
    ])("%s 的 %s 列保留同样的真实文本", async (databaseType, columnType) => {
      await output(databaseType, columnType);
      await expectWritten();
      expect(mockApi.queryTableCount).not.toHaveBeenCalled();
    });

    // SQLite 的任何列都能存 BLOB，列类型说明不了值的类型。
    it.each([
      ["TEXT", 1],
      ["TEXT", 0],
      ["BLOB", 1],
    ])("SQLite 的 %s 列按实际存储的类型判断：%i", async (columnType, blobs) => {
      mockApi.queryTableCount.mockResolvedValue(blobs);
      await output("sqlite", columnType);
      await (blobs > 0 ? expectRejected() : expectWritten());
      expect(mockApi.queryTableCount).toHaveBeenCalledExactlyOnceWith(
        connId,
        database,
        table,
        `typeof("body") = 'blob' AND length("body") IN (3)`
      );
    });
  });

  it.each([
    ["复制为 INSERT 语句", "复制"],
    ["导出选中行为 SQL", "选择保存路径"],
  ])("SQLite 的非 UTF-8 占位内容不会写进语句：%s", async (action, confirm) => {
    vi.mocked(save).mockResolvedValue("/tmp/文章.sql");
    useConnectionStore.setState((state) => ({
      activeConnection: {
        ...state.activeConnection!,
        config: { ...state.activeConnection!.config, database_type: "sqlite" },
      },
    }));
    const rows = [[1, "[非 UTF-8 文本 1 字节]", "标题一"]];
    useTableDataStore.setState({
      rows,
      tableDataCache: { [tableKey]: { ...snapshot, rows } },
    });
    mockApi.queryTableData.mockResolvedValue({
      ...snapshot,
      rows,
      execution_time_ms: 5,
    });
    render(<TableData />);
    await screen.findByText("[非 UTF-8 文本 1 字节]");
    fireEvent.click(screen.getAllByRole("checkbox", { name: /^选择行 / })[0]!);

    fireEvent.click(screen.getByRole("button", { name: action }));
    const dialog = await screen.findByRole("dialog", { name: action });
    fireEvent.click(within(dialog).getByRole("button", { name: confirm }));

    expect(
      await screen.findByText(/字段 body 含非 UTF-8 文本/)
    ).toBeInTheDocument();
    expect(mockedWriteText).not.toHaveBeenCalled();
    expect(mockApi.writeTextFile).not.toHaveBeenCalled();
  });

  it("取消保存不读取完整字段或固定导出数据", async () => {
    vi.mocked(excelExport.exportExcelWithDialog).mockResolvedValueOnce(false);
    const pin = vi.spyOn(resultCacheController, "pin");
    render(<TableData />);
    await screen.findByText(previewBody1);
    pin.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "导出本页为 Excel" }));

    await waitFor(() =>
      expect(excelExport.exportExcelWithDialog).toHaveBeenCalled()
    );
    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
    expect(exportedSheets).toEqual([]);
    expect(pin).not.toHaveBeenCalled();
  });

  it("保存对话框期间切页后拒绝导出旧页，且不读取完整字段", async () => {
    let choosePath!: () => void;
    vi.mocked(excelExport.exportExcelWithDialog).mockImplementationOnce(
      async (_name, prepare) => {
        await new Promise<void>((resolve) => {
          choosePath = resolve;
        });
        const prepared = await prepare();
        exportedSheets.push(prepared.sheets);
        prepared.release();
        return true;
      }
    );
    render(<TableData />);
    await screen.findByText(previewBody1);
    fireEvent.click(screen.getByRole("button", { name: "导出本页为 Excel" }));
    await waitFor(() => expect(choosePath).toBeDefined());
    act(() => useTableDataStore.setState({ page: 2 }));
    await act(async () => choosePath());

    expect(await screen.findByText(/页面已变化.*重新/)).toBeInTheDocument();
    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
    expect(exportedSheets).toEqual([]);
  });

  it("保存路径返回时同步切页再切回仍拒绝旧代次，且不回查", async () => {
    vi.mocked(excelExport.exportExcelWithDialog).mockImplementationOnce(
      async (_name, prepare) => {
        useTableDataStore.setState({ page: 2 });
        useTableDataStore.setState({ page: 1 });
        const prepared = await prepare();
        exportedSheets.push(prepared.sheets);
        prepared.release();
        return true;
      }
    );
    render(<TableData />);
    await screen.findByText(previewBody1);
    fireEvent.click(screen.getByRole("button", { name: "导出本页为 Excel" }));
    expect(await screen.findByText(/页面已变化.*重新/)).toBeInTheDocument();
    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
  });

  it("导出固定可见列与待提交编辑，完整字段返回前切页不混入新数据", async () => {
    let finish!: (result: ReturnType<typeof fullRowsResult>) => void;
    mockApi.queryFullRows.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        })
    );
    useTableColumnSettingsStore.setState({
      settings: {
        "saved-deferred|mydb|articles": {
          columnWidths: {},
          hiddenColumns: ["title"],
        },
      },
    });
    const pending = {
      rowKey: 0,
      colName: "body",
      oldValue: deferredBody1,
      newValue: "导出时编辑",
      primaryKeys: { id: 1 },
    };
    const changeKey = buildPendingChangeKey({ id: 1 }, "body");
    useTableDataStore
      .getState()
      .setPendingChange(connId, database, table, changeKey, pending);
    render(<TableData />);
    fireEvent.click(
      await screen.findByRole("button", { name: "导出本页为 Excel" })
    );
    await waitFor(() => expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1));
    act(() => {
      useTableDataStore
        .getState()
        .setPendingChange(connId, database, table, changeKey, {
          ...pending,
          newValue: "后续编辑",
        });
      useTableDataStore.setState({
        page: 2,
        rows: [[3, "下一页", "下一页标题"]],
      });
    });
    await act(async () =>
      finish(
        fullRowsResult([
          [1, fullBody1],
          [2, fullBody2],
        ])
      )
    );

    await waitFor(() =>
      expect(exportedSheets).toEqual([
        [
          {
            sheet: "articles",
            data: [
              ["id", "body"],
              [1, "导出时编辑"],
              [2, fullBody2],
            ],
          },
        ],
      ])
    );
    expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1);
  });

  it("导出 Excel 前批量加载完整大字段并传给工作簿生成器", async () => {
    mockApi.queryFullRows.mockResolvedValue(
      fullRowsResult([
        [1, fullBody1],
        [2, fullBody2],
      ])
    );
    render(<TableData />);

    fireEvent.click(
      await screen.findByRole("button", { name: "导出本页为 Excel" })
    );

    await waitFor(() => expect(exportedSheets).toHaveLength(1));
    expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1);
    expect(exportedSheets[0]).toEqual([
      {
        sheet: "articles",
        data: [
          ["id", "body", "title"],
          [1, fullBody1, "标题一"],
          [2, fullBody2, "标题二"],
        ],
      },
    ]);
  });

  it.each([
    ["有主键", "PRI"],
    ["无主键", ""],
  ])(
    "%s的表复制和导出直接使用页面中完整的 FLOAT 值，不需要回查",
    async (_name, key) => {
      const floats = [16777216, 123456.79, -0.1, 1e-30, 3.4e38, null];
      const pageSnapshot = {
        ...snapshot,
        columns: ["id", "f", "z"],
        rows: floats.map((value, index) => [index, value, "000016777216"]),
        total: floats.length,
      };
      useDatabaseStore.setState({
        tableStructure: [
          { ...structure[0]!, key },
          { ...structure[2]!, name: "f", column_type: "float" },
          {
            ...structure[2]!,
            name: "z",
            column_type: "float unsigned zerofill",
          },
        ],
      });
      useTableDataStore.setState({
        ...pageSnapshot,
        activeTableKey: tableKey,
        tableDataCache: { [tableKey]: pageSnapshot },
      });
      vi.mocked(save).mockResolvedValue("/tmp/floats.sql");
      render(<TableData />);
      await screen.findByText("123456.79");
      for (const box of screen.getAllByRole("checkbox", { name: /^选择行 / }))
        fireEvent.click(box);

      const sql = ["16777216", "123456.79", "-0.1", "1e-30", "3.4e+38", "NULL"]
        .map(
          (value, index) =>
            `INSERT INTO \`articles\` (\`id\`, \`f\`, \`z\`) VALUES (${index}, ${value}, '000016777216');`
        )
        .join("\n");
      fireEvent.click(
        screen.getByRole("button", { name: "复制为 INSERT 语句" })
      );
      fireEvent.click(
        within(
          await screen.findByRole("dialog", { name: "复制为 INSERT 语句" })
        ).getByRole("button", { name: "复制" })
      );
      await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(1));
      expect(mockedWriteText.mock.calls[0]![0]).toBe(sql);

      fireEvent.click(screen.getByRole("button", { name: "导出选中行为 SQL" }));
      fireEvent.click(
        within(
          await screen.findByRole("dialog", { name: "导出选中行为 SQL" })
        ).getByRole("button", { name: "选择保存路径" })
      );
      await waitFor(() =>
        expect(mockApi.writeTextFile).toHaveBeenCalledWith(
          "/tmp/floats.sql",
          `${sql}\n`
        )
      );

      fireEvent.click(screen.getByRole("button", { name: "复制为 JSON 数组" }));
      await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(2));
      expect(JSON.parse(mockedWriteText.mock.calls[1]![0])).toEqual(
        floats.map((f, id) => ({ id, f, z: "000016777216" }))
      );

      fireEvent.click(screen.getByRole("button", { name: "导出本页为 Excel" }));
      await waitFor(() => expect(exportedSheets).toHaveLength(1));
      expect(exportedSheets[0]![0]!.data).toEqual([
        ["id", "f", "z"],
        ...pageSnapshot.rows,
      ]);
      expect(mockApi.queryFullRows).not.toHaveBeenCalled();
    }
  );

  it("完整值请求失败时不把标记或预览写入剪贴板", async () => {
    mockApi.queryFullRows.mockRejectedValue(new Error("完整值读取失败"));
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "复制为 JSON 数组" }));

    await waitFor(() => {
      expect(
        screen.getByText(/复制 JSON 失败.*完整值读取失败/)
      ).toBeInTheDocument();
    });
    expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1);
    expect(mockedWriteText).not.toHaveBeenCalled();
    expect(getPendingChanges().size).toBe(0);
  });

  it("复制期间切页拒绝旧页完整值响应", async () => {
    let resolveRows!: (value: ReturnType<typeof fullRowsResult>) => void;
    mockApi.queryFullRows.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveRows = resolve;
        })
    );
    render(<TableData />);
    await selectRows(1);
    fireEvent.click(screen.getByRole("button", { name: "复制为 JSON 数组" }));
    await waitFor(() => expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1));
    act(() =>
      useTableDataStore.setState({ page: 2, rows: [[3, "新页", "新标题"]] })
    );
    await act(async () => {
      resolveRows(fullRowsResult([[1, fullBody1]]));
    });
    await screen.findByText(/复制 JSON 失败.*页面已变化/);
    expect(mockedWriteText).not.toHaveBeenCalled();
  });

  it("隐藏字段复制 INSERT 按列名批量补齐完整值", async () => {
    useTableDataStore.setState({
      columns: ["id", "title"],
      rows: [[1, "标题一"]],
    });
    mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
    render(<TableData />);
    await screen.findByText("标题一");
    fireEvent.click(screen.getAllByRole("checkbox", { name: /^选择行 / })[0]!);
    fireEvent.click(screen.getByRole("button", { name: "复制为 INSERT 语句" }));
    const dialog = await screen.findByRole("dialog", {
      name: "复制为 INSERT 语句",
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "复制" }));
    await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(1));
    expect(mockApi.queryFullRows.mock.calls).toEqual([
      [connId, database, table, "id", [1], undefined, ["body"]],
    ]);
    expect(mockedWriteText.mock.calls[0][0]).toContain(fullBody1);
    expect(mockedWriteText.mock.calls[0][0]).not.toContain(previewBody1);
  });

  it("刷新后才返回的完整值不写入剪贴板", async () => {
    let resolveFullRows!: (value: ReturnType<typeof fullRowsResult>) => void;
    mockApi.queryFullRows.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveFullRows = resolve;
        })
    );
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "复制为 JSON 数组" }));
    await waitFor(() => expect(mockApi.queryFullRows).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: "刷新数据" }));
    await act(async () => {
      resolveFullRows(fullRowsResult([[1, fullBody1]]));
      await Promise.resolve();
    });

    await waitFor(() => {
      expect(screen.getByText(/页面已变化/)).toBeInTheDocument();
    });
    expect(mockedWriteText).not.toHaveBeenCalled();
    expect(getPendingChanges().size).toBe(0);
  });

  it("PostgreSQL 的同形 JSON 对象按真实值复制，不触发 MySQL 大字段回源", async () => {
    const postgresConnection = {
      connId,
      config: {
        id: "saved-deferred",
        name: "PostgreSQL JSON 测试",
        host: "localhost",
        port: 5432,
        username: "postgres",
        database_type: "postgres" as const,
      },
    };
    useConnectionStore.setState({
      activeConnections: { [connId]: postgresConnection },
      activeConnection: postgresConnection,
    });
    render(<TableData />);
    await screen.findByText("标题一");
    fireEvent.click(screen.getAllByRole("checkbox", { name: /^选择行 / })[0]!);

    fireEvent.click(screen.getByRole("button", { name: "复制为 JSON 数组" }));

    await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(1));
    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
    expect(JSON.parse(mockedWriteText.mock.calls[0]![0])).toEqual([
      { id: 1, body: deferredBody1, title: "标题一" },
    ]);
  });

  it("取消勾选主键后 INSERT 不含该列", async () => {
    mockApi.queryFullRows.mockResolvedValue(fullRowsResult([[1, fullBody1]]));
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "复制为 INSERT 语句" }));
    const dialog = await screen.findByRole("dialog", {
      name: "复制为 INSERT 语句",
    });
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /id/ }));
    fireEvent.click(within(dialog).getByRole("button", { name: "复制" }));

    await waitFor(() => expect(mockedWriteText).toHaveBeenCalledTimes(1));
    const copied = mockedWriteText.mock.calls[0]?.[0] ?? "";
    expect(copied).toContain("`body`");
    expect(copied).toContain("`title`");
    expect(copied).not.toContain("`id`");
  });

  it("所选列不在当前页且无法补齐时提示未加载且不写剪贴板", async () => {
    const pageColumns = ["id", "title"];
    const pageRows = [[1, "标题一"]];
    const pageSnapshot = {
      ...snapshot,
      columns: pageColumns,
      rows: pageRows,
      total: 1,
    };
    useDatabaseStore.setState({
      tableStructure: [
        { ...structure[0], key: "" },
        structure[2],
        {
          name: "secret",
          column_type: "varchar(255)",
          nullable: true,
          key: "",
          default_value: null,
          extra: "",
          comment: "",
        },
      ],
    });
    useTableDataStore.setState({
      ...pageSnapshot,
      activeTableKey: tableKey,
      tableDataCache: { [tableKey]: pageSnapshot },
    });

    render(<TableData />);
    await screen.findByText("标题一");
    fireEvent.click(screen.getByRole("checkbox", { name: /^选择行 / }));

    fireEvent.click(screen.getByRole("button", { name: "复制为 INSERT 语句" }));
    const dialog = await screen.findByRole("dialog", {
      name: "复制为 INSERT 语句",
    });
    expect(
      within(dialog).getByRole("checkbox", { name: "secret" })
    ).toBeChecked();
    fireEvent.click(within(dialog).getByRole("button", { name: "复制" }));

    await waitFor(() => {
      expect(
        screen.getByText(
          /字段 secret 未加载，无法生成 INSERT 语句，可取消勾选这些列/
        )
      ).toBeInTheDocument();
    });
    expect(mockedWriteText).not.toHaveBeenCalled();
    expect(mockApi.queryFullRows).not.toHaveBeenCalled();
  });

  it("全部取消勾选后不能复制，取消不写剪贴板", async () => {
    render(<TableData />);
    await selectRows(1);

    fireEvent.click(screen.getByRole("button", { name: "复制为 INSERT 语句" }));
    const dialog = await screen.findByRole("dialog", {
      name: "复制为 INSERT 语句",
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "全不选" }));
    expect(
      within(dialog).getByRole("button", { name: "复制" })
    ).toBeDisabled();
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));

    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "复制为 INSERT 语句" })
      ).not.toBeInTheDocument()
    );
    expect(mockedWriteText).not.toHaveBeenCalled();
  });
});
