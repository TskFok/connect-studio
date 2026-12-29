import type { SqlDialect } from "./sqlCompletion";
import type { SqlToken } from "./sqlCompletionTypes";

const KEYWORDS = new Set(
  "SELECT FROM WHERE JOIN INNER LEFT RIGHT FULL CROSS OUTER ON USING AS GROUP BY HAVING ORDER LIMIT OFFSET FETCH UNION ALL DISTINCT INTERSECT EXCEPT UPDATE SET INSERT INTO VALUES DELETE WITH RECURSIVE AND OR NOT IS NULL TRUE FALSE IN LIKE ILIKE BETWEEN EXISTS CASE WHEN THEN ELSE END ASC DESC RETURNING OUTPUT TOP NATURAL LATERAL FINAL SAMPLE PREWHERE QUALIFY WINDOW OVER PARTITION MERGE ONLY TABLESAMPLE PIVOT UNPIVOT APPLY".split(
    " "
  )
);
const identifierStart = /[\p{L}\p{Nl}_]/u;
const identifierPart = /[\p{L}\p{Nl}\p{N}\p{M}_$]/u;

/**
 * `index` 处是否开始 `--` 或 `#` 行注释。切分与高危检查共用此规则，
 * 与后端 `SqlImportDialect::starts_line_comment` 一致，修改时需同步。
 * ClickHouse 的 `//` 不在此列：切分器不识别。
 */
export function startsSqlLineComment(
  sql: string,
  index: number,
  dialect: SqlDialect
): boolean {
  if (sql.startsWith("--", index)) {
    if (dialect !== "mysql" || index + 2 >= sql.length) return true;
    // MySQL 只认 ASCII 空白与控制字符。
    const next = sql.charCodeAt(index + 2);
    return next <= 0x20 || next === 0x7f;
  }
  if (sql[index] !== "#") return false;
  return (
    dialect === "mysql" ||
    (dialect === "clickhouse" && /[ !]/.test(sql[index + 1] ?? ""))
  );
}

/**
 * `index` 处的引号所包内容里，反斜杠是否为转义符。切分与高危检查共用此规则，
 * 与后端 `SqlImportDialect::backslash_escapes` 一致，修改时需同步。
 */
export function quoteUsesBackslashEscapes(
  sql: string,
  index: number,
  dialect: SqlDialect
): boolean {
  if (dialect === "mysql") return sql[index] !== "`";
  if (dialect === "clickhouse") return true;
  // PostgreSQL 只有 E'...'；`date'...'` 里的 e 属于前一个单词。
  return (
    dialect === "postgres" &&
    sql[index] === "'" &&
    /(?:^|[^\w$\u0080-\uffff])[eE]$/.test(
      sql.slice(Math.max(0, index - 2), index)
    )
  );
}

/** Raw text and offsets deliberately retain UTF-16 coordinates used by Monaco. */
export function tokenizeSql(sql: string, dialect: SqlDialect): SqlToken[] {
  const tokens: SqlToken[] = [];
  scanSqlTokens(sql, dialect, 0, (token) => {
    tokens.push(token);
  });
  return tokens;
}

/** Scan from a known ordinary lexical checkpoint, retaining full line context.
 * Returning false stops at the emitted token; strings/comments are consumed whole.
 */
export function scanSqlTokens(
  sql: string,
  dialect: SqlDialect,
  startOffset: number,
  onToken: (token: SqlToken) => boolean | void
): void {
  // 只有 PostgreSQL 和 SQL Server 的行注释会在单独的回车处结束。
  const carriageReturnEndsComment =
    dialect === "postgres" || dialect === "sqlserver";
  let i = startOffset;
  const push = (start: number, kind: SqlToken["kind"], quoted = false) =>
    onToken({ kind, text: sql.slice(start, i), start, end: i, quoted });
  while (i < sql.length) {
    if (/\s/.test(sql[i])) {
      i++;
      continue;
    }
    const start = i;
    const ch = sql[i];
    if (
      startsSqlLineComment(sql, i, dialect) ||
      (dialect === "clickhouse" && sql.startsWith("//", i))
    ) {
      while (
        i < sql.length &&
        sql[i] !== "\n" &&
        !(carriageReturnEndsComment && sql[i] === "\r")
      )
        i++;
      if (push(start, "comment") === false) return;
      continue;
    }
    if (sql.startsWith("/*", i)) {
      i += 2;
      let depth = 1;
      while (i < sql.length && depth) {
        if (sql.startsWith("*/", i)) {
          depth--;
          i += 2;
        } else if (
          (dialect === "postgres" ||
            dialect === "sqlserver" ||
            dialect === "clickhouse") &&
          sql.startsWith("/*", i)
        ) {
          depth++;
          i += 2;
        } else i++;
      }
      if (push(start, "comment") === false) return;
      continue;
    }
    const dollar =
      dialect === "postgres" && ch === "$"
        ? sql.slice(i).match(/^\$(?:[A-Za-z_][A-Za-z0-9_]*)?\$/)?.[0]
        : undefined;
    if (dollar) {
      const end = sql.indexOf(dollar, i + dollar.length);
      i = end < 0 ? sql.length : end + dollar.length;
      if (push(start, "string", true) === false) return;
      continue;
    }
    const bracket =
      ch === "[" && (dialect === "sqlserver" || dialect === "sqlite");
    const backtick =
      ch === "`" &&
      (dialect === "mysql" || dialect === "sqlite" || dialect === "clickhouse");
    if (ch === "'" || ch === '"' || bracket || backtick) {
      const closing = bracket ? "]" : ch;
      const string = ch === "'" || (ch === '"' && dialect === "mysql");
      const escapes = quoteUsesBackslashEscapes(sql, start, dialect);
      i++;
      while (i < sql.length) {
        if (sql[i] === closing) {
          i++;
          if (sql[i] === closing) {
            i++;
            continue;
          }
          break;
        }
        if (sql[i] === "\\" && escapes) i += Math.min(2, sql.length - i);
        else i++;
      }
      if (push(start, string ? "string" : "identifier", true) === false) return;
      continue;
    }
    if (/\d/.test(ch)) {
      i++;
      while (i < sql.length && /[\d.]/.test(sql[i])) i++;
      if (/[eE]/.test(sql[i] ?? "") && /^[eE][+-]?\d/.test(sql.slice(i))) {
        i++;
        if (/[+-]/.test(sql[i])) i++;
        while (/\d/.test(sql[i] ?? "")) i++;
      }
      if (push(start, "number") === false) return;
      continue;
    }
    const cp = String.fromCodePoint(sql.codePointAt(i)!);
    if (identifierStart.test(cp)) {
      i += cp.length;
      while (i < sql.length) {
        const next = String.fromCodePoint(sql.codePointAt(i)!);
        if (!identifierPart.test(next)) break;
        i += next.length;
      }
      const word = sql.slice(start, i).toUpperCase();
      // Only standalone batch separators are structural; GO in identifiers is not.
      const go =
        dialect === "sqlserver" &&
        word === "GO" &&
        /^[\t ]*$/.test(
          sql.slice(sql.lastIndexOf("\n", start - 1) + 1, start)
        ) &&
        /^[\t ]*(?:\r?\n|$)/.test(sql.slice(i));
      if (
        push(
          start,
          go ? "punctuation" : KEYWORDS.has(word) ? "keyword" : "identifier"
        ) === false
      )
        return;
      continue;
    }
    i++;
    if ("(),.;".includes(ch)) {
      if (push(start, "punctuation") === false) return;
    } else {
      if (
        ["<=", ">=", "<>", "!=", "||", "::", ":="].includes(
          sql.slice(start, i + 1)
        )
      )
        i++;
      if (push(start, "operator") === false) return;
    }
  }
}

export function findSqlStatement(
  tokens: SqlToken[],
  offset: number,
  textLength: number
): { start: number; end: number } {
  let start = 0;
  for (const token of tokens) {
    if (
      token.kind !== "punctuation" ||
      (token.text !== ";" && token.text.toUpperCase() !== "GO")
    )
      continue;
    if (token.end <= offset) start = token.end;
    else return { start, end: token.start };
  }
  return { start, end: textLength };
}

export function isClosedSqlIdentifier(token: SqlToken): boolean {
  if (!token.quoted) return true;
  const closing = token.text[0] === "[" ? "]" : token.text[0];
  let i = 1;
  while (i < token.text.length) {
    if (token.text[i] === closing) {
      if (token.text[i + 1] === closing) {
        i += 2;
        continue;
      }
      return i === token.text.length - 1;
    }
    i++;
  }
  return false;
}

/** Decode SQL spelling without catalog binding or PostgreSQL case folding. */
export function decodeSqlIdentifier(text: string, quoted: boolean): string {
  if (!quoted) return text;
  const closing = text[0] === "[" ? "]" : text[0];
  let value = text.slice(1);
  if (
    isClosedSqlIdentifier({
      text,
      quoted,
      kind: "identifier",
      start: 0,
      end: text.length,
    })
  )
    value = value.slice(0, -1);
  return value.split(closing + closing).join(closing);
}
