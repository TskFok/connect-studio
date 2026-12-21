// 控制台页面使用的常量与纯函数（请求命名、审计摘要等）。
import {
  parseConsoleRequest,
  parseConsoleRequests,
} from "../../lib/console-parser";
import { classifyRequestSafety } from "../../lib/request-safety";
import type { ConnectionProfile } from "../../types/connections";
import type {
  ConnectionSearchMetadata,
  ConsoleDraft,
} from "../../types/requests";

export type RunPayload = {
  signal: AbortSignal;
  connection: ConnectionProfile;
  content: string;
  overwriteRequestId: string | null;
  requestName: string;
};

export const DRAFT_SAVE_DEBOUNCE_MS = 600;
export const EMPTY_CONNECTION: ConnectionProfile = {
  id: "__missing_connection__",
  name: "",
  baseUrl: "",
  username: "",
  auth: { type: "basic" },
  tls: { mode: "default" },
  environment: "dev",
  readonly: true,
  insecureTls: false,
  sshProfileId: null,
  createdAt: new Date(0).toISOString(),
  updatedAt: new Date(0).toISOString(),
  lastUsedAt: new Date(0).toISOString(),
};
export const EMPTY_DRAFT: ConsoleDraft = {
  connectionId: EMPTY_CONNECTION.id,
  name: "",
  content: "",
  activeSavedRequestId: null,
  response: null,
};

export function resolveDraftRequestName(preferredName: string, fallbackName: string | null | undefined, content: string) {
  const manualName = preferredName.trim() || fallbackName?.trim();
  if (manualName) {
    return manualName;
  }

  try {
    const requests = parseConsoleRequests(content);
    if (requests.length > 1) {
      return `多请求（${requests.length} 条）`;
    }
    const parsed = requests[0] ?? parseConsoleRequest(content);
    return `${parsed.method} ${parsed.path}`;
  } catch {
    return "未命名请求";
  }
}

export function formatAutocompleteClusterLabel(metadata: ConnectionSearchMetadata | null) {
  const cluster = metadata?.cluster;
  if (!cluster || cluster.product === "unknown") {
    return "集群版本未知";
  }

  const productLabel = cluster.product === "opensearch" ? "OpenSearch" : "Elasticsearch";
  const versionLabel = cluster.version.number ?? "版本未知";
  const licenseLabel = cluster.product === "elasticsearch" && cluster.license.type
    ? ` · ${cluster.license.type}`
    : "";

  return `${productLabel} ${versionLabel}${licenseLabel}`;
}

export function buildDuplicateRequestName(sourceName: string, existingNames: string[]) {
  const occupiedNames = new Set(existingNames);
  let candidate = `${sourceName} 副本`;
  let index = 2;

  while (occupiedNames.has(candidate)) {
    candidate = `${sourceName} 副本 ${index}`;
    index += 1;
  }

  return candidate;
}

export function buildUntitledRequestName(existingNames: string[]) {
  const occupiedNames = new Set(existingNames);
  let candidate = "未命名请求";
  let index = 2;

  while (occupiedNames.has(candidate)) {
    candidate = `未命名请求 ${index}`;
    index += 1;
  }

  return candidate;
}

export const safetyLevelLabels = {
  write: "写入",
  clusterAdmin: "集群管理",
  destructive: "破坏性",
} as const;

export function buildSuccessfulRequestAudit(content: string, connection: ConnectionProfile) {
  try {
    const entries = parseConsoleRequests(content).flatMap((request, index) => {
      const safety = classifyRequestSafety(request, connection);
      if (!safety.auditOnSuccess || safety.level === "safe") {
        return [];
      }
      const auditLevel = safety.level as keyof typeof safetyLevelLabels;

      return [{
        index: index + 1,
        method: request.method,
        path: request.path,
        level: auditLevel,
        reasons: safety.reasons,
      }];
    });

    if (entries.length === 0) {
      return null;
    }

    const highestLevel = entries.some((entry) => entry.level === "destructive")
      ? "destructive"
      : entries.some((entry) => entry.level === "clusterAdmin")
        ? "clusterAdmin"
        : "write";
    const targets = entries.map((entry) => `${entry.method} ${entry.path}`).join("，");

    return {
      title: `${safetyLevelLabels[highestLevel]}请求执行成功`,
      summary: `成功执行 ${entries.length} 条需要审计的请求：${targets}`,
      diagnostics: entries.map((entry) => {
        const reason = entry.reasons.length ? `；${entry.reasons.join(" ")}` : "";
        return `第 ${entry.index} 条 ${safetyLevelLabels[entry.level]}请求：${entry.method} ${entry.path}${reason}`;
      }),
    };
  } catch {
    return null;
  }
}
