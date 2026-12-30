import type { BackupCounts, BackupMode, commands } from "../ipc/bindings";

export type BackupTab = "export" | "import";

type BackupCommands = Pick<
  typeof commands,
  "exportGlobalBackup" | "prepareGlobalBackup" | "applyGlobalBackup" | "discardGlobalBackup"
>;

interface BackupDependencies {
  ipc: BackupCommands;
  flush: () => Promise<void | (() => void)>;
  reloadTerminal: (mode: BackupMode) => Promise<void> | void;
  reloadWorkspaces: (mode: BackupMode) => Promise<void> | void;
}

export function createBackupCoordinator(deps: BackupDependencies) {
  return {
    async export(path: string, password: string) {
      const resume = await deps.flush();
      try {
        return await deps.ipc.exportGlobalBackup(path, password);
      } finally {
        resume?.();
      }
    },
    async import(path: string, password: string, mode: BackupMode) {
      const token = await deps.ipc.prepareGlobalBackup(path, password);
      let resume: void | (() => void) = undefined;
      try {
        resume = await deps.flush();
        const counts = await deps.ipc.applyGlobalBackup(token, mode);
        const refreshErrors: string[] = [];
        for (const reload of [deps.reloadTerminal, deps.reloadWorkspaces]) {
          try {
            await reload(mode);
          } catch (error) {
            refreshErrors.push(String(error));
          }
        }
        return { counts, refreshErrors };
      } catch (error) {
        await deps.ipc.discardGlobalBackup(token).catch(() => undefined);
        throw error;
      } finally {
        resume?.();
      }
    },
  };
}

export function backupInputError(
  tab: BackupTab, password: string, confirmation: string, path: string, mode: BackupMode, confirmed: boolean,
): string | null {
  if (tab === "import" && !path) return "请选择整体备份文件。";
  if (!password.trim()) return "请输入备份密码。";
  if (tab === "export" && password !== confirmation) return "两次输入的密码不一致。";
  if (tab === "import" && mode === "replace" && !confirmed) return "请确认覆盖替换。";
  return null;
}

export function defaultFilename() {
  const date = new Date();
  const pad = (value: number) => String(value).padStart(2, "0");
  const day = [date.getFullYear(), date.getMonth() + 1, date.getDate()].map(pad).join("");
  const time = [date.getHours(), date.getMinutes(), date.getSeconds()].map(pad).join("");
  return `connect-studio-backup-${day}-${time}.json`;
}

export function countsText(counts: BackupCounts): string[] {
  return [
    `终端 · ${counts.terminal_connections} 个连接，${counts.terminal_groups} 个分组`,
    `数据库 · ${counts.database_connections} 个连接，${counts.database_groups} 个分组`,
    `Redis · ${counts.redis_profiles} 个连接，${counts.redis_tags} 个标签`,
    `Elasticsearch · ${counts.es_connections} 个连接，${counts.es_ssh_profiles} 个 SSH 通道，${counts.es_requests} 条保存请求`,
    `接口 · ${counts.api_projects} 个项目，${counts.api_modules} 个模块，${counts.api_endpoints} 个接口，${counts.api_favorites} 条收藏`,
  ];
}
