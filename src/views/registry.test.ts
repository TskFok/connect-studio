// @vitest-environment node
import { readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { expect, it } from "vitest";

const root = path.resolve(import.meta.dirname, "../..");
const { config } = ts.readConfigFile(path.join(root, "tsconfig.json"), (file) => readFileSync(file, "utf-8"));
const { options } = ts.parseJsonConfigFileContent(config, ts.sys, root);

/** 从入口出发，只沿运行时的静态导入得到全部项目内模块。 */
function staticModules(entry: string): string[] {
  const seen = new Set<string>();
  const visit = (file: string) => {
    if (seen.has(file)) return;
    seen.add(file);
    const source = ts.createSourceFile(file, readFileSync(file, "utf-8"), ts.ScriptTarget.ESNext);
    for (const statement of source.statements) {
      if (!ts.isImportDeclaration(statement) && !ts.isExportDeclaration(statement)) continue;
      if (!statement.moduleSpecifier || !ts.isStringLiteral(statement.moduleSpecifier)) continue;
      if (ts.isImportDeclaration(statement) ? statement.importClause?.isTypeOnly : statement.isTypeOnly) continue;
      const resolved = ts.resolveModuleName(statement.moduleSpecifier.text, file, options, ts.sys).resolvedModule;
      if (resolved && !resolved.isExternalLibraryImport) visit(resolved.resolvedFileName);
    }
  };
  visit(path.join(root, entry));
  return [...seen].map((file) => path.relative(root, file).split(path.sep).join("/"));
}

it("外壳不静态依赖任何工作台，工作台之间也不会一起加载", () => {
  const workspacesIn = (entry: string) =>
    [...new Set(staticModules(entry).flatMap((file) => /^src\/workspaces\/([^/]+)\//.exec(file)?.[1] ?? []))];
  expect(staticModules("src/main.tsx")).toContain("src/views/registry.ts");
  expect(workspacesIn("src/main.tsx")).toEqual([]);
  for (const [view, workspace] of [
    ["terminal", "terminal"], ["db", "db"], ["redis", "redis"], ["es", "es"], ["api", "api"],
  ]) {
    expect(workspacesIn(`src/views/${view}.tsx`), view).toEqual([workspace]);
  }
});
