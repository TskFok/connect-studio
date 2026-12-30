import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  EditableCell,
  type EditableCellProps,
} from "../components/table/EditableCell";
import { usePendingEdits } from "../components/table/tableData/usePendingEdits";
import { normalizeValue } from "../components/table/tableDataUtils";
import { buildPendingChangeKey } from "../components/table/tableDataRowKeys";
import { useTableDataStore } from "../stores/tableDataStore";
import { useTableUiStore } from "../stores/tableUiStore";

const PRIMARY_KEYS = { id: 1 };
const KEY = buildPendingChangeKey(PRIMARY_KEYS, "c");

/** 与表数据页相同的接线：单元格写入真实的待提交状态。 */
function Harness({
  value,
  ...props
}: { value: unknown } & Partial<EditableCellProps>) {
  const store = useTableDataStore();
  const tableUi = useTableUiStore();
  const { pendingChanges, handleCellEdit } = usePendingEdits({
    connId: "c",
    database: "db",
    table: "t",
    pendingChangesCache: tableUi.pendingChangesCache,
    setPendingChange: tableUi.setPendingChange,
    removePendingChange: tableUi.removePendingChange,
    clearPendingChanges: tableUi.clearPendingChanges,
    batchUpdateCells: store.batchUpdateCells,
  });
  const pending = pendingChanges.get(KEY);
  return (
    <EditableCell
      {...props}
      value={value}
      pendingValue={pending?.newValue}
      hasPending={!!pending}
      onEdit={(newValue, fullValue) =>
        handleCellEdit(
          0,
          "c",
          pending ? pending.oldValue : (fullValue ?? value),
          newValue,
          PRIMARY_KEYS
        )
      }
    />
  );
}

const pending = () =>
  useTableUiStore.getState().getPendingChangesForTable("c", "db", "t").get(KEY);

function setPending(oldValue: unknown, newValue: unknown) {
  useTableUiStore.getState().setPendingChange("c", "db", "t", KEY, {
    rowKey: 0,
    colName: "c",
    oldValue,
    newValue,
    primaryKeys: PRIMARY_KEYS,
  });
}

/** 双击进入编辑，可选输入新内容，然后失焦。 */
function edit(text?: string) {
  fireEvent.doubleClick(screen.getByTitle("双击编辑"));
  const input = screen.getByRole("textbox");
  if (text !== undefined) fireEvent.change(input, { target: { value: text } });
  fireEvent.blur(input);
}

describe("内容未改变的编辑", () => {
  beforeEach(() => {
    useTableUiStore.getState().clearPendingChanges("c", "db", "t");
  });

  it.each([
    ["布尔 true", true],
    ["布尔 false", false],
    ["超过 15 位有效数字的小数", 0.30000000000000004],
    ["指数形式的数字", 1e21],
    ["普通数字", 1.5],
    ["null", null],
    ["空字符串", ""],
    ["首尾空格", " 1 "],
    ["数组", ["x", 1]],
  ])("%s 打开后直接失焦不产生修改", (_name, value) => {
    render(<Harness value={value} />);
    edit();
    expect(pending()).toBeUndefined();
  });

  it("文本列中以数字返回的值不产生修改", () => {
    render(<Harness value={42} forceStringSemantics />);
    edit();
    expect(pending()).toBeUndefined();
  });

  it.each([
    ["布尔", true, "false", "true"],
    ["长小数", 0.30000000000000004, "0.5", "0.30000000000000004"],
    ["null", null, "abc", ""],
  ])("%s 改动后再改回原值会移除待提交项", (_name, value, next, back) => {
    render(<Harness value={value} />);
    edit(next);
    expect(pending()).toBeDefined();
    edit(back);
    expect(pending()).toBeUndefined();
  });

  it.each([
    ["原值 null、待提交空字符串", null, ""],
    ["原值空字符串、待提交 null", "", null],
    ["原值布尔、待提交字符串", true, "false"],
    ["原值数字、待提交长小数", 1, "0.1234567890123456789"],
  ])("%s：重新打开后直接失焦保留待提交值", (_name, value, newValue) => {
    setPending(value, newValue);
    render(<Harness value={value} />);
    edit();
    expect(pending()).toMatchObject({ oldValue: value, newValue });
  });

  it("实际改动仍会记录", () => {
    render(<Harness value={true} />);
    edit("false");
    expect(pending()).toMatchObject({ oldValue: true, newValue: "false" });
  });

  it("延迟字段加载后直接确定不产生修改，已有待提交值时保留", async () => {
    const marker = {
      __deferred_field: true,
      preview: "开头…",
      byte_length: 8192,
      kind: "text",
    };
    const loadFullValue = vi.fn().mockResolvedValue("完整内容");
    const confirm = async () => {
      fireEvent.doubleClick(screen.getByTitle("双击加载完整值并编辑"));
      await act(async () => {});
      fireEvent.click(screen.getByRole("button", { name: "确定" }));
    };
    render(<Harness value={marker} loadFullValue={loadFullValue} />);
    await confirm();
    expect(pending()).toBeUndefined();

    act(() => setPending("完整内容", null));
    await confirm();
    expect(pending()).toMatchObject({ oldValue: "完整内容", newValue: null });
  });
});

describe("normalizeValue 改回原值", () => {
  it("文本与原值一致时返回原值，保留类型", () => {
    expect(normalizeValue("true", true)).toBe(true);
    expect(normalizeValue("0.30000000000000004", 0.30000000000000004)).toBe(
      0.30000000000000004
    );
    expect(normalizeValue("2026", 2026, { forceString: true })).toBe(2026);
    expect(normalizeValue("", "")).toBe("");
    expect(normalizeValue("", null)).toBeNull();
  });
});
