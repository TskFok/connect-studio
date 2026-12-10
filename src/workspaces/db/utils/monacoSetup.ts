import { loader } from "@monaco-editor/react";
import * as monaco from "monaco-editor/esm/vs/editor/editor.api";
import "monaco-editor/esm/vs/editor/contrib/suggest/browser/suggestController.js";
import "monaco-editor/esm/vs/basic-languages/sql/sql.contribution.js";
import editorWorker from "monaco-editor/esm/vs/editor/editor.worker?worker";

let initialized = false;

/**
 * 配置 Monaco Editor 使用本地打包资源，而非默认 CDN。
 * 与 ES 工作台的 monaco-runtime.ts 共享同一个本地 Worker 环境，互不覆盖。
 */
export function setupMonacoEditor(): void {
  if (initialized) return;
  initialized = true;

  const monacoGlobal = self as typeof self & {
    MonacoEnvironment?: { getWorker?: (moduleId: string, label: string) => Worker };
  };
  if (!monacoGlobal.MonacoEnvironment?.getWorker) {
    monacoGlobal.MonacoEnvironment = {
      ...monacoGlobal.MonacoEnvironment,
      getWorker() {
        return new editorWorker();
      },
    };
  }

  loader.config({ monaco });
}
