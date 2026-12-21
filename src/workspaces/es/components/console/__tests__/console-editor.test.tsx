/**
 * @vitest-environment jsdom
 */
import { readFileSync } from "node:fs";
import { act, render } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { editorMock, setModelMarkers, registerCompletionItemProvider, setLanguageConfiguration, setMonarchTokensProvider, defineTheme, register } = vi.hoisted(() => ({
  editorMock: vi.fn(),
  setModelMarkers: vi.fn(),
  registerCompletionItemProvider: vi.fn(),
  setLanguageConfiguration: vi.fn(),
  setMonarchTokensProvider: vi.fn(),
  defineTheme: vi.fn(),
  register: vi.fn(),
}));

type MockEditor = {
  getModel: () => MockModel;
  getDomNode: () => null;
  onDidDispose: (callback: () => void) => void;
  addCommand: () => void;
  addAction: () => void;
};

type MockModel = {
  getValue: () => string;
  getVersionId: () => number;
  onDidChangeContent: (callback: () => void) => { dispose: () => void };
  onWillDispose: (callback: () => void) => { dispose: () => void };
  change: (value: string) => void;
  dispose: () => void;
};

function createModel(initialValue = "POST /_search\n["): MockModel {
  let value = initialValue;
  let version = 1;
  const listeners = new Set<() => void>();
  const disposeListeners = new Set<() => void>();
  let disposed = false;
  return {
    getValue: () => {
      if (disposed) throw new Error("disposed model read");
      return value;
    },
    getVersionId: () => {
      if (disposed) throw new Error("disposed model read");
      return version;
    },
    onDidChangeContent(callback) {
      listeners.add(callback);
      return { dispose: () => listeners.delete(callback) };
    },
    onWillDispose(callback) {
      disposeListeners.add(callback);
      return { dispose: () => disposeListeners.delete(callback) };
    },
    change(nextValue) {
      value = nextValue;
      version += 1;
      listeners.forEach((listener) => listener());
    },
    dispose() {
      disposeListeners.forEach((listener) => listener());
      disposed = true;
    },
  };
}

let currentModel: MockModel;
let editorDisposers: Array<() => void>;

function createEditor(model: MockModel): MockEditor {
  return {
    getModel: () => model,
    getDomNode: () => null,
    onDidDispose: (callback) => editorDisposers.push(callback),
    addCommand: vi.fn(),
    addAction: vi.fn(),
  };
}

vi.mock("@monaco-editor/react", () => ({
  default: function MockMonacoEditor(props: { options: unknown; onMount?: (editor: MockEditor) => void }) {
    editorMock(props);
    const { onMount } = props;
    useEffect(() => {
      onMount?.(createEditor(currentModel));
      return () => editorDisposers.forEach((dispose) => dispose());
      // 模拟 Monaco 只在挂载时回调一次 onMount。
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);
    return <div data-testid="monaco-editor" />;
  },
  loader: { config: vi.fn() },
}));

vi.mock("monaco-editor", () => ({
  editor: { setModelMarkers, defineTheme },
  languages: {
    getLanguages: () => [],
    register,
    setMonarchTokensProvider,
    setLanguageConfiguration,
    registerCompletionItemProvider,
    IndentAction: { Indent: 1, IndentOutdent: 2 },
  },
  MarkerSeverity: { Error: 8, Warning: 4 },
  KeyMod: { CtrlCmd: 2048, Shift: 1024, Alt: 512 },
  KeyCode: { Enter: 3, KeyA: 31, KeyD: 33, KeyF: 35 },
}));

import { ConsoleEditor } from "../console-editor";
import { EsHostProvider } from "../../../providers/workspace-context";

describe("ConsoleEditor", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    editorMock.mockClear();
    setModelMarkers.mockClear();
    registerCompletionItemProvider.mockClear();
    setLanguageConfiguration.mockClear();
    setMonarchTokensProvider.mockClear();
    defineTheme.mockClear();
    register.mockClear();
    currentModel = createModel();
    editorDisposers = [];
  });

  afterEach(() => vi.useRealTimers());

  it.each([false, true])("为 readOnly=%s 的内容始终显示字段折叠控件", (readOnly) => {
    render(<ConsoleEditor readOnly={readOnly} value={'{\n  "query": {}\n}'} onChange={vi.fn()} />);

    expect(editorMock).toHaveBeenLastCalledWith(
      expect.objectContaining({
        options: expect.objectContaining({
          folding: true,
          showFoldingControls: "always",
          bracketPairColorization: { enabled: true },
        }),
      }),
    );
  });

  it("模型销毁并再次挂载后只注册一次语言和补全", () => {
    const tokenStyle = document.createElement("style");
    tokenStyle.textContent = readFileSync("src/styles/tokens.css", "utf8") + `
      [data-theme="light"], [data-theme="dark"] { --warn: rgb(255, 220, 10); --info: invalid; }
    `;
    document.head.appendChild(tokenStyle);
    const readSurface = (theme: "light" | "dark") => {
      const probe = document.createElement("div");
      probe.dataset.theme = theme;
      document.body.appendChild(probe);
      const surface = getComputedStyle(probe).getPropertyValue("--surface").trim();
      probe.remove();
      expect(surface).toMatch(/^#[\da-f]{6}$/i);
      return surface;
    };
    const lightSurface = readSurface("light");
    const darkSurface = readSurface("dark");
    const renderEditor = (theme: "light" | "dark") => (
      <EsHostProvider value={{ active: true, theme }}>
        <ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />
      </EsHostProvider>
    );

    const first = render(renderEditor("light"));
    const beforeMount = (editorMock.mock.lastCall?.[0] as { beforeMount: (instance: unknown) => void }).beforeMount;
    const monacoInstance = {
      editor: { defineTheme },
      languages: {
        getLanguages: () => [],
        register,
        setMonarchTokensProvider,
        setLanguageConfiguration,
        registerCompletionItemProvider,
        IndentAction: { Indent: 1, IndentOutdent: 2 },
      },
    };
    try {
      beforeMount(monacoInstance);
      expect(editorMock).toHaveBeenLastCalledWith(expect.objectContaining({ theme: "es-console-theme" }));
      first.rerender(renderEditor("dark"));
      expect(editorMock).toHaveBeenLastCalledWith(expect.objectContaining({ theme: "es-console-theme-dark" }));
      first.rerender(renderEditor("light"));
      expect(editorMock).toHaveBeenLastCalledWith(expect.objectContaining({ theme: "es-console-theme" }));
    } finally {
      tokenStyle.remove();
    }
    currentModel.dispose();
    first.unmount();
    currentModel = createModel();
    render(<ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />);
    beforeMount(monacoInstance);

    expect(register).toHaveBeenCalledTimes(1);
    expect(setMonarchTokensProvider).toHaveBeenCalledTimes(1);
    expect(setLanguageConfiguration).toHaveBeenCalledTimes(1);
    expect(defineTheme).toHaveBeenCalledTimes(2);
    expect(defineTheme).toHaveBeenCalledWith("es-console-theme", expect.objectContaining({
      base: "vs",
      colors: expect.objectContaining({ "editor.background": lightSurface, "editorGutter.background": lightSurface }),
    }));
    expect(defineTheme).toHaveBeenCalledWith("es-console-theme-dark", expect.objectContaining({
      base: "vs-dark",
      colors: expect.objectContaining({ "editor.background": darkSurface, "editorGutter.background": darkSurface }),
    }));
    for (const [, theme] of defineTheme.mock.calls) {
      expect(theme.rules.map(({ token }: { token: string }) => token)).not.toContain("string");
      expect(theme.rules.map(({ token }: { token: string }) => token)).not.toContain("string.escape");
    }
    expect(registerCompletionItemProvider).toHaveBeenCalledTimes(1);
  });

  it("does not register validation for a read-only model", () => {
    render(<ConsoleEditor readOnly value={currentModel.getValue()} onChange={vi.fn()} />);
    currentModel.change("POST /_search\n]");
    act(() => vi.advanceTimersByTime(120));
    expect(setModelMarkers).not.toHaveBeenCalled();
  });

  it("publishes markers immediately on editable mount and debounces later edits", () => {
    render(<ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />);
    expect(setModelMarkers).toHaveBeenCalledTimes(1);
    expect(setModelMarkers).toHaveBeenLastCalledWith(
      currentModel,
      "es-console-validator",
      [expect.objectContaining({ message: "未闭合的 [ 数组", startLineNumber: 2 })],
    );
    currentModel.change("POST /_search\n]");
    expect(setModelMarkers).toHaveBeenCalledTimes(1);
    act(() => vi.advanceTimersByTime(120));
    expect(setModelMarkers).toHaveBeenCalledTimes(2);
    expect(setModelMarkers).toHaveBeenLastCalledWith(
      currentModel,
      "es-console-validator",
      [expect.objectContaining({ message: "多余的 ]", startLineNumber: 2 })],
    );
  });

  it("cancels pending markers on unmount", () => {
    const view = render(<ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />);
    currentModel.change("POST /_search\n]");
    view.unmount();
    act(() => vi.advanceTimersByTime(120));
    expect(setModelMarkers).toHaveBeenCalledTimes(1);
  });

  it("clears stale markers when the same model switches to read-only", () => {
    const view = render(<ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />);
    expect(setModelMarkers).toHaveBeenCalledWith(
      currentModel,
      "es-console-validator",
      [expect.objectContaining({ message: "未闭合的 [ 数组" })],
    );
    currentModel.change("POST /_search\n[]");
    view.rerender(<ConsoleEditor readOnly value={currentModel.getValue()} onChange={vi.fn()} />);
    expect(setModelMarkers).toHaveBeenLastCalledWith(currentModel, "es-console-validator", []);
    act(() => vi.advanceTimersByTime(120));
    expect(setModelMarkers).toHaveBeenCalledTimes(2);
  });

  it("cancels the old model timer when Monaco releases that model", () => {
    render(<ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />);
    currentModel.change("POST /_search\n]");
    currentModel.dispose();
    expect(() => act(() => vi.advanceTimersByTime(120))).not.toThrow();
    expect(setModelMarkers).toHaveBeenCalledTimes(1);
  });

  it("cancels the old model timer when another model mounts", () => {
    render(<ConsoleEditor value={currentModel.getValue()} onChange={vi.fn()} />);
    const oldModel = currentModel;
    oldModel.change("POST /_search\n]");
    currentModel = createModel("POST /_search\n{");
    const props = editorMock.mock.lastCall?.[0] as { onMount: (editor: MockEditor) => void };
    act(() => props.onMount(createEditor(currentModel)));
    act(() => vi.advanceTimersByTime(120));
    expect(setModelMarkers).toHaveBeenCalledTimes(2);
    expect(setModelMarkers).toHaveBeenLastCalledWith(
      currentModel,
      "es-console-validator",
      [expect.objectContaining({ message: "未闭合的 { 对象" })],
    );
  });
});
