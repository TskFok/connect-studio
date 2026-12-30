import type { ParsedConsoleRequest } from "./console-parser";
import { resolveRequestSegments } from "./request-target";
import type { ConnectionProfile } from "../types/connections";

export type RequestSafetyLevel = "safe" | "write" | "destructive" | "clusterAdmin";

export type RequestSafetyResult = {
  level: RequestSafetyLevel;
  reasons: string[];
  requiresConfirmation: boolean;
  auditOnSuccess: boolean;
  blocked: boolean;
};

const READ_METHODS = new Set(["GET", "HEAD", "OPTIONS"]);
const METHODS = new Set([...READ_METHODS, "POST", "PUT", "PATCH", "DELETE"]);

/**
 * 可视为读取的 POST 端点，与 Rust 的 `READ_POST_ROUTES` 一致。必须整条路径匹配：
 * `/索引/_doc/_search` 会写入 ID 为 `_search` 的文档，只看其中一段会误判为搜索。
 *
 * `{name}` 为索引或旧版类型名，不能以下划线开头；`{id}` 为文档、管道或模板的标识。
 */
const READ_POST_ROUTES = [
  "_search",
  "{name}/_search",
  "{name}/{name}/_search",
  "_search/template",
  "{name}/_search/template",
  "{name}/{name}/_search/template",
  "_search/scroll",
  "_search/scroll/{id}",
  "{name}/_search/point_in_time",
  "_msearch",
  "{name}/_msearch",
  "{name}/{name}/_msearch",
  "_msearch/template",
  "{name}/_msearch/template",
  "{name}/{name}/_msearch/template",
  "_count",
  "{name}/_count",
  "{name}/{name}/_count",
  "_validate/query",
  "{name}/_validate/query",
  "{name}/{name}/_validate/query",
  "{name}/_explain/{id}",
  "{name}/{name}/{id}/_explain",
  "_field_caps",
  "{name}/_field_caps",
  "{name}/_terms_enum",
  "_sql",
  "_sql/translate",
  "_sql/close",
  "{name}/_eql/search",
  "_rank_eval",
  "{name}/_rank_eval",
  "_async_search",
  "{name}/_async_search",
  "_analyze",
  "{name}/_analyze",
  "_ingest/pipeline/_simulate",
  "_ingest/pipeline/{id}/_simulate",
  "_index_template/_simulate",
  "_index_template/_simulate/{id}",
  "_index_template/_simulate_index/{id}",
].map((route) => route.split("/"));

const ADMIN_ROOTS = new Set([
  "_security", "_ilm", "_slm", "_snapshot", "_license", "_watcher", "_aliases", "_index_template", "_component_template",
]);

function decodeSegment(segment: string) {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

function matchesPlaceholder(placeholder: string, segment: string) {
  if (!segment) return false;
  const decoded = decodeSegment(segment);
  // 代理可能先解码再转发，编码的斜杠不能藏下另一条路径。
  const parts = decoded.split("/");
  if (parts.some((part) => part === "." || part === "..")) return false;
  return placeholder === "{id}" || decoded === "_all" || !parts.some((part) => part.startsWith("_"));
}

function isReadPost(segments: string[]) {
  return READ_POST_ROUTES.some((route) => route.length === segments.length && route.every((expected, index) =>
    expected.startsWith("{") ? matchesPlaceholder(expected, segments[index]) : expected === segments[index]));
}

/** 判断请求的影响范围；无法识别的一律按写入处理。 */
function classifyLevel(method: string, segments: string[]): RequestSafetyLevel {
  // 匹配高危端点时解码并忽略大小写，宁可多拦截。
  const names = segments.flatMap((segment) => decodeSegment(segment).toLowerCase().split("/"));
  const has = (...candidates: string[]) => names.some((name) => candidates.includes(name));
  const [root, second] = names;

  if (has("_delete_by_query", "_close", "_forcemerge")) return "destructive";
  if (method === "DELETE") return root === "_search" && second === "scroll" ? "write" : "destructive";
  if (has("_bulk", "_update_by_query") || root === "_reindex") return "write";
  if (READ_METHODS.has(method) || method === "POST" && isReadPost(segments)) return "safe";
  if (
    ADMIN_ROOTS.has(root) ||
    root === "_cluster" && (second === "settings" || second === "reroute") ||
    root === "_ingest" && second === "pipeline" ||
    root === "_tasks" && has("_cancel") ||
    has("_rollover", "_settings", "_open", "_shrink", "_split")
  ) return "clusterAdmin";
  return "write";
}

/** 无法发送的请求返回 `invalid`，由 Rust 给出具体原因。 */
export function classifyRequestLevel(baseUrl: string, method: string, path: string): RequestSafetyLevel | "invalid" {
  const normalizedMethod = method.toUpperCase();
  if (!METHODS.has(normalizedMethod)) return "invalid";
  try {
    return classifyLevel(normalizedMethod, resolveRequestSegments(baseUrl, path));
  } catch {
    return "invalid";
  }
}

function isWildcardDelete(method: string, path: string) {
  const target = decodeSegment(path.split("?", 1)[0]).toLowerCase();
  return method.toUpperCase() === "DELETE" && (target.includes("*") || target.split("/").includes("_all"));
}

export function classifyRequestSafety(parsed: ParsedConsoleRequest, connection: ConnectionProfile): RequestSafetyResult {
  const reasons: string[] = [];
  const classified = classifyRequestLevel(connection.baseUrl, parsed.method, parsed.path);
  // 无法发送的请求不会产生影响，留给 Rust 拒绝并说明原因。
  const level = classified === "invalid" ? "safe" : classified;

  if (isWildcardDelete(parsed.method, parsed.path)) {
    reasons.push("DELETE 通配符或 _all 会删除大量索引。");
  }
  if (level === "clusterAdmin") {
    reasons.push("该请求会修改集群级配置或安全配置。");
  }
  if (level === "destructive" && reasons.length === 0) {
    reasons.push("该请求可能删除或关闭重要资源。");
  }
  if (connection.environment === "prod" && level === "write") {
    reasons.push("生产环境写入请求需要确认。");
  }

  const blocked = connection.readonly && level !== "safe";
  if (blocked) {
    reasons.push("当前连接为只读模式，禁止执行写入或管理类请求。");
  }

  return {
    level,
    reasons,
    requiresConfirmation: !blocked && connection.environment === "prod" && level !== "safe",
    auditOnSuccess: level !== "safe",
    blocked,
  };
}
