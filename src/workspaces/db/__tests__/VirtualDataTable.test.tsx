import { useState } from "react";
import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import type { VirtualDataTableColumn } from "../components/table/VirtualDataTable";
import {
  createTableRowSource,
  type TableRowSource,
} from "../components/table/tableRowSource";
import { VirtualDataTable } from "../components/table/VirtualDataTable";

function makeColumns(count: number): VirtualDataTableColumn[] {
  return Array.from({ length: count }, (_, i) => ({
    title: `col_${i}`,
    key: `col_${i}`,
    width: 120,
    renderCell: (rowIndex) => <span>{`v${rowIndex}_${i}`}</span>,
  }));
}

function makeRows(rowCount: number, colCount: number): TableRowSource {
  return createTableRowSource({
    rows: Array.from({ length: rowCount }, (_, r) =>
      Array.from({ length: colCount }, (_, c) => `v${r}_${c}`)
    ),
    columns: Array.from({ length: colCount }, (_, c) => `col_${c}`),
    primaryKeyColumns: [],
    scopeKey: "",
    page: 1,
  });
}

describe("VirtualDataTable", () => {
  it("10000×200 页的固定视口只读取可见单元格，滚动不重新扫描选择键", () => {
    const readColumns = new Set<number>();
    let reads = 0;
    const rows = Array.from(
      { length: 10000 },
      (_, r) =>
        new Proxy(
          Array.from({ length: 200 }, (_, c) => r * 200 + c),
          {
            get(target, key, receiver) {
              if (/^\d+$/.test(String(key)) && key !== "0") {
                reads++;
                readColumns.add(Number(key));
              }
              return Reflect.get(target, key, receiver);
            },
          }
        )
    );
    const names = Array.from({ length: 200 }, (_, i) => `c${i}`);
    const rowSource = createTableRowSource({
      rows,
      columns: names,
      primaryKeyColumns: ["c0"],
      scopeKey: "s",
      page: 1,
    });
    const getRowKey = vi.spyOn(rowSource, "getRowKey");
    const { container } = render(
      <VirtualDataTable
        rowSource={rowSource}
        columns={names.map((key) => ({
          key,
          title: key,
          width: 120,
          renderCell: (index) => String(rowSource.getCell(index, key) ?? ""),
        }))}
        height={400}
        rowSelection={{ selectedRowKeys: [], onChange: vi.fn() }}
      />
    );
    expect(reads).toBeGreaterThan(0);
    expect(reads).toBeLessThan(2000);
    expect(readColumns.has(199)).toBe(false);
    expect(getRowKey.mock.calls.length).toBeLessThan(100);
    getRowKey.mockClear();
    fireEvent.scroll(
      container.querySelector(".virtual-data-table-container")!,
      { target: { scrollTop: 3200 } }
    );
    expect(getRowKey.mock.calls.length).toBeLessThan(100);
  });

  it("窗口变大使内容无需滚动时，恢复被夹断到零仍显示首行首列", () => {
    const columns = makeColumns(20);
    const props = {
      columns,
      rowSource: makeRows(20, 20),

      height: 400,
      testId: "clamped-scroll-table",
      initialScrollPosition: { top: 480, left: 1200 },
      scrollRestoreReady: false,
    };
    const { getByTestId, rerender } = render(<VirtualDataTable {...props} />);
    const table = getByTestId("clamped-scroll-table");
    // jsdom 没有布局：模拟浏览器将超出内容范围的偏移夹断，且值未变时不发 scroll。
    for (const [offset, dimension, viewport] of [
      ["scrollTop", "height", "offsetHeight"],
      ["scrollLeft", "width", "offsetWidth"],
    ] as const) {
      let value = 0;
      Object.defineProperty(table, offset, {
        configurable: true,
        get: () => value,
        set: (next: number) => {
          const content = table.firstElementChild as HTMLElement;
          const max = Math.max(
            0,
            parseFloat(content.style[dimension]) - table[viewport]
          );
          value = Math.max(0, Math.min(next, max));
        },
      });
    }

    rerender(
      <VirtualDataTable
        {...props}
        columns={columns.map((column) => ({ ...column, width: 40 }))}
        height={800}
        scrollRestoreReady
      />
    );

    expect(table.scrollTop).toBe(0);
    expect(table.scrollLeft).toBe(0);
    expect(
      table.querySelector('[data-row-key="page=1|row=0"]')
    ).toBeInTheDocument();
    expect(table).toHaveTextContent("v0_0");
  });

  it("等待目标表数据就绪后恢复滚动，后续渲染不覆盖用户的新位置", () => {
    const columns = makeColumns(20);
    const rowSource = makeRows(100, 20);
    const props = {
      columns,
      rowSource: makeRows(1, 20),

      height: 400,
      testId: "scroll-table",
      initialScrollPosition: { top: 960, left: 600 },
      scrollRestoreReady: false,
    };
    const { getByTestId, rerender } = render(<VirtualDataTable {...props} />);

    rerender(
      <VirtualDataTable {...props} rowSource={rowSource} scrollRestoreReady />
    );
    const table = getByTestId("scroll-table");
    expect(table.scrollTop).toBe(960);
    expect(table.scrollLeft).toBe(600);
    expect(
      table.querySelector('[data-row-key="page=1|row=30"]')
    ).toBeInTheDocument();

    fireEvent.scroll(table, { target: { scrollTop: 1280, scrollLeft: 720 } });
    rerender(
      <VirtualDataTable
        {...props}
        rowSource={rowSource}
        scrollRestoreReady
        height={450}
      />
    );
    expect(table.scrollTop).toBe(1280);
    expect(table.scrollLeft).toBe(720);
    expect(
      table.querySelector('[data-row-key="page=1|row=40"]')
    ).toBeInTheDocument();
  });

  it("基本渲染：列头 / 数据 cell / 空数据占位", () => {
    const columns = makeColumns(3);
    const rowSource = makeRows(2, 3);
    const { container, getByText, rerender, queryByText } = render(
      <VirtualDataTable columns={columns} rowSource={rowSource} height={400} />
    );

    expect(getByText("col_0")).toBeInTheDocument();
    expect(getByText("col_1")).toBeInTheDocument();
    expect(getByText("v0_0")).toBeInTheDocument();
    expect(getByText("v1_2")).toBeInTheDocument();
    expect(container.querySelectorAll(".virtual-data-table-row").length).toBe(
      2
    );

    rerender(
      <VirtualDataTable
        columns={columns}
        rowSource={makeRows(0, 3)}
        height={400}
      />
    );
    expect(queryByText("v0_0")).not.toBeInTheDocument();
    expect(getByText("暂无数据")).toBeInTheDocument();
  });

  it("rowSelection: 行勾选切换、全选/取消全选", () => {
    const onChange = vi.fn();
    const columns = makeColumns(2);
    const rowSource = makeRows(3, 2);
    const { rerender } = render(
      <VirtualDataTable
        columns={columns}
        rowSource={rowSource}
        height={400}
        rowSelection={{ selectedRowKeys: [], onChange }}
      />
    );

    expect(screen.getAllByRole("checkbox")).toHaveLength(4);
    const headerCheckbox = screen.getByRole<HTMLInputElement>("checkbox", {
      name: "全选当前页",
    });
    fireEvent.click(headerCheckbox);
    expect(onChange).toHaveBeenCalledWith([
      "page=1|row=0",
      "page=1|row=1",
      "page=1|row=2",
    ]);

    rerender(
      <VirtualDataTable
        columns={columns}
        rowSource={rowSource}
        height={400}
        rowSelection={{
          selectedRowKeys: ["page=1|row=0", "page=1|row=1", "page=1|row=2"],
          onChange,
        }}
      />
    );
    fireEvent.click(headerCheckbox);
    expect(onChange).toHaveBeenLastCalledWith([]);

    onChange.mockClear();
    rerender(
      <VirtualDataTable
        columns={columns}
        rowSource={rowSource}
        height={400}
        rowSelection={{ selectedRowKeys: [], onChange }}
      />
    );
    fireEvent.click(
      screen.getByRole("checkbox", { name: "选择行 page=1|row=1" })
    );
    expect(onChange).toHaveBeenCalledWith(["page=1|row=1"]);

    // 部分选中时表头为半选，点击后全选。
    onChange.mockClear();
    rerender(
      <VirtualDataTable
        columns={columns}
        rowSource={rowSource}
        height={400}
        rowSelection={{ selectedRowKeys: ["page=1|row=1"], onChange }}
      />
    );
    expect(headerCheckbox).toBePartiallyChecked();
    fireEvent.click(headerCheckbox);
    expect(onChange.mock.lastCall?.[0]).toHaveLength(3);
  });

  describe("Shift 范围选择", () => {
    // 按给定 id 顺序构建有主键的行，便于验证排序和翻页后的行为。
    const makeIdRows = (ids: number[]) =>
      createTableRowSource({
        rows: ids.map((id) => [id]),
        columns: ["id"],
        primaryKeyColumns: ["id"],
        scopeKey: "s",
        page: 1,
      });
    const columns = makeColumns(1);

    function Harness({ ids }: { ids: number[] }) {
      const [selectedRowKeys, onChange] = useState<string[]>([]);
      return (
        <VirtualDataTable
          columns={columns}
          rowSource={makeIdRows(ids)}
          height={400}
          rowSelection={{ selectedRowKeys, onChange }}
        />
      );
    }

    const clickRow = (id: number, shiftKey = false) =>
      fireEvent.click(
        screen.getByRole("checkbox", { name: `选择行 s|id=${id}` }),
        { shiftKey }
      );
    const checkedIds = () =>
      screen
        .getAllByRole<HTMLInputElement>("checkbox", { name: /^选择行/ })
        .filter((input) => input.checked)
        .map((input) =>
          Number(input.getAttribute("aria-label")!.split("=")[1])
        );

    it("向下、向上均选中整段，并保留段外已选的行", () => {
      render(<Harness ids={[1, 2, 3, 4, 5, 6, 7]} />);
      clickRow(7);
      clickRow(3);
      clickRow(5, true);
      expect(checkedIds()).toEqual([3, 4, 5, 7]);
      clickRow(1, true);
      expect(checkedIds()).toEqual([1, 2, 3, 4, 5, 7]);
    });

    it("目标行已选中时批量取消整段", () => {
      render(<Harness ids={[1, 2, 3, 4, 5]} />);
      fireEvent.click(screen.getByRole("checkbox", { name: "全选当前页" }));
      clickRow(2);
      clickRow(4, true);
      expect(checkedIds()).toEqual([1, 5]);
    });

    it("没有锚点、全选操作后或锚点不在当前页时只切换单行", () => {
      const { rerender } = render(<Harness ids={[1, 2, 3, 4]} />);
      clickRow(3, true);
      expect(checkedIds()).toEqual([3]);

      const selectAll = screen.getByRole("checkbox", { name: "全选当前页" });
      fireEvent.click(selectAll);
      fireEvent.click(selectAll);
      clickRow(1, true);
      expect(checkedIds()).toEqual([1]);

      rerender(<Harness ids={[11, 12, 13]} />);
      clickRow(13, true);
      expect(checkedIds()).toEqual([13]);
    });

    it("重新排序后按当前显示顺序计算范围", () => {
      const { rerender } = render(<Harness ids={[1, 2, 3, 4, 5]} />);
      clickRow(2);
      rerender(<Harness ids={[5, 2, 4, 1, 3]} />);
      clickRow(1, true);
      expect(checkedIds()).toEqual([2, 4, 1]);
    });
  });

  it("clientReadOnly 时（不传 rowSelection）不渲染行选择列", () => {
    const columns = makeColumns(2);
    const rowSource = makeRows(2, 2);
    render(
      <VirtualDataTable columns={columns} rowSource={rowSource} height={400} />
    );
    expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
  });

  it("奇偶行带有不同 className，斑马纹由样式表驱动", () => {
    const { container } = render(
      <VirtualDataTable
        columns={makeColumns(2)}
        rowSource={makeRows(2, 2)}
        height={400}
      />
    );
    const rows = container.querySelectorAll(".virtual-data-table-row");
    expect(rows[0]?.className).toContain("virtual-data-table-row--even");
    expect(rows[1]?.className).toContain("virtual-data-table-row--odd");
  });

  it("选中行带有 --selected className，未选中不带", () => {
    const columns = makeColumns(2);
    const rowSource = makeRows(2, 2);
    const onChange = vi.fn();
    const { container, rerender } = render(
      <VirtualDataTable
        columns={columns}
        rowSource={rowSource}
        height={400}
        rowSelection={{ selectedRowKeys: [], onChange }}
      />
    );
    expect(
      container.querySelectorAll(".virtual-data-table-row--selected").length
    ).toBe(0);

    rerender(
      <VirtualDataTable
        columns={columns}
        rowSource={rowSource}
        height={400}
        rowSelection={{ selectedRowKeys: ["page=1|row=0"], onChange }}
      />
    );
    const selectedRows = container.querySelectorAll(
      ".virtual-data-table-row--selected"
    );
    expect(selectedRows.length).toBe(1);
    expect((selectedRows[0] as HTMLElement).getAttribute("data-row-key")).toBe(
      "page=1|row=0"
    );
  });

  it("列虚拟化：宽列数据下，仅渲染部分列而非全部 60 列", () => {
    const columns = makeColumns(60);
    const rowSource = makeRows(10, 60);
    const { container } = render(
      <div style={{ width: "1024px" }}>
        <VirtualDataTable
          columns={columns}
          rowSource={rowSource}
          height={400}
        />
      </div>
    );

    const headerCells = container.querySelectorAll(
      ".virtual-data-table-header > div"
    );
    // 第 0 行 row 内 cell 数 = 渲染的列数（含选择列若有）
    const firstRow = container.querySelector(
      ".virtual-data-table-row"
    ) as HTMLElement;
    const cellsInRow = firstRow ? firstRow.children.length : 0;

    expect(headerCells.length).toBeGreaterThan(0);
    expect(headerCells.length).toBeLessThan(60);
    expect(cellsInRow).toBeGreaterThan(0);
    expect(cellsInRow).toBeLessThan(60);
  });
});
