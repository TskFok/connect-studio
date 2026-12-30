import { commands } from '../../../ipc/bindings';
import type { ApixExportedModule } from './projectImportExport';
import type { HistoryItem, FavoriteItem, ProjectRow, ModuleRow, ApiEndpointRow, ProjectSearchResult } from '../types';

/**
 * 接口工作台数据层。SQL、结构升级与敏感字段加解密都在 Rust 中完成，
 * 前端只能调用固定命令，无法对 connect-studio.db 执行任意语句。
 */

let initialization: Promise<void> | null = null;

export function initDb(): Promise<void> {
  initialization ??= commands.apiInit().then(() => undefined, (error) => {
    initialization = null;
    throw error;
  });
  return initialization;
}

interface HistoryEntry {
  protocol: string;
  method: string | null;
  url: string;
  headers: string;
  params: string | null;
  body: string | null;
  responseStatus?: number;
  responseTimeMs?: number;
  responseHeaders?: string;
  responseBody?: string;
  remark?: string | null;
}

function historyEntry(
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null,
  responseStatus?: number,
  responseTimeMs?: number,
  responseHeaders?: string,
  responseBody?: string,
  remark?: string | null
): HistoryEntry {
  return {
    protocol, method, url, headers, params, body,
    responseStatus, responseTimeMs, responseHeaders, responseBody, remark: remark ?? null,
  };
}

export async function addHistory(...args: Parameters<typeof historyEntry>): Promise<void> {
  await commands.apiAddHistory(historyEntry(...args));
}

export async function updateHistory(id: number, ...args: Parameters<typeof historyEntry>): Promise<void> {
  await commands.apiUpdateHistory(id, historyEntry(...args));
}

export function getHistory(protocol?: string): Promise<HistoryItem[]> {
  return commands.apiGetHistory(protocol || null);
}

export async function clearHistory(): Promise<void> {
  await commands.apiDeleteHistory(null);
}

export async function deleteHistoryById(id: number): Promise<void> {
  await commands.apiDeleteHistory(id);
}

export function getHistoryById(id: number): Promise<HistoryItem | null> {
  return commands.apiGetHistoryItem(id);
}

export function addFavorite(
  name: string,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null
): Promise<number> {
  return commands.apiAddFavorite({ name, protocol, method, url, headers, params, body });
}

export function getFavorites(protocol?: string): Promise<FavoriteItem[]> {
  return commands.apiGetFavorites(protocol || null);
}

export async function updateFavorite(
  id: number,
  name: string,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null
): Promise<void> {
  await commands.apiUpdateFavorite(id, { name, protocol, method, url, headers, params, body });
}

export async function deleteFavorite(id: number): Promise<void> {
  await commands.apiDeleteFavorite(id);
}

export function getFavoriteById(id: number): Promise<FavoriteItem | null> {
  return commands.apiGetFavorite(id);
}

// --- Projects / modules / api_endpoints ---

export function listProjects(): Promise<ProjectRow[]> {
  return commands.apiListProjects();
}

export function getProject(id: number): Promise<ProjectRow | null> {
  return commands.apiGetProject(id);
}

export function addProject(name: string): Promise<number> {
  return commands.apiAddProject(name);
}

export async function updateProject(
  id: number,
  patch: { name?: string; global_config?: string; sort_order?: number }
): Promise<void> {
  await commands.apiUpdateProject(id, patch);
}

export async function deleteProject(id: number): Promise<void> {
  await commands.apiDeleteProject(id);
}

function uniqueIds(ids: number[]): number[] {
  return Array.from(new Set(ids.filter((id) => Number.isFinite(id))));
}

export async function listModules(projectId: number): Promise<ModuleRow[]> {
  return (await listModulesByProjectIds([projectId]))[projectId] ?? [];
}

export async function listModulesByProjectIds(projectIds: number[]): Promise<Record<number, ModuleRow[]>> {
  const ids = uniqueIds(projectIds);
  if (!ids.length) return {};
  return commands.apiListModules(ids);
}

export function addModule(projectId: number, name: string, sortOrderOverride?: number): Promise<number> {
  return commands.apiAddModule(projectId, name, sortOrderOverride ?? null);
}

export async function updateModule(
  id: number,
  patch: { name?: string; sort_order?: number }
): Promise<void> {
  await commands.apiUpdateModule(id, patch);
}

export async function deleteModule(id: number): Promise<void> {
  await commands.apiDeleteModule(id);
}

export async function listEndpoints(moduleId: number): Promise<ApiEndpointRow[]> {
  return (await listEndpointsByModuleIds([moduleId]))[moduleId] ?? [];
}

export async function listEndpointsByModuleIds(moduleIds: number[]): Promise<Record<number, ApiEndpointRow[]>> {
  const ids = uniqueIds(moduleIds);
  if (!ids.length) return {};
  return commands.apiListEndpoints(ids);
}

export function getEndpoint(id: number): Promise<ApiEndpointRow | null> {
  return commands.apiGetEndpoint(id);
}

export function getModuleById(id: number): Promise<ModuleRow | null> {
  return commands.apiGetModule(id);
}

export function addApiEndpoint(
  moduleId: number,
  name: string,
  protocol: string,
  method: string | null,
  url: string,
  headers: string,
  params: string | null,
  body: string | null,
  sortOrderOverride?: number
): Promise<number> {
  return commands.apiAddEndpoint({ moduleId, name, protocol, method, url, headers, params, body, sortOrder: sortOrderOverride ?? null });
}

const definitionColumns = ['name', 'protocol', 'method', 'url', 'headers', 'params', 'body', 'sort_order'] as const;
const responseColumns = ['response_status', 'response_time_ms', 'response_headers', 'response_body'] as const;

/** 显式 null 表示清空，undefined 字段不会序列化，Rust 端按白名单只写入出现的列。 */
async function writeEndpointColumns(id: number, patch: Partial<ApiEndpointRow>, response: boolean) {
  if (!Object.values(patch).some((value) => value !== undefined)) return;
  await commands.apiUpdateEndpoint(id, patch, response);
}

export function updateApiEndpoint(id: number, patch: Partial<Pick<ApiEndpointRow, typeof definitionColumns[number]>>) {
  return writeEndpointColumns(id, patch, false);
}

export function updateApiEndpointResponse(id: number, patch: Pick<ApiEndpointRow, typeof responseColumns[number]>) {
  return writeEndpointColumns(id, patch, true);
}

/** Rust 在单一事务中批量加密并插入整个 OpenAPI 项目。 */
export function importProjectPayload(
  target: number | null,
  project: { name: string; global_config: string },
  modules: ApixExportedModule[]
): Promise<number> {
  return commands.apiImportProject({ ...project, target, modules });
}

export async function deleteApiEndpoint(id: number): Promise<void> {
  await commands.apiDeleteEndpoint(id);
}

export function copyApiEndpoint(id: number, targetModuleId: number): Promise<number> {
  return commands.apiCopyEndpoint(id, targetModuleId);
}

export async function moveApiEndpoint(id: number, targetModuleId: number): Promise<void> {
  await commands.apiMoveEndpoint(id, targetModuleId);
}

export async function reorderModules(projectId: number, moduleIds: number[]): Promise<void> {
  if (!moduleIds.length) return;
  await commands.apiReorder(projectId, moduleIds, false);
}

export async function reorderEndpoints(moduleId: number, endpointIds: number[]): Promise<void> {
  if (!endpointIds.length) return;
  await commands.apiReorder(moduleId, endpointIds, true);
}

export async function searchProjectTree(keyword: string): Promise<ProjectSearchResult[]> {
  const q = keyword.trim();
  if (!q) return [];
  const found = await commands.apiSearchProjectTree(q);
  return found.map((row) => ({
    kind: row.kind,
    projectId: row.project_id,
    projectName: row.project_name,
    moduleId: row.module_id,
    moduleName: row.module_name,
    endpointId: row.endpoint_id,
    endpointName: row.endpoint_name,
    protocol: row.protocol,
    method: row.method,
    url: row.url,
    matchText: row.match_text,
  }));
}
