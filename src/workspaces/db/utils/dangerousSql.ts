import type { SqlDialect } from "./sqlCompletion";
import { scanSqlTokens } from "./sqlCompletionTokenizer";
import type { SqlToken } from "./sqlCompletionTypes";
import { splitSqlStatements } from "./sqlUtils";

/** MySQL `/*!50003 ` 与 MariaDB `/*M!100100 ` 条件注释的开头标记。 */
const CONDITIONAL_COMMENT_MARKER = /\/\*M?!\d*/g;
const DANGEROUS_PREFIX = /^(?:TRUNCATE|DROP DATABASE|DROP SCHEMA)/i;
const MYSQL_STORED_PROGRAM =
  /^CREATE (?:.* )?(?:TRIGGER|EVENT|PROCEDURE|FUNCTION)(?: |$)/;
const SQLSERVER_ROUTINE =
  /^(?:CREATE(?: OR ALTER)?|ALTER) (?:PROCEDURE|PROC|FUNCTION|TRIGGER)(?: |$)/;

/**
 * 列出执行前需要额外确认的高危语句，返回去掉注释的原文，供确认框展示。
 * 规则与后端 `sql_import/statements.rs` 的 `find_dangerous_statements` 一致，修改时需同步。
 */
export function listDangerousSqlStatements(
  statements: string[],
  dialect: SqlDialect
): string[] {
  return statements.flatMap((statement) => {
    if (dialect !== "mysql")
      return findDangerous(statement, dialect, statement);
    // 自定义 DELIMITER 下一条语句可含多个分号，服务器会依次执行，需逐段检查。
    const parts = splitSqlStatements(statement, dialect);
    // 定义体此时不执行，这里只按原文开头匹配，不因注释或空白增加提示。
    if (
      parts.length > 1 &&
      MYSQL_STORED_PROGRAM.test(
        leadingWords(runConditionalComments(statement), dialect, 8)
      )
    )
      return parts.filter((part) => DANGEROUS_PREFIX.test(part));
    return parts.flatMap((part) => {
      const found = findDangerous(part, dialect, runConditionalComments(part));
      // 服务器版本低于条件注释的要求时会跳过其内容，因此也按普通注释检查一次。
      return found.length ? found : findDangerous(part, dialect, part);
    });
  });
}

/** 把条件注释的内容当作代码：开头标记换成等长空格，偏移不变。 */
function runConditionalComments(sql: string): string {
  return sql.replace(CONDITIONAL_COMMENT_MARKER, (marker) =>
    " ".repeat(marker.length)
  );
}

/** 依次回调未加引号的单词；`@name` 作为一个单词。 */
function scanWords(
  code: string,
  dialect: SqlDialect,
  onWord: (word: string, start: number) => boolean | void
): void {
  scanSqlTokens(code, dialect, 0, (token) => {
    if (token.quoted || !["keyword", "identifier"].includes(token.kind)) return;
    const variable = code[token.start - 1] === "@" ? "@" : "";
    return onWord(variable + token.text.toUpperCase(), token.start);
  });
}

function leadingWords(
  code: string,
  dialect: SqlDialect,
  limit: number
): string {
  const words: string[] = [];
  scanWords(code, dialect, (word) => {
    words.push(word);
    return words.length < limit;
  });
  return words.join(" ");
}

/** `code` 用于判断，与 `sql` 等长；展示内容取自 `sql`。 */
function findDangerous(
  sql: string,
  dialect: SqlDialect,
  code: string
): string[] {
  // SQL Server 批次内的语句可以不用分号隔开。相关关键字都是保留字，不会是未加引号的标识符，因此检查整个批次。
  const wholeBatch = dialect === "sqlserver";
  if (wholeBatch && SQLSERVER_ROUTINE.test(leadingWords(code, dialect, 4)))
    return [];
  const starts: number[] = [];
  let previous: { word: string; start: number } | null = null;
  scanWords(code, dialect, (word, start) => {
    if (!previous && word === "TRUNCATE") starts.push(start);
    else if (
      (previous?.word === "DROP" && /^(?:DATABASE|SCHEMA)$/.test(word)) ||
      (previous?.word === "TRUNCATE" &&
        word === "TABLE" &&
        starts.at(-1) !== previous.start)
    )
      starts.push(previous.start);
    const isSecond = previous !== null;
    previous = { word, start };
    return wholeBatch || !isSecond;
  });
  return starts.map((start, i) =>
    firstStatementWithoutComments(sql, dialect, code, start, starts[i + 1])
  );
}

/** 截取到第一个分号为止，注释换成空格。 */
function firstStatementWithoutComments(
  sql: string,
  dialect: SqlDialect,
  code: string,
  start: number,
  end = sql.length
): string {
  // 条件注释的开头标记已换成空格，剩下的 `*/` 会被当成两个运算符。
  const isConditionalCommentEnd = (token: SqlToken) =>
    code !== sql &&
    token.kind === "operator" &&
    (code.startsWith("*/", token.start) ||
      code.startsWith("*/", token.start - 1));
  let out = "";
  let copied = start;
  scanSqlTokens(code.slice(0, end), dialect, start, (token: SqlToken) => {
    if (token.text === ";") return false;
    out += code.slice(copied, token.start);
    out +=
      token.kind === "comment" || isConditionalCommentEnd(token)
        ? " "
        : sql.slice(token.start, token.end);
    copied = token.end;
  });
  return out.trimEnd();
}
