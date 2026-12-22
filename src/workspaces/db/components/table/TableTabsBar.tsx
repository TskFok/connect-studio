import { Code, Eye, Table, X } from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Tabs, TabsTrigger } from "@/components/ui/tabs";
import { cn } from "@/lib/utils";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useTableDataStore } from "../../stores/tableDataStore";
import { ScrollTabsList } from "../common/ScrollTabsList";

/** 已打开的表与 SQL 标签。Shift+点击标签可直接关闭。 */
export function TableTabsBar() {
  const { activeConnection } = useConnectionStore();
  const removeTableFromCache = useTableDataStore((s) => s.removeTableFromCache);
  const { openTabs, activeTabIndex, tableInfos, viewMode, switchTab, closeTab } =
    useDatabaseStore(
      useShallow((s) => ({
        openTabs: s.openTabs,
        activeTabIndex: s.activeTabIndex,
        tableInfos: s.tableInfos,
        viewMode: s.viewMode,
        switchTab: s.switchTab,
        closeTab: s.closeTab,
      }))
    );

  const connId = activeConnection?.connId ?? "";
  if (!connId || openTabs.length === 0) return null;

  const close = (index: number) => {
    const entry = openTabs[index]!;
    closeTab(connId, index);
    if (entry.type === "table") {
      removeTableFromCache(connId, entry.database, entry.table);
    }
  };

  const sqlTabCount = openTabs.filter((tab) => tab.type === "sql").length;
  let sqlTabNumber = 0;
  const tabs = openTabs.map((entry) => {
    if (entry.type === "sql") {
      sqlTabNumber += 1;
      return {
        label: sqlTabCount > 1 ? `SQL ${sqlTabNumber}` : "SQL",
        icon: <Code className="text-primary" />,
      };
    }
    const info = tableInfos[`${entry.database}|${entry.table}`];
    return {
      label: entry.table,
      icon:
        info?.table_type === "VIEW" ? (
          <Eye className="text-info" />
        ) : (
          <Table className="text-success" />
        ),
    };
  });

  return (
    <Tabs
      value={String(activeTabIndex)}
      onValueChange={(value) => switchTab(connId, Number(value))}
      activationMode="manual"
      className="flex min-h-9 shrink-0 items-center border-0 border-b border-solid border-border bg-surface-subtle px-3 py-1"
    >
      <ScrollTabsList
        activeValue={String(activeTabIndex)}
        aria-label="已打开的标签"
        className="gap-0.5"
      >
        {tabs.map(({ label, icon }, index) => {
          const active = index === activeTabIndex;
          return (
            <div
              key={index}
              role="presentation"
              className={cn(
                "flex shrink-0 items-center rounded-sm border border-solid border-transparent pr-1.5 text-muted-foreground transition-colors",
                active
                  ? "border-border bg-surface text-foreground"
                  : "hover:bg-surface-muted hover:text-foreground"
              )}
            >
              <TabsTrigger
                value={String(index)}
                className="gap-1.5 bg-transparent py-1 pl-2.5 pr-1 text-xs font-normal text-inherit focus-visible:-outline-offset-1 data-[state=active]:bg-transparent data-[state=active]:shadow-none focus-visible:ring-0 [&_svg]:size-3 [&_svg]:shrink-0"
                // Shift+点击用于关闭，不应先切换过去。
                onMouseDown={(event) => {
                  if (event.shiftKey) event.preventDefault();
                }}
                onClick={(event) => {
                  if (event.shiftKey) close(index);
                  // 停留在数据库概览时当前标签仍是选中态，Radix 不会触发切换。
                  else if (active && viewMode === "overview") {
                    switchTab(connId, index);
                  }
                }}
              >
                {icon}
                <span className="max-w-[150px] truncate font-mono">
                  {label}
                </span>
              </TabsTrigger>
              <button
                type="button"
                title="关闭"
                aria-label={`关闭 ${label}`}
                className="inline-flex h-4 w-4 items-center justify-center rounded-sm bg-transparent p-0 text-muted-foreground hover:bg-surface-muted hover:text-foreground ui-focus focus-visible:ring-0"
                onClick={() => close(index)}
              >
                <X className="h-2.5 w-2.5" aria-hidden="true" />
              </button>
            </div>
          );
        })}
      </ScrollTabsList>
    </Tabs>
  );
}
