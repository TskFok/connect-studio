import type { ConnectionConfig, DatabaseType } from "../types";

export const DEFAULT_DATABASE_TYPE: DatabaseType = "mysql";

const DISABLED_SSL_MODES = new Set(["", "disabled", "none", "off"]);

export function normalizeSslMode(sslMode?: string): string {
  const normalized = sslMode?.trim().toLowerCase() ?? "";
  return DISABLED_SSL_MODES.has(normalized) ? "disabled" : normalized;
}

export function hasEnabledSsl(sslMode?: string): boolean {
  return normalizeSslMode(sslMode) !== "disabled";
}

export function normalizeDatabaseType(
  value: DatabaseType | string | null | undefined
): DatabaseType {
  if (value === "postgres") return "postgres";
  if (value === "sqlite") return "sqlite";
  if (value === "sqlserver") return "sqlserver";
  if (value === "clickhouse") return "clickhouse";
  return DEFAULT_DATABASE_TYPE;
}

export function normalizeConnectionConfig<T extends ConnectionConfig>(
  config: T
): T & { database_type: DatabaseType } {
  return {
    ...config,
    database_type: normalizeDatabaseType(config.database_type),
  };
}

export function defaultPortForDatabaseType(type: DatabaseType): number {
  if (type === "postgres") return 5432;
  if (type === "sqlite") return 0;
  if (type === "sqlserver") return 1433;
  if (type === "clickhouse") return 8123;
  return 3306;
}

/** 空值、空串、false 与未填写等价（后端把未填写的可选项返回为 null），键序也不影响比较。 */
function canonicalSetting(value: unknown): unknown {
  if (value === null || value === "" || value === false) return undefined;
  if (Array.isArray(value)) return value.length > 0 ? value : undefined;
  if (typeof value !== "object") return value;
  return Object.entries(value as object)
    .map(([key, item]) => [key, canonicalSetting(item)] as const)
    .filter(([, item]) => item !== undefined)
    .sort(([a], [b]) => (a < b ? -1 : 1));
}

/**
 * 决定后端连接行为的全部设置。只排除后端连接不使用的字段，
 * 新增的配置项默认视为需要重连。
 */
export function connectionSettingsKey(config: ConnectionConfig): string {
  const settings: Partial<ConnectionConfig> = {
    ...normalizeConnectionConfig(config),
    ssl_mode: normalizeSslMode(config.ssl_mode),
  };
  delete settings.id;
  delete settings.name;
  delete settings.group_id;
  delete settings.skip_dangerous_sql_confirm;
  return JSON.stringify(canonicalSetting(settings));
}

/** 两个配置建立的后端连接是否等价；不等价时必须重连才能生效。 */
export function sameConnectionSettings(
  a: ConnectionConfig,
  b: ConnectionConfig
): boolean {
  return connectionSettingsKey(a) === connectionSettingsKey(b);
}

/**
 * 两个配置是否指向同一份数据：表的「库名.表名」相同就是同一张表。
 * 只看配置本身，同一服务器的不同写法（如 localhost 与 127.0.0.1）视为不同。
 */
export function sameConnectionTarget(
  a: ConnectionConfig,
  b: ConnectionConfig
): boolean {
  const target = (config: ConnectionConfig) => {
    const type = normalizeDatabaseType(config.database_type);
    if (type === "sqlite") return JSON.stringify([type, config.sqlite_path]);
    // 这两种引擎的「库名」是 schema，实际的库由连接决定；未指定时由登录用户决定。
    const connectedDatabase =
      type === "postgres" || type === "sqlserver"
        ? [config.database || null, config.database ? null : config.username]
        : null;
    const ssh = config.ssh && [
      config.ssh.host,
      config.ssh.port,
      config.ssh.terminal_ssh_connection_id || null,
    ];
    return JSON.stringify([
      type,
      config.host,
      config.port,
      ssh || null,
      connectedDatabase,
    ]);
  };
  return target(a) === target(b);
}
