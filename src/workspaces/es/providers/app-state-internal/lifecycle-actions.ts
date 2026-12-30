// 首次读取、备份与导入，以及终端 SSH 主机列表的读取。
import { flushSync } from "react-dom";
import { isTauri } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { terminalSshHostsErrorMessage } from "../../../../services/terminalSshHosts";
import { extractUnknownErrorMessage } from "../../lib/errors";
import { createEmptyStorage, readAppStorage } from "../../lib/storage";
import { getAiApiKeyStatus, listTerminalSshHosts, loadEsConnections } from "../../lib/tauri";
import { getAiCredentialScope } from "../../types/ai-settings";
import type { AppStateActionContext } from "./action-context";
import { normalizeState, terminalHostToSshProfile } from "./normalize";
import type { AppPersistence } from "./persistence";
import type { AppStateActions } from "./types";

type LifecycleActions = Pick<AppStateActions, "flushBackupState" | "reloadBackupState" | "refreshTerminalSshHosts">;

export function createLifecycleActions(
  { store, getData, aiKey, metadataRequests }: AppStateActionContext,
  persistence: AppPersistence,
): LifecycleActions & { load: () => () => void } {
  let initialLoad: Promise<void> | null = null;
  let backupReady = false;

  async function refreshTerminalSshHosts() {
    if (!isTauri()) return null;
    try {
      const summaries = await listTerminalSshHosts();
      store.setState({ terminalSshProfiles: summaries.map(terminalHostToSshProfile), terminalSshError: null });
      return null;
    } catch (error) {
      console.warn("无法读取终端工作台 SSH 主机列表：", error);
      const message = terminalSshHostsErrorMessage(error);
      store.setState({ terminalSshError: message });
      return message;
    }
  }

  return {
    refreshTerminalSshHosts,
    /** 读取本地数据，返回取消函数。 */
    load() {
      let cancelled = false;
      const browserPreview = typeof window !== "undefined" && import.meta.env.MODE !== "test" && !isTauri();
      const loadState = async () => {
        if (browserPreview) return { loaded: createEmptyStorage(), secretsAvailable: false };
        // 连接以 Rust 保存的为准；读取失败时不继续，以免把关联的请求当作无主数据丢弃。
        const { secretsAvailable, ...saved } = await loadEsConnections();
        return { loaded: await readAppStorage(saved), secretsAvailable };
      };

      initialLoad = loadState()
        .then(async ({ loaded, secretsAvailable }) => {
          if (cancelled) return;
          const data = normalizeState(loaded);
          store.setState({ data, storageLoaded: true });
          if (!browserPreview) {
            try {
              if (!secretsAvailable) throw new Error("凭据金库不可用");
              const configured = await getAiApiKeyStatus(data.aiSettings.baseUrl) === "saved";
              if (cancelled) return;
              aiKey.scope = configured ? getAiCredentialScope(data.aiSettings) : null;
              store.setState({ aiApiKeyConfigured: configured });
            } catch {
              if (cancelled) return;
              aiKey.scope = null;
              toast.error("系统钥匙串暂不可用，已保留本地数据，请解锁后重新启动。");
              store.setState({ aiApiKeyConfigured: false, ready: true });
              return;
            }
          }
          backupReady = true;
          store.setState({ ready: true });
        })
        .catch((error) => {
          console.error(error);
          if (cancelled) return;
          store.setState({ ready: true });
          toast.error(`本地数据读取失败，已保留磁盘数据：${extractUnknownErrorMessage(error, "请恢复本地数据后重新启动。")}`);
        });

      return () => { cancelled = true; };
    },
    async flushBackupState() {
      await initialLoad;
      if (!backupReady) throw new Error("Elasticsearch 本地数据尚未就绪。");
      // 只等待写入结束；保存失败已由发起保存的界面提示，不影响备份。
      await aiKey.saveQueue.catch(() => undefined);
      await persistence.flush();
      return persistence.pause();
    },
    async reloadBackupState() {
      const { secretsAvailable, ...saved } = await loadEsConnections();
      if (!secretsAvailable) throw new Error("ES 凭据金库暂不可用，请解锁系统钥匙串后重新启动。");
      const data = normalizeState(await readAppStorage(saved));
      // 作废导入前发出的元数据请求，以免写入导入后的状态。
      for (const { id } of getData().connections) {
        metadataRequests.generation.set(id, (metadataRequests.generation.get(id) ?? 0) + 1);
      }
      metadataRequests.names.clear();
      metadataRequests.fields.clear();
      const configured = await getAiApiKeyStatus(data.aiSettings.baseUrl) === "saved";
      aiKey.scope = configured ? getAiCredentialScope(data.aiSettings) : null;
      // 刚从磁盘读出，不需要再写回去。
      persistence.markSaved(data);
      flushSync(() => { store.setState({ data, aiApiKeyConfigured: configured }); });
      await refreshTerminalSshHosts();
    },
  };
}
