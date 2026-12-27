import { describe, expect, it } from "vitest";
import { listUnqualifiedSqlServerNames } from "../utils/sqlServerUnqualifiedNames";

describe("listUnqualifiedSqlServerNames", () => {
  it.each<[string, string[]]>([
    ["SELECT * FROM orders", ["orders"]],
    ["SELECT * FROM [my orders] AS o", ["my orders"]],
    ["SELECT * FROM a, sales.b, c x", ["a", "c"]],
    ["SELECT * FROM a x JOIN b ON x.id = b.id, c", ["a", "b", "c"]],
    ["SELECT * FROM a (NOLOCK) WHERE id IN (SELECT id FROM b)", ["a", "b"]],
    ["SELECT * FROM a WITH (NOLOCK), b", ["a", "b"]],
    ["SELECT * FROM (SELECT * FROM a) d", ["a"]],
    ["SELECT * FROM Orders; SELECT * FROM orders", ["Orders"]],
    ["INSERT INTO orders (id) VALUES (1)", ["orders"]],
    ["INSERT TOP (5) orders SELECT * FROM sales.b", ["orders"]],
    ["SELECT * INTO copy FROM sales.orders", ["copy"]],
    ["UPDATE orders SET id = 1", ["orders"]],
    ["UPDATE TOP (1) orders SET id = 1", ["orders"]],
    ["DELETE orders WHERE id = 1", ["orders"]],
    ["DELETE FROM orders WHERE id = 1", ["orders"]],
    [
      "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE;",
      ["t", "s"],
    ],
    ["CREATE TABLE t (id int REFERENCES p(id) ON DELETE CASCADE)", ["t", "p"]],
    ["TRUNCATE TABLE t", ["t"]],
    ["DROP TABLE IF EXISTS sales.a, b", ["b"]],
    ["ALTER TABLE t ADD c int", ["t"]],
    ["CREATE UNIQUE INDEX ix ON t (id)", ["t"]],
    ["DROP INDEX IF EXISTS ix ON t", ["t"]],
    ["SET IDENTITY_INSERT t ON", ["t"]],
    ["UPDATE STATISTICS t", ["t"]],
    ["SELECT NEXT VALUE FOR seq", ["seq"]],
    ["CREATE SYNONYM sales.s FOR t", ["t"]],
    ["EXEC p 1", ["p"]],
    ["DECLARE @r int; EXEC @r = p", ["p"]],
  ])("列出未写 schema 的对象：%s", (sql, names) => {
    expect(listUnqualifiedSqlServerNames([sql])).toEqual(names);
  });

  it.each([
    "SELECT 1",
    "SELECT * FROM sales.orders o JOIN [sales].[items] i ON o.id = i.id",
    "SELECT * FROM t.sales.orders",
    "SELECT * FROM t..orders",
    "SELECT * FROM #tmp; SELECT * FROM ##tmp; SELECT * FROM @rows",
    "INSERT INTO #tmp VALUES (1); DROP TABLE #tmp",
    "WITH c AS (SELECT * FROM sales.a), d (id) AS (SELECT id FROM c) SELECT * FROM c JOIN d ON 1 = 1",
    "UPDATE o SET id = 1 FROM sales.orders o",
    "UPDATE orders SET id = 1 FROM sales.orders",
    "DELETE o FROM sales.orders AS o",
    "MERGE sales.t AS t USING sales.s AS s ON t.id = s.id WHEN MATCHED THEN UPDATE SET id = 1 WHEN NOT MATCHED THEN INSERT (id) VALUES (1);",
    "SELECT * FROM OPENJSON(@json) j",
    "SELECT TRIM('x' FROM name) FROM sales.t",
    "SELECT * FROM sales.t WHERE a IS NOT DISTINCT FROM b",
    "FETCH NEXT FROM cur INTO @id",
    "CREATE TYPE sales.code FROM int",
    "EXEC sp_help 'x'",
    "EXEC ('SELECT 1')",
    "EXECUTE AS USER = 'x'",
    "RESTORE DATABASE d FROM DISK = 'x'",
    "SELECT 'FROM orders' -- FROM orders",
    "SELECT t.[from], @from FROM sales.t",
  ])("不误报：%s", (sql) => {
    expect(listUnqualifiedSqlServerNames([sql])).toEqual([]);
  });

  it("定义体内的名称按对象自己的 schema 解析，只检查对象名和触发器所在的表", () => {
    expect(
      listUnqualifiedSqlServerNames([
        "CREATE PROCEDURE sales.p AS SELECT * FROM orders",
        "CREATE OR ALTER VIEW v AS SELECT * FROM orders",
        "CREATE TRIGGER sales.tr ON t AFTER INSERT AS SELECT * FROM orders",
      ])
    ).toEqual(["v", "t"]);
  });

  it("CTE 只在所属语句内有效", () => {
    expect(
      listUnqualifiedSqlServerNames([
        "WITH c AS (SELECT 1 a) SELECT * FROM c; SELECT * FROM c",
      ])
    ).toEqual(["c"]);
  });
});
