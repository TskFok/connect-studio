import { describe, it, expect } from "vitest";
import {
  buildWhereClause,
  buildWhereClauseFromFilters,
  columnSupportsEmptyStringValue,
  isStringColumnType,
  WHERE_OPERATORS,
  TWO_VALUE_OPERATORS,
  NO_VALUE_OPERATORS,
  type WhereOperator,
} from "../utils/whereFilterUtils";

const allowedColumns = ["id", "name", "status", "created_at"];

const columnTypes: Record<string, string> = {
  id: "bigint",
  name: "varchar(255)",
  status: "int",
  created_at: "datetime",
};

describe("whereFilterUtils", () => {
  describe("buildWhereClause", () => {
    it("等于操作符应生成正确的 WHERE 子句", () => {
      const clause = buildWhereClause(
        { column: "status", operator: "=", value: "1" },
        allowedColumns
      );
      expect(clause).toBe("`status` = 1");
    });

    it("等于操作符字符串值应加引号", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "Alice" },
        allowedColumns
      );
      expect(clause).toBe("`name` = 'Alice'");
    });

    it("LIKE 操作符应正确格式化", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "LIKE", value: "%test%" },
        allowedColumns
      );
      expect(clause).toBe("`name` LIKE '%test%'");
    });

    it("BETWEEN 操作符应需要两个值", () => {
      const clause = buildWhereClause(
        {
          column: "id",
          operator: "BETWEEN",
          value: "1",
          value2: "100",
        },
        allowedColumns
      );
      expect(clause).toBe("`id` BETWEEN 1 AND 100");
    });

    it("BETWEEN 操作符字符串值应加引号", () => {
      const clause = buildWhereClause(
        {
          column: "created_at",
          operator: "BETWEEN",
          value: "2024-01-01",
          value2: "2024-12-31",
        },
        allowedColumns
      );
      expect(clause).toBe("`created_at` BETWEEN '2024-01-01' AND '2024-12-31'");
    });

    it("IN 操作符应生成正确的 IN 列表", () => {
      const clause = buildWhereClause(
        { column: "status", operator: "IN", value: "1, 2, 3" },
        allowedColumns
      );
      expect(clause).toBe("`status` IN (1, 2, 3)");
    });

    it("IN 操作符支持字符串值", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "IN", value: "Alice, Bob" },
        allowedColumns
      );
      expect(clause).toBe("`name` IN ('Alice', 'Bob')");
    });

    it("IS NULL 操作符不需要值", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "IS NULL", value: "" },
        allowedColumns
      );
      expect(clause).toBe("`name` IS NULL");
    });

    it("IS NOT NULL 操作符不需要值", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "IS NOT NULL", value: "" },
        allowedColumns
      );
      expect(clause).toBe("`name` IS NOT NULL");
    });

    it("列名不在白名单时应返回空字符串", () => {
      const clause = buildWhereClause(
        { column: "malicious; DROP TABLE--", operator: "=", value: "1" },
        allowedColumns
      );
      expect(clause).toBe("");
    });

    it("空列或空操作符应返回空字符串", () => {
      expect(
        buildWhereClause(
          { column: "", operator: "=", value: "1" },
          allowedColumns
        )
      ).toBe("");
      expect(
        buildWhereClause(
          { column: "id", operator: "" as never, value: "1" },
          allowedColumns
        )
      ).toBe("");
    });

    it("BETWEEN 缺少 value2 时应返回空字符串", () => {
      const clause = buildWhereClause(
        { column: "id", operator: "BETWEEN", value: "1" },
        allowedColumns
      );
      expect(clause).toBe("");
    });

    it("应转义字符串中的单引号", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "O'Brien" },
        allowedColumns
      );
      expect(clause).toBe("`name` = 'O''Brien'");
    });

    it("列类型未知时，等于 null 按 IS NULL 处理", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "null" },
        allowedColumns
      );
      expect(clause).toBe("`name` IS NULL");
    });

    it("字符串列的 null 应匹配文本", () => {
      const build = (operator: WhereOperator, value: string, value2?: string) =>
        buildWhereClause(
          { column: "name", operator, value, value2 },
          allowedColumns,
          columnTypes
        );
      expect(build("=", "null")).toBe("`name` = 'null'");
      expect(build("!=", "NULL")).toBe("`name` != 'NULL'");
      expect(build("LIKE", "null")).toBe("`name` LIKE 'null'");
      expect(build("IN", "a, NULL")).toBe("`name` IN ('a', 'NULL')");
      expect(build("BETWEEN", "null", "z")).toBe(
        "`name` BETWEEN 'null' AND 'z'"
      );
    });

    it("非字符串列的 null 不应生成恒不成立的条件", () => {
      const build = (operator: WhereOperator, value: string, value2?: string) =>
        buildWhereClause(
          { column: "id", operator, value, value2 },
          allowedColumns,
          columnTypes
        );
      expect(build("=", "null")).toBe("`id` IS NULL");
      expect(build("!=", "NULL")).toBe("`id` IS NOT NULL");
      expect(build("IN", "null")).toBe("`id` IS NULL");
      expect(build("IN", "1, null, 2")).toBe(
        "(`id` IN (1, 2) OR `id` IS NULL)"
      );
      expect(build(">", "null")).toBe("");
      expect(build("<=", "null")).toBe("");
      expect(build("BETWEEN", "1", "null")).toBe("");
      expect(build("LIKE", "null")).toBe("`id` LIKE 'null'");
    });

    it.each([
      "String",
      "FixedString(16)",
      "LowCardinality(String)",
      "Nullable(String)",
      "LowCardinality(Nullable(FixedString(3)))",
      "SimpleAggregateFunction(any, Nullable(String))",
    ])("ClickHouse %s 列的数字应加引号", (type) => {
      const build = (operator: WhereOperator, value: string) =>
        buildWhereClause(
          { column: "c", operator, value },
          ["c"],
          { c: type },
          "clickhouse"
        );
      expect(build("=", "123")).toBe("`c` = '123'");
      expect(build("IN", "1, null")).toBe("`c` IN ('1', 'null')");
      expect(build("LIKE", "1%")).toBe("`c` LIKE '1%'");
      expect(build("=", "")).toBe("`c` = ''");
    });

    it.each(["citext", "public.citext"])(
      "PostgreSQL %s 列的数字应加引号，LIKE 不转换类型",
      (type) => {
        const build = (operator: WhereOperator, value: string) =>
          buildWhereClause(
            { column: "c", operator, value },
            ["c"],
            { c: type },
            "postgres"
          );
        expect(build("=", "123")).toBe("\"c\" = '123'");
        expect(build("LIKE", "1%")).toBe("\"c\" LIKE '1%'");
      }
    );

    it.each([
      ["postgres", "integer", "CAST(\"c\" AS text)"],
      ["postgres", "timestamp without time zone", "CAST(\"c\" AS text)"],
      ["postgres", "jsonb", "CAST(\"c\" AS text)"],
      ["postgres", "text[]", "CAST(\"c\" AS text)"],
      ["postgres", "character varying(5)", "\"c\""],
      ["postgres", "character(5)", "\"c\""],
      ["postgres", "text", "\"c\""],
      ["postgres", "", "\"c\""],
      ["clickhouse", "UInt64", "toString(`c`)"],
      ["clickhouse", "Nullable(Decimal(18, 2))", "toString(`c`)"],
      ["clickhouse", "Array(String)", "toString(`c`)"],
      ["clickhouse", "JSON", "toString(`c`)"],
      ["clickhouse", "Enum8('a' = 1)", "`c`"],
      ["mysql", "int", "`c`"],
      ["sqlite", "INTEGER", "\"c\""],
      ["sqlserver", "int", "[c]"],
    ] as const)("%s 的 %s 列使用 LIKE", (dialect, type, operand) => {
      const build = (value: string) =>
        buildWhereClause(
          { column: "c", operator: "LIKE", value },
          ["c"],
          { c: type },
          dialect
        );
      expect(build("1%")).toBe(`${operand} LIKE '1%'`);
      expect(build("")).toBe(`${operand} LIKE ''`);
    });

    it("字符串列搜索数字时应格式化为字符串", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "123" },
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`name` = '123'");
    });

    it("字符串列 LIKE 数字时应格式化为字符串", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "LIKE", value: "123" },
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`name` LIKE '123'");
    });

    it("数值列搜索数字时保持数字格式", () => {
      const clause = buildWhereClause(
        { column: "status", operator: "=", value: "1" },
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`status` = 1");
    });

    it("字符串列 IN 数字时应格式化为字符串", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "IN", value: "123, 456" },
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`name` IN ('123', '456')");
    });

    it("字符串列不填值时应生成 = ''（空字符串）", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "" },
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`name` = ''");
    });

    it("数值列不填值时不应生成条件", () => {
      const clause = buildWhereClause(
        { column: "status", operator: "=", value: "" },
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("");
    });

    it("LIKE 不填值时应生成 LIKE ''", () => {
      const clause = buildWhereClause(
        { column: "status", operator: "LIKE", value: "" },
        allowedColumns
      );
      expect(clause).toBe("`status` LIKE ''");
    });

    it("PostgreSQL 方言应使用双引号标识符并保留反斜杠字面量", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "LIKE", value: '%\\"quoted%' },
        allowedColumns,
        columnTypes,
        "postgres"
      );
      expect(clause).toBe('"name" LIKE \'%\\"quoted%\'');
    });

    it("SQLite 方言应使用双引号标识符和单引号字符串转义", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "O'Brien" },
        allowedColumns,
        columnTypes,
        "sqlite"
      );
      expect(clause).toBe("\"name\" = 'O''Brien'");
    });

    it("SQL Server 方言应使用方括号标识符和单引号字符串转义", () => {
      const clause = buildWhereClause(
        { column: "name", operator: "=", value: "O'Brien" },
        allowedColumns,
        columnTypes,
        "sqlserver"
      );
      expect(clause).toBe("[name] = 'O''Brien'");
    });

    it("SQL Server 的非 ASCII 筛选值应加 N 前缀", () => {
      const build = (operator: WhereOperator, value: string, value2?: string) =>
        buildWhereClause(
          { column: "name", operator, value, value2 },
          allowedColumns,
          columnTypes,
          "sqlserver"
        );
      expect(build("=", "中文")).toBe("[name] = N'中文'");
      expect(build("LIKE", "%中文%")).toBe("[name] LIKE N'%中文%'");
      expect(build("IN", "中文, abc")).toBe("[name] IN (N'中文', 'abc')");
      expect(build("BETWEEN", "a", "中")).toBe("[name] BETWEEN 'a' AND N'中'");
    });

    it("SQL Server 的 datetime 筛选值不依赖登录语言", () => {
      const build = (
        type: string,
        operator: WhereOperator,
        value: string,
        value2?: string
      ) =>
        buildWhereClause(
          { column: "at", operator, value, value2 },
          ["at"],
          { at: type },
          "sqlserver"
        );
      expect(build("datetime", "=", "2024-03-04 05:06:07")).toBe(
        "[at] = '20240304 05:06:07'"
      );
      // 只有日期时也必须加引号，否则 SQL Server 会把它当作天数。
      expect(build("smalldatetime", ">=", "2024-03-04")).toBe(
        "[at] >= '20240304'"
      );
      expect(build("datetime", "IN", "2024-03-04, 2024/3/5, null")).toBe(
        "([at] IN ('20240304', '20240305') OR [at] IS NULL)"
      );
      expect(
        build("datetime", "BETWEEN", "2024-03-04", "2024-03-05 01:02:03")
      ).toBe("[at] BETWEEN '20240304' AND '20240305 01:02:03'");
      expect(build("datetime", "LIKE", "2024-03-04")).toBe(
        "[at] LIKE '2024-03-04'"
      );
      expect(build("datetime2(7)", "=", "2024-03-04")).toBe(
        "[at] = '2024-03-04'"
      );
      expect(build("varchar(30)", "=", "2024-03-04")).toBe(
        "[at] = '2024-03-04'"
      );
    });
  });

  describe("buildWhereClauseFromFilters (OR 分组)", () => {
    it("默认行为：未指定 group 时仍用 AND 连接", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "status", operator: "=", value: "1" },
          { column: "id", operator: ">", value: "10" },
        ],
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`status` = 1 AND `id` > 10");
    });

    it("不同 group 之间用 OR，同组内用 AND 并加括号", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "status", operator: "=", value: "1", group: "1" },
          { column: "id", operator: ">", value: "10", group: "1" },
          { column: "name", operator: "LIKE", value: "%Alice%", group: "2" },
        ],
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe(
        "(`status` = 1 AND `id` > 10) OR (`name` LIKE '%Alice%')"
      );
    });

    it("SQLite 分组筛选应使用双引号标识符", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "status", operator: "=", value: "1", group: "1" },
          { column: "name", operator: "LIKE", value: "%Alice%", group: "2" },
        ],
        allowedColumns,
        columnTypes,
        "sqlite"
      );
      expect(clause).toBe('("status" = 1) OR ("name" LIKE \'%Alice%\')');
    });

    it("禁用条件不参与分组与构建", () => {
      const clause = buildWhereClauseFromFilters(
        [
          {
            column: "status",
            operator: "=",
            value: "1",
            group: "1",
            enabled: false,
          },
          { column: "id", operator: ">", value: "10", group: "1" },
          { column: "name", operator: "=", value: "Bob", group: "2" },
        ],
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("(`id` > 10) OR (`name` = 'Bob')");
    });

    it("空 group 视为默认组 1", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "status", operator: "=", value: "1", group: " " },
          { column: "id", operator: ">", value: "10" },
        ],
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`status` = 1 AND `id` > 10");
    });
  });

  describe("columnSupportsEmptyStringValue", () => {
    it("无 columnTypes 时应为 false", () => {
      expect(columnSupportsEmptyStringValue("name", undefined)).toBe(false);
    });

    it("映射中无该列时应视为可按字符串处理空串", () => {
      expect(columnSupportsEmptyStringValue("new_col", columnTypes)).toBe(true);
    });

    it("varchar 列应为 true", () => {
      expect(columnSupportsEmptyStringValue("name", columnTypes)).toBe(true);
    });

    it("bigint 列应为 false", () => {
      expect(columnSupportsEmptyStringValue("id", columnTypes)).toBe(false);
    });
  });

  describe("isStringColumnType", () => {
    it("应识别 varchar 为字符串类型", () => {
      expect(isStringColumnType("varchar(255)")).toBe(true);
    });
    it("应识别 nvarchar 为字符串类型", () => {
      expect(isStringColumnType("nvarchar(100)")).toBe(true);
    });
    it("应识别 text 为字符串类型", () => {
      expect(isStringColumnType("text")).toBe(true);
    });
    it("应识别 int 为非字符串类型", () => {
      expect(isStringColumnType("int")).toBe(false);
    });
    it.each([
      "Array(String)",
      "Map(String, String)",
      "Nullable(UInt64)",
      "LowCardinality(UInt8)",
      "SimpleAggregateFunction(sum, UInt64)",
    ])("ClickHouse %s 不是字符串类型", (type) => {
      expect(isStringColumnType(type)).toBe(false);
    });
  });

  describe("buildWhereClauseFromFilters", () => {
    it("多个条件应用 AND 连接", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "status", operator: "=", value: "1" },
          { column: "name", operator: "LIKE", value: "%test%" },
        ],
        allowedColumns
      );
      expect(clause).toBe("`status` = 1 AND `name` LIKE '%test%'");
    });

    it("空配置列表应返回空字符串", () => {
      expect(buildWhereClauseFromFilters([], allowedColumns)).toBe("");
    });

    it("无效条件应被过滤掉", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "", operator: "=", value: "1" },
          { column: "status", operator: "=", value: "1" },
        ],
        allowedColumns
      );
      expect(clause).toBe("`status` = 1");
    });

    it("三个条件应正确拼接", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "id", operator: "BETWEEN", value: "1", value2: "100" },
          { column: "status", operator: "=", value: "1" },
          { column: "name", operator: "IS NOT NULL", value: "" },
        ],
        allowedColumns
      );
      expect(clause).toBe(
        "`id` BETWEEN 1 AND 100 AND `status` = 1 AND `name` IS NOT NULL"
      );
    });

    it("传入 columnTypes 时字符串列数字应格式化为字符串", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "name", operator: "=", value: "123" },
          { column: "status", operator: "=", value: "1" },
        ],
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`name` = '123' AND `status` = 1");
    });

    it("字符串值中的反斜杠双引号应在 WHERE 中保真", () => {
      const clause = buildWhereClauseFromFilters(
        [{ column: "name", operator: "LIKE", value: '%\\"quoted%' }],
        allowedColumns,
        columnTypes
      );
      expect(clause).toBe("`name` LIKE '%\\\\\"quoted%'");
    });

    it("PostgreSQL 方言多个条件应用双引号并保留分组", () => {
      const clause = buildWhereClauseFromFilters(
        [
          { column: "status", operator: "=", value: "1", group: "1" },
          { column: "name", operator: "=", value: "Alice", group: "2" },
        ],
        allowedColumns,
        columnTypes,
        "postgres"
      );
      expect(clause).toBe('("status" = 1) OR ("name" = \'Alice\')');
    });
  });

  describe("常量", () => {
    it("TWO_VALUE_OPERATORS 应包含 BETWEEN", () => {
      expect(TWO_VALUE_OPERATORS).toContain("BETWEEN");
    });

    it("NO_VALUE_OPERATORS 应包含 IS NULL 和 IS NOT NULL", () => {
      expect(NO_VALUE_OPERATORS).toContain("IS NULL");
      expect(NO_VALUE_OPERATORS).toContain("IS NOT NULL");
    });

    it("WHERE_OPERATORS 应包含所有常用操作符", () => {
      const values = WHERE_OPERATORS.map((o) => o.value);
      expect(values).toContain("=");
      expect(values).toContain("!=");
      expect(values).toContain(">");
      expect(values).toContain("<");
      expect(values).toContain("LIKE");
      expect(values).toContain("IN");
      expect(values).toContain("BETWEEN");
    });
  });
});
