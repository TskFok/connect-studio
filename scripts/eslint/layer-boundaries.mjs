import path from "node:path";
import ts from "typescript";

const ROOT = path.resolve(import.meta.dirname, "../..");
const SOURCE = path.join(ROOT, "src");

/** `tsconfig.json` 中的路径别名。直接读取配置，新增别名后不需要改动这里。 */
const { compilerOptions } = ts.readConfigFile(path.join(ROOT, "tsconfig.json"), ts.sys.readFile).config;
const ALIASES = Object.entries(compilerOptions.paths).map(([pattern, [target]]) => {
  if (!pattern.endsWith("/*") || !target.endsWith("/*")) {
    throw new Error(`layer-boundaries 不支持路径别名 ${pattern}`);
  }
  return { prefix: pattern.slice(0, -1), directory: path.resolve(ROOT, target.slice(0, -1)) };
});

/** 模块说明符指向的绝对路径；第三方依赖返回 null。只看路径，不要求文件存在。 */
function resolveSpecifier(specifier, importer) {
  if (/^\.{1,2}(\/|$)/.test(specifier)) return path.resolve(path.dirname(importer), specifier);
  const alias = ALIASES.find(({ prefix }) => specifier.startsWith(prefix));
  if (alias) return path.resolve(alias.directory, specifier.slice(alias.prefix.length));
  // tsconfig 设置了 baseUrl，`src/...` 也能通过类型检查；Vite 则支持 `/src/...`。
  if (/^\/?src\//.test(specifier)) return path.join(ROOT, specifier);
  return null;
}

/**
 * 文件所属的层：外壳（src/views、src/main）→ 各工作台 → 共享目录（src 下的其余内容）。
 * `src` 以外的文件返回 null。
 */
function layerOf(file) {
  const relative = path.relative(SOURCE, file).split(path.sep).join("/");
  if (relative.startsWith("..") || path.isAbsolute(relative)) return null;
  const [top, name] = relative.split("/");
  if (top === "workspaces") return { kind: "workspace", name };
  if (top === "views" || /^main(\.|$)/.test(top)) return { kind: "shell" };
  return { kind: "shared" };
}

function violation(from, to) {
  if (from.kind === "shell" || to.kind === "shared") return null;
  if (from.kind === "shared") return "shared";
  if (to.kind === "shell") return "shell";
  return from.name === to.name ? null : "workspace";
}

/** 依赖方向：外壳 → 各工作台 → 共享目录。后端的同类检查见 src-tauri/src/module_dependencies.rs。 */
export default {
  meta: {
    type: "problem",
    schema: [],
    messages: {
      workspace: "工作台之间不能互相导入（{{specifier}}）：共用的代码请移到共享目录。",
      shell: "工作台不能导入外壳 src/views、src/main（{{specifier}}）：共用的代码请移到共享目录。",
      shared: "共享目录不能导入工作台或外壳（{{specifier}}）。",
      dynamic: "import() 的路径必须是字符串字面量，否则无法检查依赖方向。",
    },
  },
  create(context) {
    const from = layerOf(context.filename);
    if (!from || from.kind === "shell") return {};

    function check(source) {
      if (!source) return;
      const specifier =
        source.type === "TemplateLiteral" && source.expressions.length === 0
          ? source.quasis[0].value.cooked
          : source.value;
      if (typeof specifier !== "string") {
        context.report({ node: source, messageId: "dynamic" });
        return;
      }
      const target = resolveSpecifier(specifier, context.filename);
      const to = target && layerOf(target);
      const messageId = to && violation(from, to);
      if (messageId) context.report({ node: source, messageId, data: { specifier } });
    }

    return {
      ImportDeclaration: (node) => check(node.source),
      ExportNamedDeclaration: (node) => check(node.source),
      ExportAllDeclaration: (node) => check(node.source),
      ImportExpression: (node) => check(node.source),
      TSImportType: (node) => check(node.source),
      TSExternalModuleReference: (node) => check(node.expression),
    };
  },
};
