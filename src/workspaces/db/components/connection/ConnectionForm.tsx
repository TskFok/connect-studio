import { useState } from "react";
import { Input } from "@/components/ui/input";
import { PasswordInput } from "@/components/ui/password-input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import { SslTlsSection } from "./SslTlsSection";
import { SshTunnelFields } from "./SshTunnelFields";
import { bindTextField } from "../../utils/formState";
import {
  buildConnectionConfig,
  connectionFormValues,
  validateConnectionForm,
  type ConnectionFormErrors,
  type ConnectionFormValues,
} from "./connectionFormState";
import { Plug, Save, Zap } from "lucide-react";
import { useConnectionStore } from "../../stores/connectionStore";
import type { ConnectionConfig, DatabaseType } from "../../types";
import {
  defaultPortForDatabaseType,
  sameConnectionSettings,
} from "../../utils/connectionConfig";
import { toast } from "../../utils/toast";
import {
  ConnectionEditorBanner,
  ConnectionEditorField,
  ConnectionEditorSection,
  ConnectionEditorShell,
  SpinnerIcon,
} from "../../../../components/connection-editor/ConnectionEditor";

const DATABASE_TYPES: Record<
  DatabaseType,
  {
    label: string;
    usernamePlaceholder: string;
    databaseLabel: string;
    databasePlaceholder: string;
  }
> = {
  mysql: {
    label: "MySQL",
    usernamePlaceholder: "root",
    databaseLabel: "默认数据库",
    databasePlaceholder: "可选，连接后自动选择的数据库",
  },
  postgres: {
    label: "PostgreSQL",
    usernamePlaceholder: "postgres",
    databaseLabel: "数据库",
    databasePlaceholder: "PostgreSQL 物理 database，例如 postgres",
  },
  sqlite: {
    label: "SQLite",
    usernamePlaceholder: "",
    databaseLabel: "",
    databasePlaceholder: "",
  },
  sqlserver: {
    label: "SQL Server",
    usernamePlaceholder: "sa",
    databaseLabel: "数据库",
    databasePlaceholder: "SQL Server 物理 database，例如 master",
  },
  clickhouse: {
    label: "ClickHouse",
    usernamePlaceholder: "default",
    databaseLabel: "数据库",
    databasePlaceholder: "ClickHouse database，例如 default",
  },
};

export function ConnectionForm() {
  const {
    editingConnection,
    loading,
    hideConnectionForm,
    saveConnection,
    connect,
    testConnection,
  } = useConnectionStore();

  const [source, setSource] = useState(editingConnection);
  const [values, setValues] = useState(() =>
    connectionFormValues(editingConnection)
  );
  // 上次提交未通过的字段。只提示这些字段，避免一打开表单就满屏报错。
  const [flaggedFields, setFlaggedFields] = useState<
    Array<keyof ConnectionFormValues>
  >([]);
  const [testResult, setTestResult] = useState<{
    success: boolean;
    message: string;
  } | null>(null);
  const [testing, setTesting] = useState(false);

  // 表单打开时切换到另一个连接（或新建），重新载入表单。
  if (source !== editingConnection) {
    setSource(editingConnection);
    setValues(connectionFormValues(editingConnection));
    setFlaggedFields([]);
    setTestResult(null);
  }

  const isEditing = !!editingConnection;
  const databaseType = values.databaseType;
  const isSqlite = databaseType === "sqlite";
  const typeMeta = DATABASE_TYPES[databaseType];

  const invalidFields = validateConnectionForm(values);
  const errors: ConnectionFormErrors = {};
  for (const field of flaggedFields) errors[field] = invalidFields[field];

  const update = (patch: Partial<ConnectionFormValues>) =>
    setValues((current) => ({ ...current, ...patch }));

  const handleDatabaseTypeChange = (next: DatabaseType) => {
    update({
      databaseType: next,
      ...(next === "sqlite" ? { useSsl: false, useSsh: false } : {}),
      ...(isEditing ? {} : { port: String(defaultPortForDatabaseType(next)) }),
    });
  };

  /** 校验通过时返回连接配置，否则标出有问题的字段。 */
  const submitForm = (): ConnectionConfig | null => {
    const invalid = Object.keys(invalidFields) as Array<
      keyof ConnectionFormValues
    >;
    setFlaggedFields(invalid);
    return invalid.length > 0
      ? null
      : buildConnectionConfig(values, editingConnection);
  };

  const handleTest = async () => {
    const config = submitForm();
    if (!config) return;
    setTesting(true);
    setTestResult(null);
    const result = await testConnection(config);
    setTestResult(result);
    setTesting(false);
  };

  const handleSave = async () => {
    const config = submitForm();
    if (!config || !(await saveConnection(config))) return;
    const awaitingReconnect = Object.values(
      useConnectionStore.getState().activeConnections
    ).some(
      (conn) =>
        conn.config.id === config.id &&
        !sameConnectionSettings(conn.config, config)
    );
    if (config.id && awaitingReconnect) {
      toast.info("已保存。当前连接仍使用原设置，重新连接后生效");
    }
  };

  const handleSaveAndConnect = async () => {
    const config = submitForm();
    if (!config) return;
    // 先确定 ID：建立的连接要能对应到这份已保存的配置，之后编辑时才会重连它。
    config.id ??= crypto.randomUUID();
    if (await saveConnection(config)) await connect(config);
  };

  const safetyFields = (
    <>
      <ConnectionEditorField label="只读连接">
        {(control) => (
          <label className="cs-conn-check">
            <input
              {...control}
              type="checkbox"
              checked={values.readOnly}
              onChange={(event) => update({ readOnly: event.target.checked })}
            />
            禁止写操作（表结构编辑、导入、SQL 编辑器的 DML/DDL 等；仅允许查询与
            USE）
          </label>
        )}
      </ConnectionEditorField>
      <ConnectionEditorField
        label="高危 SQL"
        hint="未勾选时，在 SQL 编辑器执行含 TRUNCATE、DROP DATABASE / SCHEMA 的语句前会二次确认。生产环境不建议跳过。"
      >
        {(control) => (
          <label className="cs-conn-check">
            <input
              {...control}
              type="checkbox"
              checked={values.skipDangerousSql}
              onChange={(event) =>
                update({ skipDangerousSql: event.target.checked })
              }
            />
            跳过 TRUNCATE / DROP DATABASE 等二次确认
          </label>
        )}
      </ConnectionEditorField>
    </>
  );

  return (
    <ConnectionEditorShell
      emblem="DB"
      emblemTone="db"
      mode={isEditing ? "edit" : "create"}
      title={isEditing ? "编辑连接" : "新建连接"}
      titleId="db-connection-editor-title"
      subtitle="配置数据库连接参数、SSL/TLS 加密与 SSH 隧道。"
      onBack={hideConnectionForm}
      backDisabled={loading}
      bodyClassName="connection-form-scroll"
      footerClassName="connection-form-actions"
      feedback={
        testResult ? (
          <ConnectionEditorBanner
            tone={testResult.success ? "ok" : "danger"}
            message={testResult.message}
            onClose={() => setTestResult(null)}
          />
        ) : null
      }
      footerLeft={
        <button
          type="button"
          className="cs-conn-btn"
          onClick={() => void handleTest()}
          disabled={testing || loading}
        >
          {testing ? <SpinnerIcon /> : <Plug size="1em" aria-hidden />}
          <span>{testing ? "测试中…" : "测试连接"}</span>
        </button>
      }
      footerRight={
        <>
          <button
            type="button"
            className="cs-conn-btn"
            onClick={hideConnectionForm}
            disabled={loading}
          >
            取消
          </button>
          <button
            type="button"
            className="cs-conn-btn"
            onClick={() => void handleSave()}
            disabled={loading}
          >
            <Save size="1em" aria-hidden />
            <span>保存</span>
          </button>
          <button
            type="button"
            className="cs-conn-btn is-primary"
            onClick={() => void handleSaveAndConnect()}
            disabled={loading}
          >
            {loading ? <SpinnerIcon /> : <Zap size="1em" aria-hidden />}
            <span>保存并连接</span>
          </button>
        </>
      }
    >
      <ConnectionEditorSection
        title="基本信息"
        description="选择数据库引擎并填写服务器地址、凭据或本地数据库文件路径。"
      >
        <div className="cs-conn-grid">
          <ConnectionEditorField label="数据库类型" required>
            {(control) => (
              <Select
                value={databaseType}
                onValueChange={(value) =>
                  handleDatabaseTypeChange(value as DatabaseType)
                }
              >
                <SelectTrigger {...control}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {Object.entries(DATABASE_TYPES).map(([value, { label }]) => (
                    <SelectItem key={value} value={value}>
                      {label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </ConnectionEditorField>

          <ConnectionEditorField label="连接名称" required error={errors.name}>
            {(control) => (
              <Input
                {...control}
                {...bindTextField(values, "name", update)}
                placeholder="例如: 本地开发数据库"
              />
            )}
          </ConnectionEditorField>
        </div>

        {isSqlite ? (
          <ConnectionEditorField
            label="SQLite 文件"
            required
            error={errors.sqlitePath}
          >
            {(control) => (
              <Input
                {...control}
                {...bindTextField(values, "sqlitePath", update)}
                placeholder="/path/to/database.sqlite"
              />
            )}
          </ConnectionEditorField>
        ) : (
          <>
            <div className="cs-conn-grid is-host-port">
              <ConnectionEditorField
                label="主机地址"
                required
                error={errors.host}
              >
                {(control) => (
                  <Input
                    {...control}
                    {...bindTextField(values, "host", update)}
                    placeholder="localhost 或 IP 地址"
                  />
                )}
              </ConnectionEditorField>

              <ConnectionEditorField label="端口" required error={errors.port}>
                {(control) => (
                  <Input
                    {...control}
                    {...bindTextField(values, "port", update)}
                    type="number"
                    min={1}
                    max={65535}
                    placeholder={String(
                      defaultPortForDatabaseType(databaseType)
                    )}
                  />
                )}
              </ConnectionEditorField>
            </div>

            <div className="cs-conn-grid">
              <ConnectionEditorField
                label="用户名"
                required
                error={errors.username}
              >
                {(control) => (
                  <Input
                    {...control}
                    {...bindTextField(values, "username", update)}
                    placeholder={typeMeta.usernamePlaceholder}
                  />
                )}
              </ConnectionEditorField>

              <ConnectionEditorField label="密码">
                {(control) => (
                  <PasswordInput
                    {...control}
                    {...bindTextField(values, "password", update)}
                    placeholder="数据库密码 (可选)"
                  />
                )}
              </ConnectionEditorField>
            </div>

            <ConnectionEditorField label={typeMeta.databaseLabel}>
              {(control) => (
                <Input
                  {...control}
                  {...bindTextField(values, "database", update)}
                  placeholder={typeMeta.databasePlaceholder}
                />
              )}
            </ConnectionEditorField>
          </>
        )}
      </ConnectionEditorSection>

      {isSqlite ? (
        <ConnectionEditorSection
          title="安全与保护"
          description="控制只读访问与高危 SQL 语句确认策略。"
        >
          {safetyFields}
        </ConnectionEditorSection>
      ) : (
        <>
          <SslTlsSection
            enabled={values.useSsl}
            databaseBrand={typeMeta.label}
            disabledDescription={
              databaseType === "sqlserver"
                ? "未勾选时，SQL Server 只加密登录过程，且不校验服务器证书，仅建议在可信内网使用。"
                : undefined
            }
            values={values}
            errors={errors}
            onEnabledChange={(useSsl) => update({ useSsl })}
            onChange={update}
          />

          <ConnectionEditorSection
            collapsible
            defaultOpen={false}
            title={
              databaseType === "mysql"
                ? "高级：字符集 / 会话 SQL / 只读与安全"
                : "高级：只读与安全"
            }
          >
            {databaseType === "mysql" ? (
              <>
                <ConnectionEditorField
                  label="客户端字符集（SET NAMES）"
                  hint="留空时默认 utf8mb4；仅允许字母、数字、下划线与连字符。"
                >
                  {(control) => (
                    <Input
                      {...control}
                      {...bindTextField(values, "clientCharset", update)}
                      placeholder="例如 utf8mb4"
                    />
                  )}
                </ConnectionEditorField>
                <ConnectionEditorField label="连接后执行的会话 SQL">
                  {(control) => (
                    <Textarea
                      {...control}
                      rows={4}
                      value={values.sessionInitLines}
                      onChange={(event) =>
                        update({ sessionInitLines: event.target.value })
                      }
                      placeholder={
                        "每行一条 SQL\nSET SESSION max_execution_time = 30000"
                      }
                    />
                  )}
                </ConnectionEditorField>
              </>
            ) : null}
            {safetyFields}
          </ConnectionEditorSection>

          <ConnectionEditorSection
            title="SSH 隧道"
            description="通过跳板机或复用终端工作台已保存的 SSH 主机访问内网数据库。"
            ariaLabel="SSH 隧道配置"
            showBody={values.useSsh}
            action={
              <label className="cs-conn-check">
                <input
                  type="checkbox"
                  checked={values.useSsh}
                  aria-controls={
                    values.useSsh ? "ssh-configuration" : undefined
                  }
                  aria-expanded={values.useSsh}
                  onChange={(event) => update({ useSsh: event.target.checked })}
                />
                使用 SSH 隧道
              </label>
            }
          >
            <SshTunnelFields
              key={editingConnection?.id ?? "new"}
              values={values}
              errors={errors}
              onChange={update}
            />
          </ConnectionEditorSection>
        </>
      )}
    </ConnectionEditorShell>
  );
}
