import { apiDirectory, dbDirectory, esDirectory, redisDirectory, terminalDirectory } from "./directory";
import type { WorkspaceDefinition } from "./workspace";

/**
 * 全部工作台，顺序与顶栏导航和数字键一致。外壳只通过这里的声明和控制器接口与工作台交互；
 * 工作台的代码与样式在首次打开时才加载，这里不能静态导入。
 */
export const WORKSPACES: readonly WorkspaceDefinition[] = [
  {
    id: "term",
    label: "终端",
    root: "#terminalWorkspaceRoot",
    load: async () => (await import("./terminal")).initTerminalWorkspace,
    directory: terminalDirectory,
    providesSshHosts: true,
    shortcuts: { passesCtrlToTerminal: true },
  },
  {
    id: "db",
    label: "数据库",
    root: "#dbWorkspaceRoot",
    load: async () => (await import("./db")).initDbWorkspace,
    directory: dbDirectory,
    hasConnections: true,
    shortcuts: { ownsCommandPalette: true },
  },
  {
    id: "redis",
    label: "Redis",
    root: "#redisWorkspaceRoot",
    load: async () => (await import("./redis")).initRedisWorkspace,
    directory: redisDirectory,
    hasConnections: true,
    shortcuts: { ownsCommandPalette: true },
  },
  {
    id: "es",
    label: "Elasticsearch",
    root: "#esWorkspaceRoot",
    load: async () => (await import("./es")).initEsWorkspace,
    directory: esDirectory,
    hasConnections: true,
    shortcuts: { ownsSidebarToggle: true },
  },
  {
    id: "api",
    label: "接口",
    root: "#apiWorkspaceRoot",
    load: async () => (await import("./api")).initApiWorkspace,
    directory: apiDirectory,
    environment: {
      label: "未选项目",
      title: "未选项目（请先在项目树中选择项目或接口）",
    },
  },
];
