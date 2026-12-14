import * as monaco from "monaco-editor/esm/vs/editor/editor.api";
import { expect, it, vi } from "vitest";
import { setupMonacoEditor } from "../utils/monacoSetup";

const { loadSqlGrammar } = vi.hoisted(() => ({ loadSqlGrammar: vi.fn() }));

vi.mock("monaco-editor/esm/vs/basic-languages/sql/sql.js", async (importOriginal) => {
  loadSqlGrammar();
  return importOriginal();
});

it("只注册一次 SQL，并在使用时加载高亮规则和语言配置", async () => {
  const register = vi.spyOn(monaco.languages, "register");
  const registerFactory = vi.spyOn(monaco.languages, "registerTokensProviderFactory");
  const onEncountered = vi.spyOn(monaco.languages, "onLanguageEncountered");
  const setConfiguration = vi.spyOn(monaco.languages, "setLanguageConfiguration");

  setupMonacoEditor();
  setupMonacoEditor();

  expect(register).toHaveBeenCalledExactlyOnceWith({
    id: "sql",
    extensions: [".sql"],
    aliases: ["SQL"],
  });
  expect(registerFactory).toHaveBeenCalledExactlyOnceWith("sql", { create: expect.any(Function) });
  expect(onEncountered).toHaveBeenCalledExactlyOnceWith("sql", expect.any(Function));
  expect(loadSqlGrammar).not.toHaveBeenCalled();
  expect(setConfiguration).not.toHaveBeenCalled();

  const [, factory] = registerFactory.mock.calls[0]!;
  const [, encountered] = onEncountered.mock.calls[0]!;
  const [language] = await Promise.all([factory.create(), encountered()]);
  expect(loadSqlGrammar).toHaveBeenCalledTimes(1);
  expect(language).toMatchObject({ tokenPostfix: ".sql", tokenizer: { root: expect.any(Array) } });
  expect(setConfiguration).toHaveBeenCalledExactlyOnceWith(
    "sql",
    expect.objectContaining({
      comments: { lineComment: "--", blockComment: ["/*", "*/"] },
      brackets: expect.arrayContaining([["(", ")"]]),
    }),
  );
});
