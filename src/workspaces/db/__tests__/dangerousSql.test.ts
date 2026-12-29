import { describe, it, expect } from "vitest";
import type { DatabaseType } from "../types";
import { listDangerousSqlStatements } from "../utils/dangerousSql";
import { splitSqlStatements } from "../utils/sqlUtils";
import cases from "./dangerousSqlCases.json";
import splitCases from "./splitSqlCases.json";

const collapse = (sql: string) => sql.replace(/\s+/g, " ").trim();

describe("dangerousSql", () => {
  it("识别 TRUNCATE / DROP DATABASE / DROP SCHEMA", () => {
    for (const sql of [
      "truncate table t",
      "DROP DATABASE `x`",
      "drop schema db1",
    ])
      expect(listDangerousSqlStatements([sql], "mysql")).toEqual([sql]);
  });

  it("普通 DML/DDL 不误报", () => {
    expect(
      listDangerousSqlStatements(
        ["select * from t", "drop table t", "delete from t where id=1"],
        "mysql"
      )
    ).toEqual([]);
  });

  it("过滤多条", () => {
    expect(
      listDangerousSqlStatements(
        ["select 1", "truncate a", "-- 清理\ndrop database x"],
        "mysql"
      )
    ).toEqual(["truncate a", "drop database x"]);
  });

  it("行注释中的回车不会藏住 MySQL 的高危语句", () => {
    const sql = "-- c\r'\nDROP DATABASE x -- '";
    expect(listDangerousSqlStatements([sql], "mysql")).toEqual([
      "DROP DATABASE x",
    ]);
    // 服务器把回车之后的内容也当作注释。
    expect(
      listDangerousSqlStatements(["-- c\rDROP DATABASE x"], "mysql")
    ).toEqual([]);
  });

  // 后端 sql_file/tests.rs 使用同一份用例，保证导入预检与编辑器规则一致。
  it.each(
    cases.flatMap(({ name, dialects, sql, dangerous }) =>
      dialects.map((dialect) => ({ name, dialect, sql, dangerous }))
    )
  )("$dialect：$name", ({ dialect, sql, dangerous }) => {
    expect(
      listDangerousSqlStatements([sql], dialect as DatabaseType).map(collapse)
    ).toEqual(dangerous);
  });

  // 后端 sql_script.rs 与 sql_file/tests.rs 使用同一份用例。
  it.each(
    splitCases.flatMap(({ dialects, ...rest }) =>
      dialects.map((dialect) => ({ dialect: dialect as DatabaseType, ...rest }))
    )
  )(
    "$dialect 切分后检查：$name",
    ({ dialect, sql, statements, dangerous }) => {
      const actual = splitSqlStatements(sql, dialect);
      expect(actual).toEqual(statements);
      expect(listDangerousSqlStatements(actual, dialect).map(collapse)).toEqual(
        dangerous
      );
    }
  );
});
