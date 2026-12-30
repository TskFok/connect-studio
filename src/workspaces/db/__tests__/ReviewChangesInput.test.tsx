import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ReviewChangesModal } from "../components/table/tableData/ReviewChangesModal";
import { usePendingEdits } from "../components/table/tableData/usePendingEdits";
import { buildPendingChangeKey } from "../components/table/tableDataRowKeys";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";
import type { DatabaseType } from "../types";
import * as api from "../services/tauriCommands";

vi.mock("../services/tauriCommands", () => ({
  batchUpdateRows: vi.fn(),
  queryTableData: vi.fn(),
  queryTableCount: vi.fn(),
}));

const mockApi = vi.mocked(api);

const COLUMN_TYPES: Record<string, string> = {
  price: "double",
  stock: "bigint",
  note: "varchar(20)",
  created_at: "datetime",
  active: "bool",
  founded: "year",
};

/** 与 TableData 相同的接线：弹窗读写真实的待提交状态。 */
function Harness({ databaseType }: { databaseType: DatabaseType }) {
  const store = useTableDataStore();
  const tableUi = useTableUiStore();
  const edits = usePendingEdits({
    connId: "c",
    database: "db",
    table: "t",
    pendingChangesCache: tableUi.pendingChangesCache,
    setPendingChange: tableUi.setPendingChange,
    removePendingChange: tableUi.removePendingChange,
    clearPendingChanges: tableUi.clearPendingChanges,
    batchUpdateCells: store.batchUpdateCells,
  });
  return (
    <>
      <button onClick={() => edits.setReviewModalOpen(true)}>打开</button>
      <ReviewChangesModal
        open={edits.reviewModalOpen}
        pendingChanges={edits.pendingChanges}
        pendingCount={edits.pendingCount}
        submitLoading={edits.submitLoading}
        showInvisibleChars={false}
        columnTypesByName={COLUMN_TYPES}
        currentDatabaseType={databaseType}
        database="db"
        table="t"
        onSubmit={edits.handleSubmitAll}
        onCancel={edits.handleCloseReview}
        onUpdateValue={edits.handleUpdatePendingValue}
        onFinishEdit={edits.handleDropUnchanged}
        onRemove={edits.handleRemovePending}
      />
    </>
  );
}

const pending = () =>
  useTableUiStore.getState().getPendingChangesForTable("c", "db", "t");

function addPending(colName: string, oldValue: unknown, newValue: unknown) {
  const primaryKeys = { id: 1 };
  useTableUiStore
    .getState()
    .setPendingChange(
      "c",
      "db",
      "t",
      buildPendingChangeKey(primaryKeys, colName),
      { rowKey: 0, colName, oldValue, newValue, primaryKeys }
    );
}

function openReview(databaseType: DatabaseType = "mysql") {
  render(<Harness databaseType={databaseType} />);
  fireEvent.click(screen.getByRole("button", { name: "打开" }));
}

const field = (name: string) =>
  screen.getByRole<HTMLInputElement>("textbox", { name });

/** 清空后逐字符输入，每次都以输入框当前显示的内容为基础，与真实键入一致。 */
function type(name: string, text: string) {
  act(() => field(name).focus());
  fireEvent.change(field(name), { target: { value: "" } });
  for (const char of text) {
    const before = field(name).value;
    fireEvent.change(field(name), { target: { value: before + char } });
    expect(field(name).value).toBe(before + char);
  }
}

const submit = () =>
  act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "全部提交" }));
  });

const submittedUpdates = () =>
  mockApi.batchUpdateRows.mock.calls.map(([, , , rows]) => rows[0]?.updates);

const dialogText = () => screen.getByRole("dialog").textContent;

describe("确认提交修改弹窗的输入", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useTableUiStore.setState({
      pendingChangesCache: {},
      submittingTableKeys: {},
    });
    mockApi.batchUpdateRows.mockResolvedValue(1);
    mockApi.queryTableData.mockResolvedValue({
      columns: [],
      rows: [],
      total: 0,
      execution_time_ms: 0,
    } as never);
    mockApi.queryTableCount.mockResolvedValue(0 as never);
  });

  it.each([
    ["1.05", 1.05],
    ["-0.5", -0.5],
    ["1e3", 1000],
    ["100.10", 100.1],
    ["3258946454736595494", "3258946454736595494"],
    ["0.1234567890123456789", "0.1234567890123456789"],
  ])("原值为数字时逐字符输入 %s，不失焦直接提交", async (text, value) => {
    addPending("price", 7, 8);
    openReview();
    type("price", text);
    expect(dialogText()).toContain(
      typeof value === "number"
        ? `\`price\` = ${value} WHERE`
        : `\`price\` = '${value}' WHERE`
    );
    await submit();
    expect(submittedUpdates()).toEqual([{ price: value }]);
    expect(pending().size).toBe(0);
  });

  it("原值为 NULL 的数字列可输入小数", async () => {
    addPending("price", null, 8);
    openReview();
    type("price", "1.05");
    await submit();
    expect(submittedUpdates()).toEqual([{ price: 1.05 }]);
  });

  it("输入经过原值时该行不消失", async () => {
    addPending("price", 1, 2);
    openReview();
    type("price", "1.05");
    await submit();
    expect(submittedUpdates()).toEqual([{ price: 1.05 }]);
  });

  it("失焦后显示实际提交的值", () => {
    addPending("price", 7, 8);
    openReview();
    type("price", "1e3");
    act(() => field("price").blur());
    expect(field("price").value).toBe("1000");
  });

  it.each([
    ["布尔", "active", true, "false", "true"],
    ["长小数", "price", 0.30000000000000004, 1, "0.30000000000000004"],
    ["年份", "founded", 2026, "2025", "2026"],
  ])("%s改回原值后失焦会移除该项", (_name, column, oldValue, newValue, text) => {
    addPending(column, oldValue, newValue);
    openReview();
    type(column, text);
    act(() => field(column).blur());
    expect(pending().size).toBe(0);
  });

  it("清空数字列与网格编辑一致，提交空字符串", async () => {
    addPending("price", 7, 8);
    openReview();
    type("price", "");
    expect(field("price").value).toBe("");
    expect(dialogText()).toContain("`price` = '' WHERE");
    await submit();
    expect(submittedUpdates()).toEqual([{ price: "" }]);
  });

  it("清空原值为 NULL 的列等于改回原值", () => {
    addPending("price", null, 8);
    openReview();
    type("price", "");
    act(() => field("price").blur());
    expect(pending().size).toBe(0);
    expect(screen.getByText("没有待提交的修改")).toBeInTheDocument();
  });

  it("改回原值后失焦即移除该项，其他项保留", () => {
    addPending("price", 7, 8);
    addPending("note", "a", "b");
    openReview();
    type("price", "7");
    expect(dialogText()).not.toContain("`price` =");
    act(() => field("price").blur());
    expect([...pending().values()].map((c) => c.colName)).toEqual(["note"]);
  });

  it("改回原值后不失焦直接提交，不发送该项", async () => {
    addPending("price", 7, 8);
    addPending("note", "a", "b");
    openReview();
    type("price", "7");
    await submit();
    expect(submittedUpdates()).toEqual([{ note: "b" }]);
    expect(pending().size).toBe(0);
  });

  it("唯一一项改回原值后提交，不发请求", async () => {
    addPending("price", 7, 8);
    openReview();
    type("price", "7");
    await submit();
    expect(mockApi.batchUpdateRows).not.toHaveBeenCalled();
    expect(pending().size).toBe(0);
  });

  it("改回原值后直接取消弹窗，也移除该项", () => {
    addPending("price", 7, 8);
    openReview();
    type("price", "7");
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "取消" })
    );
    expect(pending().size).toBe(0);
  });

  it("文本列保留前导零和小数点", async () => {
    addPending("note", null, "x");
    openReview();
    type("note", "007.50");
    await submit();
    expect(submittedUpdates()).toEqual([{ note: "007.50" }]);
  });

  it("日期时间列输入经过原值时该行不消失", async () => {
    addPending("created_at", "2026-01-01 00:00:00", "2026-01-02 00:00:00");
    openReview();
    type("created_at", "2026-01-01 00:00:00.5");
    await submit();
    expect(submittedUpdates()).toEqual([
      { created_at: "2026-01-01 00:00:00.5" },
    ]);
  });

  it("SQL Server 预览的日期不依赖登录语言", () => {
    addPending("created_at", "2024-03-01 00:00:00", "2024-03-04 05:06:07");
    openReview("sqlserver");
    expect(document.body.textContent).toContain(
      "SET [created_at] = '20240304 05:06:07'"
    );
  });

  it("提交失败后保留最后输入的内容", async () => {
    mockApi.batchUpdateRows.mockRejectedValueOnce("连接超时");
    addPending("stock", 7, 8);
    openReview();
    type("stock", "42");
    await submit();
    expect([...pending().values()][0]?.newValue).toBe(42);
    expect(field("stock").value).toBe("42");
  });
});
