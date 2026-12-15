import { useMemo, useState } from "react";
import { CirclePlus, Pencil, Trash2, Zap } from "lucide-react";
import {
  ConnectionActiveStrip,
  ConnectionEmptyState,
  ConnectionGroupSection,
  ConnectionHubHeader,
  useConnectionViewMode,
  type ConnectionFilterChip,
} from "../../../../components/connection-hub/ConnectionHub";
import type { ConnectionProfile, SshProfile } from "../../types/connections";

const ENV_META: Record<
  "prod" | "staging" | "dev",
  { label: string; groupTitle: string; dotColor: string; tagClass: string }
> = {
  prod: {
    label: "生产",
    groupTitle: "生产环境",
    dotColor: "var(--danger)",
    tagClass: "is-prod",
  },
  staging: {
    label: "预发",
    groupTitle: "预发环境",
    dotColor: "var(--warn)",
    tagClass: "is-stg",
  },
  dev: {
    label: "开发",
    groupTitle: "开发环境",
    dotColor: "var(--p-es)",
    tagClass: "is-dev",
  },
};

function authLabel(connection: ConnectionProfile): string {
  const authType = connection.auth?.type ?? "basic";
  if (authType === "apiKey") return "API Key";
  if (authType === "bearer") return "Bearer";
  return "Basic";
}

function normalizeEnv(env?: ConnectionProfile["environment"]): "prod" | "staging" | "dev" {
  if (env === "prod" || env === "staging" || env === "dev") return env;
  return "dev";
}

export interface EsConnectionHubProps {
  connections: ConnectionProfile[];
  currentConnectionId: string | null;
  testingConnectionId: string | null;
  getSshProfileForConnection: (connection: ConnectionProfile) => SshProfile | null;
  onCreateConnection: () => void;
  onOpenConnection: (connectionId: string) => void;
  onTestConnection: (connection: ConnectionProfile) => void;
  onEditConnection: (connection: ConnectionProfile) => void;
  onDeleteConnection: (connection: ConnectionProfile) => void;
}

export function EsConnectionHub({
  connections,
  currentConnectionId,
  testingConnectionId,
  getSshProfileForConnection,
  onCreateConnection,
  onOpenConnection,
  onTestConnection,
  onEditConnection,
  onDeleteConnection,
}: EsConnectionHubProps) {
  const [search, setSearch] = useState("");
  const [activeFilter, setActiveFilter] = useState("all");
  const [viewMode, setViewMode] = useConnectionViewMode("cs.es.connections.view");
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});

  const currentConnection = useMemo(
    () => connections.find((item) => item.id === currentConnectionId) ?? null,
    [connections, currentConnectionId],
  );

  const filterChips = useMemo<ConnectionFilterChip[]>(() => {
    const chips: ConnectionFilterChip[] = [
      { id: "all", label: "全部", count: connections.length },
    ];
    for (const env of ["prod", "staging", "dev"] as const) {
      if (connections.some((item) => normalizeEnv(item.environment) === env)) {
        chips.push({
          id: `env:${env}`,
          label: ENV_META[env].label,
          dotColor: ENV_META[env].dotColor,
        });
      }
    }
    if (connections.some((item) => Boolean(item.readonly))) {
      chips.push({ id: "readonly", label: "只读" });
    }
    if (connections.some((item) => Boolean(getSshProfileForConnection(item)))) {
      chips.push({ id: "ssh", label: "SSH 通道" });
    }
    return chips;
  }, [connections, getSshProfileForConnection]);

  const effectiveFilter = filterChips.some((chip) => chip.id === activeFilter)
    ? activeFilter
    : "all";

  const filteredConnections = useMemo(() => {
    const normalized = search.trim().toLowerCase();
    return connections.filter((connection) => {
      const env = normalizeEnv(connection.environment);
      const sshProfile = getSshProfileForConnection(connection);
      if (normalized) {
        const hay = `${connection.name} ${connection.baseUrl} ${ENV_META[env].label} ${authLabel(connection)} ${sshProfile?.name ?? ""}`.toLowerCase();
        if (!hay.includes(normalized)) return false;
      }
      if (effectiveFilter === "all") return true;
      if (effectiveFilter === "readonly") return Boolean(connection.readonly);
      if (effectiveFilter === "ssh") return Boolean(sshProfile);
      if (effectiveFilter.startsWith("env:")) {
        return env === effectiveFilter.slice("env:".length);
      }
      return true;
    });
  }, [connections, search, effectiveFilter, getSshProfileForConnection]);

  const envGroups = useMemo(() => {
    return (["prod", "staging", "dev"] as const)
      .map((env) => ({
        env,
        meta: ENV_META[env],
        items: filteredConnections.filter(
          (item) => normalizeEnv(item.environment) === env,
        ),
      }))
      .filter((group) => group.items.length > 0);
  }, [filteredConnections]);

  const toggleGroup = (env: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [env]: !prev[env] }));
  };

  return (
    <div className="cs-conn-hub">
      <ConnectionHubHeader
        emblem="ES"
        emblemTone="es"
        title="Elasticsearch 连接管理"
        subtitle={
          <>
            <span>共 {connections.length} 个已保存连接</span>
            {currentConnection ? (
              <>
                <span>·</span>
                <span className="cs-conn-stat-live">
                  当前：{currentConnection.name}
                </span>
              </>
            ) : null}
          </>
        }
        actions={
          <button
            type="button"
            className="cs-conn-btn is-primary"
            onClick={onCreateConnection}
          >
            <CirclePlus className="h-3.5 w-3.5" aria-hidden="true" />
            <span>新建连接</span>
          </button>
        }
        searchValue={search}
        onSearchChange={setSearch}
        searchPlaceholder="搜索集群名称、地址、环境或认证方式…"
        searchAriaLabel="搜索 Elasticsearch 连接"
        showSearchClearButton={search.length > 0}
        filters={connections.length > 0 ? filterChips : undefined}
        activeFilter={effectiveFilter}
        onFilterChange={setActiveFilter}
        viewMode={viewMode}
        onViewModeChange={setViewMode}
        showToolbar={connections.length > 0}
      />

      <div className="cs-conn-body">
        {currentConnection && connections.length > 1 && !search.trim() && effectiveFilter === "all" ? (
          <ConnectionActiveStrip
            label="当前连接直达"
            items={[
              {
                id: currentConnection.id,
                name: currentConnection.name,
                subtitle: currentConnection.baseUrl,
                onClick: () => onOpenConnection(currentConnection.id),
              },
            ]}
          />
        ) : null}

        {connections.length === 0 ? (
          <ConnectionEmptyState
            mark="ES"
            title="还没有 Elasticsearch 连接"
            description="新建一条 Elasticsearch 连接，支持 Basic / API Key / Bearer 认证、只读保护与终端 SSH 通道复用。"
            action={
              <button
                type="button"
                className="cs-conn-btn is-primary"
                onClick={onCreateConnection}
              >
                <CirclePlus className="h-3.5 w-3.5" aria-hidden="true" />
                <span>新建连接</span>
              </button>
            }
          />
        ) : filteredConnections.length === 0 ? (
          <ConnectionEmptyState
            mark="ES"
            headingLevel="h3"
            title="没有匹配的集群连接"
            description="试试其他关键字，或清除筛选条件查看全部 Elasticsearch 连接。"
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
          envGroups.map(({ env, meta, items }) => (
            <ConnectionGroupSection
              key={env}
              title={meta.groupTitle}
              count={items.length}
              dotColor={meta.dotColor}
              collapsed={Boolean(collapsedGroups[env])}
              onToggle={() => toggleGroup(env)}
            >
              {viewMode === "cards" ? (
                <div className="cs-conn-grid">
                  {items.map((connection) => {
                    const isCurrent = currentConnectionId === connection.id;
                    const isTesting = testingConnectionId === connection.id;
                    const sshProfile = getSshProfileForConnection(connection);

                    return (
                      <article
                        key={connection.id}
                        role="button"
                        tabIndex={0}
                        aria-label={`${connection.name}，打开 Console`}
                        aria-current={isCurrent ? "true" : undefined}
                        className={`cs-conn-card${isCurrent ? " is-active" : ""}`}
                        onClick={() => onOpenConnection(connection.id)}
                        onKeyDown={(event) => {
                          if (event.key === "Enter" || event.key === " ") {
                            event.preventDefault();
                            onOpenConnection(connection.id);
                          }
                        }}
                      >
                        <div className="cs-conn-card-top">
                          <div className="cs-conn-tile is-es" aria-hidden="true">
                            ES
                          </div>
                          <div className="cs-conn-card-meta">
                            <h3 className="cs-conn-card-name" title={connection.name}>
                              {connection.name}
                            </h3>
                            <div
                              className="cs-conn-card-addr"
                              title={connection.baseUrl}
                            >
                              {connection.baseUrl}
                            </div>
                          </div>
                        </div>

                        <div className="cs-conn-tags">
                          <span className={`cs-conn-tag ${meta.tagClass}`}>
                            {meta.label}
                          </span>
                          {connection.readonly ? (
                            <span className="cs-conn-tag is-warn">只读</span>
                          ) : null}
                          <span className="cs-conn-tag">{authLabel(connection)}</span>
                          {connection.insecureTls ? (
                            <span className="cs-conn-tag is-warn">自签名 TLS</span>
                          ) : null}
                          {sshProfile ? (
                            <span className="cs-conn-tag is-ssh">SSH 通道</span>
                          ) : null}
                        </div>

                        <div
                          className="cs-conn-card-foot"
                          onClick={(event) => event.stopPropagation()}
                        >
                          <span
                            className={`cs-conn-status${isCurrent ? " is-ok" : ""}`}
                          >
                            <span className="cs-conn-status-dot" aria-hidden="true" />
                            {isCurrent ? "当前连接" : "已保存"}
                          </span>
                          <div className="cs-conn-foot-actions">
                            <button
                              type="button"
                              className="cs-conn-btn is-sm is-ghost"
                              aria-label="测试"
                              disabled={isTesting}
                              onKeyDown={(event) => event.stopPropagation()}
                              onClick={() => onTestConnection(connection)}
                            >
                              <Zap className="h-3.5 w-3.5" aria-hidden="true" />
                              <span>{isTesting ? "测试中" : "测试"}</span>
                            </button>
                            <button
                              type="button"
                              className="cs-conn-btn is-icon"
                              title="编辑"
                              aria-label="编辑"
                              onKeyDown={(event) => event.stopPropagation()}
                              onClick={() => onEditConnection(connection)}
                            >
                              <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                            </button>
                            <button
                              type="button"
                              className="cs-conn-btn is-icon is-danger"
                              title="删除"
                              aria-label="删除"
                              onKeyDown={(event) => event.stopPropagation()}
                              onClick={() => onDeleteConnection(connection)}
                            >
                              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                            </button>
                            <button
                              type="button"
                              className={`cs-conn-btn is-sm${isCurrent ? "" : " is-primary"}`}
                              onKeyDown={(event) => event.stopPropagation()}
                              onClick={() => onOpenConnection(connection.id)}
                            >
                              {isCurrent ? "进入 Console" : "打开 Console"}
                            </button>
                          </div>
                        </div>
                      </article>
                    );
                  })}
                </div>
              ) : (
                <div className="cs-conn-list-wrap">
                  {items.map((connection) => {
                    const isCurrent = currentConnectionId === connection.id;
                    const isTesting = testingConnectionId === connection.id;
                    const sshProfile = getSshProfileForConnection(connection);

                    return (
                      <article
                        key={connection.id}
                        role="button"
                        tabIndex={0}
                        aria-label={`${connection.name}，打开 Console`}
                        aria-current={isCurrent ? "true" : undefined}
                        className={`cs-conn-row${isCurrent ? " is-active" : ""}`}
                        onClick={() => onOpenConnection(connection.id)}
                        onKeyDown={(event) => {
                          if (event.key === "Enter" || event.key === " ") {
                            event.preventDefault();
                            onOpenConnection(connection.id);
                          }
                        }}
                      >
                        <div className="cs-conn-row-lead">
                          <div className="cs-conn-tile is-es" aria-hidden="true">
                            ES
                          </div>
                        </div>
                        <h3 className="cs-conn-row-name" title={connection.name}>
                          <span>{connection.name}</span>
                        </h3>
                        <div className="cs-conn-row-addr" title={connection.baseUrl}>
                          {connection.baseUrl}
                        </div>
                        <div className="cs-conn-tags cs-conn-row-tags">
                          <span className={`cs-conn-tag ${meta.tagClass}`}>
                            {meta.label}
                          </span>
                          {connection.readonly ? (
                            <span className="cs-conn-tag is-warn">只读</span>
                          ) : null}
                          {sshProfile ? (
                            <span className="cs-conn-tag is-ssh">SSH 通道</span>
                          ) : null}
                        </div>
                        <span
                          className={`cs-conn-status cs-conn-row-status${isCurrent ? " is-ok" : ""}`}
                        >
                          <span className="cs-conn-status-dot" aria-hidden="true" />
                          {isCurrent ? "当前" : "已保存"}
                        </span>
                        <div
                          className="cs-conn-foot-actions"
                          onClick={(event) => event.stopPropagation()}
                        >
                          <button
                            type="button"
                            className="cs-conn-btn is-sm is-ghost"
                            aria-label="测试"
                            disabled={isTesting}
                            onKeyDown={(event) => event.stopPropagation()}
                            onClick={() => onTestConnection(connection)}
                          >
                            {isTesting ? "测试中" : "测试"}
                          </button>
                          <button
                            type="button"
                            className="cs-conn-btn is-icon"
                            title="编辑"
                            aria-label="编辑"
                            onKeyDown={(event) => event.stopPropagation()}
                            onClick={() => onEditConnection(connection)}
                          >
                            <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                          </button>
                          <button
                            type="button"
                            className="cs-conn-btn is-icon is-danger"
                            title="删除"
                            aria-label="删除"
                            onKeyDown={(event) => event.stopPropagation()}
                            onClick={() => onDeleteConnection(connection)}
                          >
                            <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                          </button>
                          <button
                            type="button"
                            className={`cs-conn-btn is-sm${isCurrent ? "" : " is-primary"}`}
                            onKeyDown={(event) => event.stopPropagation()}
                            onClick={() => onOpenConnection(connection.id)}
                          >
                            Console
                          </button>
                        </div>
                      </article>
                    );
                  })}
                </div>
              )}
            </ConnectionGroupSection>
          ))
        )}
      </div>
    </div>
  );
}
