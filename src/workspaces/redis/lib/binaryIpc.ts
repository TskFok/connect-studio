import { commands } from "../../../ipc/bindings";
import { isRedisBytes, keyFromBytes, keyToBytes, type RedisBytes } from "./redisBytes";

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function inputKeys(arg: unknown): unknown {
  // 浏览器 key 只出现在 `input` 结构体的 key / new_key / keys 位置；其余对象实参不含这些字段。
  if (!record(arg)) return arg;
  const input = { ...arg };
  for (const name of ["key", "new_key"]) {
    if (typeof input[name] === "string") input[name] = keyToBytes(input[name]);
  }
  if (Array.isArray(input.keys)) {
    input.keys = input.keys.map(key => typeof key === "string" ? keyToBytes(key) : key);
  }
  // Import documents already use the wire format. Do not interpret their keys
  // as browser identities, or walk JSON values with properties named "key".
  return input;
}

function outputKey(value: unknown): unknown {
  if (!record(value) || !isRedisBytes(value.key)) return value;
  return { ...value, key: keyFromBytes(value.key) };
}

function outputKeys(command: CommandName, value: unknown): unknown {
  // Exported documents must retain the portable string/{base64} wire format.
  if (command === "exportKeys") return value;
  if (command === "scanAllKeys" && Array.isArray(value)) return value.map(outputKey);
  if (!record(value)) return value;
  const result = outputKey(value) as Record<string, unknown>;
  if ((command === "scanKeys" || command === "searchKeys") && Array.isArray(result.keys)) {
    return { ...result, keys: result.keys.map(outputKey) };
  }
  if (command === "searchVectorIndex" && Array.isArray(result.matches)) {
    return { ...result, matches: result.matches.map(outputKey) };
  }
  return result;
}

type Commands = typeof commands;
type CommandName = keyof Commands;
type CommandResult<K extends CommandName> = Awaited<ReturnType<Commands[K]>>;

/** 结果中 RedisBytes 形式的 key 被替换为浏览器 key 字符串。 */
export type BrowserKey<T> = T extends { key: RedisBytes } ? Omit<T, "key"> & { key: string } : T;
export type BrowserKeyList<T, F extends string> = T extends { [P in F]: readonly (infer U)[] }
  ? Omit<BrowserKey<T>, F> & { [P in F]: BrowserKey<U>[] }
  : BrowserKey<T>;
/** 与 `inputKeys` 对应：输入中的 key / new_key / keys 使用浏览器 key 字符串。 */
export type BrowserInput<T> = {
  [K in keyof T]: K extends "key" | "new_key" ? string : K extends "keys" ? string[] : T[K];
};
type BrowserResult<K extends CommandName, T> =
  K extends "exportKeys" ? T
  : K extends "scanAllKeys" ? (T extends readonly (infer U)[] ? BrowserKey<U>[] : T)
  : K extends "scanKeys" | "searchKeys" ? BrowserKeyList<T, "keys">
  : K extends "searchVectorIndex" ? BrowserKeyList<T, "matches">
  : BrowserKey<T>;

export type RedisCommands = {
  [K in CommandName]: (...args: Parameters<Commands[K]>) => Promise<BrowserResult<K, CommandResult<K>>>;
};

/**
 * 生成的 IPC 命令，附带浏览器 key 与原始字节之间的转换。
 * 参数与结果类型均来自 Rust 绑定；只转换 key 所在位置，其他二进制值本就使用 RedisBytes。
 */
export const redisCommands = new Proxy(commands, {
  get(target, property) {
    const command = property as CommandName;
    const call = target[command] as (...args: unknown[]) => Promise<unknown>;
    if (typeof call !== "function") return call;
    return async (...args: unknown[]) => outputKeys(command, await call(...args.map(inputKeys)));
  },
}) as unknown as RedisCommands;
