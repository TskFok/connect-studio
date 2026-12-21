import { commands, type Value } from '../../../ipc/bindings';
import type { ApixExportedModule } from './projectImportExport';
import type { HistoryItem, FavoriteItem, ProjectRow, ModuleRow, ApiEndpointRow, ProjectSearchResult } from '../types';

/**
 * 接口工作台数据层。SQL、结构升级与敏感字段加解密都在 Rust 中完成，
 * 前端只能调用固定命令，无法对 connect-studio.db 执行任意语句。
 */

/**
 * api_store 按 SQL 列名构造 `Map<String, Value>` 行返回，Rust 端没有静态行结构，
 * 行类型只能在此声明；命令名与参数仍由生成的绑定校验。
 */
function rows<T>(request: Promise<unknown>): Promise<T> {
  return request as Promise<T>;
}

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
  return rows(commands.apiGetHistory(protocol || null));
}

export async function clearHistory(): Promise<void> {
  await commands.apiDeleteHistory(null);
}

export async function deleteHistoryById(id: number): Promise<void> {
  await commands.apiDeleteHistory(id);
}

export function getHistoryById(id: number): Promise<HistoryItem | null> {
  return rows(commands.apiGetHistoryItem(id));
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
  return rows(commands.apiGetFavorites(protocol || null));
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
  return rows(commands.apiGetFavorite(id));
}

// --- Projects / modules / api_endpoints ---

export function listProjects(): Promise<ProjectRow[]> {
  return rows(commands.apiListProjects());
}

export function getProject(id: number): Promise<ProjectRow | null> {
  return rows(commands.apiGetProject(id));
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
  return rows(commands.apiListModules(ids));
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
  return rows(commands.apiListEndpoints(ids));
}

export function getEndpoint(id: number): Promise<ApiEndpointRow | null> {
  return rows(commands.apiGetEndpoint(id));
}

export function getModuleById(id: number): Promise<ModuleRow | null> {
  return rows(commands.apiGetModule(id));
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
  // 模块树按 JSON 原样交给 Rust 解析。
  return commands.apiImportProject({ ...project, target, modules: modules as unknown as Value[] });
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

interface ProjectSearchDbRow {
  kind: 'project' | 'module' | 'endpoint';
  project_id: number;
  project_name: string;
  module_id?: number | null;
  module_name?: string | null;
  endpoint_id?: number | null;
  endpoint_name?: string | null;
  protocol?: string | null;
  method?: string | null;
  url?: string | null;
  match_text?: string | null;
}

export async function searchProjectTree(keyword: string): Promise<ProjectSearchResult[]> {
  const q = keyword.trim();
  if (!q) return [];
  const found = await rows<ProjectSearchDbRow[]>(commands.apiSearchProjectTree(q));
  return found.map((row) => ({
    kind: row.kind,
    projectId: row.project_id,
    projectName: row.project_name,
    moduleId: row.module_id ?? null,
    moduleName: row.module_name ?? null,
    endpointId: row.endpoint_id ?? null,
    endpointName: row.endpoint_name ?? null,
    protocol: (row.protocol as ProjectSearchResult['protocol']) ?? null,
    method: row.method ?? null,
    url: row.url ?? null,
    matchText: row.match_text ?? null,
  }));
}
