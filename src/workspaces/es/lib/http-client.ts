import {
  DetailedError,
  extractUnknownErrorDiagnostics,
  extractUnknownErrorMessage,
  getResponseErrorMessage,
  isGenericFailureMessage,
} from "./errors";
import { buildResponseSnapshot, normalizeResponsePreviewBytes } from "./response-snapshot";
import { buildClusterOverview, buildIndicesStatus, buildOperationsStatus } from "./status";
import { ensureTrailingSlashless } from "./utils";
import { checkRequestAbort, isRequestAbort } from "./request-cancellation";
import {
  executeEsHttpRequest,
  executeSshHttpRequest,
  executeTerminalSshHttpRequest,
  type TauriHttpResponse,
} from "./tauri";
import type { ConnectionProfile, SshTunnelConfig } from "../types/connections";
import type { ParsedConsoleRequest } from "./console-parser";
import type { ConnectionSearchClusterMetadata, ResponseSnapshot } from "../types/requests";
import type { AdminExecutionResult, AdminOperation } from "../types/admin";
import type {
  ClusterOverviewSnapshot,
  IndicesStatusSnapshot,
  OperationsStatusSnapshot,
} from "../types/status";
import { flattenMappingFields, flattenMappingFieldsByIndex } from "./console-autocomplete";
import { normalizeConnectionProfileSecurity } from "./connection-security";
import { normalizeConnectionBaseUrl } from "./connection-url";

type ConnectionProbe = {
  path: string;
  label: string;
  matches: (bodyText: string) => boolean;
};

type ProbeAttempt = {
  probe: ConnectionProbe;
  snapshot: ResponseSnapshot;
  bodyText: string;
};

type RequestCredentials = {
  password: string;
  authSecret?: string;
  sshSecret?: string | null;
};

export function normalizeBaseUrl(baseUrl: string) {
  return ensureTrailingSlashless(normalizeConnectionBaseUrl(baseUrl));
}

function resolveRequestUrl(baseUrl: string, path: string) {
  const normalizedBaseUrl = normalizeBaseUrl(baseUrl);
  if (path.startsWith("//") || path.includes("\\") || /[\u0000-\u001f\u007f]/.test(path)) {
    throw new Error("请求路径无效，请使用当前连接下的路径。");
  }
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  const target = /^https?:\/\//i.test(path) ? path : `${normalizedBaseUrl}${normalizedPath}`;
  let url: URL;
  try {
    url = new URL(target);
  } catch {
    throw new Error("请求地址无效。");
  }
  if (url.username || url.password || url.origin !== new URL(normalizedBaseUrl).origin) {
    throw new Error("请求地址必须与当前连接使用相同的协议、主机和端口，且不能内嵌凭据。");
  }
  return target;
}

function buildSnapshot(
  result: TauriHttpResponse,
  durationMs: number,
  executedAt: string,
  responsePreviewBytes?: number,
): ResponseSnapshot {
  return buildResponseSnapshot({
    ok: result.ok,
    status: result.status,
    statusText: result.statusText,
    durationMs,
    executedAt,
    bodyText: result.bodyText,
    totalBytes: result.totalBytes,
    truncated: result.truncated,
    errorMessage: result.errorMessage ?? undefined,
    diagnostics: result.diagnostics ?? [],
  }, responsePreviewBytes);
}

function isInsecureTls(connection: ConnectionProfile) {
  return connection.tls?.mode === "insecure" || connection.insecureTls;
}

function resolveAuthSecret(connection: ConnectionProfile, credentials: RequestCredentials) {
  const normalized = normalizeConnectionProfileSecurity(connection);
  if (credentials.authSecret) {
    return credentials.authSecret;
  }
  if (normalized.auth.type === "basic") {
    return `${normalized.username}:${credentials.password}`;
  }
  return credentials.password;
}

function parseJsonRecord(bodyText: string) {
  const value = parseJsonValue(bodyText);
  if (value && typeof value === "object" && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }

  return null;
}

function parseJsonValue(bodyText: string) {
  if (!bodyText.trim()) {
    return null;
  }

  try {
    return JSON.parse(bodyText) as unknown;
  } catch {
    return null;
  }
}

function isElasticsearchRootResponse(bodyText: string) {
  const json = parseJsonRecord(bodyText);
  if (!json) {
    return false;
  }

  return (
    typeof json.version === "object" &&
    (typeof json.tagline === "string" ||
      typeof json.cluster_name === "string" ||
      typeof json.cluster_uuid === "string" ||
      typeof json.name === "string")
  );
}

function isClusterHealthResponse(bodyText: string) {
  const json = parseJsonRecord(bodyText);
  if (!json) {
    return false;
  }

  return typeof json.cluster_name === "string" && typeof json.status === "string";
}

function isAuthenticateResponse(bodyText: string) {
  const json = parseJsonRecord(bodyText);
  if (!json) {
    return false;
  }

  return typeof json.username === "string";
}

function looksLikeHtml(bodyText: string) {
  return /<!doctype html|<html[\s>]/i.test(bodyText);
}

function extractServerMessage(snapshot: ResponseSnapshot, bodyText = snapshot.bodyPreview) {
  const responseMessage = getResponseErrorMessage(snapshot, "");
  if (responseMessage && !isGenericFailureMessage(responseMessage)) {
    return responseMessage;
  }

  const json = parseJsonRecord(bodyText);
  if (json) {
    if (typeof json.message === "string") {
      return json.message;
    }

    if (typeof json.error === "string") {
      return json.error;
    }

    if (json.error && typeof json.error === "object" && !Array.isArray(json.error)) {
      const error = json.error as Record<string, unknown>;
      if (typeof error.reason === "string") {
        return error.reason;
      }
      if (typeof error.type === "string") {
        return error.type;
      }
    }
  }

  const inline = bodyText.replace(/\s+/g, " ").trim();
  if (inline && !isGenericFailureMessage(inline)) {
    return inline;
  }

  const diagnostic = [...snapshot.diagnostics].reverse().find((item) => item.trim() && !isGenericFailureMessage(item));
  return diagnostic?.trim() || inline || null;
}

function buildConnectionError(baseUrl: string, attempts: ProbeAttempt[]) {
  const firstAuthFailure = attempts.find(({ snapshot }) => snapshot.status === 401);
  if (firstAuthFailure) {
    return "认证失败，请检查用户名或密码是否正确。";
  }

  const firstForbidden = attempts.find(({ snapshot }) => snapshot.status === 403);
  if (firstForbidden) {
    return "认证已通过，但当前账号没有访问 Elasticsearch 接口的权限。";
  }

  if (attempts.some(({ bodyText }) => looksLikeHtml(bodyText))) {
    return "当前地址返回的是网页页面，不是 Elasticsearch HTTP 接口。请填写 Elasticsearch 地址，例如 https://host:9200，而不是 Kibana 页面地址。";
  }

  const firstNotFound = attempts.find(({ snapshot }) => snapshot.status === 404);
  if (firstNotFound) {
    return `连接地址返回 404，无法识别 Elasticsearch 接口。请确认填写的是 Elasticsearch HTTP 地址，而不是 Kibana 页面地址或错误路径。`;
  }

  const firstBadGateway = attempts.find(({ snapshot }) => snapshot.status === 502);
  if (firstBadGateway) {
    return `当前目标地址 ${baseUrl} 返回 502 Bad Gateway。通常表示 Elasticsearch 地址填错了，或者 SSH 主机无法从内网访问这个地址。`;
  }

  const firstGatewayFailure = attempts.find(({ snapshot }) => snapshot.status >= 500 && snapshot.status < 600);
  if (firstGatewayFailure) {
    return `当前目标地址 ${baseUrl} 返回 ${firstGatewayFailure.snapshot.status} ${firstGatewayFailure.snapshot.statusText}。请检查 Elasticsearch 地址是否正确，以及 SSH 主机能否访问该内网地址。`;
  }

  const firstNetworkFailure = attempts.find(({ snapshot }) => snapshot.status === 0);
  if (firstNetworkFailure) {
    return extractServerMessage(firstNetworkFailure.snapshot, firstNetworkFailure.bodyText) ?? "无法连接到目标地址，请检查网络、地址和证书配置。";
  }

  const firstDetailedMessage = attempts
    .map(({ snapshot, bodyText }) => extractServerMessage(snapshot, bodyText))
    .find((message) => Boolean(message));

  if (firstDetailedMessage) {
    return `连接失败：${firstDetailedMessage}`;
  }

  return "无法验证当前地址是否为 Elasticsearch 接口，请检查地址、账号、密码和证书设置。";
}

function buildConnectionDiagnostics(attempts: ProbeAttempt[]) {
  return attempts.flatMap(({ probe, snapshot, bodyText }) => {
    const lines = [`探测 ${probe.label} ${probe.path} -> ${snapshot.status || "FAILED"} ${snapshot.statusText}`];
    const summary = getResponseErrorMessage(snapshot, "");
    if (summary && !isGenericFailureMessage(summary)) {
      lines.push(`错误摘要：${summary}`);
    }
    if (snapshot.diagnostics.length > 0) {
      lines.push(...snapshot.diagnostics);
    }
    if (bodyText.trim() && bodyText.trim() !== summary) {
      lines.push(`响应正文：${bodyText.trim()}`);
    }
    return lines;
  });
}

type SearchMetadataResult = {
  indices: string[];
  aliases: string[];
  fields: string[];
  fieldsByIndex: Record<string, string[]>;
  aliasToIndices: Record<string, string[]>;
  cluster: ConnectionSearchClusterMetadata;
};

type SearchMetadataProbe = {
  path: string;
  label: string;
};

type SearchMetadataAttempt = {
  probe: SearchMetadataProbe;
  snapshot: ResponseSnapshot;
  bodyText: string;
};

type ServerStatusProbe = {
  path: string;
  label: string;
};

type ServerStatusAttempt = {
  probe: ServerStatusProbe;
  snapshot: ResponseSnapshot;
  bodyText: string;
};

function deduplicateSorted(items: string[]) {
  return [...new Set(items.map((item) => item.trim()).filter(Boolean))].sort((left, right) =>
    left.localeCompare(right, "zh-CN"),
  );
}

function parseVersionNumber(versionNumber: unknown) {
  if (typeof versionNumber !== "string" || !versionNumber.trim()) {
    return { number: null, major: null, minor: null };
  }

  const trimmed = versionNumber.trim();
  const match = trimmed.match(/^(\d+)(?:\.(\d+))?/);
  return {
    number: trimmed,
    major: match ? Number.parseInt(match[1] ?? "", 10) : null,
    minor: match?.[2] ? Number.parseInt(match[2], 10) : null,
  };
}

function defaultSearchClusterMetadata(): ConnectionSearchClusterMetadata {
  return {
    product: "unknown",
    version: { number: null, major: null, minor: null },
    distribution: null,
    buildFlavor: null,
    license: { type: null, status: null, source: "unknown" },
  };
}

function stringOrNull(value: unknown) {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

export function parseSearchClusterInfo(bodyText: string): ConnectionSearchClusterMetadata {
  const json = parseJsonRecord(bodyText);
  if (!json || !json.version || typeof json.version !== "object" || Array.isArray(json.version)) {
    return defaultSearchClusterMetadata();
  }

  const version = json.version as Record<string, unknown>;
  const versionInfo = parseVersionNumber(version.number);
  const distribution = stringOrNull(version.distribution);
  const buildFlavor = stringOrNull(version.build_flavor);
  const tagline = stringOrNull(json.tagline)?.toLowerCase() ?? "";
  const normalizedDistribution = distribution?.toLowerCase() ?? "";
  const product =
    normalizedDistribution === "opensearch" || tagline.includes("opensearch")
      ? "opensearch"
      : "elasticsearch";

  if (product === "opensearch") {
    return {
      product,
      version: versionInfo,
      distribution,
      buildFlavor,
      license: { type: "apache-2.0", status: "active", source: "root" },
    };
  }

  if (buildFlavor?.toLowerCase() === "oss") {
    return {
      product,
      version: versionInfo,
      distribution,
      buildFlavor,
      license: { type: "oss", status: "active", source: "root" },
    };
  }

  return {
    product,
    version: versionInfo,
    distribution,
    buildFlavor,
    license: { type: null, status: null, source: "unknown" },
  };
}

export type ElasticLicenseInfo = {
  type: string | null;
  status: string | null;
};

export function parseElasticLicenseInfo(bodyText: string): ElasticLicenseInfo | null {
  const json = parseJsonRecord(bodyText);
  if (!json || !json.license || typeof json.license !== "object" || Array.isArray(json.license)) {
    return null;
  }

  const license = json.license as Record<string, unknown>;
  return {
    type: stringOrNull(license.type),
    status: stringOrNull(license.status),
  };
}

export function applyElasticLicenseInfo(
  cluster: ConnectionSearchClusterMetadata,
  license: ElasticLicenseInfo | null,
): ConnectionSearchClusterMetadata {
  if (cluster.product === "opensearch") {
    return cluster;
  }

  if (cluster.license.source === "root" && cluster.license.type === "oss") {
    return cluster;
  }

  if (!license) {
    if (cluster.product !== "elasticsearch") {
      return cluster;
    }

    return {
      ...cluster,
      license: { type: null, status: null, source: "unavailable" },
    };
  }

  return {
    ...cluster,
    product: cluster.product === "unknown" ? "elasticsearch" : cluster.product,
    license: {
      type: license.type,
      status: license.status,
      source: "elastic-license",
    },
  };
}

function parseResolveIndexMetadata(bodyText: string) {
  const value = parseJsonValue(bodyText);
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }

  const record = value as Record<string, unknown>;
  const indices = Array.isArray(record.indices)
    ? record.indices
        .map((item) =>
          item && typeof item === "object" && !Array.isArray(item) && typeof (item as Record<string, unknown>).name === "string"
            ? (item as Record<string, unknown>).name as string
            : null,
        )
        .filter((item): item is string => Boolean(item))
    : [];
  const aliases = Array.isArray(record.aliases)
    ? record.aliases
        .map((item) =>
          item && typeof item === "object" && !Array.isArray(item) && typeof (item as Record<string, unknown>).name === "string"
            ? (item as Record<string, unknown>).name as string
            : null,
        )
        .filter((item): item is string => Boolean(item))
    : [];

  const aliasToIndices: Record<string, string[]> = {};
  if (Array.isArray(record.aliases)) {
    record.aliases.forEach((item) => {
      if (!item || typeof item !== "object" || Array.isArray(item)) {
        return;
      }
      const aliasRecord = item as Record<string, unknown>;
      const aliasName = typeof aliasRecord.name === "string" ? aliasRecord.name : null;
      if (!aliasName) {
        return;
      }
      const targetIndices = Array.isArray(aliasRecord.indices)
        ? (aliasRecord.indices as unknown[]).filter(
            (entry): entry is string => typeof entry === "string" && entry.length > 0,
          )
        : [];
      if (targetIndices.length === 0) {
        return;
      }
      aliasToIndices[aliasName] = deduplicateSorted(targetIndices);
    });
  }

  return {
    indices: deduplicateSorted(indices),
    aliases: deduplicateSorted(aliases),
    fields: [],
    fieldsByIndex: {},
    aliasToIndices,
    cluster: defaultSearchClusterMetadata(),
  } satisfies SearchMetadataResult;
}

function parseAliasesDocument(bodyText: string) {
  const value = parseJsonValue(bodyText);
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return null;
  }

  const record = value as Record<string, unknown>;
  const indices: string[] = [];
  const aliases: string[] = [];
  const aliasToIndicesSet: Record<string, Set<string>> = {};

  Object.entries(record).forEach(([indexName, entry]) => {
    if (!indexName.startsWith("_")) {
      indices.push(indexName);
    }

    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      return;
    }

    const aliasRecord = (entry as Record<string, unknown>).aliases;
    if (!aliasRecord || typeof aliasRecord !== "object" || Array.isArray(aliasRecord)) {
      return;
    }

    Object.keys(aliasRecord as Record<string, unknown>).forEach((aliasName) => {
      aliases.push(aliasName);
      if (!indexName.startsWith("_")) {
        (aliasToIndicesSet[aliasName] ??= new Set()).add(indexName);
      }
    });
  });

  const aliasToIndices: Record<string, string[]> = {};
  Object.entries(aliasToIndicesSet).forEach(([aliasName, set]) => {
    aliasToIndices[aliasName] = deduplicateSorted([...set]);
  });

  return {
    indices: deduplicateSorted(indices),
    aliases: deduplicateSorted(aliases),
    fields: [],
    fieldsByIndex: {},
    aliasToIndices,
    cluster: defaultSearchClusterMetadata(),
  } satisfies SearchMetadataResult;
}

function parseMappingFields(bodyText: string) {
  const value = parseJsonValue(bodyText);
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return { fields: [] as string[], fieldsByIndex: {} as Record<string, string[]> };
  }
  return {
    fields: flattenMappingFields(value),
    fieldsByIndex: flattenMappingFieldsByIndex(value),
  };
}

function parseCatColumn(bodyText: string, columnName: string) {
  const value = parseJsonValue(bodyText);
  if (!Array.isArray(value)) {
    return null;
  }

  return deduplicateSorted(
    value
      .map((item) =>
        item && typeof item === "object" && !Array.isArray(item) && typeof (item as Record<string, unknown>)[columnName] === "string"
          ? ((item as Record<string, unknown>)[columnName] as string)
          : null,
      )
      .filter((item): item is string => Boolean(item)),
  );
}

function buildSearchMetadataError(attempts: SearchMetadataAttempt[]) {
  const firstForbidden = attempts.find(({ snapshot }) => snapshot.status === 403);
  if (firstForbidden) {
    return "当前账号没有读取索引元数据或 alias 元数据的权限。";
  }

  const firstUnauthorized = attempts.find(({ snapshot }) => snapshot.status === 401);
  if (firstUnauthorized) {
    return "读取索引元数据失败，当前连接认证已失效。";
  }

  const firstNetworkFailure = attempts.find(({ snapshot }) => snapshot.status === 0);
  if (firstNetworkFailure) {
    return extractServerMessage(firstNetworkFailure.snapshot, firstNetworkFailure.bodyText) ?? "读取索引元数据失败，请检查网络、地址和证书配置。";
  }

  const firstDetailedMessage = attempts
    .map(({ snapshot, bodyText }) => extractServerMessage(snapshot, bodyText))
    .find((message) => Boolean(message));

  if (firstDetailedMessage) {
    return `读取索引元数据失败：${firstDetailedMessage}`;
  }

  return "无法读取当前连接的索引元数据。";
}

function buildSearchMetadataDiagnostics(attempts: SearchMetadataAttempt[]) {
  return attempts.flatMap(({ probe, snapshot }) => {
    const lines = [`探测 ${probe.label} ${probe.path} -> ${snapshot.status || "FAILED"} ${snapshot.statusText}`];
    const summary = getResponseErrorMessage(snapshot, "");
    if (summary && !isGenericFailureMessage(summary)) {
      lines.push(`错误摘要：${summary}`);
    }
    if (snapshot.diagnostics.length > 0) {
      lines.push(...snapshot.diagnostics);
    }
    return lines;
  });
}

function buildServerStatusError(attempts: ServerStatusAttempt[]) {
  const firstForbidden = attempts.find(({ snapshot }) => snapshot.status === 403);
  if (firstForbidden) {
    return "当前账号没有读取集群状态或索引状态的权限。";
  }

  const firstUnauthorized = attempts.find(({ snapshot }) => snapshot.status === 401);
  if (firstUnauthorized) {
    return "读取服务器状态失败，当前连接认证已失效。";
  }

  const firstNetworkFailure = attempts.find(({ snapshot }) => snapshot.status === 0);
  if (firstNetworkFailure) {
    return extractServerMessage(firstNetworkFailure.snapshot, firstNetworkFailure.bodyText) ?? "读取服务器状态失败，请检查网络、地址和证书配置。";
  }

  const firstDetailedMessage = attempts
    .map(({ snapshot, bodyText }) => extractServerMessage(snapshot, bodyText))
    .find((message) => Boolean(message));

  if (firstDetailedMessage) {
    return `读取服务器状态失败：${firstDetailedMessage}`;
  }

  return "无法读取当前连接的服务器状态。";
}

function buildServerStatusDiagnostics(attempts: ServerStatusAttempt[]) {
  return attempts.flatMap(({ probe, snapshot }) => {
    const lines = [`探测 ${probe.label} ${probe.path} -> ${snapshot.status || "FAILED"} ${snapshot.statusText}`];
    const summary = getResponseErrorMessage(snapshot, "");
    if (summary && !isGenericFailureMessage(summary)) {
      lines.push(`错误摘要：${summary}`);
    }
    if (snapshot.diagnostics.length > 0) {
      lines.push(...snapshot.diagnostics);
    }
    return lines;
  });
}

async function executeConsoleRequestRaw(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  parsed: ParsedConsoleRequest,
  sshTunnelOverride: SshTunnelConfig | null | undefined,
  readMode: "full" | "preview",
  previewBytes?: number,
  signal?: AbortSignal,
) {
  checkRequestAbort(signal);
  const startedAt = performance.now();
  const executedAt = new Date().toISOString();
  const sshTunnel = sshTunnelOverride ?? connection.sshTunnel ?? null;
  if (connection.sshProfileId && !sshTunnel) {
    throw new Error("此连接关联的 SSH 主机不可用，请在连接页检查配置。");
  }
  const normalizedConnection = normalizeConnectionProfileSecurity(connection);
  const authSecret = resolveAuthSecret(normalizedConnection, credentials);

  try {
    if (sshTunnel?.terminalSshConnectionId) {
      const response = await executeTerminalSshHttpRequest({
        terminalSshConnectionId: sshTunnel.terminalSshConnectionId,
        baseUrl: normalizeBaseUrl(connection.baseUrl),
        url: resolveRequestUrl(connection.baseUrl, parsed.path),
        method: parsed.method,
        auth: normalizedConnection.auth,
        username: normalizedConnection.username,
        password: credentials.password,
        authSecret,
        bodyText: parsed.bodyText,
        contentType: parsed.contentType,
        insecureTls: isInsecureTls(normalizedConnection),
        tls: normalizedConnection.tls,
        readMode,
        previewBytes,
      }, signal);

      return {
        response,
        durationMs: Math.round(performance.now() - startedAt),
        executedAt,
      };
    }

    if (sshTunnel) {
      const response = await executeSshHttpRequest({
        baseUrl: normalizeBaseUrl(connection.baseUrl),
        url: resolveRequestUrl(connection.baseUrl, parsed.path),
        method: parsed.method,
        auth: normalizedConnection.auth,
        username: normalizedConnection.username,
        password: credentials.password,
        authSecret,
        bodyText: parsed.bodyText,
        contentType: parsed.contentType,
        insecureTls: isInsecureTls(normalizedConnection),
        tls: normalizedConnection.tls,
        sshTunnel,
        sshSecret: credentials.sshSecret ?? null,
        readMode,
        previewBytes,
      }, signal);

      return {
        response,
        durationMs: Math.round(performance.now() - startedAt),
        executedAt,
      };
    }

    const response = await executeEsHttpRequest({
      baseUrl: normalizeBaseUrl(connection.baseUrl),
      url: resolveRequestUrl(connection.baseUrl, parsed.path),
      method: parsed.method,
      auth: normalizedConnection.auth,
      username: normalizedConnection.username,
      password: credentials.password,
      authSecret,
      bodyText: parsed.bodyText,
      contentType: parsed.contentType,
      insecureTls: isInsecureTls(normalizedConnection),
      tls: normalizedConnection.tls,
      readMode,
      previewBytes,
    });

    return {
      response: {
        ok: response.ok,
        status: response.status,
        statusText: response.statusText,
        bodyText: response.bodyText,
        totalBytes: response.totalBytes,
        truncated: response.truncated,
        errorMessage: response.errorMessage,
        diagnostics: response.diagnostics ?? [],
      },
      durationMs: Math.round(performance.now() - startedAt),
      executedAt,
    };
  } catch (error) {
    if (isRequestAbort(error)) throw error;
    const message = extractUnknownErrorMessage(error, "请求失败");
    return {
      response: {
        ok: false,
        status: 0,
        statusText: "REQUEST_FAILED",
        bodyText: message,
        errorMessage: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
      },
      durationMs: Math.round(performance.now() - startedAt),
      executedAt,
    };
  }
}

export async function executeConsoleRequest(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  parsed: ParsedConsoleRequest,
  sshTunnelOverride?: SshTunnelConfig | null,
  options?: { responsePreviewBytes?: number; signal?: AbortSignal },
) {
  const result = await executeConsoleRequestRaw(connection, credentials, parsed, sshTunnelOverride,
    "preview", normalizeResponsePreviewBytes(options?.responsePreviewBytes), options?.signal);
  return buildSnapshot(result.response, result.durationMs, result.executedAt, options?.responsePreviewBytes);
}

export async function executeAdminOperation(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  operation: AdminOperation,
  sshTunnelOverride?: SshTunnelConfig | null,
): Promise<AdminExecutionResult> {
  const result = await executeConsoleRequestRaw(
    connection,
    credentials,
    {
      method: operation.method,
      path: operation.path,
      bodyText: operation.bodyText,
      bodyJson: null,
      bodyKind: operation.bodyText ? "json" : "empty",
      contentType: operation.bodyText ? "application/json" : null,
    },
    sshTunnelOverride,
    "full",
  );

  return {
    operation,
    ok: result.response.ok,
    status: result.response.status,
    statusText: result.response.statusText,
    durationMs: result.durationMs,
    executedAt: result.executedAt,
    bodyText: result.response.bodyText,
    diagnostics: result.response.diagnostics ?? [],
  };
}

export async function fetchClusterOverview(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  sshTunnelOverride?: SshTunnelConfig | null,
): Promise<ClusterOverviewSnapshot> {
  const clusterAttempt = await runServerStatusProbe(
    connection,
    credentials,
    {
      path: "/_cluster/health?level=indices",
      label: "集群健康",
    },
    sshTunnelOverride,
  );
  if (!clusterAttempt.snapshot.ok) {
    throw new DetailedError(
      buildServerStatusError([clusterAttempt]),
      buildServerStatusDiagnostics([clusterAttempt]),
    );
  }

  return buildClusterOverview({
    clusterHealthText: clusterAttempt.bodyText,
    fetchedAt: new Date().toISOString(),
  });
}

export async function fetchIndicesStatus(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  sshTunnelOverride?: SshTunnelConfig | null,
): Promise<IndicesStatusSnapshot> {
  const indicesAttempt = await runServerStatusProbe(
    connection,
    credentials,
    {
      path: "/_cat/indices?format=json&bytes=b&expand_wildcards=all&h=health,status,index,pri,rep,docs.count,docs.deleted,store.size,pri.store.size",
      label: "索引状态",
    },
    sshTunnelOverride,
  );
  if (!indicesAttempt.snapshot.ok) {
    throw new DetailedError(
      buildServerStatusError([indicesAttempt]),
      buildServerStatusDiagnostics([indicesAttempt]),
    );
  }

  return buildIndicesStatus({
    indicesText: indicesAttempt.bodyText,
    fetchedAt: new Date().toISOString(),
  });
}

export async function fetchOperationsStatus(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  sshTunnelOverride?: SshTunnelConfig | null,
): Promise<OperationsStatusSnapshot> {
  const nodesStatsAttempt = await runServerStatusProbe(
    connection,
    credentials,
    {
      path: "/_nodes/stats/os,jvm,fs,thread_pool,breaker,indices/indexing,search,merge,refresh,segments",
      label: "节点运维指标",
    },
    sshTunnelOverride,
  );

  return buildOperationsStatus({
    nodesStatsText: nodesStatsAttempt.snapshot.ok ? nodesStatsAttempt.bodyText : null,
    nodesStatsDiagnostics: nodesStatsAttempt.snapshot.ok ? [] : buildServerStatusDiagnostics([nodesStatsAttempt]),
    fetchedAt: new Date().toISOString(),
  });
}

async function runSearchMetadataProbe(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  probe: SearchMetadataProbe,
  sshTunnelOverride?: SshTunnelConfig | null,
) {
  const result = await executeConsoleRequestRaw(
    connection,
    credentials,
    {
      method: "GET",
      path: probe.path,
      bodyText: "",
      bodyJson: null,
      bodyKind: "empty",
      contentType: null,
    },
    sshTunnelOverride,
    "full",
  );
  const snapshot = buildSnapshot(result.response, result.durationMs, result.executedAt);

  return { probe, snapshot, bodyText: result.response.bodyText } satisfies SearchMetadataAttempt;
}

async function runServerStatusProbe(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  probe: ServerStatusProbe,
  sshTunnelOverride?: SshTunnelConfig | null,
) {
  const result = await executeConsoleRequestRaw(
    connection,
    credentials,
    {
      method: "GET",
      path: probe.path,
      bodyText: "",
      bodyJson: null,
      bodyKind: "empty",
      contentType: null,
    },
    sshTunnelOverride,
    "full",
  );
  const snapshot = buildSnapshot(result.response, result.durationMs, result.executedAt);

  return { probe, snapshot, bodyText: result.response.bodyText } satisfies ServerStatusAttempt;
}

export async function fetchConnectionSearchMetadata(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  sshTunnelOverride?: SshTunnelConfig | null,
) {
  const indices = new Set<string>();
  const aliases = new Set<string>();
  const fields = new Set<string>();
  const fieldsByIndex: Record<string, string[]> = {};
  const aliasToIndices: Record<string, string[]> = {};
  let cluster = defaultSearchClusterMetadata();
  const mergeAliasTargets = (entries: Record<string, string[]> | undefined) => {
    if (!entries) {
      return;
    }
    Object.entries(entries).forEach(([aliasName, targets]) => {
      const merged = new Set<string>(aliasToIndices[aliasName] ?? []);
      targets.forEach((item) => merged.add(item));
      aliasToIndices[aliasName] = deduplicateSorted([...merged]);
    });
  };
  const attempts: SearchMetadataAttempt[] = [];
  let successfulProbeCount = 0;

  const rootAttempt = await runSearchMetadataProbe(
    connection,
    credentials,
    {
      path: "/",
      label: "集群信息",
    },
    sshTunnelOverride,
  );
  attempts.push(rootAttempt);
  if (rootAttempt.snapshot.ok) {
    cluster = parseSearchClusterInfo(rootAttempt.bodyText);
  }

  if (cluster.product === "elasticsearch" || cluster.product === "unknown") {
    const licenseAttempt = await runSearchMetadataProbe(
      connection,
      credentials,
      {
        path: "/_license",
        label: "License 信息",
      },
      sshTunnelOverride,
    );
    attempts.push(licenseAttempt);
    if (licenseAttempt.snapshot.ok) {
      cluster = applyElasticLicenseInfo(cluster, parseElasticLicenseInfo(licenseAttempt.bodyText));
    } else {
      cluster = applyElasticLicenseInfo(cluster, null);
    }
  }

  const resolveAttempt = await runSearchMetadataProbe(
    connection,
    credentials,
    {
      path: "/_resolve/index/*?expand_wildcards=all&ignore_unavailable=true",
      label: "解析索引",
    },
    sshTunnelOverride,
  );
  attempts.push(resolveAttempt);
  if (resolveAttempt.snapshot.ok) {
    successfulProbeCount += 1;
    const resolved = parseResolveIndexMetadata(resolveAttempt.bodyText);
    resolved?.indices.forEach((item) => indices.add(item));
    resolved?.aliases.forEach((item) => aliases.add(item));
    mergeAliasTargets(resolved?.aliasToIndices);
  }

  if (indices.size === 0 || aliases.size === 0) {
    const aliasesAttempt = await runSearchMetadataProbe(
      connection,
      credentials,
      {
        path: "/_aliases",
        label: "别名文档",
      },
      sshTunnelOverride,
    );
    attempts.push(aliasesAttempt);
    if (aliasesAttempt.snapshot.ok) {
      successfulProbeCount += 1;
      const resolved = parseAliasesDocument(aliasesAttempt.bodyText);
      resolved?.indices.forEach((item) => indices.add(item));
      resolved?.aliases.forEach((item) => aliases.add(item));
      mergeAliasTargets(resolved?.aliasToIndices);
    }
  }

  if (indices.size === 0) {
    const indicesAttempt = await runSearchMetadataProbe(
      connection,
      credentials,
      {
        path: "/_cat/indices?format=json&h=index&expand_wildcards=all",
        label: "索引列表",
      },
      sshTunnelOverride,
    );
    attempts.push(indicesAttempt);
    if (indicesAttempt.snapshot.ok) {
      successfulProbeCount += 1;
      parseCatColumn(indicesAttempt.bodyText, "index")?.forEach((item) => indices.add(item));
    }
  }

  if (aliases.size === 0) {
    const catAliasesAttempt = await runSearchMetadataProbe(
      connection,
      credentials,
      {
        path: "/_cat/aliases?format=json&h=alias",
        label: "别名列表",
      },
      sshTunnelOverride,
    );
    attempts.push(catAliasesAttempt);
    if (catAliasesAttempt.snapshot.ok) {
      successfulProbeCount += 1;
      parseCatColumn(catAliasesAttempt.bodyText, "alias")?.forEach((item) => aliases.add(item));
    }
  }

  if (successfulProbeCount === 0) {
    throw new DetailedError(
      buildSearchMetadataError(attempts),
      buildSearchMetadataDiagnostics(attempts),
    );
  }

  return {
    indices: deduplicateSorted([...indices]),
    aliases: deduplicateSorted([...aliases]),
    fields: deduplicateSorted([...fields]),
    fieldsByIndex,
    aliasToIndices,
    cluster,
  } satisfies SearchMetadataResult;
}

export type IndexMappingFieldsResult = {
  requestedName: string;
  fieldsByIndex: Record<string, string[]>;
};

export type TargetMappingFieldsResult = {
  requestedNames: string[];
  fieldsByIndex: Record<string, string[]>;
};

export async function fetchTargetMappingFields(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  targets: string[],
  sshTunnelOverride?: SshTunnelConfig | null,
): Promise<TargetMappingFieldsResult> {
  const requestedNames = deduplicateSorted(targets.map((name) => name.trim()).filter(
    (name) => name && !name.startsWith("_") && !/[*?,/]/.test(name),
  ));
  const fieldsByIndex: Record<string, string[]> = {};
  const attempts: SearchMetadataAttempt[] = [];
  let nextBatch = 0;
  let succeeded = false;
  const batchCount = Math.ceil(requestedNames.length / 25);
  const worker = async () => {
    while (nextBatch < batchCount) {
      const batch = nextBatch++;
      const names = requestedNames.slice(batch * 25, (batch + 1) * 25);
      const attempt = await runSearchMetadataProbe(connection, credentials, {
        path: `/${names.map(encodeURIComponent).join(",")}/_mapping?ignore_unavailable=true&expand_wildcards=open`,
        label: `索引映射(${names.join(",")})`,
      }, sshTunnelOverride);
      attempts.push(attempt);
      if (attempt.snapshot.ok) {
        succeeded = true;
        Object.assign(fieldsByIndex, parseMappingFields(attempt.bodyText).fieldsByIndex);
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(2, batchCount) }, worker));
  if (batchCount > 0 && !succeeded) {
    throw new DetailedError("拉取目标索引的 mapping 失败", buildSearchMetadataDiagnostics(attempts));
  }
  return { requestedNames, fieldsByIndex };
}

export async function fetchIndexMappingFields(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  indexOrAlias: string,
  sshTunnelOverride?: SshTunnelConfig | null,
): Promise<IndexMappingFieldsResult> {
  const result = await fetchTargetMappingFields(connection, credentials, [indexOrAlias], sshTunnelOverride);
  return { requestedName: indexOrAlias.trim(), fieldsByIndex: result.fieldsByIndex };
}

export async function testConnection(
  profile: Pick<ConnectionProfile, "baseUrl" | "username" | "insecureTls"> &
    Partial<Pick<ConnectionProfile, "auth" | "tls" | "environment" | "readonly" | "sshProfileId">>,
  authSecret: string,
  sshSecret?: string | null,
  sshTunnel?: SshTunnelConfig | null,
) {
  const connection = normalizeConnectionProfileSecurity({
    id: "temporary",
    name: "temporary",
    baseUrl: normalizeBaseUrl(profile.baseUrl),
    username: profile.username,
    auth: profile.auth ?? { type: "basic" },
    tls: profile.tls ?? { mode: profile.insecureTls ? "insecure" : "default" },
    environment: profile.environment ?? "dev",
    readonly: profile.readonly ?? false,
    insecureTls: profile.insecureTls,
    sshProfileId: profile.sshProfileId ?? null,
    sshTunnel: sshTunnel ?? null,
    createdAt: new Date().toISOString(),
    updatedAt: new Date().toISOString(),
    lastUsedAt: new Date().toISOString(),
  } satisfies ConnectionProfile);

  const probes: ConnectionProbe[] = [
    { path: "/", label: "根信息", matches: isElasticsearchRootResponse },
    { path: "/_cluster/health", label: "集群健康", matches: isClusterHealthResponse },
    { path: "/_security/_authenticate", label: "认证信息", matches: isAuthenticateResponse },
  ];

  const attempts: ProbeAttempt[] = [];

  for (const probe of probes) {
    const attempt = await runConnectionProbe(connection, { password: authSecret, authSecret, sshSecret }, probe);
    attempts.push(attempt);

    if (attempt.snapshot.ok && probe.matches(attempt.bodyText)) {
      return attempt.snapshot;
    }
  }

  throw new DetailedError(buildConnectionError(connection.baseUrl, attempts), buildConnectionDiagnostics(attempts));
}

export function getSnapshotErrorDiagnostics(snapshot: ResponseSnapshot) {
  return snapshot.diagnostics;
}

export function getSnapshotErrorMessage(snapshot: ResponseSnapshot, fallback = "请求失败") {
  return getResponseErrorMessage(snapshot, fallback);
}

async function runConnectionProbe(
  connection: ConnectionProfile,
  credentials: RequestCredentials,
  probe: ConnectionProbe,
) {
  const result = await executeConsoleRequestRaw(connection, credentials, {
    method: "GET",
    path: probe.path,
    bodyText: "",
    bodyJson: null,
    bodyKind: "empty",
    contentType: null,
  }, undefined, "full");

  return {
    probe,
    snapshot: buildSnapshot(result.response, result.durationMs, result.executedAt),
    bodyText: result.response.bodyText,
  } satisfies ProbeAttempt;
}
