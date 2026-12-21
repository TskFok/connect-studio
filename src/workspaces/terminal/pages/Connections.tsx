import { useEffect, useMemo, useRef, useState, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Plus,
  Key,
  Lock,
  MoreVertical,
  Pencil,
  Trash2,
  Terminal,
  FolderPlus,
  FolderOpen,
  Zap,
  Loader2,
  GripVertical,
  Star,
} from "lucide-react";
import { useNavigate } from "react-router-dom";
import { Button } from "@terminal/components/ui/button";
import { Input } from "@terminal/components/ui/input";
import { Label } from "@terminal/components/ui/label";
import { HostKeyCacheControl } from "@terminal/components/ssh/HostKeyCacheControl";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@terminal/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@terminal/components/ui/dropdown-menu";
import {
  ConnectionActiveStrip,
  ConnectionEmptyState,
  ConnectionGroupSection,
  ConnectionHubHeader,
  useConnectionViewMode,
  type ConnectionFilterChip,
} from "../../../components/connection-hub/ConnectionHub";
import {
  ConnectionEditorBanner,
  ConnectionEditorSection,
  ConnectionEditorSegmented,
  ConnectionEditorShell,
} from "../../../components/connection-editor/ConnectionEditor";
import { useAppStore, type ConnectionInfo, type ConnectionSummary } from "@terminal/store";
import { loadConnectionCatalog, mutateConnectionCatalog } from "@terminal/lib/connectionCatalog";
import {
  canDropConnectionDragPayload,
  canDropGroupDragPayload,
  type ConnectionDragPayload,
  getConnectionAccordionSections,
  groupConnectionsForDisplay,
  isConnectionSortingDisabled,
  moveItemById,
  readCollapsedGroupIds,
  reorderConnectionsWithinGroup,
  writeCollapsedGroupIds,
} from "@terminal/lib/connectionGroups";
import { cn } from "@terminal/lib/utils";
import {
  getConnectionFileTransferPath,
  getConnectionPrimaryNavigationState,
  getTerminalNavigationState,
} from "@terminal/lib/connectionNavigation";
import {
  authTypeLabel,
  buildConnectionCredentials,
  buildEditedConnectionCredentials,
  type ConnectionAuthType,
} from "@terminal/lib/connectionAuth";
import {
  pathFromOpenDialogSelection,
  privateKeyFileDialogOptions,
} from "@terminal/lib/privateKeyPath";

interface ConnectionFormData {
  name: string;
  host: string;
  port: number;
  username: string;
  authType: ConnectionAuthType;
  password: string;
  privateKey: string;
  privateKeyPassphrase: string;
  groupId: string | null;
  keepaliveIntervalSecs: number;
  keepaliveMax: number;
  isImportant: boolean;
}

const emptyForm: ConnectionFormData = {
  name: "",
  host: "",
  port: 22,
  username: "root",
  authType: "password",
  password: "",
  privateKey: "",
  privateKeyPassphrase: "",
  groupId: null,
  keepaliveIntervalSecs: 30,
  keepaliveMax: 3,
  isImportant: false,
};

export function Connections() {
  const navigate = useNavigate();
  const connections = useAppStore((s) => s.connections);
  const groups = useAppStore((s) => s.groups);
  const sessions = useAppStore((s) => s.sessions);

  const [search, setSearch] = useState("");
  const [dialogOpen, setDialogOpen] = useState(false);
  const [groupDialogOpen, setGroupDialogOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const editingDetailRef = useRef<ConnectionInfo | null>(null);
  const [form, setForm] = useState<ConnectionFormData>(emptyForm);
  const [groupForm, setGroupForm] = useState({ name: "", color: "#3b82f6" });
  const [activeFilter, setActiveFilter] = useState<string>("all");
  const [viewMode, setViewMode] = useConnectionViewMode("cs.terminal.connections.view");
  const [collapsedGroupIds, setCollapsedGroupIds] = useState<Set<string>>(
    () => new Set()
  );
  const [dragOverGroupId, setDragOverGroupId] = useState<string | null>(null);
  const [dragOverConnectionId, setDragOverConnectionId] = useState<string | null>(
    null
  );
  const pointerDragCleanupRef = useRef<(() => void) | null>(null);
  const activeTestAttemptRef = useRef(0);
  const activeTestSessionIdRef = useRef<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<{
    ok: boolean;
    message: string;
  } | null>(null);

  const cancelActiveTest = useCallback(() => {
    activeTestAttemptRef.current += 1;
    const sessionId = activeTestSessionIdRef.current;
    activeTestSessionIdRef.current = null;
    setTesting(false);
    if (sessionId) {
      void invoke("ssh_auth_cancel", { sessionId }).catch(() => {});
    }
  }, []);

  useEffect(() => () => cancelActiveTest(), [cancelActiveTest]);

  const loadData = useCallback(async () => {
    try {
      await loadConnectionCatalog();
    } catch {
      // Will fail outside Tauri - use empty data
    }
  }, []);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  useEffect(() => {
    if (typeof window === "undefined") {
      return;
    }

    const validGroupIds = new Set(groups.map((group) => group.id));
    const next = readCollapsedGroupIds(window.localStorage, validGroupIds);
    setCollapsedGroupIds(next);
    writeCollapsedGroupIds(window.localStorage, next);
  }, [groups]);

  const handleSave = async () => {
    const credentials = editingId && editingDetailRef.current
      ? buildEditedConnectionCredentials(form, editingDetailRef.current)
      : buildConnectionCredentials(form);
    try {
      if (editingId) {
        await mutateConnectionCatalog("update_connection", {
          request: {
            id: editingId,
            name: form.name,
            host: form.host,
            port: form.port,
            username: form.username,
            authType: form.authType,
            ...credentials,
            groupId: form.groupId,
            keepaliveIntervalSecs: form.keepaliveIntervalSecs,
            keepaliveMax: form.keepaliveMax,
            isImportant: form.isImportant,
          },
        });
      } else {
        await mutateConnectionCatalog("create_connection", {
          request: {
            name: form.name,
            host: form.host,
            port: form.port,
            username: form.username,
            authType: form.authType,
            ...credentials,
            groupId: form.groupId,
            keepaliveIntervalSecs: form.keepaliveIntervalSecs,
            keepaliveMax: form.keepaliveMax,
            isImportant: form.isImportant,
          },
        });
      }
      setDialogOpen(false);
      setForm(emptyForm);
      setEditingId(null);
      editingDetailRef.current = null;
    } catch (err) {
      console.error("save connection error:", err);
    }
  };

  const handlePickPrivateKey = async () => {
    const selection = await open(privateKeyFileDialogOptions(form.privateKey));
    const path = pathFromOpenDialogSelection(selection);
    if (!path) {
      return;
    }
    setForm((current) => ({ ...current, privateKey: path }));
  };

  const handleEdit = async (conn: ConnectionSummary) => {
    cancelActiveTest();
    try {
      const fullConn = await invoke<ConnectionInfo | null>("get_connection", { id: conn.id });
      if (!fullConn) throw new Error("连接详情不存在");
      editingDetailRef.current = fullConn;
      setEditingId(conn.id);
      setTestResult(null);
      setForm({
      name: fullConn.name,
      host: fullConn.host,
      port: fullConn.port,
      username: fullConn.username,
      authType: fullConn.authType as ConnectionAuthType,
      password: "",
      privateKey: fullConn.privateKey ?? "",
      privateKeyPassphrase: "",
      groupId: fullConn.groupId,
      keepaliveIntervalSecs: fullConn.keepaliveIntervalSecs ?? 30,
      keepaliveMax: fullConn.keepaliveMax ?? 3,
      isImportant: fullConn.isImportant ?? false,
      });
      setDialogOpen(true);
    } catch (err) {
      console.error("load connection detail error:", err);
    }
  };

  const handleDelete = async (id: string) => {
    try {
      await mutateConnectionCatalog("delete_connection", { id });
    } catch (err) {
      console.error("delete error:", err);
    }
  };

  const handleOpenTerminal = (conn: ConnectionSummary) => {
    const target = getTerminalNavigationState(conn.id);
    navigate(target.pathname, { state: target.state });
  };

  const handleOpenConnection = (conn: ConnectionSummary) => {
    const target = getConnectionPrimaryNavigationState(conn.id);
    navigate(target.pathname, { state: target.state });
  };

  const handleOpenFileTransfer = (conn: ConnectionSummary) => {
    navigate(getConnectionFileTransferPath(conn.id));
  };

  const handleToggleImportant = async (conn: ConnectionSummary) => {
    try {
      const fullConn = await invoke<ConnectionInfo | null>("get_connection", { id: conn.id });
      if (!fullConn) throw new Error("连接详情不存在");
      const credentials = buildConnectionCredentials({
        authType: fullConn.authType as ConnectionAuthType,
        password: fullConn.password ?? "",
        privateKey: fullConn.privateKey ?? "",
        privateKeyPassphrase: fullConn.privateKeyPassphrase ?? "",
      });
      await mutateConnectionCatalog("update_connection", {
        request: {
          id: fullConn.id,
          name: fullConn.name,
          host: fullConn.host,
          port: fullConn.port,
          username: fullConn.username,
          authType: fullConn.authType,
          ...credentials,
          groupId: fullConn.groupId,
          keepaliveIntervalSecs: fullConn.keepaliveIntervalSecs ?? 30,
          keepaliveMax: fullConn.keepaliveMax ?? 3,
          isImportant: !(fullConn.isImportant ?? false),
        },
      });
    } catch (err) {
      console.error("toggle important error:", err);
    }
  };

  const toggleGroupCollapsed = (groupId: string) => {
    setCollapsedGroupIds((current) => {
      const next = new Set(current);
      if (next.has(groupId)) {
        next.delete(groupId);
      } else {
        next.add(groupId);
      }
      if (typeof window !== "undefined") {
        writeCollapsedGroupIds(window.localStorage, next);
      }
      return next;
    });
  };

  const handleGroupDrop = async (sourceGroupId: string, targetGroupId: string) => {
    if (sourceGroupId === targetGroupId) {
      return;
    }

    const nextGroups = moveItemById(
      groups,
      sourceGroupId,
      targetGroupId,
      (group) => group.id
    );
    if (nextGroups === groups) {
      return;
    }

    try {
      await mutateConnectionCatalog("reorder_groups", {
        request: { groupIds: nextGroups.map((group) => group.id) },
      });
    } catch (err) {
      console.error("reorder groups error:", err);
    }
  };

  const handleConnectionDrop = async (
    sourceConnectionId: string,
    sourceGroupId: string | null,
    targetConnectionId: string,
    targetGroupId: string | null
  ) => {
    if (sourceConnectionId === targetConnectionId || sourceGroupId !== targetGroupId) {
      return;
    }

    const nextConnections = reorderConnectionsWithinGroup(
      connections,
      targetGroupId,
      sourceConnectionId,
      targetConnectionId
    );
    if (nextConnections === connections) {
      return;
    }

    try {
      await mutateConnectionCatalog("reorder_connections", {
        request: {
          groupId: targetGroupId,
          connectionIds: nextConnections
            .filter((connection) =>
              targetGroupId === null
                ? connection.groupId === null
                : connection.groupId === targetGroupId
            )
            .map((connection) => connection.id),
        },
      });
    } catch (err) {
      console.error("reorder connections error:", err);
    }
  };

  const getGroupDropTargetId = (x: number, y: number): string | null => {
    const target = document
      .elementFromPoint(x, y)
      ?.closest("[data-connection-group-drop-id]") as HTMLElement | null;
    return target?.dataset.connectionGroupDropId ?? null;
  };

  const getConnectionDropTarget = (
    x: number,
    y: number
  ): { id: string; groupId: string | null } | null => {
    const target = document
      .elementFromPoint(x, y)
      ?.closest("[data-connection-drop-id]") as HTMLElement | null;
    const id = target?.dataset.connectionDropId;
    if (!id) {
      return null;
    }
    const groupId = target.dataset.connectionDropGroupId || null;
    return { id, groupId };
  };

  const startPointerDrag = (
    payload: ConnectionDragPayload,
    e: React.PointerEvent<HTMLElement>
  ) => {
    if (sortingDisabled) {
      return;
    }

    e.preventDefault();
    e.stopPropagation();
    pointerDragCleanupRef.current?.();

    const handle = e.currentTarget;
    try {
      handle.setPointerCapture(e.pointerId);
    } catch {
      // Some webviews may not support pointer capture for this element.
    }

    const updateHover = (event: PointerEvent) => {
      if (payload.type === "group") {
        const targetGroupId = getGroupDropTargetId(event.clientX, event.clientY);
        setDragOverGroupId(
          targetGroupId && canDropGroupDragPayload(payload, targetGroupId)
            ? targetGroupId
            : null
        );
        return;
      }

      const target = getConnectionDropTarget(event.clientX, event.clientY);
      setDragOverConnectionId(
        target &&
          canDropConnectionDragPayload(payload, target.groupId, target.id)
          ? target.id
          : null
      );
    };

    const cleanup = () => {
      window.removeEventListener("pointermove", updateHover);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", cleanup);
      setDragOverGroupId(null);
      setDragOverConnectionId(null);
      pointerDragCleanupRef.current = null;
    };

    const finish = (event: PointerEvent) => {
      if (payload.type === "group") {
        const targetGroupId = getGroupDropTargetId(event.clientX, event.clientY);
        if (targetGroupId && canDropGroupDragPayload(payload, targetGroupId)) {
          void handleGroupDrop(payload.id, targetGroupId);
        }
      } else {
        const target = getConnectionDropTarget(event.clientX, event.clientY);
        if (
          target &&
          canDropConnectionDragPayload(payload, target.groupId, target.id)
        ) {
          void handleConnectionDrop(
            payload.id,
            payload.groupId,
            target.id,
            target.groupId
          );
        }
      }
      cleanup();
    };

    pointerDragCleanupRef.current = cleanup;
    window.addEventListener("pointermove", updateHover);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", cleanup);
  };

  const handleTestConnection = async () => {
    const attemptId = ++activeTestAttemptRef.current;
    const sessionId =
      typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
        ? `test-${crypto.randomUUID()}`
        : `test-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;

    activeTestSessionIdRef.current = sessionId;
    setTesting(true);
    setTestResult(null);

    const credentials =
      editingId && editingDetailRef.current
        ? buildEditedConnectionCredentials(form, editingDetailRef.current)
        : buildConnectionCredentials(form);

    try {
      const msg = await invoke<string>("test_connection", {
        request: {
          host: form.host,
          port: form.port,
          username: form.username,
          authType: form.authType,
          ...credentials,
          keepaliveIntervalSecs: form.keepaliveIntervalSecs,
          keepaliveMax: form.keepaliveMax,
          sessionId,
        },
      });
      if (activeTestAttemptRef.current === attemptId) {
        setTestResult({ ok: true, message: msg });
      }
    } catch (err: unknown) {
      if (activeTestAttemptRef.current === attemptId) {
        setTestResult({
          ok: false,
          message: typeof err === "string" ? err : String(err),
        });
      }
    } finally {
      if (activeTestAttemptRef.current === attemptId) {
        activeTestSessionIdRef.current = null;
        setTesting(false);
      }
    }
  };

  const handleSaveGroup = async () => {
    try {
      await mutateConnectionCatalog("create_group", {
        request: { name: groupForm.name, color: groupForm.color },
      });
      setGroupDialogOpen(false);
      setGroupForm({ name: "", color: "#3b82f6" });
    } catch (err) {
      console.error("save group error:", err);
    }
  };

  const sessionCountByConnId = useMemo(() => {
    const counts = new Map<string, number>();
    for (const session of sessions) {
      counts.set(session.connectionId, (counts.get(session.connectionId) ?? 0) + 1);
    }
    return counts;
  }, [sessions]);

  const activeConnectionCount = useMemo(
    () => connections.filter((c) => (sessionCountByConnId.get(c.id) ?? 0) > 0).length,
    [connections, sessionCountByConnId],
  );

  const importantCount = useMemo(
    () => connections.filter((c) => c.isImportant).length,
    [connections],
  );

  const filterChips = useMemo<ConnectionFilterChip[]>(() => {
    const chips: ConnectionFilterChip[] = [
      { id: "all", label: "全部", count: connections.length },
    ];
    if (activeConnectionCount > 0) {
      chips.push({ id: "active", label: "已连接", count: activeConnectionCount });
    }
    if (importantCount > 0) {
      chips.push({ id: "important", label: "重点 ★", count: importantCount });
    }
    chips.push({ id: "auth:key", label: "密钥" });
    chips.push({ id: "auth:password", label: "密码" });
    for (const g of groups) {
      chips.push({
        id: `group:${g.id}`,
        label: g.name,
        dotColor: g.color,
      });
    }
    return chips;
  }, [connections.length, activeConnectionCount, importantCount, groups]);

  const effectiveFilter = filterChips.some((chip) => chip.id === activeFilter)
    ? activeFilter
    : "all";

  const filteredConnections = connections.filter((c) => {
    const normalizedSearch = search.trim().toLowerCase();
    const matchesSearch =
      !normalizedSearch ||
      c.name.toLowerCase().includes(normalizedSearch) ||
      c.host.toLowerCase().includes(normalizedSearch) ||
      c.username.toLowerCase().includes(normalizedSearch);
    if (!matchesSearch) return false;

    if (effectiveFilter === "all") return true;
    if (effectiveFilter === "active") {
      return (sessionCountByConnId.get(c.id) ?? 0) > 0;
    }
    if (effectiveFilter === "important") return Boolean(c.isImportant);
    if (effectiveFilter === "auth:key") {
      return c.authType === "key" || c.authType === "key_password";
    }
    if (effectiveFilter === "auth:password") {
      return c.authType === "password";
    }
    if (effectiveFilter.startsWith("group:")) {
      return c.groupId === effectiveFilter.slice("group:".length);
    }
    return true;
  });

  const connectionSections = groupConnectionsForDisplay(
    filteredConnections,
    groups
  );
  const accordionSections = getConnectionAccordionSections(
    connectionSections,
    collapsedGroupIds
  );
  const sortingDisabled =
    isConnectionSortingDisabled(search) || effectiveFilter !== "all";

  const activeStripItems = useMemo(
    () =>
      connections
        .filter((c) => (sessionCountByConnId.get(c.id) ?? 0) > 0)
        .map((c) => ({
          id: c.id,
          name: c.name,
          subtitle: `${c.username}@${c.host}:${c.port}`,
          onClick: () => handleOpenTerminal(c),
        })),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- handleOpenTerminal 只依赖稳定的 navigate
    [connections, sessionCountByConnId],
  );

  const openCreateDialog = () => {
    cancelActiveTest();
    setEditingId(null);
    editingDetailRef.current = null;
    setForm(emptyForm);
    setTestResult(null);
    setDialogOpen(true);
  };

  const closeEditor = () => {
    cancelActiveTest();
    setDialogOpen(false);
    setTestResult(null);
    setEditingId(null);
    editingDetailRef.current = null;
  };

  const renderAuthTag = (authType: ConnectionSummary["authType"]) => (
    <span className="cs-conn-tag">
      {authType === "password" ? (
        <>
          <Lock className="h-3 w-3" />
          {authTypeLabel("password")}
        </>
      ) : authType === "key_password" ? (
        <>
          <Key className="h-3 w-3" />
          {authTypeLabel("key_password")}
        </>
      ) : (
        <>
          <Key className="h-3 w-3" />
          {authTypeLabel("key")}
        </>
      )}
    </span>
  );

  const renderMoreMenu = (conn: ConnectionSummary) => (
    <DropdownMenu>
      <DropdownMenuTrigger asChild onClick={(e) => e.stopPropagation()}>
        <button
          type="button"
          className="cs-conn-btn is-icon"
          aria-label={`更多操作 ${conn.name}`}
          title="更多操作"
        >
          <MoreVertical className="h-3.5 w-3.5" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuItem
          onClick={(e) => {
            e.stopPropagation();
            handleOpenTerminal(conn);
          }}
        >
          <Terminal className="mr-2 h-4 w-4" />
          连接
        </DropdownMenuItem>
        <DropdownMenuItem
          onClick={(e) => {
            e.stopPropagation();
            handleOpenFileTransfer(conn);
          }}
        >
          <FolderOpen className="mr-2 h-4 w-4" />
          文件传输
        </DropdownMenuItem>
        <DropdownMenuItem
          onClick={(e) => {
            e.stopPropagation();
            void handleToggleImportant(conn);
          }}
        >
          <Star className="mr-2 h-4 w-4" />
          {conn.isImportant ? "取消重点" : "标为重点"}
        </DropdownMenuItem>
        <DropdownMenuItem
          onClick={(e) => {
            e.stopPropagation();
            void handleEdit(conn);
          }}
        >
          <Pencil className="mr-2 h-4 w-4" />
          编辑
        </DropdownMenuItem>
        <DropdownMenuItem
          className="text-destructive"
          onClick={(e) => {
            e.stopPropagation();
            void handleDelete(conn.id);
          }}
        >
          <Trash2 className="mr-2 h-4 w-4" />
          删除
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );

  if (dialogOpen) {
    return (
      <ConnectionEditorShell
        emblem="SSH"
        emblemTone="ssh"
        mode={editingId ? "edit" : "create"}
        title={editingId ? "编辑连接" : "新建连接"}
        titleId="terminal-connection-editor-title"
        subtitle="填写 SSH 服务器地址、认证方式与保活策略。"
        onBack={closeEditor}
        onSubmit={(event) => {
          event.preventDefault();
          if (form.name && form.host) {
            void handleSave();
          }
        }}
        feedback={
          testResult ? (
            <ConnectionEditorBanner
              tone={testResult.ok ? "ok" : "danger"}
              message={testResult.message}
              onClose={() => setTestResult(null)}
            />
          ) : null
        }
        footerLeft={
          <button
            type="button"
            className="cs-conn-btn"
            onClick={handleTestConnection}
            disabled={!form.host || !form.username || testing}
          >
            {testing ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Zap className="h-3.5 w-3.5" />
            )}
            <span>{testing ? "测试中…" : "测试连接"}</span>
          </button>
        }
        footerRight={
          <>
            <button
              type="button"
              className="cs-conn-btn"
              onClick={closeEditor}
            >
              取消
            </button>
            <button
              type="submit"
              className="cs-conn-btn is-primary"
              disabled={!form.name || !form.host}
            >
              {editingId ? "保存" : "创建"}
            </button>
          </>
        }
      >
        <ConnectionEditorSection
          title="基本信息"
          description="设置服务器名称、分组与连接地址。"
        >
          <div className="cs-conn-grid">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label is-required">连接名称</span>
              <input
                className="cs-conn-input"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                placeholder="例如：生产跳板机"
                value={form.name}
                onChange={(e) => setForm({ ...form, name: e.target.value })}
              />
            </label>
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">分组</span>
              <select
                className="cs-conn-select"
                value={form.groupId ?? "none"}
                onChange={(e) =>
                  setForm({
                    ...form,
                    groupId: e.target.value === "none" ? null : e.target.value,
                  })
                }
              >
                <option value="none">无分组</option>
                {groups.map((g) => (
                  <option key={g.id} value={g.id}>
                    {g.name}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="cs-conn-grid is-host-port">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label is-required">主机地址</span>
              <input
                className="cs-conn-input is-mono"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                placeholder="192.168.1.1"
                value={form.host}
                onChange={(e) => setForm({ ...form, host: e.target.value })}
              />
            </label>
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">端口</span>
              <input
                className="cs-conn-input is-mono"
                type="number"
                min={1}
                max={65535}
                value={form.port}
                onChange={(e) =>
                  setForm({ ...form, port: parseInt(e.target.value, 10) || 22 })
                }
              />
            </label>
          </div>

          <button
            type="button"
            className="cs-conn-toggle-card is-clickable"
            aria-pressed={form.isImportant}
            onClick={() => setForm({ ...form, isImportant: !form.isImportant })}
          >
            <span className="cs-conn-toggle-meta">
              <span
                className={cn(
                  "cs-conn-toggle-icon",
                  form.isImportant && "is-warn",
                )}
              >
                <Star
                  className={cn("h-4 w-4", form.isImportant && "fill-current")}
                />
              </span>
              <span>
                <span className="cs-conn-toggle-title">重点连接</span>
                <span className="cs-conn-toggle-desc">
                  开启后连接卡片会使用琥珀色边框突出显示，便于快速定位核心主机
                </span>
              </span>
            </span>
            <span
              className={cn(
                "cs-conn-switch is-warn",
                form.isImportant && "is-on",
              )}
              aria-hidden="true"
            >
              <span className="cs-conn-switch-thumb" />
            </span>
          </button>
        </ConnectionEditorSection>

        <ConnectionEditorSection
          title="身份认证"
          description="配置登录账号与密码或私钥凭据。"
        >
          <div className="cs-conn-grid">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label is-required">用户名</span>
              <input
                className="cs-conn-input is-mono"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                placeholder="root"
                value={form.username}
                onChange={(e) => setForm({ ...form, username: e.target.value })}
              />
            </label>
            <div className="cs-conn-field">
              <span className="cs-conn-field-label">认证方式</span>
              <ConnectionEditorSegmented
                ariaLabel="认证方式"
                value={form.authType}
                onChange={(value) => setForm({ ...form, authType: value })}
                options={[
                  { value: "password", label: "密码认证" },
                  { value: "key", label: "密钥认证" },
                  { value: "key_password", label: "密钥 + 密码" },
                ]}
              />
            </div>
          </div>

          {form.authType === "password" ? (
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">密码</span>
              <input
                className="cs-conn-input"
                type="password"
                autoCapitalize="off"
                autoCorrect="off"
                placeholder={editingId ? "留空则保留已保存密码" : "输入密码"}
                value={form.password}
                onChange={(e) => setForm({ ...form, password: e.target.value })}
              />
            </label>
          ) : (
            <div className="cs-conn-grid">
              <div className="cs-conn-field cs-conn-span-full">
                <span className="cs-conn-field-label">私钥路径</span>
                <div className="cs-conn-path-row">
                  <input
                    className="cs-conn-input is-mono"
                    autoCapitalize="off"
                    autoCorrect="off"
                    spellCheck={false}
                    aria-label="私钥路径"
                    placeholder="~/.ssh/id_rsa"
                    value={form.privateKey}
                    onChange={(e) =>
                      setForm({ ...form, privateKey: e.target.value })
                    }
                  />
                  <button
                    type="button"
                    className="cs-conn-btn"
                    onClick={() => void handlePickPrivateKey()}
                  >
                    选择文件
                  </button>
                </div>
                <p className="cs-conn-hint">
                  可输入绝对路径（支持 ~ 展开），或点击选择文件
                </p>
              </div>
              <label
                className={cn(
                  "cs-conn-field",
                  form.authType !== "key_password" && "cs-conn-span-full",
                )}
              >
                <span className="cs-conn-field-label">私钥密码（可选）</span>
                <input
                  className="cs-conn-input"
                  type="password"
                  autoCapitalize="off"
                  autoCorrect="off"
                  placeholder="如果私钥有密码保护"
                  value={form.privateKeyPassphrase}
                  onChange={(e) =>
                    setForm({
                      ...form,
                      privateKeyPassphrase: e.target.value,
                    })
                  }
                />
              </label>
              {form.authType === "key_password" ? (
                <label className="cs-conn-field">
                  <span className="cs-conn-field-label">账号密码</span>
                  <input
                    className="cs-conn-input"
                    type="password"
                    autoCapitalize="off"
                    autoCorrect="off"
                    placeholder="公钥认证后的账号密码"
                    value={form.password}
                    onChange={(e) =>
                      setForm({ ...form, password: e.target.value })
                    }
                  />
                  <p className="cs-conn-hint">
                    适用于堡垒机等需先公钥、再密码或二次验证的场景
                  </p>
                </label>
              ) : null}
            </div>
          )}
        </ConnectionEditorSection>

        <ConnectionEditorSection
          title="保活与主机安全"
          description="配置客户端 Keepalive 心跳与主机密钥缓存。"
        >
          <div className="cs-conn-grid">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">Keepalive 间隔（秒）</span>
              <input
                className="cs-conn-input is-mono"
                type="number"
                min={0}
                max={86400}
                value={form.keepaliveIntervalSecs}
                onChange={(e) =>
                  setForm({
                    ...form,
                    keepaliveIntervalSecs: Math.max(
                      0,
                      Math.min(86400, parseInt(e.target.value, 10) || 0),
                    ),
                  })
                }
              />
              <p className="cs-conn-hint">
                0 表示不发送客户端 keepalive；堡垒机建议 30～120
              </p>
            </label>
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">Keepalive 容忍次数</span>
              <input
                className="cs-conn-input is-mono"
                type="number"
                min={0}
                max={100}
                value={form.keepaliveMax}
                onChange={(e) =>
                  setForm({
                    ...form,
                    keepaliveMax: Math.max(
                      0,
                      Math.min(100, parseInt(e.target.value, 10) || 0),
                    ),
                  })
                }
              />
              <p className="cs-conn-hint">
                连续多少次无对端数据后断开；0 表示不按次数断开；常用 3
              </p>
            </label>
          </div>
          <HostKeyCacheControl
            connectionId={editingId}
            host={form.host}
            port={form.port}
          />
        </ConnectionEditorSection>
      </ConnectionEditorShell>
    );
  }

  return (
    <div className="cs-conn-hub">
      <ConnectionHubHeader
        emblem="SSH"
        emblemTone="ssh"
        title="SSH 连接管理"
        subtitle={
          <>
            <span>共 {connections.length} 个已保存连接</span>
            {activeConnectionCount > 0 ? (
              <>
                <span>·</span>
                <span className="cs-conn-stat-live">
                  {activeConnectionCount} 个活跃会话
                </span>
              </>
            ) : importantCount > 0 ? (
              <>
                <span>·</span>
                <span>{importantCount} 个重点主机</span>
              </>
            ) : null}
          </>
        }
        actions={
          <>
            <button
              type="button"
              className="cs-conn-btn"
              onClick={() => setGroupDialogOpen(true)}
            >
              <FolderPlus className="h-3.5 w-3.5" />
              <span>新建分组</span>
            </button>
            <button
              type="button"
              className="cs-conn-btn is-primary"
              onClick={openCreateDialog}
            >
              <Plus className="h-3.5 w-3.5" />
              <span>新建连接</span>
            </button>
          </>
        }
        searchValue={search}
        onSearchChange={setSearch}
        searchPlaceholder="搜索连接名称、主机地址、用户名…"
        searchAriaLabel="搜索连接"
        showSearchClearButton={search.length > 0}
        filters={connections.length > 0 ? filterChips : undefined}
        activeFilter={effectiveFilter}
        onFilterChange={setActiveFilter}
        viewMode={viewMode}
        onViewModeChange={setViewMode}
        showToolbar={connections.length > 0}
      />

      <div className="cs-conn-body">
        {activeStripItems.length > 0 && !search.trim() && effectiveFilter === "all" ? (
          <ConnectionActiveStrip label="活跃会话直达" items={activeStripItems} />
        ) : null}

        {connections.length === 0 ? (
          <ConnectionEmptyState
            mark="SSH"
            headingLevel="h3"
            title="还没有连接"
            description="添加你的第一个 SSH 连接，支持终端会话、SFTP 文件传输与其他工作台隧道复用。"
            action={
              <button
                type="button"
                className="cs-conn-btn is-primary"
                onClick={openCreateDialog}
              >
                <Plus className="h-3.5 w-3.5" />
                <span>新建连接</span>
              </button>
            }
          />
        ) : filteredConnections.length === 0 ? (
          <ConnectionEmptyState
            mark="SSH"
            headingLevel="h3"
            title="没有匹配的连接"
            description="试试其他关键字，或切换回全部分组查看所有 SSH 主机。"
            action={
              <button
                type="button"
                className="cs-conn-btn"
                onClick={() => {
                  setSearch("");
                  setActiveFilter("all");
                }}
              >
                清除筛选条件
              </button>
            }
          />
        ) : (
          accordionSections.map((section) => {
            const panelId = `connection-group-panel-${section.id}`;
            const sectionGroupId =
              section.id === "ungrouped" ? null : section.id;

            return (
              <ConnectionGroupSection
                key={section.id}
                title={section.title}
                count={section.connectionCount}
                dotColor={section.color ?? "var(--text-3)"}
                collapsed={section.isCollapsed}
                onToggle={() => toggleGroupCollapsed(section.id)}
                panelId={panelId}
                dragOver={dragOverGroupId === section.id}
                headDataAttributes={{
                  "data-connection-group-drop-id": section.id,
                }}
                leading={
                  section.id !== "ungrouped" &&
                  section.isCollapsed &&
                  !sortingDisabled ? (
                    <span
                      role="button"
                      aria-label={`拖动分组 ${section.title}`}
                      className="cs-conn-drag-handle"
                      onClick={(e) => e.stopPropagation()}
                      onPointerDown={(e) =>
                        startPointerDrag({ type: "group", id: section.id }, e)
                      }
                    >
                      <GripVertical className="h-3.5 w-3.5" />
                    </span>
                  ) : null
                }
              >
                {viewMode === "cards" ? (
                  <div className="cs-conn-grid">
                    {section.visibleConnections.map((conn) => {
                      const activeSessions = sessionCountByConnId.get(conn.id) ?? 0;
                      const isActive = activeSessions > 0;
                      const address = `${conn.username}@${conn.host}:${conn.port}`;
                      return (
                        <article
                          key={conn.id}
                          data-connection-drop-id={conn.id}
                          data-connection-drop-group-id={sectionGroupId ?? ""}
                          className={cn(
                            "cs-conn-card",
                            isActive && "is-active",
                            conn.isImportant && "is-star",
                            dragOverConnectionId === conn.id && "is-drag-over",
                          )}
                          onClick={() => handleOpenConnection(conn)}
                        >
                          <div className="cs-conn-card-top">
                            {!sortingDisabled ? (
                              <span
                                role="button"
                                aria-label={`拖动连接 ${conn.name}`}
                                className="cs-conn-drag-handle"
                                onClick={(e) => e.stopPropagation()}
                                onPointerDown={(e) =>
                                  startPointerDrag(
                                    {
                                      type: "connection",
                                      id: conn.id,
                                      groupId: sectionGroupId,
                                    },
                                    e,
                                  )
                                }
                              >
                                <GripVertical className="h-3.5 w-3.5" />
                              </span>
                            ) : null}
                            <div
                              className={cn(
                                "cs-conn-tile",
                                conn.isImportant ? "is-warn" : isActive ? "is-ssh" : "",
                              )}
                              aria-hidden="true"
                            >
                              SSH
                            </div>
                            <div className="cs-conn-card-meta">
                              <h3 className="cs-conn-card-name" title={conn.name}>
                                {conn.name}
                              </h3>
                              <div className="cs-conn-card-addr" title={address}>
                                {address}
                              </div>
                            </div>
                            <div
                              className="cs-conn-card-top-actions"
                              onClick={(e) => e.stopPropagation()}
                            >
                              <button
                                type="button"
                                aria-label={
                                  conn.isImportant
                                    ? `取消重点标记 ${conn.name}`
                                    : `添加重点标记 ${conn.name}`
                                }
                                title={conn.isImportant ? "取消重点" : "标为重点"}
                                className={cn(
                                  "cs-conn-star-btn",
                                  conn.isImportant && "is-on",
                                )}
                                onClick={() => handleToggleImportant(conn)}
                              >
                                <Star
                                  className={cn(
                                    "h-3.5 w-3.5",
                                    conn.isImportant && "fill-current",
                                  )}
                                />
                              </button>
                              {renderMoreMenu(conn)}
                            </div>
                          </div>

                          <div className="cs-conn-tags">
                            {conn.isImportant ? (
                              <span className="cs-conn-tag is-warn">重点</span>
                            ) : null}
                            {renderAuthTag(conn.authType)}
                            {section.color ? (
                              <span className="cs-conn-tag">
                                <span
                                  className="cs-conn-chip-dot"
                                  style={{ backgroundColor: section.color }}
                                  aria-hidden="true"
                                />
                                {section.title}
                              </span>
                            ) : null}
                          </div>

                          <div
                            className="cs-conn-card-foot"
                            onClick={(e) => e.stopPropagation()}
                          >
                            <span
                              className={cn("cs-conn-status", isActive && "is-ok")}
                            >
                              <span className="cs-conn-status-dot" aria-hidden="true" />
                              {isActive
                                ? `${activeSessions} 个会话活跃`
                                : "未连接"}
                            </span>
                            <div className="cs-conn-foot-actions">
                              <button
                                type="button"
                                className="cs-conn-btn is-sm is-ghost"
                                onClick={() => handleOpenFileTransfer(conn)}
                              >
                                文件传输
                              </button>
                              <button
                                type="button"
                                className="cs-conn-btn is-icon"
                                title={`编辑 ${conn.name}`}
                                aria-label={`编辑 ${conn.name}`}
                                onClick={() => handleEdit(conn)}
                              >
                                <Pencil className="h-3.5 w-3.5" />
                              </button>
                              <button
                                type="button"
                                className={cn(
                                  "cs-conn-btn is-sm",
                                  !isActive && "is-primary",
                                )}
                                onClick={() => handleOpenTerminal(conn)}
                              >
                                {isActive ? "切换终端" : "打开终端"}
                              </button>
                            </div>
                          </div>
                        </article>
                      );
                    })}
                  </div>
                ) : (
                  <div className="cs-conn-list-wrap">
                    {section.visibleConnections.map((conn) => {
                      const activeSessions = sessionCountByConnId.get(conn.id) ?? 0;
                      const isActive = activeSessions > 0;
                      const address = `${conn.username}@${conn.host}:${conn.port}`;
                      return (
                        <article
                          key={conn.id}
                          data-connection-drop-id={conn.id}
                          data-connection-drop-group-id={sectionGroupId ?? ""}
                          className={cn(
                            "cs-conn-row",
                            isActive && "is-active",
                            dragOverConnectionId === conn.id && "is-drag-over",
                          )}
                          onClick={() => handleOpenConnection(conn)}
                        >
                          <div className="cs-conn-row-lead">
                            {!sortingDisabled ? (
                              <span
                                role="button"
                                aria-label={`拖动连接 ${conn.name}`}
                                className="cs-conn-drag-handle"
                                onClick={(e) => e.stopPropagation()}
                                onPointerDown={(e) =>
                                  startPointerDrag(
                                    {
                                      type: "connection",
                                      id: conn.id,
                                      groupId: sectionGroupId,
                                    },
                                    e,
                                  )
                                }
                              >
                                <GripVertical className="h-3.5 w-3.5" />
                              </span>
                            ) : null}
                            <div
                              className={cn(
                                "cs-conn-tile",
                                conn.isImportant ? "is-warn" : isActive ? "is-ssh" : "",
                              )}
                              aria-hidden="true"
                            >
                              SSH
                            </div>
                          </div>

                          <h3 className="cs-conn-row-name" title={conn.name}>
                            {conn.isImportant ? (
                              <Star className="h-3.5 w-3.5 shrink-0 fill-current text-warning" />
                            ) : null}
                            <span>{conn.name}</span>
                          </h3>

                          <div className="cs-conn-row-addr" title={address}>
                            {address}
                          </div>

                          <div className="cs-conn-tags cs-conn-row-tags">
                            {renderAuthTag(conn.authType)}
                          </div>

                          <span
                            className={cn(
                              "cs-conn-status cs-conn-row-status",
                              isActive && "is-ok",
                            )}
                          >
                            <span className="cs-conn-status-dot" aria-hidden="true" />
                            {isActive ? `${activeSessions} 会话` : "未连接"}
                          </span>

                          <div
                            className="cs-conn-foot-actions"
                            onClick={(e) => e.stopPropagation()}
                          >
                            <button
                              type="button"
                              className="cs-conn-btn is-sm is-ghost"
                              onClick={() => handleOpenFileTransfer(conn)}
                            >
                              文件传输
                            </button>
                            <button
                              type="button"
                              className="cs-conn-btn is-icon"
                              title={`编辑 ${conn.name}`}
                              aria-label={`编辑 ${conn.name}`}
                              onClick={() => handleEdit(conn)}
                            >
                              <Pencil className="h-3.5 w-3.5" />
                            </button>
                            <button
                              type="button"
                              className={cn(
                                "cs-conn-btn is-sm",
                                !isActive && "is-primary",
                              )}
                              onClick={() => handleOpenTerminal(conn)}
                            >
                              {isActive ? "切换" : "连接"}
                            </button>
                            {renderMoreMenu(conn)}
                          </div>
                        </article>
                      );
                    })}
                  </div>
                )}
              </ConnectionGroupSection>
            );
          })
        )}
      </div>

      <Dialog open={groupDialogOpen} onOpenChange={setGroupDialogOpen}>
        <DialogContent className="sm:max-w-[400px]">
          <DialogHeader>
            <DialogTitle>新建分组</DialogTitle>
            <DialogDescription>创建一个连接分组来组织你的服务器</DialogDescription>
          </DialogHeader>
          <div className="grid gap-4 py-4">
            <div className="space-y-2">
              <Label>分组名称</Label>
              <Input
                placeholder="production"
                value={groupForm.name}
                onChange={(e) =>
                  setGroupForm({ ...groupForm, name: e.target.value })
                }
              />
            </div>
            <div className="space-y-2">
              <Label>颜色</Label>
              <div className="flex gap-2">
                {[
                  "#3b82f6",
                  "#ef4444",
                  "#22c55e",
                  "#f59e0b",
                  "#8b5cf6",
                  "#ec4899",
                  "#06b6d4",
                  "#64748b",
                ].map((color) => (
                  <button
                    key={color}
                    className={`h-8 w-8 rounded-full border-2 transition-transform ${
                      groupForm.color === color
                        ? "border-foreground scale-110"
                        : "border-transparent"
                    }`}
                    style={{ backgroundColor: color }}
                    onClick={() => setGroupForm({ ...groupForm, color })}
                  />
                ))}
              </div>
            </div>
          </div>
          <DialogFooter>
            <Button
              variant="outline"
              onClick={() => setGroupDialogOpen(false)}
            >
              取消
            </Button>
            <Button onClick={handleSaveGroup} disabled={!groupForm.name}>
              创建
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

    </div>
  );
}
