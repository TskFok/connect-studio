import fs from "node:fs";
import path from "node:path";

const BINDINGS = path.resolve(import.meta.dirname, "../../src/ipc/bindings.ts");

/** 绑定导出的类型名；区分收发两种形态的类型以不带后缀的名字为准。 */
const IPC_TYPES = new Set(
  [...fs.readFileSync(BINDINGS, "utf8").matchAll(/^export type (\w+)/gm)].map(([, name]) =>
    name.replace(/_(De)?serialize$/i, ""),
  ),
);
if (IPC_TYPES.size === 0) throw new Error("no-handwritten-ipc-types 未能从绑定中读取类型");

/**
 * 类型是否由 `ipcNames` 中的绑定类型派生。
 * 不进入对象字面量：手写的字段即使引用了绑定类型，整体仍是手写的。
 */
function derives(node, ipcNames) {
  if (!node || node.type === "TSTypeLiteral") return false;
  if (node.type === "Identifier") return ipcNames.has(node.name);
  if (node.type === "TSQualifiedName") return derives(node.left, ipcNames);
  return Object.entries(node).some(
    ([key, value]) =>
      key !== "parent" &&
      (Array.isArray(value) ? value : [value]).some((child) => child?.type && derives(child, ipcNames)),
  );
}

/**
 * 与绑定同名的类型必须从绑定导出或派生，否则 Rust 端改动后 tsc 发现不了。
 * 名字相同但概念不同时，应改用能区分的名字。
 */
export default {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      handwritten:
        "「{{name}}」与 src/ipc/bindings.ts 中的类型同名，请从绑定导出或派生，不要手写字段；若是不同的概念，请改用能区分的名字。",
    },
  },
  create(context) {
    const ipcNames = new Set();

    function report(node) {
      context.report({ node: node.id, messageId: "handwritten", data: { name: node.id.name } });
    }

    return {
      Program(program) {
        // import 可以写在类型声明之后，先收集完再检查。
        for (const node of program.body) {
          if (node.type !== "ImportDeclaration" || !/(^|\/)ipc\/bindings$/.test(node.source.value)) continue;
          for (const { local } of node.specifiers) ipcNames.add(local.name);
        }
      },
      TSInterfaceDeclaration(node) {
        // interface 可以用 extends 派生，但 extends 只会增加字段。
        if (IPC_TYPES.has(node.id.name) && !node.extends.some((base) => derives(base, ipcNames))) report(node);
      },
      TSTypeAliasDeclaration(node) {
        if (IPC_TYPES.has(node.id.name) && !derives(node.typeAnnotation, ipcNames)) report(node);
      },
    };
  },
};
