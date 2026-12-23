import { CirclePlus, Database, ExternalLink, Loader2, Pencil, RefreshCw, ShieldAlert, Terminal, Trash2, Zap } from "lucide-react";
import type { ConnectionEditorMode } from "../../lib/connection-form";
import type { ConnectionFormValues, SshProfile } from "../../types/connections";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";
import {
  ConnectionEditorBanner,
  ConnectionEditorSection,
  ConnectionEditorSegmented,
  ConnectionEditorShell,
} from "../../../../components/connection-editor/ConnectionEditor";

export type ConnectionEditorPanelProps = {
  mode: ConnectionEditorMode;
  values: ConnectionFormValues;
  sshProfiles: SshProfile[];
  selectedSshProfile: SshProfile | null;
  saving: boolean;
  incomplete: boolean;
  testingSshProfileId: string | null;
  onCreate: () => void;
  onCancel: () => void;
  onSave: () => void;
  onChange: (next: ConnectionFormValues) => void;
  onCreateSsh: () => void;
  onEditSsh: (profile: SshProfile) => void;
  onTestSsh: (profile: SshProfile) => void;
  onDeleteSsh: (profile: SshProfile) => void;
  onRefreshTerminalSsh?: () => void;
  onOpenTerminalSsh?: () => void;
  refreshingTerminalSsh?: boolean;
  terminalSshError?: string | null;
};

export function ConnectionEditorPanel({
  mode,
  values,
  sshProfiles,
  selectedSshProfile,
  saving,
  incomplete,
  testingSshProfileId,
  onCreate,
  onCancel,
  onSave,
  onChange,
  onCreateSsh,
  onEditSsh,
  onTestSsh,
  onDeleteSsh,
  onRefreshTerminalSsh,
  onOpenTerminalSsh,
  refreshingTerminalSsh = false,
  terminalSshError = null,
}: ConnectionEditorPanelProps) {
  if (mode === "idle") {
    return (
      <Card className="flex h-full min-h-0 flex-col items-center justify-center rounded-md border-border bg-card p-8 text-center shadow-sm">
        <span className="mb-5 flex h-12 w-12 items-center justify-center rounded-md border border-primary/20 bg-secondary text-primary">
          <Database className="h-6 w-6" aria-hidden="true" />
        </span>
        <h2 className="section-title text-foreground">选择连接以开始工作</h2>
        <p className="section-subtitle mt-2 max-w-sm text-muted-foreground">选择左侧连接进入 Console，或新建一条连接。</p>
        <Button size="compact" className="mt-5 px-4" onClick={onCreate}>
          <CirclePlus />
          新建连接
        </Button>
      </Card>
    );
  }

  const testingSelectedSsh = Boolean(selectedSshProfile && testingSshProfileId === selectedSshProfile.id);

  return (
    <ConnectionEditorShell
      emblem="ES"
      emblemTone="es"
      mode={mode}
      title={mode === "edit" ? "编辑连接" : "新增连接"}
      titleId="es-connection-editor-title"
      subtitle="配置 Elasticsearch 地址、认证和可选 SSH 通道。"
      onBack={onCancel}
      backDisabled={saving}
      footerRight={
        <>
          <button
            type="button"
            className="cs-conn-btn"
            onClick={onCancel}
            disabled={saving}
          >
            取消
          </button>
          <button
            type="button"
            className="cs-conn-btn is-primary"
            onClick={onSave}
            disabled={saving || incomplete}
          >
            {saving ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : null}
            <span>验证并保存连接</span>
          </button>
        </>
      }
    >
      <ConnectionEditorSection
        title="基本信息"
        description="设置连接标识与 Elasticsearch HTTP 接口地址。"
      >
        <div className="cs-conn-grid">
          <label className="cs-conn-field cs-conn-span-full">
            <span className="cs-conn-field-label is-required">连接名称</span>
            <input
              className="cs-conn-input"
              placeholder="例如 生产 ES / 预发日志集群"
              value={values.name}
              onChange={(event) => onChange({ ...values, name: event.target.value })}
            />
          </label>

          <label className="cs-conn-field cs-conn-span-full">
            <span className="cs-conn-field-label is-required">Elasticsearch 地址</span>
            <input
              className="cs-conn-input is-mono"
              placeholder={selectedSshProfile ? "http://10.0.0.12:9200" : "https://your-es-host:9200"}
              value={values.baseUrl}
              onChange={(event) => onChange({ ...values, baseUrl: event.target.value })}
            />
            <p className="cs-conn-hint">
              {selectedSshProfile
                ? "已选择 SSH 通道时，这里仍然填写 Elasticsearch 的内网 HTTP 地址，例如 `http://10.0.0.12:9200`。"
                : "例如 `https://es.example.com:9200`。如果填写的是 Kibana 页面地址，登录校验会返回 404 或网页内容。"}
            </p>
          </label>
        </div>
      </ConnectionEditorSection>

      <ConnectionEditorSection
        title="认证方式"
        description="选择集群凭据类型并填写认证信息。"
      >
        <ConnectionEditorSegmented
          ariaLabel="认证方式"
          value={values.authType}
          onChange={(authType) => onChange({ ...values, authType })}
          options={[
            { value: "basic", label: "Basic" },
            { value: "apiKey", label: "API Key" },
            { value: "bearer", label: "Bearer" },
          ]}
        />

        {values.authType === "basic" ? (
          <div className="cs-conn-grid">
            <label className="cs-conn-field">
              <span className="cs-conn-field-label">Elasticsearch 用户名</span>
              <input
                className="cs-conn-input is-mono"
                placeholder="elastic"
                value={values.username}
                onChange={(event) => onChange({ ...values, username: event.target.value })}
              />
            </label>

            <label className="cs-conn-field">
              <span className="cs-conn-field-label">Elasticsearch 密码</span>
              <input
                className="cs-conn-input"
                type="password"
                placeholder="请输入密码"
                value={values.password}
                onChange={(event) => onChange({ ...values, password: event.target.value })}
              />
            </label>
          </div>
        ) : values.authType === "apiKey" ? (
          <label className="cs-conn-field">
            <span className="cs-conn-field-label">API Key</span>
            <input
              className="cs-conn-input"
              type="password"
              placeholder="请输入 Elasticsearch API Key"
              value={values.apiKey}
              onChange={(event) => onChange({ ...values, apiKey: event.target.value })}
            />
          </label>
        ) : (
          <label className="cs-conn-field">
            <span className="cs-conn-field-label">Bearer Token</span>
            <input
              className="cs-conn-input"
              type="password"
              placeholder="请输入 Bearer Token"
              value={values.bearerToken}
              onChange={(event) => onChange({ ...values, bearerToken: event.target.value })}
            />
          </label>
        )}
      </ConnectionEditorSection>

      <ConnectionEditorSection
        title="环境与写入保护"
        description="生产环境会对危险操作启用更严格确认；只读连接会阻断写入请求。"
        action={
          <div className="flex items-center gap-2">
            <span className="text-xs text-muted-foreground">只读</span>
            <Switch
              checked={values.readonly}
              onChange={(event) => onChange({ ...values, readonly: event.target.checked })}
            />
          </div>
        }
      >
        <ConnectionEditorSegmented
          ariaLabel="环境级别"
          value={values.environment}
          onChange={(environment) => onChange({ ...values, environment })}
          options={[
            { value: "dev", label: "开发" },
            { value: "test", label: "测试" },
            { value: "staging", label: "预发" },
            { value: "prod", label: "生产" },
          ]}
        />
      </ConnectionEditorSection>

      <ConnectionEditorSection
        title="访问方式"
        description={
          onOpenTerminalSsh
            ? "直连时不经过 SSH。若 Elasticsearch 只能从服务器内网访问，请直接复用「终端」工作台已配置的 SSH 主机，凭证变更后自动同步。"
            : "直连时不经过 SSH。若 Elasticsearch 只能从服务器内网访问，请先选择一条已保存 SSH 通道。"
        }
        action={
          <>
            <button
              type="button"
              className={`cs-conn-btn is-sm${!values.sshProfileId ? " is-primary" : ""}`}
              onClick={() => onChange({ ...values, sshProfileId: "" })}
            >
              直连
            </button>
            {onOpenTerminalSsh ? (
              <>
                {onRefreshTerminalSsh ? (
                  <button
                    type="button"
                    className="cs-conn-btn is-sm"
                    disabled={refreshingTerminalSsh}
                    onClick={onRefreshTerminalSsh}
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${refreshingTerminalSsh ? "animate-spin" : ""}`} />
                    <span>刷新终端主机</span>
                  </button>
                ) : null}
                <button
                  type="button"
                  className="cs-conn-btn is-sm"
                  onClick={onOpenTerminalSsh}
                >
                  <Terminal className="h-3.5 w-3.5" />
                  <span>管理终端 SSH 主机</span>
                </button>
              </>
            ) : (
              <button
                type="button"
                className="cs-conn-btn is-sm"
                onClick={onCreateSsh}
              >
                <CirclePlus className="h-3.5 w-3.5" />
                <span>新建 SSH 通道</span>
              </button>
            )}
          </>
        }
      >
        {terminalSshError ? (
          <ConnectionEditorBanner
            tone="warn"
            scrollable={false}
            message={`${terminalSshError}${values.sshProfileId && !selectedSshProfile ? "当前绑定的 SSH 主机会保留。" : ""}`}
          />
        ) : null}
        {sshProfiles.length === 0 ? terminalSshError ? null : (
          <div className="cs-conn-option-empty">
            {onOpenTerminalSsh
              ? "终端工作台还没有配置 SSH 主机。需要访问内网时，请点击“管理终端 SSH 主机”添加主机后再点击“刷新终端主机”。"
              : "还没有可用 SSH 通道。需要访问内网时，先点击“新建 SSH 通道”。"}
          </div>
        ) : (
          <div className="cs-conn-option-list">
            {sshProfiles.map((profile) => {
              const isSelected = values.sshProfileId === profile.id;
              const isTerminalHost = profile.source === "terminal";
              const authLabel =
                profile.terminalAuthType === "key_password"
                  ? " 私钥+口令认证"
                  : profile.tunnel.authMethod === "password"
                    ? " 密码认证"
                    : " 私钥认证";
              return (
                <button
                  key={profile.id}
                  type="button"
                  className={`cs-conn-option-card${isSelected ? " is-on" : ""}`}
                  onClick={() => onChange({ ...values, sshProfileId: profile.id })}
                >
                  <div className="cs-conn-option-card-main">
                    <div className="cs-conn-option-card-title-row">
                      <p className="cs-conn-option-card-title">{profile.name}</p>
                      {isTerminalHost ? (
                        <span className="cs-conn-tag is-acc">终端主机</span>
                      ) : null}
                    </div>
                    <p className="cs-conn-option-card-sub">
                      {profile.tunnel.username}@{profile.tunnel.host}:{profile.tunnel.port} ·{authLabel}
                    </p>
                  </div>
                  {isSelected ? (
                    <span className="cs-conn-tag is-acc">已选中</span>
                  ) : null}
                </button>
              );
            })}
          </div>
        )}

        {selectedSshProfile ? (
          <div className="cs-conn-inline-actions">
            <button
              type="button"
              className="cs-conn-btn is-sm"
              aria-label="测试 SSH 通道"
              disabled={testingSelectedSsh}
              onClick={() => onTestSsh(selectedSshProfile)}
            >
              {testingSelectedSsh ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Zap className="h-3.5 w-3.5" />
              )}
              <span>{testingSelectedSsh ? "测试中" : "测试"}</span>
            </button>
            {selectedSshProfile.source === "terminal" ? (
              onOpenTerminalSsh ? (
                <button
                  type="button"
                  className="cs-conn-btn is-sm"
                  onClick={onOpenTerminalSsh}
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  <span>在终端中编辑主机</span>
                </button>
              ) : null
            ) : (
              <button
                type="button"
                className="cs-conn-btn is-sm"
                onClick={() => onEditSsh(selectedSshProfile)}
              >
                <Pencil className="h-3.5 w-3.5" />
                <span>编辑当前 SSH 通道</span>
              </button>
            )}
            <button
              type="button"
              className="cs-conn-btn is-sm is-ghost"
              onClick={() => onChange({ ...values, sshProfileId: "" })}
            >
              清除选择
            </button>
            {selectedSshProfile.source !== "terminal" ? (
              <button
                type="button"
                className="cs-conn-btn is-sm is-ghost is-danger"
                onClick={() => onDeleteSsh(selectedSshProfile)}
              >
                <Trash2 className="h-3.5 w-3.5" />
                <span>删除</span>
              </button>
            ) : null}
          </div>
        ) : null}
      </ConnectionEditorSection>

      <ConnectionEditorSection
        title={
          <>
            <ShieldAlert className="h-3.5 w-3.5" />
            <span>TLS 校验策略</span>
          </>
        }
        description="默认校验最安全。跳过校验仅建议用于内网或测试环境；生产连接应使用默认校验、CA 证书或证书指纹。"
      >
        <ConnectionEditorSegmented
          ariaLabel="TLS 校验策略"
          value={values.tlsMode}
          onChange={(tlsMode) =>
            onChange({
              ...values,
              tlsMode,
              insecureTls: tlsMode === "insecure",
            })
          }
          options={[
            { value: "default", label: "默认" },
            { value: "insecure", label: "跳过校验" },
            { value: "caCertificate", label: "CA 证书" },
            { value: "certificateFingerprint", label: "证书指纹" },
          ]}
        />
        {values.tlsMode === "caCertificate" ? (
          <label className="cs-conn-field">
            <span className="cs-conn-field-label">CA 证书路径</span>
            <input
              className="cs-conn-input is-mono"
              placeholder="/path/to/ca.crt"
              value={values.tlsCaPath}
              onChange={(event) => onChange({ ...values, tlsCaPath: event.target.value })}
            />
          </label>
        ) : null}
        {values.tlsMode === "certificateFingerprint" ? (
          <label className="cs-conn-field">
            <span className="cs-conn-field-label">证书 SHA256 指纹</span>
            <input
              className="cs-conn-input is-mono"
              placeholder="SHA256:..."
              value={values.tlsFingerprint}
              onChange={(event) => onChange({ ...values, tlsFingerprint: event.target.value })}
            />
          </label>
        ) : null}
      </ConnectionEditorSection>
    </ConnectionEditorShell>
  );
}
