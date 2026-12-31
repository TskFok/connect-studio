import "./setupStorage";
import "./drainToasts";
import "@testing-library/jest-dom/vitest";
import { configure } from "@testing-library/dom";
import { act, cleanup } from "@testing-library/react";
import { toast } from "sonner";
import { afterEach } from "vitest";
import { queryClient } from "../lib/queryClient";

// 全量并发执行时，工作台懒加载和 jsdom 下的异步渲染可能超过默认 1 秒超时。
configure({ asyncUtilTimeout: 5_000 });

afterEach(() => {
  // sonner 会把未关闭的提示重放给新挂载的 Toaster，不清理会泄漏到下一个用例。
  act(() => {
    toast.dismiss();
  });
  cleanup();
  queryClient.clear();
});
