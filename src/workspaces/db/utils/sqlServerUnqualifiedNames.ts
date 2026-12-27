import {
  decodeSqlIdentifier,
  isClosedSqlIdentifier,
  tokenizeSql,
} from "./sqlCompletionTokenizer";
import type { SqlToken } from "./sqlCompletionTypes";

const MODULES = ["PROCEDURE", "PROC", "FUNCTION", "TRIGGER", "VIEW"];
const DDL_OBJECTS = [...MODULES, "TABLE", "SYNONYM", "SEQUENCE", "TYPE"];
/** 结束 `FROM a, b` 或 `DROP TABLE a, b` 列表的单词。 */
const LIST_END = new Set([
  ..."SELECT WHERE GROUP HAVING ORDER UNION INTERSECT EXCEPT OPTION FOR SET VALUES".split(
    " "
  ),
  ..."INSERT UPDATE DELETE MERGE EXEC EXECUTE CREATE ALTER DROP TRUNCATE DECLARE".split(
    " "
  ),
  ..."ELSE BEGIN END WHILE RETURN PRINT".split(" "),
]);

const word = (token?: SqlToken): string =>
  token &&
  !token.quoted &&
  (token.kind === "keyword" || token.kind === "identifier")
    ? token.text.toUpperCase()
    : "";
const isIdentifier = (token?: SqlToken): token is SqlToken =>
  token?.kind === "identifier" && isClosedSqlIdentifier(token);
const nameOf = (token: SqlToken) =>
  decodeSqlIdentifier(token.text, token.quoted);

/**
 * 列出 SQL Server 批次中没有写 schema 的对象名，按出现顺序去重。
 *
 * SQL Server 不能按会话切换 schema，这些名称总是按账号的默认 schema 解析。
 * 不列出临时表、变量、CTE、别名、`sp_`/`xp_` 系统过程，也不列出 FROM 中的函数调用（多为内置函数）；
 * 存储过程、视图等定义体内的名称按该对象自己的 schema 解析，只检查对象名本身。
 */
export function listUnqualifiedSqlServerNames(batches: string[]): string[] {
  const names = new Map<string, string>();
  for (const batch of new Set(batches))
    for (const name of scanBatch(batch))
      if (!names.has(name.toLowerCase())) names.set(name.toLowerCase(), name);
  return [...names.values()];
}

function scanBatch(sql: string): string[] {
  const tokens = tokenizeSql(sql, "sqlserver").filter(
    (token) => token.kind !== "comment"
  );
  const at = (i: number) => word(tokens[i]);
  const text = (i: number) => tokens[i]?.text;
  const closing = (open: number) => {
    let depth = 0;
    for (let i = open; i < tokens.length; i++) {
      if (text(i) === "(") depth++;
      else if (text(i) === ")" && --depth === 0) return i;
    }
    return tokens.length;
  };
  const skipTop = (i: number) => {
    if (at(i) !== "TOP") return i;
    const next = text(i + 1) === "(" ? closing(i + 1) + 1 : i + 2;
    return at(next) === "PERCENT" ? next + 1 : next;
  };
  const skipIfExists = (i: number) =>
    at(i) === "IF" && at(i + 1) === "EXISTS" ? i + 2 : i;

  const found: string[] = [];
  /** UPDATE、DELETE 的目标；与 FROM 中的表或别名同名时指向后者。 */
  const targets: string[] = [];
  const exposed = new Set<string>();
  let ctes = new Set<string>();

  /** 读取一个对象名，返回其后的位置；`i` 处不是对象名时返回 `i`。 */
  const readName = (
    i: number,
    report: (name: string) => void = (name) => found.push(name)
  ) => {
    if (!isIdentifier(tokens[i])) return i;
    let last = i;
    let end = i + 1;
    while (text(end) === ".") {
      // `db..table` 省略 schema，是明确要用默认 schema。
      if (isIdentifier(tokens[end + 1])) last = ++end;
      end++;
    }
    const name = nameOf(tokens[last]);
    if (end === i + 1 && !ctes.has(name.toLowerCase())) report(name);
    return end;
  };
  /** 读取 FROM、JOIN、USING 后的表及其别名。 */
  const readSource = (i: number) => {
    const isCall = (end: number) =>
      text(end) === "(" && at(end + 1) !== "NOLOCK";
    let name: string | undefined;
    const end = readName(i, (value) => (name = value));
    if (end === i) return;
    // `RESTORE … FROM DISK = '…'` 等不是表。
    if (name !== undefined && !isCall(end) && text(end) !== "=")
      found.push(name);
    const alias = at(end) === "AS" ? end + 1 : end;
    const shown = isIdentifier(tokens[alias]) ? alias : end - 1;
    if (isIdentifier(tokens[shown]))
      exposed.add(nameOf(tokens[shown]).toLowerCase());
  };

  /** 每层括号是否处于逗号分隔的列表中，以及括号前的单词。 */
  const levels: { list?: "source" | "name"; opener: string }[] = [
    { opener: "" },
  ];
  for (let i = 0; i < tokens.length; i++) {
    const level = levels[levels.length - 1];
    if (text(i) === "(") {
      levels.push({ opener: at(i - 1) });
      continue;
    }
    if (text(i) === ")") {
      if (levels.length > 1) levels.pop();
      continue;
    }
    if (text(i) === ";") {
      level.list = undefined;
      if (levels.length === 1) ctes = new Set();
      continue;
    }
    if (text(i) === ",") {
      if (level.list === "source") readSource(i + 1);
      else if (level.list === "name") readName(i + 1);
      continue;
    }
    // CTE 声明：`WITH 名称 [(列)] AS (` 或 `, 名称 [(列)] AS (`。
    if (
      isIdentifier(tokens[i]) &&
      (at(i - 1) === "WITH" || text(i - 1) === ",")
    ) {
      const as = text(i + 1) === "(" ? closing(i + 1) + 1 : i + 1;
      if (at(as) === "AS" && text(as + 1) === "(")
        ctes.add(nameOf(tokens[i]).toLowerCase());
    }
    const current = at(i);
    // `@from`、`#update`、`t.delete` 等不是关键字。
    if (!current || ["@", "#", "."].includes(text(i - 1) ?? "")) continue;
    if (LIST_END.has(current)) level.list = undefined;
    const previous = at(i - 1);

    if (current === "FROM") {
      const fetches = [1, 2, 3].some((back) => at(i - back) === "FETCH");
      if (previous === "DISTINCT" || fetches || level.opener === "TRIM")
        continue;
      level.list = "source";
      readSource(i + 1);
    } else if (current === "JOIN" || current === "USING") {
      readSource(i + 1);
    } else if (
      current === "INTO" ||
      current === "REFERENCES" ||
      current === "IDENTITY_INSERT" ||
      (current === "FOR" && previous === "VALUE")
    ) {
      readName(i + 1);
    } else if (current === "INSERT" || current === "MERGE") {
      // `AFTER INSERT AS` 只出现在触发器定义中，扫描在此之前已结束。
      readName(skipTop(i + 1));
    } else if (current === "UPDATE" || current === "DELETE") {
      // 外键的 `ON UPDATE CASCADE`、游标的 `FOR UPDATE OF 列`、MERGE 的 `THEN UPDATE SET`。
      if (["ON", "FOR", "THEN"].includes(previous)) continue;
      if (at(i + 1) === "STATISTICS") readName(i + 2);
      else readName(skipTop(i + 1), (name) => targets.push(name));
    } else if (current === "EXEC" || current === "EXECUTE") {
      if (at(i + 1) === "AS") continue;
      // `EXEC @result = 过程名`
      const start = text(i + 1) === "@" && text(i + 3) === "=" ? i + 4 : i + 1;
      readName(start, (name) => {
        if (!/^[sx]p_/i.test(name)) found.push(name);
      });
    } else if (current === "INDEX") {
      const name = skipIfExists(i + 1);
      if (at(name + 1) === "ON") readName(name + 2);
    } else if (
      DDL_OBJECTS.includes(current) &&
      ["CREATE", "ALTER", "DROP", "TRUNCATE"].includes(previous)
    ) {
      const end = readName(skipIfExists(i + 1));
      if (previous === "DROP") level.list = "name";
      else if (MODULES.includes(current)) {
        if (current === "TRIGGER" && at(end) === "ON") readName(end + 1);
        break;
      } else if (current === "SYNONYM") readName(end + 1);
      // `CREATE TYPE 名称 FROM 基础类型`
      else if (current === "TYPE" && at(end) === "FROM") i = end;
    }
  }
  for (const target of targets)
    if (!exposed.has(target.toLowerCase())) found.push(target);
  return found;
}
