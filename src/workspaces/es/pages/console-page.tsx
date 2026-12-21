import {
  Boxes,
  ChevronDown,
  ChevronRight,
  Loader2,
  PanelLeftOpen,
} from "lucide-react";
import {
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Navigate, useLocation, useNavigate } from "react-router-dom";
import { toast } from "sonner";
import { ES_DESKTOP_QUERY, useMediaQuery } from "../lib/use-media-query";
import {
  ConsoleBulkTagsDialog,
} from "../components/console/console-bulk-tags-dialog";
import {
  ConsoleContextBreadcrumb,
} from "../components/console/console-context-breadcrumb";
import {
  ConsoleTemplateDialog,
} from "../components/console/console-template-dialog";
import { LazyConsoleEditor } from "../components/console/lazy-console-editor";
import {
  ConsoleRequestToolbar,
} from "../components/console/console-request-toolbar";
import {
  ConsoleMobileDrawer,
} from "../components/console/console-mobile-drawer";
import {
  ConsoleShortcutsDialog,
} from "../components/console/console-shortcuts-dialog";
import {
  ConsoleSidebarPanel,
} from "../components/console/console-sidebar-panel";
import {
  EsResizableSidebar,
} from "../components/connections/es-resizable-sidebar";
import { EsSheetNavigation } from "../components/es-sheet-navigation";
import {
  ConsoleWorkspaceRightPane,
} from "../components/console/console-workspace-right-pane";
import { ResponseViewer } from "../components/console/response-viewer";
import { Button } from "../components/ui/button";
import { Card } from "../components/ui/card";
import { Input } from "../components/ui/input";
import {
  buildConsoleAutocompleteContextForRequest,
  buildConsoleAutocompleteStaticContext,
} from "../lib/console-autocomplete";
import {
  buildConsoleContextBreadcrumbSegments,
  type ConsoleContextBreadcrumbSegment,
} from "../lib/console-sidebar";
import { getConnectionRequests } from "../lib/request-list";
import type { RequestTemplate } from "../lib/request-templates";
import { formatConsoleRequest } from "../lib/console-parser";
import { fetchAiModels, testAiConnection } from "../lib/ai-analysis-client";
import { MIN_RESPONSE_PREVIEW_BYTES } from "../lib/response-snapshot";
import { getSearchSizeWarning } from "../lib/search-size-warning";
import { formatShanghaiDateTime } from "../lib/time";
import { formatBytes } from "../lib/utils";
import { useAppActions, useAppStateField } from "../providers/app-state";
import { useEsHost } from "../providers/workspace-context";
import { getAiCredentialScope } from "../types/ai-settings";
import { useConsoleLayout } from "./console-page-internal/use-console-layout";
import {
  useConsoleSplitPane,
} from "./console-page-internal/use-console-split-pane";
import { useAiAnalysis } from "./console-page-internal/use-ai-analysis";
import { useAiGeneration } from "./console-page-internal/use-ai-generation";
import { useConsoleRun } from "./console-page-internal/use-console-run";
import {
  useConsoleDraftEditor,
} from "./console-page-internal/use-console-draft-editor";
import {
  useSearchMetadataSync,
} from "./console-page-internal/use-search-metadata-sync";
import { useRequestLibrary } from "./console-page-internal/use-request-library";
import {
  RequestLibraryDialogs,
} from "./console-page-internal/request-library-dialogs";
import {
  useStableSidebarActions,
} from "./console-page-internal/use-stable-sidebar-actions";
import {
  EMPTY_CONNECTION,
  EMPTY_DRAFT,
  resolveDraftRequestName,
} from "./console-page-internal/helpers";
import {
  ErrorLogsPanel,
  StatusPanel,
  AdminPanel,
  AiAnalysisDialog,
  AiGenerateDialog,
  AiSettingsDialog,
  useHasOpened,
  LazyDialogFallback,
} from "./console-page-internal/lazy-panels";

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
  const isLgSplit = useMediaQuery(ES_DESKTOP_QUERY);
  const triggerAnalysisRef = useRef<() => void>(() => {});
  const {
    sidebarVisible,
    rightPaneMode,
    logsVisible,
    statusVisible,
    adminVisible,
    mobileDrawerOpen,
    setMobileDrawerOpen,
    shortcutsOpen,
    setShortcutsOpen,
    openSidebar,
    closeSidebar,
    toggleSidebar,
    applyRightPaneMode,
    setErrorLogsOpen,
    setStatusOpen,
    setAdminOpen,
    handleSheetNavigation,
  } = useConsoleLayout({ host, location, navigate, isLgSplit, triggerAnalysisRef });
  const [responseExpanded, setResponseExpanded] = useState(true);
  const {
    editorFraction,
    splitDragging,
    splitRef,
    endSplitDrag,
    handleSplitPointerDown,
    handleSplitPointerMove,
  } = useConsoleSplitPane(isLgSplit);
  const [responsePreviewInputKb, setResponsePreviewInputKb] = useState("");
  const [aiSettingsDialogOpen, setAiSettingsDialogOpen] = useState(false);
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
  const {
    analysisDialogOpen,
    setAnalysisDialogOpen,
    analysisDialogMounted,
    analysisResult,
    analysisError,
    analysisStreamingReasoning,
    analysisStreamingContent,
    isAnalyzing,
    setIsAnalyzing,
    selectedHistoryId,
    setSelectedHistoryId,
    closeAnalysis,
    runAnalysis,
  } = useAiAnalysis({ analysisControllerRef, aiSettings, currentConnection, getAiApiKey, recordAiAnalysisHistory });
  const {
    generateDialogOpen,
    setGenerateDialogOpen,
    generateDialogMounted,
    generatedContent,
    generateError,
    generateStreamingReasoning,
    generateStreamingContent,
    isGenerating,
    setIsGenerating,
    closeGeneration,
    runGeneration,
    handleOpenGenerateDialog,
  } = useAiGeneration({ generateControllerRef, aiSettings, getAiApiKey });
  const aiSettingsDialogMounted = useHasOpened(aiSettingsDialogOpen);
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
  }, [currentConnection?.id, currentDraft?.activeSavedRequestId, setIsAnalyzing, setIsGenerating]);
  useEffect(() => cancelActiveWork, [cancelActiveWork]);

  const aiConfiguredForAnalysis =
    aiSettings.apiKeyRequired ? aiApiKeyConfigured : Boolean(aiSettings.baseUrl.trim() && aiSettings.model.trim());

  const runMutation = useConsoleRun({
    savedRunContextRef,
    responsePreviewBytes,
    getSshProfileForConnection,
    getPassword,
    getSshSecret,
    flushAppState,
    saveRequestFromDraft,
    recordErrorLog,
    recordAuditLog,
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
  const {
    editorContent,
    editorContentRef,
    draftName,
    draftNameRef,
    updateEditorContent,
    updateDraftName,
    flushEditorContent,
    flushDraftName,
    replaceEditorContent,
  } = useConsoleDraftEditor({
    activeConnection,
    selectedConnection,
    activeDraftState,
    draftKey,
    updateDraft,
    registerPendingDraftFlush,
  });
  const connectionSearchMetadata = searchMetadataByConnection[selectedConnection.id] ?? null;

  const autocompleteStaticContext = useMemo(
    () => buildConsoleAutocompleteStaticContext(requestsForCurrentConnection, connectionSearchMetadata),
    [requestsForCurrentConnection, connectionSearchMetadata],
  );
  const requestFirstLine = editorContent.split(/\r?\n/, 1)[0]?.trim() ?? "";
  const autocompleteContext = useMemo(
    () => buildConsoleAutocompleteContextForRequest(autocompleteStaticContext, requestFirstLine),
    [autocompleteStaticContext, requestFirstLine],
  );

  const { metadataRefreshMutation, metadataStatus, handleRefreshSearchMetadata } = useSearchMetadataSync({
    activeConnection,
    selectedConnection,
    connectionSearchMetadata,
    requestFirstLine,
    refreshSearchMetadata,
    ensureTargetFields,
  });

  const library = useRequestLibrary({
    selectedConnection,
    requestsForCurrentConnection,
    connectionRequests,
    flushEditorContent,
    flushDraftName,
    applyRightPaneMode,
    flushAppState,
    saveRequestFromDraft,
    selectSavedRequest,
    duplicateRequest,
    updateRequest,
    deleteRequest,
    importConnectionRequests,
    reorderConnectionRequests,
    bulkUpdateRequestTags,
  });
  const {
    templateDialogOpen,
    setTemplateDialogOpen,
    bulkTagsDialogOpen,
    setBulkTagsDialogOpen,
    selectionMode,
    selectedRequestIds,
    setSelectedRequestIds,
    handleCreateRequest,
    handleExportClick,
    handleImportFileSelected,
    openEditRequestDialog,
    handleDuplicateRequest,
    handleDeleteRequest,
    handleReorderRequests,
    handleToggleSelectionMode,
    handleToggleRequestSelection,
    handleApplyBulkTags,
  } = library;

  const sidebarActions = useStableSidebarActions({
    onBackToConnections: () => navigate("/connections"),
    onClose: closeSidebar,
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

  function handleFormatJson() {
    const content = editorContentRef.current;
    if (!content.trim()) {
      return;
    }

    try {
      const formatted = formatConsoleRequest(content);
      replaceEditorContent(formatted);
      toast.success("请求已格式化。");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "格式化失败");
    }
  }

  function handleAnalyzeRequest() {
    const content = editorContentRef.current;
    void runAnalysis(content);
  }

  function handleApplyGeneratedContent() {
    if (!generatedContent) {
      return;
    }

    replaceEditorContent(generatedContent);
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
    replaceEditorContent(suggestion);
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

  function handleSelectSavedRequest(requestId: string) {
    cancelActiveWork();
    setIsAnalyzing(false);
    setIsGenerating(false);
    flushEditorContent();
    flushDraftName();
    selectSavedRequest(requestId);
    applyRightPaneMode("workspace");
  }

  function handleApplyTemplate(template: RequestTemplate) {
    replaceEditorContent(template.content, (currentDraftState) => ({
      ...currentDraftState,
      content: template.content,
      name: currentDraftState.name.trim() || template.name,
    }));
    setTemplateDialogOpen(false);
    toast.success(`已插入模板“${template.name}”。`);
  }

  const minResponsePreviewKb = Math.round(MIN_RESPONSE_PREVIEW_BYTES / 1024);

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
  const showContextBar = !showDockedSidebar;
  const showDrawer = mobileDrawerOpen && !isLgSplit;
  const navigation = (
    <EsSheetNavigation
      current={rightPaneMode}
      hasConnection
      onNavigate={handleSheetNavigation}
      hideConnections={showDockedSidebar || showDrawer}
    />
  );


  const sidebarPanel = (
    <ConsoleSidebarPanel
      {...sidebarActions}
      onBackToDataHome={host.onBackToDataHome}
      connectionName={selectedConnection.name}
      requests={connectionRequests}
      activeSavedRequestId={activeDraftState.activeSavedRequestId}
      closeTitle={isLgSplit ? "隐藏侧边栏 (⌘B)" : "关闭抽屉 (⌘B)"}
      navigation={showDrawer ? navigation : undefined}
      selectionMode={selectionMode}
      selectedRequestIds={selectedRequestIds}
    />
  );

  return (
    <div className="app-shell" onContextMenu={(event) => event.preventDefault()}>
      <div className={`flex h-full min-h-0 ${showDockedSidebar ? "lg:flex-row" : ""}`}>
        {showDockedSidebar ? (
          <EsResizableSidebar className="app-sidebar hidden lg:flex">
            {sidebarPanel}
          </EsResizableSidebar>
        ) : null}

        <ConsoleMobileDrawer open={showDrawer} onClose={closeSidebar}>
          {sidebarPanel}
        </ConsoleMobileDrawer>

        <main className="cs-sheet workspace-main" inert={showDrawer}>
          <header className="es-sheet-header">
            {navigation}
          </header>
          <div className="es-sheet-body">
            {showContextBar ? (
              <div className="es-console-context">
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
            void runGeneration(description, {
              indexNames: autocompleteContext.indexNames,
              aliasNames: autocompleteContext.aliasNames,
            });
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

      <RequestLibraryDialogs
        library={library}
        connections={connections}
        selectedConnection={selectedConnection}
        requestCount={connectionRequests.length}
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
