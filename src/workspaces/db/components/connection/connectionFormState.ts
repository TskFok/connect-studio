import type {
  ConnectionConfig,
  ConnectionInput,
  DatabaseType,
} from "../../types";
import {
  defaultPortForDatabaseType,
  hasEnabledSsl,
  normalizeDatabaseType,
  normalizeSslMode,
} from "../../utils/connectionConfig";
import type { FormErrors } from "../../utils/formState";
import { secretDraft, secretInput, type SecretDraft } from "../../../../components/connection-editor/secretDraft";

export interface SslFormValues {
  sslMode: string;
  sslCaPath: string;
  sslPkcs12Path: string;
  sslPkcs12Password: SecretDraft;
  sslTlsHostname: string;
}

export interface SshTunnelFormValues {
  /** 为空表示手动填写 SSH 信息。 */
  terminalSshConnectionId: string;
  sshHost: string;
  sshPort: string;
  sshUsername: string;
  sshPassword: SecretDraft;
  sshKeyPath: string;
}

export interface ConnectionFormValues
  extends SslFormValues,
    SshTunnelFormValues {
  databaseType: DatabaseType;
  name: string;
  host: string;
  port: string;
  username: string;
  password: SecretDraft;
  database: string;
  sqlitePath: string;
  useSsl: boolean;
  useSsh: boolean;
  clientCharset: string;
  sessionInitLines: string;
  readOnly: boolean;
  skipDangerousSql: boolean;
}

export type ConnectionFormErrors = FormErrors<ConnectionFormValues>;

/** 解析端口输入，不是 1–65535 的整数时返回 null。 */
export function parsePort(value: string): number | null {
  const text = value.trim();
  if (!/^\d+$/.test(text)) return null;
  const port = Number(text);
  return port >= 1 && port <= 65535 ? port : null;
}

export function connectionFormValues(
  config: ConnectionConfig | null
): ConnectionFormValues {
  const databaseType = normalizeDatabaseType(config?.database_type);
  const ssh = config?.ssh;
  const useSsl = hasEnabledSsl(config?.ssl_mode);
  return {
    databaseType,
    name: config?.name ?? "",
    host: config?.host ?? "",
    port: String(config?.port ?? defaultPortForDatabaseType(databaseType)),
    username: config?.username ?? "",
    password: secretDraft(config?.password),
    database: config?.database ?? "",
    sqlitePath: config?.sqlite_path ?? "",
    useSsl,
    sslMode: useSsl ? normalizeSslMode(config?.ssl_mode) : "required",
    sslCaPath: config?.ssl_ca_path ?? "",
    sslPkcs12Path: config?.ssl_pkcs12_path ?? "",
    sslPkcs12Password: secretDraft(config?.ssl_pkcs12_password),
    sslTlsHostname: config?.ssl_tls_hostname ?? "",
    useSsh: Boolean(ssh),
    terminalSshConnectionId: ssh?.terminal_ssh_connection_id ?? "",
    sshHost: ssh?.host ?? "",
    sshPort: String(ssh?.port ?? 22),
    sshUsername: ssh?.username ?? "",
    sshPassword: secretDraft(ssh?.password),
    sshKeyPath: ssh?.private_key_path ?? "",
    clientCharset: config?.client_charset ?? "",
    sessionInitLines: config?.session_init_commands?.join("\n") ?? "",
    readOnly: config?.read_only === true,
    skipDangerousSql: config?.skip_dangerous_sql_confirm === true,
  };
}

function requiresCaPath(sslMode: string): boolean {
  return sslMode === "verify_ca" || sslMode === "verify_identity";
}

function portError(value: string, emptyMessage: string): string | undefined {
  if (!value.trim()) return emptyMessage;
  return parsePort(value) === null ? "端口须为 1–65535 的整数" : undefined;
}

/** 只校验当前会提交的字段；没有错误时返回空对象。 */
export function validateConnectionForm(
  values: ConnectionFormValues
): ConnectionFormErrors {
  const errors: ConnectionFormErrors = {};
  const check = (
    field: keyof ConnectionFormValues,
    message: string | false | undefined
  ) => {
    if (message) errors[field] = message;
  };

  check("name", !values.name.trim() && "请输入连接名称");
  if (values.databaseType === "sqlite") {
    check("sqlitePath", !values.sqlitePath.trim() && "请选择 SQLite 数据库文件");
    return errors;
  }

  check("host", !values.host.trim() && "请输入主机地址");
  check("port", portError(values.port, "请输入端口"));
  check("username", !values.username.trim() && "请输入用户名");
  if (values.useSsl) {
    check(
      "sslCaPath",
      requiresCaPath(values.sslMode) &&
        !values.sslCaPath.trim() &&
        "VERIFY_CA / VERIFY_IDENTITY 模式下请填写 CA 证书路径"
    );
  }
  if (values.useSsh) {
    check("sshHost", !values.sshHost.trim() && "请输入 SSH 服务器地址");
    check("sshPort", portError(values.sshPort, "请输入 SSH 端口"));
    check("sshUsername", !values.sshUsername.trim() && "请输入 SSH 用户名");
  }
  return errors;
}

/** 由已通过校验的表单值生成提交内容，沿用原连接的 id 与分组；不再使用的凭据一律清空。 */
export function buildConnectionConfig(
  values: ConnectionFormValues,
  editing: ConnectionConfig | null
): ConnectionInput {
  const groupId = editing?.group_id;
  const identity = {
    id: editing?.id,
    ...(groupId != null ? { group_id: groupId } : {}),
    name: values.name,
  };

  if (values.databaseType === "sqlite") {
    return {
      ...identity,
      database_type: "sqlite",
      host: "",
      port: 0,
      username: "",
      password: { action: "clear" },
      ssl_pkcs12_password: { action: "clear" },
      sqlite_path: values.sqlitePath.trim(),
      read_only: values.readOnly,
      skip_dangerous_sql_confirm: values.skipDangerousSql,
    };
  }

  const config: ConnectionInput = {
    ...identity,
    database_type: values.databaseType,
    host: values.host,
    port: Number(values.port),
    username: values.username,
    password: secretInput(values.password),
    ssl_pkcs12_password: { action: "clear" },
    database: values.database || undefined,
  };

  if (values.useSsh) {
    const terminalId = values.terminalSshConnectionId.trim();
    config.ssh = {
      host: values.sshHost,
      port: Number(values.sshPort),
      username: values.sshUsername,
      // 复用终端主机时凭据由终端工作台保管，不在这里重复保存。
      ...(terminalId
        ? {
            password: { action: "clear" },
            terminal_ssh_connection_id: terminalId,
          }
        : {
            password: secretInput(values.sshPassword),
            private_key_path: values.sshKeyPath || undefined,
          }),
    };
  }

  if (values.useSsl) {
    config.ssl_mode = values.sslMode;
    const caPath = values.sslCaPath.trim();
    if (requiresCaPath(values.sslMode) && caPath) config.ssl_ca_path = caPath;
    const pkcs12Path = values.sslPkcs12Path.trim();
    if (pkcs12Path) {
      config.ssl_pkcs12_path = pkcs12Path;
      config.ssl_pkcs12_password = secretInput(values.sslPkcs12Password);
    }
    const tlsHostname = values.sslTlsHostname.trim();
    if (tlsHostname) config.ssl_tls_hostname = tlsHostname;
  }

  // 字符集与会话 SQL 只对 MySQL 提供输入项。
  if (values.databaseType === "mysql") {
    const clientCharset = values.clientCharset.trim();
    if (clientCharset) config.client_charset = clientCharset;
    const commands = values.sessionInitLines
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean);
    if (commands.length) config.session_init_commands = commands;
  }

  if (values.readOnly) config.read_only = true;
  if (values.skipDangerousSql) config.skip_dangerous_sql_confirm = true;
  return config;
}
