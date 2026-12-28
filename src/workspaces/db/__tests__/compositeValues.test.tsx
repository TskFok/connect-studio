import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { SqlResultPanel } from "../components/sql/SqlResultPanel";
import { EditableCell } from "../components/table/EditableCell";
import { displayVal } from "../components/table/tableDataUtils";
import { cellValueForXlsx } from "../utils/excelWorkbook";
import { formatSqlValue, generateInsertStatements } from "../utils/sqlUtils";

/** ClickHouse 的 Map 与 Array 以 JSON 对象和数组到达前端。 */
const MAP = { source: "web", tags: ["x", "y"] };
const MAP_TEXT = '{"source":"web","tags":["x","y"]}';

describe("数组与对象值的显示和导出", () => {
  it("SQL 结果表格显示 JSON", () => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      }
    );
    render(
      <SqlResultPanel
        executing={false}
        statements={[]}
        activeIndex={0}
        onActiveIndexChange={vi.fn()}
        result={{
          result_type: "select",
          columns: ["m", "a", "s"],
          rows: [[MAP, ["x", "y"], "文本"]],
          affected_rows: null,
          message: "返回 1 行",
          execution_time_ms: 1,
        }}
        error={null}
        evicted={false}
        onExport={vi.fn()}
      />
    );
    expect(screen.getByText(MAP_TEXT)).toBeInTheDocument();
    expect(screen.getByText('["x","y"]')).toBeInTheDocument();
    expect(screen.getByText("文本")).toBeInTheDocument();
    vi.unstubAllGlobals();
  });

  it("表数据单元格显示 JSON", () => {
    render(
      <EditableCell
        value={MAP}
        pendingValue={undefined}
        hasPending={false}
        onEdit={vi.fn()}
        readOnly
      />
    );
    expect(screen.getByText(MAP_TEXT)).toBeInTheDocument();
  });

  it("确认弹窗与 Excel 使用同样的 JSON 文本", () => {
    expect(displayVal(MAP)).toBe(MAP_TEXT);
    expect(displayVal([])).toBe("[]");
    expect(cellValueForXlsx(MAP)).toBe(MAP_TEXT);
    expect(cellValueForXlsx(["x", 1n])).toBe('["x","1"]');
    const date = new Date("2026-09-30T01:02:03.000Z");
    expect(cellValueForXlsx(date)).toBe("2026-09-30T01:02:03.000Z");
  });
});

describe("数组与对象值的 INSERT 字面量", () => {
  const insert = (values: Record<string, unknown>, types?: object) =>
    generateInsertStatements(
      "t",
      Object.keys(values),
      [values],
      [],
      "clickhouse",
      undefined,
      undefined,
      types && ((column) => (types as Record<string, string>)[column])
    );
  const literal = (value: unknown, type?: string) =>
    formatSqlValue(value, "clickhouse", type);

  it("没有列类型时，对象按 Map、数组按 Array 输出", () => {
    expect(insert({ m: { a: 1 }, a: ["x", "y"] })).toBe(
      "INSERT INTO `t` (`m`, `a`) VALUES (map('a', 1), ['x', 'y']);"
    );
  });

  it("按列类型区分 Map、Tuple 与 JSON", () => {
    expect(
      insert(
        { m: { a: 1 }, t: { a: 1 }, j: { a: 1 } },
        { m: "Map(String, UInt8)", t: "Tuple(a UInt8)", j: "JSON" }
      )
    ).toBe(
      "INSERT INTO `t` (`m`, `t`, `j`) VALUES (map('a', 1), tuple(1), '{\"a\":1}');"
    );
  });

  // 类型写法与值的形状取自 ClickHouse 25.8 的实际输出。
  it.each([
    ["Array(String)", [], "[]"],
    ["Map(String, UInt8)", {}, "map()"],
    ["Array(Nullable(String))", ["it's\\", null], "['it''s\\\\', NULL]"],
    [
      "Map(String, Array(String))",
      { "it's\\": ["a'"] },
      "map('it''s\\\\', ['a'''])",
    ],
    [
      "Map(UInt64, Decimal(38, 10))",
      { "18446744073709551615": "12345678901234567.123456789" },
      "map('18446744073709551615', '12345678901234567.123456789')",
    ],
    ["Tuple(UInt64, String)", ["1", "x, y"], "tuple('1', 'x, y')"],
    // 后端按字段名排序返回，字面量须恢复类型中的顺序。
    [
      "Array(Tuple(b UInt8, a Enum8('it\\'s, )' = 1)))",
      [{ a: "it's, )", b: 7 }],
      "[tuple(7, 'it''s, )')]",
    ],
    [
      "Tuple(`x y` UInt8, `q\\`w` Array(String), z Decimal(9, 2), `a.b` Map(String, Bool))",
      { "a.b": { k: true }, "q`w": ["2"], "x y": 1, z: "3.5" },
      "tuple(1, ['2'], '3.5', map('k', 1))",
    ],
    ["Nested(a UInt8, b String)", [{ a: 1, b: "x" }], "[tuple(1, 'x')]"],
    ["Point", [1.5, -2], "tuple(1.5, -2)"],
    [
      "Polygon",
      [
        [
          [0, 0],
          [1, 1],
        ],
      ],
      "[[tuple(0, 0), tuple(1, 1)]]",
    ],
    ["Array(JSON)", [{ a: "q'" }], "['{\"a\":\"q''\"}']"],
    ["Array(LowCardinality(String))", ["a"], "['a']"],
    [
      "SimpleAggregateFunction(groupArrayArray, Array(Tuple(UInt8)))",
      [[5]],
      "[tuple(5)]",
    ],
    ["Variant(Array(String), UInt64)", ["a"], "['a']"],
  ])("%s", (type, value, expected) => {
    expect(literal(value, type)).toBe(expected);
  });

  // 服务器把非有限浮点数写成字符串；数组中的字符串不能与数字混用，NULL 则会变成 0。
  it.each([
    ["Float64", "nan", "nan"],
    ["Nullable(Float32)", "-inf", "-inf"],
    ["BFloat16", "inf", "inf"],
    ["Array(Float64)", ["nan", "-nan", 1.5], "[nan, -nan, 1.5]"],
    ["Map(String, Float64)", { a: "inf" }, "map('a', inf)"],
    ["Tuple(String, Float64)", ["nan", "nan"], "tuple('nan', nan)"],
    ["String", "nan", "'nan'"],
    ["Array(String)", ["inf"], "['inf']"],
    ["Float64", "1); DROP TABLE t", "'1); DROP TABLE t'"],
  ])("非有限浮点数：%s %j", (type, value, expected) => {
    expect(literal(value, type)).toBe(expected);
  });

  it("值缺少类型声明的 Tuple 字段时不写入 NULL，交由服务器报类型错误", () => {
    expect(literal({ a: 1 }, "Tuple(a UInt8, b UInt8)")).toBe("map('a', 1)");
  });

  it("其他数据库写成 JSON 字符串", () => {
    expect(formatSqlValue({ a: "it's" }, "postgres")).toBe(
      "'{\"a\":\"it''s\"}'"
    );
    expect(formatSqlValue([1, "x"], "mysql")).toBe("'[1,\"x\"]'");
  });
});
