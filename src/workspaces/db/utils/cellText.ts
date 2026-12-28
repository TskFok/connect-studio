/** JSON.stringify 的 replacer：避免 BigInt 导致序列化抛错 */
export function jsonSerializeReplacer(_key: string, value: unknown): unknown {
  if (typeof value === "bigint") return value.toString();
  return value;
}

/** 单元格值的文本。ClickHouse 的 Array、Map、Tuple 和 JSON 列以数组或对象返回，写成 JSON。 */
export function cellText(value: unknown): string {
  return typeof value === "object" && value !== null
    ? JSON.stringify(value, jsonSerializeReplacer)
    : String(value);
}
