import type { ReactNode } from "react";
import {
  Activity,
  ArrowLeft,
  ChevronsLeft,
  Layers,
  Plus,
  ScrollText,
  Server,
  TerminalSquare,
} from "lucide-react";
import type { ConnectionProfile } from "../../types/connections";
import type { EsWorkspaceSection } from "../es-sheet-navigation";

export type EsHomeSidebarProps = {
  currentSection: "connections" | "error-logs";
  connections: ConnectionProfile[];
  currentConnectionId: string | null;
  errorLogCount?: number;
  onNavigate: (section: EsWorkspaceSection) => void;
  onOpenConnection: (connectionId: string) => void;
  onCreateConnection?: () => void;
  onBackToDataHome?: () => void;
  onCollapse?: () => void;
  collapseLabel?: string;
  editorSidebarSlot?: ReactNode;
};

type NavItemConfig = {
  id: EsWorkspaceSection;
  label: string;
  icon: typeof Server;
  requiresConnection?: boolean;
};

const NAV_ITEMS: NavItemConfig[] = [
  { id: "connections", label: "连接管理", icon: Server },
  { id: "workspace", label: "控制台", icon: TerminalSquare, requiresConnection: true },
  { id: "admin", label: "索引治理", icon: Layers, requiresConnection: true },
  { id: "status", label: "集群状态", icon: Activity, requiresConnection: true },
  { id: "error-logs", label: "错误日志", icon: ScrollText },
];

function envDotTone(env?: ConnectionProfile["environment"]): "is-prod" | "is-stg" | "is-dev" {
  if (env === "prod") return "is-prod";
  if (env === "staging") return "is-stg";
  return "is-dev";
}

export function EsHomeSidebar({
  currentSection,
  connections,
  currentConnectionId,
  errorLogCount = 0,
  onNavigate,
  onOpenConnection,
  onCreateConnection,
  onBackToDataHome,
  onCollapse,
  collapseLabel = "收起侧栏",
  editorSidebarSlot,
}: EsHomeSidebarProps) {
  const hasConnection = Boolean(currentConnectionId);
  const visibleNavItems = NAV_ITEMS.filter(
    (item) => hasConnection || !item.requiresConnection,
  );

  return (
    <div className="es-home-sidebar">
      {onBackToDataHome ? (
        <button
          type="button"
          className="cs-side-pill es-side-back-btn"
          onClick={onBackToDataHome}
        >
          <ArrowLeft className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>返回数据工作台</span>
        </button>
      ) : null}

      <nav className="es-side-nav" aria-label="工作区导航">
        <p className="es-side-section-label">Elasticsearch 工作台</p>
        <div className="es-side-nav-list">
          {visibleNavItems.map(({ id, label, icon: Icon }) => {
            const isActive = currentSection === id;
            const badge =
              id === "connections" && connections.length > 0
                ? connections.length
                : id === "error-logs" && errorLogCount > 0
                  ? errorLogCount
                  : null;
            return (
              <button
                key={id}
                type="button"
                className={`cs-side-pill es-side-nav-item${isActive ? " is-on" : ""}`}
                aria-pressed={isActive}
                aria-current={isActive ? "page" : undefined}
                onClick={() => onNavigate(id)}
              >
                <Icon className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span className="es-side-nav-label">{label}</span>
                {badge !== null ? (
                  <span className="es-side-nav-badge" aria-hidden="true">
                    {badge}
                  </span>
                ) : null}
              </button>
            );
          })}
        </div>
      </nav>

      <div className="es-side-divider" aria-hidden="true" />

      {editorSidebarSlot ? (
        <div className="es-side-editor-slot">{editorSidebarSlot}</div>
      ) : (
        <div className="es-side-connections" role="group" aria-label="已保存连接">
          <div className="es-side-conn-header">
            <p className="es-side-section-label">已保存连接</p>
            {onCreateConnection ? (
              <button
                type="button"
                className="es-side-icon-btn"
                title="新建连接"
                aria-label="侧栏新建连接"
                onClick={onCreateConnection}
              >
                <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            ) : null}
          </div>

          {connections.length === 0 ? (
            <p className="es-side-empty-hint">暂无已保存集群</p>
          ) : (
            <div className="es-side-conn-list">
              {connections.map((connection) => {
                const isCurrent = currentConnectionId === connection.id;
                return (
                  <button
                    key={connection.id}
                    type="button"
                    className={`cs-side-pill es-side-conn-item${isCurrent ? " is-current" : ""}`}
                    title={`${connection.name} · ${connection.baseUrl}`}
                    aria-label={`快速进入 ${connection.name}`}
                    onClick={() => onOpenConnection(connection.id)}
                  >
                    <span
                      className={`es-side-conn-dot ${envDotTone(connection.environment)}`}
                      aria-hidden="true"
                    />
                    <span className="es-side-conn-name">{connection.name}</span>
                    {isCurrent ? (
                      <span
                        className="es-side-live-dot"
                        title="当前连接"
                        aria-hidden="true"
                      />
                    ) : null}
                  </button>
                );
              })}
            </div>
          )}
        </div>
      )}

      {onCollapse ? (
        <div className="es-side-footer">
          <button
            type="button"
            className="cs-side-pill es-side-collapse-btn"
            aria-label={collapseLabel}
            title={`${collapseLabel} (⌘B)`}
            onClick={onCollapse}
          >
            <ChevronsLeft className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>{collapseLabel}</span>
          </button>
        </div>
      ) : null}
    </div>
  );
}
