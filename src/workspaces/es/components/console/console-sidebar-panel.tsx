import { memo, useCallback, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowLeft,
  CirclePlus,
  Download,
  PanelLeftClose,
  Tags,
  Upload,
} from "lucide-react";
import { filterConnectionRequests } from "../../lib/request-list";
import { collectConnectionTags, type RequestTagFilter } from "../../lib/request-tags";
import type { SavedRequest } from "../../types/requests";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { ConsoleRequestList } from "./console-request-list";

export type ConsoleSidebarPanelProps = {
  connectionName: string;
  requests: SavedRequest[];
  activeSavedRequestId: string | null;
  closeTitle?: string;
  onClose: () => void;
  onBackToDataHome?: () => void;
  onBackToConnections: () => void;
  navigation?: ReactNode;
  onCreateRequest: () => void;
  onExportClick: () => void;
  onImportFileSelected: (file: File) => void;
  onSelectSavedRequest: (requestId: string) => void;
  onEditRequest: (request: SavedRequest) => void;
  onDuplicateRequest: (requestId: string, requestName: string) => void;
  onDeleteRequest: (request: SavedRequest) => void;
  onReorderRequests: (orderedRequestIds: string[]) => void;
  selectionMode: boolean;
  selectedRequestIds: string[];
  onToggleSelectionMode: () => void;
  onToggleRequestSelection: (requestId: string) => void;
  onSelectAllVisible: (requestIds: string[]) => void;
  onClearSelection: () => void;
  onOpenBulkTags: () => void;
  className?: string;
};

function useStableEvent<Args extends unknown[]>(callback: (...args: Args) => void) {
  const callbackRef = useRef(callback);
  useLayoutEffect(() => { callbackRef.current = callback; });
  return useCallback((...args: Args) => callbackRef.current(...args), []);
}

function ConsoleSidebarPanelInner({
  connectionName,
  requests,
  activeSavedRequestId,
  closeTitle = "隐藏侧边栏 (⌘B)",
  onClose,
  onBackToDataHome,
  onBackToConnections,
  navigation,
  onCreateRequest,
  onExportClick,
  onImportFileSelected,
  onSelectSavedRequest,
  onEditRequest,
  onDuplicateRequest,
  onDeleteRequest,
  onReorderRequests,
  selectionMode,
  selectedRequestIds,
  onToggleSelectionMode,
  onToggleRequestSelection,
  onSelectAllVisible,
  onClearSelection,
  onOpenBulkTags,
  className = "flex h-full min-h-0 flex-col overflow-hidden",
}: ConsoleSidebarPanelProps) {
  const [searchQuery, setSearchQuery] = useState("");
  const [tagFilter, setTagFilter] = useState<RequestTagFilter>("all");
  const importInputRef = useRef<HTMLInputElement | null>(null);

  const availableTags = useMemo(() => collectConnectionTags(requests), [requests]);
  const selectRequest = useStableEvent(onSelectSavedRequest);
  const toggleRequestSelection = useStableEvent(onToggleRequestSelection);
  const editRequest = useStableEvent(onEditRequest);
  const duplicateRequest = useStableEvent(onDuplicateRequest);
  const deleteRequest = useStableEvent(onDeleteRequest);
  const reorderRequests = useStableEvent(onReorderRequests);
  const canReorder = !selectionMode && !searchQuery.trim() && tagFilter === "all";

  const visibleRequests = useMemo(
    () => filterConnectionRequests(requests, { searchQuery, tagFilter }),
    [requests, searchQuery, tagFilter],
  );

  return (
    <div className={className}>
      <div className="mb-2 shrink-0">
        {onBackToDataHome ? (
          <Button
            variant="ghost"
            size="sm"
            className="cs-side-pill mb-1"
            onClick={onBackToDataHome}
          >
            <ArrowLeft className="h-3.5 w-3.5 shrink-0" />
            返回数据工作台
          </Button>
        ) : null}
        <Button
          variant="ghost"
          size="sm"
          className="cs-side-pill mb-1"
          onClick={onBackToConnections}
        >
          <ArrowLeft className="h-3.5 w-3.5 shrink-0" />
          返回连接管理
        </Button>
        <div className="flex items-center justify-between gap-2 px-2">
          <div className="min-w-0">
            <p className="text-[11px] font-semibold text-muted-foreground">当前连接</p>
            <p className="truncate text-sm font-semibold text-foreground" title={connectionName}>{connectionName}</p>
          </div>
          <Button
            variant="ghost"
            size="icon"
            title={closeTitle}
            aria-label={closeTitle}
            onClick={onClose}
          >
            <PanelLeftClose className="h-4 w-4" />
          </Button>
        </div>
        {navigation}
      </div>

      <div className="flex min-h-0 flex-1 flex-col overflow-hidden px-1">
        <div className="shrink-0 max-h-[60%] overflow-y-auto">
        <div className="flex items-center justify-between gap-2">
          <p className="text-xs font-semibold text-foreground">已保存请求</p>
          <div className="flex gap-1">
            <Button
              variant="ghost"
              size="sm"
              className={`cs-side-pill px-2${selectionMode ? " is-on" : ""}`}
              aria-pressed={selectionMode}
              onClick={onToggleSelectionMode}
            >
              多选
            </Button>
            <Button
              size="sm"
              className="px-2"
              onClick={onCreateRequest}
            >
              <CirclePlus className="mr-1 h-3.5 w-3.5" />
              新建
            </Button>
          </div>
        </div>

        {selectionMode ? (
          <div className="mt-2 flex flex-wrap gap-1">
            <Button variant="outline" size="sm" className="px-2 text-sidebar-foreground hover:text-foreground" onClick={() => onSelectAllVisible(visibleRequests.map((request) => request.id))}>
              全选当前
            </Button>
            <Button variant="outline" size="sm" className="px-2 text-sidebar-foreground hover:text-foreground" onClick={onClearSelection}>
              清空
            </Button>
            <Button
              variant="outline"
              size="sm"
              className="px-2 text-sidebar-foreground hover:text-foreground"
              disabled={selectedRequestIds.length === 0}
              onClick={onOpenBulkTags}
            >
              <Tags className="mr-1 h-3.5 w-3.5" />
              批量标签 ({selectedRequestIds.length})
            </Button>
          </div>
        ) : null}

        <div className="mt-2 flex flex-wrap gap-1">
          <Button
            variant="outline"
            size="sm"
            className="px-2 text-sidebar-foreground hover:text-foreground"
            onClick={onExportClick}
            disabled={requests.length === 0}
          >
            <Download className="mr-1 h-3.5 w-3.5" />
            导出
          </Button>
          <Button
            variant="outline"
            size="sm"
            className="px-2 text-sidebar-foreground hover:text-foreground"
            onClick={() => importInputRef.current?.click()}
          >
            <Upload className="mr-1 h-3.5 w-3.5" />
            导入
          </Button>
          <input
            ref={importInputRef}
            type="file"
            accept="application/json,.json"
            className="hidden"
            onChange={(event) => {
              const file = event.target.files?.[0];
              event.target.value = "";
              if (file) {
                onImportFileSelected(file);
              }
            }}
          />
        </div>

        <div className="mt-2">
          <Input
            placeholder="搜索请求名称、路径或标签"
            value={searchQuery}
            onChange={(event) => setSearchQuery(event.target.value)}
          />
        </div>

        {availableTags.length > 0 ? (
          <div className="mt-2 flex flex-wrap gap-1">
            <button
              type="button"
              className={`rounded-md px-2 py-1 text-[11px] font-medium transition ${
                tagFilter === "all" ? "bg-sidebar-accent text-sidebar-primary" : "bg-surface text-sidebar-foreground hover:bg-surface-muted hover:text-foreground"
              }`}
              onClick={() => setTagFilter("all")}
            >
              全部
            </button>
            <button
              type="button"
              className={`rounded-md px-2 py-1 text-[11px] font-medium transition ${
                tagFilter === "untagged"
                  ? "bg-sidebar-accent text-sidebar-primary"
                  : "bg-surface text-sidebar-foreground hover:bg-surface-muted hover:text-foreground"
              }`}
              onClick={() => setTagFilter("untagged")}
            >
              无标签
            </button>
            {availableTags.map((tag) => (
              <button
                key={tag}
                type="button"
                className={`rounded-md px-2 py-1 text-[11px] font-medium transition ${
                  tagFilter === tag ? "bg-sidebar-accent text-sidebar-primary" : "bg-surface text-sidebar-foreground hover:bg-surface-muted hover:text-foreground"
                }`}
                onClick={() => setTagFilter(tag)}
              >
                {tag}
              </button>
            ))}
          </div>
        ) : null}
        </div>
        {requests.length === 0 ? (
          <div className="glass-panel mt-2 p-2 text-xs leading-5 text-muted-foreground">
            当前连接还没有请求。点击「新建」或运行并保存第一条请求。
          </div>
        ) : visibleRequests.length === 0 ? (
          <div className="glass-panel mt-2 p-2 text-xs leading-5 text-muted-foreground">
            没有匹配的请求，请调整搜索或标签筛选。
          </div>
        ) : (
          <>
            {!canReorder ? (
              <p className="mt-2 px-1 text-[11px] text-muted-foreground">
                {selectionMode ? "多选模式下无法拖拽排序。" : "清除搜索和标签筛选后可拖拽排序。"}
              </p>
            ) : null}
            <ConsoleRequestList
              key={JSON.stringify([searchQuery.trim().toLowerCase(), tagFilter])}
              requests={visibleRequests}
              activeSavedRequestId={activeSavedRequestId}
              selectionMode={selectionMode}
              selectedRequestIds={selectedRequestIds}
              canReorder={canReorder}
              onSelectSavedRequest={selectRequest}
              onToggleRequestSelection={toggleRequestSelection}
              onEditRequest={editRequest}
              onDuplicateRequest={duplicateRequest}
              onDeleteRequest={deleteRequest}
              onReorderRequests={reorderRequests}
            />
          </>
        )}
      </div>
    </div>
  );
}

export const ConsoleSidebarPanel = memo(ConsoleSidebarPanelInner);
