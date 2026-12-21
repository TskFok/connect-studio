import { useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useConfirmDialog } from "../../components/useConfirmDialog";
import Toast from "../../components/Toast";
import { useFeedbackState } from "../../components/useFeedbackState";

import {
  closeConnection,
  closeConnectionIfCurrent,
  deleteConnection,
  listConnections,
  openConnection,
} from "../../lib/tauri";
import type {
  ConnectionInfo,
  ConnectionProfile,
} from "../../lib/types";
import ConnectionForm from "./ConnectionForm";
import ConnectionList, { isLocalConnection } from "./ConnectionList";
import { useSshHostKeyConfirmation } from "./useSshHostKeyConfirmation";
import {
  ConnectionActiveStrip,
  ConnectionEmptyState,
  ConnectionHubHeader,
  useConnectionViewMode,
  type ConnectionFilterChip,
} from "../../../../components/connection-hub/ConnectionHub";
import {
  initialConnectionPageState,
  connectionAddress,
  connectionCleanupFailedMessage,
  connectionSwitchFailedMessage,
  replaceProfile,
  savedButOpenFailedMessage,
  toUserFacingError,
  connectionFailureFeedback,
  type ConnectionFailureFeedback,
  type ConnectionPageState,
} from "./connectionState";

export interface ConnectionPageHandle {
  reloadProfiles: (profiles: ConnectionProfile[], reset: boolean) => void;
}

interface ConnectionPageProps {
  ref?: React.Ref<ConnectionPageHandle>;
  activeConnectionId?: string | null;
  onOpenConnection: (profile: ConnectionProfile | null) => void;
  actionsTarget?: HTMLElement | null;
  onProfilesChange?: (profiles: ConnectionProfile[]) => void;
  newConnectionRequestToken?: number;
  openConnectionRequest?: { id: string; token: number } | null;
}

export function ConnectionPage({
  ref,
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
  const [nameQuery, setNameQuery] = useState("");
  const [activeFilter, setActiveFilter] = useState("all");
  const [viewMode, setViewMode] = useConnectionViewMode("cs.redis.connections.view");
  const activeId = activeConnectionId === undefined ? state.activeId : activeConnectionId;
  const { confirm, confirmationDialog } = useConfirmDialog(JSON.stringify([
    activeId, state.profiles, state.editingProfile, formOpen, state.loading, state.saving,
    state.testingId, state.openingId, state.deletingId, nameQuery,
  ]));
  const currentConfirmRef = useRef(confirm);
  currentConfirmRef.current = confirm;
  const deleteInFlight = useRef(false);
  const openInFlight = useRef(false);
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 切换连接时生成新的打开令牌
  const openScope = useMemo(() => ({}), [activeId]);
  const currentOpenScope = useRef(openScope);
  currentOpenScope.current = openScope;
  const { runWithSshHostKeyConfirmation, confirmationDialog: sshHostKeyDialog } = useSshHostKeyConfirmation(JSON.stringify(["connection-page", activeId]));
  const mountedRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);

  const catalogGeneration = useRef(0);
  useImperativeHandle(ref, () => ({
    reloadProfiles(profiles, reset) {
      catalogGeneration.current += 1;
      if (reset) {
        setFormOpen(false);
        setFailure(null);
      }
      setState((current) => ({
        ...(reset ? initialConnectionPageState : current), profiles, loading: false, error: null,
      }));
    },
  }), [setFailure]);

  useEffect(() => {
    let mounted = true;
    const generation = catalogGeneration.current;
    void listConnections()
      .then((profiles) => {
        if (!mounted || generation !== catalogGeneration.current) {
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
        if (!mounted || generation !== catalogGeneration.current) {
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

  const lastNewTokenRef = useRef<number>(0);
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

  const lastOpenTokenRef = useRef<number>(0);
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
    if (deleteInFlight.current || state.loading || state.saving || state.testingId || state.openingId) {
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

  const editingId = state.editingProfile?.id ?? "new";
  const normalizedQuery = nameQuery.trim().toLocaleLowerCase();
  const hasSearch = normalizedQuery.length > 0;

  const filterChips = useMemo<ConnectionFilterChip[]>(() => {
    const chips: ConnectionFilterChip[] = [
      { id: "all", label: "全部", count: state.profiles.length },
    ];
    if (activeId && state.profiles.some((p) => p.id === activeId)) {
      chips.push({ id: "active", label: "已连接", count: 1 });
    }
    if (state.profiles.some((p) => Boolean(p.cluster))) {
      chips.push({ id: "cluster", label: "Cluster" });
    }
    if (state.profiles.some((p) => Boolean(p.sentinel))) {
      chips.push({ id: "sentinel", label: "Sentinel" });
    }
    if (state.profiles.some((p) => !p.cluster && !p.sentinel)) {
      chips.push({ id: "standalone", label: "单机" });
    }
    if (state.profiles.some((p) => isLocalConnection(p))) {
      chips.push({ id: "local", label: "本地" });
    }
    if (state.profiles.some((p) => Boolean(p.ssh))) {
      chips.push({ id: "ssh", label: "SSH 隧道" });
    }
    return chips;
  }, [state.profiles, activeId]);

  const effectiveFilter = filterChips.some((chip) => chip.id === activeFilter)
    ? activeFilter
    : "all";

  const visibleProfiles = state.profiles.filter((profile) => {
    if (hasSearch && !profile.name.toLocaleLowerCase().includes(normalizedQuery)) {
      return false;
    }
    if (effectiveFilter === "all") return true;
    if (effectiveFilter === "active") return activeId === profile.id;
    if (effectiveFilter === "cluster") return Boolean(profile.cluster);
    if (effectiveFilter === "sentinel") return Boolean(profile.sentinel);
    if (effectiveFilter === "standalone") return !profile.cluster && !profile.sentinel;
    if (effectiveFilter === "local") return isLocalConnection(profile);
    if (effectiveFilter === "ssh") return Boolean(profile.ssh);
    return true;
  });

  const activeProfile = activeId
    ? state.profiles.find((item) => item.id === activeId) ?? null
    : null;

  const actions = (
    <div className="page-heading-actions connections-actions" role="group" aria-label="连接操作">
      {!state.loading ? (
        <button
          type="button"
          className="cs-conn-btn is-primary"
          onClick={handleAdd}
          disabled={Boolean(state.openingId)}
        >
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2.1"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M12 5v14M5 12h14" />
          </svg>
          <span>新增连接</span>
        </button>
      ) : null}
    </div>
  );

  return (
    <section
      className={`connections-page${formOpen ? " cs-conn-redis-form-page" : " cs-conn-redis-page"}`}
      aria-labelledby={formOpen ? "connection-form-title" : "connections-page-title"}
      aria-busy={
        state.loading || state.saving || Boolean(state.testingId) || Boolean(state.openingId)
      }
    >
      {confirmationDialog}
      {sshHostKeyDialog}
      {!formOpen ? (
        <div className="cs-conn-hub">
          {actionsTarget ? createPortal(actions, actionsTarget) : null}
          <ConnectionHubHeader
            emblem="RD"
            emblemTone="redis"
            title="连接管理"
            titleId="connections-page-title"
            titleDataSection="connections"
            subtitle={
              <>
                <span aria-live="polite" aria-atomic="true">
                  {hasSearch || effectiveFilter !== "all"
                    ? `显示 ${visibleProfiles.length} / ${state.profiles.length} 个连接`
                    : `共 ${state.profiles.length} 个连接`}
                </span>
                {activeProfile ? (
                  <>
                    <span>·</span>
                    <span className="cs-conn-stat-live">1 个活跃连接</span>
                  </>
                ) : null}
              </>
            }
            actions={!actionsTarget ? actions : undefined}
            searchValue={nameQuery}
            onSearchChange={setNameQuery}
            searchPlaceholder="搜索连接名称…"
            searchAriaLabel="搜索连接名称"
            showSearchClearButton={nameQuery.length > 0}
            onSearchClear={() => setNameQuery("")}
            filters={state.profiles.length > 0 ? filterChips : undefined}
            activeFilter={effectiveFilter}
            onFilterChange={setActiveFilter}
            viewMode={viewMode}
            onViewModeChange={setViewMode}
            showToolbar={!state.loading && state.profiles.length > 0}
          />

          <div className="cs-conn-body">
            {state.error ? (
              <Toast
                kind="error"
                message={state.error}
                resetKey={state}
                onClose={() => setState((current) => ({ ...current, error: null }))}
              />
            ) : null}
            {failure ? (
              <Toast
                kind="error"
                message={failure.message}
                details={failure.details}
                durationMs={null}
                resetKey={failureToken}
                onClose={() => setFailure(null)}
              />
            ) : null}

            {state.loading ? (
              <p className="loading-state" role="status" aria-live="polite">
                正在加载连接…
              </p>
            ) : (
              <>
                {activeProfile && !hasSearch && effectiveFilter === "all" ? (
                  <ConnectionActiveStrip
                    label="活跃连接直达"
                    items={[
                      {
                        id: activeProfile.id,
                        name: activeProfile.name,
                        subtitle: connectionAddress(activeProfile),
                        onClick: () => void handleOpen(activeProfile),
                      },
                    ]}
                  />
                ) : null}

                {state.profiles.length > 0 && visibleProfiles.length === 0 ? (
                  <ConnectionEmptyState
                    mark="RD"
                    headingLevel="h3"
                    title="没有匹配的连接"
                    description="试试其他连接名称，或清除搜索查看全部连接。"
                    className="connections-empty-filter"
                    action={
                      <button
                        type="button"
                        className="cs-conn-btn"
                        onClick={() => {
                          setNameQuery("");
                          setActiveFilter("all");
                        }}
                      >
                        恢复全部连接
                      </button>
                    }
                  />
                ) : (
                  <ConnectionList
                    profiles={visibleProfiles}
                    activeId={activeId}
                    openingId={state.openingId}
                    deletingId={state.deletingId}
                    viewMode={viewMode}
                    onEdit={handleEdit}
                    onOpen={(profile) => void handleOpen(profile)}
                    onDelete={(profile) => void handleDelete(profile)}
                  />
                )}
              </>
            )}
          </div>
        </div>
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
