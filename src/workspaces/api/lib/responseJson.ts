import JSONBigInt from 'json-bigint';

const jsonBig = JSONBigInt({ protoAction: 'preserve', constructorAction: 'preserve' });

function normalizeNumber(_key: string, value: unknown): unknown {
  // json-bigint 的 useNativeBigInt 也会尝试把长小数转换为 BigInt，导致整个响应解析失败。
  // 默认解析器返回的高精度数值对象才有这些方法，JSON 数据本身不能包含函数。
  if (value && typeof value === 'object' && 'isInteger' in value && typeof value.isInteger === 'function') {
    const number = value as { isInteger(): boolean; toFixed(): string; toNumber(): number };
    return number.isInteger() ? BigInt(number.toFixed()) : number.toNumber();
  }
  return value;
}

const preciseJson = {
  parse: (body: string) => jsonBig.parse(body, normalizeNumber),
  stringify: jsonBig.stringify,
};

function codecFor(body: string) {
  // 超出安全范围的整数字面量至少有 16 位，普通响应走原生快速路径。
  return /\d{16}/.test(body) ? preciseJson : JSON;
}

export function parseResponseJson(body: string): unknown {
  return codecFor(body).parse(body);
}

export function prepareBody(body: string) {
  if (body) {
    try {
      const codec = codecFor(body);
      const parsed: unknown = codec.parse(body);
      return { parsed, text: codec.stringify(parsed, null, 2) };
    } catch {
      // 非 JSON 或嵌套过深时保留原文。
    }
  }
  return { parsed: undefined, text: body };
}
