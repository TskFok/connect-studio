import { useState, type ReactNode } from "react";

export type ConnectionViewMode = "cards" | "list";

export interface ConnectionFilterChip {
  id: string;
  label: string;
  count?: number;
  dotColor?: string;
}

export interface ConnectionActiveItem {
  id: string;
  name: string;
  subtitle?: string;
  onClick: () => void;
}

export function useConnectionViewMode(
  storageKey: string,
  defaultMode: ConnectionViewMode = "cards",
): [ConnectionViewMode, (mode: ConnectionViewMode) => void] {
  const [mode, setModeState] = useState<ConnectionViewMode>(() => {
    if (typeof window === "undefined") return defaultMode;
    try {
      const saved = window.localStorage.getItem(storageKey);
      return saved === "list" || saved === "cards" ? saved : defaultMode;
    } catch {
      return defaultMode;
    }
  });

  const setMode = (next: ConnectionViewMode) => {
    setModeState(next);
    if (typeof window !== "undefined") {
      try {
        window.localStorage.setItem(storageKey, next);
      } catch {
        // Ignore storage write errors in restricted webviews.
      }
    }
  };

  return [mode, setMode];
}

export function SearchIcon({ size = 14 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <circle cx="11" cy="11" r="7" />
      <path d="m20 20-3.5-3.5" />
    </svg>
  );
}

export function CardsIcon() {
  return (
    <svg
      width="13"
      height="13"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="3" y="3" width="7" height="7" rx="1.5" />
      <rect x="14" y="3" width="7" height="7" rx="1.5" />
      <rect x="3" y="14" width="7" height="7" rx="1.5" />
      <rect x="14" y="14" width="7" height="7" rx="1.5" />
    </svg>
  );
}

export function ListIcon() {
  return (
    <svg
      width="13"
      height="13"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01" />
    </svg>
  );
}

export function ChevronDownIcon({ className }: { className?: string }) {
  return (
    <svg
      className={className}
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m6 9 6 6 6-6" />
    </svg>
  );
}

interface ConnectionHubHeaderProps {
  emblem: string;
  emblemTone: "ssh" | "db" | "redis" | "es";
  title: string;
  titleId?: string;
  titleDataSection?: string;
  subtitle: ReactNode;
  actions?: ReactNode;
  searchValue?: string;
  onSearchChange?: (value: string) => void;
  searchPlaceholder?: string;
  searchAriaLabel?: string;
  showSearchClearButton?: boolean;
  onSearchClear?: () => void;
  filters?: ConnectionFilterChip[];
  activeFilter?: string;
  onFilterChange?: (id: string) => void;
  viewMode?: ConnectionViewMode;
  onViewModeChange?: (mode: ConnectionViewMode) => void;
  showToolbar?: boolean;
}

export function ConnectionHubHeader({
  emblem,
  emblemTone,
  title,
  titleId,
  titleDataSection,
  subtitle,
  actions,
  searchValue = "",
  onSearchChange,
  searchPlaceholder = "搜索连接名称、主机地址…",
  searchAriaLabel = "搜索连接",
  showSearchClearButton = false,
  onSearchClear,
  filters,
  activeFilter,
  onFilterChange,
  viewMode,
  onViewModeChange,
  showToolbar = true,
}: ConnectionHubHeaderProps) {
  return (
    <div className="cs-conn-head">
      <div className="cs-conn-head-top">
        <div className="cs-conn-title-group">
          <div className={`cs-conn-emblem is-${emblemTone}`} aria-hidden="true">
            {emblem}
          </div>
          <div className="cs-conn-title-wrap">
            <h2
              id={titleId}
              data-app-section={titleDataSection}
              tabIndex={titleDataSection ? -1 : undefined}
              className="cs-conn-title"
            >
              {title}
            </h2>
            <div className="cs-conn-sub">{subtitle}</div>
          </div>
        </div>
        {actions ? <div className="cs-conn-head-actions">{actions}</div> : null}
      </div>

      {showToolbar ? (
        <div className="cs-conn-toolbar">
          {onSearchChange ? (
            <label className="cs-conn-search">
              <span className="sr-only">{searchAriaLabel}</span>
              <SearchIcon />
              <input
                type="search"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                aria-label={searchAriaLabel}
                value={searchValue}
                placeholder={searchPlaceholder}
                onChange={(event) => onSearchChange(event.target.value)}
              />
              {showSearchClearButton && searchValue.length > 0 ? (
                <button
                  type="button"
                  className="cs-conn-search-clear"
                  onClick={() => (onSearchClear ? onSearchClear() : onSearchChange(""))}
                >
                  清除搜索
                </button>
              ) : null}
            </label>
          ) : null}

          {filters && filters.length > 0 && onFilterChange ? (
            <div className="cs-conn-chips" role="group" aria-label="连接筛选">
              {filters.map((chip) => (
                <button
                  key={chip.id}
                  type="button"
                  className={`cs-conn-chip${activeFilter === chip.id ? " is-on" : ""}`}
                  aria-pressed={activeFilter === chip.id}
                  onClick={() => onFilterChange(chip.id)}
                >
                  {chip.dotColor ? (
                    <span
                      className="cs-conn-chip-dot"
                      style={{ backgroundColor: chip.dotColor }}
                      aria-hidden="true"
                    />
                  ) : null}
                  <span>{chip.label}</span>
                  {chip.count !== undefined ? (
                    <span className="cs-conn-chip-count">{chip.count}</span>
                  ) : null}
                </button>
              ))}
            </div>
          ) : null}

          {viewMode && onViewModeChange ? (
            <div className="cs-conn-view-toggle" role="group" aria-label="视图切换">
              <button
                type="button"
                className={viewMode === "cards" ? "is-on" : undefined}
                aria-pressed={viewMode === "cards"}
                onClick={() => onViewModeChange("cards")}
              >
                <CardsIcon />
                <span>卡片</span>
              </button>
              <button
                type="button"
                className={viewMode === "list" ? "is-on" : undefined}
                aria-pressed={viewMode === "list"}
                onClick={() => onViewModeChange("list")}
              >
                <ListIcon />
                <span>列表</span>
              </button>
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function ConnectionActiveStrip({
  label = "活跃会话直达",
  items,
}: {
  label?: string;
  items: ConnectionActiveItem[];
}) {
  if (items.length === 0) return null;
  return (
    <div className="cs-conn-active-strip" aria-label={label}>
      <span className="cs-conn-active-label">
        <span className="cs-conn-live-dot" aria-hidden="true" />
        <span>{label}</span>
      </span>
      {items.map((item) => (
        <button
          key={item.id}
          type="button"
          className="cs-conn-active-pill"
          onClick={item.onClick}
        >
          <span className="cs-conn-live-dot" aria-hidden="true" />
          <span>{item.name}</span>
          {item.subtitle ? (
            <span className="cs-conn-active-host">{item.subtitle}</span>
          ) : null}
        </button>
      ))}
    </div>
  );
}

interface ConnectionGroupSectionProps {
  title: string;
  count: number;
  dotColor?: string;
  collapsed: boolean;
  onToggle: () => void;
  leading?: ReactNode;
  trailing?: ReactNode;
  dragOver?: boolean;
  headDataAttributes?: Record<string, string>;
  panelId?: string;
  children: ReactNode;
}

export function ConnectionGroupSection({
  title,
  count,
  dotColor = "var(--text-3)",
  collapsed,
  onToggle,
  leading,
  trailing,
  dragOver = false,
  headDataAttributes,
  panelId,
  children,
}: ConnectionGroupSectionProps) {
  return (
    <section
      className={`cs-conn-group${collapsed ? " is-collapsed" : ""}${dragOver ? " is-drag-over" : ""}`}
    >
      <div className="cs-conn-group-head-row" {...headDataAttributes}>
        {leading}
        <button
          type="button"
          className="cs-conn-group-head"
          aria-expanded={!collapsed}
          aria-controls={panelId}
          onClick={onToggle}
        >
          <ChevronDownIcon className="cs-conn-group-chev" />
          <span
            className="cs-conn-group-dot"
            style={{ backgroundColor: dotColor }}
            aria-hidden="true"
          />
          <span className="cs-conn-group-title">{title}</span>
          <span className="cs-conn-group-cnt">{count}</span>
          <span className="cs-conn-group-line" aria-hidden="true" />
        </button>
        {trailing ? <div className="cs-conn-group-actions">{trailing}</div> : null}
      </div>
      {!collapsed ? (
        <div id={panelId} role="region" aria-label={title}>
          {children}
        </div>
      ) : null}
    </section>
  );
}

export function ConnectionEmptyState({
  mark,
  title,
  description,
  action,
  headingLevel = "h2",
  className = "",
}: {
  mark: string;
  title: string;
  description: string;
  action?: ReactNode;
  headingLevel?: "h2" | "h3";
  className?: string;
}) {
  return (
    <div className={`cs-conn-empty${className ? ` ${className}` : ""}`}>
      <div className="cs-conn-empty-mark" aria-hidden="true">
        {mark}
      </div>
      {headingLevel === "h3" ? <h3>{title}</h3> : <h2>{title}</h2>}
      <p>{description}</p>
      {action ? <div style={{ marginTop: 8 }}>{action}</div> : null}
    </div>
  );
}
