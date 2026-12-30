import { commands } from "../ipc/bindings";
import type { WorkspaceId } from "../types";
import { redactSensitiveText } from "../utils/logRedaction";
import { dbPaletteItems, esPaletteItems, redisPaletteItems } from "./paletteItems";
import type { WorkspaceDefinition, WorkspaceDirectory } from "./workspace";

/*
 * 工作台加载之前的数量与连接列表。这里只使用后端命令，不导入工作台代码；
 * 用到的命令都不返回凭据，由 src/ipc/credentialContract.test.ts 检查。
 */

export async function terminalDirectory(): Promise<WorkspaceDirectory> {
  return { count: (await commands.listConnectionSummaries()).length };
}

export async function dbDirectory(): Promise<WorkspaceDirectory> {
  const connections = await commands.listSavedConnections();
  return { count: connections.length, connections: dbPaletteItems(connections) };
}

export async function redisDirectory(): Promise<WorkspaceDirectory> {
  const connections = await commands.listConnections();
  return { count: connections.length, connections: redisPaletteItems(connections) };
}

export async function esDirectory(): Promise<WorkspaceDirectory> {
  const [{ connections, sshProfiles }, terminalHosts] = await Promise.all([
    commands.loadEsConnections(),
    // 只用于显示隧道名称；读取失败不影响连接列表。
    commands.listConnectionSummaries().catch(() => []),
  ]);
  // 与工作台一致：最近使用的在前，名称脱敏，同一 ID 以终端主机为准。
  const items = connections
    .map((connection) => ({ ...connection, name: redactSensitiveText(connection.name) }))
    .sort((left, right) => right.lastUsedAt.localeCompare(left.lastUsedAt));
  return { count: items.length, connections: esPaletteItems(items, [...sshProfiles, ...terminalHosts]) };
}

export async function apiDirectory(): Promise<WorkspaceDirectory> {
  return { count: await commands.apiCountEndpoints() };
}

export interface DirectoryLoader {
  /** 查询未加载工作台的目录；失败时保留现有内容。 */
  refresh: (workspace: WorkspaceDefinition) => Promise<void>;
  /** 工作台已自行上报数据，此后不再采用查询结果。 */
  stop: (workspace: WorkspaceId) => void;
}

export function createDirectoryLoader(
  onLoad: (workspace: WorkspaceId, directory: WorkspaceDirectory) => void,
): DirectoryLoader {
  const latest = new Map<WorkspaceId, symbol>();
  const stopped = new Set<WorkspaceId>();
  return {
    async refresh({ id, label, directory }) {
      if (stopped.has(id) || !("__TAURI_INTERNALS__" in window)) return;
      const request = Symbol();
      latest.set(id, request);
      try {
        const result = await directory();
        // 只采用最后一次查询：较早的查询可能读到变化之前的数据。
        if (latest.get(id) === request && !stopped.has(id)) onLoad(id, result);
      } catch (error) {
        console.error(`读取${label}工作台目录失败：`, error);
      }
    },
    stop: (id) => { stopped.add(id); },
  };
}
