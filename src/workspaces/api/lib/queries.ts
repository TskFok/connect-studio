// 接口工作台侧栏的数据读取。写入数据的一方调用 refresh*，正在显示的面板随之重新读取。
import { keepPreviousData, useQuery } from '@tanstack/react-query';
import { queryClient, refreshQueries } from '../../../lib/queryClient';
import type { ApiEndpointRow, ModuleRow, ProjectRow, Protocol } from '../types';
import { getFavorites, getHistory, listEndpointsByModuleIds, listModulesByProjectIds, listProjects } from './db';

const HISTORY = ['api', 'history'] as const;
const FAVORITES = ['api', 'favorites'] as const;
const PROJECT_TREE = ['api', 'project-tree'] as const;

/** 历史含完整响应正文，本机读取又很快，面板关闭后不保留缓存。 */
const gcTime = 0;

export interface ProjectTree {
  projects: ProjectRow[];
  modulesByProject: Record<number, ModuleRow[]>;
  endpointsByModule: Record<number, ApiEndpointRow[]>;
}

export const EMPTY_PROJECT_TREE: ProjectTree = { projects: [], modulesByProject: {}, endpointsByModule: {} };

/** 读取失败时记录原因；界面继续显示此前读到的数据。 */
function logged<T>(name: string, load: () => Promise<T>) {
  return () => load().catch((e: unknown) => {
    console.error(name, e);
    throw e;
  });
}

async function loadProjectTree(): Promise<ProjectTree> {
  const projects = await listProjects();
  const modulesByProject = await listModulesByProjectIds(projects.map((p) => p.id));
  const moduleIds = Object.values(modulesByProject).flat().map((m) => m.id);
  const endpointsByModule = await listEndpointsByModuleIds(moduleIds);
  return { projects, modulesByProject, endpointsByModule };
}

export function useHistoryQuery(protocol: Protocol) {
  return useQuery({
    queryKey: [...HISTORY, protocol],
    queryFn: () => getHistory(protocol),
    placeholderData: keepPreviousData,
    gcTime,
  }, queryClient);
}

export function useFavoritesQuery() {
  return useQuery({ queryKey: FAVORITES, queryFn: logged('getFavorites', getFavorites), gcTime }, queryClient);
}

export function useProjectTreeQuery() {
  return useQuery({ queryKey: PROJECT_TREE, queryFn: logged('loadProjectTree', loadProjectTree), gcTime }, queryClient);
}

export const refreshHistory = () => refreshQueries(HISTORY);
export const refreshFavorites = () => refreshQueries(FAVORITES);
export const refreshProjects = () => refreshQueries(PROJECT_TREE);

/** 拖动排序后立即显示新顺序，不等待写入。 */
export function updateProjectTree(updater: (tree: ProjectTree) => ProjectTree) {
  queryClient.setQueryData<ProjectTree>(PROJECT_TREE, (tree) => tree && updater(tree));
}

/** 覆盖导入时丢弃全部旧数据，重建的面板不会短暂显示它们。 */
export const discardApiQueries = () => queryClient.removeQueries({ queryKey: ['api'] });
