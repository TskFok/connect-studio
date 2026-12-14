import { configureMonaco, monaco } from "../../../utils/monaco-runtime";

const SQL_LANGUAGE_ID = "sql";
let sqlRegistered = false;

export function setupMonacoEditor(): void {
  configureMonaco();
  if (sqlRegistered) return;

  // 文法模块只包含语言数据，可在 StandaloneServices 初始化后加载。
  let grammar: Promise<typeof import("monaco-editor/esm/vs/basic-languages/sql/sql.js")> | undefined;
  const loadGrammar = () => (grammar ??= import("monaco-editor/esm/vs/basic-languages/sql/sql.js"));

  monaco.languages.register({ id: SQL_LANGUAGE_ID, extensions: [".sql"], aliases: ["SQL"] });
  monaco.languages.registerTokensProviderFactory(SQL_LANGUAGE_ID, {
    create: async () => (await loadGrammar()).language,
  });
  monaco.languages.onLanguageEncountered(SQL_LANGUAGE_ID, async () => {
    const { conf } = await loadGrammar();
    monaco.languages.setLanguageConfiguration(SQL_LANGUAGE_ID, conf);
  });
  sqlRegistered = true;
}
