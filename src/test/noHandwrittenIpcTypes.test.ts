// @vitest-environment node
import { ESLint } from "eslint";
import { describe, expect, it } from "vitest";

const RULE = "studio/no-handwritten-ipc-types";
const FILE = "src/workspaces/db/types/index.ts";

// 使用仓库自己的 ESLint 配置，只运行这一条规则。
const eslint = new ESLint({ ruleFilter: ({ ruleId }) => ruleId === RULE });

async function lint(code: string) {
  const [result] = await eslint.lintText(code, { filePath: FILE });
  return result.messages.map((message) => message.ruleId ?? message.message);
}

const IMPORT = 'import type { ColumnInfo_Serialize, DataEndpoint } from "../../../ipc/bindings";\n';

describe("no-handwritten-ipc-types", () => {
  it.each([
    ["interface", "export interface DataEndpoint { database: string }"],
    ["对象类型", "export type DataEndpoint = { database: string };"],
    ["未导出的类型", "type DataEndpoint = { database: string };\nexport type Local = DataEndpoint;"],
    ["只区分收发形态的类型", "export type ColumnInfo = { name: string };"],
    ["字面量联合", 'export type DataTaskMode = "merge" | "mirror";'],
    ["字段引用绑定类型的手写结构", `${IMPORT}export type DataTaskRequest = { source: DataEndpoint };`],
  ])("报告手写的%s", async (_, code) => {
    expect(await lint(code)).toEqual([RULE]);
  });

  it.each([
    ["直接导出", 'export type { DataEndpoint } from "../../../ipc/bindings";'],
    ["别名", `${IMPORT}export type ColumnInfo = ColumnInfo_Serialize;`],
    ["派生", `${IMPORT}export type ColumnInfo = Omit<ColumnInfo_Serialize, "name"> & { name: "id" };`],
    ["路径别名导入", 'import type * as Ipc from "@/ipc/bindings";\nexport type DataEndpoint = Ipc.DataEndpoint;'],
    ["声明后导入", `export type ColumnInfo = ColumnInfo_Serialize;\n${IMPORT}`],
    ["不同名的类型", "export interface ActiveConnection { id: string }"],
  ])("允许%s", async (_, code) => {
    expect(await lint(code)).toEqual([]);
  });
});
