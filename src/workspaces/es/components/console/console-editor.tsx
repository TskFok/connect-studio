import Editor, { type Monaco } from "@monaco-editor/react";
import type * as MonacoTypes from "monaco-editor/esm/vs/editor/editor.api";
import { configureMonaco, monaco } from "../../lib/monaco-runtime";
import { useEffect, useMemo, useRef } from "react";
import {
  DEFAULT_CLUSTER_METADATA,
  type ConsoleAutocompleteContext,
  provideConsoleCompletionItems,
  type ConsoleBodyDiagnostic,
  validateConsoleContent,
} from "../../lib/console-autocomplete";
import { parseConsoleRequestContext } from "../../lib/console-autocomplete/request-context";
import { createConsoleValidationScheduler } from "../../lib/console-autocomplete/validation-scheduler";
import { useEsHost } from "../../providers/workspace-context";

configureMonaco();

const EMPTY_AUTOCOMPLETE_CONTEXT: ConsoleAutocompleteContext = {
  indexNames: [],
  aliasNames: [],
  historyTargetNames: [],
  fieldNames: [],
  fieldNamesByTarget: {},
  cluster: DEFAULT_CLUSTER_METADATA,
  request: parseConsoleRequestContext(""),
};

const modelAutocompleteContext = new WeakMap<MonacoTypes.editor.ITextModel, ConsoleAutocompleteContext>();
let languageConfigured = false;

let cachedOverflowWidgetsDomNode: HTMLElement | null = null;

function getOverflowWidgetsDomNode(): HTMLElement | undefined {
  if (typeof document === "undefined") {
    return undefined;
  }

  if (cachedOverflowWidgetsDomNode && cachedOverflowWidgetsDomNode.isConnected) {
    return cachedOverflowWidgetsDomNode;
  }

  const host = document.createElement("div");
  host.className = "monaco-editor es-console-overflow-widgets";
  host.style.position = "absolute";
  host.style.top = "0";
  host.style.left = "0";
  host.style.zIndex = "9999";
  document.body.appendChild(host);
  cachedOverflowWidgetsDomNode = host;
  return host;
}

const MARKER_OWNER = "es-console-validator";

function publishConsoleDiagnostics(
  model: MonacoTypes.editor.ITextModel,
  diagnostics: ConsoleBodyDiagnostic[],
) {
  monaco.editor.setModelMarkers(
    model,
    MARKER_OWNER,
    diagnostics.map((diag) => ({
      message: diag.message,
      startLineNumber: diag.startLineNumber,
      startColumn: diag.startColumn,
      endLineNumber: diag.endLineNumber,
      endColumn: diag.endColumn,
      severity:
        diag.severity === "error"
          ? monaco.MarkerSeverity.Error
          : monaco.MarkerSeverity.Warning,
    })),
  );
}

function runConsoleValidation(model: MonacoTypes.editor.ITextModel) {
  publishConsoleDiagnostics(model, validateConsoleContent(model.getValue()));
}

function registerLanguage(monacoInstance: Monaco) {
  if (languageConfigured) return;
  if (!monacoInstance.languages.getLanguages().some((item) => item.id === "es-console")) {
    monacoInstance.languages.register({ id: "es-console" });
  }
  monacoInstance.languages.setMonarchTokensProvider("es-console", {
    tokenizer: {
      root: [
        [/^(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS)\b/, "keyword"],
        [/\/[^\s]*/, "string.escape"],
        [/".*?"/, "string"],
        [/[{}[\]]/, "delimiter"],
        [/-?\d+(\.\d+)?/, "number"],
        [/(true|false|null)\b/, "keyword"],
      ],
    },
  });

  monacoInstance.languages.setLanguageConfiguration("es-console", {
    brackets: [
      ["{", "}"],
      ["[", "]"],
      ["(", ")"],
    ],
    autoClosingPairs: [
      { open: "{", close: "}" },
      { open: "[", close: "]" },
      { open: "(", close: ")" },
      { open: '"', close: '"', notIn: ["string"] },
    ],
    surroundingPairs: [
      { open: "{", close: "}" },
      { open: "[", close: "]" },
      { open: "(", close: ")" },
      { open: '"', close: '"' },
    ],
    indentationRules: {
      increaseIndentPattern: /^.*(\{[^}"']*|\[[^\]"']*)$/,
      decreaseIndentPattern: /^\s*[}\]],?\s*$/,
    },
    onEnterRules: [
      {
        beforeText: /^.*(\{|\[)\s*$/,
        afterText: /^\s*(\}|\]).*$/,
        action: {
          indentAction: monacoInstance.languages.IndentAction.IndentOutdent,
        },
      },
      {
        beforeText: /^.*(\{|\[)\s*$/,
        action: {
          indentAction: monacoInstance.languages.IndentAction.Indent,
        },
      },
    ],
  });

  monacoInstance.editor.defineTheme("es-console-theme", {
    base: "vs",
    inherit: true,
    rules: [
      { token: "keyword", foreground: "3953c3", fontStyle: "bold" },
      { token: "string.escape", foreground: "2563eb" },
      { token: "string", foreground: "b45309" },
      { token: "number", foreground: "7c3aed" },
      { token: "delimiter", foreground: "0f172a" },
    ],
    colors: {
      "editor.background": "#ffffff",
      "editorLineNumber.foreground": "#7c8ca8",
      "editorLineNumber.activeForeground": "#173369",
      "editorLineNumber.dimmedForeground": "#cbd5e1",
      "editorGutter.background": "#ffffff",
      "editorCursor.foreground": "#3953c3",
      "editor.selectionBackground": "#d7e3fa",
      "editor.lineHighlightBackground": "#f8faff",
    },
  });

  monacoInstance.editor.defineTheme("es-console-theme-dark", {
    base: "vs-dark",
    inherit: true,
    rules: [
      { token: "keyword", foreground: "8ba2ff", fontStyle: "bold" },
      { token: "string.escape", foreground: "60a5fa" },
      { token: "string", foreground: "fbbf24" },
      { token: "number", foreground: "c084fc" },
      { token: "delimiter", foreground: "e2e8f0" },
    ],
    colors: {
      "editor.background": "#161a23",
      "editorLineNumber.foreground": "#64748b",
      "editorLineNumber.activeForeground": "#e2e8f0",
      "editorLineNumber.dimmedForeground": "#475569",
      "editorGutter.background": "#161a23",
      "editorCursor.foreground": "#7c89ff",
      "editor.selectionBackground": "#2a3554",
      "editor.lineHighlightBackground": "#1c2230",
    },
  });

  monacoInstance.languages.registerCompletionItemProvider("es-console", {
    triggerCharacters: ["/", "\"", "_", ".", ":"],
    provideCompletionItems(model, position) {
      const autocompleteContext = modelAutocompleteContext.get(model) ?? EMPTY_AUTOCOMPLETE_CONTEXT;
      return {
        suggestions: provideConsoleCompletionItems(
          monaco,
          model,
          position,
          autocompleteContext,
        ),
      };
    },
  });
  languageConfigured = true;
}
export type ConsoleEditorProps = {
  value: string;
  onChange: (value: string) => void;
  readOnly?: boolean;
  height?: string;
  autocompleteContext?: ConsoleAutocompleteContext;
  onRunShortcut?: () => void;
  onAnalyzeShortcut?: () => void;
};

export function ConsoleEditor({
  value,
  onChange,
  readOnly = false,
  height = "100%",
  autocompleteContext,
  onRunShortcut,
  onAnalyzeShortcut,
}: ConsoleEditorProps) {
  const host = useEsHost();
  const editorRef = useRef<MonacoTypes.editor.IStandaloneCodeEditor | null>(null);
  const modelRef = useRef<MonacoTypes.editor.ITextModel | null>(null);
  const validationRef = useRef<{
    model: MonacoTypes.editor.ITextModel;
    dispose: () => void;
  } | null>(null);
  const runShortcutRef = useRef(onRunShortcut);
  const analyzeShortcutRef = useRef(onAnalyzeShortcut);

  const updateValidation = (model: MonacoTypes.editor.ITextModel | null, editable: boolean) => {
    if (validationRef.current && (validationRef.current.model !== model || !editable)) {
      const previousModel = validationRef.current.model;
      validationRef.current.dispose();
      validationRef.current = null;
      if (!editable && previousModel === model) {
        monaco.editor.setModelMarkers(model, MARKER_OWNER, []);
      }
    }
    if (!model || !editable || validationRef.current) {
      return;
    }

    const scheduler = createConsoleValidationScheduler(model, (diagnostics) => {
      if (modelRef.current === model && validationRef.current?.model === model) {
        publishConsoleDiagnostics(model, diagnostics);
      }
    });
    const subscription = model.onDidChangeContent(() => scheduler.schedule());
    const modelDisposal = model.onWillDispose(() => {
      if (validationRef.current?.model === model) {
        validationRef.current.dispose();
        validationRef.current = null;
      }
      if (modelRef.current === model) {
        modelRef.current = null;
      }
    });
    validationRef.current = {
      model,
      dispose: () => {
        scheduler.dispose();
        subscription.dispose();
        modelDisposal.dispose();
      },
    };
    runConsoleValidation(model);
  };
  const options = useMemo(
    () => ({
      automaticLayout: true,
      minimap: { enabled: false },
      folding: true,
      showFoldingControls: "always" as const,
      fontSize: 14,
      fontFamily: "'SF Mono', 'Monaco', 'Cascadia Mono', 'Menlo', monospace",
      fontLigatures: false,
      lineNumbersMinChars: 3,
      scrollBeyondLastLine: false,
      padding: { top: 12, bottom: 12 },
      readOnly,
      tabSize: 2,
      insertSpaces: true,
      autoIndent: "full" as const,
      autoClosingBrackets: "always" as const,
      autoClosingQuotes: "always" as const,
      autoSurround: "languageDefined" as const,
      formatOnPaste: true,
      formatOnType: true,
      bracketPairColorization: { enabled: true },
      quickSuggestions: {
        other: true,
        comments: false,
        strings: true,
      },
      suggestOnTriggerCharacters: true,
      fixedOverflowWidgets: true,
      overflowWidgetsDomNode: getOverflowWidgetsDomNode(),
      guides: {
        bracketPairs: true,
        indentation: true,
      },
      wordWrap: "on" as const,
      renderLineHighlight: "all" as const,
      smoothScrolling: true,
    }),
    [readOnly],
  );

  useEffect(() => {
    runShortcutRef.current = onRunShortcut;
  }, [onRunShortcut]);

  useEffect(() => {
    analyzeShortcutRef.current = onAnalyzeShortcut;
  }, [onAnalyzeShortcut]);

  useEffect(() => {
    updateValidation(modelRef.current, !readOnly);
  }, [readOnly]);

  useEffect(() => {
    if (!host.active) return;
    const rafId = requestAnimationFrame(() => {
      editorRef.current?.layout?.();
    });
    return () => cancelAnimationFrame(rafId);
  }, [host.active]);

  useEffect(() => () => {
    validationRef.current?.dispose();
    validationRef.current = null;
    modelRef.current = null;
    editorRef.current = null;
  }, []);

  useEffect(() => {
    const model = modelRef.current;
    if (!model) {
      return;
    }

    modelAutocompleteContext.set(model, autocompleteContext ?? EMPTY_AUTOCOMPLETE_CONTEXT);
  }, [autocompleteContext]);

  return (
    <Editor
      beforeMount={registerLanguage}
      onMount={(editor) => {
        editorRef.current = editor;
        const model = editor.getModel();
        modelRef.current = model;
        if (model) {
          modelAutocompleteContext.set(model, autocompleteContext ?? EMPTY_AUTOCOMPLETE_CONTEXT);
          updateValidation(model, !readOnly);
          editor.onDidDispose(() => {
            if (validationRef.current?.model === model) {
              validationRef.current.dispose();
              validationRef.current = null;
            }
            if (modelRef.current === model) {
              modelRef.current = null;
            }
          });
        }

        const textarea = editor.getDomNode()?.querySelector("textarea");
        if (textarea) {
          textarea.setAttribute("spellcheck", "false");
          textarea.setAttribute("autocorrect", "off");
          textarea.setAttribute("autocomplete", "off");
          textarea.setAttribute("autocapitalize", "off");
        }

        if (!readOnly) {
          editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter, () => {
            runShortcutRef.current?.();
          });

          editor.addCommand(
            monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.KeyA,
            () => {
              analyzeShortcutRef.current?.();
            },
          );

          editor.addAction({
            id: "es-console.delete-line",
            label: "删除当前行",
            keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyD],
            run(currentEditor) {
              const action = currentEditor.getAction("editor.action.deleteLines");
              if (!action) {
                return;
              }

              return action.run();
            },
          });

          editor.addAction({
            id: "es-console.format-document",
            label: "格式化 JSON",
            keybindings: [
              monaco.KeyMod.Shift | monaco.KeyMod.Alt | monaco.KeyCode.KeyF,
            ],
            run(currentEditor) {
              return currentEditor.getAction("editor.action.formatDocument")?.run();
            },
          });
        }
      }}
      height={height}
      language="es-console"
      onChange={(nextValue) => onChange(nextValue ?? "")}
      options={options}
      theme={host.theme === "dark" ? "es-console-theme-dark" : "es-console-theme"}
      value={value}
    />
  );
}
