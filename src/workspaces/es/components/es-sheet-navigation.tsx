import type { ConsoleWorkspaceRightPaneMode } from "../lib/console-error-logs-panel";

export type EsWorkspaceSection = ConsoleWorkspaceRightPaneMode | "connections";

const sections: { id: EsWorkspaceSection; label: string; requiresConnection?: boolean }[] = [
  { id: "connections", label: "连接管理" },
  { id: "workspace", label: "控制台", requiresConnection: true },
  { id: "admin", label: "索引治理", requiresConnection: true },
  { id: "status", label: "集群状态", requiresConnection: true },
  { id: "error-logs", label: "错误日志" },
];

export function EsSheetNavigation({
  current,
  hasConnection,
  onNavigate,
}: {
  current: EsWorkspaceSection;
  hasConnection: boolean;
  onNavigate: (section: EsWorkspaceSection) => void;
}) {
  return (
    <nav className="cs-segmented es-sheet-navigation" aria-label="工作区导航">
      {sections.filter(({ requiresConnection }) => hasConnection || !requiresConnection).map(({ id, label }) => (
        <button
          key={id}
          type="button"
          className={current === id ? "is-on" : undefined}
          aria-pressed={current === id}
          onClick={() => onNavigate(id)}
        >
          {label}
        </button>
      ))}
    </nav>
  );
}
