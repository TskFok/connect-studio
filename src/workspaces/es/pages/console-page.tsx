import { useMutation } from "@tanstack/react-query";
import {
  Boxes,
  ChevronDown,
  ChevronRight,
  Loader2,
  PanelLeftOpen,
} from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { Navigate, useLocation, useNavigate } from "react-router-dom";
import { toast } from "sonner";
import { getSshTunnelForProfile } from "../lib/connection-security";
import { ConsoleBulkTagsDialog } from "../components/console/console-bulk-tags-dialog";
import { ConsoleContextBreadcrumb } from "../components/console/console-context-breadcrumb";
import { ConsoleExportDialog } from "../components/console/console-export-dialog";
import { ConsoleImportDialog } from "../components/console/console-import-dialog";
import { ConsoleTemplateDialog } from "../components/console/console-template-dialog";
import { LazyConsoleEditor } from "../components/console/lazy-console-editor";
import { ConsoleRequestToolbar } from "../components/console/console-request-toolbar";
import { ConsoleMobileDrawer } from "../components/console/console-mobile-drawer";
import { ConsoleShortcutsDialog } from "../components/console/console-shortcuts-dialog";
import { ConsoleSidebarPanel, type ConsoleSidebarPanelProps } from "../components/console/console-sidebar-panel";
import { ConsoleWorkspaceRightPane } from "../components/console/console-workspace-right-pane";
import { ResponseViewer } from "../components/console/response-viewer";
import { Button } from "../components/ui/button";
import { Card } from "../components/ui/card";
import { Dialog } from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import {
  buildConsoleAutocompleteContextForRequest,
  buildConsoleAutocompleteStaticContext,
  extractIndexNamesFromPath,
} from "../lib/console-autocomplete";
import {
  isConsoleAiAnalysisShortcut,
  isConsoleShortcutsHelpShortcut,
  shouldIgnoreConsoleShortcutTarget,
} from "../lib/console-shortcuts";
import {
  buildConsoleContextBreadcrumbSegments,
  computeSidebarWidthFromDrag,
  isConsoleSidebarToggleShortcut,
  readStoredConsoleSidebarVisible,
  readStoredConsoleSidebarWidth,
  resetConsoleSidebarWidth,
  writeStoredConsoleSidebarVisible,
  writeStoredConsoleSidebarWidth,
  type ConsoleContextBreadcrumbSegment,
} from "../lib/console-sidebar";
import {
  flagsFromConsoleRightPaneMode,
  readInitialConsoleRightPaneMode,
  removeConsoleRightPaneOpenParams,
  resolveConsoleRightPaneFromSearch,
  writeStoredConsoleRightPaneMode,
  type ConsoleWorkspaceRightPaneMode,
} from "../lib/console-error-logs-panel";
import {
  CONSOLE_EDITOR_SPLIT_STORAGE_KEY,
  computeEditorFractionFromDrag,
  readStoredConsoleEditorFraction,
} from "../lib/console-split";
import { lockPanelDragSelection } from "../lib/panel-drag-selection";
import { getConnectionRequests } from "../lib/request-list";
import {
  buildExportFilename,
  buildRequestExportPayload,
  downloadExportContent,
  downloadRequestExport,
  parseRequestImportFile,
  parseRequestImportPayload,
  type RequestExportPayload,
} from "../lib/request-import-export";
import {
  buildEncryptedExportFilename,
  encryptRequestExportPayload,
  isEncryptedRequestExportFile,
  serializeEncryptedRequestExportFile,
} from "../lib/request-export-crypto";
import type { RequestTemplate } from "../lib/request-templates";
import { formatTagsInput, parseTagsInput } from "../lib/request-tags";
import { buildConnectionLogContextFromProfile, buildRequestLogContext } from "../lib/error-logs";
import { extractUnknownErrorDiagnostics, extractUnknownErrorMessage, getResponseErrorMessage } from "../lib/errors";
import { createAiStreamFrame } from "../lib/ai-stream-frame";
import { checkRequestAbort, isRequestAbort } from "../lib/request-cancellation";
import { executeConsoleRequest } from "../lib/http-client";
import { formatConsoleRequest, parseConsoleRequest, parseConsoleRequests } from "../lib/console-parser";
import { analyzeRequestContent, type RequestAnalysisResult } from "../lib/request-analysis";
import { fetchAiModels, isAiAnalysisConfigured, testAiConnection } from "../lib/ai-analysis-client";
import { generateRequestContent } from "../lib/ai-generate-client";
import { MIN_RESPONSE_PREVIEW_BYTES } from "../lib/response-snapshot";
import { classifyRequestSafety } from "../lib/request-safety";
import { getSearchSizeWarning } from "../lib/search-size-warning";
import { formatShanghaiDateTime } from "../lib/time";
import { formatBytes } from "../lib/utils";
import { useAppActions, useAppStateField } from "../providers/app-state";
import { useEsHost } from "../providers/workspace-context";
import { getAiCredentialScope } from "../types/ai-settings";
import type { ConnectionProfile } from "../types/connections";
import type { ConnectionSearchMetadata, ConsoleDraft, ResponseSnapshot, SavedRequest } from "../types/requests";

type RunPayload = {
  signal: AbortSignal;
  connection: ConnectionProfile;
  content: string;
  overwriteRequestId: string | null;
  requestName: string;
};

const ErrorLogsPanel = lazy(() =>
  import("../components/console/error-logs-panel").then(({ ErrorLogsPanel }) => ({ default: ErrorLogsPanel })),
);
const StatusPanel = lazy(() =>
  import("../components/console/status-panel").then(({ StatusPanel }) => ({ default: StatusPanel })),
);
const AdminPanel = lazy(() =>
  import("../components/console/admin-panel").then(({ AdminPanel }) => ({ default: AdminPanel })),
);
const AiAnalysisDialog = lazy(() =>
  import("../components/console/ai-analysis-dialog").then(({ AiAnalysisDialog }) => ({ default: AiAnalysisDialog })),
);
const AiGenerateDialog = lazy(() =>
  import("../components/console/ai-generate-dialog").then(({ AiGenerateDialog }) => ({ default: AiGenerateDialog })),
);
const AiSettingsDialog = lazy(() =>
  import("../components/console/ai-settings-dialog").then(({ AiSettingsDialog }) => ({ default: AiSettingsDialog })),
);

function useHasOpened(open: boolean) {
  const [hasOpened, setHasOpened] = useState(open);
  useEffect(() => {
    if (open) setHasOpened(true);
  }, [open]);
  return open || hasOpened;
}

function LazyDialogFallback({ open, title, onClose }: { open: boolean; title: string; onClose: () => void }) {
  return (
    <Dialog open={open} title={title} onClose={onClose}>
      <p role="status" aria-label={title} className="text-sm text-muted-foreground">请稍候…</p>
      <Button variant="outline" className="mt-4" onClick={onClose}>取消加载</Button>
    </Dialog>
  );
}

const DRAFT_SAVE_DEBOUNCE_MS = 600;
const EMPTY_CONNECTION: ConnectionProfile = {
  id: "__missing_connection__",
  name: "",
  baseUrl: "",
  username: "",
  auth: { type: "basic" },
  tls: { mode: "default" },
  environment: "dev",
  readonly: true,
  insecureTls: false,
  sshProfileId: null,
  createdAt: new Date(0).toISOString(),
  updatedAt: new Date(0).toISOString(),
  lastUsedAt: new Date(0).toISOString(),
};
const EMPTY_DRAFT: ConsoleDraft = {
  connectionId: EMPTY_CONNECTION.id,
  name: "",
  content: "",
  activeSavedRequestId: null,
  response: null,
};

function resolveDraftRequestName(preferredName: string, fallbackName: string | null | undefined, content: string) {
  const manualName = preferredName.trim() || fallbackName?.trim();
  if (manualName) {
    return manualName;
  }

  try {
    const requests = parseConsoleRequests(content);
    if (requests.length > 1) {
      return `多请求（${requests.length} 条）`;
    }
    const parsed = requests[0] ?? parseConsoleRequest(content);
    return `${parsed.method} ${parsed.path}`;
  } catch {
    return "未命名请求";
  }
}

function formatAutocompleteClusterLabel(metadata: ConnectionSearchMetadata | null) {
  const cluster = metadata?.cluster;
  if (!cluster || cluster.product === "unknown") {
    return "集群版本未知";
  }

  const productLabel = cluster.product === "opensearch" ? "OpenSearch" : "Elasticsearch";
  const versionLabel = cluster.version.number ?? "版本未知";
  const licenseLabel = cluster.product === "elasticsearch" && cluster.license.type
    ? ` · ${cluster.license.type}`
    : "";

  return `${productLabel} ${versionLabel}${licenseLabel}`;
}

function buildDuplicateRequestName(sourceName: string, existingNames: string[]) {
  const occupiedNames = new Set(existingNames);
  let candidate = `${sourceName} 副本`;
  let index = 2;

  while (occupiedNames.has(candidate)) {
    candidate = `${sourceName} 副本 ${index}`;
    index += 1;
  }

  return candidate;
}

function buildUntitledRequestName(existingNames: string[]) {
  const occupiedNames = new Set(existingNames);
  let candidate = "未命名请求";
  let index = 2;

  while (occupiedNames.has(candidate)) {
    candidate = `未命名请求 ${index}`;
    index += 1;
  }

  return candidate;
}

const safetyLevelLabels = {
  write: "写入",
  clusterAdmin: "集群管理",
  destructive: "破坏性",
} as const;

function buildSuccessfulRequestAudit(content: string, connection: ConnectionProfile) {
  try {
    const entries = parseConsoleRequests(content).flatMap((request, index) => {
      const safety = classifyRequestSafety(request, connection);
      if (!safety.auditOnSuccess || safety.level === "safe") {
        return [];
      }
      const auditLevel = safety.level as keyof typeof safetyLevelLabels;

      return [{
        index: index + 1,
        method: request.method,
        path: request.path,
        level: auditLevel,
        reasons: safety.reasons,
      }];
    });

    if (entries.length === 0) {
      return null;
    }

    const highestLevel = entries.some((entry) => entry.level === "destructive")
      ? "destructive"
      : entries.some((entry) => entry.level === "clusterAdmin")
        ? "clusterAdmin"
        : "write";
    const targets = entries.map((entry) => `${entry.method} ${entry.path}`).join("，");

    return {
      title: `${safetyLevelLabels[highestLevel]}请求执行成功`,
      summary: `成功执行 ${entries.length} 条需要审计的请求：${targets}`,
      diagnostics: entries.map((entry) => {
        const reason = entry.reasons.length ? `；${entry.reasons.join(" ")}` : "";
        return `第 ${entry.index} 条 ${safetyLevelLabels[entry.level]}请求：${entry.method} ${entry.path}${reason}`;
      }),
    };
  } catch {
    return null;
  }
}

type SidebarActions = Pick<
  ConsoleSidebarPanelProps,
  | "onClose" | "onNavigateConnections" | "onNavigateConsole" | "onNavigateStatus"
  | "onNavigateAdmin" | "onNavigateLogs" | "onCreateRequest" | "onExportClick"
  | "onImportFileSelected" | "onSelectSavedRequest" | "onEditRequest"
  | "onDuplicateRequest" | "onDeleteRequest" | "onReorderRequests"
  | "onToggleSelectionMode" | "onToggleRequestSelection" | "onSelectAllVisible"
  | "onClearSelection" | "onOpenBulkTags"
>;

function useStableSidebarActions(actions: SidebarActions): SidebarActions {
  const latest = useRef(actions);
  useLayoutEffect(() => { latest.current = actions; });
  return useMemo<SidebarActions>(() => ({
    onClose: () => latest.current.onClose(),
    onNavigateConnections: () => latest.current.onNavigateConnections(),
    onNavigateConsole: () => latest.current.onNavigateConsole(),
    onNavigateStatus: () => latest.current.onNavigateStatus(),
    onNavigateAdmin: () => latest.current.onNavigateAdmin(),
    onNavigateLogs: () => latest.current.onNavigateLogs(),
    onCreateRequest: () => latest.current.onCreateRequest(),
    onExportClick: () => latest.current.onExportClick(),
    onImportFileSelected: (file) => latest.current.onImportFileSelected(file),
    onSelectSavedRequest: (id) => latest.current.onSelectSavedRequest(id),
    onEditRequest: (request) => latest.current.onEditRequest(request),
    onDuplicateRequest: (id, name) => latest.current.onDuplicateRequest(id, name),
    onDeleteRequest: (request) => latest.current.onDeleteRequest(request),
    onReorderRequests: (ids) => latest.current.onReorderRequests(ids),
    onToggleSelectionMode: () => latest.current.onToggleSelectionMode(),
    onToggleRequestSelection: (id) => latest.current.onToggleRequestSelection(id),
    onSelectAllVisible: (ids) => latest.current.onSelectAllVisible(ids),
    onClearSelection: () => latest.current.onClearSelection(),
    onOpenBulkTags: () => latest.current.onOpenBulkTags(),
  }), []);
}

export function ConsolePage() {
  const host = useEsHost();
  const navigate = useNavigate();
  const location = useLocation();
  const currentConnection = useAppStateField("currentConnection");
  const currentDraft = useAppStateField("currentDraft");
  const connections = useAppStateField("connections");
  const requestsForCurrentConnection = useAppStateField("requestsForCurrentConnection");
  const searchMetadataByConnection = useAppStateField("searchMetadataByConnection");
  const responsePreviewBytes = useAppStateField("responsePreviewBytes");
  const aiSettings = useAppStateField("aiSettings");
  const aiApiKeyConfigured = useAppStateField("aiApiKeyConfigured");
  const aiAnalysisHistory = useAppStateField("aiAnalysisHistory");
  const {
    updateDraft,
    registerPendingDraftFlush,
    flushAppState,
    setResponsePreviewBytes,
    selectSavedRequest,
    saveRequestFromDraft,
    updateRequest,
    bulkUpdateRequestTags,
    deleteRequest,
    duplicateRequest,
    reorderConnectionRequests,
    importConnectionRequests,
    refreshSearchMetadata,
    ensureTargetFields,
    getPassword,
    getSshSecret,
    getSshProfileForConnection,
    recordErrorLog,
    recordAuditLog,
    saveAiSettings,
    getAiApiKey,
    recordAiAnalysisHistory,
    clearAiAnalysisHistory,
  } = useAppActions();
  const [sidebarVisible, setSidebarVisible] = useState(readStoredConsoleSidebarVisible);
  const [sidebarWidth, setSidebarWidth] = useState(readStoredConsoleSidebarWidth);
  const [sidebarDragging, setSidebarDragging] = useState(false);
  const [rightPaneMode, setRightPaneMode] = useState(() => readInitialConsoleRightPaneMode(location.search));
  const { logsVisible, statusVisible, adminVisible } = flagsFromConsoleRightPaneMode(rightPaneMode);
  const [mobileDrawerOpen, setMobileDrawerOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const sidebarWidthRef = useRef(sidebarWidth);
  sidebarWidthRef.current = sidebarWidth;
  const sidebarDragRef = useRef<{ pointerId: number; startX: number; startWidth: number } | null>(null);
  const [responseExpanded, setResponseExpanded] = useState(true);
  const [editorFraction, setEditorFraction] = useState(readStoredConsoleEditorFraction);
  const [isLgSplit, setIsLgSplit] = useState(
    () => typeof window !== "undefined" && window.matchMedia("(min-width: 1024px)").matches,
  );
  const [splitDragging, setSplitDragging] = useState(false);
  const splitRef = useRef<HTMLDivElement | null>(null);
  const splitDragRef = useRef<{ pointerId: number; startX: number; startFraction: number } | null>(null);
  const editorFractionRef = useRef(editorFraction);
  editorFractionRef.current = editorFraction;
  const [requestDialogOpen, setRequestDialogOpen] = useState(false);
  const [editingRequest, setEditingRequest] = useState<SavedRequest | null>(null);
  const [pendingDelete, setPendingDelete] = useState<SavedRequest | null>(null);
  const [requestName, setRequestName] = useState("");
  const [requestTagsInput, setRequestTagsInput] = useState("");
  const [exportDialogOpen, setExportDialogOpen] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [importDialogOpen, setImportDialogOpen] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [pendingImport, setPendingImport] = useState<{
    fileName: string;
    rawJson: unknown;
    encrypted: boolean;
    payload: RequestExportPayload | null;
  } | null>(null);
  const [templateDialogOpen, setTemplateDialogOpen] = useState(false);
  const [bulkTagsDialogOpen, setBulkTagsDialogOpen] = useState(false);
  const [selectionMode, setSelectionMode] = useState(false);
  const [selectedRequestIds, setSelectedRequestIds] = useState<string[]>([]);
  const [responsePreviewInputKb, setResponsePreviewInputKb] = useState("");
  const [analysisDialogOpen, setAnalysisDialogOpen] = useState(false);
  const [analysisResult, setAnalysisResult] = useState<RequestAnalysisResult | null>(null);
  const [analysisError, setAnalysisError] = useState<string | null>(null);
  const [analysisStreamingReasoning, setAnalysisStreamingReasoning] = useState("");
  const [analysisStreamingContent, setAnalysisStreamingContent] = useState("");
  const [isAnalyzing, setIsAnalyzing] = useState(false);
  const [selectedHistoryId, setSelectedHistoryId] = useState<string | null>(null);
  const [aiSettingsDialogOpen, setAiSettingsDialogOpen] = useState(false);
  const [generateDialogOpen, setGenerateDialogOpen] = useState(false);
  const analysisDialogMounted = useHasOpened(analysisDialogOpen);
  const generateDialogMounted = useHasOpened(generateDialogOpen);
  const aiSettingsDialogMounted = useHasOpened(aiSettingsDialogOpen);
  const [generatedContent, setGeneratedContent] = useState<string | null>(null);
  const [generateError, setGenerateError] = useState<string | null>(null);
  const [generateStreamingReasoning, setGenerateStreamingReasoning] = useState("");
  const [generateStreamingContent, setGenerateStreamingContent] = useState("");
  const [isGenerating, setIsGenerating] = useState(false);
  const analysisControllerRef = useRef<AbortController | null>(null);
  const generateControllerRef = useRef<AbortController | null>(null);
  const runControllerRef = useRef<AbortController | null>(null);
  const savedRunContextRef = useRef<{ connectionId: string; requestId: string; signal: AbortSignal } | null>(null);
  const previousWorkContextRef = useRef({ connectionId: currentConnection?.id, requestId: currentDraft?.activeSavedRequestId });
  const cancelActiveWork = useCallback(() => {
    analysisControllerRef.current?.abort();
    generateControllerRef.current?.abort();
    runControllerRef.current?.abort();
  }, []);
  useEffect(() => {
    const context = { connectionId: currentConnection?.id, requestId: currentDraft?.activeSavedRequestId };
    const previous = previousWorkContextRef.current;
    previousWorkContextRef.current = context;
    if (previous.connectionId === context.connectionId && previous.requestId === context.requestId) return;
    analysisControllerRef.current?.abort();
    generateControllerRef.current?.abort();
    const saved = savedRunContextRef.current;
    // 首次保存会激活新请求，只有这次内部转换不取消正在完成的运行。
    if (!saved || saved.connectionId !== context.connectionId || saved.requestId !== context.requestId
      || saved.signal !== runControllerRef.current?.signal) {
      runControllerRef.current?.abort();
    }
    savedRunContextRef.current = null;
    setIsAnalyzing(false);
    setIsGenerating(false);
  }, [currentConnection?.id, currentDraft?.activeSavedRequestId]);
  useEffect(() => cancelActiveWork, [cancelActiveWork]);
  const closeAnalysis = () => {
    analysisControllerRef.current?.abort();
    setIsAnalyzing(false);
    setAnalysisDialogOpen(false);
  };
  const closeGeneration = () => {
    generateControllerRef.current?.abort();
    setIsGenerating(false);
    setGenerateDialogOpen(false);
  };
  const analysisRequestRef = useRef(0);
  const generateRequestRef = useRef(0);
  const triggerAnalysisRef = useRef<() => void>(() => {});

  useEffect(() => {
    const mq = window.matchMedia("(min-width: 1024px)");
    const update = () => setIsLgSplit(mq.matches);
    update();
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, []);

  useEffect(() => {
    const toggleSidebar = () => {
      if (isLgSplit) {
        setSidebarVisible((current) => {
          const next = !current;
          writeStoredConsoleSidebarVisible(next);
          return next;
        });
      } else {
        setMobileDrawerOpen((current) => !current);
      }
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (!host.active) {
        return;
      }

      const target = event.target as HTMLElement | null;
      const inDialog = Boolean(target?.closest('[role="dialog"]'));

      if (isConsoleSidebarToggleShortcut(event)) {
        if (inDialog) {
          return;
        }

        event.preventDefault();
        toggleSidebar();
        return;
      }

      if (isConsoleShortcutsHelpShortcut(event)) {
        if (shouldIgnoreConsoleShortcutTarget(target)) {
          return;
        }

        event.preventDefault();
        setShortcutsOpen((current) => !current);
        return;
      }

      if (isConsoleAiAnalysisShortcut(event)) {
        if (inDialog || shouldIgnoreConsoleShortcutTarget(target)) {
          return;
        }

        event.preventDefault();
        triggerAnalysisRef.current();
      }
    };

    const handleHostToggleSidebar = () => {
      if (!host.active) return;
      toggleSidebar();
    };

    window.addEventListener("keydown", handleKeyDown);
    window.addEventListener("cs:es-toggle-sidebar", handleHostToggleSidebar);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
      window.removeEventListener("cs:es-toggle-sidebar", handleHostToggleSidebar);
    };
  }, [host.active, isLgSplit]);

  useEffect(() => {
    if (isLgSplit) {
      setMobileDrawerOpen(false);
    }
  }, [isLgSplit]);

  useEffect(() => {
    const nextMode = resolveConsoleRightPaneFromSearch(location.search);
    if (!nextMode) {
      return;
    }

    applyRightPaneMode(nextMode);

    navigate(
      { pathname: location.pathname, search: removeConsoleRightPaneOpenParams(location.search) },
      { replace: true },
    );
  }, [location.pathname, location.search, navigate]);

  const isPanelDragging = sidebarDragging || splitDragging;

  useEffect(() => {
    if (!isPanelDragging) {
      return;
    }

    return lockPanelDragSelection();
  }, [isPanelDragging]);

  const endSidebarDrag = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const drag = sidebarDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      return;
    }

    sidebarDragRef.current = null;
    setSidebarDragging(false);
    writeStoredConsoleSidebarWidth(sidebarWidthRef.current);
  }, []);

  const handleSidebarPointerDown = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      if (!isLgSplit || event.button !== 0) {
        return;
      }

      event.preventDefault();

      sidebarDragRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startWidth: sidebarWidthRef.current,
      };
      setSidebarDragging(true);
      event.currentTarget.setPointerCapture(event.pointerId);
    },
    [isLgSplit],
  );

  const handleSidebarPointerMove = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const drag = sidebarDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      return;
    }

    const next = computeSidebarWidthFromDrag({
      startWidth: drag.startWidth,
      startClientX: drag.startX,
      currentClientX: event.clientX,
    });
    sidebarWidthRef.current = next;
    setSidebarWidth(next);
  }, []);

  const handleSidebarDoubleClick = useCallback(() => {
    const next = resetConsoleSidebarWidth();
    sidebarWidthRef.current = next;
    setSidebarWidth(next);
  }, []);

  const endSplitDrag = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const drag = splitDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      return;
    }

    splitDragRef.current = null;
    setSplitDragging(false);
    try {
      localStorage.setItem(CONSOLE_EDITOR_SPLIT_STORAGE_KEY, String(editorFractionRef.current));
    } catch {
      /* ignore */
    }
  }, []);

  const handleSplitPointerDown = useCallback(
    (event: PointerEvent<HTMLDivElement>) => {
      if (!isLgSplit || event.button !== 0) {
        return;
      }

      event.preventDefault();

      splitDragRef.current = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startFraction: editorFractionRef.current,
      };
      setSplitDragging(true);
      event.currentTarget.setPointerCapture(event.pointerId);
    },
    [isLgSplit],
  );

  const handleSplitPointerMove = useCallback((event: PointerEvent<HTMLDivElement>) => {
    const drag = splitDragRef.current;
    if (!drag || event.pointerId !== drag.pointerId) {
      return;
    }

    const pane = splitRef.current;
    if (!pane) {
      return;
    }

    const width = pane.getBoundingClientRect().width;
    const next = computeEditorFractionFromDrag({
      startFraction: drag.startFraction,
      startClientX: drag.startX,
      currentClientX: event.clientX,
      containerWidth: width,
    });
    editorFractionRef.current = next;
    setEditorFraction(next);
  }, []);

  const aiConfiguredForAnalysis =
    aiSettings.apiKeyRequired ? aiApiKeyConfigured : Boolean(aiSettings.baseUrl.trim() && aiSettings.model.trim());

  async function runAnalysis(content: string) {
    if (isAnalyzing) {
      return;
    }

    analysisControllerRef.current?.abort();
    const controller = new AbortController();
    analysisControllerRef.current = controller;
    const streamFrame = createAiStreamFrame(controller.signal,
      (text) => setAnalysisStreamingReasoning(current => current + text),
      (text) => setAnalysisStreamingContent(current => current + text),
    );
    const requestId = analysisRequestRef.current + 1;
    analysisRequestRef.current = requestId;
    setIsAnalyzing(true);
    setAnalysisResult(null);
    setAnalysisError(null);
    setAnalysisStreamingReasoning("");
    setAnalysisStreamingContent("");
    setSelectedHistoryId(null);
    setAnalysisDialogOpen(true);

    try {
      const apiKey = await getAiApiKey(getAiCredentialScope(aiSettings));
      checkRequestAbort(controller.signal);
      const useAiStream = isAiAnalysisConfigured(aiSettings, apiKey);
      const result = await analyzeRequestContent({
        content,
        aiSettings,
        apiKey,
        signal: controller.signal,
        onStreamDelta: useAiStream ? streamFrame.push : undefined,
      });

      if (controller.signal.aborted || analysisRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      setAnalysisResult(result);
      setAnalysisStreamingReasoning("");
      setAnalysisStreamingContent("");

      if (result.source === "ai") {
        recordAiAnalysisHistory({
          connectionId: currentConnection?.id ?? null,
          connectionName: currentConnection?.name ?? null,
          requestContent: content,
          result,
        });
      } else if (aiSettings.enabled && isAiAnalysisConfigured(aiSettings, apiKey)) {
        toast.message("AI 分析失败，已回退到本地规则分析。");
      }
    } catch (error) {
      if (isRequestAbort(error) || controller.signal.aborted || analysisRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      const message = error instanceof Error ? error.message : "AI 分析失败";
      setAnalysisError(message);
      setAnalysisStreamingReasoning("");
      setAnalysisStreamingContent("");
    } finally {
      streamFrame.finish();
      if (!controller.signal.aborted && analysisRequestRef.current === requestId) {
        setIsAnalyzing(false);
      }
    }
  }

  const runMutation = useMutation({
    mutationFn: async (payload: RunPayload) => {
      const sshProfile = getSshProfileForConnection(payload.connection);
      const [password, sshSecret] = await Promise.all([getPassword(payload.connection), getSshSecret(sshProfile)]);

      checkRequestAbort(payload.signal);
      if (!password) {
        throw new Error("当前连接未找到已保存密码，请回到连接页重新保存。");
      }

      const requests = parseConsoleRequests(payload.content);
      let lastResponse: ResponseSnapshot | null = null;
      for (const [index, request] of requests.entries()) {
        checkRequestAbort(payload.signal);
        const safety = classifyRequestSafety(request, payload.connection);
        if (safety.blocked) {
          throw new Error(`第 ${index + 1} 条请求被阻断：${safety.reasons.join(" ")}`);
        }
        if (safety.requiresConfirmation) {
          const confirmed = window.confirm(
            `第 ${index + 1} 条请求 ${request.method} ${request.path} 被识别为 ${
              safety.level === "destructive" ? "高危破坏性操作" : "集群管理操作"
            }。\n\n${safety.reasons.join("\n")}\n\n确认继续执行？`,
          );
          if (!confirmed) {
            throw new Error("已取消执行高风险请求。");
          }
        }

        lastResponse = await executeConsoleRequest(payload.connection, { password, sshSecret }, request, getSshTunnelForProfile(sshProfile), {
          responsePreviewBytes,
          signal: payload.signal,
        });
        checkRequestAbort(payload.signal);
        if (!lastResponse.ok) {
          return lastResponse;
        }
      }

      if (!lastResponse) {
        throw new Error("请输入请求内容。");
      }
      return lastResponse;
    },
    async onSuccess(response, payload) {
      if (payload.signal.aborted) return;
      let saveErrorMessage: string | null = null;

      try {
        await flushAppState(() => {
          if (payload.signal.aborted) return;
          const saved = saveRequestFromDraft({
            connectionId: payload.connection.id,
            name: payload.requestName,
            content: payload.content,
            response,
            overwriteRequestId: payload.overwriteRequestId,
          });
          savedRunContextRef.current = { connectionId: payload.connection.id, requestId: saved.id, signal: payload.signal };
        });
      } catch (error) {
        saveErrorMessage = error instanceof Error ? error.message : "保存失败";
      } finally {
        savedRunContextRef.current = null;
      }

      if (payload.signal.aborted) return;
      if (!response.ok) {
        const message = getResponseErrorMessage(response, "请求失败");
        recordErrorLog({
          scope: "request-execution",
          title: "请求执行失败",
          summary: message,
          diagnostics: response.diagnostics,
          status: response.status,
          rawResponse: response.bodyPreview,
          connection: buildConnectionLogContextFromProfile(payload.connection, getSshProfileForConnection(payload.connection)),
          request: buildRequestLogContext(payload.content),
        });

        if (saveErrorMessage) {
          toast.error(`${message}，且${saveErrorMessage}`);
          return;
        }

        toast.error(`${message}，当前请求已保存。`);
        return;
      }

      const audit = buildSuccessfulRequestAudit(payload.content, payload.connection);
      if (audit) {
        recordAuditLog({
          scope: "request-audit",
          title: audit.title,
          summary: audit.summary,
          diagnostics: audit.diagnostics,
          status: response.status,
          connection: buildConnectionLogContextFromProfile(payload.connection, getSshProfileForConnection(payload.connection)),
          request: buildRequestLogContext(payload.content),
        });
      }

      if (saveErrorMessage) {
        toast.error(`请求已完成，但${saveErrorMessage}`);
        return;
      }

      toast.success("请求已完成并保存。");
    },
    onError(error, payload) {
      if (payload.signal.aborted || isRequestAbort(error)) return;
      const message = extractUnknownErrorMessage(error, "请求失败");
      toast.error(message);

      recordErrorLog({
        scope: "request-execution",
        title: "请求执行异常",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: buildConnectionLogContextFromProfile(payload.connection, getSshProfileForConnection(payload.connection)),
        request: buildRequestLogContext(payload.content),
      });
    },
  });

  const activeConnection = currentConnection;
  const draft = currentDraft;
  const connectionRequests = useMemo(
    () => (activeConnection ? getConnectionRequests(activeConnection.id, requestsForCurrentConnection) : []),
    [activeConnection, requestsForCurrentConnection],
  );

  const activeRequest = draft?.activeSavedRequestId
    ? requestsForCurrentConnection.find((item) => item.id === draft.activeSavedRequestId) ?? null
    : null;
  const response = draft?.response ?? null;
  const selectedConnection = activeConnection ?? EMPTY_CONNECTION;
  const activeDraftState = draft ?? EMPTY_DRAFT;
  const draftKey = `${selectedConnection.id}:${activeDraftState.activeSavedRequestId ?? "__draft__"}`;

  useEffect(() => {
    setResponsePreviewInputKb(String(Math.round(responsePreviewBytes / 1024)));
  }, [responsePreviewBytes]);
  const [editorContent, setEditorContent] = useState(activeDraftState.content);
  const [draftName, setDraftName] = useState(activeDraftState.name);
  const draftNameRef = useRef(activeDraftState.name);
  const latestDraftNameRef = useRef(activeDraftState.name);
  const lastFlushedNameRef = useRef(activeDraftState.name);
  const draftNameTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const editorContentRef = useRef(activeDraftState.content);
  const latestDraftContentRef = useRef(activeDraftState.content);
  const lastFlushedContentRef = useRef(activeDraftState.content);
  const lastDraftKeyRef = useRef(draftKey);
  const draftSaveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const metadataAutoRefreshRef = useRef<Record<string, string>>({});
  const connectionSearchMetadata = searchMetadataByConnection[selectedConnection.id] ?? null;

  const clearDraftSaveTimer = useCallback(() => {
    if (!draftSaveTimerRef.current) {
      return;
    }

    clearTimeout(draftSaveTimerRef.current);
    draftSaveTimerRef.current = null;
  }, []);

  const clearDraftNameTimer = useCallback(() => {
    if (draftNameTimerRef.current !== null) {
      clearTimeout(draftNameTimerRef.current);
      draftNameTimerRef.current = null;
    }
  }, []);

  const flushDraftName = useCallback(() => {
    if (!activeConnection) return;
    clearDraftNameTimer();
    const nextName = draftNameRef.current;
    if (nextName === latestDraftNameRef.current) return;
    lastFlushedNameRef.current = nextName;
    latestDraftNameRef.current = nextName;
    updateDraft(selectedConnection.id, (currentDraftState) => ({ ...currentDraftState, name: nextName }));
  }, [activeConnection, clearDraftNameTimer, selectedConnection.id, updateDraft]);

  const updateDraftName = useCallback((value: string) => {
    draftNameRef.current = value;
    setDraftName(value);
    clearDraftNameTimer();
    draftNameTimerRef.current = setTimeout(flushDraftName, 300);
  }, [clearDraftNameTimer, flushDraftName]);

  const flushEditorContent = useCallback(() => {
    if (!activeConnection) {
      return;
    }
    clearDraftSaveTimer();
    const nextContent = editorContentRef.current;
    if (nextContent === latestDraftContentRef.current) {
      return;
    }

    lastFlushedContentRef.current = nextContent;
    latestDraftContentRef.current = nextContent;
    updateDraft(selectedConnection.id, (currentDraftState) => ({
      ...currentDraftState,
      content: nextContent,
    }));
  }, [activeConnection, clearDraftSaveTimer, selectedConnection.id, updateDraft]);

  const updateEditorContent = useCallback(
    (value: string) => {
      editorContentRef.current = value;
      setEditorContent(value);
      clearDraftSaveTimer();
      draftSaveTimerRef.current = setTimeout(() => {
        flushEditorContent();
      }, DRAFT_SAVE_DEBOUNCE_MS);
    },
    [clearDraftSaveTimer, flushEditorContent],
  );
  const flushEditorContentRef = useRef(flushEditorContent);
  const flushDraftNameRef = useRef(flushDraftName);

  useEffect(() => {
    flushEditorContentRef.current = flushEditorContent;
    flushDraftNameRef.current = flushDraftName;
  }, [flushDraftName, flushEditorContent]);

  useEffect(() => registerPendingDraftFlush(() => {
    flushEditorContentRef.current();
    flushDraftNameRef.current();
  }), [registerPendingDraftFlush]);

  useEffect(() => {
    latestDraftContentRef.current = activeDraftState.content;
  }, [activeDraftState.content]);

  useEffect(() => {
    if (lastDraftKeyRef.current !== draftKey) {
      clearDraftSaveTimer();
      clearDraftNameTimer();
      lastDraftKeyRef.current = draftKey;
      lastFlushedNameRef.current = activeDraftState.name;
      latestDraftNameRef.current = activeDraftState.name;
      draftNameRef.current = activeDraftState.name;
      setDraftName(activeDraftState.name);
      lastFlushedContentRef.current = activeDraftState.content;
      latestDraftContentRef.current = activeDraftState.content;
      editorContentRef.current = activeDraftState.content;
      setEditorContent(activeDraftState.content);
      return;
    }

    latestDraftNameRef.current = activeDraftState.name;
    if (activeDraftState.name !== lastFlushedNameRef.current && activeDraftState.name !== draftNameRef.current) {
      clearDraftNameTimer();
      lastFlushedNameRef.current = activeDraftState.name;
      draftNameRef.current = activeDraftState.name;
      setDraftName(activeDraftState.name);
    }

    if (
      activeDraftState.content !== lastFlushedContentRef.current &&
      activeDraftState.content !== editorContentRef.current
    ) {
      clearDraftSaveTimer();
      lastFlushedContentRef.current = activeDraftState.content;
      latestDraftContentRef.current = activeDraftState.content;
      editorContentRef.current = activeDraftState.content;
      setEditorContent(activeDraftState.content);
    }
  }, [activeDraftState.content, activeDraftState.name, clearDraftNameTimer, clearDraftSaveTimer, draftKey]);

  useEffect(() => () => {
    flushEditorContentRef.current();
    flushDraftNameRef.current();
  }, []);

  const autocompleteStaticContext = useMemo(
    () => buildConsoleAutocompleteStaticContext(requestsForCurrentConnection, connectionSearchMetadata),
    [requestsForCurrentConnection, connectionSearchMetadata],
  );
  const requestFirstLine = editorContent.split(/\r?\n/, 1)[0]?.trim() ?? "";
  const autocompleteContext = useMemo(
    () => buildConsoleAutocompleteContextForRequest(autocompleteStaticContext, requestFirstLine),
    [autocompleteStaticContext, requestFirstLine],
  );

  async function runGeneration(description: string) {
    if (isGenerating) {
      return;
    }

    generateControllerRef.current?.abort();
    const controller = new AbortController();
    generateControllerRef.current = controller;
    const streamFrame = createAiStreamFrame(controller.signal,
      (text) => setGenerateStreamingReasoning(current => current + text),
      (text) => setGenerateStreamingContent(current => current + text),
    );
    const requestId = generateRequestRef.current + 1;
    generateRequestRef.current = requestId;
    setIsGenerating(true);
    setGeneratedContent(null);
    setGenerateError(null);
    setGenerateStreamingReasoning("");
    setGenerateStreamingContent("");

    try {
      const apiKey = await getAiApiKey(getAiCredentialScope(aiSettings));
      checkRequestAbort(controller.signal);
      const useAiStream = isAiAnalysisConfigured(aiSettings, apiKey);
      const content = await generateRequestContent({
        description,
        aiSettings,
        apiKey,
        context: {
          indexNames: autocompleteContext.indexNames,
          aliasNames: autocompleteContext.aliasNames,
        },
        signal: controller.signal,
        onStreamDelta: useAiStream ? streamFrame.push : undefined,
      });

      if (controller.signal.aborted || generateRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      setGeneratedContent(content);
      setGenerateStreamingReasoning("");
      setGenerateStreamingContent("");
    } catch (error) {
      if (isRequestAbort(error) || controller.signal.aborted || generateRequestRef.current !== requestId) {
        return;
      }

      streamFrame.finish();
      const message = error instanceof Error ? error.message : "AI 生成失败";
      setGenerateError(message);
      setGenerateStreamingReasoning("");
      setGenerateStreamingContent("");
    } finally {
      streamFrame.finish();
      if (!controller.signal.aborted && generateRequestRef.current === requestId) {
        setIsGenerating(false);
      }
    }
  }

  const metadataRefreshMutation = useMutation({
    mutationFn: async (payload: { force: boolean }) => {
      if (!activeConnection) {
        throw new Error("当前没有可用连接。");
      }
      return refreshSearchMetadata(activeConnection, payload);
    },
    onError(error, payload) {
      if (!payload.force) {
        return;
      }

      toast.error(error instanceof Error ? error.message : "索引元数据刷新失败");
    },
  });

  useEffect(() => {
    if (!activeConnection) {
      return;
    }
    if (metadataRefreshMutation.isPending) {
      return;
    }

    if (connectionSearchMetadata && new Date(connectionSearchMetadata.expiresAt).getTime() > Date.now()) {
      return;
    }

    const refreshKey = `${selectedConnection.id}:${selectedConnection.updatedAt}:${connectionSearchMetadata?.expiresAt ?? "missing"}`;
    if (metadataAutoRefreshRef.current[selectedConnection.id] === refreshKey) {
      return;
    }

    metadataAutoRefreshRef.current[selectedConnection.id] = refreshKey;
    void metadataRefreshMutation.mutateAsync({ force: false }).catch(() => undefined);
  }, [activeConnection, connectionSearchMetadata?.expiresAt, metadataRefreshMutation, selectedConnection.id, selectedConnection.updatedAt]);

  const targetFieldsAttemptedRef = useRef<string | null>(null);

  const currentPathIndexNamesKey = useMemo(() => {
    if (!requestFirstLine) {
      return "";
    }
    const [, ...pathParts] = requestFirstLine.split(/\s+/);
    return extractIndexNamesFromPath(pathParts.join(" ").trim()).join(",");
  }, [requestFirstLine]);
  const currentPathIndexNames = useMemo(
    () => (currentPathIndexNamesKey ? currentPathIndexNamesKey.split(",") : []),
    [currentPathIndexNamesKey],
  );

  useEffect(() => {
    if (!activeConnection || currentPathIndexNames.length === 0 || !connectionSearchMetadata) {
      targetFieldsAttemptedRef.current = null;
      return;
    }
    const key = JSON.stringify([selectedConnection.id, selectedConnection.updatedAt, connectionSearchMetadata.fetchedAt, currentPathIndexNames]);
    if (targetFieldsAttemptedRef.current === key) return;
    targetFieldsAttemptedRef.current = key;
    void ensureTargetFields(selectedConnection, currentPathIndexNames).catch(() => undefined);
  }, [activeConnection, currentPathIndexNames, ensureTargetFields, connectionSearchMetadata, selectedConnection]);

  const sidebarActions = useStableSidebarActions({
    onClose: closeSidebar,
    onNavigateConnections: () => navigate("/connections"),
    onNavigateConsole: () => applyRightPaneMode("workspace"),
    onNavigateStatus: toggleStatus,
    onNavigateAdmin: toggleAdmin,
    onNavigateLogs: toggleErrorLogs,
    onCreateRequest: handleCreateRequest,
    onExportClick: handleExportClick,
    onImportFileSelected: handleImportFileSelected,
    onSelectSavedRequest: (requestId) => {
      handleSelectSavedRequest(requestId);
      if (!isLgSplit) setMobileDrawerOpen(false);
    },
    onEditRequest: openEditRequestDialog,
    onDuplicateRequest: handleDuplicateRequest,
    onDeleteRequest: handleDeleteRequest,
    onReorderRequests: handleReorderRequests,
    onToggleSelectionMode: handleToggleSelectionMode,
    onToggleRequestSelection: handleToggleRequestSelection,
    onSelectAllVisible: (requestIds) => setSelectedRequestIds(requestIds),
    onClearSelection: () => setSelectedRequestIds([]),
    onOpenBulkTags: () => setBulkTagsDialogOpen(true),
  });


  if (!activeConnection || !draft) {
    return <Navigate to="/connections" replace />;
  }

  function handleRefreshSearchMetadata() {
    targetFieldsAttemptedRef.current = null;
    void metadataRefreshMutation.mutateAsync({ force: true }).then(() => {
      toast.success("索引元数据已刷新。");
    }).catch(() => undefined);
  }

  const hasMetadataAutoAttempted = Boolean(metadataAutoRefreshRef.current[selectedConnection.id]);
  const metadataStatus = (connectionSearchMetadata
    ? new Date(connectionSearchMetadata.expiresAt).getTime() > Date.now()
      ? `索引元数据已同步：${formatShanghaiDateTime(connectionSearchMetadata.fetchedAt)} · ${formatAutocompleteClusterLabel(connectionSearchMetadata)}`
      : `索引元数据已过期：${formatShanghaiDateTime(connectionSearchMetadata.fetchedAt)} · ${formatAutocompleteClusterLabel(connectionSearchMetadata)}`
    : metadataRefreshMutation.isPending
      ? "正在拉取索引 / alias 元数据..."
      : hasMetadataAutoAttempted
        ? "索引元数据自动拉取失败，可手动重试。"
        : "首次进入时会自动拉取索引 / alias 元数据。") +
    (connectionSearchMetadata?.fieldsCacheTruncated || Object.values(connectionSearchMetadata?.fieldsTruncatedByIndex ?? {}).some(Boolean) ? " · 字段候选不完整（已限制缓存字段数量）" : "");

  function handleFormatJson() {
    const content = editorContentRef.current;
    if (!content.trim()) {
      return;
    }

    try {
      const formatted = formatConsoleRequest(content);
      editorContentRef.current = formatted;
      setEditorContent(formatted);
      lastFlushedContentRef.current = formatted;
      latestDraftContentRef.current = formatted;
      clearDraftSaveTimer();
      updateDraft(selectedConnection.id, (currentDraftState) => ({ ...currentDraftState, content: formatted }));
      toast.success("请求已格式化。");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "格式化失败");
    }
  }

  function handleAnalyzeRequest() {
    const content = editorContentRef.current;
    void runAnalysis(content);
  }

  function handleOpenGenerateDialog() {
    setGeneratedContent(null);
    setGenerateError(null);
    setGenerateStreamingReasoning("");
    setGenerateStreamingContent("");
    setGenerateDialogOpen(true);
  }

  function handleApplyGeneratedContent() {
    if (!generatedContent) {
      return;
    }

    editorContentRef.current = generatedContent;
    setEditorContent(generatedContent);
    lastFlushedContentRef.current = generatedContent;
    latestDraftContentRef.current = generatedContent;
    clearDraftSaveTimer();
    updateDraft(selectedConnection.id, (currentDraftState) => ({ ...currentDraftState, content: generatedContent }));
    setGenerateDialogOpen(false);
    toast.success("已应用 AI 生成的请求内容。");
  }

  triggerAnalysisRef.current = handleAnalyzeRequest;

  async function handleSaveAiSettings(payload: {
    settings: typeof aiSettings;
    apiKey: string | null;
    clearApiKey: boolean;
  }) {
    try {
      await saveAiSettings(payload);
      toast.success("AI 分析设置已保存。");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "保存 AI 设置失败");
      throw error;
    }
  }

  async function handleTestAiConnection(payload: { settings: typeof aiSettings; apiKey: string }) {
    return testAiConnection(payload);
  }

  async function handleFetchAiModels(payload: { settings: typeof aiSettings; apiKey: string }) {
    return fetchAiModels(payload);
  }

  function handleApplyAnalysisSuggestion() {
    if (!analysisResult || analysisResult.valid || !analysisResult.suggestion) {
      return;
    }

    const suggestion = analysisResult.suggestion;
    editorContentRef.current = suggestion;
    setEditorContent(suggestion);
    lastFlushedContentRef.current = suggestion;
    latestDraftContentRef.current = suggestion;
    clearDraftSaveTimer();
    updateDraft(selectedConnection.id, (currentDraftState) => ({ ...currentDraftState, content: suggestion }));
    setAnalysisDialogOpen(false);
    toast.success("已应用建议的请求内容。");
  }

  function handleRunAndSave() {
    if (runMutation.isPending) {
      return;
    }

    const content = editorContentRef.current;
    flushEditorContent();
    flushDraftName();
    const searchSizeWarning = getSearchSizeWarning(content);
    if (searchSizeWarning) {
      toast.warning(searchSizeWarning.message);
    }

    const controller = new AbortController();
    runControllerRef.current = controller;
    runMutation.mutate({
      signal: controller.signal,
      connection: selectedConnection,
      content,
      overwriteRequestId: activeDraftState.activeSavedRequestId,
      requestName: resolveDraftRequestName(draftNameRef.current, activeRequest?.name, content),
    });
  }

  async function handleCreateRequest() {
    try {
      flushEditorContent();
      flushDraftName();
      await flushAppState(() => {
        const request = saveRequestFromDraft({
          connectionId: selectedConnection.id,
          name: buildUntitledRequestName(requestsForCurrentConnection.map((item) => item.name)),
          content: "GET /_cluster/health",
          response: null,
        });
        selectSavedRequest(request.id);
      });
      applyRightPaneMode("workspace");
      toast.success("已新建请求。");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "保存请求失败");
    }
  }

  function handleSelectSavedRequest(requestId: string) {
    cancelActiveWork();
    setIsAnalyzing(false);
    setIsGenerating(false);
    flushEditorContent();
    flushDraftName();
    selectSavedRequest(requestId);
    applyRightPaneMode("workspace");
  }

  function handleDuplicateRequest(requestId: string, requestNameValue: string) {
    try {
      flushEditorContent();
      flushDraftName();
      const duplicated = duplicateRequest(
        requestId,
        buildDuplicateRequestName(
          requestNameValue,
          requestsForCurrentConnection.map((item) => item.name),
        ),
      );
      selectSavedRequest(duplicated.id);
      applyRightPaneMode("workspace");
      toast.success(`已复制为“${duplicated.name}”。`);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "复制失败");
    }
  }

  function openEditRequestDialog(request: SavedRequest) {
    setEditingRequest(request);
    setRequestName(request.name);
    setRequestTagsInput(formatTagsInput(request.tags));
    setRequestDialogOpen(true);
  }

  async function submitRequestDialog() {
    if (!editingRequest) {
      return;
    }

    try {
      await flushAppState(() => {
        updateRequest(editingRequest.id, {
          name: requestName,
          tags: parseTagsInput(requestTagsInput),
        });
      });
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "保存请求失败");
      return;
    }
    setRequestDialogOpen(false);
    setEditingRequest(null);
    setRequestName("");
    setRequestTagsInput("");
    toast.success("请求已更新。");
  }

  function handleExportClick() {
    setExportDialogOpen(true);
  }

  async function handleConfirmExport(payload: { encrypt: boolean; password: string }) {
    setExporting(true);
    try {
      const exportPayload = buildRequestExportPayload(selectedConnection.name, connectionRequests);
      if (payload.encrypt) {
        const encrypted = await encryptRequestExportPayload(exportPayload, payload.password);
        downloadExportContent(
          serializeEncryptedRequestExportFile(encrypted),
          buildEncryptedExportFilename(selectedConnection.name),
        );
      } else {
        downloadRequestExport(exportPayload, buildExportFilename(selectedConnection.name));
      }

      setExportDialogOpen(false);
      toast.success(`已导出 ${exportPayload.requests.length} 条请求。`);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "导出失败");
    } finally {
      setExporting(false);
    }
  }

  async function handleImportFileSelected(file: File) {
    try {
      const rawJson = JSON.parse(await file.text());
      const encrypted = isEncryptedRequestExportFile(rawJson);
      setPendingImport({
        fileName: file.name,
        rawJson,
        encrypted,
        payload: encrypted ? null : parseRequestImportPayload(rawJson),
      });
      setImportError(null);
      setImportDialogOpen(true);
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "无法读取导入文件");
    }
  }

  async function handleConfirmImport(payload: {
    connectionId: string;
    mode: "merge" | "replace";
    password: string;
  }) {
    if (!pendingImport) {
      return;
    }

    setImporting(true);
    setImportError(null);

    try {
      const parsed = pendingImport.encrypted
        ? await parseRequestImportFile(pendingImport.rawJson, payload.password)
        : pendingImport.payload;
      if (!parsed) {
        throw new Error("无法解析导入文件。");
      }

      const imported = importConnectionRequests(payload.connectionId, parsed.requests, payload.mode);
      setImportDialogOpen(false);
      setPendingImport(null);
      toast.success(
        payload.mode === "merge"
          ? `已合并导入 ${imported.length} 条请求。`
          : `已替换为 ${imported.length} 条导入请求。`,
      );
    } catch (error) {
      setImportError(error instanceof Error ? error.message : "导入失败");
    } finally {
      setImporting(false);
    }
  }

  function handleReorderRequests(orderedRequestIds: string[]) {
    reorderConnectionRequests(selectedConnection.id, orderedRequestIds);
  }

  function handleToggleSelectionMode() {
    setSelectionMode((current) => {
      if (current) {
        setSelectedRequestIds([]);
      }
      return !current;
    });
  }

  function handleToggleRequestSelection(requestId: string) {
    setSelectedRequestIds((current) =>
      current.includes(requestId) ? current.filter((id) => id !== requestId) : [...current, requestId],
    );
  }

  function handleApplyBulkTags(payload: { add: string[]; remove: string[] }) {
    const count = selectedRequestIds.length;
    bulkUpdateRequestTags(selectedRequestIds, payload);
    setBulkTagsDialogOpen(false);
    setSelectedRequestIds([]);
    setSelectionMode(false);
    toast.success(`已更新 ${count} 条请求的标签。`);
  }

  function handleApplyTemplate(template: RequestTemplate) {
    editorContentRef.current = template.content;
    setEditorContent(template.content);
    lastFlushedContentRef.current = template.content;
    latestDraftContentRef.current = template.content;
    clearDraftSaveTimer();
    updateDraft(selectedConnection.id, (currentDraftState) => ({
      ...currentDraftState,
      content: template.content,
      name: currentDraftState.name.trim() || template.name,
    }));
    setTemplateDialogOpen(false);
    toast.success(`已插入模板“${template.name}”。`);
  }

  function handleDeleteRequest(request: SavedRequest) {
    setPendingDelete(request);
  }

  function submitDeleteDialog() {
    if (!pendingDelete) {
      return;
    }

    deleteRequest(pendingDelete.id);
    toast.success("请求已删除。");
    setPendingDelete(null);
  }

  const minResponsePreviewKb = Math.round(MIN_RESPONSE_PREVIEW_BYTES / 1024);

  function openSidebar() {
    if (isLgSplit) {
      setSidebarVisible(true);
      writeStoredConsoleSidebarVisible(true);
      return;
    }

    setMobileDrawerOpen(true);
  }

  function closeSidebar() {
    if (isLgSplit) {
      setSidebarVisible(false);
      writeStoredConsoleSidebarVisible(false);
      return;
    }

    setMobileDrawerOpen(false);
  }

  function toggleSidebar() {
    if (isLgSplit) {
      setSidebarVisible((current) => {
        const next = !current;
        writeStoredConsoleSidebarVisible(next);
        return next;
      });
      return;
    }

    setMobileDrawerOpen((current) => !current);
  }

  function applyRightPaneMode(mode: ConsoleWorkspaceRightPaneMode) {
    setRightPaneMode(mode);
    writeStoredConsoleRightPaneMode(mode);
    if (mode !== "workspace" && !isLgSplit) {
      setMobileDrawerOpen(false);
    }
  }

  function setErrorLogsOpen(next: boolean) {
    applyRightPaneMode(next ? "error-logs" : "workspace");
  }

  function toggleErrorLogs() {
    setErrorLogsOpen(!logsVisible);
  }

  function setStatusOpen(next: boolean) {
    applyRightPaneMode(next ? "status" : "workspace");
  }

  function toggleStatus() {
    setStatusOpen(!statusVisible);
  }

  function setAdminOpen(next: boolean) {
    applyRightPaneMode(next ? "admin" : "workspace");
  }

  function toggleAdmin() {
    setAdminOpen(!adminVisible);
  }

  function handleBreadcrumbSegmentClick(segment: ConsoleContextBreadcrumbSegment) {
    openSidebar();

    if (segment.kind === "connection") {
      return;
    }

    if (segment.kind === "request" && segment.requestId) {
      flushEditorContent();
      flushDraftName();
      selectSavedRequest(segment.requestId);
      if (!isLgSplit) {
        setMobileDrawerOpen(false);
      }
    }
  }

  function commitResponsePreviewInput() {
    const nextKilobytes = Number(responsePreviewInputKb);
    if (!Number.isFinite(nextKilobytes)) {
      setResponsePreviewInputKb(String(Math.round(responsePreviewBytes / 1024)));
      return;
    }

    const nextBytes = Math.round(nextKilobytes * 1024);
    setResponsePreviewBytes(nextBytes);
  }

  const responseSummary = response
    ? `${response.status || "FAILED"} ${response.statusText} · ${response.durationMs} ms · ${formatShanghaiDateTime(response.executedAt)} · 预览上限 ${formatBytes(responsePreviewBytes)}`
    : runMutation.isPending
      ? "请求执行中..."
      : "按 Command + Enter 运行并保存后，这里会显示返回内容。";

  const responseFallbackValue = runMutation.isPending
    ? '{\n  "message": "请求执行中..."\n}'
    : '{\n  "message": "按 Command + Enter 运行并保存后，这里会显示返回内容。"\n}';

  const breadcrumbSegments = buildConsoleContextBreadcrumbSegments({
    connectionName: selectedConnection.name,
    savedRequest: activeRequest,
    draftName,
  });

  const showDockedSidebar = sidebarVisible && isLgSplit;
  const showContextBar = !isLgSplit || !sidebarVisible;


  const sidebarPanel = (
    <ConsoleSidebarPanel
      {...sidebarActions}
      onBackToDataHome={host.onBackToDataHome}
      connectionName={selectedConnection.name}
      requests={connectionRequests}
      activeSavedRequestId={activeDraftState.activeSavedRequestId}
      closeTitle={isLgSplit ? "隐藏侧边栏 (⌘B)" : "关闭抽屉 (⌘B)"}
      logsPanelOpen={logsVisible}
      statusPanelOpen={statusVisible}
      adminPanelOpen={adminVisible}
      selectionMode={selectionMode}
      selectedRequestIds={selectedRequestIds}
    />
  );

  return (
    <div className="app-shell" onContextMenu={(event) => event.preventDefault()}>
      <div
        className={`flex h-full min-h-0 ${showDockedSidebar ? "lg:flex-row" : ""} ${
          sidebarDragging ? "select-none" : ""
        }`}
        style={sidebarDragging ? { cursor: "col-resize" } : undefined}
      >
        {showDockedSidebar ? (
          <>
            <aside
              className="app-sidebar hidden lg:flex"
              style={{ width: sidebarWidth }}
            >
              {sidebarPanel}
            </aside>

            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="拖动调整侧边栏宽度，双击恢复默认宽度"
              title="拖动调整宽度，双击恢复默认宽度"
              className={`workspace-resizer ${
                sidebarDragging ? "bg-secondary" : ""
              }`}
              onPointerDown={handleSidebarPointerDown}
              onPointerMove={handleSidebarPointerMove}
              onPointerUp={endSidebarDrag}
              onPointerCancel={endSidebarDrag}
              onLostPointerCapture={endSidebarDrag}
              onDoubleClick={handleSidebarDoubleClick}
            >
              <div className="pointer-events-none w-px flex-1 bg-border" />
            </div>
          </>
        ) : null}

        <ConsoleMobileDrawer open={mobileDrawerOpen && !isLgSplit} onClose={closeSidebar}>
          {sidebarPanel}
        </ConsoleMobileDrawer>

        <main className="workspace-main">
          <div className="flex h-full min-h-0 min-w-0 flex-col">
            {showContextBar ? (
              <div className="mb-3 flex flex-wrap items-center gap-3 border-b border-border pb-3">
                <Button
                  variant="outline"
                  className="h-8 shrink-0"
                  title="显示连接与请求 (⌘B)"
                  aria-label="显示连接与请求"
                  onClick={toggleSidebar}
                >
                  <PanelLeftOpen className="mr-2 h-4 w-4" />
                  连接与请求
                </Button>
                <ConsoleContextBreadcrumb
                  segments={breadcrumbSegments}
                  onSegmentClick={handleBreadcrumbSegmentClick}
                />
              </div>
            ) : null}
            <ConsoleWorkspaceRightPane
              logsVisible={logsVisible}
              statusVisible={statusVisible}
              adminVisible={adminVisible}
              errorLogs={
                <div className="flex min-h-0 flex-1 flex-col">
                  <Suspense fallback={<div className="min-h-0 flex-1" role="status" aria-label="正在加载错误日志" />}>
                    <ErrorLogsPanel onClose={() => setErrorLogsOpen(false)} />
                  </Suspense>
                </div>
              }
              status={
                <div className="flex min-h-0 flex-1 flex-col">
                  <Suspense fallback={<div className="min-h-0 flex-1" role="status" aria-label="正在加载状态面板" />}>
                    <StatusPanel onClose={() => setStatusOpen(false)} />
                  </Suspense>
                </div>
              }
              admin={
                <div className="flex min-h-0 flex-1 flex-col">
                  <Suspense fallback={<div className="min-h-0 flex-1" role="status" aria-label="正在加载治理面板" />}>
                    <AdminPanel onClose={() => setAdminOpen(false)} />
                  </Suspense>
                </div>
              }
              workspace={
                <>
            <ConsoleRequestToolbar
              requestName={draftName}
              isAnalyzing={isAnalyzing}
              isGenerating={isGenerating}
              onRequestNameChange={updateDraftName}
              onRunAndSave={handleRunAndSave}
              onFormatJson={handleFormatJson}
              onAnalyze={handleAnalyzeRequest}
              onGenerate={handleOpenGenerateDialog}
              onOpenTemplates={() => setTemplateDialogOpen(true)}
              onOpenAiSettings={() => setAiSettingsDialogOpen(true)}
              onOpenShortcuts={() => setShortcutsOpen(true)}
            />

            {runMutation.isPending ? <Button variant="outline" onClick={() => runControllerRef.current?.abort()}>取消运行</Button> : null}
            <div
              ref={splitRef}
              className={`console-workspace-split ${
                splitDragging ? "select-none" : ""
              }`}
              style={splitDragging ? { cursor: "col-resize" } : undefined}
            >
              <Card
                className={`flex min-h-[360px] min-w-0 flex-col overflow-hidden border border-border bg-card lg:min-h-0 ${
                  isLgSplit ? "lg:shrink-0" : ""
                } ${splitDragging ? "pointer-events-none" : ""}`}
                style={isLgSplit ? { width: `${editorFraction * 100}%` } : undefined}
              >
                <div className="editor-panel-heading">
                    <div className="min-w-0">
                      <p className="text-sm font-semibold text-foreground">请求内容</p>
                      <p className="mt-1 truncate text-[11px] leading-4 text-muted-foreground" title={metadataStatus}>{metadataStatus}</p>
                    </div>
                    <Button
                      variant="ghost"
                      size="sm"
                      className="self-end"
                      onClick={handleRefreshSearchMetadata}
                      disabled={metadataRefreshMutation.isPending}
                    >
                      {metadataRefreshMutation.isPending ? (
                        <Loader2 className="mr-2 h-4 w-4 animate-spin" />
                      ) : (
                        <Boxes className="mr-2 h-4 w-4" />
                      )}
                      刷新索引
                    </Button>
                </div>
                <div className="min-h-0 flex-1 overflow-hidden py-1">
                  <LazyConsoleEditor
                    autocompleteContext={autocompleteContext}
                    onRunShortcut={handleRunAndSave}
                    onAnalyzeShortcut={handleAnalyzeRequest}
                    value={editorContent}
                    onChange={updateEditorContent}
                  />
                </div>
              </Card>

              <div
                role="separator"
                aria-orientation="vertical"
                aria-label="拖动调整请求区与返回区宽度"
                className={`workspace-resizer ${
                  splitDragging ? "bg-secondary" : ""
                }`}
                onPointerDown={handleSplitPointerDown}
                onPointerMove={handleSplitPointerMove}
                onPointerUp={endSplitDrag}
                onPointerCancel={endSplitDrag}
                onLostPointerCapture={endSplitDrag}
              >
                <div className="pointer-events-none my-3 w-px flex-1 bg-border" />
              </div>

              <Card
                className={`flex min-w-0 flex-col overflow-hidden border border-border bg-card lg:min-h-0 lg:min-w-0 lg:flex-1 ${
                  responseExpanded ? "min-h-[360px]" : "self-start"
                } ${splitDragging ? "pointer-events-none" : ""}`}
              >
                <div className={`editor-panel-heading ${responseExpanded ? "" : "border-b-0"}`}>
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <p className="text-sm font-semibold text-foreground">返回内容</p>
                        {runMutation.isPending ? <Loader2 className="h-4 w-4 animate-spin text-primary" /> : null}
                      </div>
                      <p className="mt-1 truncate text-[11px] leading-4 text-muted-foreground" title={responseSummary}>{responseSummary}</p>
                    </div>
                    <div className="flex flex-wrap items-center justify-end gap-1.5">
                      <label className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                        预览 KB
                        <Input
                          className="w-20 px-2"
                          inputMode="numeric"
                          min={minResponsePreviewKb}
                          step={64}
                          type="number"
                          value={responsePreviewInputKb}
                          onBlur={commitResponsePreviewInput}
                          onChange={(event) => setResponsePreviewInputKb(event.target.value)}
                          onKeyDown={(event) => {
                            if (event.nativeEvent.isComposing || event.key !== "Enter") {
                              return;
                            }

                            event.preventDefault();
                            commitResponsePreviewInput();
                            event.currentTarget.blur();
                          }}
                        />
                      </label>
                      <Button
                        variant="ghost"
                        size="sm"
                        aria-controls="console-response-body"
                        aria-expanded={responseExpanded}
                        onClick={() => setResponseExpanded((current) => !current)}
                      >
                        {responseExpanded ? (
                          <ChevronDown className="mr-2 h-4 w-4" />
                        ) : (
                          <ChevronRight className="mr-2 h-4 w-4" />
                        )}
                        {responseExpanded ? "收起" : "展开"}
                      </Button>
                    </div>
                </div>
                {responseExpanded ? (
                  <div id="console-response-body" className="min-h-0 flex-1 overflow-hidden py-1">
                    <ResponseViewer response={response} fallbackValue={responseFallbackValue} />
                  </div>
                ) : null}
              </Card>
            </div>
                </>
              }
            />
          </div>
        </main>
      </div>

      {analysisDialogMounted ? <Suspense fallback={
        <LazyDialogFallback open={analysisDialogOpen} title="正在加载 AI 分析" onClose={closeAnalysis} />
      }>
        <AiAnalysisDialog
          open={analysisDialogOpen}
          isAnalyzing={isAnalyzing}
          streamingReasoningText={analysisStreamingReasoning}
          streamingContentText={analysisStreamingContent}
          analysisResult={analysisResult}
          analysisError={analysisError}
          history={aiAnalysisHistory}
          selectedHistoryId={selectedHistoryId}
          currentConnectionId={selectedConnection.id}
          currentConnectionName={selectedConnection.name}
          aiEnabled={aiSettings.enabled}
          aiConfigured={aiConfiguredForAnalysis}
          onClose={closeAnalysis}
          onOpenSettings={() => setAiSettingsDialogOpen(true)}
          onApplySuggestion={handleApplyAnalysisSuggestion}
          onSelectHistory={setSelectedHistoryId}
          onClearHistory={() => {
            clearAiAnalysisHistory();
            setSelectedHistoryId(null);
            toast.success("分析历史已清空。");
          }}
          onReanalyze={() => {
            void runAnalysis(editorContentRef.current);
          }}
        />
      </Suspense> : null}

      {generateDialogMounted ? <Suspense fallback={
        <LazyDialogFallback open={generateDialogOpen} title="正在加载 AI 生成" onClose={closeGeneration} />
      }>
        <AiGenerateDialog
          open={generateDialogOpen}
          isGenerating={isGenerating}
          streamingReasoningText={generateStreamingReasoning}
          streamingContentText={generateStreamingContent}
          generatedContent={generatedContent}
          generateError={generateError}
          aiEnabled={aiSettings.enabled}
          aiConfigured={aiConfiguredForAnalysis}
          onClose={closeGeneration}
          onOpenSettings={() => setAiSettingsDialogOpen(true)}
          onGenerate={(description) => {
            void runGeneration(description);
          }}
          onApply={handleApplyGeneratedContent}
        />
      </Suspense> : null}

      {aiSettingsDialogMounted ? <Suspense fallback={
        <LazyDialogFallback open={aiSettingsDialogOpen} title="正在加载 AI 设置" onClose={() => setAiSettingsDialogOpen(false)} />
      }>
        <AiSettingsDialog
          open={aiSettingsDialogOpen}
          settings={aiSettings}
          apiKeyConfigured={aiApiKeyConfigured}
          onClose={() => setAiSettingsDialogOpen(false)}
          onSave={handleSaveAiSettings}
          onTestConnection={handleTestAiConnection}
          onFetchModels={handleFetchAiModels}
          onLoadStoredApiKey={() => getAiApiKey(getAiCredentialScope(aiSettings))}
        />
      </Suspense> : null}

      <Dialog
        open={requestDialogOpen}
        title="编辑请求"
        description="修改请求名称与标签，不影响请求内容。"
        onClose={() => setRequestDialogOpen(false)}
        onConfirm={submitRequestDialog}
        confirmDisabled={!requestName.trim()}
        footer={
          <>
            <Button variant="outline" onClick={() => setRequestDialogOpen(false)}>
              取消
            </Button>
            <Button onClick={submitRequestDialog} disabled={!requestName.trim()}>
              保存
            </Button>
          </>
        }
      >
        <div className="grid gap-5">
          <label className="block">
            <span className="mb-2 block text-sm font-semibold text-foreground">请求名称</span>
            <Input value={requestName} onChange={(event) => setRequestName(event.target.value)} />
          </label>
          <label className="block">
            <span className="mb-2 block text-sm font-semibold text-foreground">标签</span>
            <Input
              placeholder="例如 巡检，排障（多个标签用逗号分隔）"
              value={requestTagsInput}
              onChange={(event) => setRequestTagsInput(event.target.value)}
            />
          </label>
        </div>
      </Dialog>

      <Dialog
        open={pendingDelete != null}
        title="确认删除"
        description={pendingDelete ? `确定删除请求“${pendingDelete.name}”吗？` : ""}
        onClose={() => setPendingDelete(null)}
        onConfirm={submitDeleteDialog}
        footer={
          <>
            <Button variant="outline" onClick={() => setPendingDelete(null)}>
              取消
            </Button>
            <Button variant="destructive" onClick={submitDeleteDialog}>
              删除
            </Button>
          </>
        }
      >
        <div className="text-sm leading-7 text-muted-foreground">删除后不可恢复。</div>
      </Dialog>

      <ConsoleExportDialog
        open={exportDialogOpen}
        connectionName={selectedConnection.name}
        requestCount={connectionRequests.length}
        exporting={exporting}
        onClose={() => setExportDialogOpen(false)}
        onConfirm={handleConfirmExport}
      />

      <ConsoleImportDialog
        open={importDialogOpen}
        fileName={pendingImport?.fileName ?? ""}
        encrypted={pendingImport?.encrypted ?? false}
        payload={pendingImport?.payload ?? null}
        connections={connections.map((connection) => ({ id: connection.id, name: connection.name }))}
        defaultConnectionId={selectedConnection.id}
        errorMessage={importError}
        importing={importing}
        onClose={() => {
          setImportDialogOpen(false);
          setPendingImport(null);
          setImportError(null);
        }}
        onConfirm={handleConfirmImport}
      />

      <ConsoleTemplateDialog
        open={templateDialogOpen}
        onClose={() => setTemplateDialogOpen(false)}
        onApply={handleApplyTemplate}
      />

      <ConsoleBulkTagsDialog
        open={bulkTagsDialogOpen}
        selectedCount={selectedRequestIds.length}
        onClose={() => setBulkTagsDialogOpen(false)}
        onApply={handleApplyBulkTags}
      />

      <ConsoleShortcutsDialog open={shortcutsOpen} onClose={() => setShortcutsOpen(false)} />
    </div>
  );
}
