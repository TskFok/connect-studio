import { toast } from "sonner";
import { afterAll } from "vitest";

// 测试可能启用假定时器后没有还原，因此提前保存真实的定时器。
const realSetTimeout = globalThis.setTimeout;

/** 须长于 sonner 移除提示前的等待时间（TIME_BEFORE_UNMOUNT，200 毫秒）。 */
const DRAIN_MS = 250;

// sonner 不会取消移除提示的定时器，卸载 Toaster 也不行。如果它在 jsdom 销毁后才触发，
// React 会因为没有 window 而报错，使全部通过的测试仍以失败结束。因此等它们触发后再结束文件。
afterAll(async () => {
  if (toast.getHistory().length === 0) return;
  await new Promise((resolve) => { realSetTimeout(resolve, DRAIN_MS); });
});
