import { describe, it, expect } from "vitest";
import {
  arrangeListColumns,
  reorderListColumnKeys,
  resolveListColumnOrder,
  resolveListColumnWidth,
} from "../utils/listTableColumns";

describe("resolveListColumnWidth", () => {
  it("持久化值优先于默认值", () => {
    expect(
      resolveListColumnWidth("name", { name: 300 }, { name: 200 })
    ).toBe(300);
  });

  it("无持久化值时使用默认值", () => {
    expect(resolveListColumnWidth("name", {}, { name: 200 })).toBe(200);
  });
});

describe("resolveListColumnOrder", () => {
  const defaults = ["a", "b", "c", "d"];

  it("无持久化顺序时返回默认顺序", () => {
    expect(resolveListColumnOrder(defaults)).toEqual(defaults);
  });

  it("持久化顺序应保留并重排默认列", () => {
    expect(resolveListColumnOrder(defaults, ["c", "a"])).toEqual([
      "c",
      "a",
      "b",
      "d",
    ]);
  });

  it("持久化中的未知列应被忽略", () => {
    expect(resolveListColumnOrder(defaults, ["x", "b", "a"])).toEqual([
      "b",
      "a",
      "c",
      "d",
    ]);
  });
});

describe("reorderListColumnKeys", () => {
  it("应移动列 key", () => {
    expect(reorderListColumnKeys(["a", "b", "c"], "a", "c")).toEqual([
      "b",
      "c",
      "a",
    ]);
  });

  it("无效索引应返回 null", () => {
    expect(reorderListColumnKeys(["a", "b"], "x", "b")).toBeNull();
  });
});

describe("arrangeListColumns", () => {
  it("应按顺序注入 key 与宽度，忽略没有定义的列", () => {
    const render = () => null;
    const columns = arrangeListColumns(
      { a: { title: "A", render }, b: { title: "B", render } },
      ["b", "missing", "a"],
      (key) => (key === "a" ? 120 : 80)
    );
    expect(columns).toEqual([
      { key: "b", title: "B", width: 80, render },
      { key: "a", title: "A", width: 120, render },
    ]);
  });
});
