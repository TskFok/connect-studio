// 元数据请求身份、加载状态与 DDL 后回填：各切片共享的并发控制。
import { type OpenTabEntry } from "../databaseStoreState";
import { syncCurrentView } from "../databaseStoreView";
import {
  getMetadataRequestGeneration,
  getSqlCompletionConnectionRevision,
  invalidateSqlCompletion,
} from "../../utils/sqlCompletionInvalidation";
import { useDatabaseStore } from "../databaseStore";

// 标签对象同时作为请求身份：关闭后重开同名表不会接收旧请求的结果。
export const tableMetadataRequests = new WeakMap<
  OpenTabEntry,
  { generation: string; promise: Promise<void> }
>();

export const selectionRequests = new Map<string, object>();
export function beginSelection(connId: string): object {
  const request = {};
  selectionRequests.set(connId, request);
  return request;
}

// 断线生命周期独立于结构代次：并发成功 DDL 仍须负责新一代读取。
export const connectionLifetimes = new Map<string, object>();
export function connectionLifetime(connId: string): object {
  let lifetime = connectionLifetimes.get(connId);
  if (!lifetime) {
    lifetime = {};
    connectionLifetimes.set(connId, lifetime);
  }
  return lifetime;
}

export type MetadataLoading = "treeLoading" | "structureLoading";
export const loadingRequests: Record<MetadataLoading, Map<string, object>> = {
  treeLoading: new Map(),
  structureLoading: new Map(),
};
export function beginMetadataLoading(connId: string, kind: MetadataLoading): object {
  const request = {};
  loadingRequests[kind].set(connId, request);
  return request;
}
export function finishMetadataLoading(
  connId: string,
  kind: MetadataLoading,
  request: object
): void {
  if (loadingRequests[kind].get(connId) !== request) return;
  loadingRequests[kind].delete(connId);
  if (useDatabaseStore.getState().activeConnId === connId) {
    useDatabaseStore.setState(
      kind === "treeLoading"
        ? { treeLoading: false }
        : { structureLoading: false }
    );
  }
}

export type MetadataResource =
  | readonly ["databases"]
  | readonly ["tables", string]
  | readonly ["structure", string, string];
export const metadataReadOwners = new Map<string, Map<string, object>>();

/** 一个资源只允许最后登记的读取回填；不同表结构彼此不接管。 */
export function ownMetadataRead(
  connId: string,
  resources: readonly MetadataResource[]
): () => boolean {
  const owners = metadataReadOwners.get(connId) ?? new Map<string, object>();
  metadataReadOwners.set(connId, owners);
  const request = {};
  const keys = resources.map((resource) => JSON.stringify(resource));
  for (const key of keys) owners.set(key, request);
  return () =>
    keys.every((key) => metadataReadOwners.get(connId)?.get(key) === request);
}

export function discardMetadataResources(
  connId: string,
  resources: readonly MetadataResource[]
): void {
  useDatabaseStore.setState((current) => {
    const state = current.connectionStates[connId];
    if (!state) return current;
    const updated = {
      ...state,
      tables: { ...state.tables },
      tableStructures: { ...state.tableStructures },
    };
    for (const resource of resources) {
      if (resource[0] === "databases") updated.databases = [];
      if (resource[0] === "tables") delete updated.tables[resource[1]];
      if (resource[0] === "structure") {
        delete updated.tableStructures[`${resource[1]}|${resource[2]}`];
        if (
          state.selectedDatabase === resource[1] &&
          state.selectedTable === resource[2]
        )
          updated.tableStructure = null;
      }
    }
    return {
      connectionStates: { ...current.connectionStates, [connId]: updated },
      ...(current.activeConnId === connId ? syncCurrentView(updated) : {}),
    };
  });
}

export type ResourceOwnership = (resource: MetadataResource) => boolean;
export type SchemaMutation = {
  read: <T>(
    resources: readonly MetadataResource[],
    loader: (owns: ResourceOwnership) => Promise<T>,
    apply: (value: T, owns: ResourceOwnership) => void
  ) => Promise<void>;
};

export class MetadataRefreshRequiredError extends Error {}

/** 接管资源也接管更新责任：同一读取最多补读一次，提交与校验同步进行。 */
export function createMetadataRead(
  connId: string,
  scope: readonly string[] | undefined,
  resources: readonly MetadataResource[],
  relevant: ResourceOwnership = () => true,
  changedMessage = "元数据在读取期间再次变化，请刷新后重试"
) {
  const lifetime = connectionLifetime(connId);
  const revision = getSqlCompletionConnectionRevision(connId);
  const owners = new Map(
    resources.map((resource) => [
      JSON.stringify(resource),
      ownMetadataRead(connId, [resource]),
    ])
  );
  const owns: ResourceOwnership = (resource) =>
    lifetime === connectionLifetimes.get(connId) &&
    revision === getSqlCompletionConnectionRevision(connId) &&
    relevant(resource) &&
    (owners.get(JSON.stringify(resource))?.() ?? false);
  const ownsAny = () => resources.some(owns);
  return {
    owns,
    ownsAny,
    async read<T>(
      loader: (owns: ResourceOwnership) => Promise<T>,
      apply: (value: T, owns: ResourceOwnership) => void
    ) {
      if (!ownsAny()) return;
      let generation = getMetadataRequestGeneration(connId, scope);
      const current = () =>
        generation === getMetadataRequestGeneration(connId, scope);
      const readOnce = async () => {
        try {
          return { ok: true as const, value: await loader(owns) };
        } catch (error) {
          return { ok: false as const, error };
        }
      };
      let result = await readOnce();
      if (!ownsAny()) return;
      if (!current()) {
        generation = getMetadataRequestGeneration(connId, scope);
        // 明确的单次补读，不递归、不排队、不在循环中执行查询。
        result = await readOnce();
        if (!ownsAny()) return;
        if (!current()) {
          discardMetadataResources(connId, resources.filter(owns));
          throw new MetadataRefreshRequiredError(changedMessage);
        }
      }
      if (!result.ok) throw result.error;
      apply(result.value, owns);
    },
  };
}

/** DDL 仅执行一次，随后将需要回填的资源交给共享读取上下文。 */
export async function mutateSchema(
  connId: string,
  database: string | undefined,
  operation: () => Promise<void>
): Promise<SchemaMutation | undefined> {
  const scope = database === undefined ? undefined : [database];
  const lifetime = connectionLifetime(connId);
  const revision = getSqlCompletionConnectionRevision(connId);
  const sameConnection = () =>
    lifetime === connectionLifetimes.get(connId) &&
    revision === getSqlCompletionConnectionRevision(connId);
  await operation();
  invalidateSqlCompletion({
    connId,
    ...(database === undefined ? {} : { database }),
    reason: "schema-change",
  });
  if (!sameConnection()) return;
  return {
    async read(resources, loader, apply) {
      if (!sameConnection()) return;
      await createMetadataRead(
        connId,
        scope,
        resources,
        () => true,
        "操作已成功，元数据在读取期间再次变化，请刷新；无需重复执行操作"
      ).read(loader, apply);
    },
  };
}

/** 关闭最后一个标签页时，确定要展示数据表列表的目标数据库。 */

/** 断开连接时丢弃该连接所有在途请求的身份。 */
export function forgetConnectionRequests(connId: string): void {
  selectionRequests.delete(connId);
  connectionLifetimes.delete(connId);
  metadataReadOwners.delete(connId);
  loadingRequests.treeLoading.delete(connId);
  loadingRequests.structureLoading.delete(connId);
}

/** 重置 store 时丢弃所有在途请求的身份。 */
export function forgetAllRequests(): void {
  selectionRequests.clear();
  connectionLifetimes.clear();
  metadataReadOwners.clear();
  loadingRequests.treeLoading.clear();
  loadingRequests.structureLoading.clear();
}
