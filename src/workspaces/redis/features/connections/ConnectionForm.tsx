import Select from "../../components/Select";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import Toast from "../../components/Toast";
import { useConfirmDialog } from "../../components/useConfirmDialog";
import { useFeedbackState } from "../../components/useFeedbackState";
import { useTransientFeedback } from "../../components/useTransientFeedback";
import {
  ConnectionEditorBanner,
  ConnectionEditorSection,
  ConnectionEditorShell,
} from "../../../../components/connection-editor/ConnectionEditor";
import "./connectionForm.css";

import { pickLocalFile } from "../../lib/pickLocalFile";
import { useRedisWorkspaceContext } from "../../workspaceContext";
import { useSshHostKeyConfirmation } from "./useSshHostKeyConfirmation";
import {
  clearSshKnownHosts,
  closeConnectionIfCurrent,
  openConnection,
  saveConnection,
  testConnection,
} from "../../lib/tauri";
import type {
  ClusterConfig,
  ConnectionProfile,
  SaveConnectionInput,
  SentinelConfig,
  SshConfig,
  TerminalSshHostSummary,
} from "../../lib/types";
import {
  formValuesFromProfile,
  parseSeedNodes,
  savedButOpenFailedMessage,
  connectionFailureFeedback,
  type ConnectionFailureFeedback,
  type ConnectionFormValues,
} from "./connectionState";

interface ConnectionFormProps {
  initial?: ConnectionProfile;
  onSaved: (profile: ConnectionProfile) => void;
  onCancel: () => void;
  onConnect?: (profile: ConnectionProfile) => Promise<void>;
  onOpened?: (profile: ConnectionProfile) => void;
  onOpenFailed?: (profile: ConnectionProfile, error: unknown) => void;
  onTestingChange?: (testing: boolean) => void;
  onSavingChange?: (saving: boolean) => void;
}

interface FormValidation {
  input?: SaveConnectionInput;
  error?: string;
}

function buildConnectionInput(
  values: ConnectionFormValues,
  profileId: string,
  initial?: ConnectionProfile,
  terminalSsh?: { enabled: boolean; hosts: TerminalSshHostSummary[] },
): FormValidation {
  const name = values.name.trim();
  let host = values.host.trim();
  let port = Number(values.port);
  const database = values.topology === "cluster" ? 0 : Number(values.database);
  let cluster: ClusterConfig | null = null;
  if (values.topology === "cluster") {
    const nodes = parseSeedNodes(values.cluster_nodes);
    if (!nodes) return { error: "请填写 1 到 32 个有效且唯一的 Cluster 种子节点；IPv6 使用 [地址]:端口。" };
    cluster = { nodes, read_from_replicas: values.cluster_read_from_replicas };
    ({ host, port } = nodes[0]);
  }
  let ssh: SshConfig | null = null;
  const useTerminalSsh = Boolean(
    values.ssh_enabled &&
      (Boolean(values.ssh_terminal_connection_id) ||
        (terminalSsh?.enabled && (!initial?.ssh || Boolean(initial.ssh.terminal_ssh_connection_id)))),
  );
  if (values.ssh_enabled) {
    if (cluster) return { error: "Cluster 暂不支持 SSH 隧道，请关闭 SSH 后连接。" };
    if (useTerminalSsh) {
      const selectedId = values.ssh_terminal_connection_id.trim();
      if (!selectedId) {
        return { error: "请选择终端工作台已维护的 SSH 主机。" };
      }
      const selectedHost = terminalSsh?.hosts.find((item) => item.id === selectedId);
      const fallbackSsh = initial?.ssh?.terminal_ssh_connection_id === selectedId ? initial.ssh : null;
      ssh = {
        terminal_ssh_connection_id: selectedId,
        host: selectedHost?.host ?? fallbackSsh?.host ?? "",
        port: selectedHost?.port ?? fallbackSsh?.port ?? 22,
        username: selectedHost?.username ?? fallbackSsh?.username ?? "",
        auth_method: selectedHost
          ? selectedHost.authType === "password"
            ? "password"
            : "private_key"
          : (fallbackSsh?.auth_method ?? "private_key"),
        has_password: false,
        has_private_key: false,
        has_passphrase: false,
        has_identity_file: false,
        has_known_hosts_file: false,
      };
    } else {
      const sshPort = Number(values.ssh_port);
      if (!values.ssh_host.trim() || !values.ssh_username.trim() || !Number.isInteger(sshPort) || sshPort < 1 || sshPort > 65535) return { error: "请输入有效的 SSH 主机、端口和用户名。" };
      const saved = !values.clear_ssh_secrets && initial?.ssh?.auth_method === values.ssh_auth_method ? initial.ssh : null;
      if (values.ssh_auth_method === "private_key") {
        const newKey = Boolean(values.ssh_private_key.trim());
        const newIdentity = Boolean(values.ssh_identity_file.trim());
        if (newKey && newIdentity) {
          return { error: "SSH 私钥内容和私钥文件路径只能填写一项。" };
        }
        if ((newKey && saved?.has_identity_file) || (newIdentity && saved?.has_private_key)) {
          return { error: "切换私钥来源前，请勾选清除已保存的 SSH 凭据和路径。此操作也会清除私钥口令，请按需重新填写。" };
        }
      }
      const hasPassword = values.ssh_auth_method === "password" && (Boolean(values.ssh_password) || Boolean(saved?.has_password));
      const hasKey = values.ssh_auth_method === "private_key" && (Boolean(values.ssh_private_key.trim()) || Boolean(saved?.has_private_key));
      const hasIdentity = values.ssh_auth_method === "private_key" && (Boolean(values.ssh_identity_file.trim()) || Boolean(saved?.has_identity_file));
      if (values.ssh_auth_method === "password" && !hasPassword) return { error: "请输入 SSH 密码。" };
      if (values.ssh_auth_method === "private_key" && !hasKey && !hasIdentity) return { error: "请输入 SSH 私钥内容或私钥文件路径。" };
      ssh = {
        host: values.ssh_host.trim(), port: sshPort, username: values.ssh_username.trim(),
        auth_method: values.ssh_auth_method,
        has_password: hasPassword,
        has_private_key: hasKey,
        has_passphrase: values.ssh_auth_method === "private_key" && (Boolean(values.ssh_passphrase) || Boolean(saved?.has_passphrase)),
        has_identity_file: hasIdentity,
        has_known_hosts_file: Boolean(initial?.ssh?.has_known_hosts_file && !values.clear_ssh_secrets),
      };
    }
  }
  let sentinel: SentinelConfig | null = null;
  if (values.topology === "sentinel") {
    const nodes = values.sentinel_nodes.split(/[\n,]+/).map((line) => line.trim()).filter(Boolean).map((line) => {
      const match = /^(?:\[([^\]]+)\]|([^:\s]+)):(\d+)$/.exec(line);
      return match ? { host: match[1] || match[2], port: Number(match[3]) } : null;
    });
    if (!values.sentinel_master_name.trim()) return { error: "请输入 Sentinel 主节点名称。" };
    if (!nodes.length || nodes.length > 32 || nodes.some((node) => !node || node.port < 1 || node.port > 65535)) {
      return { error: "请填写 1 到 32 个有效 Sentinel 节点，每行 host:port；IPv6 使用 [地址]:端口。" };
    }
    sentinel = { master_name: values.sentinel_master_name.trim(), nodes: nodes.filter((node) => node !== null), username: values.sentinel_username.trim() || null,
      has_password: Boolean(values.sentinel_password) || Boolean(initial?.sentinel?.has_password && !values.clear_sentinel_password), tls: values.sentinel_tls };
  }

  if (!name) {
    return { error: "请输入连接名称。" };
  }
  if (!host) {
    return { error: "请输入主机。" };
  }
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    return { error: "请输入有效端口。" };
  }
  if (!Number.isInteger(database) || database < 0 || database > 15) {
    return { error: "数据库编号必须是 0 到 15。" };
  }

  const password = values.password.length > 0 ? values.password : null;
  const caCertificate = values.ca_certificate.trim() || null;
  const clientCertificate = values.client_certificate.trim() || null;
  const clientKey = values.client_key.trim() || null;
  const caName = values.ca_certificate_name.trim() || null;
  const clientCertificateName = values.client_certificate_name.trim() || null;

  if (values.clear_ca_certificate && caCertificate) {
    return { error: "请先清空 CA 证书内容，或取消清除操作。" };
  }
  if (caCertificate && !caName) {
    return { error: "请输入 CA 证书名称。" };
  }
  if (
    caCertificate &&
    (!caCertificate.includes("-----BEGIN CERTIFICATE-----") ||
      !caCertificate.includes("-----END CERTIFICATE-----"))
  ) {
    return { error: "CA 证书必须是 PEM 格式。" };
  }

  if (values.clear_client_certificate && (clientCertificate || clientKey)) {
    return { error: "请先清空客户端证书和私钥内容，或取消清除操作。" };
  }
  if (Boolean(clientCertificate) !== Boolean(clientKey)) {
    return { error: "客户端证书和私钥必须同时填写。" };
  }
  if (clientCertificate && !clientCertificateName) {
    return { error: "请输入客户端证书名称。" };
  }
  if (
    clientCertificate &&
    (!clientCertificate.includes("-----BEGIN CERTIFICATE-----") ||
      !clientCertificate.includes("-----END CERTIFICATE-----"))
  ) {
    return { error: "客户端证书必须是 PEM 格式。" };
  }
  if (
    clientKey &&
    ![
      "-----BEGIN PRIVATE KEY-----",
      "-----BEGIN RSA PRIVATE KEY-----",
      "-----BEGIN EC PRIVATE KEY-----",
    ].some((marker) => clientKey.includes(marker))
  ) {
    return { error: "客户端私钥必须是 PEM 格式。" };
  }

  return {
    input: {
      profile: {
        ...(ssh || initial?.ssh ? { ssh } : {}),
        ...(sentinel || initial?.sentinel ? { sentinel } : {}),
        ...(cluster || initial?.cluster ? { cluster } : {}),
        id: profileId,
        name,
        host,
        port,
        username: values.username.trim() || null,
        database,
        has_password: Boolean(password) || Boolean(initial?.has_password),
        tls: values.tls,
        verify_server_cert: values.verify_server_cert,
        ca_certificate_name: values.clear_ca_certificate ? null : caName,
        client_certificate_name: values.clear_client_certificate
          ? null
          : clientCertificateName,
        has_ca_certificate:
          Boolean(caCertificate) ||
          Boolean(initial?.has_ca_certificate && !values.clear_ca_certificate),
        has_client_certificate:
          Boolean(clientCertificate && clientKey) ||
          Boolean(initial?.has_client_certificate && !values.clear_client_certificate),
      },
      password,
      clear_ssh_secrets: values.clear_ssh_secrets,
      ...(ssh && !ssh.terminal_ssh_connection_id ? {
        ssh_password: ssh.auth_method === "password" ? values.ssh_password || null : null,
        ssh_private_key: ssh.auth_method === "private_key" ? values.ssh_private_key.trim() || null : null,
        ssh_passphrase: ssh.auth_method === "private_key" ? values.ssh_passphrase || null : null,
        ssh_identity_file: ssh.auth_method === "private_key" ? values.ssh_identity_file.trim() || null : null,
      } : {}),
      ...(sentinel ? { sentinel_password: values.sentinel_password || null } : {}),
      ca_certificate: caCertificate,
      client_certificate: clientCertificate,
      client_key: clientKey,
      clear_ca_certificate: values.clear_ca_certificate,
      clear_client_certificate: values.clear_client_certificate,
    },
  };
}

export function ConnectionForm({
  initial,
  onSaved,
  onCancel,
  onConnect,
  onOpened,
  onOpenFailed,
  onTestingChange,
  onSavingChange,
}: ConnectionFormProps) {
  const {
    terminalSshEnabled,
    terminalSshHosts,
    terminalSshLoading,
    terminalSshError,
    refreshTerminalSshHosts,
    onOpenTerminalSsh,
  } = useRedisWorkspaceContext();
  const [profileId] = useState(() => initial?.id ?? crypto.randomUUID());
  const [values, setValues] = useState<ConnectionFormValues>(() =>
    formValuesFromProfile(initial),
  );
  const useTerminalSshUi = Boolean(
    values.ssh_terminal_connection_id ||
      (terminalSshEnabled && (!initial?.ssh || Boolean(initial.ssh.terminal_ssh_connection_id))),
  );
  const selectedTerminalHost = useMemo(
    () => terminalSshHosts.find((item) => item.id === values.ssh_terminal_connection_id) ?? null,
    [terminalSshHosts, values.ssh_terminal_connection_id],
  );
  const savedTerminalSsh =
    values.ssh_terminal_connection_id &&
    initial?.ssh?.terminal_ssh_connection_id === values.ssh_terminal_connection_id
      ? initial.ssh
      : null;
  const [error, setError, errorToken] = useFeedbackState<string | null>(null);
  const [failure, setFailure, failureToken] = useFeedbackState<ConnectionFailureFeedback | null>(null);
  const [testStatus, setTestStatus, testStatusToken] = useTransientFeedback();
  const [hostTrustStatus, setHostTrustStatus, hostTrustStatusToken] = useTransientFeedback();
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [pickingFile, setPickingFile] = useState(false);
  const [clearHostsState, setClearHostsState] = useState<"idle" | "confirming" | "clearing">("idle");
  const operationInFlight = useRef(false);
  const { runWithSshHostKeyConfirmation, confirmationDialog } = useSshHostKeyConfirmation(profileId);
  const { confirm: confirmClearHosts, confirmationDialog: clearHostsDialog } = useConfirmDialog(
    JSON.stringify([initial?.id, values.ssh_enabled]),
  );
  // eslint-disable-next-line react-hooks/exhaustive-deps -- 作用域变化时生成新的清理令牌
  const clearScope = useMemo(() => ({}), [initial?.id, values.ssh_enabled]);
  const activeClearScope = useRef<object | null>(null);
  useLayoutEffect(() => {
    activeClearScope.current = clearScope;
    return () => { activeClearScope.current = null; };
  }, [clearScope]);

  const updateValue = (field: keyof ConnectionFormValues, value: string) => {
    setValues((current) => ({ ...current, [field]: value,
      ...(field === "topology" && value === "cluster" ? { database: "0", ssh_enabled: false } : {}),
      ...(field === "ssh_auth_method" ? { ssh_password: "", ssh_private_key: "", ssh_identity_file: "", ssh_passphrase: "" } : {}),
    }));
    setError(null);
    setFailure(null);
    setTestStatus(null);
  };

  const updateBoolean = (field: keyof ConnectionFormValues, value: boolean) => {
    setValues((current) => ({ ...current, [field]: value }));
    setError(null);
    setFailure(null);
    setTestStatus(null);
  };

  const handlePickIdentityFile = async () => {
    if (operationInFlight.current || testing || saving || pickingFile) {
      return;
    }
    operationInFlight.current = true;
    setPickingFile(true);
    try {
      const path = await pickLocalFile("选择 SSH 私钥文件");
      if (path) {
        updateValue("ssh_identity_file", path);
      }
    } catch {
      setError("选择 SSH 私钥文件失败，请重试。");
    } finally {
      operationInFlight.current = false;
      setPickingFile(false);
    }
  };

  const handleClearHosts = async () => {
    if (!initial || !values.ssh_enabled || operationInFlight.current || testing || saving || pickingFile) return;
    operationInFlight.current = true;
    setClearHostsState("confirming");
    try {
      const accepted = await confirmClearHosts(
        "将清除应用内全部已信任的 SSH 主机。所有 SSH 主机下次新建连接时，都需要重新确认主机指纹；当前已建立的连接不受影响。此操作立即生效，无需保存连接。",
        { title: "清除全部已信任的 SSH 主机", confirmLabel: "确认清除", danger: true },
      );
      if (!accepted || activeClearScope.current !== clearScope) return;
      setClearHostsState("clearing");
      setError(null);
      setFailure(null);
      setTestStatus(null);
      setHostTrustStatus(null);
      await clearSshKnownHosts();
      if (activeClearScope.current === clearScope) {
        setHostTrustStatus("已清除全部 SSH 主机信任记录，下次新建 SSH 连接时请重新核对指纹。");
      }
    } catch {
      if (activeClearScope.current === clearScope) setError("SSH 主机信任记录清除失败，请稍后重试。");
    } finally {
      operationInFlight.current = false;
      if (activeClearScope.current !== null) setClearHostsState("idle");
    }
  };

  const handleTest = async () => {
    if (operationInFlight.current || testing || saving || pickingFile) {
      return;
    }

    const validation = buildConnectionInput(values, profileId, initial, {
      enabled: terminalSshEnabled,
      hosts: terminalSshHosts,
    });
    if (!validation.input) {
      setError(validation.error ?? "连接配置无效。");
      return;
    }

    operationInFlight.current = true;
    setTesting(true);
    onTestingChange?.(true);
    setError(null);
    setFailure(null);
    setTestStatus(null);
    try {
      const input = validation.input;
      const info = await runWithSshHostKeyConfirmation(() => testConnection(input));
      if (info === null) return;
      setTestStatus(`连接成功，Redis ${info.server_version}${info.resolved_endpoint ? `，主节点 ${info.resolved_endpoint.host}:${info.resolved_endpoint.port}` : ""}`);
    } catch (caught) {
      setFailure(connectionFailureFeedback(caught, validation.input.profile, "测试连接失败，请检查配置。"));
    } finally {
      operationInFlight.current = false;
      setTesting(false);
      onTestingChange?.(false);
    }
  };

  const handleSave = async (connectAfterSave: boolean) => {
    if (operationInFlight.current || testing || saving || pickingFile) {
      return;
    }

    const validation = buildConnectionInput(values, profileId, initial, {
      enabled: terminalSshEnabled,
      hosts: terminalSshHosts,
    });
    if (!validation.input) {
      setError(validation.error ?? "连接配置无效。");
      return;
    }

    operationInFlight.current = true;
    setSaving(true);
    onSavingChange?.(true);
    setError(null);
    setFailure(null);
    setTestStatus(null);
    let saved: ConnectionProfile;
    try {
      saved = await saveConnection(validation.input);
    } catch (caught) {
      setFailure(connectionFailureFeedback(caught, validation.input.profile, "保存连接失败，请稍后重试。"));
      setSaving(false);
      operationInFlight.current = false;
      onSavingChange?.(false);
      return;
    }

    onSaved(saved);
    if (connectAfterSave) {
      try {
        if (onConnect) {
          await onConnect(saved);
        } else {
          const info = await runWithSshHostKeyConfirmation(() => openConnection(saved.id), async (result) => {
            if (result.connection_token) await closeConnectionIfCurrent(saved.id, result.connection_token);
          });
          if (info !== null) onOpened?.(saved);
        }
      } catch (caught) {
        if (onOpenFailed) {
          onOpenFailed(saved, caught);
        } else {
          setFailure(connectionFailureFeedback(caught, saved, "打开连接失败，请稍后重试。", savedButOpenFailedMessage));
        }
      }
    }

    operationInFlight.current = false;
    setSaving(false);
    onSavingChange?.(false);
  };

  const busy = testing || saving || pickingFile || clearHostsState !== "idle";
  const showTlsFields = Boolean(
    values.tls ||
      (values.topology === "sentinel" && values.sentinel_tls) ||
      initial?.has_ca_certificate ||
      initial?.has_client_certificate,
  );
  const hasFeedback = Boolean(error || failure || testStatus || hostTrustStatus);

  return (
    <>
      {confirmationDialog}
      {clearHostsDialog}
      <ConnectionEditorShell
        emblem="RD"
        emblemTone="redis"
        mode={initial ? "edit" : "create"}
        title={initial ? "编辑连接" : "新增连接"}
        titleId="connection-form-title"
        ariaLabelledBy="connection-form-title"
        subtitle="配置 Redis 连接拓扑、鉴权凭据、SSH 隧道与 TLS 证书。"
        onBack={onCancel}
        backDisabled={busy}
        className="connection-form-panel"
        onSubmit={(event) => {
          event.preventDefault();
          void handleSave(false);
        }}
        feedback={
          hasFeedback ? (
            <>
              {error ? <Toast kind="error" message={error} resetKey={errorToken} onClose={() => setError(null)} /> : null}
              {failure ? <Toast kind="error" message={failure.message} details={failure.details} durationMs={null} resetKey={failureToken} onClose={() => setFailure(null)} /> : null}
              {testStatus ? <Toast kind="success" message={testStatus} resetKey={testStatusToken} onClose={() => setTestStatus(null)} /> : null}
              {hostTrustStatus ? <Toast kind="success" message={hostTrustStatus} resetKey={hostTrustStatusToken} onClose={() => setHostTrustStatus(null)} /> : null}
            </>
          ) : null
        }
        footerLeft={
          <button
            type="button"
            className="cs-conn-btn"
            onClick={() => void handleTest()}
            disabled={busy}
          >
            {testing ? "测试中…" : "测试连接"}
          </button>
        }
        footerRight={
          <>
            <button
              type="button"
              className="cs-conn-btn"
              onClick={onCancel}
              disabled={busy}
            >
              取消
            </button>
            <button
              type="submit"
              className="cs-conn-btn"
              disabled={busy}
            >
              {saving ? "保存中…" : "保存"}
            </button>
            <button
              type="button"
              className="cs-conn-btn is-primary"
              onClick={() => void handleSave(true)}
              disabled={busy}
            >
              {saving ? "保存中…" : "保存并连接"}
            </button>
          </>
        }
      >
        <ConnectionEditorSection
          title="基本信息"
          description="设置连接名称、部署拓扑、节点地址与访问凭据。"
        >
          <div className="cs-conn-grid">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label is-required">连接名称</span>
              <input
                className="cs-conn-input"
                autoCapitalize="off"
                autoCorrect="off"
                autoComplete="off"
                value={values.name}
                onChange={(event) => updateValue("name", event.target.value)}
                placeholder="例如：本地 Redis"
                disabled={busy}
                required
              />
            </label>

            <label className="cs-conn-field">
              <span className="cs-conn-field-label">连接拓扑</span>
              <Select value={values.topology} onChange={(event) => updateValue("topology", event.target.value)} disabled={busy}>
                <option value="standalone">Standalone</option>
                <option value="sentinel">Sentinel</option>
                <option value="cluster">Cluster</option>
              </Select>
            </label>
          </div>

          {values.topology === "standalone" ? (
            <div className="cs-conn-grid is-host-port-db">
              <label className="cs-conn-field">
                <span className="cs-conn-field-label is-required">主机</span>
                <input
                  className="cs-conn-input is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  autoComplete="off"
                  value={values.host}
                  onChange={(event) => updateValue("host", event.target.value)}
                  placeholder="127.0.0.1"
                  disabled={busy}
                  required
                />
              </label>

              <label className="cs-conn-field">
                <span className="cs-conn-field-label is-required">端口</span>
                <input
                  className="cs-conn-input is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  type="number"
                  inputMode="numeric"
                  min={1}
                  max={65535}
                  value={values.port}
                  onChange={(event) => updateValue("port", event.target.value)}
                  disabled={busy}
                  required
                />
              </label>

              <label className="cs-conn-field">
                <span className="cs-conn-field-label">数据库</span>
                <input
                  className="cs-conn-input is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  type="number"
                  inputMode="numeric"
                  min={0}
                  max={15}
                  value={values.database}
                  onChange={(event) => updateValue("database", event.target.value)}
                  disabled={busy}
                  required
                />
              </label>
            </div>
          ) : (
            <div className="cs-conn-grid">
              <label className="cs-conn-field">
                <span className="cs-conn-field-label">数据库</span>
                <input
                  className="cs-conn-input is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  type="number"
                  inputMode="numeric"
                  min={0}
                  max={15}
                  value={values.topology === "cluster" ? "0" : values.database}
                  onChange={(event) => updateValue("database", event.target.value)}
                  disabled={busy || values.topology === "cluster"}
                  required
                />
              </label>
            </div>
          )}

          <div className="cs-conn-grid">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">用户名</span>
              <input
                className="cs-conn-input is-mono"
                autoCapitalize="off"
                autoCorrect="off"
                autoComplete="username"
                value={values.username}
                onChange={(event) => updateValue("username", event.target.value)}
                placeholder="可选"
                disabled={busy}
              />
            </label>

            <label className="cs-conn-field">
              <span className="cs-conn-field-label">密码</span>
              <input
                className="cs-conn-input"
                autoCapitalize="off"
                autoCorrect="off"
                type="password"
                autoComplete={initial ? "new-password" : "current-password"}
                value={values.password}
                onChange={(event) => updateValue("password", event.target.value)}
                placeholder={initial?.has_password ? "留空以保留现有密码" : "可选"}
                disabled={busy}
              />
            </label>
          </div>
        </ConnectionEditorSection>

        {values.topology === "cluster" ? (
          <ConnectionEditorSection
            title="Cluster"
            description="数据库固定为 DB 0。种子用于发现完整拓扑，每行一个节点。"
            ariaLabel="Cluster 配置"
          >
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">Cluster 种子节点</span>
              <textarea
                className="cs-conn-textarea is-mono"
                autoCapitalize="off"
                autoCorrect="off"
                value={values.cluster_nodes}
                onChange={(event) => updateValue("cluster_nodes", event.target.value)}
                disabled={busy}
                rows={4}
              />
            </label>
            <label className="cs-conn-check">
              <input
                autoCapitalize="off"
                autoCorrect="off"
                type="checkbox"
                checked={values.cluster_read_from_replicas}
                onChange={(event) => updateBoolean("cluster_read_from_replicas", event.target.checked)}
                disabled={busy}
              />
              <span>允许从副本读取</span>
            </label>
          </ConnectionEditorSection>
        ) : null}

        {values.topology === "sentinel" ? (
          <ConnectionEditorSection
            title="Sentinel"
            description="重新连接时发现当前主节点；主从切换后请重新连接，正在运行的会话不会自动迁移。"
            ariaLabel="Sentinel 配置"
          >
            <div className="cs-conn-grid">
              <label className="cs-conn-field cs-conn-span-full">
                <span className="cs-conn-field-label">Sentinel 主节点名称</span>
                <input
                  className="cs-conn-input is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  value={values.sentinel_master_name}
                  onChange={(event) => updateValue("sentinel_master_name", event.target.value)}
                  disabled={busy}
                  placeholder="mymaster"
                />
              </label>
              <label className="cs-conn-field cs-conn-span-full">
                <span className="cs-conn-field-label">Sentinel 种子节点</span>
                <textarea
                  className="cs-conn-textarea is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  value={values.sentinel_nodes}
                  onChange={(event) => updateValue("sentinel_nodes", event.target.value)}
                  disabled={busy}
                  rows={3}
                />
              </label>
              <label className="cs-conn-field">
                <span className="cs-conn-field-label">Sentinel 用户名</span>
                <input
                  className="cs-conn-input is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  autoComplete="username"
                  value={values.sentinel_username}
                  onChange={(event) => updateValue("sentinel_username", event.target.value)}
                  disabled={busy}
                  placeholder="可选，与 Redis 用户名独立"
                />
              </label>
              <label className="cs-conn-field">
                <span className="cs-conn-field-label">Sentinel 密码</span>
                <input
                  className="cs-conn-input"
                  autoCapitalize="off"
                  autoCorrect="off"
                  type="password"
                  autoComplete="new-password"
                  value={values.sentinel_password}
                  onChange={(event) => updateValue("sentinel_password", event.target.value)}
                  disabled={busy}
                  placeholder={initial?.sentinel?.has_password ? "留空保留已保存密码" : "可选"}
                />
              </label>
            </div>
            {initial?.sentinel?.has_password ? (
              <label className="cs-conn-check">
                <input
                  autoCapitalize="off"
                  autoCorrect="off"
                  type="checkbox"
                  checked={values.clear_sentinel_password}
                  onChange={(event) => updateBoolean("clear_sentinel_password", event.target.checked)}
                  disabled={busy}
                />
                <span>清除已保存的 Sentinel 密码</span>
              </label>
            ) : null}
            <label className="cs-conn-check">
              <input
                autoCapitalize="off"
                autoCorrect="off"
                type="checkbox"
                checked={values.sentinel_tls}
                onChange={(event) => updateBoolean("sentinel_tls", event.target.checked)}
                disabled={busy}
              />
              <span>Sentinel 启用 TLS</span>
            </label>
            <p className="cs-conn-hint">
              上方用户名和密码用于 Redis 主节点。Sentinel TLS 与主节点 TLS 独立启用，共用下方证书和校验设置。
            </p>
          </ConnectionEditorSection>
        ) : null}

        <ConnectionEditorSection
          title="SSH 隧道"
          description="通过跳板机或终端工作台已保存的 SSH 主机访问内网 Redis。"
          ariaLabel="SSH 配置"
          showBody={values.ssh_enabled || values.topology === "cluster"}
          action={
            <label className="cs-conn-check">
              <input
                autoCapitalize="off"
                autoCorrect="off"
                type="checkbox"
                checked={values.ssh_enabled}
                onChange={(event) => updateBoolean("ssh_enabled", event.target.checked)}
                disabled={busy || values.topology === "cluster"}
              />
              <span>启用 SSH 隧道</span>
            </label>
          }
        >
          {values.topology === "cluster" ? (
            <p className="cs-conn-hint">
              Cluster 暂不支持 SSH 隧道；请使用可直达各节点的网络。
            </p>
          ) : null}

          {values.ssh_enabled && useTerminalSshUi ? (
            <>
              <p className="cs-conn-hint">
                复用终端工作台已维护的 SSH 主机建立隧道，凭据与主机密钥信任库自动同步，支持 Standalone / Sentinel 与 TLS 组合。
              </p>
              <div className="cs-conn-field">
                <span id="redis-terminal-ssh-label" className="cs-conn-field-label">
                  终端 SSH 主机
                </span>
                <div className="cs-conn-path-row">
                  <Select
                    aria-labelledby="redis-terminal-ssh-label"
                    aria-label="终端 SSH 主机"
                    value={values.ssh_terminal_connection_id}
                    onChange={(event) => updateValue("ssh_terminal_connection_id", event.target.value)}
                    disabled={busy || terminalSshLoading}
                  >
                    <option value="">
                      {terminalSshLoading
                        ? "正在加载终端 SSH 主机…"
                        : terminalSshHosts.length > 0
                          ? "请选择终端 SSH 主机"
                          : terminalSshError
                            ? "无法读取终端 SSH 主机"
                            : "暂无可用终端 SSH 主机"}
                    </option>
                    {/* 列表读取失败时，仍显示连接里保存的主机。 */}
                    {terminalSshError && savedTerminalSsh && !selectedTerminalHost ? (
                      <option value={values.ssh_terminal_connection_id}>
                        {`${savedTerminalSsh.username}@${savedTerminalSsh.host}:${savedTerminalSsh.port}`}
                      </option>
                    ) : null}
                    {terminalSshHosts.map((host) => (
                      <option key={host.id} value={host.id}>
                        {`${host.name} (${host.username}@${host.host}:${host.port})`}
                      </option>
                    ))}
                  </Select>
                  <button
                    type="button"
                    className="cs-conn-btn"
                    onClick={() => void refreshTerminalSshHosts()}
                    disabled={busy || terminalSshLoading}
                  >
                    {terminalSshLoading ? "刷新中…" : "刷新主机列表"}
                  </button>
                  {onOpenTerminalSsh ? (
                    <button
                      type="button"
                      className="cs-conn-btn is-ghost"
                      onClick={() => onOpenTerminalSsh()}
                      disabled={busy}
                    >
                      前往终端管理
                    </button>
                  ) : null}
                </div>
              </div>
              {terminalSshError ? (
                <ConnectionEditorBanner
                  tone="warn"
                  scrollable={false}
                  message={`${terminalSshError}${values.ssh_terminal_connection_id ? "当前绑定的 SSH 主机会保留。" : ""}`}
                />
              ) : null}
              {selectedTerminalHost ? (
                <p className="cs-conn-hint">
                  {`已绑定主机：${selectedTerminalHost.name} · ${selectedTerminalHost.username}@${selectedTerminalHost.host}:${selectedTerminalHost.port}（${selectedTerminalHost.authType === "password" ? "密码认证" : selectedTerminalHost.authType === "key_password" ? "私钥 + 口令" : "私钥认证"}）`}
                </p>
              ) : terminalSshError ? null : values.ssh_terminal_connection_id ? (
                <ConnectionEditorBanner
                  tone="warn"
                  scrollable={false}
                  message="当前绑定的终端 SSH 主机未在列表中找到（可能已在终端工作台删除），请重新选择或刷新列表。"
                />
              ) : terminalSshHosts.length === 0 && !terminalSshLoading ? (
                <p className="cs-conn-hint">
                  终端工作台尚未配置 SSH 主机，请先点击「前往终端管理」创建主机后再刷新选择。
                </p>
              ) : null}
              {initial ? (
                <div className="cs-conn-toggle-card">
                  <div className="cs-conn-toggle-meta">
                    <div>
                      <span className="cs-conn-toggle-title">SSH 主机信任缓存</span>
                      <span className="cs-conn-toggle-desc">
                        可清除 Redis 侧已缓存的 SSH 主机信任记录（已建立的连接不受影响）。
                      </span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="cs-conn-btn is-sm is-danger"
                    onClick={() => void handleClearHosts()}
                    disabled={busy}
                  >
                    {clearHostsState === "clearing" ? "清除中…" : "清除全部已信任的 SSH 主机"}
                  </button>
                </div>
              ) : null}
            </>
          ) : null}

          {values.ssh_enabled && !useTerminalSshUi ? (
            <>
              <p className="cs-conn-hint">
                支持 Standalone / Sentinel 与 TLS 组合。首次连接时会提示核对 SSH 主机指纹，确认后保存到主机信任库；无需配置系统 known_hosts。切换认证方式会清除其他方式的凭据。
              </p>
              <div className="cs-conn-grid is-host-port">
                <label className="cs-conn-field">
                  <span className="cs-conn-field-label">SSH 主机</span>
                  <input
                    className="cs-conn-input is-mono"
                    autoCapitalize="off"
                    autoCorrect="off"
                    value={values.ssh_host}
                    onChange={(event) => updateValue("ssh_host", event.target.value)}
                    disabled={busy}
                  />
                </label>
                <label className="cs-conn-field">
                  <span className="cs-conn-field-label">SSH 端口</span>
                  <input
                    className="cs-conn-input is-mono"
                    autoCapitalize="off"
                    autoCorrect="off"
                    type="number"
                    min={1}
                    max={65535}
                    value={values.ssh_port}
                    onChange={(event) => updateValue("ssh_port", event.target.value)}
                    disabled={busy}
                  />
                </label>
              </div>
              <div className="cs-conn-grid">
                <label className="cs-conn-field">
                  <span className="cs-conn-field-label">SSH 用户名</span>
                  <input
                    className="cs-conn-input is-mono"
                    autoCapitalize="off"
                    autoCorrect="off"
                    autoComplete="username"
                    value={values.ssh_username}
                    onChange={(event) => updateValue("ssh_username", event.target.value)}
                    disabled={busy}
                  />
                </label>
                <label className="cs-conn-field">
                  <span className="cs-conn-field-label">SSH 认证方式</span>
                  <Select value={values.ssh_auth_method} onChange={(event) => updateValue("ssh_auth_method", event.target.value)} disabled={busy}>
                    <option value="agent">Agent</option>
                    <option value="password">Password</option>
                    <option value="private_key">Private Key</option>
                  </Select>
                </label>
                {values.ssh_auth_method === "password" ? (
                  <label className="cs-conn-field cs-conn-span-full">
                    <span className="cs-conn-field-label">SSH 密码</span>
                    <input
                      className="cs-conn-input"
                      autoCapitalize="off"
                      autoCorrect="off"
                      type="password"
                      autoComplete="new-password"
                      value={values.ssh_password}
                      onChange={(event) => updateValue("ssh_password", event.target.value)}
                      disabled={busy}
                      placeholder="已保存时留空保留"
                    />
                  </label>
                ) : null}
                {values.ssh_auth_method === "private_key" ? (
                  <>
                    <div className="cs-conn-field cs-conn-span-full">
                      <span id="ssh-identity-file-label" className="cs-conn-field-label">
                        SSH 私钥文件路径
                      </span>
                      <div className="cs-conn-path-row">
                        <input
                          className="cs-conn-input is-mono"
                          autoCapitalize="off"
                          autoCorrect="off"
                          aria-labelledby="ssh-identity-file-label"
                          value={values.ssh_identity_file}
                          onChange={(event) => updateValue("ssh_identity_file", event.target.value)}
                          placeholder="绝对路径，与私钥内容二选一"
                          disabled={busy}
                        />
                        <button
                          type="button"
                          className="cs-conn-btn"
                          onClick={() => void handlePickIdentityFile()}
                          disabled={busy}
                          aria-label="选择 SSH 私钥文件"
                        >
                          {pickingFile ? "选择中…" : "选择文件"}
                        </button>
                      </div>
                    </div>
                    <label className="cs-conn-field cs-conn-span-full">
                      <span className="cs-conn-field-label">SSH 私钥内容</span>
                      <textarea
                        className="cs-conn-textarea is-mono"
                        autoCapitalize="off"
                        autoCorrect="off"
                        value={values.ssh_private_key}
                        onChange={(event) => updateValue("ssh_private_key", event.target.value)}
                        disabled={busy}
                        rows={3}
                        autoComplete="off"
                      />
                    </label>
                    <label className="cs-conn-field cs-conn-span-full">
                      <span className="cs-conn-field-label">SSH 私钥口令</span>
                      <input
                        className="cs-conn-input"
                        autoCapitalize="off"
                        autoCorrect="off"
                        type="password"
                        autoComplete="new-password"
                        value={values.ssh_passphrase}
                        onChange={(event) => updateValue("ssh_passphrase", event.target.value)}
                        disabled={busy}
                      />
                    </label>
                  </>
                ) : null}
              </div>
              {initial?.ssh ? (
                <>
                  <p className="cs-conn-hint">
                    {values.clear_ssh_secrets
                      ? "已选择清除旧材料，可填写替换材料。私钥口令也会清除，请按需重新填写。"
                      : "已保存材料仅显示状态，留空保留当前认证方式的材料。切换私钥内容与文件路径来源前，请先勾选清除。"}
                  </p>
                  {!values.clear_ssh_secrets ? (
                    <p className="cs-conn-hint">
                      {initial.ssh.auth_method === values.ssh_auth_method &&
                        [
                          initial.ssh.has_password && "密码已保存",
                          initial.ssh.has_private_key && "私钥已保存",
                          initial.ssh.has_identity_file && "私钥路径已保存",
                          initial.ssh.has_passphrase && "私钥口令已保存",
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                    </p>
                  ) : null}
                  <label className="cs-conn-check">
                    <input
                      autoCapitalize="off"
                      autoCorrect="off"
                      type="checkbox"
                      checked={values.clear_ssh_secrets}
                      onChange={(event) => updateBoolean("clear_ssh_secrets", event.target.checked)}
                      disabled={busy}
                    />
                    <span>清除已保存的 SSH 凭据和路径</span>
                  </label>
                </>
              ) : null}
              {initial ? (
                <div className="cs-conn-toggle-card">
                  <div className="cs-conn-toggle-meta">
                    <div>
                      <span className="cs-conn-toggle-title">SSH 主机信任缓存</span>
                      <span className="cs-conn-toggle-desc">
                        可清除 Redix 内全部 SSH 主机的信任记录。所有 SSH 主机下次新建连接时都需要重新确认指纹，当前已建立的连接不受影响。清除立即生效，无需保存连接。
                      </span>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="cs-conn-btn is-sm is-danger"
                    onClick={() => void handleClearHosts()}
                    disabled={busy}
                  >
                    {clearHostsState === "clearing" ? "清除中…" : "清除全部已信任的 SSH 主机"}
                  </button>
                </div>
              ) : null}
            </>
          ) : null}
        </ConnectionEditorSection>

        <ConnectionEditorSection
          title="TLS / 证书"
          description="配置加密传输、自定义 CA 与双向 TLS 客户端证书。"
          ariaLabel="TLS / 证书"
          showBody={showTlsFields}
          action={
            <label className="cs-conn-check">
              <input
                autoCapitalize="off"
                autoCorrect="off"
                type="checkbox"
                aria-label="启用 TLS"
                checked={values.tls}
                onChange={(event) => updateBoolean("tls", event.target.checked)}
                disabled={busy}
              />
              <span>启用 TLS（rediss）</span>
            </label>
          }
        >
          <label className="cs-conn-check">
            <input
              autoCapitalize="off"
              autoCorrect="off"
              type="checkbox"
              aria-label="验证服务端证书"
              checked={values.verify_server_cert}
              onChange={(event) =>
                updateBoolean("verify_server_cert", event.target.checked)
              }
              disabled={busy}
            />
            <span>验证服务端证书</span>
          </label>
          {!values.verify_server_cert ? (
            <ConnectionEditorBanner
              tone="warn"
              scrollable={false}
              message="已关闭证书校验，仅建议用于明确受控的开发环境。"
            />
          ) : null}

          <div className="cs-conn-grid">
            <div className="connection-certificate-block">
              <label className="cs-conn-field">
                <span className="cs-conn-field-label">CA 名称</span>
                <input
                  className="cs-conn-input"
                  autoCapitalize="off"
                  autoCorrect="off"
                  autoComplete="off"
                  aria-label="CA 名称"
                  value={values.ca_certificate_name}
                  onChange={(event) =>
                    updateValue("ca_certificate_name", event.target.value)
                  }
                  placeholder="例如：Redis Root CA"
                  disabled={busy}
                />
              </label>

              <label className="cs-conn-field">
                <span className="cs-conn-field-label">CA 证书</span>
                <textarea
                  className="cs-conn-textarea is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  aria-label="CA 证书"
                  value={values.ca_certificate}
                  onChange={(event) =>
                    updateValue("ca_certificate", event.target.value)
                  }
                  placeholder={
                    initial?.has_ca_certificate
                      ? "留空以保留现有 CA；正文不会回填"
                      : "粘贴 -----BEGIN CERTIFICATE----- PEM"
                  }
                  rows={3}
                  disabled={busy}
                />
              </label>

              {initial?.has_ca_certificate ? (
                <label className="cs-conn-check">
                  <input
                    autoCapitalize="off"
                    autoCorrect="off"
                    type="checkbox"
                    aria-label="清除已有 CA 证书"
                    checked={values.clear_ca_certificate}
                    onChange={(event) =>
                      updateBoolean("clear_ca_certificate", event.target.checked)
                    }
                    disabled={busy}
                  />
                  <span>清除已有 CA 证书</span>
                </label>
              ) : null}
            </div>

            <div className="connection-certificate-block">
              <label className="cs-conn-field">
                <span className="cs-conn-field-label">客户端证书名称</span>
                <input
                  className="cs-conn-input"
                  autoCapitalize="off"
                  autoCorrect="off"
                  autoComplete="off"
                  aria-label="客户端证书名称"
                  value={values.client_certificate_name}
                  onChange={(event) =>
                    updateValue("client_certificate_name", event.target.value)
                  }
                  placeholder="启用 mTLS 时填写"
                  disabled={busy}
                />
              </label>

              <label className="cs-conn-field">
                <span className="cs-conn-field-label">客户端证书</span>
                <textarea
                  className="cs-conn-textarea is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  aria-label="客户端证书"
                  value={values.client_certificate}
                  onChange={(event) =>
                    updateValue("client_certificate", event.target.value)
                  }
                  placeholder={
                    initial?.has_client_certificate
                      ? "留空以保留现有证书；正文不会回填"
                      : "粘贴客户端证书 PEM"
                  }
                  rows={3}
                  disabled={busy}
                />
              </label>

              <label className="cs-conn-field">
                <span className="cs-conn-field-label">客户端私钥</span>
                <textarea
                  className="cs-conn-textarea is-mono"
                  autoCapitalize="off"
                  autoCorrect="off"
                  aria-label="客户端私钥"
                  value={values.client_key}
                  onChange={(event) => updateValue("client_key", event.target.value)}
                  placeholder={
                    initial?.has_client_certificate
                      ? "留空以保留现有私钥；正文不会回填"
                      : "粘贴 PKCS#8 / RSA / EC 私钥 PEM"
                  }
                  rows={3}
                  disabled={busy}
                />
              </label>

              {initial?.has_client_certificate ? (
                <label className="cs-conn-check">
                  <input
                    autoCapitalize="off"
                    autoCorrect="off"
                    type="checkbox"
                    aria-label="清除已有客户端证书"
                    checked={values.clear_client_certificate}
                    onChange={(event) =>
                      updateBoolean("clear_client_certificate", event.target.checked)
                    }
                    disabled={busy}
                  />
                  <span>清除已有客户端证书和私钥</span>
                </label>
              ) : null}
            </div>
          </div>

          <p className="cs-conn-hint">
            证书正文仅提交到本机安全存储，不会出现在连接配置 JSON 或导出文件中。
          </p>
        </ConnectionEditorSection>
      </ConnectionEditorShell>
    </>
  );
}

export default ConnectionForm;
