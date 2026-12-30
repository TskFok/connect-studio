// 业务状态的写盘：按冷热分区合并延迟写入，备份期间暂停。
import { flushSync } from "react-dom";
import { toast } from "sonner";
import { createPersistQueue } from "../../lib/persist-queue";
import { writeAppStorage, type StoragePartition } from "../../lib/storage";
import type { AppStateActionContext } from "./action-context";
import type { AppStateShape } from "./types";

export function createAppPersistence({ store, getData }: AppStateActionContext) {
  const pendingDraftFlushes = new Set<() => void>();
  let paused = false;
  let lastScheduled: AppStateShape | null = null;
  const queue = createPersistQueue<{ state: AppStateShape; dirty: ReadonlySet<StoragePartition> }>({
    write: async (value) => {
      try {
        await writeAppStorage(value.state, value.dirty);
      } catch (error) {
        console.error(error);
        toast.error("本地数据保存失败。");
        throw error;
      }
    },
    merge: (pending, newer) => ({ state: newer.state, dirty: new Set([...pending.dirty, ...newer.dirty]) }),
  });

  function schedule() {
    if (paused || !store.getState().storageLoaded) return;
    const state = getData();
    const previous = lastScheduled;
    const dirty = new Set<StoragePartition>();
    if (!previous || previous.drafts !== state.drafts || previous.currentConnectionId !== state.currentConnectionId) {
      dirty.add("hot");
    }
    if (!previous || (Object.keys(state) as Array<keyof AppStateShape>).some((key) =>
      key !== "drafts" && key !== "currentConnectionId" && previous[key] !== state[key])) {
      dirty.add("cold");
    }
    lastScheduled = state;
    if (dirty.size) queue.schedule({ state, dirty });
  }

  return {
    /** 开始随状态变化写盘，返回停止函数。 */
    start: () => store.subscribe(schedule),
    /** 标记 state 与磁盘一致，之后只写入相对它的变化。 */
    markSaved(state: AppStateShape) { lastScheduled = state; },
    registerPendingDraftFlush(flush: () => void) {
      pendingDraftFlushes.add(flush);
      return () => { pendingDraftFlushes.delete(flush); };
    },
    async flush(commit?: () => void) {
      // 编辑器的本地缓冲与 commit 可能更新组件状态，写盘前需要一并提交。
      flushSync(() => {
        for (const flush of pendingDraftFlushes) flush();
        commit?.();
      });
      await queue.flush();
    },
    /** 暂停写盘，返回的函数恢复写盘并补写暂停期间的变化。 */
    pause() {
      paused = true;
      return () => {
        paused = false;
        schedule();
      };
    },
  };
}

export type AppPersistence = ReturnType<typeof createAppPersistence>;
