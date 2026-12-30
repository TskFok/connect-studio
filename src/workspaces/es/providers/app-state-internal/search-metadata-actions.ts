import {
  clearTargetFields,
  hasFreshTargetFields,
  mergeTargetFields,
  resolveFieldTargets,
} from "../../lib/search-metadata-cache";
import {
  fetchConnectionSearchMetadata,
  fetchTargetMappingFields,
} from "../../lib/http-client";
import type { ConnectionProfile } from "../../types/connections";
import type { ConnectionSearchMetadata } from "../../types/requests";
import { AppStateContextValue } from "./types";
import { buildSearchMetadataCache, isSearchMetadataExpired } from "./normalize";
import type { AppStateActionContext } from "./action-context";

type SearchMetadataActionsKeys =
  | "refreshSearchMetadata"
  | "ensureTargetFields"
  | "ensureIndexFields";

/** 搜索元数据（索引/别名/字段）的拉取、缓存与按目标补全字段。 */
export function createSearchMetadataActions({
  state,
  setState,
  indexFieldFetchInFlight,
  metadataFetchInFlight,
  metadataGeneration,
  committedState,
}: AppStateActionContext): Pick<AppStateContextValue, SearchMetadataActionsKeys> {
  async function ensureTargetFields(connection: ConnectionProfile, targets: string[], options?: { force?: boolean }): Promise<string[] | null> {
    const names = [...new Set(targets.map((name) => name.trim()).filter((name) => name && !name.startsWith("_") && !/[*?,/]/.test(name)))].sort();
    if (!names.length || !committedState.current.connections.some((item) => item.id === connection.id && item.updatedAt === connection.updatedAt)) return null;
    const storedCache = committedState.current.searchMetadata[connection.id] ?? null;
    const cache = storedCache?.connectionUpdatedAt === connection.updatedAt ? storedCache : null;
    const fieldsForTargets = (metadata: ConnectionSearchMetadata) => [...new Set(resolveFieldTargets(metadata, names).flatMap((name) => metadata.fieldsByIndex[name] ?? []))]
      .sort((left, right) => left.localeCompare(right, "zh-CN"));
    if (!options?.force && hasFreshTargetFields(cache, names, Date.now())) return fieldsForTargets(cache!);
    const generation = metadataGeneration.current.get(connection.id) ?? 0;
    const key = JSON.stringify([connection.id, connection.updatedAt, generation, names]);
    const existing = indexFieldFetchInFlight.current.get(key);
    if (existing) return existing;
    const valid = () => committedState.current.connections.some((item) => item.id === connection.id && item.updatedAt === connection.updatedAt)
      && (metadataGeneration.current.get(connection.id) ?? 0) === generation;
    const run = (async (): Promise<string[] | null> => {
      try {
        const result = await fetchTargetMappingFields(connection, names);
        if (!valid()) return null;
        const emptyCache = { ...buildSearchMetadataCache(connection.id, { indices: [], aliases: [], fields: [] }), expiresAt: new Date(0).toISOString(), connectionUpdatedAt: connection.updatedAt };
        const timestamp = Date.now();
        const merged = mergeTargetFields(clearTargetFields(cache ?? emptyCache, names), result, timestamp);
        setState((current) => {
          if (!current.connections.some((item) => item.id === connection.id && item.updatedAt === connection.updatedAt)
            || (metadataGeneration.current.get(connection.id) ?? 0) !== generation) return current;
          const latest = current.searchMetadata[connection.id];
          const next = mergeTargetFields(clearTargetFields(latest?.connectionUpdatedAt === connection.updatedAt ? latest : emptyCache, names), result, timestamp);
          return { ...current, searchMetadata: { ...current.searchMetadata, [connection.id]: next } };
        });
        return fieldsForTargets(merged);
      } catch {
        if (valid()) setState((current) => {
          const existingCache = current.searchMetadata[connection.id];
          if (!existingCache || existingCache.connectionUpdatedAt !== connection.updatedAt
            || (metadataGeneration.current.get(connection.id) ?? 0) !== generation) return current;
          return { ...current, searchMetadata: { ...current.searchMetadata, [connection.id]: clearTargetFields(existingCache, names) } };
        });
        return null;
      }
    })();
    const tracked = run.finally(() => {
      if (indexFieldFetchInFlight.current.get(key) === tracked) indexFieldFetchInFlight.current.delete(key);
    });
    indexFieldFetchInFlight.current.set(key, tracked);
    return tracked;
  }

  return {
  async refreshSearchMetadata(connection, options) {
    const currentCache = state.searchMetadata[connection.id] ?? null;
    if (!options?.force && currentCache?.connectionUpdatedAt === connection.updatedAt && !isSearchMetadataExpired(currentCache)) {
      return currentCache;
    }
    const key = JSON.stringify([connection.id, connection.updatedAt]);
    const existing = metadataFetchInFlight.current.get(key);
    if (!options?.force && existing) return existing;
    const generation = (metadataGeneration.current.get(connection.id) ?? 0) + 1;
    metadataGeneration.current.set(connection.id, generation);
    const run = (async () => {
      const metadata = await fetchConnectionSearchMetadata(connection);
      const cache = { ...buildSearchMetadataCache(connection.id, metadata), connectionUpdatedAt: connection.updatedAt };
      const completedGeneration = generation + 1;
      if (metadataGeneration.current.get(connection.id) !== generation) return cache;
      metadataGeneration.current.set(connection.id, completedGeneration);
      setState((current) => {
        if (!current.connections.some((item) => item.id === connection.id && item.updatedAt === connection.updatedAt)
          || metadataGeneration.current.get(connection.id) !== completedGeneration) return current;
        return { ...current, searchMetadata: { ...current.searchMetadata, [connection.id]: cache } };
      });
      return cache;
    })();
    const tracked = run.finally(() => {
      if (metadataFetchInFlight.current.get(key) === tracked) metadataFetchInFlight.current.delete(key);
    });
    metadataFetchInFlight.current.set(key, tracked);
    return tracked;
  },
  ensureTargetFields,
  ensureIndexFields(connection, indexOrAlias, options) {
    return ensureTargetFields(connection, [indexOrAlias], options);
  },
  };
}
