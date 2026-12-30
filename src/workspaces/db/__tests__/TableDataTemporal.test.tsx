import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { TableData } from "../components/table/TableData";
import { resetTableSlotHeightModuleCacheForTests } from "../components/table/tableDataUtils";
import { renderToaster } from "./renderToaster";
import * as api from "../services/tauriCommands";
import { useConnectionStore } from "../stores/connectionStore";
import { useDatabaseStore } from "../stores/databaseStore";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";
import { useTableColumnSettingsStore } from "../stores/tableColumnSettingsStore";
import type { ColumnInfo } from "../types";

vi.mock("../services/tauriCommands");

const mockApi = vi.mocked(api);
const tableKey = "conn-temporal|mydb|events";
const originalDateTime = "2026-09-21 13:14:15";
const connection = {
  connId: "conn-temporal",
  config: {
    id: "saved-temporal",
    name: "日期时间测试",
    host: "localhost",
    port: 3306,
    username: "root",
  },
};
const structure: ColumnInfo[] = [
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
    name: "event_date",
    column_type: "date",
    nullable: false,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
  {
    name: "occurred_at",
    column_type: "datetime",
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  },
];
const snapshot = {
  columns: ["id", "event_date", "occurred_at"],
  rows: [[1, "2026-09-21", originalDateTime]],
  total: 1,
  page: 1,
  pageSize: 50,
  sortFields: [],
  whereClause: "",
  filterRows: [],
  dataError: null,
  executionTime: 5,
  lastSelectColumns: undefined,
};

function getPendingChanges() {
  return useTableUiStore
    .getState()
    .getPendingChangesForTable("conn-temporal", "mydb", "events");
}

/** 从弹窗中字段旁的按钮打开面板并选择日期。 */
async function selectCalendarDate(
  dialog: HTMLElement,
  field: string,
  date: string,
  confirmTime = false
) {
  fireEvent.click(
    within(dialog).getByRole("button", { name: new RegExp(`^${field}：选择`) })
  );
  const panel = await screen.findByRole("dialog", { name: /^选择日期/ });
  fireEvent.click(within(panel).getByRole("button", { name: date }));
  if (confirmTime) {
    fireEvent.click(within(panel).getByRole("button", { name: "确定" }));
  }
}

/** 由测试决定何时完成的异步调用。 */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** 打开新增行弹窗并填好必填字段。 */
async function openFilledInsertDialog() {
  fireEvent.click(screen.getByLabelText("新增行"));
  const dialog = await screen.findByRole("dialog", { name: "新增行" });
  const input = within(dialog).getByRole("textbox", { name: "event_date" });
  fireEvent.change(input, { target: { value: "2026-09-22" } });
  return {
    dialog,
    input,
    submit: within(dialog).getByRole("button", { name: "插入" }),
    cancel: within(dialog).getByRole("button", { name: "取消" }),
  };
}

describe("TableData 日期时间编辑", () => {
  beforeEach(() => {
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

    mockApi.queryTableData.mockResolvedValue({
      columns: snapshot.columns,
      rows: snapshot.rows,
      total: 1,
      execution_time_ms: 5,
    });
    mockApi.queryTableCount.mockResolvedValue(1);
    mockApi.insertRow.mockResolvedValue(1);
    mockApi.batchUpdateRows.mockResolvedValue(1);

    useConnectionStore.setState({
      savedConnections: [],
      activeConnections: { "conn-temporal": connection },
      activeConnId: "conn-temporal",
      activeConnection: connection,
      loading: false,
      error: null,
      showConnectionForm: false,
      editingConnection: null,
    });
    useDatabaseStore.getState().reset();
    useDatabaseStore.setState({
      activeConnId: "conn-temporal",
      selectedDatabase: "mydb",
      selectedTable: "events",
      tableStructure: structure,
      selectedTableInfo: {
        name: "events",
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
      ...snapshot,
      activeTableKey: tableKey,
      tableDataCache: { [tableKey]: snapshot },
    });
    useTableColumnSettingsStore.setState({ settings: {} });
  });

  afterEach(() => {
    resetTableSlotHeightModuleCacheForTests();
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("新增行的日期选择器将 SQL 日期字符串传给插入接口", async () => {
    vi.setSystemTime(new Date(2026, 8, 21, 13, 14, 15));
    render(<TableData />);
    fireEvent.click(screen.getByLabelText("新增行"));

    const dialog = await screen.findByRole("dialog", { name: "新增行" });
    // 必填字段未填时提示且不提交。
    fireEvent.click(within(dialog).getByRole("button", { name: "插入" }));
    expect(within(dialog).getByText("event_date 不能为空")).toBeInTheDocument();
    expect(within(dialog).queryByText("id 不能为空")).not.toBeInTheDocument();
    expect(mockApi.insertRow).not.toHaveBeenCalled();

    await selectCalendarDate(dialog, "event_date", "2026-09-22");
    expect(
      within(dialog).getByRole("textbox", { name: "event_date" })
    ).toHaveValue("2026-09-22");
    fireEvent.click(within(dialog).getByRole("button", { name: "插入" }));

    await waitFor(() => {
      expect(mockApi.insertRow).toHaveBeenCalledWith(
        "conn-temporal",
        "mydb",
        "events",
        { event_date: "2026-09-22" }
      );
    });
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "新增行" })
      ).not.toBeInTheDocument();
    });
  });

  it("插入失败时提示错误，弹窗保持打开并保留已填内容，可直接重试", async () => {
    renderToaster();
    mockApi.insertRow.mockRejectedValueOnce("连接超时");
    render(<TableData />);
    fireEvent.click(screen.getByLabelText("新增行"));
    const dialog = await screen.findByRole("dialog", { name: "新增行" });
    const input = within(dialog).getByRole("textbox", { name: "event_date" });
    fireEvent.change(input, { target: { value: "2026-09-22" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "插入" }));

    expect(await screen.findByText("插入失败：连接超时")).toBeInTheDocument();
    expect(screen.queryByText("插入成功")).not.toBeInTheDocument();
    expect(input).toHaveValue("2026-09-22");

    fireEvent.click(within(dialog).getByRole("button", { name: "插入" }));
    expect(await screen.findByText("插入成功")).toBeInTheDocument();
    expect(dialog).not.toBeInTheDocument();
  });

  it("重新渲染前连点两次“插入”只写入一次", async () => {
    const write = deferred<number>();
    mockApi.insertRow.mockReturnValue(write.promise);
    render(<TableData />);
    const { dialog, submit } = await openFilledInsertDialog();

    // 同一个 act 内两次点击之间不会重新渲染，按钮尚未禁用。
    act(() => {
      submit.click();
      submit.click();
    });
    expect(mockApi.insertRow).toHaveBeenCalledTimes(1);

    await act(async () => write.resolve(1));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(mockApi.insertRow).toHaveBeenCalledTimes(1);
  });

  it("写入和随后的刷新期间锁定弹窗并显示进行中，完成后关闭", async () => {
    const write = deferred<number>();
    const reload = deferred<Awaited<ReturnType<typeof api.queryTableData>>>();
    mockApi.insertRow.mockReturnValue(write.promise);
    render(<TableData />);
    const { dialog, submit, cancel } = await openFilledInsertDialog();
    expect(submit).toHaveAttribute("aria-busy", "false");
    mockApi.queryTableData.mockClear();
    mockApi.queryTableData.mockReturnValue(reload.promise);

    const expectLocked = () => {
      expect(submit).toBeDisabled();
      expect(submit).toHaveAttribute("aria-busy", "true");
      expect(cancel).toBeDisabled();
      expect(
        within(dialog).queryByRole("button", { name: "关闭弹窗" })
      ).not.toBeInTheDocument();
      fireEvent.click(submit);
      fireEvent.keyDown(dialog, { key: "Escape" });
      expect(dialog).toBeInTheDocument();
      expect(mockApi.insertRow).toHaveBeenCalledTimes(1);
    };

    fireEvent.click(submit);
    expectLocked();

    await act(async () => write.resolve(1));
    await waitFor(() => expect(mockApi.queryTableData).toHaveBeenCalled());
    expectLocked();

    await act(async () =>
      reload.resolve({
        columns: snapshot.columns,
        rows: snapshot.rows,
        total: 1,
        execution_time_ms: 5,
      })
    );
    await waitFor(() => expect(dialog).not.toBeInTheDocument());

    // 再次打开是全新的弹窗，不残留进行中状态。
    const reopened = await openFilledInsertDialog();
    expect(reopened.submit).toBeEnabled();
  });

  it("写入失败后解除锁定，可取消也可再次提交", async () => {
    renderToaster();
    const write = deferred<number>();
    mockApi.insertRow.mockReturnValueOnce(write.promise);
    render(<TableData />);
    const { dialog, input, submit, cancel } = await openFilledInsertDialog();
    fireEvent.click(submit);
    expect(submit).toBeDisabled();

    await act(async () => write.reject("连接超时"));
    expect(await screen.findByText("插入失败：连接超时")).toBeInTheDocument();
    expect(submit).toBeEnabled();
    expect(submit).toHaveAttribute("aria-busy", "false");
    expect(cancel).toBeEnabled();
    expect(input).toHaveValue("2026-09-22");

    fireEvent.click(submit);
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(mockApi.insertRow).toHaveBeenCalledTimes(2);
  });

  it("已写入但刷新失败时仍视为插入成功并关闭弹窗", async () => {
    renderToaster();
    render(<TableData />);
    const { dialog, submit } = await openFilledInsertDialog();
    mockApi.queryTableData.mockRejectedValue("刷新超时");
    fireEvent.click(submit);

    expect(await screen.findByText("插入成功")).toBeInTheDocument();
    expect(screen.queryByText(/插入失败/)).not.toBeInTheDocument();
    expect(dialog).not.toBeInTheDocument();
    expect(await screen.findByText("刷新超时")).toBeInTheDocument();
    expect(mockApi.insertRow).toHaveBeenCalledTimes(1);
  });

  it("双击日期时间单元格打开选择器，取消后不留下待提交修改", async () => {
    render(<TableData />);
    fireEvent.doubleClick(await screen.findByText(originalDateTime));

    const dialog = await screen.findByRole("dialog", {
      name: "编辑：occurred_at",
    });
    const input = within(dialog).getByRole("textbox", { name: "occurred_at" });
    expect(input).toHaveValue(originalDateTime);
    await selectCalendarDate(dialog, "occurred_at", "2026-09-22", true);
    expect(input).toHaveValue("2026-09-22 13:14:15");
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    );
    expect(screen.getByText(originalDateTime)).toBeInTheDocument();
    expect(getPendingChanges().size).toBe(0);
    expect(mockApi.batchUpdateRows).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", { name: /提交修改/ })
    ).not.toBeInTheDocument();
  });

  it("日期时间经单元格确认和复核选择器修改后原样提交，不发生时区转换", async () => {
    render(<TableData />);
    fireEvent.doubleClick(await screen.findByText(originalDateTime));

    const editDialog = await screen.findByRole("dialog", {
      name: "编辑：occurred_at",
    });
    await selectCalendarDate(editDialog, "occurred_at", "2026-09-22", true);
    fireEvent.click(within(editDialog).getByRole("button", { name: "确定" }));

    await waitFor(() => {
      expect(Array.from(getPendingChanges().values())).toEqual([
        expect.objectContaining({
          colName: "occurred_at",
          oldValue: "2026-09-21 13:14:15",
          newValue: "2026-09-22 13:14:15",
          primaryKeys: { id: 1 },
        }),
      ]);
    });
    expect(mockApi.batchUpdateRows).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: /提交修改/ }));

    const reviewDialog = await screen.findByRole("dialog", {
      name: /确认提交修改/,
    });
    const reviewInput = within(reviewDialog).getByRole("textbox", {
      name: "occurred_at",
    });
    expect(reviewInput).toHaveValue("2026-09-22 13:14:15");
    await selectCalendarDate(reviewDialog, "occurred_at", "2026-09-23", true);
    fireEvent.click(
      within(reviewDialog).getByRole("button", { name: "全部提交" })
    );

    await waitFor(() => {
      expect(mockApi.batchUpdateRows).toHaveBeenCalledWith(
        "conn-temporal",
        "mydb",
        "events",
        [
          {
            primaryKeys: { id: 1 },
            updates: { occurred_at: "2026-09-23 13:14:15" },
          },
        ]
      );
      expect(getPendingChanges().size).toBe(0);
    });
  });
});
