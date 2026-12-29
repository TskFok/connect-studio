import { expect, it, vi } from "vitest";

const { configureLoader, createWorker } = vi.hoisted(() => ({
  configureLoader: vi.fn(),
  createWorker: vi.fn(),
}));

vi.mock("@monaco-editor/react", () => ({ loader: { config: configureLoader } }));
vi.mock("monaco-editor/esm/vs/editor/editor.worker.js?worker", () => ({
  default: class {
    constructor() {
      createWorker();
    }
  },
}));

import { configureMonaco, monaco } from "../utils/monaco-runtime";

it("ES 和 DB 只配置一次 Monaco loader，并共用本地 Worker 工厂", async () => {
  configureMonaco();
  const { setupMonacoEditor } = await import("../workspaces/db/utils/monacoSetup");
  setupMonacoEditor();
  configureMonaco();

  expect(configureLoader).toHaveBeenCalledTimes(1);
  expect(configureLoader).toHaveBeenCalledWith({ monaco });
  const environment = (globalThis as typeof globalThis & {
    MonacoEnvironment?: { getWorker: (moduleId: string, label: string) => Worker };
  }).MonacoEnvironment;
  expect(environment).toBeDefined();
  void environment?.getWorker("", "es-console");
  void environment?.getWorker("", "sql");
  expect(createWorker).toHaveBeenCalledTimes(2);
});
