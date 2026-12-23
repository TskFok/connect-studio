import type { PaletteItem } from "../types";
import type { ConnectionConfig as DbConnectionConfig } from "../workspaces/db/types";
import type {
  ConnectionProfile,
  SshProfile,
} from "../workspaces/es/types/connections";
import type { ConnectionProfile as RedisConnectionProfile } from "../workspaces/redis/lib/types";
import { $$, $req } from "../utils/dom";

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function parseEsHostAndPort(baseUrl: string): { host: string; port: string } {
  try {
    const parsed = new URL(baseUrl);
    const port = parsed.port || (parsed.protocol === "https:" ? "443" : "80");
    return { host: parsed.hostname || baseUrl, port };
  } catch {
    return { host: baseUrl, port: "9200" };
  }
}

const DB_TYPE_LABEL: Record<string, string> = {
  mysql: "MySQL",
  postgres: "PostgreSQL",
  sqlite: "SQLite",
  sqlserver: "SQL Server",
  clickhouse: "ClickHouse",
};

/* ---------- 跨工作台快捷命令面板（⌘K） ---------- */

export type PaletteScope = "db" | "redis" | "es" | "all";

export interface CommandPaletteController {
  open: (scope?: PaletteScope) => void;
  close: () => void;
  syncDbConnections: (connections: DbConnectionConfig[]) => void;
  syncRedisConnections: (connections: RedisConnectionProfile[]) => void;
  syncEsConnections: (
    connections: ConnectionProfile[],
    sshProfiles: SshProfile[],
  ) => void;
}

export function initCommandPalette(opts: {
  onSelectDb: (connectionId?: string) => void;
  onSelectRedis: (connectionId?: string) => void;
  onSelectEs: (connectionId?: string) => void;
}): CommandPaletteController {
  const palMask = $req("#palMask");
  const palInput = $req<HTMLInputElement>("#palInput");
  const palList = $req("#palList");
  const palFootScope = $req("#palFootScope");

  let currentScope: PaletteScope = "all";
  let dbPaletteItems: PaletteItem[] = [];
  let redisPaletteItems: PaletteItem[] = [];
  let esPaletteItems: PaletteItem[] = [];

  function scopedItems(): PaletteItem[] {
    if (currentScope === "db") {
      return dbPaletteItems;
    }
    if (currentScope === "redis") {
      return redisPaletteItems;
    }
    if (currentScope === "es") {
      return esPaletteItems;
    }
    return [...dbPaletteItems, ...redisPaletteItems, ...esPaletteItems];
  }

  function renderPal(kw: string): void {
    const k = kw.trim().toLowerCase();
    const allItems = scopedItems();
    const list = allItems.filter(
      (i) =>
        !k ||
        i.n.toLowerCase().includes(k) ||
        i.h.toLowerCase().includes(k),
    );
    if (!list.length) {
      palList.innerHTML = '<div class="pal-empty">没有匹配项</div>';
      return;
    }
    let html = "";
    let last = "";
    list.forEach((i) => {
      if (i.g !== last) {
        html += `<div class="pal-sec">${escapeHtml(i.g)}</div>`;
        last = i.g;
      }
      const dbAttr = i.dbConnectionId
        ? ` data-db-id="${escapeHtml(i.dbConnectionId)}"`
        : "";
      const esAttr = i.esConnectionId
        ? ` data-es-id="${escapeHtml(i.esConnectionId)}"`
        : "";
      const redisAttr = i.redisConnectionId
        ? ` data-redis-id="${escapeHtml(i.redisConnectionId)}"`
        : "";
      html += `<div class="pal-item" data-p="${i.p}" data-n="${escapeHtml(i.n)}" data-t="${i.t}"${dbAttr}${esAttr}${redisAttr}>${escapeHtml(i.n)}<span class="hint">${escapeHtml(i.h)}</span></div>`;
    });
    palList.innerHTML = html;
    $$<HTMLElement>("#palList .pal-item").forEach((el) => {
      el.addEventListener("click", () => {
        const dbId = el.dataset.dbId;
        const esId = el.dataset.esId;
        const redisId = el.dataset.redisId;
        palMask.classList.remove("is-on");
        if (dbId) {
          opts.onSelectDb(dbId);
          return;
        }
        if (esId) {
          opts.onSelectEs(esId);
          return;
        }
        if (redisId) {
          opts.onSelectRedis(redisId);
          return;
        }
        if (el.dataset.p === "db") {
          opts.onSelectDb();
        } else if (el.dataset.p === "redis") {
          opts.onSelectRedis();
        } else {
          opts.onSelectEs();
        }
      });
    });
  }

  function open(scope: PaletteScope = "all"): void {
    currentScope = scope;
    if (scope === "db") {
      palInput.placeholder = "搜索数据库连接";
      palFootScope.textContent = "仅搜索数据库工作台";
    } else if (scope === "redis") {
      palInput.placeholder = "搜索 Redis 连接";
      palFootScope.textContent = "仅搜索 Redis 工作台";
    } else if (scope === "es") {
      palInput.placeholder = "搜索 Elasticsearch 连接";
      palFootScope.textContent = "仅搜索 Elasticsearch 工作台";
    } else {
      palInput.placeholder = "搜索数据库、Redis、Elasticsearch 连接";
      palFootScope.textContent = "搜索数据库、Redis 与 Elasticsearch";
    }
    palMask.classList.add("is-on");
    renderPal("");
    palInput.value = "";
    setTimeout(() => palInput.focus(), 30);
  }

  function close(): void {
    palMask.classList.remove("is-on");
  }

  function syncDbConnections(dbConnections: DbConnectionConfig[]): void {
    dbPaletteItems = dbConnections
      .filter((conn) => Boolean(conn.id))
      .map((conn) => {
        const typeLabel =
          DB_TYPE_LABEL[conn.database_type ?? "mysql"] ?? "MySQL";
        const addr =
          conn.database_type === "sqlite"
            ? conn.sqlite_path || "SQLite"
            : `${conn.host}:${conn.port}`;
        const via = conn.ssh
          ? `经 ${conn.ssh.host || "SSH"} 隧道`
          : "本地直连";
        return {
          g: "数据库连接",
          n: conn.name,
          h: `${typeLabel} · ${via} · ${addr}`,
          p: "db",
          t: conn.ssh ? 1 : 0,
          dbConnectionId: conn.id,
        };
      });
    if (
      palMask.classList.contains("is-on") &&
      (currentScope === "all" || currentScope === "db")
    ) {
      renderPal(palInput.value);
    }
  }

  function syncEsConnections(
    esConnections: ConnectionProfile[],
    sshProfiles: SshProfile[],
  ): void {
    const sshMap = new Map(
      sshProfiles.map((profile) => [profile.id, profile]),
    );
    esPaletteItems = esConnections.map((conn) => {
      const { host, port } = parseEsHostAndPort(conn.baseUrl);
      const sshProfile = conn.sshProfileId
        ? sshMap.get(conn.sshProfileId) ?? null
        : null;
      return {
        g: "Elasticsearch 连接",
        n: conn.name,
        // 终端主机列表读取失败时解析不到名称，但连接仍须经隧道访问，不能标成直连。
        h: `Elasticsearch · ${conn.sshProfileId ? `经 ${sshProfile?.name ?? "SSH"} 隧道` : "本地直连"} · ${host}:${port}`,
        p: "es",
        t: conn.sshProfileId ? 1 : 0,
        esConnectionId: conn.id,
      };
    });
    if (
      palMask.classList.contains("is-on") &&
      (currentScope === "all" || currentScope === "es")
    ) {
      renderPal(palInput.value);
    }
  }

  function syncRedisConnections(
    redisConnections: RedisConnectionProfile[],
  ): void {
    redisPaletteItems = redisConnections.map((conn) => {
      const addr = conn.cluster
        ? `Cluster (${conn.cluster.nodes.length} 节点)`
        : conn.sentinel
          ? `Sentinel (${conn.sentinel.master_name})`
          : `${conn.host}:${conn.port}`;
      const via = conn.ssh ? `经 ${conn.ssh.host || "SSH"} 隧道` : "本地直连";
      return {
        g: "Redis 连接",
        n: conn.name,
        h: `Redis · ${via} · ${addr}`,
        p: "redis",
        t: conn.ssh ? 1 : 0,
        redisConnectionId: conn.id,
      };
    });
    if (
      palMask.classList.contains("is-on") &&
      (currentScope === "all" || currentScope === "redis")
    ) {
      renderPal(palInput.value);
    }
  }

  palInput.addEventListener("input", () => renderPal(palInput.value));
  palMask.addEventListener("click", (e: MouseEvent) => {
    if ((e.target as HTMLElement | null)?.id === "palMask") close();
  });

  return {
    open,
    close,
    syncDbConnections,
    syncRedisConnections,
    syncEsConnections,
  };
}
