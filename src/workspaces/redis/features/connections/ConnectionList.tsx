import { useMemo, useState } from "react";
import {
  ConnectionEmptyState,
  ConnectionGroupSection,
  type ConnectionViewMode,
} from "../../../../components/connection-hub/ConnectionHub";
import type { ConnectionProfile } from "../../lib/types";
import { connectionAddress } from "./connectionState";

interface ConnectionListProps {
  profiles: ConnectionProfile[];
  activeId: string | null;
  openingId: string | null;
  deletingId: string | null;
  viewMode?: ConnectionViewMode;
  onEdit: (profile: ConnectionProfile) => void;
  onOpen: (profile: ConnectionProfile) => void;
  onDelete: (profile: ConnectionProfile) => void;
}

function isLoopbackHost(host: string): boolean {
  const normalized = host.trim().toLowerCase();
  if (normalized === "localhost" || normalized === "localhost.") return true;

  const octets = normalized.split(".");
  if (
    octets.length === 4 &&
    octets[0] === "127" &&
    octets.every((octet) => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)
  ) {
    return true;
  }

  if (!normalized.includes(":")) return false;
  try {
    const address = normalized.startsWith("[") ? normalized : `[${normalized}]`;
    return new URL(`http://${address}`).hostname === "[::1]";
  } catch {
    return false;
  }
}

export function isLocalConnection(profile: ConnectionProfile): boolean {
  // SSH 中的回环地址属于远端；拓扑连接按配置的全部种子节点判断。
  if (profile.ssh) return false;
  const nodes = profile.cluster?.nodes ?? profile.sentinel?.nodes;
  return nodes
    ? nodes.length > 0 && nodes.every((node) => isLoopbackHost(node.host))
    : isLoopbackHost(profile.host);
}

function topologyMeta(profile: ConnectionProfile): {
  short: string;
  label: string;
  tileClass: string;
  tagClass: string;
} {
  if (profile.cluster) {
    return {
      short: "CL",
      label: "Cluster",
      tileClass: "is-redis",
      tagClass: "is-prod",
    };
  }
  if (profile.sentinel) {
    return {
      short: "SN",
      label: "Sentinel",
      tileClass: "is-warn",
      tagClass: "is-stg",
    };
  }
  return {
    short: "RD",
    label: "单机",
    tileClass: isLocalConnection(profile) ? "is-ssh" : "is-redis",
    tagClass: "",
  };
}

export function ConnectionList({
  profiles,
  activeId,
  openingId,
  deletingId,
  viewMode = "cards",
  onEdit,
  onOpen,
  onDelete,
}: ConnectionListProps) {
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});

  const sections = useMemo(() => {
    const remote = profiles.filter((profile) => !isLocalConnection(profile));
    const local = profiles.filter((profile) => isLocalConnection(profile));
    if (remote.length > 0 && local.length > 0) {
      const localGroup = { id: "local", title: "本地实例", dotColor: "var(--ok)", items: local };
      const remoteGroup = { id: "remote", title: "远程与集群实例", dotColor: "var(--p-redis)", items: remote };
      return isLocalConnection(profiles[0]) ? [localGroup, remoteGroup] : [remoteGroup, localGroup];
    }
    return [
      {
        id: "all",
        title: remote.length > 0 ? "远程与集群实例" : "本地实例",
        dotColor: remote.length > 0 ? "var(--p-redis)" : "var(--ok)",
        items: profiles,
      },
    ];
  }, [profiles]);

  if (profiles.length === 0) {
    return (
      <ConnectionEmptyState
        mark="RD"
        title="还没有 Redis 连接"
        description="添加一个本地或远程 Redis 连接，支持单机、Cluster 集群、Sentinel 哨兵与 SSH 隧道。"
      />
    );
  }

  const toggleGroup = (id: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [id]: !prev[id] }));
  };

  return (
    <div
      className="grid min-w-0 gap-2"
      aria-label="Redis 连接列表"
      style={{ display: "flex", flexDirection: "column", gap: 20 }}
    >
      {sections.map((section) => (
        <ConnectionGroupSection
          key={section.id}
          title={section.title}
          count={section.items.length}
          dotColor={section.dotColor}
          collapsed={Boolean(collapsedGroups[section.id])}
          onToggle={() => toggleGroup(section.id)}
        >
          {viewMode === "cards" ? (
            <div className="cs-conn-grid">
              {section.items.map((profile) => {
                const isActive = activeId === profile.id;
                const isOpening = openingId === profile.id;
                const isDeleting = deletingId === profile.id;
                const isLocal = isLocalConnection(profile);
                const meta = topologyMeta(profile);
                const address = connectionAddress(profile);
                const dbIndex = profile.cluster ? 0 : profile.database;

                return (
                  <article
                    key={profile.id}
                    className={`cs-conn-card${isActive ? " is-active" : ""}`}
                    onClick={() => {
                      if (!openingId && !isDeleting) onOpen(profile);
                    }}
                  >
                    <div className="cs-conn-card-top">
                      <div className={`cs-conn-tile ${meta.tileClass}`} aria-hidden="true">
                        {meta.short}
                      </div>
                      <div className="cs-conn-card-meta">
                        <h3 className="cs-conn-card-name" title={profile.name}>
                          {profile.name}
                        </h3>
                        <div className="cs-conn-card-addr" title={address}>
                          {address}
                        </div>
                      </div>
                    </div>

                    <div className="cs-conn-tags">
                      <span className={`cs-conn-tag ${meta.tagClass}`}>{meta.label}</span>
                      <span
                        className="cs-conn-tag"
                        aria-label={`${profile.name} 数据库`}
                      >
                        DB {dbIndex}
                      </span>
                      <span
                        className={`cs-conn-tag${isLocal ? " is-dev" : ""}`}
                        aria-label={`${profile.name} 是否是本地连接`}
                      >
                        {isLocal ? "本地" : "远程"}
                      </span>
                      {profile.tls ? <span className="cs-conn-tag">TLS</span> : null}
                      {profile.ssh ? (
                        <span className="cs-conn-tag is-ssh">SSH 隧道</span>
                      ) : null}
                    </div>

                    <div
                      className="cs-conn-card-foot"
                      onClick={(event) => event.stopPropagation()}
                    >
                      <span
                        className={`cs-conn-status${isOpening ? " is-opening" : isActive ? " is-ok" : ""}`}
                        role="status"
                        aria-label={`${profile.name} 连接状态`}
                      >
                        <span className="cs-conn-status-dot" aria-hidden="true" />
                        {isOpening ? "连接中…" : isActive ? "已连接" : "未连接"}
                      </span>
                      <div className="cs-conn-foot-actions">
                        <button
                          type="button"
                          className="cs-conn-btn is-sm is-ghost"
                          aria-label={`编辑 ${profile.name}`}
                          onClick={() => onEdit(profile)}
                          disabled={Boolean(openingId) || isDeleting}
                        >
                          编辑
                        </button>
                        <button
                          type="button"
                          className="cs-conn-btn is-sm is-ghost is-danger"
                          aria-label={isDeleting ? "删除中…" : `删除 ${profile.name}`}
                          onClick={() => onDelete(profile)}
                          disabled={Boolean(openingId) || isDeleting}
                        >
                          {isDeleting ? "删除中…" : "删除"}
                        </button>
                        <button
                          type="button"
                          className={`cs-conn-btn is-sm${isActive ? "" : " is-primary"}`}
                          onClick={() => onOpen(profile)}
                          disabled={Boolean(openingId) || isDeleting}
                        >
                          {isOpening ? "连接中…" : isActive ? "重新连接" : "连接"}
                        </button>
                      </div>
                    </div>
                  </article>
                );
              })}
            </div>
          ) : (
            <div className="cs-conn-list-wrap">
              {section.items.map((profile) => {
                const isActive = activeId === profile.id;
                const isOpening = openingId === profile.id;
                const isDeleting = deletingId === profile.id;
                const isLocal = isLocalConnection(profile);
                const meta = topologyMeta(profile);
                const address = connectionAddress(profile);
                const dbIndex = profile.cluster ? 0 : profile.database;

                return (
                  <article
                    key={profile.id}
                    className={`cs-conn-row${isActive ? " is-active" : ""}`}
                    onClick={() => {
                      if (!openingId && !isDeleting) onOpen(profile);
                    }}
                  >
                    <div className="cs-conn-row-lead">
                      <div className={`cs-conn-tile ${meta.tileClass}`} aria-hidden="true">
                        {meta.short}
                      </div>
                    </div>
                    <h3 className="cs-conn-row-name" title={profile.name}>
                      <span>{profile.name}</span>
                    </h3>
                    <div className="cs-conn-row-addr" title={address}>
                      {address}
                    </div>
                    <div className="cs-conn-tags cs-conn-row-tags">
                      <span className={`cs-conn-tag ${meta.tagClass}`}>{meta.label}</span>
                      <span
                        className="cs-conn-tag"
                        aria-label={`${profile.name} 数据库`}
                      >
                        DB {dbIndex}
                      </span>
                      <span
                        className={`cs-conn-tag${isLocal ? " is-dev" : ""}`}
                        aria-label={`${profile.name} 是否是本地连接`}
                      >
                        {isLocal ? "本地" : "远程"}
                      </span>
                      {profile.ssh ? (
                        <span className="cs-conn-tag is-ssh">SSH 隧道</span>
                      ) : null}
                    </div>
                    <span
                      className={`cs-conn-status cs-conn-row-status${isOpening ? " is-opening" : isActive ? " is-ok" : ""}`}
                      role="status"
                      aria-label={`${profile.name} 连接状态`}
                    >
                      <span className="cs-conn-status-dot" aria-hidden="true" />
                      {isOpening ? "连接中…" : isActive ? "已连接" : "未连接"}
                    </span>
                    <div
                      className="cs-conn-foot-actions"
                      onClick={(event) => event.stopPropagation()}
                    >
                      <button
                        type="button"
                        className="cs-conn-btn is-sm is-ghost"
                        aria-label={`编辑 ${profile.name}`}
                        onClick={() => onEdit(profile)}
                        disabled={Boolean(openingId) || isDeleting}
                      >
                        编辑
                      </button>
                      <button
                        type="button"
                        className="cs-conn-btn is-sm is-ghost is-danger"
                        aria-label={isDeleting ? "删除中…" : `删除 ${profile.name}`}
                        onClick={() => onDelete(profile)}
                        disabled={Boolean(openingId) || isDeleting}
                      >
                        {isDeleting ? "删除中…" : "删除"}
                      </button>
                      <button
                        type="button"
                        className={`cs-conn-btn is-sm${isActive ? "" : " is-primary"}`}
                        onClick={() => onOpen(profile)}
                        disabled={Boolean(openingId) || isDeleting}
                      >
                        {isOpening ? "连接中…" : isActive ? "重新连接" : "连接"}
                      </button>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </ConnectionGroupSection>
      ))}
    </div>
  );
}

export default ConnectionList;
