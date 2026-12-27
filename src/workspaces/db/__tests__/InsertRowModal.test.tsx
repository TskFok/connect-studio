import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { InsertRowModal } from "../components/table/tableData/InsertRowModal";
import type { ColumnInfo } from "../types";

function renderSqliteForm(idColumn: Partial<ColumnInfo>) {
  const onSubmit = vi.fn().mockResolvedValue(undefined);
  const column = {
    nullable: true,
    key: "",
    default_value: null,
    extra: "",
    comment: "",
  };
  render(
    <InsertRowModal
      tableStructure={[
        {
          ...column,
          name: "id",
          column_type: "INTEGER",
          nullable: false,
          key: "PRI",
          ...idColumn,
        },
        { ...column, name: "name", column_type: "TEXT" },
      ]}
      currentDatabaseType="sqlite"
      onSubmit={onSubmit}
      onCancel={vi.fn()}
    />
  );
  const fill = (label: string, value: string) =>
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  const submit = () =>
    fireEvent.click(screen.getByRole("button", { name: "插入" }));
  return { onSubmit, fill, submit };
}

describe("InsertRowModal — SQLite 主键", () => {
  it("rowid 别名可以留空，由数据库分配", async () => {
    const { onSubmit, fill, submit } = renderSqliteForm({ extra: "rowid" });
    expect(screen.getByLabelText("id")).toHaveAttribute(
      "placeholder",
      "自动生成, 留空即可"
    );

    fill("name", "小明");
    submit();

    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith({ name: "小明" })
    );
  });

  it("rowid 别名仍可手动填写", async () => {
    const { onSubmit, fill, submit } = renderSqliteForm({ extra: "rowid" });
    fill("id", "7");
    fill("name", "小明");
    submit();

    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith({ id: "7", name: "小明" })
    );
  });

  it("全部留空时提交空数据，各列由数据库取默认值", async () => {
    const { onSubmit, submit } = renderSqliteForm({ extra: "rowid" });
    submit();

    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith({}));
  });

  it("表结构未加载时不能提交", () => {
    const onSubmit = vi.fn();
    render(
      <InsertRowModal
        tableStructure={null}
        currentDatabaseType="mysql"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />
    );

    expect(
      screen.getByText("表结构尚未加载，暂时无法新增行")
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "插入" })).toBeDisabled();
  });

  it("其他主键仍为必填", () => {
    const { onSubmit, fill, submit } = renderSqliteForm({ column_type: "INT" });
    fill("name", "小明");
    submit();

    expect(screen.getByText("id 不能为空")).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });
});
