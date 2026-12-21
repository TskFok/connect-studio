import { useState } from "react";
import { toast } from "sonner";
import {
  type ConsoleWorkspaceRightPaneMode,
} from "../../lib/console-error-logs-panel";
import {
  buildExportFilename,
  buildRequestExportPayload,
  downloadExportContent,
  downloadRequestExport,
  parseRequestImportFile,
  parseRequestImportPayload,
  type RequestExportPayload,
} from "../../lib/request-import-export";
import {
  buildEncryptedExportFilename,
  encryptRequestExportPayload,
  isEncryptedRequestExportFile,
  serializeEncryptedRequestExportFile,
} from "../../lib/request-export-crypto";
import { formatTagsInput, parseTagsInput } from "../../lib/request-tags";
import type { ConnectionProfile } from "../../types/connections";
import type { SavedRequest } from "../../types/requests";
import type { AppStateActions } from "../../providers/app-state";
import { buildDuplicateRequestName, buildUntitledRequestName } from "./helpers";

/**
 * 已保存请求的管理：新建/复制/编辑/删除、导入导出、拖拽排序、多选与批量标签。
 */
export function useRequestLibrary({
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
}: {
  selectedConnection: ConnectionProfile;
  requestsForCurrentConnection: SavedRequest[];
  connectionRequests: SavedRequest[];
  flushEditorContent: () => void;
  flushDraftName: () => void;
  applyRightPaneMode: (mode: ConsoleWorkspaceRightPaneMode) => void;
  flushAppState: AppStateActions["flushAppState"];
  saveRequestFromDraft: AppStateActions["saveRequestFromDraft"];
  selectSavedRequest: AppStateActions["selectSavedRequest"];
  duplicateRequest: AppStateActions["duplicateRequest"];
  updateRequest: AppStateActions["updateRequest"];
  deleteRequest: AppStateActions["deleteRequest"];
  importConnectionRequests: AppStateActions["importConnectionRequests"];
  reorderConnectionRequests: AppStateActions["reorderConnectionRequests"];
  bulkUpdateRequestTags: AppStateActions["bulkUpdateRequestTags"];
}) {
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

  function cancelImport() {
    setImportDialogOpen(false);
    setPendingImport(null);
    setImportError(null);
  }

  return {
    requestDialogOpen,
    setRequestDialogOpen,
    requestName,
    setRequestName,
    requestTagsInput,
    setRequestTagsInput,
    pendingDelete,
    setPendingDelete,
    exportDialogOpen,
    setExportDialogOpen,
    exporting,
    importDialogOpen,
    importing,
    importError,
    pendingImport,
    templateDialogOpen,
    setTemplateDialogOpen,
    bulkTagsDialogOpen,
    setBulkTagsDialogOpen,
    selectionMode,
    selectedRequestIds,
    setSelectedRequestIds,
    handleCreateRequest,
    handleDuplicateRequest,
    openEditRequestDialog,
    submitRequestDialog,
    handleExportClick,
    handleConfirmExport,
    handleImportFileSelected,
    handleConfirmImport,
    cancelImport,
    handleReorderRequests,
    handleToggleSelectionMode,
    handleToggleRequestSelection,
    handleApplyBulkTags,
    handleDeleteRequest,
    submitDeleteDialog,
  };
}

export type RequestLibrary = ReturnType<typeof useRequestLibrary>;
