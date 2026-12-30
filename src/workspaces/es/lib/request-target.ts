import { normalizeConnectionBaseUrl } from "./connection-url";

const ABSOLUTE_URL = /^https?:\/\//i;

/**
 * 按实际发出的地址得到请求路径的各段，不含连接地址自带的路径前缀，保留百分号编码。
 * 规则与 Rust 的 `request_policy::resolve` 一致；请求由 Rust 解析并发送，这里只用于提前提示。
 */
export function resolveRequestSegments(baseUrl: string, path: string): string[] {
  if (path.startsWith("//") || path.includes("\\") || /[\u0000-\u001f\u007f]/.test(path)) {
    throw new Error("请求路径无效，请使用当前连接下的路径。");
  }
  const base = normalizeConnectionBaseUrl(baseUrl).replace(/\/+$/, "");
  const absolute = ABSOLUTE_URL.test(path);
  const target = absolute ? path : `${base}${path.startsWith("/") ? "" : "/"}${path}`;
  let url: URL;
  try {
    url = new URL(target);
  } catch {
    throw new Error("请求地址无效。");
  }
  const parsedBase = new URL(base);
  const authority = target.slice(target.indexOf("://") + 3).split(/[/?#]/, 1)[0];
  if (authority.includes("@") || url.origin !== parsedBase.origin) {
    throw new Error("请求地址必须与当前连接使用相同的协议、主机和端口，且不能内嵌凭据。");
  }
  const prefix = parsedBase.pathname.replace(/\/+$/, "");
  if (url.pathname !== prefix && !url.pathname.startsWith(`${prefix}/`)) {
    throw new Error("请求路径不能离开当前连接的地址。");
  }
  return url.pathname.slice(prefix.length).replace(/^\//, "").replace(/\/+$/, "").split("/");
}
