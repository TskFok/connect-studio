import { commands } from "../../../ipc/bindings";
import { useAppStore, type ConnectionGroup, type ConnectionSummary } from "@terminal/store";

export interface ConnectionCatalog {
  connections: ConnectionSummary[];
  groups: ConnectionGroup[];
}

let generation = 0;
let cached: ConnectionCatalog | null = null;
let inFlight: Promise<ConnectionCatalog> | null = null;

export function invalidateConnectionCatalog(): void {
  generation += 1;
  cached = null;
  inFlight = null;
}

export function loadConnectionCatalog(force = false): Promise<ConnectionCatalog> {
  if (force) invalidateConnectionCatalog();
  if (cached) return Promise.resolve(cached);
  if (inFlight) return inFlight;

  const requestGeneration = generation;
  const request = Promise.all([
    commands.listConnectionSummaries(),
    commands.listGroups(),
  ]).then(([connections, groups]) => {
    const catalog = { connections, groups };
    if (generation === requestGeneration) {
      cached = catalog;
      useAppStore.getState().setConnections(connections);
      useAppStore.getState().setGroups(groups);
    }
    return catalog;
  }).finally(() => {
    if (generation === requestGeneration) inFlight = null;
  });
  inFlight = request;
  return request;
}

export async function mutateConnectionCatalog<T>(mutation: () => Promise<T>): Promise<T> {
  const result = await mutation();
  invalidateConnectionCatalog();
  try {
    await loadConnectionCatalog();
  } catch (error) {
    // 写入已成功；保留代次失效状态，下一次加载可重试。
    console.error("refresh connection catalog error:", error);
  }
  return result;
}
