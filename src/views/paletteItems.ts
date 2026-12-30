import type { PaletteItem } from "../types";
import type { ConnectionConfig } from "../workspaces/db/types";
import type { ConnectionProfile as EsConnection, SshProfile } from "../workspaces/es/types/connections";
import type { ConnectionProfile as RedisProfile } from "../workspaces/redis/lib/types";

const DB_TYPE_LABEL: Record<string, string> = {
  mysql: "MySQL",
  postgres: "PostgreSQL",
  sqlite: "SQLite",
  sqlserver: "SQL Server",
  clickhouse: "ClickHouse",
};

function esHostAndPort(baseUrl: string): { host: string; port: string } {
  try {
    const parsed = new URL(baseUrl);
    const port = parsed.port || (parsed.protocol === "https:" ? "443" : "80");
    return { host: parsed.hostname || baseUrl, port };
  } catch {
    return { host: baseUrl, port: "9200" };
  }
}

export function dbPaletteItems(connections: ConnectionConfig[]): PaletteItem[] {
  return connections.flatMap((conn) => {
    if (!conn.id) return [];
    const typeLabel = DB_TYPE_LABEL[conn.database_type ?? "mysql"] ?? "MySQL";
    const addr = conn.database_type === "sqlite" ? conn.sqlite_path || "SQLite" : `${conn.host}:${conn.port}`;
    const via = conn.ssh ? `经 ${conn.ssh.host || "SSH"} 隧道` : "本地直连";
    return [{
      group: "数据库连接",
      name: conn.name,
      hint: `${typeLabel} · ${via} · ${addr}`,
      workspace: "db" as const,
      connectionId: conn.id,
    }];
  });
}

export function redisPaletteItems(connections: RedisProfile[]): PaletteItem[] {
  return connections.map((conn) => {
    const addr = conn.cluster
      ? `Cluster (${conn.cluster.nodes.length} 节点)`
      : conn.sentinel
        ? `Sentinel (${conn.sentinel.master_name})`
        : `${conn.host}:${conn.port}`;
    const via = conn.ssh ? `经 ${conn.ssh.host || "SSH"} 隧道` : "本地直连";
    return {
      group: "Redis 连接",
      name: conn.name,
      hint: `Redis · ${via} · ${addr}`,
      workspace: "redis",
      connectionId: conn.id,
    };
  });
}

export function esPaletteItems(
  connections: EsConnection[],
  sshProfiles: Pick<SshProfile, "id" | "name">[],
): PaletteItem[] {
  const sshNames = new Map(sshProfiles.map((profile) => [profile.id, profile.name]));
  return connections.map((conn) => {
    const { host, port } = esHostAndPort(conn.baseUrl);
    // 终端主机列表读取失败时解析不到名称，但连接仍须经隧道访问，不能标成直连。
    const via = conn.sshProfileId ? `经 ${sshNames.get(conn.sshProfileId) ?? "SSH"} 隧道` : "本地直连";
    return {
      group: "Elasticsearch 连接",
      name: conn.name,
      hint: `Elasticsearch · ${via} · ${host}:${port}`,
      workspace: "es",
      connectionId: conn.id,
    };
  });
}
