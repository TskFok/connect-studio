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
import { probeEsConnection, sendEsRequest, type TauriHttpResponse } from "./tauri";
import type { EsConnectionInput_Deserialize as EsConnectionInput, EsProbe } from "../../../ipc/bindings";
import type { ConnectionProfile } from "../types/connections";
import type { ParsedConsoleRequest } from "./console-parser";
import type { ConnectionSearchClusterMetadata, ResponseSnapshot } from "../types/requests";
import type { AdminExecutionResult, AdminOperation } from "../types/admin";
import type {
  ClusterOverviewSnapshot,
  IndicesStatusSnapshot,
  OperationsStatusSnapshot,
} from "../types/status";
import { flattenMappingFields, flattenMappingFieldsByIndex } from "./console-autocomplete";
import { normalizeConnectionBaseUrl } from "./connection-url";

type ConnectionProbe = {
  id: EsProbe;
  path: string;
  label: string;
  matches: (bodyText: string) => boolean;
};

type ProbeAttempt = {
  probe: ConnectionProbe;
  snapshot: ResponseSnapshot;
  bodyText: string;
};

export function normalizeBaseUrl(baseUrl: string) {
  return ensureTrailingSlashless(normalizeConnectionBaseUrl(baseUrl));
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
  parsed: ParsedConsoleRequest,
  readMode: "full" | "preview",
  previewBytes?: number,
  signal?: AbortSignal,
) {
  checkRequestAbort(signal);
  const startedAt = performance.now();
  const executedAt = new Date().toISOString();
  let response: TauriHttpResponse;
  try {
    response = await sendEsRequest({
      connectionId: connection.id,
      method: parsed.method,
      path: parsed.path,
      bodyText: parsed.bodyText,
      contentType: parsed.contentType,
      readMode,
      previewBytes,
    }, connection.sshProfileId ? signal : undefined);
  } catch (error) {
    if (isRequestAbort(error)) throw error;
    const message = extractUnknownErrorMessage(error, "请求失败");
    response = {
      ok: false,
      status: 0,
      statusText: "REQUEST_FAILED",
      bodyText: message,
      errorMessage: message,
      diagnostics: extractUnknownErrorDiagnostics(error),
    };
  }
  return { response, durationMs: Math.round(performance.now() - startedAt), executedAt };
}

export async function executeConsoleRequest(
  connection: ConnectionProfile,
  parsed: ParsedConsoleRequest,
  options?: { responsePreviewBytes?: number; signal?: AbortSignal },
) {
  const result = await executeConsoleRequestRaw(connection, parsed, "preview", normalizeResponsePreviewBytes(options?.responsePreviewBytes), options?.signal);
  return buildSnapshot(result.response, result.durationMs, result.executedAt, options?.responsePreviewBytes);
}

export async function executeAdminOperation(
  connection: ConnectionProfile,
  operation: AdminOperation,
): Promise<AdminExecutionResult> {
  const result = await executeConsoleRequestRaw(
    connection,
    {
      method: operation.method,
      path: operation.path,
      bodyText: operation.bodyText,
      bodyJson: null,
      bodyKind: operation.bodyText ? "json" : "empty",
      contentType: operation.bodyText ? "application/json" : null,
    },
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
): Promise<ClusterOverviewSnapshot> {
  const clusterAttempt = await runServerStatusProbe(
    connection,
    {
      path: "/_cluster/health?level=indices",
      label: "集群健康",
    },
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
): Promise<IndicesStatusSnapshot> {
  const indicesAttempt = await runServerStatusProbe(
    connection,
    {
      path: "/_cat/indices?format=json&bytes=b&expand_wildcards=all&h=health,status,index,pri,rep,docs.count,docs.deleted,store.size,pri.store.size",
      label: "索引状态",
    },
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
): Promise<OperationsStatusSnapshot> {
  const nodesStatsAttempt = await runServerStatusProbe(
    connection,
    {
      path: "/_nodes/stats/os,jvm,fs,thread_pool,breaker,indices/indexing,search,merge,refresh,segments",
      label: "节点运维指标",
    },
  );

  return buildOperationsStatus({
    nodesStatsText: nodesStatsAttempt.snapshot.ok ? nodesStatsAttempt.bodyText : null,
    nodesStatsDiagnostics: nodesStatsAttempt.snapshot.ok ? [] : buildServerStatusDiagnostics([nodesStatsAttempt]),
    fetchedAt: new Date().toISOString(),
  });
}

async function runSearchMetadataProbe(
  connection: ConnectionProfile,
  probe: SearchMetadataProbe,
) {
  const result = await executeConsoleRequestRaw(
    connection,
    {
      method: "GET",
      path: probe.path,
      bodyText: "",
      bodyJson: null,
      bodyKind: "empty",
      contentType: null,
    },
    "full",
  );
  const snapshot = buildSnapshot(result.response, result.durationMs, result.executedAt);

  return { probe, snapshot, bodyText: result.response.bodyText } satisfies SearchMetadataAttempt;
}

async function runServerStatusProbe(
  connection: ConnectionProfile,
  probe: ServerStatusProbe,
) {
  const result = await executeConsoleRequestRaw(
    connection,
    {
      method: "GET",
      path: probe.path,
      bodyText: "",
      bodyJson: null,
      bodyKind: "empty",
      contentType: null,
    },
    "full",
  );
  const snapshot = buildSnapshot(result.response, result.durationMs, result.executedAt);

  return { probe, snapshot, bodyText: result.response.bodyText } satisfies ServerStatusAttempt;
}

export async function fetchConnectionSearchMetadata(
  connection: ConnectionProfile,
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
    {
      path: "/",
      label: "集群信息",
    },
  );
  attempts.push(rootAttempt);
  if (rootAttempt.snapshot.ok) {
    cluster = parseSearchClusterInfo(rootAttempt.bodyText);
  }

  if (cluster.product === "elasticsearch" || cluster.product === "unknown") {
    const licenseAttempt = await runSearchMetadataProbe(
      connection,
      {
        path: "/_license",
        label: "License 信息",
      },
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
    {
      path: "/_resolve/index/*?expand_wildcards=all&ignore_unavailable=true",
      label: "解析索引",
    },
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
      {
        path: "/_aliases",
        label: "别名文档",
      },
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
      {
        path: "/_cat/indices?format=json&h=index&expand_wildcards=all",
        label: "索引列表",
      },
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
      {
        path: "/_cat/aliases?format=json&h=alias",
        label: "别名列表",
      },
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
  targets: string[],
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
      const attempt = await runSearchMetadataProbe(connection, {
        path: `/${names.map(encodeURIComponent).join(",")}/_mapping?ignore_unavailable=true&expand_wildcards=open`,
        label: `索引映射(${names.join(",")})`,
      });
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
  indexOrAlias: string,
): Promise<IndexMappingFieldsResult> {
  const result = await fetchTargetMappingFields(connection, [indexOrAlias]);
  return { requestedName: indexOrAlias.trim(), fieldsByIndex: result.fieldsByIndex };
}

/** 依次请求几个只读接口，确认地址是可用的 Elasticsearch。设置有误时直接抛出 Rust 返回的原因。 */
export async function testConnection(input: EsConnectionInput) {
  const probes: ConnectionProbe[] = [
    { id: "root", path: "/", label: "根信息", matches: isElasticsearchRootResponse },
    { id: "health", path: "/_cluster/health", label: "集群健康", matches: isClusterHealthResponse },
    { id: "authenticate", path: "/_security/_authenticate", label: "认证信息", matches: isAuthenticateResponse },
  ];

  const attempts: ProbeAttempt[] = [];

  for (const probe of probes) {
    const startedAt = performance.now();
    const executedAt = new Date().toISOString();
    const response = await probeEsConnection(input, probe.id);
    const attempt = {
      probe,
      snapshot: buildSnapshot(response, Math.round(performance.now() - startedAt), executedAt),
      bodyText: response.bodyText,
    } satisfies ProbeAttempt;
    attempts.push(attempt);

    if (attempt.snapshot.ok && probe.matches(attempt.bodyText)) {
      return attempt.snapshot;
    }
  }

  throw new DetailedError(
    buildConnectionError(ensureTrailingSlashless(input.baseUrl.trim()), attempts),
    buildConnectionDiagnostics(attempts),
  );
}

export function getSnapshotErrorDiagnostics(snapshot: ResponseSnapshot) {
  return snapshot.diagnostics;
}

export function getSnapshotErrorMessage(snapshot: ResponseSnapshot, fallback = "请求失败") {
  return getResponseErrorMessage(snapshot, fallback);
}
