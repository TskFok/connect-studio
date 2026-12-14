import { mkdtemp, rm } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import type * as Monaco from "monaco-editor";
import { build, type Rollup } from "vite";
import { afterAll, beforeAll, expect, it } from "vitest";

type Fixture = {
  configureMonaco: () => void;
  loadDatabaseEditor: () => Promise<{ setupMonacoEditor: () => void }>;
  monaco: typeof Monaco;
  onUnexpectedError: (handler: (error: unknown) => void) => void;
};

const entryId = "virtual:monaco-regression";
let outputDir: string;
let chunks: Rollup.OutputChunk[];
let entry: Rollup.OutputChunk;

beforeAll(async () => {
  outputDir = await mkdtemp(path.join(tmpdir(), "connect-studio-monaco-"));
  // 用真实的 Monaco 和 Vite 生产分包模拟 ES 先打开、DB 编辑器后加载。
  const result = await build({
    configFile: false,
    logLevel: "silent",
    plugins: [{
      name: "monaco-regression-entry",
      resolveId: (id) => id === entryId ? `\0${id}` : undefined,
      load: (id) => id === `\0${entryId}` ? `
        import { errorHandler } from "monaco-editor/esm/vs/base/common/errors.js";
        export { configureMonaco, monaco } from "/src/utils/monaco-runtime.ts";
        export const loadDatabaseEditor = () => import("/src/workspaces/db/utils/monacoSetup.ts");
        export const onUnexpectedError = handler => { errorHandler.unexpectedErrorHandler = handler; };
      ` : undefined,
    }],
    build: {
      outDir: outputDir,
      modulePreload: false,
      cssCodeSplit: false,
      rollupOptions: {
        input: entryId,
        preserveEntrySignatures: "strict",
        output: { entryFileNames: "entry.mjs", chunkFileNames: "[name]-[hash].mjs" },
      },
    },
  });
  if (!("output" in result)) throw new Error("Expected a single Vite build output");
  chunks = result.output.filter((file) => file.type === "chunk");
  entry = chunks.find((chunk) => chunk.isEntry)!;
});

afterAll(async () => {
  if (outputDir) await rm(outputDir, { recursive: true, force: true });
});

it("ES 初始化服务后可以创建 DB SQL 编辑器", async () => {
  const entryPath = path.join(outputDir, entry.fileName);
  const { configureMonaco, loadDatabaseEditor, monaco, onUnexpectedError } =
    createRequire(entryPath)(entryPath) as Fixture;
  const errors: unknown[] = [];
  onUnexpectedError((error) => errors.push(error));
  configureMonaco();
  const esModel = monaco.editor.createModel("GET /_search");
  const container = document.createElement("div");
  document.body.append(container);
  let editor: Monaco.editor.IStandaloneCodeEditor | undefined;
  try {
    const { setupMonacoEditor } = await loadDatabaseEditor();
    setupMonacoEditor();
    const sql = "SELECT 1";
    editor = monaco.editor.create(container, {
      value: sql,
      language: "sql",
      minimap: { enabled: false },
    });
    const sqlModel = editor.getModel();

    // 主动实例化原故障涉及的延迟贡献点，避免依赖浏览器空闲回调的时机。
    editor.getContribution("editor.contrib.dropIntoEditorController");
    expect(errors).toEqual([]);
    expect(sqlModel?.getLanguageId()).toBe("sql");
    expect(editor.getAction("editor.action.quickCommand")).not.toBeNull();

    // colorize 等待懒加载的 tokenizer 就绪，再断言真实 token 和注释命令。
    await monaco.editor.colorize(sql, "sql", {});
    expect(monaco.editor.tokenize(sql, "sql")[0]?.[0]?.type).toBe("keyword.sql");
    await editor.getAction("editor.action.commentLine")?.run();
    expect(sqlModel?.getValue()).toBe("-- SELECT 1");
    expect(errors).toEqual([]);
  } finally {
    editor?.dispose();
    esModel.dispose();
    container.remove();
  }
});

it("生产分包中 ES 初始化后的 Monaco 模块只包含独立的 SQL 文法", () => {
  const byName = new Map(chunks.map((chunk) => [chunk.fileName, chunk]));
  const eager = new Set([entry.fileName]);
  for (const fileName of eager) {
    for (const dependency of byName.get(fileName)!.imports) eager.add(dependency);
  }
  const lateMonacoModules = chunks
    .filter((chunk) => !eager.has(chunk.fileName))
    .flatMap((chunk) => chunk.moduleIds)
    .filter((id) => id.includes("/node_modules/monaco-editor/"))
    .map((id) => id.split("/node_modules/monaco-editor/")[1]);

  const grammar = "esm/vs/basic-languages/sql/sql.js";
  const lateEditorModules = lateMonacoModules.filter((id) => id !== grammar);
  expect(lateEditorModules, lateEditorModules.slice(0, 5).join("\n")).toHaveLength(0);
  expect(lateMonacoModules).toContain(grammar);
});
