import { getProject, importProjectPayload, listEndpointsByModuleIds, listModules } from './db';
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

/** 将 OpenAPI 解析结果一次性交给数据库，新建或合并均使用同一批量写入路径。 */
async function importParsedProject(target: number | null, payload: ApixProjectExportFile) {
  try {
    return await importProjectPayload(target, {
      name: payload.project.name,
      global_config: normalizeProjectGlobalConfigForTransfer(payload.project.global_config),
    }, payload.modules);
  } catch (error) {
    throw new ProjectImportError(error instanceof Error ? error.message : String(error));
  }
}

export function importProjectAsNew(payload: ApixProjectExportFile): Promise<number> {
  return importParsedProject(null, payload);
}

export async function importProjectMergeInto(targetProjectId: number, payload: ApixProjectExportFile): Promise<void> {
  await importParsedProject(targetProjectId, payload);
}
