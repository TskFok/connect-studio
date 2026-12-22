import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ChevronRight, Database, Eye, Loader2, Table2 } from "lucide-react";
import { cn } from "@/lib/utils";
import type { TableInfo } from "../../types";

export interface ObjectTreeDatabase {
  name: string;
  /** 未加载时为 undefined。 */
  tables: TableInfo[] | undefined;
}

export type ObjectTreeNode =
  | { kind: "database"; database: string }
  | { kind: "table"; database: string; table: TableInfo };

type Row = ObjectTreeNode & { key: string; expanded?: boolean };

export function databaseNodeKey(database: string): string {
  return `db:${database}`;
}

export function tableNodeKey(database: string, table: string): string {
  return `table:${database}:${table}`;
}

const ROW_HEIGHT = 30;

/** 虚拟滚动的 数据库 → 表 两级树。焦点留在容器上，用方向键移动当前项。 */
export function ObjectTree({
  label,
  databases,
  expandedKeys,
  selectedKey,
  loading,
  onToggle,
  onSelect,
  onDatabaseContextMenu,
}: {
  label: string;
  databases: ObjectTreeDatabase[];
  expandedKeys: readonly string[];
  selectedKey: string | null;
  /** 正在加载目录；已展开但还没有表数据的数据库显示加载图标。 */
  loading: boolean;
  onToggle: (database: string, expanded: boolean) => void;
  onSelect: (node: ObjectTreeNode, options: { shiftKey: boolean }) => void;
  onDatabaseContextMenu: (
    database: string,
    position: { x: number; y: number }
  ) => void;
}) {
  const idPrefix = useId();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [activeKey, setActiveKey] = useState<string | null>(null);

  const rows = useMemo(() => {
    const expandedSet = new Set(expandedKeys);
    return databases.flatMap(({ name, tables }): Row[] => {
      const key = databaseNodeKey(name);
      const expanded = expandedSet.has(key);
      return [
        { kind: "database", database: name, key, expanded },
        ...(expanded && tables
          ? tables.map(
              (table): Row => ({
                kind: "table",
                database: name,
                table,
                key: tableNodeKey(name, table.name),
              })
            )
          : []),
      ];
    });
  }, [databases, expandedKeys]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
  });

  // 当前项可能因折叠、筛选而消失，此时回退到选中项或首项。
  const findIndex = (key: string | null) =>
    rows.findIndex((row) => row.key === key);
  const activeIndex = Math.max(
    0,
    findIndex(activeKey) >= 0 ? findIndex(activeKey) : findIndex(selectedKey)
  );

  useEffect(() => setActiveKey(selectedKey), [selectedKey]);

  const moveTo = (index: number) => {
    const next = Math.min(rows.length - 1, Math.max(0, index));
    setActiveKey(rows[next]!.key);
    virtualizer.scrollToIndex(next);
  };

  const handleKeyDown = (event: KeyboardEvent) => {
    const row = rows[activeIndex];
    if (!row || event.metaKey || event.ctrlKey || event.altKey) return;
    const handlers: Record<string, () => void> = {
      ArrowDown: () => moveTo(activeIndex + 1),
      ArrowUp: () => moveTo(activeIndex - 1),
      Home: () => moveTo(0),
      End: () => moveTo(rows.length - 1),
      ArrowRight: () => {
        if (row.kind !== "database") return;
        if (row.expanded) moveTo(activeIndex + 1);
        else onToggle(row.database, true);
      },
      ArrowLeft: () => {
        if (row.kind === "table") {
          moveTo(findIndex(databaseNodeKey(row.database)));
        } else if (row.expanded) {
          onToggle(row.database, false);
        }
      },
      Enter: () => onSelect(row, { shiftKey: false }),
      " ": () => onSelect(row, { shiftKey: false }),
    };
    const handler = handlers[event.key];
    if (!handler) return;
    event.preventDefault();
    handler();
  };

  const renderContent = (row: Row): ReactNode => {
    if (row.kind === "table") {
      const isView = row.table.table_type === "VIEW";
      const Icon = isView ? Eye : Table2;
      return (
        <>
          <Icon
            className={cn(
              "h-3.5 w-3.5 shrink-0",
              isView ? "text-[var(--view-icon)]" : "text-[var(--table-icon)]"
            )}
            aria-hidden="true"
          />
          <span className="min-w-0 truncate">{row.table.name}</span>
        </>
      );
    }
    const pending =
      loading &&
      row.expanded &&
      databases.find(({ name }) => name === row.database)?.tables === undefined;
    return (
      <>
        <span
          className="-ml-1 inline-flex shrink-0 rounded-sm p-1 text-muted-foreground hover:text-foreground"
          title={row.expanded ? "收起" : "展开"}
          onClick={(event) => {
            event.stopPropagation();
            onToggle(row.database, !row.expanded);
          }}
        >
          {pending ? (
            <Loader2 className="h-3 w-3 animate-spin" aria-hidden="true" />
          ) : (
            <ChevronRight
              className={cn(
                "h-3 w-3 transition-transform",
                row.expanded && "rotate-90"
              )}
              aria-hidden="true"
            />
          )}
        </span>
        <Database
          className="h-3.5 w-3.5 shrink-0 text-primary"
          aria-hidden="true"
        />
        <span className="min-w-0 truncate font-semibold">{row.database}</span>
      </>
    );
  };

  const rowId = (index: number) => `${idPrefix}-${index}`;

  return (
    <div
      ref={scrollRef}
      role="tree"
      aria-label={label}
      aria-activedescendant={rowId(activeIndex)}
      tabIndex={0}
      className="group/tree h-full select-none overflow-auto px-1.5 outline-none"
      onKeyDown={handleKeyDown}
    >
      <div
        role="presentation"
        className="relative"
        style={{ height: virtualizer.getTotalSize() }}
      >
        {virtualizer.getVirtualItems().map(({ index, start }) => {
          const row = rows[index]!;
          const isTable = row.kind === "table";
          return (
            <div
              key={row.key}
              id={rowId(index)}
              role="treeitem"
              aria-level={isTable ? 2 : 1}
              aria-expanded={row.expanded}
              aria-selected={row.key === selectedKey}
              title={
                isTable
                  ? `${row.table.name}\n${row.table.comment || "无注释"}`
                  : row.database
              }
              className={cn(
                "db-tree-row",
                isTable ? "pl-9" : "pl-1.5",
                index === activeIndex &&
                  "group-focus-visible/tree:ring-1 group-focus-visible/tree:ring-inset group-focus-visible/tree:ring-ring"
              )}
              style={{ transform: `translateY(${start}px)` }}
              onClick={(event) => {
                setActiveKey(row.key);
                onSelect(row, { shiftKey: event.shiftKey });
              }}
              onContextMenu={(event) => {
                event.preventDefault();
                if (!isTable) {
                  onDatabaseContextMenu(row.database, {
                    x: event.clientX,
                    y: event.clientY,
                  });
                }
              }}
            >
              {renderContent(row)}
            </div>
          );
        })}
      </div>
    </div>
  );
}
