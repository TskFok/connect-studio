import {
  addApiEndpoint,
  addModule,
  addProject,
  getProject,
  listEndpointsByModuleIds,
  listModules,
  listProjects,
  updateApiEndpoint,
  updateProject,
} from './db';
import { parseProjectGlobalConfig, serializeProjectGlobalConfig } from './projectMerge';

export const APIX_PROJECT_EXPORT_FORMAT = 'apix-project' as const;
export const APIX_PROJECT_EXPORT_VERSION = 1;

/** 导出文件中单条接口（无数据库 id） */
export interface ApixExportedEndpoint {
  name: string;
  protocol: string;
  method: string | null;
  url: string;
  headers: string;
  params: string | null;
  body: string | null;
  sort_order: number;
  response_status?: number | null;
  response_time_ms?: number | null;
  response_headers?: string | null;
  response_body?: string | null;
}

export interface ApixExportedModule {
  name: string;
  sort_order: number;
  endpoints: ApixExportedEndpoint[];
}

export interface ApixProjectExportFile {
  format: typeof APIX_PROJECT_EXPORT_FORMAT;
  version: number;
  exportedAt: number;
  project: {
    name: string;
    global_config: string;
  };
  modules: ApixExportedModule[];
}

function endpointToExported(row: {
  name: string;
  protocol: string;
  method: string | null;
  url: string;
  headers: string;
  params: string | null;
  body: string | null;
  sort_order: number;
  response_status?: number | null;
  response_time_ms?: number | null;
  response_headers?: string | null;
  response_body?: string | null;
}): ApixExportedEndpoint {
  return {
    name: row.name,
    protocol: row.protocol,
    method: row.method,
    url: row.url,
    headers: row.headers,
    params: row.params,
    body: row.body,
    sort_order: row.sort_order,
    response_status: row.response_status ?? null,
    response_time_ms: row.response_time_ms ?? null,
    response_headers: row.response_headers ?? null,
    response_body: row.response_body ?? null,
  };
}

export type BuildProjectExportOptions = {
  /** 要导出的模块 id；传空数组表示仅导出项目信息、不包含任何模块。未传或 undefined 表示导出全部模块 */
  moduleIds?: number[];
};

function normalizeProjectGlobalConfigForTransfer(globalConfig: string): string {
  return serializeProjectGlobalConfig(parseProjectGlobalConfig(globalConfig));
}

/** 构建可 JSON 序列化的项目导出对象 */
export async function buildProjectExportPayload(
  projectId: number,
  options?: BuildProjectExportOptions
): Promise<ApixProjectExportFile | null> {
  const proj = await getProject(projectId);
  if (!proj) return null;
  const modules = await listModules(projectId);
  let toExport = modules;
  if (options && options.moduleIds !== undefined) {
    const ids = options.moduleIds;
    if (ids.length === 0) {
      toExport = [];
    } else {
      const set = new Set(ids);
      toExport = modules.filter((m) => set.has(m.id));
    }
  }
  const modulesOut: ApixExportedModule[] = [];
  const endpointsByModule = await listEndpointsByModuleIds(toExport.map((m) => m.id));
  for (const m of toExport) {
    const eps = endpointsByModule[m.id] ?? [];
    modulesOut.push({
      name: m.name,
      sort_order: m.sort_order,
      endpoints: eps.map(endpointToExported),
    });
  }
  return {
    format: APIX_PROJECT_EXPORT_FORMAT,
    version: APIX_PROJECT_EXPORT_VERSION,
    exportedAt: Date.now(),
    project: {
      name: proj.name,
      global_config: normalizeProjectGlobalConfigForTransfer(proj.global_config),
    },
    modules: modulesOut,
  };
}

export class ProjectImportError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ProjectImportError';
  }
}

async function uniqueProjectName(base: string): Promise<string> {
  const all = await listProjects();
  const names = new Set(all.map((p) => p.name));
  if (!names.has(base)) return base;
  let i = 1;
  while (names.has(`${base} (${i})`)) i += 1;
  return `${base} (${i})`;
}

async function insertEndpoint(moduleId: number, ep: ApixExportedEndpoint): Promise<void> {
  const id = await addApiEndpoint(
    moduleId,
    ep.name,
    ep.protocol,
    ep.method,
    ep.url,
    ep.headers,
    ep.params,
    ep.body,
    ep.sort_order
  );
  if (id <= 0) return;
  const hasResponse =
    ep.response_status != null ||
    ep.response_time_ms != null ||
    (ep.response_headers != null && ep.response_headers.length > 0) ||
    (ep.response_body != null && ep.response_body.length > 0);
  if (hasResponse) {
    await updateApiEndpoint(id, {
      response_status: ep.response_status ?? null,
      response_time_ms: ep.response_time_ms ?? null,
      response_headers: ep.response_headers ?? null,
      response_body: ep.response_body ?? null,
    });
  }
}

/** 导入为新建项目，返回新项目 id */
export async function importProjectAsNew(payload: ApixProjectExportFile): Promise<number> {
  const name = await uniqueProjectName(payload.project.name);
  const projectId = await addProject(name);
  if (projectId <= 0) throw new ProjectImportError('创建项目失败');
  await updateProject(projectId, {
    global_config: normalizeProjectGlobalConfigForTransfer(payload.project.global_config),
  });
  for (const m of payload.modules) {
    const moduleId = await addModule(projectId, m.name, m.sort_order);
    if (moduleId <= 0) continue;
    for (const ep of m.endpoints) {
      await insertEndpoint(moduleId, ep);
    }
  }
  return projectId;
}

/** 合并到已有项目（追加模块与接口） */
export async function importProjectMergeInto(targetProjectId: number, payload: ApixProjectExportFile): Promise<void> {
  const proj = await getProject(targetProjectId);
  if (!proj) throw new ProjectImportError('目标项目不存在');
  for (const m of payload.modules) {
    const moduleId = await addModule(targetProjectId, m.name, m.sort_order);
    if (moduleId <= 0) continue;
    for (const ep of m.endpoints) {
      await insertEndpoint(moduleId, ep);
    }
  }
}
