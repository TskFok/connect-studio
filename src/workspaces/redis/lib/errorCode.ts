import type { AppErrorCode, AppError_Serialize } from "../../../ipc/bindings";

/**
 * 判断错误码。`code` 限定为 Rust 定义的错误码，后者改名或删除后，这里的调用会编译失败。
 * 其余字段未经校验，使用前需检查类型。
 */
export function hasErrorCode<C extends AppErrorCode>(
  error: unknown,
  code: C,
): error is { [K in keyof AppError_Serialize]?: unknown } & { code: C } {
  return typeof error === "object" && error !== null && "code" in error && error.code === code;
}
