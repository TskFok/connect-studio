// @vitest-environment node
import { readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { beforeAll, describe, expect, it } from "vitest";

/**
 * 数据库与 ES 命令不得把已保存的明文凭据返回前端。
 *
 * 这里检查返回类型；实际返回值、日志和错误信息由
 * `src-tauri/src/db_ws/commands/connection_credential_tests.rs` 和
 * `src-tauri/src/es/connections_tests.rs` 检查。
 */

const root = path.resolve(import.meta.dirname, "../..");
const bindingsPath = path.join(root, "src/ipc/bindings.ts");

/** 名称表示凭据的字段；`private_key_path` 等是文件路径，不是凭据内容。 */
const CREDENTIAL_NAME =
  /pass(word|phrase|wd)|secret|credential|token|api_?key|private_?key(?!_?path)/i;

/** 在 lib.rs 中注册的命令；`module` 是模块路径，如 `db_ws::commands`。 */
function commandNames(module: string): string[] {
  const lib = readFileSync(path.join(root, "src-tauri/src/lib.rs"), "utf-8");
  const registered = new RegExp(`^\\s*${module}::(?:\\w+::)*(\\w+)`, "gm");
  const names = [...lib.matchAll(registered)].map(([, name]) =>
    name.replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase()),
  );
  return [...new Set(names)];
}

function createProgram(extra = ""): ts.Program {
  const options: ts.CompilerOptions = {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    lib: ["lib.es2022.d.ts", "lib.dom.d.ts"],
    types: [],
    strict: true,
    skipLibCheck: true,
    noEmit: true,
  };
  const host = ts.createCompilerHost(options);
  const readSource = host.getSourceFile.bind(host);
  host.getSourceFile = (file, version) =>
    path.resolve(file) === bindingsPath
      ? ts.createSourceFile(
          file,
          readFileSync(bindingsPath, "utf-8") + extra,
          version,
          true,
        )
      : readSource(file, version);
  return ts.createProgram([bindingsPath], options, host);
}

/** 返回类型中可能携带原文的凭据字段，形如 `connect.config.password`。 */
function plaintextCredentials(
  program: ts.Program,
  objectName: string,
  names?: string[],
): string[] {
  const checker = program.getTypeChecker();
  const source = program.getSourceFile(bindingsPath)!;
  const moduleSymbol = checker.getSymbolAtLocation(source)!;
  const commands = checker
    .getExportsOfModule(moduleSymbol)
    .find(({ name }) => name === objectName)!;
  const commandsType = checker.getTypeOfSymbolAtLocation(commands, source);
  const found: string[] = [];

  /** 凭据字段只能是固定取值（如 `"none" | "saved"`）、布尔值或空值。 */
  const isFixed = (type: ts.Type): boolean =>
    type.isUnion()
      ? type.types.every(isFixed)
      : type.isStringLiteral() ||
        (type.flags &
          (ts.TypeFlags.BooleanLike |
            ts.TypeFlags.Null |
            ts.TypeFlags.Undefined |
            ts.TypeFlags.Void)) !==
          0;

  const walk = (type: ts.Type, at: string, visited: Set<ts.Type>) => {
    if (visited.has(type)) return;
    visited.add(type);
    if (type.isUnionOrIntersection()) {
      type.types.forEach((part) => walk(part, at, visited));
      return;
    }
    if (!(type.flags & ts.TypeFlags.Object)) return;
    if (checker.isArrayType(type) || checker.isTupleType(type)) {
      checker
        .getTypeArguments(type as ts.TypeReference)
        .forEach((item) => walk(item, `${at}[]`, visited));
      return;
    }
    for (const { type: item } of checker.getIndexInfosOfType(type)) {
      walk(item, `${at}[]`, visited);
    }
    for (const property of checker.getPropertiesOfType(type)) {
      const next = checker.getTypeOfSymbolAtLocation(property, source);
      const name = `${at}.${property.name}`;
      if (CREDENTIAL_NAME.test(property.name)) {
        if (!isFixed(next)) found.push(name);
      } else {
        walk(next, name, visited);
      }
    }
  };

  for (const name of names ??
    checker.getPropertiesOfType(commandsType).map((item) => item.name)) {
    const command = checker.getPropertyOfType(commandsType, name);
    if (!command) throw new Error(`bindings.ts 中没有命令 ${name}`);
    const [signature] = checker
      .getTypeOfSymbolAtLocation(command, source)
      .getCallSignatures();
    walk(checker.getAwaitedType(signature.getReturnType())!, name, new Set());
    // 后端也会通过 Channel 参数向前端推送数据。
    for (const parameter of signature.getParameters()) {
      const type = checker.getTypeOfSymbolAtLocation(parameter, source);
      if (type.symbol?.name !== "Channel") continue;
      checker
        .getTypeArguments(type as ts.TypeReference)
        .forEach((item) => walk(item, `${name}(${parameter.name})`, new Set()));
    }
  }
  return found;
}

describe("命令的返回类型", () => {
  let program: ts.Program;
  beforeAll(() => {
    program = createProgram(`
      type Saved<S> = { id: string; password: S; ssh: { password?: S } | null };
      export const leaking = {
        plain: (): Promise<Saved<string>[]> => null!,
        input: (): Promise<Saved<SecretInput>> => null!,
        nested: (): Promise<{ [key in string]: { ssl_pkcs12_password: string | null } }> => null!,
        channel: (progress: Channel<{ passphrase: string }>): Promise<null> => null!,
        safe: (config: Saved<string>): Promise<Saved<SecretStatus>> => null!,
      };
    `);
  });

  it("能识别数组、嵌套对象、映射和 Channel 中的明文凭据", () => {
    expect(plaintextCredentials(program, "leaking")).toEqual([
      "plain[].password",
      "plain[].ssh.password",
      "input.password",
      "input.ssh.password",
      "nested[].ssl_pkcs12_password",
      "channel(progress).passphrase",
    ]);
  });

  it.each([
    {
      module: "db_ws::commands",
      expected: [
        "connect",
        "reconnect",
        "dbSaveConnection",
        "dbTestConnection",
        "listSavedConnections",
        "getSessionInfo",
      ],
      removed: ["getDecryptedConnection"],
    },
    {
      module: "es",
      expected: [
        "loadEsConnections",
        "saveEsConnection",
        "saveEsSshProfile",
        "sendEsRequest",
        "probeEsConnection",
        "executeAiHttpRequest",
        "executeAiHttpRequestStream",
        "getAiApiKeyStatus",
      ],
      removed: [
        "getConnectionPassword",
        "getConnectionSecret",
        "getAiApiKey",
        "executeEsHttpRequest",
        "executeSshHttpRequest",
      ],
    },
  ])("$module 不含明文凭据", ({ module, expected, removed }) => {
    const names = commandNames(module);
    expect(names).toEqual(expect.arrayContaining(expected));
    for (const name of removed) expect(names).not.toContain(name);
    expect(plaintextCredentials(program, "commands", names)).toEqual([]);
  });

  // 未打开工作台时，外壳用这些命令显示数量和全局搜索结果。
  it("目录查询使用的命令不含明文凭据", () => {
    const source = readFileSync(
      path.join(root, "src/views/directory.ts"),
      "utf-8",
    );
    const names = [
      ...new Set(
        [...source.matchAll(/commands\.(\w+)/g)].map(([, name]) => name),
      ),
    ];
    expect(names.sort()).toEqual([
      "apiCountEndpoints",
      "listConnectionSummaries",
      "listConnections",
      "listSavedConnections",
      "loadEsConnections",
    ]);
    expect(plaintextCredentials(program, "commands", names)).toEqual([]);
  });

  it("读取 AI 的 API Key 只得到是否已保存", () => {
    const source = readFileSync(bindingsPath, "utf-8");
    expect(source).toMatch(
      /getAiApiKeyStatus: [^\n]*__TAURI_INVOKE<SecretStatus>/,
    );
  });
});
