import { describe, it, expect } from "vitest";
import type { DatabaseType } from "../types";
import {
  BULK_EXECUTED_SQL_PREVIEW_CAP,
  BULK_EXECUTED_SQL_UI_THRESHOLD,
  escapeSqlString,
  formatSqlValue,
  mysqlBinaryKeyColumns,
  generateInsertStatements,
  generateUpdateStatements,
  getExecutedSqlPreview,
  rowsToJsonArrayString,
  splitSqlStatements,
} from "../utils/sqlUtils";

describe("sqlUtils", () => {
  describe("splitSqlStatements", () => {
    it("应拆分单条语句", () => {
      expect(splitSqlStatements("SELECT 1")).toEqual(["SELECT 1"]);
    });

    it("应拆分为多条语句", () => {
      expect(splitSqlStatements("SELECT 1; SELECT 2")).toEqual([
        "SELECT 1",
        "SELECT 2",
      ]);
    });

    it("不应拆分引号内的分号", () => {
      expect(splitSqlStatements("INSERT INTO t VALUES ('a;b')")).toEqual([
        "INSERT INTO t VALUES ('a;b')",
      ]);
    });

    it("应正确处理空字符串和空白", () => {
      expect(splitSqlStatements("")).toEqual([]);
      expect(splitSqlStatements("   ")).toEqual([]);
      expect(splitSqlStatements("SELECT 1;\n\n  SELECT 2;")).toEqual([
        "SELECT 1",
        "SELECT 2",
      ]);
    });

    it("应处理反引号内的分号", () => {
      expect(splitSqlStatements("SELECT `col;name` FROM t")).toEqual([
        "SELECT `col;name` FROM t",
      ]);
    });

    it("不应把行注释里的分号当作语句结束", () => {
      expect(
        splitSqlStatements(
          "-- Import: choose target or USE your_db; blah\nSELECT 1;"
        )
      ).toEqual(["-- Import: choose target or USE your_db; blah\nSELECT 1"]);
    });

    it("不应把块注释里的分号当作语句结束", () => {
      expect(splitSqlStatements("SELECT 1 /* ; */; SELECT 2")).toEqual([
        "SELECT 1 /* ; */",
        "SELECT 2",
      ]);
    });

    it("字符串内的双减号不应视为行注释", () => {
      expect(splitSqlStatements("SELECT '-- a;b'")).toEqual([
        "SELECT '-- a;b'",
      ]);
    });

    it("SQL Server 的 GO 次数过大时保留原文，不生成海量语句", () => {
      expect(splitSqlStatements("SELECT 1\nGO 10000", "sqlserver")).toHaveLength(
        10_000
      );
      for (const count of ["10001", "99999999999999999999"]) {
        const sql = `SELECT 1\nGO ${count}\nSELECT 2`;
        expect(splitSqlStatements(sql, "sqlserver")).toEqual([sql]);
      }
    });

    // 与 src-tauri/src/db_ws/db/sql_script.rs 的 mysql_delimiter_* 用例保持一致。
    describe("MySQL DELIMITER", () => {
      it.each([";;", "//", "$$", "|", "END_OF"])(
        "分隔符 %s 应保持复合语句完整",
        (delimiter) => {
          const body =
            "CREATE TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW BEGIN\n" +
            "  -- 注释里的 ;; // $$\n  SET @a = 'x;;y//z$$';\n  SET @b = 4 / 2;\nEND";
          expect(
            splitSqlStatements(
              `SELECT 1;\nDELIMITER ${delimiter}\n${body}${delimiter}\nSELECT 2;\n${delimiter}\n` +
                "DELIMITER ;\nSELECT 3; SELECT 4",
              "mysql"
            )
          ).toEqual(["SELECT 1", body, "SELECT 2;", "SELECT 3", "SELECT 4"]);
        }
      );

      it("部分匹配后应重新匹配分隔符", () => {
        expect(
          splitSqlStatements(
            "DELIMITER //\nSELECT 4 / 2 /* // */ //\nSELECT 1 - 1//\nDELIMITER aab\nSELECT 'x' aaab",
            "mysql"
          )
        ).toEqual(["SELECT 4 / 2 /* // */", "SELECT 1 - 1", "SELECT 'x' a"]);
        expect(
          splitSqlStatements("DELIMITER $$\nSELECT $a$; b$$", "mysql")
        ).toEqual(["SELECT $a$; b"]);
        expect(splitSqlStatements("DELIMITER ;;\nSELECT 1;", "mysql")).toEqual([
          "SELECT 1;",
        ]);
      });

      it("只在语句开头识别，不区分大小写，分隔符可带引号", () => {
        expect(
          splitSqlStatements(
            "/* 说明 */\r\n  delimiter // 其余内容忽略\r\nSELECT 1;//\r\nDelimiter ';'\r\nSELECT 2;",
            "mysql"
          )
        ).toEqual(["/* 说明 */\r\n  SELECT 1;", "SELECT 2"]);
        expect(
          splitSqlStatements(
            "SELECT 1 AS delimiter ; SELECT\nDELIMITER //\n; -- DELIMITER //\nSELECT 'DELIMITER //\n';",
            "mysql"
          )
        ).toEqual([
          "SELECT 1 AS delimiter",
          "SELECT\nDELIMITER //",
          "-- DELIMITER //\nSELECT 'DELIMITER //\n'",
        ]);
      });

      it("缺少分隔符时应保留原文，由服务器报错", () => {
        expect(splitSqlStatements("DELIMITER\nSELECT 1;", "mysql")).toEqual([
          "DELIMITER\nSELECT 1",
        ]);
        expect(splitSqlStatements("DELIMITER '\nSELECT 1;", "mysql")).toEqual([
          "DELIMITER '\nSELECT 1",
        ]);
        expect(splitSqlStatements("DELIMITER", "mysql")).toEqual(["DELIMITER"]);
      });

      it("应支持 mysqldump 的条件注释", () => {
        expect(
          splitSqlStatements(
            "/*!50003 SET sql_mode = '' */ ;\nDELIMITER ;;\n" +
              "/*!50003 CREATE*/ /*!50003 TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW " +
              "BEGIN SET @a = 1; SET @b = 2; END */;;\nDELIMITER ;\n" +
              "/*!50003 SET sql_mode = @saved_sql_mode */ ;",
            "mysql"
          )
        ).toEqual([
          "/*!50003 SET sql_mode = '' */",
          "/*!50003 CREATE*/ /*!50003 TRIGGER t_ai AFTER INSERT ON t FOR EACH ROW " +
            "BEGIN SET @a = 1; SET @b = 2; END */",
          "/*!50003 SET sql_mode = @saved_sql_mode */",
        ]);
      });

      it.each(["postgres", "sqlite", "clickhouse"] as const)(
        "%s 不识别 DELIMITER",
        (dialect) => {
          expect(
            splitSqlStatements(
              "DELIMITER //\nSELECT 1; SELECT 2//\nDELIMITER ;\n-- end",
              dialect
            )
          ).toEqual(["DELIMITER //\nSELECT 1", "SELECT 2//\nDELIMITER"]);
        }
      );
    });
  });

  describe("getExecutedSqlPreview", () => {
    const thr = BULK_EXECUTED_SQL_UI_THRESHOLD;
    const cap = BULK_EXECUTED_SQL_PREVIEW_CAP;

    it("空列表应返回非批量且无切片", () => {
      expect(getExecutedSqlPreview([], thr, cap)).toEqual({
        total: 0,
        visibleSlice: [],
        hiddenCount: 0,
        isBulk: false,
      });
    });

    it("条数不超过阈值时应为非批量且 visibleSlice 为完整副本", () => {
      const list = Array.from({ length: thr }, (_, i) => `SELECT ${i};`);
      const r = getExecutedSqlPreview(list, thr, cap);
      expect(r.isBulk).toBe(false);
      expect(r.total).toBe(thr);
      expect(r.visibleSlice).toEqual(list);
      expect(r.hiddenCount).toBe(0);
      expect(r.visibleSlice).not.toBe(list);
    });

    it("条数为 threshold + 1 时应为批量并按 previewCap 切片", () => {
      const list = Array.from(
        { length: thr + 1 },
        (_, i) => `INSERT INTO t VALUES (${i});`
      );
      const r = getExecutedSqlPreview(list, thr, 10);
      expect(r.isBulk).toBe(true);
      expect(r.total).toBe(thr + 1);
      expect(r.visibleSlice).toHaveLength(10);
      expect(r.hiddenCount).toBe(list.length - 10);
      expect(r.visibleSlice[0]).toBe(list[0]);
    });

    it("批量模式下 previewCap 为 0 时 visibleSlice 为空且 hiddenCount 等于 total", () => {
      const list = ["a", "b", "c"];
      const r = getExecutedSqlPreview(list, 1, 0);
      expect(r.isBulk).toBe(true);
      expect(r.visibleSlice).toEqual([]);
      expect(r.hiddenCount).toBe(3);
    });
  });

  describe("escapeSqlString", () => {
    it("应该转义单引号（标准 SQL 双引号转义）", () => {
      expect(escapeSqlString("it's a test")).toBe("it''s a test");
    });

    it("应该转义反斜杠，避免 MySQL 默认字符串模式吞掉反斜杠", () => {
      expect(escapeSqlString('path\\to\\"file')).toBe('path\\\\to\\\\"file');
    });

    it("应该同时转义单引号和反斜杠", () => {
      expect(escapeSqlString("it's a \\test")).toBe("it''s a \\\\test");
    });

    it("普通字符串不需要转义", () => {
      expect(escapeSqlString("hello world")).toBe("hello world");
    });

    it("空字符串应返回空字符串", () => {
      expect(escapeSqlString("")).toBe("");
    });
  });

  describe("formatSqlValue", () => {
    it("null 应返回 NULL", () => {
      expect(formatSqlValue(null)).toBe("NULL");
    });

    it("undefined 应返回 NULL", () => {
      expect(formatSqlValue(undefined)).toBe("NULL");
    });

    it("数字应返回字符串表示", () => {
      expect(formatSqlValue(42)).toBe("42");
      expect(formatSqlValue(3.14)).toBe("3.14");
      expect(formatSqlValue(0)).toBe("0");
      expect(formatSqlValue(-100)).toBe("-100");
    });

    it("布尔值应转为 1/0", () => {
      expect(formatSqlValue(true)).toBe("1");
      expect(formatSqlValue(false)).toBe("0");
    });

    it("PostgreSQL 布尔值应转为 true/false", () => {
      expect(formatSqlValue(true, "postgres")).toBe("true");
      expect(formatSqlValue(false, "postgres")).toBe("false");
    });

    it("SQLite 布尔值应转为 true/false", () => {
      expect(formatSqlValue(true, "sqlite")).toBe("true");
      expect(formatSqlValue(false, "sqlite")).toBe("false");
    });

    // SQL Server 按登录语言解析 `2024-03-04` 的月日顺序，`20240304` 则不受影响。
    it.each([
      ["2024-03-04 05:06:07.123", "'20240304 05:06:07.123'"],
      ["2024-03-04", "'20240304'"],
      ["2024/3/4 5:06", "'20240304 5:06'"],
      ["2024-03-04T05:06:07", "'2024-03-04T05:06:07'"],
      ["04-03-2024", "'04-03-2024'"],
      ["2024-03/04", "'2024-03/04'"],
    ])("SQL Server 的 datetime 值 %s 不依赖登录语言", (value, expected) => {
      expect(formatSqlValue(value, "sqlserver", "datetime")).toBe(expected);
      expect(formatSqlValue(value, "sqlserver", "smalldatetime")).toBe(
        expected
      );
    });

    it.each([
      ["sqlserver", "varchar(30)"],
      ["sqlserver", "date"],
      ["sqlserver", "datetime2(7)"],
      ["sqlserver", "datetimeoffset(7)"],
      ["sqlserver", undefined],
      ["mysql", "datetime"],
      ["sqlite", "datetime"],
    ] as const)("%s 的 %s 列不改写日期", (dialect, type) => {
      expect(formatSqlValue("2024-03-04", dialect, type)).toBe("'2024-03-04'");
    });

    // 数值列会把这段文本转换为无穷大，文本列则保留原文，不加引号反而会改变文本列的内容。
    it.each(["REAL", "TEXT", undefined])(
      "SQLite 的无穷大（%s 列）按文本字面量生成",
      (type) => {
        expect(formatSqlValue("9e999", "sqlite", type)).toBe("'9e999'");
        expect(formatSqlValue("-9e999", "sqlite", type)).toBe("'-9e999'");
      }
    );

    it("字符串应加引号并转义", () => {
      expect(formatSqlValue("hello")).toBe("'hello'");
      expect(formatSqlValue("it's")).toBe("'it''s'");
    });

    it("PostgreSQL 字符串只双写单引号，不转义反斜杠", () => {
      expect(formatSqlValue("it's a \\test", "postgres")).toBe(
        "'it''s a \\test'"
      );
    });

    it("空字符串应返回带引号的空字符串", () => {
      expect(formatSqlValue("")).toBe("''");
    });
  });

  describe("generateInsertStatements", () => {
    it("按 PostgreSQL 方言保留已导出的标识列值", () => {
      expect(
        generateInsertStatements("users", ["id"], [{ id: 7 }], [], "postgres", {
          preserveIdentity: true,
        })
      ).toBe('INSERT INTO "users" ("id") OVERRIDING SYSTEM VALUE VALUES (7);');
    });

    it("按 SQL Server 方言在指定 schema 中保留标识列和 Unicode 数据", () => {
      expect(
        generateInsertStatements(
          "users",
          ["id", "name"],
          [{ id: 7, name: "中文" }],
          [],
          "sqlserver",
          {
            schema: "app",
            preserveIdentity: true,
          }
        )
      ).toBe(
        [
          "SET IDENTITY_INSERT [app].[users] ON;",
          "INSERT INTO [app].[users] ([id], [name]) VALUES (7, N'中文');",
          "SET IDENTITY_INSERT [app].[users] OFF;",
        ].join("\n")
      );
    });

    it("应该生成正确的 INSERT 语句", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name", "email"],
        [{ id: 1, name: "Alice", email: "alice@test.com" }]
      );
      expect(result).toBe(
        "INSERT INTO `users` (`id`, `name`, `email`) VALUES (1, 'Alice', 'alice@test.com');"
      );
    });

    it("PostgreSQL 应使用双引号标识符", () => {
      const result = generateInsertStatements(
        "QuestionOption",
        ["id", "questionId", "label", "content", "position", "isCorrect"],
        [
          {
            id: "cmsd0kqql001h07pf62jbmum5",
            questionId: "cmsd0kqql001h07pf62jbmum5",
            label: "A",
            content: "放弃，抛弃",
            position: 0,
            isCorrect: true,
          },
        ],
        [],
        "postgres"
      );
      expect(result).toBe(
        'INSERT INTO "QuestionOption" ("id", "questionId", "label", "content", "position", "isCorrect") VALUES (\'cmsd0kqql001h07pf62jbmum5\', \'cmsd0kqql001h07pf62jbmum5\', \'A\', \'放弃，抛弃\', 0, true);'
      );
    });

    it("SQLite 应使用双引号标识符", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name"],
        [{ id: 1, name: "Alice" }],
        [],
        "sqlite"
      );
      expect(result).toBe(
        'INSERT INTO "users" ("id", "name") VALUES (1, \'Alice\');'
      );
    });

    it("SQL Server 应使用方括号标识符", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name"],
        [{ id: 1, name: "Alice" }],
        [],
        "sqlserver"
      );
      expect(result).toBe(
        "INSERT INTO [users] ([id], [name]) VALUES (1, 'Alice');"
      );
    });

    it("SQL Server 按列类型改写 datetime 列的日期", () => {
      const types: Record<string, string> = {
        at: "datetime",
        note: "varchar(30)",
      };
      expect(
        generateInsertStatements(
          "t",
          ["at", "note"],
          [{ at: "2024-03-04 05:06:07", note: "2024-03-04" }],
          [],
          "sqlserver",
          undefined,
          undefined,
          (column) => types[column]
        )
      ).toBe(
        "INSERT INTO [t] ([at], [note]) VALUES ('20240304 05:06:07', '2024-03-04');"
      );
    });

    it("SQL Server 只为非 ASCII 文本加 N 前缀", () => {
      expect(
        generateInsertStatements(
          "users",
          ["id", "name", "note"],
          [{ id: 1, name: "中'文", note: "abc" }],
          [],
          "sqlserver"
        )
      ).toBe(
        "INSERT INTO [users] ([id], [name], [note]) VALUES (1, N'中''文', 'abc');"
      );
      expect(formatSqlValue("中文", "mysql")).toBe("'中文'");
    });

    it("MySQL 二进制主键按十六进制字面量输出，其他列仍是字符串", () => {
      const types: Record<string, string> = {
        id: "binary(2)",
        name: "varchar(20)",
      };
      const keys = mysqlBinaryKeyColumns(
        ["id", "name"],
        (column) => types[column],
        "mysql"
      );
      expect(
        generateInsertStatements(
          "t",
          ["id", "name"],
          [
            { id: "0x00FF", name: "0x00FF" },
            { id: "ab", name: null },
          ],
          [],
          "mysql",
          undefined,
          keys
        )
      ).toBe(
        [
          "INSERT INTO `t` (`id`, `name`) VALUES (0x00FF, '0x00FF');",
          "INSERT INTO `t` (`id`, `name`) VALUES ('ab', NULL);",
        ].join("\n")
      );
      expect(
        generateUpdateStatements(
          "db",
          "t",
          [{ primaryKeys: { id: "0x00FF" }, colName: "name", newValue: "x" }],
          "mysql",
          keys
        )
      ).toBe("UPDATE `db`.`t` SET `name` = 'x' WHERE `id` = 0x00FF;");
      expect(
        mysqlBinaryKeyColumns(["id"], () => "binary(2)", "sqlite")
      ).toBeUndefined();
    });

    it("MySQL BIT 列按数值输出，超出安全整数的值不加引号", () => {
      const types: Record<string, string> = {
        id: "bit(64)",
        flags: "BIT(64)",
        name: "varchar(20)",
      };
      const literals = mysqlBinaryKeyColumns(
        ["id"],
        (column) => types[column],
        "mysql"
      );
      const max = "18446744073709551615";
      expect(
        generateInsertStatements(
          "t",
          ["id", "flags", "name"],
          [
            { id: max, flags: "b'101'", name: max },
            { id: 5, flags: null, name: "1" },
          ],
          [],
          "mysql",
          undefined,
          literals
        )
      ).toBe(
        [
          `INSERT INTO \`t\` (\`id\`, \`flags\`, \`name\`) VALUES (${max}, b'101', '${max}');`,
          "INSERT INTO `t` (`id`, `flags`, `name`) VALUES (5, NULL, '1');",
        ].join("\n")
      );
      expect(
        generateUpdateStatements(
          "db",
          "t",
          [
            { primaryKeys: { id: max }, colName: "flags", newValue: "7" },
            { primaryKeys: { id: max }, colName: "name", newValue: "7" },
          ],
          "mysql",
          literals
        )
      ).toBe(
        `UPDATE \`db\`.\`t\` SET \`flags\` = 7, \`name\` = '7' WHERE \`id\` = ${max};`
      );
    });

    it("应该在 INSERT 字符串值中保留反斜杠双引号内容", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "payload"],
        [{ id: 1, payload: 'value\\"quoted' }]
      );
      expect(result).toBe(
        "INSERT INTO `users` (`id`, `payload`) VALUES (1, 'value\\\\\"quoted');"
      );
    });

    it("应该支持多行生成", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name"],
        [
          { id: 1, name: "Alice" },
          { id: 2, name: "Bob" },
          { id: 3, name: "Charlie" },
        ]
      );
      const lines = result.split("\n");
      expect(lines).toHaveLength(3);
      expect(lines[0]).toBe(
        "INSERT INTO `users` (`id`, `name`) VALUES (1, 'Alice');"
      );
      expect(lines[1]).toBe(
        "INSERT INTO `users` (`id`, `name`) VALUES (2, 'Bob');"
      );
      expect(lines[2]).toBe(
        "INSERT INTO `users` (`id`, `name`) VALUES (3, 'Charlie');"
      );
    });

    it("应该能排除指定的列 (主键)", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name", "email"],
        [{ id: 1, name: "Alice", email: "alice@test.com" }],
        ["id"]
      );
      expect(result).toBe(
        "INSERT INTO `users` (`name`, `email`) VALUES ('Alice', 'alice@test.com');"
      );
    });

    it("应该正确处理 NULL 值", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name", "bio"],
        [{ id: 1, name: "Alice", bio: null }]
      );
      expect(result).toBe(
        "INSERT INTO `users` (`id`, `name`, `bio`) VALUES (1, 'Alice', NULL);"
      );
    });

    it("应该正确处理特殊字符", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name"],
        [{ id: 1, name: "O'Brien" }]
      );
      expect(result).toBe(
        "INSERT INTO `users` (`id`, `name`) VALUES (1, 'O''Brien');"
      );
    });

    it("排除所有列时应返回空字符串", () => {
      const result = generateInsertStatements(
        "users",
        ["id"],
        [{ id: 1 }],
        ["id"]
      );
      expect(result).toBe("");
    });

    it("空行数据应返回空字符串", () => {
      const result = generateInsertStatements("users", ["id", "name"], []);
      expect(result).toBe("");
    });

    it("应该支持排除多个主键列 (复合主键)", () => {
      const result = generateInsertStatements(
        "order_items",
        ["order_id", "product_id", "quantity", "price"],
        [{ order_id: 1, product_id: 100, quantity: 2, price: 9.99 }],
        ["order_id", "product_id"]
      );
      expect(result).toBe(
        "INSERT INTO `order_items` (`quantity`, `price`) VALUES (2, 9.99);"
      );
    });

    it("应该正确处理 undefined 值 (缺失的列)", () => {
      const result = generateInsertStatements(
        "users",
        ["id", "name", "email"],
        [{ id: 1, name: "Alice" }] // email is undefined
      );
      expect(result).toBe(
        "INSERT INTO `users` (`id`, `name`, `email`) VALUES (1, 'Alice', NULL);"
      );
    });
  });

  describe("rowsToJsonArrayString", () => {
    it("应按指定列导出为格式化的 JSON 数组", () => {
      const s = rowsToJsonArrayString(
        [
          { id: 1, name: "Alice", extra: "x" },
          { id: 2, name: "Bob", extra: "y" },
        ],
        ["id", "name"]
      );
      expect(s).toBe(
        `[
  {
    "id": 1,
    "name": "Alice"
  },
  {
    "id": 2,
    "name": "Bob"
  }
]`
      );
    });

    it("列名为空时应返回 []", () => {
      expect(rowsToJsonArrayString([{ id: 1 }], [])).toBe("[]");
    });

    it("应序列化 null 且将 BigInt 转为字符串", () => {
      const s = rowsToJsonArrayString(
        [{ id: 1n, note: null }] as Record<string, unknown>[],
        ["id", "note"]
      );
      expect(s).toContain('"id": "1"');
      expect(s).toContain('"note": null');
    });
  });

  describe("generateUpdateStatements", () => {
    it("应该生成正确的 UPDATE 语句", () => {
      const result = generateUpdateStatements("mydb", "users", [
        { primaryKeys: { id: 1 }, colName: "name", newValue: "Alice Updated" },
      ]);
      expect(result).toBe(
        "UPDATE `mydb`.`users` SET `name` = 'Alice Updated' WHERE `id` = 1;"
      );
    });

    it("同一行多列修改应合并为一条 UPDATE", () => {
      const result = generateUpdateStatements("mydb", "users", [
        { primaryKeys: { id: 1 }, colName: "name", newValue: "Alice" },
        {
          primaryKeys: { id: 1 },
          colName: "email",
          newValue: "alice@test.com",
        },
      ]);
      expect(result).toBe(
        "UPDATE `mydb`.`users` SET `name` = 'Alice', `email` = 'alice@test.com' WHERE `id` = 1;"
      );
    });

    it("不同行应生成多条 UPDATE", () => {
      const result = generateUpdateStatements("mydb", "users", [
        { primaryKeys: { id: 1 }, colName: "name", newValue: "A" },
        { primaryKeys: { id: 2 }, colName: "email", newValue: "b@test.com" },
      ]);
      const lines = result.split("\n");
      expect(lines).toHaveLength(2);
      expect(lines[0]).toBe(
        "UPDATE `mydb`.`users` SET `name` = 'A' WHERE `id` = 1;"
      );
      expect(lines[1]).toBe(
        "UPDATE `mydb`.`users` SET `email` = 'b@test.com' WHERE `id` = 2;"
      );
    });

    it("应该支持复合主键", () => {
      const result = generateUpdateStatements("mydb", "order_items", [
        {
          primaryKeys: { order_id: 1, product_id: 100 },
          colName: "quantity",
          newValue: 3,
        },
      ]);
      expect(result).toBe(
        "UPDATE `mydb`.`order_items` SET `quantity` = 3 WHERE `order_id` = 1 AND `product_id` = 100;"
      );
    });

    it("应该正确处理 NULL 值", () => {
      const result = generateUpdateStatements("mydb", "users", [
        { primaryKeys: { id: 1 }, colName: "bio", newValue: null },
      ]);
      expect(result).toBe(
        "UPDATE `mydb`.`users` SET `bio` = NULL WHERE `id` = 1;"
      );
    });

    it("应该在 UPDATE 字符串值和主键中保留反斜杠双引号内容", () => {
      const result = generateUpdateStatements("mydb", "users", [
        {
          primaryKeys: { id: 'pk\\"1' },
          colName: "payload",
          newValue: 'value\\"quoted',
        },
      ]);
      expect(result).toBe(
        "UPDATE `mydb`.`users` SET `payload` = 'value\\\\\"quoted' WHERE `id` = 'pk\\\\\"1';"
      );
    });

    it("PostgreSQL 应使用双引号标识符与 true/false", () => {
      const result = generateUpdateStatements(
        "public",
        "QuestionOption",
        [
          {
            primaryKeys: { id: "abc" },
            colName: "isCorrect",
            newValue: true,
          },
        ],
        "postgres"
      );
      expect(result).toBe(
        'UPDATE "public"."QuestionOption" SET "isCorrect" = true WHERE "id" = \'abc\';'
      );
    });

    it("SQL Server 应使用方括号标识符", () => {
      const result = generateUpdateStatements(
        "dbo",
        "users",
        [{ primaryKeys: { id: 1 }, colName: "name", newValue: "Alice" }],
        "sqlserver"
      );
      expect(result).toBe(
        "UPDATE [dbo].[users] SET [name] = 'Alice' WHERE [id] = 1;"
      );
    });

    describe("单精度主键", () => {
      const where = (
        dialect: DatabaseType,
        type: string,
        key: unknown
      ): string =>
        generateUpdateStatements(
          "d",
          "t",
          [{ primaryKeys: { k: key }, colName: "s", newValue: "x" }],
          dialect,
          undefined,
          (column) => (column === "k" ? type : "varchar(20)")
        ).split(" WHERE ")[1];

      it.each<[DatabaseType, string, string]>([
        ["mysql", "float", "`k`"],
        ["mysql", "FLOAT unsigned", "`k`"],
        ["mysql", "float(10,2)", "`k`"],
        ["postgres", "real", '"k"'],
        ["sqlserver", "real", "[k]"],
      ])("%s 的 %s 列按实际存储的值定位", (dialect, type, name) => {
        expect(where(dialect, type, 0.1)).toBe(
          `${name} = 0.10000000149011612;`
        );
        expect(where(dialect, type, 1e-7)).toBe(
          `${name} = 1.0000000116860974e-7;`
        );
        // 单精度能精确表示的值不变。
        expect(where(dialect, type, 16777216)).toBe(`${name} = 16777216;`);
      });

      it.each<[DatabaseType, string]>([
        ["mysql", "double"],
        ["mysql", "decimal(10,2)"],
        ["postgres", "double precision"],
        ["sqlite", "REAL"],
        ["sqlite", "FLOAT"],
        ["sqlserver", "float"],
        ["clickhouse", "Float64"],
      ])("%s 的 %s 列保持原值", (dialect, type) => {
        expect(where(dialect, type, 0.1)).toMatch(/ = 0\.1;$/);
      });

      it("ZEROFILL 文本换算为数值，非数值文本保持原样", () => {
        expect(where("mysql", "float(8,2) unsigned zerofill", "00000.10")).toBe(
          "`k` = 0.10000000149011612;"
        );
        expect(where("mysql", "float unsigned zerofill", "000000000012")).toBe(
          "`k` = '000000000012';"
        );
        expect(where("postgres", "real", "NaN")).toBe("\"k\" = 'NaN';");
      });

      it("新值按填写的内容显示", () => {
        expect(
          generateUpdateStatements(
            "d",
            "t",
            [{ primaryKeys: { k: 0.1 }, colName: "k", newValue: 0.2 }],
            "mysql",
            undefined,
            () => "float"
          )
        ).toBe(
          "UPDATE `d`.`t` SET `k` = 0.2 WHERE `k` = 0.10000000149011612;"
        );
      });
    });

    it("SQL Server 的新值和定位键都按列类型改写日期", () => {
      const types: Record<string, string> = {
        at: "datetime",
        due: "smalldatetime",
        note: "varchar(30)",
      };
      const primaryKeys = { at: "2024-03-04 00:00:00" };
      expect(
        generateUpdateStatements(
          "dbo",
          "t",
          [
            { primaryKeys, colName: "due", newValue: "2024-05-06 07:08:00" },
            { primaryKeys, colName: "note", newValue: "2024-05-06" },
          ],
          "sqlserver",
          undefined,
          (column) => types[column]
        )
      ).toBe(
        "UPDATE [dbo].[t] SET [due] = '20240506 07:08:00', [note] = '2024-05-06' WHERE [at] = '20240304 00:00:00';"
      );
    });

    it("PostgreSQL 字符串只双写单引号，不转义反斜杠", () => {
      const result = generateUpdateStatements(
        "public",
        "users",
        [
          {
            primaryKeys: { id: 1 },
            colName: "bio",
            newValue: "it's a \\path",
          },
        ],
        "postgres"
      );
      expect(result).toBe(
        'UPDATE "public"."users" SET "bio" = \'it\'\'s a \\path\' WHERE "id" = 1;'
      );
    });
  });
});
