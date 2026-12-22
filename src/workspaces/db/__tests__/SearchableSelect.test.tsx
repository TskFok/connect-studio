import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import {
  SearchableSelect,
  type SearchableSelectProps,
} from "../components/common/SearchableSelect";

function open(props: Partial<SearchableSelectProps> = {}) {
  const onSelect = vi.fn();
  render(
    <SearchableSelect
      aria-label="表"
      options={["users", "orders", "order_items"]}
      values={[]}
      onSelect={onSelect}
      {...props}
    />
  );
  fireEvent.click(screen.getByRole("combobox", { name: "表" }));
  return { onSelect, search: screen.getByLabelText("搜索选项") };
}
const optionNames = () =>
  screen.queryAllByRole("option").map((option) => option.textContent);

it("按关键字筛选，方向键与 Enter 选中后关闭", () => {
  const { onSelect, search } = open();
  fireEvent.change(search, { target: { value: "ORDER" } });
  expect(optionNames()).toEqual(["orders", "order_items"]);
  fireEvent.keyDown(search, { key: "ArrowDown" });
  fireEvent.keyDown(search, { key: "Enter" });
  expect(onSelect).toHaveBeenCalledExactlyOnceWith("order_items");
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
});

it("没有匹配项时按 Enter 不选中任何内容", () => {
  const { onSelect, search } = open();
  fireEvent.change(search, { target: { value: "missing" } });
  expect(screen.getByText("没有匹配项")).toBeInTheDocument();
  fireEvent.keyDown(search, { key: "Enter" });
  expect(onSelect).not.toHaveBeenCalled();
});

it("输入法上屏的 Enter 不触发选中", () => {
  const { onSelect, search } = open();
  fireEvent.keyDown(search, { key: "Enter", keyCode: 229 });
  expect(onSelect).not.toHaveBeenCalled();
});

it("多选保持展开；达到上限后只能取消已选项", () => {
  const { onSelect } = open({ multiple: true, full: true, values: ["users"] });
  fireEvent.click(screen.getByRole("option", { name: "orders" }));
  expect(onSelect).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("option", { name: "users" }));
  expect(onSelect).toHaveBeenCalledExactlyOnceWith("users");
  expect(screen.getByRole("listbox")).toBeInTheDocument();
});
