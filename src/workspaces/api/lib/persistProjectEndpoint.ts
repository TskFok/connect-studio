import { enqueueRequestWrite } from './requestPersistence';
import { useRequestStore } from '../stores/requestStore';
import { currentResponseSignal, useResponseStore } from '../stores/responseStore';
import { addApiEndpoint, updateApiEndpoint, updateApiEndpointResponse, getModuleById } from './db';

export interface PersistableHttpResponse {
  status: number;
  headers: Record<string, string>;
  body: string;
  timeMs?: number;
}

/**
 * HTTP 请求成功且发起时关联项目接口时，将响应写入固定的 api_endpoints 目标。
 */
export async function persistProjectHttpResponseIfNeeded(
  endpointId: number | null,
  response: PersistableHttpResponse
): Promise<void> {
  if (endpointId == null) return;
  try {
    await updateApiEndpointResponse(endpointId, {
      response_status: response.status,
      response_time_ms: response.timeMs ?? null,
      response_headers: JSON.stringify(response.headers),
      response_body: response.body,
    });
    useResponseStore.getState().refreshProjects();
  } catch (e) {
    console.error('persistProjectHttpResponseIfNeeded', e);
  }
}

/** 由 URL 推导接口显示名（新建接口时使用） */
export function defaultEndpointNameFromUrl(url: string): string {
  try {
    const u = new URL(url);
    const seg = u.pathname.split('/').filter(Boolean).pop();
    return seg || '未命名接口';
  } catch {
    return url.trim() ? url.trim().slice(0, 40) : '未命名接口';
  }
}

/** 发送保存接口时：有备注用备注作标题，否则用 URL 推导的默认名 */
export function resolveEndpointDisplayName(url: string, remark: string): string {
  const t = remark.trim();
  if (t) return t;
  return defaultEndpointNameFromUrl(url);
}

/** 更新历史记录时：有备注写备注，否则保留库中已有备注 */
export function resolveHistoryRemarkForUpdate(
  existingRemark: string | null | undefined,
  endpointRemark: string
): string | null {
  const t = endpointRemark.trim();
  if (t) return t;
  const e = (existingRemark ?? '').trim();
  return e || null;
}

/** 更新收藏时：有备注作为名称，否则保留原名，再否则 URL 默认名 */
export function resolveFavoriteNameForUpdate(
  existingName: string | null | undefined,
  url: string,
  endpointRemark: string
): string {
  const t = endpointRemark.trim();
  if (t) return t;
  const e = (existingName ?? '').trim();
  if (e) return e;
  return defaultEndpointNameFromUrl(url);
}

function endpointDefinition() {
  const s = useRequestStore.getState();
  const name = s.endpointRemark.trim();
  return {
    ...(name ? { name } : {}),
    protocol: s.protocol,
    method: s.protocol === 'http' ? s.method : null,
    url: s.url,
    headers: s.getHeadersForStorage(),
    params: s.getParamsForStorage(),
    body: s.getBodyForStorage(),
  };
}

/** 备份已暂停请求写队列。只更新明确绑定的已有接口，失败时阻止备份。 */
export async function flushSavedEndpointDraft() {
  const s = useRequestStore.getState();
  if (s.currentProjectId == null || s.currentModuleId == null || s.currentEndpointId == null ||
      s.suppressPersistToProject || s.currentHistoryId != null || s.currentFavoriteId != null) return;
  await updateApiEndpoint(s.currentEndpointId, endpointDefinition());
  useResponseStore.getState().refreshProjects();
}

/**
 * 若当前请求已关联模块（侧栏项目树），将当前表单写入 api_endpoints。
 * 已有 endpointId 则更新（不修改接口名称）；否则插入并回写 endpointId。
 */
export async function persistProjectEndpointIfNeeded(): Promise<number | null> {
  const s = useRequestStore.getState();
  const view = currentResponseSignal();
  const existingResponseEndpointId =
    !s.suppressPersistToProject && s.protocol === 'http'
      ? s.currentEndpointId
      : null;
  if (s.suppressPersistToProject) return null;
  const moduleId = s.currentModuleId;
  if (moduleId == null || !s.url.trim()) return existingResponseEndpointId;

  const definition = endpointDefinition();
  const { protocol, method, headers, params, body } = definition;
  const remark = s.endpointRemark;
  try {
    if (s.currentEndpointId != null) {
      const id = s.currentEndpointId;
      await enqueueRequestWrite(() => updateApiEndpoint(id, definition), undefined);
      return existingResponseEndpointId;
    } else {
      const name = resolveEndpointDisplayName(s.url, remark);
      const id = await enqueueRequestWrite(
        () => addApiEndpoint(moduleId, name, protocol, method, s.url, headers, params, body), null
      );
      if (id == null) return null;
      let projectId = s.currentProjectId;
      if (projectId == null) {
        const mod = await getModuleById(moduleId);
        projectId = mod?.project_id ?? null;
      }
      const current = useRequestStore.getState();
      const originalDraftStillSelected =
        !view.aborted &&
        current.currentProjectId === s.currentProjectId &&
        current.currentModuleId === moduleId &&
        current.currentEndpointId === s.currentEndpointId &&
        current.currentHistoryId === s.currentHistoryId &&
        current.currentFavoriteId === s.currentFavoriteId &&
        current.suppressPersistToProject === s.suppressPersistToProject &&
        current.protocol === protocol &&
        current.method === s.method &&
        current.url === s.url &&
        current.endpointRemark === remark &&
        current.getHeadersForStorage() === headers &&
        current.getParamsForStorage() === params &&
        current.getBodyForStorage() === body;
      if (projectId != null && originalDraftStillSelected) {
        useRequestStore.setState({
          mainWorkspace: 'request',
          currentProjectId: projectId,
          currentModuleId: moduleId,
          currentEndpointId: id,
          projectGlobalConfig: current.projectGlobalConfig ?? { headers: [], variables: [] },
          suppressPersistToProject: false,
          currentFavoriteId: null,
        });
        useResponseStore.getState().setPendingTreeExpand({ projectId, moduleId });
      }
      return protocol === 'http' ? id : null;
    }
  } catch (e) {
    console.error('persistProjectEndpointIfNeeded', e);
    return existingResponseEndpointId;
  } finally {
    useResponseStore.getState().refreshProjects();
  }
}
