import { useMutation } from "@tanstack/react-query";
import { Loader2, PanelLeftOpen } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { toast } from "sonner";
import { asString } from "../lib/utils";
import { Button } from "@/components/ui/button";
import { ConnectionEditorPanel } from "../components/connections/connection-editor-panel";
import { ConnectionsSidebarPanel } from "../components/connections/connections-sidebar-panel";
import { EsConnectionHub } from "../components/connections/es-connection-hub";
import { EsHomeSidebar } from "../components/connections/es-home-sidebar";
import { EsResizableSidebar } from "../components/connections/es-resizable-sidebar";
import { SshProfileDialog } from "../components/connections/ssh-profile-dialog";
import { EsSheetNavigation, type EsWorkspaceSection } from "../components/es-sheet-navigation";
import { WorkspaceDialog } from "@/components/ui/workspace-dialog";
import {
  getAuthSecretFromForm,
  getSshTunnelForProfile,
  validateConnectionSecurity,
  validateSshHostKey,
} from "../lib/connection-security";
import { buildSshTunnelConfig, getSshSecretFromForm } from "../lib/connections";
import {
  defaultConnectionForm,
  defaultSshForm,
  getConnectionEditorLeaveBehavior,
  isConnectionFormDirty,
  isConnectionFormIncomplete,
  isSshFormIncomplete,
  type ConnectionEditorLeaveReason,
  type ConnectionEditorMode,
} from "../lib/connection-form";
import { CONSOLE_WORKSPACE_PATH, consolePathForRightPane } from "../lib/console-error-logs-panel";
import { useEsSidebarVisibility } from "../lib/use-es-sidebar-visibility";
import {
  buildConnectionDeleteDescription,
  buildSshProfileDeleteDescription,
} from "../lib/delete-confirmations";
import {
  buildConnectionLogContextFromForm,
  buildConnectionLogContextFromProfile,
  buildSshLogContextFromForm,
} from "../lib/error-logs";
import {
  DetailedError,
  extractUnknownErrorDiagnostics,
  extractUnknownErrorMessage,
} from "../lib/errors";
import { testConnection } from "../lib/http-client";
import {
  trustTerminalSshHostKey,
  validateSshTunnel,
  validateTerminalSshTunnel,
} from "../lib/tauri";
import { useAppState } from "../providers/app-state";
import { useEsHost } from "../providers/workspace-context";
import type {
  ConnectionFormValues,
  ConnectionProfile,
  SshProfile,
} from "../types/connections";

const zhNameSorter = new Intl.Collator("zh-CN");

type PendingLeave = {
  reason: Exclude<ConnectionEditorLeaveReason, "open-console">;
  mode: ConnectionEditorMode;
  connection?: ConnectionProfile;
  path?: string;
};

function compareConnections(left: ConnectionProfile, right: ConnectionProfile) {
  return asString(right.lastUsedAt).localeCompare(asString(left.lastUsedAt)) || zhNameSorter.compare(asString(left.name), asString(right.name));
}

function buildConnectionFormValues(
  connection: ConnectionProfile,
  password: string | null,
): ConnectionFormValues {
  const authType = connection.auth?.type ?? "basic";
  return {
    name: connection.name,
    baseUrl: connection.baseUrl,
    authType,
    username: connection.username,
    password: authType === "basic" ? password ?? "" : "",
    apiKey: authType === "apiKey" ? password ?? "" : "",
    bearerToken: authType === "bearer" ? password ?? "" : "",
    tlsMode: connection.tls?.mode ?? (connection.insecureTls ? "insecure" : "default"),
    tlsCaPath: connection.tls?.caPath ?? "",
    tlsFingerprint: connection.tls?.fingerprint ?? "",
    insecureTls: connection.insecureTls || connection.tls?.mode === "insecure",
    environment: connection.environment ?? "dev",
    readonly: connection.readonly ?? false,
    allowInsecureProductionTls: false,
    sshProfileId: connection.sshProfileId ?? "",
  };
}

export function ConnectionsPage() {
  const navigate = useNavigate();
  const location = useLocation();
  const host = useEsHost();
  const {
    connections,
    sshProfiles,
    terminalSshError,
    currentConnection,
    errorLogs = [],
    upsertConnection,
    upsertSshProfile,
    deleteConnection,
    deleteSshProfile,
    setCurrentConnection,
    getPassword,
    getSshSecret,
    getSshProfileForConnection,
    refreshTerminalSshHosts,
    recordErrorLog,
  } = useAppState();
  const [editorMode, setEditorMode] = useState<ConnectionEditorMode>("idle");
  const [formSnapshot, setFormSnapshot] = useState(defaultConnectionForm);
  const [pendingLeave, setPendingLeave] = useState<PendingLeave | null>(null);
  const { sidebarVisible, toggleSidebar } = useEsSidebarVisibility(host.active);
  const [sshDialogOpen, setSshDialogOpen] = useState(false);
  const [editingConnection, setEditingConnection] = useState<ConnectionProfile | null>(null);
  const [editingSshProfile, setEditingSshProfile] = useState<SshProfile | null>(null);
  const [connectionFormValues, setConnectionFormValues] = useState<ConnectionFormValues>(defaultConnectionForm);
  const [sshFormValues, setSshFormValues] = useState(defaultSshForm);
  const [testingConnectionId, setTestingConnectionId] = useState<string | null>(null);
  const [testingSshProfileId, setTestingSshProfileId] = useState<string | null>(null);
  const [refreshingTerminalSsh, setRefreshingTerminalSsh] = useState(false);
  const [pendingHostKeyTrust, setPendingHostKeyTrust] = useState<{
    profile: SshProfile;
    host: string;
    port: number;
    algorithm: string;
    fingerprint: string;
  } | null>(null);
  const [hostKeyTrustChecked, setHostKeyTrustChecked] = useState(false);
  const [trustingHostKey, setTrustingHostKey] = useState(false);
  const [pendingDeleteConnection, setPendingDeleteConnection] = useState<ConnectionProfile | null>(null);
  const [deletingConnection, setDeletingConnection] = useState(false);
  const [pendingDeleteSshProfile, setPendingDeleteSshProfile] = useState<SshProfile | null>(null);
  const [deletingSshProfile, setDeletingSshProfile] = useState(false);
  const sortedConnections = useMemo(
    () => [...connections].sort(compareConnections),
    [connections],
  );

  const sortedSshProfiles = useMemo(
    () => [...sshProfiles].sort((left, right) => asString(right.lastVerifiedAt).localeCompare(asString(left.lastVerifiedAt))),
    [sshProfiles],
  );

  const selectedSshProfile =
    connectionFormValues.sshProfileId.trim()
      ? sshProfiles.find((profile) => profile.id === connectionFormValues.sshProfileId.trim()) ?? null
      : null;

  const editorDirty = isConnectionFormDirty(connectionFormValues, formSnapshot);

  const sshSaveMutation = useMutation({
    mutationFn: async (payload: typeof sshFormValues) => {
      const sshTunnel = buildSshTunnelConfig(payload);
      const sshSecret = getSshSecretFromForm(payload) || null;
      const result = await validateSshTunnel({
        sshTunnel: {
          ...sshTunnel,
          hostKeyPolicy: editingSshProfile?.hostKeyPolicy ?? "trustOnFirstUse",
          trustedHostKeySha256: editingSshProfile?.trustedHostKeySha256 ?? null,
        },
        sshSecret,
      });

      if (!result.ok) {
        throw new DetailedError(result.errorMessage?.trim() || "SSH 通道验证失败", result.diagnostics ?? []);
      }

      const timestamp = new Date().toISOString();
      const profileForValidation: SshProfile =
        editingSshProfile ?? {
          id: "temporary",
          name: payload.name.trim() || sshTunnel.host,
          tunnel: sshTunnel,
          createdAt: timestamp,
          updatedAt: timestamp,
          lastVerifiedAt: timestamp,
          hostKeyPolicy: "trustOnFirstUse",
          trustedHostKeySha256: null,
        };
      const hostKeyValidation = validateSshHostKey(profileForValidation, result.hostKeySha256 ?? null);
      if (!hostKeyValidation.ok) {
        throw new DetailedError(hostKeyValidation.errorMessage ?? "SSH 主机指纹校验失败", result.diagnostics ?? []);
      }

      return upsertSshProfile(payload, editingSshProfile?.id, hostKeyValidation.trustedHostKeySha256);
    },
    onSuccess(profile) {
      toast.success(editingSshProfile ? "SSH 通道已更新。" : "SSH 通道已验证并保存。");
      setConnectionFormValues((current) => ({ ...current, sshProfileId: profile.id }));
      setEditingSshProfile(null);
      setSshFormValues(defaultSshForm);
      setSshDialogOpen(false);
    },
    onError(error) {
      const message = extractUnknownErrorMessage(error, "SSH 通道验证失败");
      toast.error(message);
      recordErrorLog({
        scope: "connection-save",
        title: editingSshProfile ? "更新 SSH 通道失败" : "新增 SSH 通道失败",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: buildSshLogContextFromForm(sshFormValues),
      });
    },
  });

  const saveMutation = useMutation({
    mutationFn: async (payload: ConnectionFormValues) => {
      const sshProfile = payload.sshProfileId.trim()
        ? sshProfiles.find((item) => item.id === payload.sshProfileId.trim()) ?? null
        : null;
      const sshSecret = await getSshSecret(sshProfile);
      const securityValidation = validateConnectionSecurity({
        id: editingConnection?.id ?? "temporary",
        name: payload.name.trim() || payload.baseUrl.trim(),
        baseUrl: payload.baseUrl,
        username: payload.username,
        auth: { type: payload.authType },
        tls: {
          mode: payload.tlsMode,
          caPath: payload.tlsCaPath.trim() || undefined,
          fingerprint: payload.tlsFingerprint.trim() || undefined,
        },
        environment: payload.environment,
        readonly: payload.readonly,
        insecureTls: payload.tlsMode === "insecure" || payload.insecureTls,
        sshProfileId: payload.sshProfileId.trim() || null,
        createdAt: new Date().toISOString(),
        updatedAt: new Date().toISOString(),
        lastUsedAt: new Date().toISOString(),
      }, { allowInsecureProductionTls: payload.allowInsecureProductionTls });
      if (!securityValidation.ok) {
        throw new DetailedError(securityValidation.warnings[0] ?? "连接安全配置无效", securityValidation.warnings);
      }

      await testConnection(
        {
          baseUrl: payload.baseUrl,
          username: payload.username,
          auth: { type: payload.authType },
          tls: {
            mode: payload.tlsMode,
            caPath: payload.tlsCaPath.trim() || undefined,
            fingerprint: payload.tlsFingerprint.trim() || undefined,
          },
          environment: payload.environment,
          readonly: payload.readonly,
          insecureTls: payload.tlsMode === "insecure" || payload.insecureTls,
          // 绑定的 SSH 主机读取不到时据此拒绝验证，避免绕过隧道直连并发送凭据。
          sshProfileId: payload.sshProfileId.trim() || null,
        },
        getAuthSecretFromForm(payload),
        sshSecret,
        getSshTunnelForProfile(sshProfile),
      );

      return upsertConnection(payload, editingConnection?.id);
    },
    onSuccess() {
      toast.success(editingConnection ? "连接已更新。" : "连接已保存。");
      setEditorMode("idle");
      setEditingConnection(null);
      setConnectionFormValues(defaultConnectionForm);
      setFormSnapshot(defaultConnectionForm);
      navigate(CONSOLE_WORKSPACE_PATH);
    },
    onError(error) {
      const message = extractUnknownErrorMessage(error, "连接失败");
      toast.error(message);
      recordErrorLog({
        scope: "connection-save",
        title: editingConnection ? "更新连接失败" : "新增连接失败",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: buildConnectionLogContextFromForm(connectionFormValues, selectedSshProfile),
      });
    },
  });

  function resetEditorToIdle() {
    setEditorMode("idle");
    setEditingConnection(null);
    setConnectionFormValues(defaultConnectionForm);
    setFormSnapshot(defaultConnectionForm);
  }

  function applyEditorDestination(next: PendingLeave) {
    if (next.path) {
      navigate(next.path);
      return;
    }
    if (next.mode === "create") {
      setEditingConnection(null);
      setConnectionFormValues(defaultConnectionForm);
      setFormSnapshot(defaultConnectionForm);
      setEditorMode("create");
      return;
    }
    if (next.mode === "edit" && next.connection) {
      void loadConnectionIntoEditor(next.connection);
      return;
    }
    resetEditorToIdle();
  }

  function requestEditorLeave(next: PendingLeave) {
    const behavior = getConnectionEditorLeaveBehavior({
      isDirty: editorDirty,
      savePending: saveMutation.isPending,
      reason: next.reason,
    });
    if (behavior === "block") {
      return;
    }
    if (behavior === "confirm") {
      setPendingLeave(next);
      return;
    }
    applyEditorDestination(next);
  }

  function openCreateConnection() {
    requestEditorLeave({ reason: "switch-editor", mode: "create" });
  }

  function openEditConnection(connection: ConnectionProfile) {
    requestEditorLeave({ reason: "switch-editor", mode: "edit", connection });
  }

  function handleCancelEditor() {
    requestEditorLeave({ reason: "cancel", mode: "idle" });
  }

  function confirmPendingLeave() {
    if (!pendingLeave) {
      return;
    }
    const next = pendingLeave;
    setPendingLeave(null);
    applyEditorDestination(next);
  }

  async function loadConnectionIntoEditor(connection: ConnectionProfile) {
    const password = await getPassword(connection);
    const nextValues = buildConnectionFormValues(connection, password);
    setEditingConnection(connection);
    setConnectionFormValues(nextValues);
    setFormSnapshot(nextValues);
    setEditorMode("edit");
  }

  function openCreateSshDialog() {
    setEditingSshProfile(null);
    setSshFormValues(defaultSshForm);
    setSshDialogOpen(true);
  }

  async function openEditSshDialog(profile: SshProfile) {
    const sshSecret = await getSshSecret(profile);
    setEditingSshProfile(profile);
    setSshFormValues({
      name: profile.name,
      sshHost: profile.tunnel.host,
      sshPort: String(profile.tunnel.port),
      sshUsername: profile.tunnel.username,
      sshAuthMethod: profile.tunnel.authMethod,
      sshPassword: profile.tunnel.authMethod === "password" ? sshSecret ?? "" : "",
      sshPrivateKeyPath: profile.tunnel.privateKeyPath,
      sshPassphrase: profile.tunnel.authMethod === "privateKey" ? sshSecret ?? "" : "",
    });
    setSshDialogOpen(true);
  }

  useEffect(() => {
    const params = new URLSearchParams(location.search);
    if (params.get("new") === "1") {
      setEditingConnection(null);
      setConnectionFormValues(defaultConnectionForm);
      setFormSnapshot(defaultConnectionForm);
      setEditorMode("create");
      navigate("/connections", { replace: true });
    }
  }, [location.search, navigate]);

  async function handleRefreshTerminalSsh() {
    if (!refreshTerminalSshHosts) return;
    setRefreshingTerminalSsh(true);
    try {
      const error = await refreshTerminalSshHosts();
      if (error) toast.error(error);
      else toast.success("已刷新终端 SSH 主机列表。");
    } finally {
      setRefreshingTerminalSsh(false);
    }
  }

  async function handleConfirmTrustHostKey() {
    if (!pendingHostKeyTrust || !hostKeyTrustChecked) return;
    setTrustingHostKey(true);
    try {
      const result = await trustTerminalSshHostKey(
        pendingHostKeyTrust.profile.id,
        pendingHostKeyTrust.fingerprint,
      );
      if (!result.ok) {
        throw new DetailedError(
          result.errorMessage?.trim() || "信任主机指纹并测试 SSH 通道失败",
          result.diagnostics ?? [],
        );
      }
      setPendingHostKeyTrust(null);
      setHostKeyTrustChecked(false);
      toast.success("已信任主机指纹并验证终端 SSH 通道成功（与终端工作台共享 known_hosts）。");
    } catch (error) {
      const message = extractUnknownErrorMessage(error, "信任主机指纹失败");
      toast.error(message);
      recordErrorLog({
        scope: "connection-test",
        title: "终端 SSH 主机指纹信任失败",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: {
          name: pendingHostKeyTrust.profile.name,
          sshTunnelEnabled: true,
          sshHost: pendingHostKeyTrust.host,
          sshPort: pendingHostKeyTrust.port,
          sshUsername: pendingHostKeyTrust.profile.tunnel.username,
          sshAuthMethod: pendingHostKeyTrust.profile.tunnel.authMethod,
        },
      });
    } finally {
      setTrustingHostKey(false);
    }
  }

  async function runSavedSshProfileTest(profile: SshProfile) {
    setTestingSshProfileId(profile.id);
    try {
      if (profile.source === "terminal") {
        const result = await validateTerminalSshTunnel(profile.id);
        if (result.needsHostKeyTrust && result.hostKeySha256) {
          setPendingHostKeyTrust({
            profile,
            host: result.host || profile.tunnel.host,
            port: result.port || profile.tunnel.port,
            algorithm: result.hostKeyAlgorithm || "ssh",
            fingerprint: result.hostKeySha256,
          });
          setHostKeyTrustChecked(false);
          return;
        }
        if (!result.ok) {
          throw new DetailedError(result.errorMessage?.trim() || "终端 SSH 通道测试失败", result.diagnostics ?? []);
        }
        toast.success("终端 SSH 主机通道测试成功。");
        return;
      }

      const sshSecret = await getSshSecret(profile);
      const result = await validateSshTunnel({
        sshTunnel: getSshTunnelForProfile(profile)!,
        sshSecret,
      });

      if (!result.ok) {
        throw new DetailedError(result.errorMessage?.trim() || "SSH 通道测试失败", result.diagnostics ?? []);
      }

      const hostKeyValidation = validateSshHostKey(profile, result.hostKeySha256 ?? null);
      if (!hostKeyValidation.ok) {
        throw new DetailedError(hostKeyValidation.errorMessage ?? "SSH 主机指纹校验失败", result.diagnostics ?? []);
      }

      toast.success("SSH 通道测试成功。");
    } catch (error) {
      const message = extractUnknownErrorMessage(error, "SSH 通道测试失败");
      toast.error(message);
      recordErrorLog({
        scope: "connection-test",
        title: "SSH 通道测试失败",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: {
          name: profile.name,
          sshTunnelEnabled: true,
          sshHost: profile.tunnel.host,
          sshPort: profile.tunnel.port,
          sshUsername: profile.tunnel.username,
          sshAuthMethod: profile.tunnel.authMethod,
        },
      });
    } finally {
      setTestingSshProfileId(null);
    }
  }

  async function runSavedConnectionTest(connection: ConnectionProfile) {
    setTestingConnectionId(connection.id);
    try {
      const sshProfile = getSshProfileForConnection(connection);
      const [password, sshSecret] = await Promise.all([getPassword(connection), getSshSecret(sshProfile)]);
      if (!password) {
        throw new Error("未找到已保存密码，请编辑连接后重新保存。");
      }

      await testConnection(
        {
          baseUrl: connection.baseUrl,
          username: connection.username,
          auth: connection.auth,
          tls: connection.tls,
          environment: connection.environment,
          readonly: connection.readonly,
          insecureTls: connection.insecureTls,
          sshProfileId: connection.sshProfileId,
        },
        password,
        sshSecret,
        getSshTunnelForProfile(sshProfile),
      );
      toast.success("连接测试成功。");
    } catch (error) {
      const message = extractUnknownErrorMessage(error, "连接测试失败");
      toast.error(message);
      recordErrorLog({
        scope: "connection-test",
        title: "已保存连接测试失败",
        summary: message,
        diagnostics: extractUnknownErrorDiagnostics(error),
        connection: buildConnectionLogContextFromProfile(connection, getSshProfileForConnection(connection)),
      });
    } finally {
      setTestingConnectionId(null);
    }
  }

  function handleDeleteSshProfile(profile: SshProfile) {
    setPendingDeleteSshProfile(profile);
  }

  async function submitDeleteSshProfileDialog() {
    if (!pendingDeleteSshProfile) {
      return;
    }

    setDeletingSshProfile(true);
    try {
      await deleteSshProfile(pendingDeleteSshProfile.id);
      setConnectionFormValues((current) =>
        current.sshProfileId === pendingDeleteSshProfile.id ? { ...current, sshProfileId: "" } : current,
      );
      toast.success("SSH 通道已删除。");
      setPendingDeleteSshProfile(null);
    } catch (error) {
      toast.error(extractUnknownErrorMessage(error, "删除 SSH 通道失败"));
    } finally {
      setDeletingSshProfile(false);
    }
  }

  function handleDeleteConnection(connection: ConnectionProfile) {
    setPendingDeleteConnection(connection);
  }

  async function submitDeleteConnectionDialog() {
    if (!pendingDeleteConnection) {
      return;
    }

    setDeletingConnection(true);
    try {
      await deleteConnection(pendingDeleteConnection.id);
      if (editingConnection?.id === pendingDeleteConnection.id) {
        resetEditorToIdle();
      }
      toast.success("连接已删除。");
      setPendingDeleteConnection(null);
    } catch (error) {
      toast.error(extractUnknownErrorMessage(error, "删除连接失败"));
    } finally {
      setDeletingConnection(false);
    }
  }

  function handleOpenConnection(connectionId: string) {
    const behavior = getConnectionEditorLeaveBehavior({
      isDirty: editorDirty,
      savePending: saveMutation.isPending,
      reason: "open-console",
    });
    if (behavior === "block") {
      return;
    }
    setCurrentConnection(connectionId);
    navigate(CONSOLE_WORKSPACE_PATH);
  }

  function handleSheetNavigation(section: EsWorkspaceSection) {
    if (section === "connections") return;

    requestEditorLeave({
      reason: "switch-editor",
      mode: "idle",
      path: currentConnection ? consolePathForRightPane(section) : "/logs",
    });
  }

  const isEditorOpen = editorMode !== "idle";

  const editorSidebarPanel = (
    <ConnectionsSidebarPanel
      connections={sortedConnections}
      currentConnectionId={currentConnection?.id ?? null}
      testingConnectionId={testingConnectionId}
      onCreateConnection={openCreateConnection}
      onOpenConnection={handleOpenConnection}
      onTestConnection={(item) => {
        void runSavedConnectionTest(item);
      }}
      onEditConnection={openEditConnection}
      onDeleteConnection={handleDeleteConnection}
    />
  );

  return (
    <div className="app-shell">
      <div className="flex h-full min-h-0">
        {sidebarVisible ? (
          <EsResizableSidebar>
            <EsHomeSidebar
              currentSection="connections"
              connections={sortedConnections}
              currentConnectionId={currentConnection?.id ?? null}
              errorLogCount={errorLogs.length}
              onNavigate={handleSheetNavigation}
              onOpenConnection={handleOpenConnection}
              onCreateConnection={openCreateConnection}
              onBackToDataHome={host.onBackToDataHome}
              onCollapse={toggleSidebar}
              editorSidebarSlot={isEditorOpen ? editorSidebarPanel : undefined}
            />
          </EsResizableSidebar>
        ) : null}
        <main className="cs-sheet workspace-main">
          {!sidebarVisible ? (
            <header className="es-sheet-header">
              <Button
                variant="ghost"
                size="compact-icon"
                aria-label="展开侧栏"
                title="展开侧栏 (⌘B)"
                onClick={toggleSidebar}
              >
                <PanelLeftOpen />
              </Button>
              <EsSheetNavigation
                current="connections"
                hasConnection={Boolean(currentConnection)}
                onNavigate={handleSheetNavigation}
              />
            </header>
          ) : null}
          <div className="es-sheet-body es-sheet-body-flush">
            {isEditorOpen ? (
              <ConnectionEditorPanel
                mode={editorMode}
                values={connectionFormValues}
                sshProfiles={sortedSshProfiles}
                selectedSshProfile={selectedSshProfile}
                saving={saveMutation.isPending}
                incomplete={isConnectionFormIncomplete(connectionFormValues)}
                testingSshProfileId={testingSshProfileId}
                onCreate={openCreateConnection}
                onCancel={handleCancelEditor}
                onSave={() => saveMutation.mutate(connectionFormValues)}
                onChange={setConnectionFormValues}
                onCreateSsh={openCreateSshDialog}
                onEditSsh={(profile) => {
                  void openEditSshDialog(profile);
                }}
                onTestSsh={(profile) => {
                  void runSavedSshProfileTest(profile);
                }}
                onDeleteSsh={handleDeleteSshProfile}
                onRefreshTerminalSsh={host.onOpenTerminalSsh ? () => void handleRefreshTerminalSsh() : undefined}
                onOpenTerminalSsh={host.onOpenTerminalSsh}
                refreshingTerminalSsh={refreshingTerminalSsh}
                terminalSshError={terminalSshError}
              />
            ) : (
              <EsConnectionHub
                connections={sortedConnections}
                currentConnectionId={currentConnection?.id ?? null}
                testingConnectionId={testingConnectionId}
                getSshProfileForConnection={getSshProfileForConnection}
                onCreateConnection={openCreateConnection}
                onOpenConnection={handleOpenConnection}
                onTestConnection={(item) => {
                  void runSavedConnectionTest(item);
                }}
                onEditConnection={openEditConnection}
                onDeleteConnection={handleDeleteConnection}
              />
            )}
          </div>
        </main>
      </div>

      <SshProfileDialog
        open={sshDialogOpen}
        title={editingSshProfile ? "编辑 SSH 通道" : "新增 SSH 通道"}
        values={sshFormValues}
        saving={sshSaveMutation.isPending}
        incomplete={isSshFormIncomplete(sshFormValues)}
        onClose={() => {
          if (sshSaveMutation.isPending) {
            return;
          }
          setSshDialogOpen(false);
        }}
        onChange={setSshFormValues}
        onSave={() => sshSaveMutation.mutate(sshFormValues)}
      />

      <WorkspaceDialog
        open={pendingLeave != null}
        title="放弃未保存的更改？"
        description="离开后，当前表单里尚未保存的修改会丢失。"
        onClose={() => setPendingLeave(null)}
        onConfirm={confirmPendingLeave}
        footer={
          <>
            <Button variant="outline" size="compact" onClick={() => setPendingLeave(null)}>
              继续编辑
            </Button>
            <Button size="compact" onClick={confirmPendingLeave}>放弃更改</Button>
          </>
        }
      >
        <div className="text-sm leading-7 text-muted-foreground">确认放弃后，会执行刚才的操作。</div>
      </WorkspaceDialog>

      <WorkspaceDialog
        open={pendingDeleteConnection != null}
        title="确认删除"
        description={
          pendingDeleteConnection ? buildConnectionDeleteDescription(pendingDeleteConnection) : ""
        }
        onClose={() => {
          if (!deletingConnection) {
            setPendingDeleteConnection(null);
          }
        }}
        onConfirm={submitDeleteConnectionDialog}
        confirmDisabled={deletingConnection}
        footer={
          <>
            <Button variant="outline" size="compact" disabled={deletingConnection} onClick={() => setPendingDeleteConnection(null)}>
              取消
            </Button>
            <Button variant="destructive" size="compact" disabled={deletingConnection} onClick={() => void submitDeleteConnectionDialog()}>
              {deletingConnection ? <Loader2 className="animate-spin" /> : null}
              删除
            </Button>
          </>
        }
      >
        <div className="text-sm leading-7 text-muted-foreground">删除后不可恢复。</div>
      </WorkspaceDialog>

      <WorkspaceDialog
        open={pendingDeleteSshProfile != null}
        title="确认删除"
        description={
          pendingDeleteSshProfile
            ? buildSshProfileDeleteDescription(
                pendingDeleteSshProfile,
                connections.filter((connection) => connection.sshProfileId === pendingDeleteSshProfile.id).length,
              )
            : ""
        }
        onClose={() => {
          if (!deletingSshProfile) {
            setPendingDeleteSshProfile(null);
          }
        }}
        onConfirm={submitDeleteSshProfileDialog}
        confirmDisabled={deletingSshProfile}
        footer={
          <>
            <Button variant="outline" size="compact" disabled={deletingSshProfile} onClick={() => setPendingDeleteSshProfile(null)}>
              取消
            </Button>
            <Button variant="destructive" size="compact" disabled={deletingSshProfile} onClick={() => void submitDeleteSshProfileDialog()}>
              {deletingSshProfile ? <Loader2 className="animate-spin" /> : null}
              删除
            </Button>
          </>
        }
      >
        <div className="text-sm leading-7 text-muted-foreground">删除后不可恢复。</div>
      </WorkspaceDialog>

      <WorkspaceDialog
        open={pendingHostKeyTrust != null}
        title="核验终端 SSH 主机指纹"
        description={
          pendingHostKeyTrust
            ? `首次通过「${pendingHostKeyTrust.profile.name}」建立 SSH 通道，请确认服务器公钥指纹后信任（将写入应用共享 known_hosts）。`
            : ""
        }
        onClose={() => {
          if (!trustingHostKey) {
            setPendingHostKeyTrust(null);
            setHostKeyTrustChecked(false);
          }
        }}
        onConfirm={() => {
          if (hostKeyTrustChecked && !trustingHostKey) {
            void handleConfirmTrustHostKey();
          }
        }}
        confirmDisabled={!hostKeyTrustChecked || trustingHostKey}
        footer={
          <>
            <Button
              variant="outline"
              size="compact"
              disabled={trustingHostKey}
              onClick={() => {
                setPendingHostKeyTrust(null);
                setHostKeyTrustChecked(false);
              }}
            >
              取消
            </Button>
            <Button
              size="compact"
              disabled={!hostKeyTrustChecked || trustingHostKey}
              onClick={() => void handleConfirmTrustHostKey()}
            >
              {trustingHostKey ? <Loader2 className="animate-spin" /> : null}
              信任并测试通道
            </Button>
          </>
        }
      >
        {pendingHostKeyTrust ? (
          <div className="space-y-3 text-xs leading-6 text-foreground">
            <div className="rounded-md border border-border bg-surface-subtle p-3 font-mono">
              <div>主机：{pendingHostKeyTrust.host}:{pendingHostKeyTrust.port}</div>
              <div>算法：{pendingHostKeyTrust.algorithm}</div>
              <div className="break-all">指纹：{pendingHostKeyTrust.fingerprint}</div>
            </div>
            <label className="flex cursor-pointer items-start gap-2 text-xs text-foreground">
              <input
                type="checkbox"
                className="mt-1"
                checked={hostKeyTrustChecked}
                onChange={(event) => setHostKeyTrustChecked(event.target.checked)}
              />
              <span>我已独立核验该 SSH 主机指纹与目标服务器一致，允许写入应用共享 known_hosts。</span>
            </label>
          </div>
        ) : null}
      </WorkspaceDialog>
    </div>
  );
}
