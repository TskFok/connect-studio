import { enqueueRequestWrite } from '../lib/requestPersistence';
import { useCallback, useRef } from 'react';
import { useRequestStore } from '../stores/requestStore';
import { currentResponseSignal, useResponseStore } from '../stores/responseStore';
import { useSettingsStore } from '../stores/settingsStore';
import { mergeHeaderRecords } from '../lib/projectMerge';
import { type HttpResponse, cancelHttpRequest, sendHttpRequest, buildResolvedUrl, encodeFormFields } from '../lib/http';
import { addHistory, updateHistory } from '../lib/db';
import {
  persistProjectEndpointIfNeeded,
  persistProjectHttpResponseIfNeeded,
} from '../lib/persistProjectEndpoint';
import { persistFavoriteDraftIfNeeded, resolveRemarkForHistoryPersistence } from '../lib/historyFavoritePersist';
import { appendErrorLog } from '../lib/errorLog';
import { readRequestFile } from '../lib/localFiles';
import type { BodyFormField, BodyType, HttpMethod } from '../types';

interface HttpRequestSnapshot {
  method: HttpMethod;
  url: string;
  bodyType: BodyType;
  rawType: string;
  endpointRemark: string;
  currentHistoryId: number | null;
  currentFavoriteId: number | null;
  suppressPersistToProject: boolean;
  currentProjectId: number | null;
  currentModuleId: number | null;
  currentEndpointId: number | null;
  headersForStorage: string;
  paramsForStorage: string;
  bodyForStorage: string;
  config: string;
  view: AbortSignal;
}

function isSnapshotStillSelected(
  snapshot: HttpRequestSnapshot,
  selectedEndpointId: number | null
): boolean {
  const current = useRequestStore.getState();
  return (
    !snapshot.view.aborted &&
    current.protocol === 'http' &&
    current.bodyType === snapshot.bodyType &&
    current.rawType === snapshot.rawType &&
    current.getHeadersForStorage() === snapshot.headersForStorage &&
    current.getParamsForStorage() === snapshot.paramsForStorage &&
    current.getBodyForStorage() === snapshot.bodyForStorage &&
    JSON.stringify(current.projectGlobalConfig) === snapshot.config &&
    current.method === snapshot.method &&
    current.url === snapshot.url &&
    current.currentHistoryId === snapshot.currentHistoryId &&
    current.currentFavoriteId === snapshot.currentFavoriteId &&
    current.suppressPersistToProject === snapshot.suppressPersistToProject &&
    current.currentProjectId === snapshot.currentProjectId &&
    current.currentModuleId === snapshot.currentModuleId &&
    current.currentEndpointId === selectedEndpointId
  );
}

function getFieldFiles(field: {
  type?: string;
  filePath?: string;
  value?: string;
  files?: Array<{ path: string; name: string }>;
}): Array<{ path: string; name: string }> {
  if (field.type !== 'file') return [];
  if (field.files?.length) return field.files;
  if (field.filePath) return [{ path: field.filePath, name: field.value || field.filePath.replace(/^.*[/\\]/, '') }];
  return [];
}

async function buildFormDataBodyFrom(
  bodyFormFields: BodyFormField[],
  method: HttpMethod
): Promise<FormData | undefined> {
  if (method === 'GET' || method === 'HEAD') return undefined;

  const form = new FormData();
  for (const field of bodyFormFields.filter((f) => f.enabled !== false)) {
    if (!field.key.trim()) continue;
    const files = getFieldFiles(field);
    if (files.length > 0) {
      for (const { path, name } of files) {
        const bytes = await readRequestFile(path);
        const blob = new Blob([bytes], { type: 'application/octet-stream' });
        form.append(field.key.trim(), blob, name);
      }
    } else {
      form.append(field.key.trim(), field.value);
    }
  }
  return form;
}

function buildRequestBodyFrom(
  method: HttpMethod,
  bodyType: BodyType,
  bodyFormFields: BodyFormField[],
  body: string,
  binaryPath: string
): string | FormData | URLSearchParams | Uint8Array | undefined {
  if (method === 'GET' || method === 'HEAD') return undefined;

  if (bodyType === 'form-data') {
    const enabledFields = bodyFormFields.filter((f) => f.enabled !== false);
    const hasFile = enabledFields.some((f) => getFieldFiles(f).length > 0);
    if (hasFile) {
      return undefined;
    }
    const form = new FormData();
    enabledFields.forEach(({ key, value }) => {
      if (key.trim()) form.append(key.trim(), value);
    });
    return form;
  }

  if (bodyType === 'x-www-form-urlencoded') {
    return encodeFormFields(bodyFormFields);
  }

  if (bodyType === 'raw') {
    return body || undefined;
  }

  if (bodyType === 'binary' && binaryPath) {
    return undefined;
  }

  return undefined;
}

function getContentTypeForRaw(rawType: string): string {
  switch (rawType) {
    case 'json':
      return 'application/json';
    case 'xml':
      return 'application/xml';
    default:
      return 'text/plain';
  }
}

export function useHttpRequest() {
  const setHttpResponse = useResponseStore((s) => s.setHttpResponse);
  const refreshHistory = useResponseStore((s) => s.refreshHistory);
  const refreshFavorites = useResponseStore((s) => s.refreshFavorites);
  const latestRequestIdRef = useRef(0);
  const latestProjectRequestByEndpointRef = useRef(new Map<number, number>());
  const latestHistoryRequestByIdRef = useRef(new Map<number, number>());
  const latestFavoriteRequestByIdRef = useRef(new Map<number, number>());
  const active = useRef(new Map<string, AbortController>());
  const cancel = useCallback(async (options?: { all: boolean }) => {
    const requests = [...active.current];
    if (!requests.length) return;
    setHttpResponse({ loading: false, error: undefined });
    await Promise.all((options?.all ? requests : requests.slice(-1)).map(async ([id, controller]) => {
      active.current.delete(id);
      controller.abort();
      try {
        await cancelHttpRequest(id);
      } catch (err) {
        console.warn('无法通知 HTTP 客户端取消请求', err);
      }
    }));
  }, [setHttpResponse]);

  const send = useCallback(async () => {
    const requestState = useRequestStore.getState();
    const {
      method,
      url,
      bodyType,
      rawType,
    } = requestState;
    let resolvedUrl = url;
    let resolvedHeaders: Record<string, string> = {};

    if (!url.trim()) return;

    const resolved = requestState.getResolvedForSend();
    if (!resolved.url.trim()) return;

    const requestId = ++latestRequestIdRef.current;
    const operation = { id: crypto.randomUUID(), controller: new AbortController() };
    const { signal } = operation.controller;
    active.current.set(operation.id, operation.controller);
    const snapshot: HttpRequestSnapshot = {
      method,
      url,
      bodyType,
      rawType,
      endpointRemark: requestState.endpointRemark,
      currentHistoryId: requestState.currentHistoryId,
      currentFavoriteId: requestState.currentFavoriteId,
      suppressPersistToProject: requestState.suppressPersistToProject,
      currentProjectId: requestState.currentProjectId,
      currentModuleId: requestState.currentModuleId,
      currentEndpointId: requestState.currentEndpointId,
      headersForStorage: requestState.getHeadersForStorage(),
      paramsForStorage: requestState.getParamsForStorage(),
      bodyForStorage: requestState.getBodyForStorage(),
      config: JSON.stringify(requestState.projectGlobalConfig),
      view: currentResponseSignal(),
    };

    if (
      !snapshot.suppressPersistToProject &&
      snapshot.currentEndpointId != null
    ) {
      latestProjectRequestByEndpointRef.current.set(snapshot.currentEndpointId, requestId);
    }
    if (snapshot.currentHistoryId != null) {
      latestHistoryRequestByIdRef.current.set(snapshot.currentHistoryId, requestId);
    } else if (snapshot.currentFavoriteId != null) {
      latestFavoriteRequestByIdRef.current.set(snapshot.currentFavoriteId, requestId);
    }

    setHttpResponse({ loading: true, error: undefined });

    const responseEndpointId = await persistProjectEndpointIfNeeded();
    if (signal.aborted) return;
    const selectedEndpointId = responseEndpointId ?? snapshot.currentEndpointId;
    if (responseEndpointId != null) {
      const previousRequestId = latestProjectRequestByEndpointRef.current.get(responseEndpointId) ?? 0;
      if (requestId > previousRequestId) {
        latestProjectRequestByEndpointRef.current.set(responseEndpointId, requestId);
      }
    }

    const persistResult = (res?: HttpResponse) =>
      enqueueRequestWrite(async () => {
        if (res && responseEndpointId != null &&
            latestProjectRequestByEndpointRef.current.get(responseEndpointId) === requestId) {
          await persistProjectHttpResponseIfNeeded(responseEndpointId, res);
        }
        const { currentHistoryId, currentFavoriteId, endpointRemark } = snapshot;
        if (currentHistoryId != null && latestHistoryRequestByIdRef.current.get(currentHistoryId) !== requestId) return;
        if (currentHistoryId == null && currentFavoriteId != null &&
            latestFavoriteRequestByIdRef.current.get(currentFavoriteId) === requestId) {
          await persistFavoriteDraftIfNeeded(currentFavoriteId, {
            url, protocol: 'http', method,
            headers: snapshot.headersForStorage,
            params: snapshot.paramsForStorage,
            body: snapshot.bodyForStorage,
            endpointRemark,
          }, refreshFavorites);
        }
        const remark = await resolveRemarkForHistoryPersistence(currentHistoryId, endpointRemark);
        const args = [
          'http', method, url, snapshot.headersForStorage, snapshot.paramsForStorage, snapshot.bodyForStorage,
          res?.status, res?.timeMs, res && JSON.stringify(res.headers), res?.body, remark,
        ] as const;
        if (currentHistoryId != null) await updateHistory(currentHistoryId, ...args);
        else await addHistory(...args);
        refreshHistory();
      }, undefined);

    try {
      const headers = bodyType === 'raw' && resolved.body && method !== 'GET' && method !== 'HEAD'
        ? mergeHeaderRecords({ 'Content-Type': getContentTypeForRaw(rawType) }, resolved.headers)
        : resolved.headers;
      const fullUrl = buildResolvedUrl(resolved);
      const ignoreTlsCertificateErrors =
        useSettingsStore.getState().ignoreTlsCertificateErrors;
      resolvedUrl = fullUrl;
      resolvedHeaders = headers;

      let requestBody: string | FormData | URLSearchParams | Uint8Array | undefined;

      if (bodyType === 'binary' && resolved.binaryPath) {
        const bytes = await readRequestFile(resolved.binaryPath);
        requestBody = bytes;
      } else if (bodyType === 'form-data') {
        const hasFileField = resolved.bodyFormFields.some(
          (f) => f.enabled !== false && getFieldFiles(f).length > 0
        );
        requestBody = hasFileField
          ? await buildFormDataBodyFrom(resolved.bodyFormFields, method)
          : buildRequestBodyFrom(method, bodyType, resolved.bodyFormFields, resolved.body, resolved.binaryPath);
      } else {
        requestBody = buildRequestBodyFrom(
          method,
          bodyType,
          resolved.bodyFormFields,
          resolved.body,
          resolved.binaryPath
        );
      }

      if (signal.aborted) return;
      const res = await sendHttpRequest({
        requestId: operation.id,
        signal,
        method,
        url: fullUrl,
        headers,
        body: requestBody,
        ignoreTlsCertificateErrors,
      });
      if (signal.aborted) return;
      active.current.delete(operation.id);

      if (latestRequestIdRef.current === requestId) {
        if (isSnapshotStillSelected(snapshot, selectedEndpointId)) {
          setHttpResponse({
            status: res.status,
            statusText: res.statusText,
            headers: res.headers,
            body: res.body,
            timeMs: res.timeMs,
            truncated: res.truncated,
            sizeBytes: res.sizeBytes,
            bodyBase64: res.bodyBase64,
            loading: false,
          });
        } else {
          setHttpResponse({ loading: false });
        }
      }

      await persistResult(res);
    } catch (err) {
      active.current.delete(operation.id);
      if (signal.aborted) return;
      if (err === 'Request cancelled' || (err instanceof Error && err.message === 'Request cancelled')) {
        if (latestRequestIdRef.current === requestId) setHttpResponse({ loading: false });
        return;
      }
      appendErrorLog('http', err, {
        method,
        originalUrl: url,
        resolvedUrl,
        bodyType,
        rawType,
        headers: resolvedHeaders,
      });
      if (latestRequestIdRef.current === requestId) {
        if (isSnapshotStillSelected(snapshot, selectedEndpointId)) {
          setHttpResponse({
            loading: false,
            error: err instanceof Error ? err.message : String(err),
          });
        } else {
          setHttpResponse({ loading: false });
        }
      }
      await persistResult();
    }
  }, [setHttpResponse, refreshHistory, refreshFavorites]);

  return { send, cancel };
}
