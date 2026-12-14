import { invoke } from '@tauri-apps/api/core';
import { mergeHeaderRecords, type ResolvedForSend } from './projectMerge';
import type { HttpMethod } from '../types';

export interface HttpRequestOptions {
  requestId?: string;
  timeoutMs?: number;
  signal?: AbortSignal;
  method: HttpMethod;
  url: string;
  headers?: Record<string, string>;
  body?: string | FormData | URLSearchParams | Uint8Array;
  /** 是否跳过 TLS 证书校验，仅用于受信任的调试环境 */
  ignoreTlsCertificateErrors?: boolean;
}

export interface HttpResponse {
  status: number;
  statusText: string;
  headers: Record<string, string>;
  body: string;
  timeMs: number;
  truncated?: boolean;
  sizeBytes?: number;
  bodyBase64?: string;
}

interface RustHttpResponse {
  status: number;
  status_text: string;
  headers: Record<string, string>;
  body: string;
  time_ms: number;
  truncated: boolean;
  size_bytes: number;
  body_base64?: string;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const chunk = bytes.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...chunk);
  }
  return btoa(binary);
}

export async function sendHttpRequest(options: HttpRequestOptions): Promise<HttpResponse> {
  const { method, url, headers = {}, body, ignoreTlsCertificateErrors = false } = options;

  let cleanHeaders = mergeHeaderRecords({}, headers);

  let bodyBase64: string | undefined;
  if (body && method !== 'GET' && method !== 'HEAD') {
    if (typeof body === 'string') {
      bodyBase64 = bytesToBase64(new TextEncoder().encode(body));
    } else if (body instanceof URLSearchParams) {
      bodyBase64 = bytesToBase64(new TextEncoder().encode(body.toString()));
      cleanHeaders = mergeHeaderRecords({ 'Content-Type': 'application/x-www-form-urlencoded' }, cleanHeaders);
    } else if (body instanceof FormData) {
      // FormData 需要序列化为 multipart 原始字节，不能按文本解码，否则二进制文件会损坏。
      const req = new Request('http://localhost', { method: 'POST', body });
      const buf = await req.arrayBuffer();
      bodyBase64 = bytesToBase64(new Uint8Array(buf));
      const ct = req.headers.get('content-type');
      if (ct) cleanHeaders = mergeHeaderRecords(cleanHeaders, { 'Content-Type': ct });
    } else if (body instanceof Uint8Array) {
      bodyBase64 = bytesToBase64(body);
    }
  }

  options.signal?.throwIfAborted();
  const resp = await invoke<RustHttpResponse>('http_request', {
    payload: {
      request_id: options.requestId ?? crypto.randomUUID(),
      timeout_ms: options.timeoutMs,
      method,
      url,
      headers: cleanHeaders,
      body_base64: bodyBase64 ?? null,
      ignore_tls_certificate_errors: ignoreTlsCertificateErrors,
    },
  });

  return {
    status: resp.status,
    statusText: resp.status_text,
    headers: resp.headers,
    body: resp.body,
    timeMs: resp.time_ms,
    truncated: resp.truncated,
    sizeBytes: resp.size_bytes,
    bodyBase64: resp.body_base64,
  };
}

export function cancelHttpRequest(requestId: string): Promise<boolean> {
  return invoke('cancel_http_request', { requestId });
}

export function buildResolvedUrl(resolved: ResolvedForSend): string {
  return buildUrl(resolved.url, resolved.queryFields ?? resolved.queryParams);
}

export function encodeFormFields(fields: DisplayQueryField[]): URLSearchParams {
  const params = new URLSearchParams();
  for (const { key, value, enabled } of fields) {
    if (enabled !== false && key.trim()) params.append(key.trim(), value);
  }
  return params;
}

export function buildUrl(base: string, params: Record<string, string> | DisplayQueryField[]): string {
  const rows: DisplayQueryField[] = Array.isArray(params)
    ? params
    : Object.entries(params).map(([key, value]) => ({ key, value, queryEmptyShowsEquals: true }));
  const query = rows.filter(row => row.enabled !== false && row.key.trim()).map(row => {
    const pair = new URLSearchParams([[row.key.trim(), row.value]]).toString();
    return !row.value && !row.queryEmptyShowsEquals ? pair.slice(0, -1) : pair;
  }).join('&');
  if (!query) return base;
  const hash = base.indexOf('#');
  const path = hash < 0 ? base : base.slice(0, hash);
  const separator = !path.includes('?') ? '?' : /[?&]$/.test(path) ? '' : '&';
  return path + separator + query + (hash < 0 ? '' : base.slice(hash));
}

/** 地址栏保留方括号等可读字符，转义会改变下一次解析结果的分隔符。 */
function encodeForDisplay(s: string): string {
  return s.replace(/%/g, '%25').replace(/\+/g, '%2B').replace(/#/g, '%23').replace(/&/g, '%26').replace(/=/g, '%3D');
}

function decodeQueryPart(s: string): string {
  try {
    return decodeURIComponent(s.replace(/\+/g, ' '));
  } catch {
    return s;
  }
}

export interface DisplayQueryField {
  key: string;
  value: string;
  enabled?: boolean;
  queryEmptyShowsEquals?: boolean;
}

export interface BuildDisplayUrlFromQueryFieldsOptions {
  /** search 原始串在 ? 后以 & 结尾（如 ?a=1&），表示正在输入下一参数 */
  trailingAmpersand?: boolean;
}

/**
 * 用 Params 表行构建地址栏展示 URL（可区分 ?a 与 ?a=）。
 * Record 版 {@link buildDisplayUrl} 无此信息时空 value 仅输出 key。
 */
export function buildDisplayUrlFromQueryFields(
  base: string,
  fields: DisplayQueryField[],
  options?: BuildDisplayUrlFromQueryFieldsOptions
): string {
  const parts = fields
    .filter((f) => f.enabled !== false && f.key.trim())
    .map((f) => {
      const ek = encodeForDisplay(f.key.trim());
      const vv = f.value ?? '';
      if (!vv) {
        return f.queryEmptyShowsEquals ? `${ek}=` : ek;
      }
      return `${ek}=${encodeForDisplay(vv)}`;
    });
  let query = parts.join('&');
  const ta = options?.trailingAmpersand === true;
  if (ta) {
    query = query ? `${query}&` : '&';
  }
  if (!query) return base;
  if (base.includes('?')) {
    const sep = base.endsWith('?') || base.endsWith('&') ? '' : '&';
    return `${base}${sep}${query}`;
  }
  return `${base}?${query}`;
}

/** 构建用于地址栏展示的 URL，保留 [0] 等字符原样显示（无 Query 行标志时空 value 不带 =） */
export function buildDisplayUrl(base: string, params: Record<string, string>): string {
  const parts = Object.entries(params)
    .filter(([k]) => k.trim())
    .map(([k, v]) => {
      const ek = encodeForDisplay(k.trim());
      const vv = v ?? '';
      if (!vv) return ek;
      return `${ek}=${encodeForDisplay(vv)}`;
    });
  const query = parts.join('&');
  if (!query) return base;
  if (base.includes('?')) {
    const sep = base.endsWith('?') || base.endsWith('&') ? '' : '&';
    return `${base}${sep}${query}`;
  }
  return `${base}?${query}`;
}

export interface ParsedQueryPart {
  key: string;
  value: string;
  /** 原始片段为 `key=`（空值但带等号）时为 true */
  emptyValueHasTrailingEquals?: boolean;
}

export interface ParsedUrl {
  base: string;
  params: ParsedQueryPart[];
  /** 原始 ? 后片段以 & 结尾（忽略已拆进 params 的尾部空段） */
  trailingAmpersand?: boolean;
}

/** 从 `?a=1&b` 原始 search 解析，以区分 `?a` 与 `?a=`（URLSearchParams 无法区分） */
function parseSearchStringToParams(search: string): ParsedQueryPart[] {
  if (!search || search === '?') return [];
  const raw = search.startsWith('?') ? search.slice(1) : search;
  const out: ParsedQueryPart[] = [];
  for (const segment of raw.split('&')) {
    if (!segment) continue;
    const eq = segment.indexOf('=');
    if (eq === -1) {
      out.push({ key: decodeQueryPart(segment), value: '' });
      continue;
    }
    const key = decodeQueryPart(segment.slice(0, eq));
    const value = decodeQueryPart(segment.slice(eq + 1));
    const part: ParsedQueryPart = { key, value };
    if (value === '') {
      part.emptyValueHasTrailingEquals = true;
    }
    out.push(part);
  }
  return out;
}

/** 直接分离查询串，保留相对路径、变量占位符、根路径斜杠和正在输入的问号。 */
export function parseUrlToBaseAndParams(full: string): ParsedUrl {
  const path = full.trimEnd().split('#', 1)[0];
  const delimiter = path.indexOf('?');
  let base = delimiter < 0 ? path : path.slice(0, delimiter);
  if (/^[a-z][a-z\d+.-]*:\/\//i.test(base) && !base.includes('{{')) {
    try {
      const url = new URL(base);
      if (url.origin !== 'null') {
        base = url.origin + (url.pathname === '/' && !base.endsWith('/') ? '' : url.pathname);
      }
    } catch {
      // 保留正在输入的地址。
    }
  }
  if (delimiter < 0) return { base, params: [] };
  if (delimiter === path.length - 1) return { base: base + '?', params: [] };
  const search = path.slice(delimiter);
  return {
    base,
    params: parseSearchStringToParams(search),
    ...(search.endsWith('&') ? { trailingAmpersand: true } : {}),
  };
}
