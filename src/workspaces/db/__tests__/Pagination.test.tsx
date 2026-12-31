import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Pagination } from "../components/common/Pagination";
import { selectOption } from "../../../test/selectOption";

function renderPagination(page: number, total = 2000) {
  const onChange = vi.fn();
  render(
    <Pagination
      page={page}
      pageSize={100}
      total={total}
      pageSizeOptions={[50, 100]}
      onChange={onChange}
    />
  );
  const pages = screen
    .getAllByRole("button", { name: /^第 \d+ 页$/ })
    .map((button) => Number(button.textContent));
  return { onChange, pages };
}

const click = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));

describe("Pagination", () => {
  it("显示首尾页与当前页附近的页码，省略处可跳 5 页", () => {
    const { onChange, pages } = renderPagination(10);
    expect(pages).toEqual([1, 8, 9, 10, 11, 12, 20]);
    expect(screen.getByRole("button", { name: "第 10 页" })).toHaveAttribute(
      "aria-current",
      "page"
    );
    click("向前 5 页");
    click("向后 5 页");
    click("第 20 页");
    expect(onChange.mock.calls).toEqual([
      [5, 100],
      [15, 100],
      [20, 100],
    ]);
  });

  it("相邻页码之间不显示省略，跳页不越界", () => {
    const { onChange, pages } = renderPagination(4);
    expect(pages).toEqual([1, 2, 3, 4, 5, 6, 20]);
    expect(
      screen.queryByRole("button", { name: "向前 5 页" })
    ).not.toBeInTheDocument();
    click("向后 5 页");
    expect(onChange).toHaveBeenCalledWith(9, 100);
  });

  it("只有一页时不能翻页", () => {
    renderPagination(1, 3);
    expect(screen.getByRole("button", { name: "上一页" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "下一页" })).toBeDisabled();
    expect(screen.getByText("共 3 行")).toBeInTheDocument();
  });

  it("切换每页行数时带上当前页，由调用方限制范围", async () => {
    const { onChange } = renderPagination(3);
    await selectOption("每页行数", "50 行/页");
    expect(onChange).toHaveBeenCalledWith(3, 50);
  });

  it("不提供每页行数选项时只显示页码，可指定名称与单位", () => {
    render(
      <Pagination
        label="差异表分页"
        unit="张表"
        page={1}
        pageSize={50}
        total={120}
        onChange={vi.fn()}
      />
    );
    const navigation = screen.getByRole("navigation", { name: "差异表分页" });
    expect(navigation).toHaveTextContent("共 120 张表");
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
  });
});
