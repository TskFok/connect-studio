// @vitest-environment node
import { ESLint } from "eslint";
import { beforeAll, describe, expect, it } from "vitest";

/** 用实际配置检查一段代码。类型信息来自 tsconfig，`file` 必须是已有文件，其内容不会被读取。 */
const eslint = new ESLint();
async function problems(file: string, code: string): Promise<string[]> {
  const [result] = await eslint.lintText(code, { filePath: file });
  return result.messages.map((message) => message.ruleId ?? message.message);
}

const RULE = "studio/layer-boundaries";
const DB = "src/workspaces/db/utils/monacoSetup.ts";
const TERMINAL = "src/workspaces/terminal/TerminalWorkspace.tsx";
const SHARED = "src/utils/dom.ts";
const SHELL = "src/views/es.tsx";

describe("前端依赖方向", () => {
  // 首次检查要加载整个 TypeScript 项目。
  beforeAll(() => problems(SHARED, "export {};"), 120_000);

  it.each([
    ["工作台 → 其他工作台", DB, "../../es/EsWorkspace"],
    ["工作台 → 其他工作台", TERMINAL, "../api/ApiWorkspace"],
    ["工作台 → 其他工作台", DB, "@terminal/TerminalWorkspace"],
    ["工作台 → 其他工作台", TERMINAL, "@db/DbWorkspace"],
    ["工作台 → 其他工作台", DB, "@es/EsWorkspace"],
    ["工作台 → 其他工作台", DB, "@redis/RedisWorkspace"],
    ["工作台 → 其他工作台", DB, "@/workspaces/api/ApiWorkspace"],
    ["工作台 → 其他工作台", DB, "src/workspaces/api/ApiWorkspace"],
    ["工作台 → 其他工作台", DB, "@db/../es/EsWorkspace"],
    ["工作台 → 外壳", DB, "../../../views/backup"],
    ["工作台 → 外壳", DB, "@/views/backup"],
    ["工作台 → 外壳", DB, "@/main"],
    ["工作台 → 外壳", DB, "../../../main.tsx"],
    ["共享目录 → 工作台", SHARED, "../workspaces/db/DbWorkspace"],
    ["共享目录 → 工作台", SHARED, "@db/DbWorkspace"],
    ["共享目录 → 外壳", SHARED, "@/views/backup"],
  ])("拒绝%s：%s 导入 %s", async (_, file, specifier) => {
    for (const code of [
      `import "${specifier}";`,
      `import { a } from "${specifier}"; export const b = a;`,
      `import type { A } from "${specifier}"; export type B = A;`,
      `import { type A } from "${specifier}"; export type B = A;`,
      `export { a } from "${specifier}";`,
      `export type { A } from "${specifier}";`,
      `export * from "${specifier}";`,
      `export type A = import("${specifier}").A;`,
      `export type A = typeof import("${specifier}");`,
      `export const load = () => import("${specifier}");`,
      `export const load = () => import(\`${specifier}\`);`,
    ]) {
      expect(await problems(file, code), code).toEqual([RULE]);
    }
  });

  it.each([
    [DB, "../DbWorkspace"],
    [DB, "@db/DbWorkspace"],
    [DB, "../../../utils/dom"],
    [DB, "@/ipc/bindings"],
    [DB, "@tauri-apps/api/core"],
    [DB, "react"],
    [SHARED, "../types"],
    [SHELL, "../workspaces/es/EsWorkspace"],
    [SHELL, "@db/DbWorkspace"],
  ])("允许 %s 导入 %s", async (file, specifier) => {
    for (const code of [
      `import "${specifier}";`,
      `export type A = import("${specifier}").A;`,
      `export const load = () => import("${specifier}");`,
    ]) {
      expect(await problems(file, code), code).toEqual([]);
    }
  });

  it("动态导入的路径必须能静态确定", async () => {
    const code = "export const load = (name: string) => import(`../../${name}/index`);";
    expect(await problems(DB, code)).toEqual([RULE]);
  });

  it("保留 antd 限制", async () => {
    expect(await problems(DB, 'import "antd";')).toEqual(["no-restricted-imports"]);
    expect(await problems(SHELL, 'import "@ant-design/icons";')).toEqual(["no-restricted-imports"]);
  });
});
