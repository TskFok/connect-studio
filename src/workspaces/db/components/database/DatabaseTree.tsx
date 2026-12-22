import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownAZ,
  ArrowDownZA,
  ArrowLeft,
  Code,
  Database,
  Loader2,
  Pencil,
  Plus,
  RotateCw,
  Unplug,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { useClientReadOnly } from "../../hooks/useClientReadOnly";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { useTableDataStore } from "../../stores/tableDataStore";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { IconButton } from "../common/IconButton";
import { SearchInput } from "../common/SearchInput";
import { DatabaseCreateModal } from "./DatabaseCreateModal";
import { DatabaseEditModal } from "./DatabaseEditModal";
import { FavoriteTables } from "./FavoriteTables";
import {
  databaseNodeKey,
  ObjectTree,
  tableNodeKey,
  type ObjectTreeNode,
} from "./ObjectTree";
import { SavedSqlDropdown } from "./SavedSqlDropdown";

function sortedByName<T>(
  items: readonly T[],
  nameOf: (item: T) => string,
  order: "asc" | "desc"
): T[] {
  const sign = order === "asc" ? 1 : -1;
  return [...items].sort(
    (a, b) =>
      sign *
      nameOf(a).localeCompare(nameOf(b), undefined, { sensitivity: "base" })
  );
}

function TreePlaceholder({ children }: { children: string }) {
  return (
    <div className="flex flex-col items-center gap-3 px-4 py-8 text-center text-muted-foreground">
      <Database className="h-8 w-8" aria-hidden="true" />
      {children}
    </div>
  );
}

export function DatabaseTree() {
  const {
    activeConnection,
    activeConnections,
    activeConnId,
    disconnect,
    switchActive,
    showNewConnectionForm,
  } = useConnectionStore();
  const {
    databases,
    tables,
    selectedDatabase,
    selectedTable,
    openTabs,
    treeLoading,
    databaseSortOrder,
    tableSortOrder,
    loadDatabases,
    loadTables,
    selectDatabase,
    selectTable,
    closeTab,
    refresh,
    expandedKeys,
    setExpandedKeys,
    setDatabaseSortOrder,
    setTableSortOrder,
    openSqlTab,
  } = useDatabaseStore(
    useShallow((s) => ({
      databases: s.databases,
      tables: s.tables,
      selectedDatabase: s.selectedDatabase,
      selectedTable: s.selectedTable,
      openTabs: s.openTabs,
      treeLoading: s.treeLoading,
      databaseSortOrder: s.databaseSortOrder,
      tableSortOrder: s.tableSortOrder,
      loadDatabases: s.loadDatabases,
      loadTables: s.loadTables,
      selectDatabase: s.selectDatabase,
      selectTable: s.selectTable,
      closeTab: s.closeTab,
      refresh: s.refresh,
      expandedKeys: s.expandedKeys,
      setExpandedKeys: s.setExpandedKeys,
      setDatabaseSortOrder: s.setDatabaseSortOrder,
      setTableSortOrder: s.setTableSortOrder,
      openSqlTab: s.openSqlTab,
    }))
  );
  const removeTableFromCache = useTableDataStore((s) => s.removeTableFromCache);

  const connId = activeConnection?.connId ?? "";
  const hasCachedDatabases = useDatabaseStore(
    (s) => (s.connectionStates[connId]?.databases.length ?? 0) > 0
  );
  const clientReadOnly = useClientReadOnly();
  const capabilities = useMemo(
    () => getDatabaseCapabilities(activeConnection?.config.database_type),
    [activeConnection?.config.database_type]
  );
  const noun = capabilities.databaseObjectNoun;
  const nounLabel = noun === "schema" ? "Schema" : "数据库";
  const treeContainerRef = useRef<HTMLDivElement>(null);

  const [filter, setFilter] = useState("");
  const [contextMenu, setContextMenu] = useState<{
    database: string;
    x: number;
    y: number;
  } | null>(null);
  const [dialog, setDialog] = useState<
    { kind: "create" } | { kind: "edit"; database: string } | null
  >(null);
  const closeDialog = () => setDialog(null);

  // 切换连接后，针对原连接的菜单与弹窗不再适用。
  useEffect(() => {
    setContextMenu(null);
    setDialog(null);
  }, [connId]);

  // 连接后自动加载数据库列表（若尚无缓存）；若有默认数据库则自动选中
  const defaultDatabase = activeConnection?.config.database ?? undefined;
  useEffect(() => {
    if (connId && capabilities.tableBrowsing && !hasCachedDatabases) {
      void loadDatabases(connId, defaultDatabase);
    }
  }, [
    connId,
    capabilities.tableBrowsing,
    loadDatabases,
    defaultDatabase,
    hasCachedDatabases,
  ]);

  // 恢复会话、打开收藏等会直接展开数据库，此时补充加载它的表列表。
  // loadTables 失败时不会写入结果，记录已尝试的数据库以免反复请求；收起后可重试。
  const attemptedLoadsRef = useRef(new Set<string>());
  useEffect(() => {
    if (!connId || !capabilities.tableBrowsing || treeLoading) return;
    for (const database of databases) {
      const attempt = `${connId}\n${database}`;
      if (
        tables[database] ||
        !expandedKeys.includes(databaseNodeKey(database)) ||
        attemptedLoadsRef.current.has(attempt)
      ) {
        continue;
      }
      attemptedLoadsRef.current.add(attempt);
      void loadTables(connId, database);
    }
  }, [
    connId,
    capabilities.tableBrowsing,
    treeLoading,
    databases,
    tables,
    expandedKeys,
    loadTables,
  ]);

  const keyword = filter.trim().toLowerCase();
  const treeDatabases = useMemo(() => {
    const matches = (name: string) => name.toLowerCase().includes(keyword);
    return sortedByName(databases, (name) => name, databaseSortOrder).flatMap(
      (name) => {
        const databaseMatches = matches(name);
        const visible = databaseMatches
          ? tables[name]
          : tables[name]?.filter((table) => matches(table.name));
        if (!databaseMatches && !visible?.length) return [];
        return [
          {
            name,
            tables:
              visible &&
              sortedByName(visible, (table) => table.name, tableSortOrder),
          },
        ];
      }
    );
  }, [databases, tables, databaseSortOrder, tableSortOrder, keyword]);

  const handleToggle = (database: string, expanded: boolean) => {
    const key = databaseNodeKey(database);
    if (!expanded) attemptedLoadsRef.current.delete(`${connId}\n${database}`);
    setExpandedKeys(
      expanded
        ? [...expandedKeys, key]
        : expandedKeys.filter((item) => item !== key)
    );
  };

  const handleSelect = (
    node: ObjectTreeNode,
    { shiftKey }: { shiftKey: boolean }
  ) => {
    if (!connId) return;
    if (node.kind === "database") {
      void selectDatabase(connId, node.database);
      return;
    }
    const { database, table } = node;
    // Shift+点击已打开的表时关闭它的标签
    const openIndex = shiftKey
      ? openTabs.findIndex(
          (tab) =>
            tab.type === "table" &&
            tab.database === database &&
            tab.table === table.name
        )
      : -1;
    if (openIndex >= 0) {
      closeTab(connId, openIndex);
      removeTableFromCache(connId, database, table.name);
      return;
    }
    void selectTable(connId, database, table.name);
  };

  const connections = Object.entries(activeConnections);

  return (
    <div className="sidebar-panel db-tree-panel">
      {/* 连接切换器（多连接时显示） */}
      {connections.length > 1 ? (
        <div
          role="group"
          aria-label="切换连接"
          className="flex shrink-0 gap-3 overflow-x-auto border-0 border-b border-solid border-border px-3 pt-1"
        >
          {connections.map(([id, { config }]) => (
            <button
              key={id}
              type="button"
              aria-pressed={id === activeConnId}
              title={config.name}
              className={cn(
                "max-w-32 shrink-0 truncate border-0 border-b-2 border-solid border-transparent bg-transparent px-0 py-1.5 text-xs text-muted-foreground hover:text-foreground ui-focus",
                id === activeConnId && "border-primary text-foreground"
              )}
              onClick={() => switchActive(id)}
            >
              {config.name}
            </button>
          ))}
        </div>
      ) : null}

      {/* 连接信息头部 */}
      <div className="sidebar-head">
        <div className="sidebar-head-row">
          <h2
            className="m-0 min-w-0 flex-1 truncate text-[13.5px] font-semibold text-foreground"
            title={activeConnection?.config.name}
          >
            {activeConnection?.config.name}
          </h2>
          {capabilities.tableBrowsing ? (
            <span className="sidebar-count-badge">{databases.length}</span>
          ) : null}
          <div className="flex shrink-0 [&_button]:h-6 [&_button]:w-6">
            <IconButton
              label={`新建${noun}`}
              hint={
                !capabilities.databaseManagement
                  ? `当前数据库类型暂不支持新建${noun}`
                  : clientReadOnly
                    ? `只读连接无法新建${noun}`
                    : `新建${noun}`
              }
              disabled={
                !connId || clientReadOnly || !capabilities.databaseManagement
              }
              onClick={() => setDialog({ kind: "create" })}
            >
              <Plus />
            </IconButton>
            <DropdownMenu modal={false}>
              <DropdownMenuTrigger asChild>
                <IconButton label="排序">
                  {databaseSortOrder === "asc" && tableSortOrder === "asc" ? (
                    <ArrowDownAZ />
                  ) : (
                    <ArrowDownZA />
                  )}
                </IconButton>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end">
                {(["asc", "desc"] as const).map((order) => (
                  <DropdownMenuCheckboxItem
                    key={order}
                    checked={databaseSortOrder === order}
                    onSelect={() => setDatabaseSortOrder(order)}
                  >
                    {nounLabel} {order === "asc" ? "A→Z" : "Z→A"}
                  </DropdownMenuCheckboxItem>
                ))}
                <DropdownMenuSeparator />
                {(["asc", "desc"] as const).map((order) => (
                  <DropdownMenuCheckboxItem
                    key={order}
                    checked={tableSortOrder === order}
                    onSelect={() => setTableSortOrder(order)}
                  >
                    表 {order === "asc" ? "A→Z" : "Z→A"}
                  </DropdownMenuCheckboxItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
            <IconButton
              label="刷新"
              hint={
                capabilities.tableBrowsing
                  ? "刷新"
                  : "当前数据库类型暂不支持对象浏览"
              }
              loading={treeLoading}
              disabled={!connId || !capabilities.tableBrowsing}
              onClick={() => void refresh(connId)}
            >
              <RotateCw />
            </IconButton>
            <IconButton label="管理连接" onClick={() => showNewConnectionForm()}>
              <ArrowLeft />
            </IconButton>
            <IconButton
              label="断开连接"
              danger
              onClick={() => {
                if (connId) void disconnect(connId);
              }}
            >
              <Unplug />
            </IconButton>
          </div>
        </div>

        {capabilities.tableBrowsing ? (
          <SearchInput
            className="mt-2"
            aria-label={`筛选${nounLabel}或表`}
            placeholder={`筛选${nounLabel} / 表`}
            value={filter}
            onChange={setFilter}
          />
        ) : null}

        <div className="sidebar-quick-bar">
          <IconButton
            variant="outline"
            label="新建 SQL 标签页"
            disabled={!connId || !capabilities.sqlEditor}
            onClick={() => openSqlTab(connId)}
          >
            <Code />
          </IconButton>
          {capabilities.favoriteTables ? (
            <FavoriteTables dropdownTreeEdgeRef={treeContainerRef} />
          ) : null}
          {capabilities.savedSql ? (
            <SavedSqlDropdown dropdownTreeEdgeRef={treeContainerRef} />
          ) : null}
        </div>
      </div>

      {/* 数据库树 */}
      <div
        ref={treeContainerRef}
        className="min-h-0 flex-1 overflow-hidden py-1"
      >
        {!capabilities.tableBrowsing ? (
          <TreePlaceholder>当前数据库类型暂不支持对象浏览</TreePlaceholder>
        ) : treeDatabases.length > 0 ? (
          <ObjectTree
            label={`${nounLabel}与表`}
            databases={treeDatabases}
            expandedKeys={expandedKeys}
            selectedKey={
              !selectedDatabase
                ? null
                : selectedTable
                  ? tableNodeKey(selectedDatabase, selectedTable)
                  : databaseNodeKey(selectedDatabase)
            }
            loading={treeLoading}
            onToggle={handleToggle}
            onSelect={handleSelect}
            onDatabaseContextMenu={(database, position) =>
              setContextMenu({ database, ...position })
            }
          />
        ) : treeLoading ? (
          <div
            role="status"
            aria-label="正在加载"
            className="flex justify-center p-8 text-primary"
          >
            <Loader2 className="h-5 w-5 animate-spin" />
          </div>
        ) : (
          <TreePlaceholder>
            {keyword ? "没有匹配的对象" : "无可用数据库"}
          </TreePlaceholder>
        )}
      </div>

      {/* 数据库节点的右键菜单，以点击位置的占位元素定位 */}
      {contextMenu ? (
        <DropdownMenu
          key={`${contextMenu.x},${contextMenu.y}`}
          open
          modal={false}
          onOpenChange={(open) => {
            if (!open) setContextMenu(null);
          }}
        >
          <DropdownMenuTrigger asChild>
            <span
              aria-hidden="true"
              className="pointer-events-none fixed h-px w-px"
              style={{ left: contextMenu.x, top: contextMenu.y }}
            />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" aria-label={contextMenu.database}>
            <DropdownMenuItem
              disabled={clientReadOnly || !capabilities.databaseManagement}
              onSelect={() =>
                setDialog({ kind: "edit", database: contextMenu.database })
              }
            >
              <Pencil />
              编辑{noun}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      ) : null}

      {/* 底部统计与刷新栏 */}
      {capabilities.tableBrowsing ? (
        <div className="sidebar-foot">
          <span>
            {keyword
              ? `匹配 ${treeDatabases.length} / ${databases.length}`
              : `共 ${databases.length} 个${nounLabel}`}
          </span>
          <button
            type="button"
            className="sidebar-foot-btn"
            disabled={!connId || treeLoading}
            onClick={() => void refresh(connId)}
          >
            <RotateCw className="h-3 w-3" aria-hidden="true" />
            <span>刷新</span>
          </button>
        </div>
      ) : null}

      {dialog?.kind === "edit" ? (
        <DatabaseEditModal
          database={dialog.database}
          connId={connId}
          onClose={closeDialog}
          onSuccess={() => {
            closeDialog();
            void refresh(connId);
          }}
        />
      ) : null}
      {dialog?.kind === "create" ? (
        <DatabaseCreateModal
          connId={connId}
          onClose={closeDialog}
          onSuccess={closeDialog}
        />
      ) : null}
    </div>
  );
}
