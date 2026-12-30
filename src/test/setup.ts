import "./setupStorage";
import "@testing-library/jest-dom/vitest";
import { configure } from "@testing-library/dom";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { queryClient } from "../lib/queryClient";

// 全量并发执行时，工作台懒加载和 jsdom 下的异步渲染可能超过默认 1 秒超时。
configure({ asyncUtilTimeout: 5_000 });

afterEach(() => {
  cleanup();
  queryClient.clear();
});
