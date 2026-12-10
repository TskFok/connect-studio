import { useEffect, useMemo, useRef, useState, type ChangeEvent } from "react";
import { createPortal } from "react-dom";
import { useConfirmDialog } from "../../components/useConfirmDialog";
import Toast from "../../components/Toast";
import { useTransientFeedback } from "../../components/useTransientFeedback";
import { useFeedbackState } from "../../components/useFeedbackState";

import {
  closeConnection,
  closeConnectionIfCurrent,
  deleteConnection,
  exportConnections,
  importConnections,
  listConnections,
  openConnection,
} from "../../lib/tauri";
import type {
  ConnectionExportDocument,
  ConnectionInfo,
  ConnectionProfile,
  ImportConnectionsResult,
} from "../../lib/types";
import ConnectionForm from "./ConnectionForm";
import ConnectionList from "./ConnectionList";
import { useSshHostKeyConfirmation } from "./useSshHostKeyConfirmation";
import {
  initialConnectionPageState,
  connectionCleanupFailedMessage,
  connectionSwitchFailedMessage,
  replaceProfile,
  savedButOpenFailedMessage,
  toUserFacingError,
  connectionFailureFeedback,
  type ConnectionFailureFeedback,
  type ConnectionPageState,
} from "./connectionState";

interface ConnectionPageProps {
  activeConnectionId?: string | null;
  onOpenConnection: (profile: ConnectionProfile | null) => void;
  actionsTarget?: HTMLElement | null;
  onProfilesChange?: (profiles: ConnectionProfile[]) => void;
  newConnectionRequestToken?: number;
  openConnectionRequest?: { id: string; token: number } | null;
}

interface TransferFeedback {
  kind: "success" | "error";
  message: string;
  details: string[];
}

const MAX_IMPORT_BYTES = 10 * 1024 * 1024;

function downloadConnectionDocument(documentValue: ConnectionExportDocument) {
  const payload = JSON.stringify(documentValue, null, 2);
  const blob = new Blob([payload], { type: "application/json" });
  const objectUrl =
    typeof URL.createObjectURL === "function"
      ? URL.createObjectURL(blob)
      : `data:application/json;charset=utf-8,${encodeURIComponent(payload)}`;
  const link = document.createElement("a");
  link.href = objectUrl;
  link.download = "redix-connections.json";
  link.setAttribute("aria-hidden", "true");
  try {
    link.click();
  } finally {
    if (objectUrl.startsWith("blob:") && typeof URL.revokeObjectURL === "function") {
      URL.revokeObjectURL(objectUrl);
    }
  }
}

function transferFeedbackFromResult(result: ImportConnectionsResult): TransferFeedback {
  const details = result.failed.map((failure) =>
    `${failure.name ?? `第 ${failure.index + 1} 条`}: ${failure.message}`,
  );
  if (result.ignored_secret_fields > 0) {
    details.push(`已忽略 ${result.ignored_secret_fields} 个敏感字段，需在本机重新录入。`);
  }
  return {
    kind: result.failed.length > 0 || result.ignored_secret_fields > 0 ? "error" : "success",
    message:
      result.failed.length > 0
        ? `部分导入：成功 ${result.imported.length} 条，失败 ${result.failed.length} 条。`
        : `连接已导入：${result.imported.length} 条。`,
    details,
  };
}

export function ConnectionPage({
  activeConnectionId,
  onOpenConnection,
  actionsTarget,
  onProfilesChange,
  newConnectionRequestToken,
  openConnectionRequest,
}: ConnectionPageProps) {
  const [state, setState] = useState<ConnectionPageState>(() => ({
    ...initialConnectionPageState,
  }));
  const [formOpen, setFormOpen] = useState(false);
  const [failure, setFailure, failureToken] = useFeedbackState<ConnectionFailureFeedback | null>(null);
  const [transferBusy, setTransferBusy] = useState(false);
  const [transferFeedback, setTransferFeedback, transferFeedbackToken] = useTransientFeedback<TransferFeedback>();
  const [nameQuery, setNameQuery] = useState("");
  const activeId = activeConnectionId === undefined ? state.activeId : activeConnectionId;
  const { confirm, confirmationDialog } = useConfirmDialog(JSON.stringify([
    activeId, state.profiles, state.editingProfile, formOpen, state.loading, state.saving,
    state.testingId, state.openingId, state.deletingId, transferBusy, nameQuery,
  ]));
  const currentConfirmRef = useRef(confirm);
  currentConfirmRef.current = confirm;
  const deleteInFlight = useRef(false);
  const openInFlight = useRef(false);
  const openScope = useMemo(() => ({}), [activeId]);
  const currentOpenScope = useRef(openScope);
  currentOpenScope.current = openScope;
  const { runWithSshHostKeyConfirmation, confirmationDialog: sshHostKeyDialog } = useSshHostKeyConfirmation(JSON.stringify(["connection-page", activeId]));
  const mountedRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  useEffect(() => {
    let mounted = true;
    void listConnections()
      .then((profiles) => {
        if (!mounted) {
          return;
        }
        setState((current) => ({
          ...current,
          profiles,
          loading: false,
          error: null,
          activeId: profiles.some((profile) => profile.id === current.activeId)
            ? current.activeId
            : null,
        }));
      })
      .catch((caught: unknown) => {
        if (!mounted) {
          return;
        }
        setState((current) => ({
          ...current,
          loading: false,
          error: toUserFacingError(caught, "加载连接列表失败，请稍后重试。"),
        }));
      });

    return () => {
      mounted = false;
    };
  }, []);

  const onProfilesChangeRef = useRef(onProfilesChange);
  onProfilesChangeRef.current = onProfilesChange;
  useEffect(() => {
    if (!state.loading) {
      onProfilesChangeRef.current?.(state.profiles);
    }
  }, [state.loading, state.profiles]);

  const lastNewTokenRef = useRef<number>(newConnectionRequestToken ?? 0);
  useEffect(() => {
    if (
      newConnectionRequestToken !== undefined &&
      newConnectionRequestToken > lastNewTokenRef.current
    ) {
      lastNewTokenRef.current = newConnectionRequestToken;
      setState((current) => ({ ...current, editingProfile: null }));
      setFormOpen(true);
    }
  }, [newConnectionRequestToken]);

  const lastOpenTokenRef = useRef<number>(openConnectionRequest?.token ?? 0);
  const handleOpenRef = useRef<(profile: ConnectionProfile) => Promise<void>>(async () => undefined);
  useEffect(() => {
    if (
      !openConnectionRequest ||
      openConnectionRequest.token <= lastOpenTokenRef.current ||
      state.loading
    ) {
      return;
    }
    const target = state.profiles.find((item) => item.id === openConnectionRequest.id);
    if (!target) return;
    lastOpenTokenRef.current = openConnectionRequest.token;
    void handleOpenRef.current(target);
  }, [openConnectionRequest, state.loading, state.profiles]);

  const handleSaved = (profile: ConnectionProfile) => {
    setState((current) => ({
      ...current,
      profiles: replaceProfile(current.profiles, profile),
      editingProfile: null,
      error: null,
    }));
    setFormOpen(false);
  };

  const handleOpened = (profile: ConnectionProfile) => {
    setState((current) => ({
      ...current,
      activeId: profile.id,
      error: null,
    }));
    onOpenConnection(profile);
  };

  const handleOpen = async (profile: ConnectionProfile, openFailedMessage?: string) => {
    if (openInFlight.current) return;
    openInFlight.current = true;
    const requestScope = currentOpenScope.current;
    const isCurrent = () => mountedRef.current && currentOpenScope.current === requestScope;
    const cleanupOpenedConnection = async (info: ConnectionInfo) => {
      if (info.connection_token) await closeConnectionIfCurrent(profile.id, info.connection_token);
    };
    setFailure(null);
    const previousActiveId = activeId;
    setState((current) => ({
      ...current,
      openingId: profile.id,
      error: null,
    }));
    try {
      const info = await runWithSshHostKeyConfirmation(() => openConnection(profile.id), cleanupOpenedConnection);
      if (info === null) return;
      if (!isCurrent()) {
        await cleanupOpenedConnection(info);
        return;
      }
      if (previousActiveId && previousActiveId !== profile.id) {
        try {
          await closeConnection(previousActiveId);
        } catch {
          let cleanupFailed = false;
          try {
            if (info.connection_token) await cleanupOpenedConnection(info);
            else await closeConnection(profile.id);
          } catch {
            cleanupFailed = true;
          }
          if (!isCurrent()) return;
          setState((current) => ({
            ...current,
            activeId: previousActiveId,
            error: cleanupFailed
              ? connectionCleanupFailedMessage
              : connectionSwitchFailedMessage,
          }));
          return;
        }
      }
      if (!isCurrent()) {
        await cleanupOpenedConnection(info);
        return;
      }
      handleOpened(profile);
    } catch (caught) {
      if (isCurrent()) setFailure(connectionFailureFeedback(caught, profile, "打开连接失败，请稍后重试。", openFailedMessage));
    } finally {
      openInFlight.current = false;
      if (mountedRef.current) setState((current) => ({ ...current, openingId: null }));
    }
  };
  handleOpenRef.current = (profile: ConnectionProfile) => handleOpen(profile);

  const handleDelete = async (profile: ConnectionProfile) => {
    if (deleteInFlight.current || state.loading || state.saving || state.testingId || state.openingId || transferBusy) {
      return;
    }
    if (!await confirm(`确定删除连接“${profile.name}”吗？`)) return;
    if (!mountedRef.current || currentConfirmRef.current !== confirm || deleteInFlight.current) return;
    const wasEditing = state.editingProfile?.id === profile.id;
    const wasActive = activeId === profile.id;
    deleteInFlight.current = true;

    setState((current) => ({
      ...current,
      deletingId: profile.id,
      error: null,
    }));
    try {
      await deleteConnection(profile.id);
      if (!mountedRef.current) return;
      setState((current) => ({
        ...current,
        profiles: current.profiles.filter((item) => item.id !== profile.id),
        activeId: current.activeId === profile.id ? null : current.activeId,
        editingProfile:
          current.editingProfile?.id === profile.id ? null : current.editingProfile,
        deletingId: null,
      }));
      if (wasEditing) {
        setFormOpen(false);
      }
      if (wasActive) {
        onOpenConnection(null);
      }
    } catch (caught) {
      if (!mountedRef.current) return;
      setState((current) => ({
        ...current,
        deletingId: null,
        error: toUserFacingError(caught, "删除连接失败，请稍后重试。"),
      }));
    } finally {
      deleteInFlight.current = false;
    }
  };

  const handleAdd = () => {
    if (openInFlight.current) return;
    setFailure(null);
    setState((current) => ({
      ...current,
      editingProfile: null,
      error: null,
    }));
    setFormOpen(true);
  };

  const handleEdit = (profile: ConnectionProfile) => {
    if (openInFlight.current) return;
    setFailure(null);
    setState((current) => ({
      ...current,
      editingProfile: profile,
      error: null,
    }));
    setFormOpen(true);
  };

  const handleCancel = () => {
    setState((current) => ({
      ...current,
      editingProfile: null,
      error: null,
      testingId: null,
      saving: false,
    }));
    setFormOpen(false);
  };

  const handleExport = async () => {
    if (transferBusy) {
      return;
    }
    setTransferBusy(true);
    setTransferFeedback(null);
    setState((current) => ({ ...current, error: null }));
    try {
      const documentValue = await exportConnections();
      downloadConnectionDocument(documentValue);
      setTransferFeedback({
        kind: "success",
        message: `连接已导出：${documentValue.connections.length} 条。`,
        details: ["导出文件不包含密码、CA PEM、客户端证书或私钥。"],
      });
    } catch (caught) {
      setState((current) => ({
        ...current,
        error: toUserFacingError(caught, "导出连接失败，请稍后重试。"),
      }));
    } finally {
      setTransferBusy(false);
    }
  };

  const handleImportFile = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file || transferBusy) {
      return;
    }
    if (file.size > MAX_IMPORT_BYTES) {
      setTransferFeedback(null);
      setState((current) => ({
        ...current,
        error: "连接导入文件不能超过 10 MB。",
      }));
      return;
    }

    setTransferBusy(true);
    setTransferFeedback(null);
    setState((current) => ({ ...current, error: null }));
    try {
      const result = await importConnections({ content: await file.text() });
      if (result.imported.length > 0) {
        setState((current) => ({
          ...current,
          profiles: [...current.profiles, ...result.imported],
          error: null,
        }));
      }
      const feedback = transferFeedbackFromResult(result);
      setTransferFeedback(feedback);
    } catch (caught) {
      setState((current) => ({
        ...current,
        error: toUserFacingError(caught, "导入连接失败，请检查 JSON 文件。"),
      }));
    } finally {
      setTransferBusy(false);
    }
  };

  const editingId = state.editingProfile?.id ?? "new";
  const normalizedQuery = nameQuery.trim().toLocaleLowerCase();
  const visibleProfiles = state.profiles.filter((profile) =>
    profile.name.toLocaleLowerCase().includes(normalizedQuery),
  );
  const hasSearch = normalizedQuery.length > 0;

  const actions = (
    <div className="page-heading-actions connections-actions" role="group" aria-label="连接操作">
      <label className="button button-secondary transfer-file-button">
        导入连接
        <input
          autoCapitalize="off"
          autoCorrect="off"
          type="file"
          aria-label="导入连接文件"
          accept="application/json,.json"
          onChange={(event) => void handleImportFile(event)}
          disabled={state.loading || transferBusy}
        />
      </label>
      <button
        type="button"
        className="button button-secondary"
        onClick={() => void handleExport()}
        disabled={state.loading || transferBusy}
      >
        {transferBusy ? "处理中…" : "导出连接"}
      </button>
      {!state.loading ? (
        <button type="button" className="button button-primary" onClick={handleAdd} disabled={Boolean(state.openingId)}>
          新增连接
        </button>
      ) : null}
    </div>
  );

  return (
    <section
      className="connections-page"
      aria-labelledby={formOpen ? "connection-form-title" : "connections-page-title"}
      aria-busy={
        state.loading || state.saving || Boolean(state.testingId) || Boolean(state.openingId) || transferBusy
      }
    >
      {confirmationDialog}
      {sshHostKeyDialog}
      {!formOpen ? (
        <>
          <div className="page-heading connections-heading">
            <h2 id="connections-page-title" data-app-section="connections" tabIndex={-1}>连接管理</h2>
            {actionsTarget ? createPortal(actions, actionsTarget) : actions}
          </div>

          {state.error ? <Toast kind="error" message={state.error} resetKey={state} onClose={() => setState((current) => ({ ...current, error: null }))} /> : null}
          {failure ? <Toast kind="error" message={failure.message} details={failure.details} durationMs={null} resetKey={failureToken} onClose={() => setFailure(null)} /> : null}

          {transferFeedback ? <Toast kind={transferFeedback.kind} message={transferFeedback.message} details={transferFeedback.details} resetKey={transferFeedbackToken} onClose={() => setTransferFeedback(null)} /> : null}

          {state.loading ? (
            <p className="loading-state" role="status" aria-live="polite">
              正在加载连接…
            </p>
          ) : (
            <>
              {state.profiles.length > 0 && (
                <div className="connections-toolbar" role="group" aria-label="连接搜索">
                  <label className="connections-search">
                    <span className="sr-only">搜索连接名称</span>
                    <svg className="connections-search-icon" viewBox="0 0 20 20" fill="none" aria-hidden="true">
                      <circle cx="8.5" cy="8.5" r="5.5" stroke="currentColor" strokeWidth="1.5" />
                      <path d="m12.5 12.5 4 4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
                    </svg>
                    <input
                      type="search"
                      autoCapitalize="off"
                      autoCorrect="off"
                      spellCheck={false}
                      value={nameQuery}
                      placeholder="搜索连接名称"
                      onChange={(event) => setNameQuery(event.target.value)}
                    />
                  </label>
                  {nameQuery.length > 0 && (
                    <button type="button" className="button button-quiet" onClick={() => setNameQuery("")}>
                      清除搜索
                    </button>
                  )}
                  <p className="connections-count" aria-live="polite" aria-atomic="true">
                    {hasSearch
                      ? `显示 ${visibleProfiles.length} / ${state.profiles.length} 个连接`
                      : `共 ${state.profiles.length} 个连接`}
                  </p>
                </div>
              )}
              {state.profiles.length > 0 && visibleProfiles.length === 0 ? (
                <div className="empty-state connections-empty-filter">
                  <h3>没有匹配的连接</h3>
                  <p>试试其他连接名称，或清除搜索查看全部连接。</p>
                </div>
              ) : (
                <ConnectionList
                  profiles={visibleProfiles}
                  activeId={activeId}
                  openingId={state.openingId}
                  deletingId={state.deletingId}
                  onEdit={handleEdit}
                  onOpen={(profile) => void handleOpen(profile)}
                  onDelete={(profile) => void handleDelete(profile)}
                />
              )}
            </>
          )}
        </>
      ) : (
        <ConnectionForm
          initial={state.editingProfile ?? undefined}
          onSaved={handleSaved}
          onCancel={handleCancel}
          onConnect={(profile) => handleOpen(profile, savedButOpenFailedMessage)}
          onTestingChange={(testing) =>
            setState((current) => ({
              ...current,
              testingId: testing ? editingId : null,
            }))
          }
          onSavingChange={(saving) =>
            setState((current) => ({ ...current, saving }))
          }
        />
      )}
    </section>
  );
}

export default ConnectionPage;
