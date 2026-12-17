import { afterEach } from "vitest";

if (typeof window !== "undefined") {
  // 保留 DOM 环境的原始实例，避免清理时调用用例临时替换的局部 mock。
  const { localStorage, sessionStorage } = window;
  afterEach(() => {
    localStorage.clear();
    sessionStorage.clear();
  });
}
