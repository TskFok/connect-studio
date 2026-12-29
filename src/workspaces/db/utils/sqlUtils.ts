import type { DatabaseType } from "../types";
import { cellText, jsonSerializeReplacer } from "./cellText";
import {
  formatClickHouseComposite,
  isClickHouseNonFinite,
} from "./clickHouseLiteral";
import { quoteIdentifier } from "./sqlCompletion";
import {
  quoteUsesBackslashEscapes,
  scanSqlTokens,
  startsSqlLineComment,
} from "./sqlCompletionTokenizer";

/** `DELIMITER` 命令占一整行；其后必须有空白，`DELIMITER;` 不是命令。 */
const DELIMITER_COMMAND = /DELIMITER(?=\s)([^\n]*)(?:\n|$)/iy;

const SQLITE_GAP = String.raw`(?:\s|--[^\n]*(?:\n|$)|/\*[\s\S]*?\*/)`;
/** `[EXPLAIN [QUERY PLAN]] CREATE [TEMP | TEMPORARY] TRIGGER …` */
const SQLITE_TRIGGER_DEFINITION = new RegExp(
  `^${SQLITE_GAP}*(?:EXPLAIN${SQLITE_GAP}+(?:QUERY${SQLITE_GAP}+PLAN${SQLITE_GAP}+)?)?` +
    `CREATE${SQLITE_GAP}+(?:TEMP(?:ORARY)?${SQLITE_GAP}+)?TRIGGER(?!\\w)`,
  "i"
);
const SQLITE_TRIGGER_END = new RegExp(
  `^${SQLITE_GAP}*END${SQLITE_GAP}*$`,
  "i"
);

/** 标识符可以含 `$`，`a$b$` 不是美元引号。 */
const POSTGRES_WORD = /[A-Za-z_\u0080-\uffff][\w$\u0080-\uffff]*/y;
const POSTGRES_DOLLAR_TAG =
  /\$(?:[A-Za-z_\u0080-\uffff][\w\u0080-\uffff]*)?\$/y;

/**
 * PostgreSQL `CREATE [OR REPLACE] FUNCTION | PROCEDURE … BEGIN ATOMIC … END` 的识别进度；
 * 数字表示位于函数体内，值为尚未结束的 `BEGIN` 与 `CASE` 层数。
 */
type RoutineState = "start" | "create" | "header" | "begin" | "other" | number;

/** 读到下一个未加引号的单词后的状态。与后端 `RoutineState::next` 一致，修改时需同步。 */
function nextRoutineState(state: RoutineState, word: string): RoutineState {
  if (state === "other") return state;
  const keyword = word.toUpperCase();
  if (typeof state === "number") {
    if (keyword === "CASE") return state + 1;
    if (keyword !== "END") return state;
    return state > 1 ? state - 1 : "other";
  }
  if (state === "start") return keyword === "CREATE" ? "create" : "other";
  if (state === "create") {
    if (keyword === "OR" || keyword === "REPLACE") return state;
    return keyword === "FUNCTION" || keyword === "PROCEDURE"
      ? "header"
      : "other";
  }
  if (state === "begin" && keyword === "ATOMIC") return 1;
  return keyword === "BEGIN" ? "begin" : "header";
}

function matchAt(pattern: RegExp, sql: string, index: number): string {
  pattern.lastIndex = index;
  return pattern.exec(sql)?.[0] ?? "";
}

/** MySQL 与 MariaDB 会执行其内容的条件注释。 */
const MYSQL_CONDITIONAL_COMMENT = /\/\*M?!/y;

/** `GO [次数]` 独占一行，后面可以有行注释。 */
const GO_COMMAND = /GO(?:[^\S\n]+(\d+))?[^\S\n]*(?:--[^\n]*)?(?:\n|$)/iy;
/** 超过时保留原文，由服务器报语法错误，避免一次生成过多语句。 */
const MAX_GO_REPEAT = 10_000;

/** 按独占一行的 `GO` 分批；批次内的分号不拆分，变量和存储过程定义依赖整批发送。 */
function splitSqlServerBatches(sql: string): string[] {
  const batches: string[] = [];
  let start = 0;
  scanSqlTokens(sql, "sqlserver", 0, (token) => {
    if (token.start < start || !/^GO$/i.test(token.text)) return;
    const lineStart = sql.lastIndexOf("\n", token.start) + 1;
    if (sql.slice(lineStart, token.start).trim()) return;
    GO_COMMAND.lastIndex = token.start;
    const command = GO_COMMAND.exec(sql);
    if (!command) return;
    const repeat = Number(command[1] ?? 1);
    if (repeat < 1 || repeat > MAX_GO_REPEAT) return;
    const batch = sql.slice(start, token.start).trim();
    if (batch) for (let n = 0; n < repeat; n++) batches.push(batch);
    start = GO_COMMAND.lastIndex;
  });
  const last = sql.slice(start).trim();
  if (last) batches.push(last);
  return batches;
}

/**
 * 将多条 SQL 语句拆分为单条（按分号分隔，考虑引号、各方言行注释、块注释内的分号）
 *
 * SQL Server 按 `GO` 分批，不按分号拆分。PostgreSQL 的美元引号（`$$`、`$tag$`）内容保持完整，块注释可以嵌套；
 * 函数与过程的 `BEGIN ATOMIC … END` 定义体也保持完整，用未加引号的 `CASE` 和 `END` 配对找到结尾，与 psql 相同。
 * SQLite 的触发器定义按 sqlite3 命令行的规则整条保留：只有 `; END ;` 才结束定义，
 * `CASE … END;` 的 END 前面不是分号，不会误判。
 * 按分号拆分的方言不返回只有注释的片段：服务器无事可做，多数引擎还会报错。未闭合的块注释除外，留给服务器报错。
 * MySQL 还支持客户端命令 `DELIMITER`，含 `BEGIN ... END` 的触发器、事件和例程依靠它保持完整。
 * 规则与后端 `sql_script.rs` 一致，修改时需同步；后端还支持 ClickHouse `INSERT ... FORMAT` 数据体。
 */
export function splitSqlStatements(
  sql: string,
  dialect: DatabaseType = "mysql"
): string[] {
  const trimmed = sql.trim();
  if (!trimmed) return [];
  if (dialect === "sqlserver") return splitSqlServerBatches(trimmed);
  const result: string[] = [];
  let current = "";
  let i = 0;
  /** 当前所在引号；空字符串表示不在引号内 */
  let quote = "";
  let backslashEscapes = false;
  /** 刚结束、与当前位置之间只有空白或注释的引号 */
  let closedQuote = "";
  let inLineComment = false;
  /** 块注释的嵌套层数；只有 PostgreSQL 会超过 1 */
  let commentDepth = 0;
  let escaped = false;
  let delimiter = ";";
  /** 当前语句是否已出现注释以外的内容 */
  let hasCode = false;
  /** 当前语句是否含 MySQL 条件注释 */
  let hasConditionalComment = false;
  /** SQLite 触发器体内最近一个分号之后的位置；-1 表示不在触发器定义中 */
  let triggerSegment = -1;
  let routine: RoutineState = "start";

  while (i < trimmed.length) {
    const c = trimmed[i];
    if (inLineComment) {
      current += c;
      if (c === "\n") inLineComment = false;
      i++;
      continue;
    }
    if (commentDepth) {
      if (c === "*" && trimmed[i + 1] === "/") {
        current += "*/";
        commentDepth--;
        i += 2;
      } else if (
        dialect === "postgres" &&
        c === "/" &&
        trimmed[i + 1] === "*"
      ) {
        current += "/*";
        commentDepth++;
        i += 2;
      } else {
        current += c;
        i++;
      }
      continue;
    }
    if (escaped) {
      current += c;
      escaped = false;
      i++;
      continue;
    }
    if (c === "\\" && quote && backslashEscapes) {
      escaped = true;
      current += c;
      i++;
      continue;
    }
    if (!quote) {
      if (trimmed.startsWith(delimiter, i)) {
        if (
          dialect === "sqlite" &&
          (triggerSegment < 0
            ? SQLITE_TRIGGER_DEFINITION.test(current)
            : !SQLITE_TRIGGER_END.test(current.slice(triggerSegment)))
        ) {
          current += delimiter;
          triggerSegment = current.length;
          i += delimiter.length;
          closedQuote = "";
          continue;
        }
        if (typeof routine === "number") {
          current += delimiter;
          i += delimiter.length;
          closedQuote = "";
          continue;
        }
        triggerSegment = -1;
        routine = "start";
        if (hasCode || hasConditionalComment) result.push(current.trim());
        current = "";
        hasCode = false;
        hasConditionalComment = false;
        closedQuote = "";
        i += delimiter.length;
        continue;
      }
      if (startsSqlLineComment(trimmed, i, dialect)) {
        current += c;
        inLineComment = true;
        i++;
        continue;
      }
      if (c === "/" && trimmed[i + 1] === "*") {
        if (
          dialect === "mysql" &&
          matchAt(MYSQL_CONDITIONAL_COMMENT, trimmed, i)
        )
          hasConditionalComment = true;
        current += "/*";
        commentDepth = 1;
        i += 2;
        continue;
      }
      if (dialect === "mysql" && !hasCode) {
        DELIMITER_COMMAND.lastIndex = i;
        const command = DELIMITER_COMMAND.exec(trimmed);
        if (command) {
          // 与 mysql 客户端一致：取第一个词，可带引号。命令之前的注释留给下一条语句。
          const next = command[1]
            .trim()
            .split(/\s+/)[0]
            .replace(/^['"]+|['"]+$/g, "");
          if (next) {
            delimiter = next;
          } else {
            // 缺少分隔符时保留原文，由服务器报错。
            current += command[0];
            hasCode = true;
          }
          i += command[0].length;
          continue;
        }
      }
      if (c.trim()) hasCode = true;
      if (dialect === "postgres") {
        let text = matchAt(POSTGRES_WORD, trimmed, i);
        // `t.end` 是列名。
        if (text && trimmed[i - 1] !== ".")
          routine = nextRoutineState(routine, text);
        const tag = text ? "" : matchAt(POSTGRES_DOLLAR_TAG, trimmed, i);
        if (tag) {
          const end = trimmed.indexOf(tag, i + tag.length);
          text = trimmed.slice(i, end < 0 ? undefined : end + tag.length);
        }
        if (text) {
          current += text;
          closedQuote = "";
          i += text.length;
          continue;
        }
      }
      if (c === "'" || c === '"' || c === "`") {
        quote = c;
        // 双写引号与 PostgreSQL 换行续写都属于同一个字符串，沿用开头的规则。
        if (c !== closedQuote)
          backslashEscapes = quoteUsesBackslashEscapes(trimmed, i, dialect);
      }
      if (c.trim()) closedQuote = "";
    } else if (c === quote) {
      closedQuote = quote;
      quote = "";
    }
    current += c;
    i++;
  }
  if (hasCode || hasConditionalComment || commentDepth)
    result.push(current.trim());
  return result;
}

/** 超过该条数时，SQL 编辑器结果区使用摘要 + 可折叠列表，避免海量 DOM */
export const BULK_EXECUTED_SQL_UI_THRESHOLD = 20;

/** 批量模式下折叠面板内最多渲染的条数（其余提示用户在编辑器中查看） */
export const BULK_EXECUTED_SQL_PREVIEW_CAP = 200;

export interface ExecutedSqlPreview {
  total: number;
  visibleSlice: string[];
  hiddenCount: number;
  isBulk: boolean;
}

/**
 * 计算已执行 SQL 列表的展示摘要（批量执行时仅切片 + 计数）
 */
export function getExecutedSqlPreview(
  list: string[],
  threshold: number,
  previewCap: number
): ExecutedSqlPreview {
  const total = list.length;
  if (total === 0) {
    return { total: 0, visibleSlice: [], hiddenCount: 0, isBulk: false };
  }
  const isBulk = total > threshold;
  if (!isBulk) {
    return { total, visibleSlice: list.slice(), hiddenCount: 0, isBulk: false };
  }
  const cap = Math.max(0, Math.floor(previewCap));
  const visibleSlice = list.slice(0, cap);
  const hiddenCount = total - visibleSlice.length;
  return { total, visibleSlice, hiddenCount, isBulk: true };
}

/** 转义 SQL 字符串中的单引号和反斜杠，确保 MySQL 默认字符串模式下字面量可保真 */
export function escapeSqlString(value: string): string {
  return value.replace(/\\/g, "\\\\").replace(/'/g, "''");
}

/** 按方言转义字符串字面量内容（不含外层引号） */
export function escapeSqlStringForDialect(
  value: string,
  dialect: DatabaseType = "mysql"
): string {
  if (
    dialect === "postgres" ||
    dialect === "sqlite" ||
    dialect === "sqlserver"
  ) {
    return value.replace(/'/g, "''");
  }
  return escapeSqlString(value);
}

/** 转义 MySQL 标识符（数据库名、表名、列名）中的反引号并包裹 */
export function escapeIdentifier(name: string): string {
  return `\`${name.replace(/`/g, "``")}\``;
}

/** 按方言转义并包裹标识符 */
export function escapeIdentifierForDialect(
  name: string,
  dialect: DatabaseType = "mysql"
): string {
  return quoteIdentifier(name, dialect);
}

/**
 * 按方言生成字符串字面量。SQL Server 的普通字面量按库的代码页转换，中文等字符会变成 `?`，因此加 N 前缀；
 * 纯 ASCII 文本不加，否则 varchar 列会被隐式转换为 nvarchar 而用不上索引。
 */
export function stringLiteralForDialect(
  value: string,
  dialect: DatabaseType = "mysql"
): string {
  const literal = `'${escapeSqlStringForDialect(value, dialect)}'`;
  return dialect === "sqlserver" && /[^\x00-\x7f]/.test(value)
    ? `N${literal}`
    : literal;
}

/**
 * SQL Server 把文本转换为 `datetime`、`smalldatetime` 时，`2024-03-04` 的月日顺序取决于登录的语言，
 * 因此把年份在前的日期改写成不受语言影响的 `YYYYMMDD`，时间部分不变，与后端提交编辑时的写法一致。
 * 其他类型没有这种歧义，文本列中形似日期的内容也不能改动，均原样返回。
 */
export function sqlServerDatetimeText(
  text: string,
  dialect: DatabaseType,
  columnType = ""
): string {
  if (
    dialect !== "sqlserver" ||
    !/^(?:small)?datetime$/i.test(columnType.trim())
  ) {
    return text;
  }
  return text
    .trim()
    .replace(
      /^(\d{4})([-/.])(\d{1,2})\2(\d{1,2})(?= |$)/,
      (_, year: string, _separator, month: string, day: string) =>
        `${year}${month.padStart(2, "0")}${day.padStart(2, "0")}`
    );
}

/**
 * 将值格式化为 SQL 中的字面量；`columnType` 用于区分 ClickHouse 的 Map 与 Tuple、浮点数 nan 与文本 'nan'，
 * 以及 SQL Server 中月日顺序有歧义的日期等。
 */
export function formatSqlValue(
  value: unknown,
  dialect: DatabaseType = "mysql",
  columnType?: string
): string {
  if (value === null || value === undefined) return "NULL";
  if (typeof value === "number") return String(value);
  if (typeof value === "boolean") {
    if (dialect === "postgres" || dialect === "sqlite") {
      return value ? "true" : "false";
    }
    return value ? "1" : "0";
  }
  if (dialect === "clickhouse") {
    if (typeof value === "object") {
      return formatClickHouseComposite(value, columnType, (item, type) =>
        formatSqlValue(item, dialect, type)
      );
    }
    if (isClickHouseNonFinite(value, columnType)) return String(value);
  }
  return stringLiteralForDialect(
    sqlServerDatetimeText(cellText(value), dialect, columnType),
    dialect
  );
}

/** MySQL 中部分文本值不能加引号的列。 */
export interface MysqlLiteralColumns {
  /** 二进制主键列，后端把其中不可读的内容写成 `0x…`，须作为十六进制字面量。 */
  binaryKeys: ReadonlySet<string>;
  /** BIT 列，加引号的数字会按字符编码写入。 */
  isBit: (column: string) => boolean;
}

/** 找出生成 SQL 时需要特殊处理的 MySQL 列；其他数据库返回 `undefined`。 */
export function mysqlBinaryKeyColumns(
  primaryKeyColumns: readonly string[],
  columnType: (column: string) => string | undefined,
  dialect: DatabaseType
): MysqlLiteralColumns | undefined {
  if (dialect !== "mysql") return undefined;
  const typeMatches = (column: string, pattern: RegExp) =>
    pattern.test(columnType(column)?.trim() ?? "");
  return {
    binaryKeys: new Set(
      primaryKeyColumns.filter((column) =>
        typeMatches(column, /^(?:(?:var)?binary|(?:tiny|medium|long)?blob)\b/i)
      )
    ),
    isBit: (column) => typeMatches(column, /^bit\b/i),
  };
}

/** 格式化某一列的值；`literals` 指出的十六进制和位值原样输出。 */
function formatColumnValue(
  column: string,
  value: unknown,
  dialect: DatabaseType,
  literals?: MysqlLiteralColumns,
  columnType?: string
): string {
  if (typeof value === "string" && literals) {
    if (
      literals.binaryKeys.has(column) &&
      /^0x(?:[0-9a-f]{2})+$/i.test(value)
    ) {
      return value;
    }
    if (/^(?:\d+|b'[01]+')$/i.test(value.trim()) && literals.isBit(column)) {
      return value.trim();
    }
  }
  return formatSqlValue(value, dialect, columnType);
}

/** 单精度浮点列的类型名。SQLite 的 REAL 与 SQL Server 的 float 是双精度，不在其中。 */
const SINGLE_PRECISION_TYPES: Partial<Record<DatabaseType, RegExp>> = {
  mysql: /^float\b/i,
  postgres: /^(?:real|float4)$/i,
  sqlserver: /^real$/i,
};

/**
 * 单精度主键的显示值对应的实际存储值，其他值原样返回。
 *
 * 数据库按双精度比较：显示为 0.1 的单精度值实际是 0.10000000149011612，与字面量 0.1 不相等。
 * 换算规则与后端 `float_key_param` 一致。
 */
function storedKeyValue(
  value: unknown,
  dialect: DatabaseType,
  columnType = ""
): unknown {
  if (!SINGLE_PRECISION_TYPES[dialect]?.test(columnType.trim())) return value;
  // MySQL 的 ZEROFILL 等显示为文本。
  const shown =
    typeof value === "string" && value.trim() ? Number(value) : value;
  if (typeof shown !== "number") return value;
  const stored = Math.fround(shown);
  return Number.isFinite(stored) && stored !== shown ? stored : value;
}

/** 按表列顺序保留勾选列，忽略不在表结构中的名字。 */
export function orderedSelectedColumns(
  allColumns: readonly string[],
  selectedColumns: ReadonlySet<string>
): string[] {
  return allColumns.filter((column) => selectedColumns.has(column));
}

/** 所选列中，任意行缺少该字段（属性缺失或值为 undefined）的列名，按 columns 顺序。null 视为已加载。 */
export function columnsMissingInsertValues(
  columns: readonly string[],
  rows: readonly Record<string, unknown>[]
): string[] {
  return columns.filter((column) =>
    rows.some((row) => !(column in row) || row[column] === undefined)
  );
}

/**
 * 生成 INSERT 语句
 * @param tableName 表名
 * @param allColumns 所有列名
 * @param rows 行数据 (object 格式)
 * @param excludeColumns 需要排除的列 (主键列)
 * @param dialect 数据库方言，决定标识符引用与字面量格式
 * @param exportOptions SQL 文件可指定 schema 并保留标识列值
 * @param literals 见 {@link mysqlBinaryKeyColumns}
 * @param columnType 查询列类型，见 {@link formatSqlValue}
 */
export function generateInsertStatements(
  tableName: string,
  allColumns: string[],
  rows: Record<string, unknown>[],
  excludeColumns: string[] = [],
  dialect: DatabaseType = "mysql",
  exportOptions?: { schema?: string; preserveIdentity?: boolean },
  literals?: MysqlLiteralColumns,
  columnType?: (column: string) => string | undefined
): string {
  const cols = allColumns.filter((c) => !excludeColumns.includes(c));
  if (cols.length === 0 || rows.length === 0) return "";

  const colsPart = cols
    .map((c) => escapeIdentifierForDialect(c, dialect))
    .join(", ");
  const tableIdentifier = escapeIdentifierForDialect(tableName, dialect);
  const tableRef = exportOptions?.schema
    ? `${escapeIdentifierForDialect(exportOptions.schema, dialect)}.${tableIdentifier}`
    : tableIdentifier;
  const override =
    exportOptions?.preserveIdentity && dialect === "postgres"
      ? " OVERRIDING SYSTEM VALUE"
      : "";

  const statements = rows.map((row) => {
    const values = cols.map((col) =>
      formatColumnValue(col, row[col], dialect, literals, columnType?.(col))
    );
    return `INSERT INTO ${tableRef} (${colsPart})${override} VALUES (${values.join(", ")});`;
  });

  if (exportOptions?.preserveIdentity && dialect === "sqlserver") {
    return [
      `SET IDENTITY_INSERT ${tableRef} ON;`,
      ...statements,
      `SET IDENTITY_INSERT ${tableRef} OFF;`,
    ].join("\n");
  }
  return statements.join("\n");
}

/**
 * 将多行数据按指定列导出为 JSON 数组字符串（每行一个对象，键顺序与 columnKeys 一致）
 */
export function rowsToJsonArrayString(
  rows: Record<string, unknown>[],
  columnKeys: string[]
): string {
  if (columnKeys.length === 0) return "[]";
  const arr = rows.map((row) => {
    const obj: Record<string, unknown> = {};
    for (const k of columnKeys) {
      obj[k] = row[k];
    }
    return obj;
  });
  return JSON.stringify(arr, jsonSerializeReplacer, 2);
}

/** 生成主键的稳定字符串 key，用于按行分组 */
function primaryKeysToRowKey(primaryKeys: Record<string, unknown>): string {
  return Object.entries(primaryKeys)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([k, v]) => `${k}=${JSON.stringify(v)}`)
    .join("|");
}

/**
 * 根据待提交修改生成 UPDATE 语句（每行一条 SQL，多列合并到 SET 子句）
 * @param database 数据库名
 * @param table 表名
 * @param changes 待提交修改列表，每项包含 primaryKeys、colName、newValue
 * @param dialect 数据库方言，决定标识符引用与字面量格式
 * @param literals 见 {@link mysqlBinaryKeyColumns}
 * @param columnType 查询列类型，见 {@link formatSqlValue}
 */
export function generateUpdateStatements(
  database: string,
  table: string,
  changes: Array<{
    primaryKeys: Record<string, unknown>;
    colName: string;
    newValue: unknown;
  }>,
  dialect: DatabaseType = "mysql",
  literals?: MysqlLiteralColumns,
  columnType?: (column: string) => string | undefined
): string {
  const tableRef = `${escapeIdentifierForDialect(database, dialect)}.${escapeIdentifierForDialect(table, dialect)}`;
  const byRow = new Map<
    string,
    Array<{ colName: string; newValue: unknown }>
  >();
  for (const change of changes) {
    if (Object.keys(change.primaryKeys).length === 0) continue;
    const key = primaryKeysToRowKey(change.primaryKeys);
    const list = byRow.get(key) ?? [];
    list.push({ colName: change.colName, newValue: change.newValue });
    byRow.set(key, list);
  }
  const primaryKeysByKey = new Map<string, Record<string, unknown>>();
  for (const change of changes) {
    if (Object.keys(change.primaryKeys).length === 0) continue;
    const key = primaryKeysToRowKey(change.primaryKeys);
    if (!primaryKeysByKey.has(key))
      primaryKeysByKey.set(key, change.primaryKeys);
  }
  return Array.from(byRow.entries())
    .map(([rowKey, cols]) => {
      const primaryKeys = primaryKeysByKey.get(rowKey)!;
      const whereClause = Object.entries(primaryKeys)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([k, v]) => {
          const type = columnType?.(k);
          const stored = storedKeyValue(v, dialect, type);
          return `${escapeIdentifierForDialect(k, dialect)} = ${formatColumnValue(k, stored, dialect, literals, type)}`;
        })
        .join(" AND ");
      const setClause = cols
        .map(
          (c) =>
            `${escapeIdentifierForDialect(c.colName, dialect)} = ${formatColumnValue(c.colName, c.newValue, dialect, literals, columnType?.(c.colName))}`
        )
        .join(", ");
      return `UPDATE ${tableRef} SET ${setClause} WHERE ${whereClause};`;
    })
    .join("\n");
}
