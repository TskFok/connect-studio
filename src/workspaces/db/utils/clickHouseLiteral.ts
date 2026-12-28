import { jsonSerializeReplacer } from "./cellText";

const CLICKHOUSE_WRAPPER_TYPE =
  /^(?:Nullable|LowCardinality|SimpleAggregateFunction)\((.+)\)$/s;

/** 去掉 ClickHouse 的 Nullable、LowCardinality 等外层，取出实际存储的类型。 */
export function unwrapClickHouseType(columnType: string): string {
  const inner = CLICKHOUSE_WRAPPER_TYPE.exec(columnType.trim())?.[1];
  if (inner === undefined) return columnType.trim();
  // SimpleAggregateFunction 的第一个参数是聚合函数名。
  return unwrapClickHouseType(inner.replace(/^\w+,\s*/, ""));
}

/**
 * 浮点列中的 nan 与 inf。后端以字符串返回它们，字面量不能加引号：
 * 数组里字符串与数字混用时，服务器会报类型错误。
 */
export function isClickHouseNonFinite(
  value: unknown,
  columnType = ""
): boolean {
  return (
    typeof value === "string" &&
    /^-?(?:nan|inf)$/.test(value) &&
    /^(?:Float(?:32|64)|BFloat16)$/.test(unwrapClickHouseType(columnType))
  );
}

/** 几何类型是 Tuple 和 Array 的别名。 */
const GEO_TYPES: Record<string, string> = {
  Point: "Tuple(Float64, Float64)",
  Ring: "Array(Point)",
  LineString: "Array(Point)",
  MultiLineString: "Array(LineString)",
  Polygon: "Array(Ring)",
  MultiPolygon: "Array(Polygon)",
};

/** 拆出类型名和顶层参数；枚举值和带反引号的字段名中可能有逗号和括号。 */
function parseType(columnType = ""): { name: string; args: string[] } {
  const unwrapped = unwrapClickHouseType(columnType);
  const type = GEO_TYPES[unwrapped] ?? unwrapped;
  const [, name = type, body = ""] = /^(\w+)\((.*)\)$/s.exec(type) ?? [];
  const args: string[] = [];
  let depth = 0;
  let start = 0;
  for (const { 0: token, index } of body.matchAll(
    /'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`|[(),]/gs
  )) {
    if (token === "(") depth++;
    else if (token === ")") depth--;
    else if (token === "," && depth === 0) {
      args.push(body.slice(start, index).trim());
      start = index + 1;
    }
  }
  const last = body.slice(start).trim();
  if (last) args.push(last);
  return name === "Nested"
    ? { name: "Array", args: [`Tuple(${body})`] }
    : { name, args };
}

/** Tuple 的字段声明：`类型` 或 `字段名 类型`。 */
function parseTupleField(declaration: string): { name?: string; type: string } {
  const named = /^(\w+|`(?:\\.|[^`\\])*`)\s+(.+)$/s.exec(declaration);
  if (!named) return { type: declaration };
  const name = named[1]!.startsWith("`")
    ? named[1]!.slice(1, -1).replace(/\\(.)/gs, "$1")
    : named[1]!;
  return { name, type: named[2]! };
}

/**
 * 将 ClickHouse 返回的数组或对象写成字面量，`formatScalar` 负责其中的标量。
 *
 * 命名 Tuple 与 Map 都以对象返回，靠列类型区分；没有类型时对象按 Map、数组按 Array 输出，
 * 实际是 Tuple 时服务器会报类型不符，不会写入错误数据。
 */
export function formatClickHouseComposite(
  value: object,
  columnType: string | undefined,
  formatScalar: (value: unknown, columnType?: string) => string
): string {
  const format = (item: unknown, type?: string) =>
    typeof item === "object" && item !== null
      ? formatClickHouseComposite(item, type, formatScalar)
      : formatScalar(item, type);
  const { name, args } = parseType(columnType);
  const fields = name === "Tuple" ? args.map(parseTupleField) : [];

  if (Array.isArray(value)) {
    if (name === "Tuple") {
      return `tuple(${value.map((item, i) => format(item, fields[i]?.type)).join(", ")})`;
    }
    const itemType = name === "Array" ? args[0] : undefined;
    return `[${value.map((item) => format(item, itemType)).join(", ")}]`;
  }
  if (name === "JSON" || name === "Object") {
    return formatScalar(JSON.stringify(value, jsonSerializeReplacer));
  }
  const record = new Map<string | undefined, unknown>(Object.entries(value));
  if (fields.length > 0 && fields.every((field) => record.has(field.name))) {
    // 后端不保留字段顺序，按类型中的顺序输出。
    return `tuple(${fields.map((field) => format(record.get(field.name), field.type)).join(", ")})`;
  }
  const valueType = name === "Map" ? args[1] : undefined;
  return `map(${[...record]
    .map(([key, item]) => `${formatScalar(key)}, ${format(item, valueType)}`)
    .join(", ")})`;
}
