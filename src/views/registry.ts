import { apiDirectory, dbDirectory, esDirectory, redisDirectory, terminalDirectory } from "./directory";
import type { WorkspaceDefinition } from "./workspace";

/**
 * 全部工作台，顺序与顶栏导航和数字键一致。外壳只通过这里的声明、props 与 ref 与工作台交互；
 * 工作台的代码与样式在首次打开时才加载，这里不能静态导入。
 */
export const WORKSPACES: readonly WorkspaceDefinition[] = [
  {
    id: "term",
    label: "终端",
    load: async () => (await import("./terminal")).TerminalView,
    directory: terminalDirectory,
    providesSshHosts: true,
    shortcuts: { passesCtrlToTerminal: true },
  },
  {
    id: "db",
    label: "数据库",
    load: async () => (await import("./db")).DbView,
    directory: dbDirectory,
    hasConnections: true,
    shortcuts: { ownsCommandPalette: true },
  },
  {
    id: "redis",
    label: "Redis",
    load: async () => (await import("./redis")).RedisView,
    directory: redisDirectory,
    hasConnections: true,
    shortcuts: { ownsCommandPalette: true },
  },
  {
    id: "es",
    label: "Elasticsearch",
    load: async () => (await import("./es")).EsView,
    directory: esDirectory,
    hasConnections: true,
    flushesBeforeBackup: true,
    shortcuts: { ownsSidebarToggle: true },
  },
  {
    id: "api",
    label: "接口",
    load: async () => (await import("./api")).ApiView,
    directory: apiDirectory,
    flushesBeforeBackup: true,
    environment: {
      label: "未选项目",
      title: "未选项目（请先在项目树中选择项目或接口）",
    },
  },
];
