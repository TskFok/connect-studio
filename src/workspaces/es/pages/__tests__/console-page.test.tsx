/**
 * @vitest-environment jsdom
 */
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { flushSync } from "react-dom";
import { toast } from "sonner";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  CONSOLE_ADMIN_PATH,
  CONSOLE_ERROR_LOGS_PATH,
  CONSOLE_STATUS_PATH,
  CONSOLE_STATUS_VISIBLE_STORAGE_KEY,
  CONSOLE_WORKSPACE_PATH,
} from "../../lib/console-error-logs-panel";
import { createDefaultDraft } from "../../lib/storage";
import { DEFAULT_AI_ANALYSIS_SETTINGS } from "../../types/ai-settings";
import type { ConnectionProfile } from "../../types/connections";
import type { ConnectionSearchMetadata, SavedRequest } from "../../types/requests";

const { staticBuildSpy, editorContextRefs, requestListRenderSpy, editorModuleLoaded, aiSettingsGate, aiSettingsMounts } = vi.hoisted(() => ({
  staticBuildSpy: vi.fn(),
  editorContextRefs: [] as unknown[],
  requestListRenderSpy: vi.fn(),
  editorModuleLoaded: vi.fn(),
  aiSettingsMounts: vi.fn(),
  aiSettingsGate: (() => {
    let resolve!: () => void;
    const promise = new Promise<void>((done) => { resolve = done; });
    return { promise, resolve };
  })(),
}));

const connection = {
  id: "conn-1",
  name: "开发集群",
  baseUrl: "https://es.example.com:9200",
  username: "elastic",
  auth: { type: "basic" },
  tls: { mode: "default" },
  environment: "dev",
  readonly: false,
  insecureTls: false,
  sshProfileId: null,
  createdAt: "2026-09-01T00:00:00.000Z",
  updatedAt: "2026-09-01T00:00:00.000Z",
  lastUsedAt: "2026-09-01T00:00:00.000Z",
} satisfies ConnectionProfile;

const savedRequest = {
  id: "req-1",
  connectionId: connection.id,
  name: "健康检查",
  method: "GET",
  path: "/_cluster/health",
  body: "",
  tags: [],
  sortOrder: 0,
  lastResponse: null,
  lastStatus: null,
  lastDurationMs: null,
  updatedAt: "2026-09-01T00:00:00.000Z",
} satisfies SavedRequest;

vi.mock("../../providers/app-state", () => {
  const useAppState = vi.fn();
  return { useAppState, useAppStateField: (key: string) => useAppState()[key], useAppActions: () => useAppState() };
});

vi.mock("../../lib/console-autocomplete", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/console-autocomplete")>();
  return {
    ...actual,
    buildConsoleAutocompleteStaticContext: (...args: Parameters<typeof actual.buildConsoleAutocompleteStaticContext>) => {
      staticBuildSpy();
      return actual.buildConsoleAutocompleteStaticContext(...args);
    },
  };
});

vi.mock("../../components/console/console-request-list", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../components/console/console-request-list")>();
  return {
    ...actual,
    ConsoleRequestList: (props: Parameters<typeof actual.ConsoleRequestList>[0]) => {
      requestListRenderSpy();
      return <actual.ConsoleRequestList {...props} />;
    },
  };
});

vi.mock("../../components/console/status-panel", () => ({
  StatusPanel: () => <div>服务器状态</div>,
}));

vi.mock("../../components/console/admin-panel", () => ({
  AdminPanel: () => <div>治理工作台</div>,
}));

vi.mock("../../components/console/error-logs-panel", () => ({
  ErrorLogsPanel: () => <div>错误日志面板</div>,
}));

vi.mock("../../components/console/console-editor", () => {
  editorModuleLoaded();
  return {
    ConsoleEditor: ({ value, onChange, autocompleteContext, readOnly }: {
      value: string;
      onChange: (value: string) => void;
      autocompleteContext: unknown;
      readOnly?: boolean;
    }) => {
      if (!readOnly) editorContextRefs.push(autocompleteContext);
      return (
        <textarea
          aria-label={readOnly ? "测试响应内容" : "测试请求内容"}
          readOnly={readOnly}
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
      );
    },
  };
});

vi.mock("../../components/console/ai-settings-dialog", async () => {
  await aiSettingsGate.promise;
  const { useEffect } = await import("react");
  return {
    AiSettingsDialog: ({ open }: { open: boolean }) => {
      useEffect(() => { aiSettingsMounts(); }, []);
      return open ? <div role="dialog">AI 设置已加载</div> : null;
    },
  };
});
vi.mock("../../lib/request-analysis", () => ({ analyzeRequestContent: vi.fn() }));
vi.mock("../../lib/ai-generate-client", () => ({ generateRequestContent: vi.fn() }));
vi.mock("../../lib/http-client", () => ({ executeConsoleRequest: vi.fn() }));
vi.mock("../../components/console/ai-analysis-dialog", () => ({
  AiAnalysisDialog: (props: any) => props.open ? <div><button onClick={props.onClose}>关闭分析</button><span>{props.analysisError}</span><span>{props.analysisResult?.meaning}</span><output data-testid="analysis-content">{props.streamingContentText}</output><output data-testid="analysis-reasoning">{props.streamingReasoningText}</output></div> : null,
}));
vi.mock("../../components/console/ai-generate-dialog", () => {
  return { AiGenerateDialog: (props: any) => props.open ? <div><button onClick={() => props.onGenerate("生成查询")}>开始生成</button><button onClick={props.onClose}>关闭生成</button><span>{props.generateError}</span><span>{props.generatedContent}</span><output data-testid="generate-content">{props.streamingContentText}</output><output data-testid="generate-reasoning">{props.streamingReasoningText}</output></div> : null };
});

import { useAppState } from "../../providers/app-state";
import { analyzeRequestContent } from "../../lib/request-analysis";
import { generateRequestContent } from "../../lib/ai-generate-client";
import { executeConsoleRequest } from "../../lib/http-client";
import { ConsolePage } from "../console-page";

const useAppStateMock = vi.mocked(useAppState);

function renderConsolePage(initialEntry: string) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });

  const page = () => (
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <Routes>
          <Route path="/console" element={<ConsolePage />} />
          <Route path="/connections" element={<div>connections-page</div>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>
  );
  const result = render(page());
  return { ...result, rerenderPage: () => result.rerender(page()) };
}

function createLocalStorageMock() {
  const store = new Map<string, string>();
  return {
    getItem: (key: string) => (store.has(key) ? store.get(key)! : null),
    setItem: (key: string, value: string) => {
      store.set(key, value);
    },
    removeItem: (key: string) => {
      store.delete(key);
    },
    clear: () => {
      store.clear();
    },
  };
}

beforeEach(() => {
  staticBuildSpy.mockClear();
  requestListRenderSpy.mockClear();
  editorContextRefs.length = 0;
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    value: createLocalStorageMock(),
  });
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      matches: query.includes("1024px"),
      media: query,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }),
  });

  useAppStateMock.mockReturnValue({
    currentConnection: connection,
    currentDraft: createDefaultDraft(connection.id),
    connections: [connection],
    requestsForCurrentConnection: [savedRequest],
    searchMetadataByConnection: {},
    responsePreviewBytes: 256 * 1024,
    updateDraft: vi.fn(),
    registerPendingDraftFlush: vi.fn(() => vi.fn()),
    flushAppState: vi.fn(async (commit?: () => void) => { commit?.(); }),
    setResponsePreviewBytes: vi.fn(),
    selectSavedRequest: vi.fn(),
    saveRequestFromDraft: vi.fn(),
    updateRequest: vi.fn(),
    bulkUpdateRequestTags: vi.fn(),
    deleteRequest: vi.fn(),
    duplicateRequest: vi.fn(),
    reorderConnectionRequests: vi.fn(),
    importConnectionRequests: vi.fn(),
    refreshSearchMetadata: vi.fn().mockResolvedValue(undefined),
    ensureIndexFields: vi.fn().mockResolvedValue(undefined),
    ensureTargetFields: vi.fn().mockResolvedValue(undefined),
    getPassword: vi.fn().mockResolvedValue(null),
    getSshSecret: vi.fn().mockResolvedValue(null),
    getSshProfileForConnection: vi.fn(() => null),
    recordErrorLog: vi.fn(),
    recordAuditLog: vi.fn(),
    aiSettings: { ...DEFAULT_AI_ANALYSIS_SETTINGS },
    aiApiKeyConfigured: false,
    aiAnalysisHistory: [],
    saveAiSettings: vi.fn(),
    getAiApiKey: vi.fn().mockResolvedValue(null),
    recordAiAnalysisHistory: vi.fn(),
    clearAiAnalysisHistory: vi.fn(),
  } as unknown as ReturnType<typeof useAppState>);
});

it("关闭前注册的回调提交正文和请求名最后输入", async () => {
  const state = useAppStateMock();
  renderConsolePage(CONSOLE_WORKSPACE_PATH);
  const content = await screen.findByRole("textbox", { name: "测试请求内容" });
  const name = screen.getByPlaceholderText(/请求名称（为空时/);
  fireEvent.change(content, { target: { value: "GET /final" } });
  fireEvent.change(name, { target: { value: "最后一字" } });
  const register = vi.mocked(state.registerPendingDraftFlush);
  expect(register).toHaveBeenCalled();
  act(() => register.mock.calls[register.mock.calls.length - 1]![0]());
  const updates = vi.mocked(state.updateDraft).mock.calls.map(([, updater]) => updater(createDefaultDraft(connection.id)));
  expect(updates).toEqual(expect.arrayContaining([
    expect.objectContaining({ content: "GET /final" }),
    expect.objectContaining({ name: "最后一字" }),
  ]));
});

it("切换已保存请求前提交尚未到期的请求名", async () => {
  const state = useAppStateMock();
  renderConsolePage(CONSOLE_WORKSPACE_PATH);
  await screen.findByRole("textbox", { name: "测试请求内容" });
  fireEvent.change(screen.getByPlaceholderText(/请求名称（为空时/), { target: { value: "草稿名末字" } });
  fireEvent.click(screen.getByText("健康检查"));
  const updates = vi.mocked(state.updateDraft).mock.calls.map(([, updater]) => updater(createDefaultDraft(connection.id)));
  expect(updates).toEqual(expect.arrayContaining([expect.objectContaining({ name: "草稿名末字" })]));
});

it("状态面板不额外加载编辑器，切换工作区后保留草稿", async () => {
  const loadCount = editorModuleLoaded.mock.calls.length;
  renderConsolePage(CONSOLE_STATUS_PATH);
  expect(await screen.findByText("服务器状态")).toBeInTheDocument();
  expect(editorModuleLoaded).toHaveBeenCalledTimes(loadCount);

  fireEvent.click(screen.getByRole("button", { name: "控制台" }));
  const input = await screen.findByRole("textbox", { name: "测试请求内容" });
  const loadedCount = editorModuleLoaded.mock.calls.length;
  expect(loadedCount).toBeGreaterThan(0);
  fireEvent.change(input, { target: { value: "GET /draft-check" } });
  fireEvent.click(screen.getByRole("button", { name: "集群状态" }));
  expect(await screen.findByText("服务器状态")).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "控制台" }));
  expect(await screen.findByRole("textbox", { name: "测试请求内容" })).toHaveValue("GET /draft-check");
  expect(editorModuleLoaded).toHaveBeenCalledTimes(loadedCount);
});

describe("ConsolePage 补全上下文", () => {
  it("正文输入不会重新渲染请求列表", async () => {
    renderConsolePage(CONSOLE_WORKSPACE_PATH);
    const input = await screen.findByRole("textbox", { name: "测试请求内容" });
    const initialRenders = requestListRenderSpy.mock.calls.length;
    expect(initialRenders).toBeGreaterThan(0);
    for (let index = 0; index < 20; index++) {
      fireEvent.change(input, { target: { value: `POST /items/_search\n{"size":${index}}` } });
    }

    expect(requestListRenderSpy).toHaveBeenCalledTimes(initialRenders);
  });

  it("正文连续编辑不重建静态元数据，连接与 metadata 更新时重建", async () => {
    const initialMetadata: ConnectionSearchMetadata = {
      connectionId: connection.id,
      indices: ["orders"],
      aliases: [],
      fields: ["price"],
      fieldsByIndex: { orders: ["price"] },
      aliasToIndices: {},
      cluster: {
        product: "unknown",
        version: { number: null, major: null, minor: null },
        distribution: null,
        buildFlavor: null,
        license: { type: null, status: null, source: "unknown" },
      },
      fetchedAt: "2026-09-28T00:00:00.000Z",
      expiresAt: "2099-01-01T00:00:00.000Z",
    };
    const initialState = useAppStateMock();
    useAppStateMock.mockReturnValue({
      ...initialState,
      searchMetadataByConnection: { [connection.id]: initialMetadata },
    } as ReturnType<typeof useAppState>);
    const view = renderConsolePage(CONSOLE_WORKSPACE_PATH);
    const input = await screen.findByRole("textbox", { name: "测试请求内容" });

    expect(staticBuildSpy).toHaveBeenCalledTimes(1);
    fireEvent.change(input, { target: { value: "POST /orders/_search\n{}" } });
    const firstContext = editorContextRefs[editorContextRefs.length - 1];
    for (let i = 0; i < 100; i += 1) {
      fireEvent.change(input, { target: { value: `POST /orders/_search\n${"x".repeat(i + 1)}` } });
    }
    expect(staticBuildSpy).toHaveBeenCalledTimes(1);
    expect(editorContextRefs[editorContextRefs.length - 1]).toBe(firstContext);

    const otherConnection = { ...connection, id: "conn-2", name: "另一集群" };
    useAppStateMock.mockReturnValue({
      ...initialState,
      currentConnection: otherConnection,
      currentDraft: createDefaultDraft(otherConnection.id),
      connections: [connection, otherConnection],
      requestsForCurrentConnection: [],
      searchMetadataByConnection: { [connection.id]: initialMetadata },
    } as ReturnType<typeof useAppState>);
    view.rerenderPage();
    expect(staticBuildSpy).toHaveBeenCalledTimes(2);

    const replacementMetadata = { ...initialMetadata, connectionId: otherConnection.id, fields: ["new.field"] };
    useAppStateMock.mockReturnValue({
      ...initialState,
      currentConnection: otherConnection,
      currentDraft: createDefaultDraft(otherConnection.id),
      connections: [connection, otherConnection],
      requestsForCurrentConnection: [],
      searchMetadataByConnection: { [otherConnection.id]: replacementMetadata },
    } as ReturnType<typeof useAppState>);
    view.rerenderPage();
    expect(staticBuildSpy).toHaveBeenCalledTimes(3);
  });
});

describe("ConsolePage right pane", () => {
  it("带 workspace=1 进入时即使已持久化状态面板也展示请求工作区", async () => {
    window.localStorage.setItem(CONSOLE_STATUS_VISIBLE_STORAGE_KEY, "true");

    renderConsolePage(CONSOLE_WORKSPACE_PATH);

    await waitFor(() => {
      expect(screen.getByText("格式化 JSON")).toBeInTheDocument();
    });
    expect(screen.queryByText("服务器状态")).not.toBeInTheDocument();
    expect(screen.queryByText("治理工作台")).not.toBeInTheDocument();
  });

  it("无面板参数进入时恢复已持久化的状态面板", async () => {
    window.localStorage.setItem(CONSOLE_STATUS_VISIBLE_STORAGE_KEY, "true");

    renderConsolePage("/console");

    await waitFor(() => {
      expect(screen.getByText("服务器状态")).toBeInTheDocument();
    });
    expect(screen.queryByText("格式化 JSON")).not.toBeInTheDocument();
  });

  it("带 status=1 进入时打开状态面板", async () => {
    renderConsolePage(CONSOLE_STATUS_PATH);

    await waitFor(() => {
      expect(screen.getByText("服务器状态")).toBeInTheDocument();
    });
    expect(screen.queryByText("格式化 JSON")).not.toBeInTheDocument();
  });

  it("点击控制台按钮从状态面板切回请求工作区", async () => {
    renderConsolePage(CONSOLE_STATUS_PATH);

    await waitFor(() => {
      expect(screen.getByText("服务器状态")).toBeInTheDocument();
    });

    const navigation = screen.getByRole("navigation", { name: "工作区导航" });
    expect(navigation.closest(".es-sheet-header")?.closest(".cs-sheet")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "集群状态" })).toHaveAttribute("aria-pressed", "true");
    const sidebarResizer = screen.getByRole("separator", { name: /拖动调整侧边栏宽度/ });
    expect(sidebarResizer).toHaveClass("cs-side-resizer");
    fireEvent.click(screen.getByRole("button", { name: "隐藏侧边栏 (⌘B)" }));
    expect(sidebarResizer).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "显示连接与请求" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "控制台" }));

    await waitFor(() => {
      expect(screen.getByText("格式化 JSON")).toBeInTheDocument();
    });
    expect(screen.getByText("请求内容")).toBeInTheDocument();
    expect(screen.getByText("返回内容")).toBeInTheDocument();
    expect(screen.queryByText("服务器状态")).not.toBeInTheDocument();
  });

  it("连接管理入口在侧栏，点击后进入连接管理页", async () => {
    renderConsolePage("/console");

    const backButton = await screen.findByRole("button", { name: "返回连接管理" });
    expect(backButton.closest("aside")).toHaveClass("app-sidebar");
    expect(screen.queryByRole("button", { name: "连接管理" })).not.toBeInTheDocument();

    fireEvent.click(backButton);

    expect(screen.getByText("connections-page")).toBeInTheDocument();
  });

  it("侧栏隐藏后顶栏恢复连接管理入口", async () => {
    renderConsolePage("/console");

    fireEvent.click(await screen.findByRole("button", { name: "隐藏侧边栏 (⌘B)" }));
    expect(screen.queryByRole("button", { name: "返回连接管理" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "连接管理" }));

    expect(screen.getByText("connections-page")).toBeInTheDocument();
  });

  it.each([
    ["集群状态", CONSOLE_STATUS_PATH, "服务器状态"],
    ["索引治理", CONSOLE_ADMIN_PATH, "治理工作台"],
    ["错误日志", CONSOLE_ERROR_LOGS_PATH, "错误日志面板"],
  ] as const)("在%s页点击已保存请求时切回控制台", async (label, path, panelText) => {
    const selectSavedRequest = vi.fn();
    useAppStateMock.mockReturnValue({
      ...useAppStateMock(),
      selectSavedRequest,
    } as unknown as ReturnType<typeof useAppState>);

    renderConsolePage(path);

    await waitFor(() => {
      expect(screen.getByText(panelText)).toBeInTheDocument();
    });
    expect(screen.queryByText("格式化 JSON")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: label })).toHaveAttribute("aria-pressed", "true");

    fireEvent.click(screen.getByText("健康检查"));

    await waitFor(() => {
      expect(screen.getByText("格式化 JSON")).toBeInTheDocument();
    });
    expect(screen.getByText("请求内容")).toBeInTheDocument();
    expect(screen.queryByText(panelText)).not.toBeInTheDocument();
    expect(selectSavedRequest).toHaveBeenCalledWith(savedRequest.id);
  });

  it("在状态页点击新建时切回控制台", async () => {
    const createdRequest = {
      ...savedRequest,
      id: "req-new",
      name: "未命名请求",
    } satisfies SavedRequest;
    const selectSavedRequest = vi.fn();
    const saveRequestFromDraft = vi.fn().mockReturnValue(createdRequest);
    const flushAppState = vi.fn(async (commit?: () => void) => { commit?.(); });
    useAppStateMock.mockReturnValue({
      ...useAppStateMock(),
      selectSavedRequest,
      saveRequestFromDraft,
      flushAppState,
    } as unknown as ReturnType<typeof useAppState>);

    renderConsolePage(CONSOLE_STATUS_PATH);

    await waitFor(() => {
      expect(screen.getByText("服务器状态")).toBeInTheDocument();
    });
    expect(screen.queryByText("格式化 JSON")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "新建" }));

    await waitFor(() => {
      expect(screen.getByText("格式化 JSON")).toBeInTheDocument();
    });
    expect(screen.getByText("请求内容")).toBeInTheDocument();
    expect(screen.queryByText("服务器状态")).not.toBeInTheDocument();
    expect(saveRequestFromDraft).toHaveBeenCalledOnce();
    await waitFor(() => expect(flushAppState).toHaveBeenCalledOnce());
    expect(selectSavedRequest).toHaveBeenCalledWith(createdRequest.id);
  });

  it("在状态页点击复制请求时切回控制台", async () => {
    const duplicatedRequest = {
      ...savedRequest,
      id: "req-copy",
      name: "健康检查 副本",
    } satisfies SavedRequest;
    const selectSavedRequest = vi.fn();
    const duplicateRequest = vi.fn().mockReturnValue(duplicatedRequest);
    useAppStateMock.mockReturnValue({
      ...useAppStateMock(),
      selectSavedRequest,
      duplicateRequest,
    } as unknown as ReturnType<typeof useAppState>);

    renderConsolePage(CONSOLE_STATUS_PATH);

    await waitFor(() => {
      expect(screen.getByText("服务器状态")).toBeInTheDocument();
    });
    expect(screen.queryByText("格式化 JSON")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "复制请求" }));

    await waitFor(() => {
      expect(screen.getByText("格式化 JSON")).toBeInTheDocument();
    });
    expect(screen.getByText("请求内容")).toBeInTheDocument();
    expect(screen.queryByText("服务器状态")).not.toBeInTheDocument();
    expect(duplicateRequest).toHaveBeenCalledWith(savedRequest.id, "健康检查 副本");
    expect(selectSavedRequest).toHaveBeenCalledWith(duplicatedRequest.id);
  });

  it("AI 设置加载期间点击或按 Escape 均可关闭，重新打开不重新挂载", async () => {
    renderConsolePage(CONSOLE_WORKSPACE_PATH);
    fireEvent.click(screen.getByRole("button", { name: "AI 分析设置" }));
    expect(screen.getByRole("status", { name: "正在加载 AI 设置" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "取消加载" }));
    expect(screen.queryByRole("status", { name: "正在加载 AI 设置" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "AI 分析设置" }));
    expect(screen.getByRole("status", { name: "正在加载 AI 设置" })).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("status", { name: "正在加载 AI 设置" }), { key: "Escape" });
    expect(screen.queryByRole("status", { name: "正在加载 AI 设置" })).not.toBeInTheDocument();

    await act(async () => { aiSettingsGate.resolve(); await aiSettingsGate.promise; });
    expect(screen.queryByText("AI 设置已加载")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "AI 分析设置" }));
    expect(await screen.findByText("AI 设置已加载")).toBeInTheDocument();
    expect(aiSettingsMounts).toHaveBeenCalledTimes(1);
  });
});

it("将请求路径的多个目标一次交给批量字段入口，并展示截断提示", async () => {
  const initial = useAppStateMock();
  const ensureTargetFields = vi.fn().mockResolvedValue(["buyer", "price"]);
  useAppStateMock.mockReturnValue({
    ...initial,
    currentDraft: { ...createDefaultDraft(connection.id), content: "GET /orders,sales/_search" },
    ensureTargetFields,
    searchMetadataByConnection: { [connection.id]: {
      connectionId: connection.id, connectionUpdatedAt: connection.updatedAt,
      indices: ["orders"], aliases: ["sales"], fields: ["buyer"], fieldsByIndex: { orders: ["buyer"] },
      aliasToIndices: { sales: ["orders"] }, fieldsTruncatedByIndex: { orders: true },
      fieldsFetchedAtByIndex: {}, fetchedAt: "2026-01-01T00:00:00.000Z", expiresAt: "2099-01-01T00:00:00.000Z",
      cluster: { product: "unknown", version: { number: null, major: null, minor: null }, distribution: null, buildFlavor: null, license: { type: null, status: null, source: "unknown" } },
    } },
  });
  renderConsolePage(CONSOLE_WORKSPACE_PATH);
  await waitFor(() => expect(ensureTargetFields).toHaveBeenCalledWith(connection, ["orders", "sales"]));
  expect(ensureTargetFields).toHaveBeenCalledOnce();
  expect(screen.getByText(/字段候选不完整/)).toBeVisible();
});


afterEach(() => vi.unstubAllGlobals());

it.each(["analysis", "generate"] as const)("%s 每帧合并20个增量，关闭后取消并忽略迟到结果", async (kind) => {
  const state = useAppStateMock();
  useAppStateMock.mockReturnValue({ ...state, aiSettings: { ...state.aiSettings, enabled: true, apiKeyRequired: false, baseUrl: "https://ai.example.com", model: "test" } });
  let options: any;
  let resolve!: (value: any) => void;
  const client = kind === "analysis" ? vi.mocked(analyzeRequestContent) : vi.mocked(generateRequestContent);
  client.mockImplementation((input: any) => { options = input; return new Promise<any>(done => { resolve = done; }); });
  const frames = new Map<number, FrameRequestCallback>();
  let sequence = 0;
  vi.stubGlobal("requestAnimationFrame", vi.fn((callback: FrameRequestCallback) => { frames.set(++sequence, callback); return sequence; }));
  vi.stubGlobal("cancelAnimationFrame", vi.fn((id: number) => frames.delete(id)));
  renderConsolePage(CONSOLE_WORKSPACE_PATH);
  await screen.findByRole("textbox", { name: "测试请求内容" });
  fireEvent.click(screen.getByRole("button", { name: kind === "analysis" ? "AI 分析" : "AI 生成" }));
  if (kind === "generate") fireEvent.click(await screen.findByText("开始生成"));
  await waitFor(() => expect(options).toBeDefined());
  await screen.findByTestId(`${kind}-content`);
  for (let index = 0; index < 20; index++) {
    act(() => { options.onStreamDelta({ kind: "content", text: "x" }); options.onStreamDelta({ kind: "reasoning", text: "y" }); });
  }
  expect(screen.getByTestId(`${kind}-content`)).toHaveTextContent(/^$/);
  expect(frames.size).toBe(1);
  act(() => { const pending = [...frames.values()]; frames.clear(); pending.forEach(callback => callback(0)); });
  expect(screen.getByTestId(`${kind}-content`)).toHaveTextContent("x".repeat(20));
  expect(screen.getByTestId(`${kind}-reasoning`)).toHaveTextContent("y".repeat(20));
  act(() => options.onStreamDelta({ kind: "content", text: "pending" }));
  fireEvent.click(screen.getByText(kind === "analysis" ? "关闭分析" : "关闭生成"));
  expect(options.signal.aborted).toBe(true);
  expect(frames.size).toBe(0);
  await act(async () => { options.onStreamDelta({ kind: "content", text: "late" }); resolve(kind === "analysis" ? { source: "ai" } : "late"); });
  expect(state.recordAiAnalysisHistory).not.toHaveBeenCalled();
});

it.each(["取消", "连接", "请求", "卸载"])("运行时%s阻止批次继续与保存", async (action) => {
  const state = useAppStateMock();
  useAppStateMock.mockReturnValue({ ...state, getPassword: vi.fn().mockResolvedValue("test"), currentDraft: { ...createDefaultDraft(connection.id), content: "GET /one\n\nGET /two" } });
  let resolve!: (value: any) => void;
  vi.mocked(executeConsoleRequest).mockReset().mockImplementation(() => new Promise(done => { resolve = done; }));
  const view = renderConsolePage(CONSOLE_WORKSPACE_PATH);
  await screen.findByRole("textbox", { name: "测试请求内容" });
  fireEvent.keyDown(screen.getByPlaceholderText(/请求名称（为空时/), { key: "Enter", metaKey: true });
  await waitFor(() => expect(executeConsoleRequest).toHaveBeenCalledOnce());
  const signal = vi.mocked(executeConsoleRequest).mock.calls[0]![4]!.signal!;
  if (action === "取消") fireEvent.click(await screen.findByRole("button", { name: "取消运行" }));
  if (action === "请求") fireEvent.click(screen.getByText("健康检查"));
  if (action === "卸载") view.unmount();
  if (action === "连接") { useAppStateMock.mockReturnValue({ ...useAppStateMock(), currentConnection: { ...connection, id: "conn-2" } }); view.rerenderPage(); }
  expect(signal.aborted).toBe(true);
  await act(async () => { resolve({ ok: true }); });
  expect(executeConsoleRequest).toHaveBeenCalledOnce();
  expect(state.saveRequestFromDraft).not.toHaveBeenCalled();
  expect(state.recordErrorLog).not.toHaveBeenCalled();
});

it.each([
  ["analysis", "连接"], ["analysis", "请求"], ["analysis", "卸载"],
  ["generate", "连接"], ["generate", "请求"], ["generate", "卸载"],
] as const)("%s 在%s时取消并忽略迟到异常", async (kind, action) => {
  const state = useAppStateMock();
  useAppStateMock.mockReturnValue({ ...state, aiSettings: { ...state.aiSettings, enabled: true, apiKeyRequired: false, baseUrl: "https://ai.example.com", model: "test" } });
  let options: any;
  let reject!: (error: Error) => void;
  const client = kind === "analysis" ? vi.mocked(analyzeRequestContent) : vi.mocked(generateRequestContent);
  client.mockImplementation((input: any) => { options = input; return new Promise<any>((_, fail) => { reject = fail; }); });
  const view = renderConsolePage(CONSOLE_WORKSPACE_PATH);
  await screen.findByRole("textbox", { name: "测试请求内容" });
  fireEvent.click(screen.getByRole("button", { name: kind === "analysis" ? "AI 分析" : "AI 生成" }));
  if (kind === "generate") fireEvent.click(await screen.findByText("开始生成"));
  await waitFor(() => expect(options).toBeDefined());
  if (action === "请求") fireEvent.click(screen.getByText("健康检查"));
  if (action === "卸载") view.unmount();
  if (action === "连接") { useAppStateMock.mockReturnValue({ ...useAppStateMock(), currentConnection: { ...connection, id: "conn-2" } }); view.rerenderPage(); }
  expect(options.signal.aborted).toBe(true);
  await act(async () => { options.onStreamDelta({ kind: "content", text: "late" }); reject(new Error("late failure")); });
  expect(state.recordAiAnalysisHistory).not.toHaveBeenCalled();
  expect(screen.queryByText("late failure")).not.toBeInTheDocument();
  expect(screen.queryByText("late")).not.toBeInTheDocument();
});


it.each([true, false])("首次保存请求不会因草稿ID更新取消正常完成（ok=%s）", async (ok) => {
  const state = useAppStateMock();
  const response = { ok, status: ok ? 200 : 400, statusText: ok ? "OK" : "Bad Request", bodyPreview: "{}", diagnostics: [], errorMessage: ok ? undefined : "fixture failure" };
  vi.mocked(executeConsoleRequest).mockReset().mockResolvedValue(response as any);
  const success = vi.spyOn(toast, "success");
  const error = vi.spyOn(toast, "error");
  let rerenderPage!: () => void;
  useAppStateMock.mockReturnValue({ ...state,
    getPassword: vi.fn().mockResolvedValue("fixture"),
    currentDraft: { ...createDefaultDraft(connection.id), content: 'POST /items/_doc\n{"value":1}' },
    saveRequestFromDraft: vi.fn((payload) => {
      const request = { ...savedRequest, id: "first-save", content: payload.content };
      useAppStateMock.mockReturnValue({ ...useAppStateMock(), currentDraft: { ...createDefaultDraft(connection.id), content: payload.content, activeSavedRequestId: request.id } });
      return request;
    }),
    flushAppState: vi.fn(async (commit) => {
      flushSync(() => { commit?.(); rerenderPage(); });
      await Promise.resolve();
    }),
  });
  const view = renderConsolePage(CONSOLE_WORKSPACE_PATH);
  rerenderPage = view.rerenderPage;
  await screen.findByRole("textbox", { name: "测试请求内容" });
  fireEvent.keyDown(screen.getByPlaceholderText(/请求名称（为空时/), { key: "Enter", metaKey: true });
  await waitFor(() => expect(ok ? state.recordAuditLog : state.recordErrorLog).toHaveBeenCalledOnce());
  expect(vi.mocked(executeConsoleRequest).mock.calls[0]![4]!.signal!.aborted).toBe(false);
  expect(ok ? success : error).toHaveBeenCalled();
  success.mockRestore(); error.mockRestore();
});

it.each(["连接", "请求", "卸载"])("首次保存持久化期间%s仍取消迟到完成通知", async (action) => {
  const state = useAppStateMock();
  vi.mocked(executeConsoleRequest).mockReset().mockResolvedValue({ ok: true, status: 200, bodyPreview: "{}" } as any);
  let rerenderPage!: () => void;
  let finishSaving!: () => void;
  const persistence = new Promise<void>(resolve => { finishSaving = resolve; });
  useAppStateMock.mockReturnValue({ ...state,
    getPassword: vi.fn().mockResolvedValue("fixture"),
    currentDraft: { ...createDefaultDraft(connection.id), content: 'POST /items/_doc\n{"value":1}' },
    saveRequestFromDraft: vi.fn((payload) => {
      const request = { ...savedRequest, id: "first-save", content: payload.content };
      useAppStateMock.mockReturnValue({ ...useAppStateMock(), currentDraft: { ...createDefaultDraft(connection.id), content: payload.content, activeSavedRequestId: request.id } });
      return request;
    }),
    flushAppState: vi.fn(async (commit) => {
      flushSync(() => { commit?.(); rerenderPage(); });
      await persistence;
    }),
  });
  const view = renderConsolePage(CONSOLE_WORKSPACE_PATH);
  rerenderPage = view.rerenderPage;
  await screen.findByRole("textbox", { name: "测试请求内容" });
  fireEvent.keyDown(screen.getByPlaceholderText(/请求名称（为空时/), { key: "Enter", metaKey: true });
  await waitFor(() => expect(useAppStateMock().saveRequestFromDraft).toHaveBeenCalledOnce());
  const signal = vi.mocked(executeConsoleRequest).mock.calls[0]![4]!.signal!;
  expect(signal.aborted).toBe(false);
  if (action === "请求") fireEvent.click(screen.getByText("健康检查"));
  if (action === "卸载") view.unmount();
  if (action === "连接") { useAppStateMock.mockReturnValue({ ...useAppStateMock(), currentConnection: { ...connection, id: "conn-2" } }); view.rerenderPage(); }
  expect(signal.aborted).toBe(true);
  await act(async () => { finishSaving(); });
  expect(state.recordAuditLog).not.toHaveBeenCalled();
  expect(state.recordErrorLog).not.toHaveBeenCalled();
});
