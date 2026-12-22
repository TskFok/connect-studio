import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlignJustify,
  ArrowLeftRight,
  ChevronRight,
  Clock,
  Database,
  Filter,
  Info,
  Menu,
  Pencil,
  Plus,
  RefreshCw,
  RotateCw,
  Search,
  SquareFunction,
  Table2,
  Trash2,
  X,
} from "lucide-react";
import { useShallow } from "zustand/react/shallow";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useWriteBlock } from "../../hooks/useWriteBlock";
import { useConnectionStore } from "../../stores/connectionStore";
import { useDatabaseStore } from "../../stores/databaseStore";
import { getDatabaseCapabilities } from "../../utils/databaseCapabilities";
import { filterTables } from "../../utils/databaseOverviewUtils";
import { favoriteConnectionKey } from "../../utils/favoriteConnection";
import { formatBytes } from "../../utils/formatBytes";
import { isSystemDatabase } from "../../utils/systemDatabase";
import {
  registerTableListSearchFocus,
  requestTableListSearchFocus,
} from "../../utils/tableListSearchFocus";
import {
  filterLargeIndexTables,
  summarizeTableStorage,
} from "../../utils/tableStorageStats";
import { toast } from "../../utils/toast";
import { useDbWorkspaceActive } from "../../workspaceContext";
import { DeferredFeature } from "../common/DeferredFeatureBoundary";
import { IconButton } from "../common/IconButton";
import { SearchInput } from "../common/SearchInput";
import { CreateTableModal } from "./CreateTableModal";
import { DatabaseEditModal } from "./DatabaseEditModal";
import { DatabaseSqlFileActions } from "./DatabaseSqlFileActions";
import { SessionInfoDialog, sessionLabels } from "./SessionInfoDialog";
import { TableInspectorDrawer } from "./TableInspectorDrawer";
import { TableList } from "./TableList";

const loadRoutineList = () =>
  import("./RoutineList").then((module) => ({ default: module.RoutineList }));
const loadEventList = () =>
  import("./EventList").then((module) => ({ default: module.EventList }));
const loadDataTaskPanel = () =>
  import("../dataTasks/DataTaskPanel").then((module) => ({
    default: module.DataTaskPanel,
  }));

type OverviewTab = "tables" | "routines" | "events";

const TYPE_FILTERS = [
  { value: "all", label: "全部" },
  { value: "TABLE", label: "表" },
  { value: "VIEW", label: "视图" },
] as const;

const IS_MAC =
  typeof navigator !== "undefined" && navigator.platform.includes("Mac");

/** 出现次数最多的存储引擎。 */
function findPrimaryEngine(
  tables: readonly { engine: string | null }[]
): string | null {
  const counts = new Map<string, number>();
  let best: string | null = null;
  for (const { engine } of tables) {
    if (!engine) continue;
    const count = (counts.get(engine) ?? 0) + 1;
    counts.set(engine, count);
    if (best === null || count > counts.get(best)!) best = engine;
  }
  return best;
}

export function DatabaseOverview() {
  const {
    selectedDatabase,
    tables,
    treeLoading,
    loadTables,
    selectTable,
    setTableContentActiveTab,
    createTable,
    dropDatabase,
    refresh,
  } = useDatabaseStore(
    useShallow((s) => ({
      selectedDatabase: s.selectedDatabase,
      tables: s.tables,
      treeLoading: s.treeLoading,
      loadTables: s.loadTables,
      selectTable: s.selectTable,
      setTableContentActiveTab: s.setTableContentActiveTab,
      createTable: s.createTable,
      dropDatabase: s.dropDatabase,
      refresh: s.refresh,
    }))
  );
  const activeConnection = useConnectionStore((s) => s.activeConnection);
  const connId = activeConnection?.connId ?? "";
  const savedConnectionId = activeConnection?.config.id;
  const databaseType = activeConnection?.config.database_type;
  const capabilities = useMemo(
    () => getDatabaseCapabilities(databaseType),
    [databaseType]
  );
  const noun = capabilities.databaseObjectNoun;
  const systemDb = selectedDatabase
    ? isSystemDatabase(selectedDatabase)
    : false;
  const { writeBlocked, blockedHint } = useWriteBlock(
    connId,
    selectedDatabase ?? "",
    databaseType
  );

  const [tableExportTarget, setTableExportTarget] = useState<{
    connId: string;
    database: string;
    table: string;
  } | null>(null);
  const [dataTaskOpen, setDataTaskOpen] = useState(false);
  const [dataTaskKind, setDataTaskKind] = useState<"row_sync" | "transfer">(
    "row_sync"
  );
  const [createModalOpen, setCreateModalOpen] = useState(false);
  const [editDbModalOpen, setEditDbModalOpen] = useState(false);
  const [dropConfirmOpen, setDropConfirmOpen] = useState(false);
  const [sessionInfoOpen, setSessionInfoOpen] = useState(false);

  // 搜索状态保存在连接缓存中，打开数据表导致概览卸载后仍可恢复。
  const { searchVisible, searchKeyword, setTableSearch } = useDatabaseStore(
    useShallow((s) => {
      const search = selectedDatabase
        ? s.connectionStates[connId]?.tableSearchByDatabase?.[selectedDatabase]
        : undefined;
      return {
        searchVisible: search?.visible ?? false,
        searchKeyword: search?.keyword ?? "",
        setTableSearch: s.setTableSearch,
      };
    })
  );
  const updateSearch = useCallback(
    (search: { visible?: boolean; keyword?: string }) => {
      if (connId && selectedDatabase) {
        setTableSearch(connId, selectedDatabase, search);
      }
    },
    [connId, selectedDatabase, setTableSearch]
  );
  const closeSearch = useCallback(
    () => updateSearch({ visible: false, keyword: "" }),
    [updateSearch]
  );
  const searchInputRef = useRef<HTMLInputElement>(null);

  const [largeIndexOnly, setLargeIndexOnly] = useState(false);
  const [typeFilter, setTypeFilter] =
    useState<(typeof TYPE_FILTERS)[number]["value"]>("all");
  const [compact, setCompact] = useState(false);
  const [inspectedTableName, setInspectedTableName] = useState<string | null>(
    null
  );
  const closeInspector = useCallback(() => setInspectedTableName(null), []);
  const [activeTab, setActiveTab] = useState<OverviewTab>("tables");
  const showTables = () => setActiveTab("tables");

  // 切换数据库时重置快速预览、类型筛选与针对原数据库的弹窗
  useEffect(() => {
    setInspectedTableName(null);
    setTypeFilter("all");
    setDropConfirmOpen(false);
    setCreateModalOpen(false);
    setEditDbModalOpen(false);
  }, [connId, selectedDatabase]);

  // 通过关闭最后一个标签页等路径进入数据库概览且表列表尚未缓存时，自动拉取表列表
  const autoLoadTablesAttemptedRef = useRef<string | null>(null);
  useEffect(() => {
    if (!connId || !selectedDatabase || !capabilities.tableBrowsing) return;
    if (tables[selectedDatabase] !== undefined) {
      autoLoadTablesAttemptedRef.current = null;
      return;
    }
    if (useDatabaseStore.getState().treeLoading) return;
    const attemptKey = `${connId}|${selectedDatabase}`;
    if (autoLoadTablesAttemptedRef.current === attemptKey) return;
    autoLoadTablesAttemptedRef.current = attemptKey;
    void loadTables(connId, selectedDatabase);
  }, [
    connId,
    selectedDatabase,
    capabilities.tableBrowsing,
    tables,
    loadTables,
  ]);

  useEffect(() => {
    return registerTableListSearchFocus(() => {
      const selectSearch = () => {
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
      };
      if (searchInputRef.current) {
        selectSearch();
      } else {
        setTimeout(selectSearch, 50);
      }
    });
  }, []);

  const openSearch = useCallback(() => {
    updateSearch({ visible: true });
    requestTableListSearchFocus();
  }, [updateSearch]);

  const workspaceActive = useDbWorkspaceActive();

  // Cmd/Ctrl+F 打开搜索并选中已有内容, Escape 关闭
  useEffect(() => {
    if (!workspaceActive) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        openSearch();
      }
      // 弹窗、菜单等已处理的 Escape 不再连带关闭搜索。
      if (e.key === "Escape" && searchVisible && !e.defaultPrevented) {
        closeSearch();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [searchVisible, openSearch, closeSearch, workspaceActive]);

  const tableList = useMemo(
    () => (selectedDatabase ? (tables[selectedDatabase] ?? []) : []),
    [selectedDatabase, tables]
  );
  const storageSummary = useMemo(
    () => summarizeTableStorage(tableList),
    [tableList]
  );
  const primaryEngine = useMemo(
    () => findPrimaryEngine(tableList),
    [tableList]
  );
  const inspectedTable = tableList.find(
    (table) => table.name === inspectedTableName
  );
  const filteredList = useMemo(() => {
    const matched = filterTables(tableList, searchKeyword).filter(
      ({ table_type }) =>
        typeFilter === "all" || (table_type === "VIEW") === (typeFilter === "VIEW")
    );
    return largeIndexOnly ? filterLargeIndexTables(matched) : matched;
  }, [tableList, searchKeyword, typeFilter, largeIndexOnly]);
  const filtering =
    searchKeyword.trim() !== "" || largeIndexOnly || typeFilter !== "all";

  if (!selectedDatabase) return null;

  const openDataTask = (kind: "row_sync" | "transfer") => {
    setDataTaskKind(kind);
    setDataTaskOpen(true);
  };

  const exportTable = (table: string) =>
    setTableExportTarget({ connId, database: selectedDatabase, table });

  const handleDropDatabase = async () => {
    setDropConfirmOpen(false);
    const blocked = blockedHint(`删除${noun}`);
    if (blocked) {
      toast.warning(blocked);
      return;
    }
    try {
      await dropDatabase(connId, selectedDatabase);
      toast.success(`${noun}「${selectedDatabase}」已删除`);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    }
  };

  const listHeading = (description: string) => (
    <div className="mb-2.5 flex shrink-0 items-center gap-2">
      <Database className="h-4 w-4 text-primary" aria-hidden="true" />
      <h2 className="m-0 text-base font-semibold">{selectedDatabase}</h2>
      <span className="text-muted-foreground">{description}</span>
    </div>
  );

  const tabContentClass =
    "mt-0 flex min-h-0 flex-1 flex-col overflow-hidden data-[state=inactive]:hidden";

  return (
    <div className="overview-root">
      <Tabs
        value={activeTab}
        onValueChange={(tab) => setActiveTab(tab as OverviewTab)}
        className="flex min-h-0 flex-1 flex-col"
      >
        <div className="shrink-0 border-0 border-b border-solid border-border px-4 py-2">
          <TabsList
            aria-label="概览内容"
            className="h-[var(--cs-control-md)] gap-0.5 p-0.5 [&_[data-state=active]_svg]:text-primary [&_button]:h-full [&_button]:gap-1.5 [&_button]:py-0 [&_button]:text-xs"
          >
            <TabsTrigger value="tables">
              <Table2 className="h-3.5 w-3.5" aria-hidden="true" />表
              <span className="overview-tab-count">{tableList.length}</span>
            </TabsTrigger>
            {capabilities.routineManagement ? (
              <TabsTrigger value="routines">
                <SquareFunction className="h-3.5 w-3.5" aria-hidden="true" />
                例程
              </TabsTrigger>
            ) : null}
            {capabilities.eventManagement ? (
              <TabsTrigger value="events">
                <Clock className="h-3.5 w-3.5" aria-hidden="true" />
                事件
              </TabsTrigger>
            ) : null}
          </TabsList>
        </div>

        <TabsContent value="tables" forceMount className={tabContentClass}>
          {/* 对象标题与主操作栏 */}
          <div className="obj-head">
            <div className="obj-title">
              <div className="obj-icon">
                <Database className="h-4 w-4" aria-hidden="true" />
              </div>
              <div className="obj-name">
                <div className="obj-crumb">
                  {activeConnection?.config.name ? (
                    <>
                      <span className="obj-crumb-mono">
                        {activeConnection.config.name}
                      </span>
                      <ChevronRight className="h-2.5 w-2.5" aria-hidden="true" />
                    </>
                  ) : null}
                  <span>{noun === "schema" ? "Schema" : "数据库"}</span>
                </div>
                <h1 className="obj-heading" title={selectedDatabase}>
                  {selectedDatabase}
                </h1>
              </div>
            </div>

            <div className="obj-actions">
              <Button
                variant="outline"
                size="compact-sm"
                disabled={!savedConnectionId}
                onClick={() => openDataTask("row_sync")}
              >
                <RefreshCw />
                数据同步
              </Button>
              <Button
                variant="outline"
                size="compact-sm"
                disabled={!savedConnectionId}
                onClick={() => openDataTask("transfer")}
              >
                <ArrowLeftRight />
                数据传输
              </Button>
              {capabilities.sqlFileImportExport ? (
                <DatabaseSqlFileActions
                  connId={connId}
                  database={selectedDatabase}
                  disabled={!connId || writeBlocked}
                  exportTable={
                    tableExportTarget?.connId === connId &&
                    tableExportTarget.database === selectedDatabase
                      ? tableExportTarget.table
                      : undefined
                  }
                  onCloseTableExport={() => setTableExportTarget(null)}
                />
              ) : null}
              <IconButton
                variant="outline"
                label="会话信息"
                hint={sessionLabels(databaseType).summary}
                disabled={!connId}
                onClick={() => setSessionInfoOpen(true)}
              >
                <Info />
              </IconButton>
              {capabilities.databaseManagement ? (
                <>
                  <IconButton
                    variant="outline"
                    label={`编辑${noun}`}
                    hint={
                      !connId
                        ? "请先连接"
                        : (blockedHint(`修改${noun}属性`) ??
                          (capabilities.charsetAndCollation
                            ? `编辑${noun}（名称、字符集）`
                            : `编辑${noun}（仅名称）`))
                    }
                    disabled={!connId || writeBlocked}
                    onClick={() => setEditDbModalOpen(true)}
                  >
                    <Pencil />
                  </IconButton>
                  <IconButton
                    variant="outline"
                    label={`删除${noun}`}
                    hint={
                      systemDb
                        ? `系统${noun}不可删除`
                        : !connId
                          ? "请先连接"
                          : (blockedHint(`删除${noun}`) ?? `删除当前${noun}`)
                    }
                    danger
                    disabled={!connId || systemDb || writeBlocked}
                    onClick={() => setDropConfirmOpen(true)}
                  >
                    <Trash2 />
                  </IconButton>
                </>
              ) : null}
              {capabilities.schemaManagement ? (
                <span className="inline-flex" title={blockedHint("新建表")}>
                  <Button
                    size="compact-sm"
                    disabled={writeBlocked}
                    onClick={() => setCreateModalOpen(true)}
                  >
                    <Plus />
                    新建表
                  </Button>
                </span>
              ) : null}
            </div>
          </div>

          {/* 统计指标条 */}
          <div className="stats-strip">
            <div className="stat-pill">
              <span className="stat-pill-dot" />
              <span>表 / 视图</span>
              <b>
                {filtering
                  ? `${filteredList.length} / ${tableList.length}`
                  : tableList.length}
              </b>
            </div>
            <div className="stat-pill">
              <span>数据合计</span>
              <b>{formatBytes(storageSummary.totalDataLength)}</b>
            </div>
            <div className="stat-pill">
              <span>索引合计</span>
              <b>{formatBytes(storageSummary.totalIndexLength)}</b>
            </div>
            <div className="stat-pill">
              <span>总占用</span>
              <b>{formatBytes(storageSummary.totalSize)}</b>
            </div>
            {primaryEngine ? (
              <div className="stat-pill">
                <span>引擎</span>
                <b>{primaryEngine}</b>
              </div>
            ) : null}
          </div>

          {/* 筛选与密度工具栏 */}
          <div className="overview-toolbar">
            {searchVisible ? (
              <div className="overview-search-input-wrap">
                <SearchInput
                  ref={searchInputRef}
                  aria-label="搜索表名或注释"
                  placeholder="搜索表名或注释..."
                  value={searchKeyword}
                  onChange={(keyword) => updateSearch({ keyword })}
                />
                <IconButton label="关闭搜索" onClick={closeSearch}>
                  <X />
                </IconButton>
              </div>
            ) : (
              <button
                type="button"
                className="overview-search-trigger"
                onClick={openSearch}
              >
                <Search className="h-3.5 w-3.5" aria-hidden="true" />
                <span>搜索表名...</span>
                <span className="app-cmdk-kbd">
                  {IS_MAC ? "⌘F" : "Ctrl F"}
                </span>
              </button>
            )}

            <div className="overview-chips">
              {TYPE_FILTERS.map(({ value, label }) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={typeFilter === value}
                  className={`filter-chip${typeFilter === value ? " on" : ""}`}
                  onClick={() => setTypeFilter(value)}
                >
                  <span className="filter-chip-k">类型</span>
                  <span>{label}</span>
                </button>
              ))}
              <button
                type="button"
                aria-pressed={largeIndexOnly}
                title="仅显示索引容量偏大或索引超过数据容量的表"
                className={`filter-chip${largeIndexOnly ? " on" : ""}`}
                onClick={() => setLargeIndexOnly((only) => !only)}
              >
                <Filter className="h-3 w-3" aria-hidden="true" />
                <span>大索引</span>
              </button>
            </div>

            <div className="overview-toolbar-right">
              <div className="density-seg" role="group" aria-label="行高密度">
                <button
                  type="button"
                  className={compact ? "" : "active"}
                  aria-label="标准行高"
                  aria-pressed={!compact}
                  title="标准行高"
                  onClick={() => setCompact(false)}
                >
                  <Menu className="h-3.5 w-3.5" aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className={compact ? "active" : ""}
                  aria-label="紧凑行高"
                  aria-pressed={compact}
                  title="紧凑行高"
                  onClick={() => setCompact(true)}
                >
                  <AlignJustify className="h-3.5 w-3.5" aria-hidden="true" />
                </button>
              </div>
              <IconButton
                variant="outline"
                label="刷新列表"
                loading={treeLoading}
                disabled={!connId}
                onClick={() => void refresh(connId)}
              >
                <RotateCw />
              </IconButton>
            </div>
          </div>

          {/* 表格主体 + 右侧快速详情 */}
          <div className="overview-split">
            <div className="overview-grid-pane">
              <TableList
                connId={connId}
                database={selectedDatabase}
                databaseType={databaseType}
                capabilities={capabilities}
                favoriteConnectionId={
                  activeConnection
                    ? favoriteConnectionKey(activeConnection.config)
                    : ""
                }
                writeBlocked={writeBlocked}
                blockedHint={blockedHint}
                tables={filteredList}
                loading={treeLoading && tableList.length === 0}
                emptyText={
                  tableList.length > 0
                    ? "没有匹配的表"
                    : `该${noun === "schema" ? " schema " : "数据库"}中没有表`
                }
                compact={compact}
                inspectedTable={inspectedTableName}
                onInspect={setInspectedTableName}
                onExport={exportTable}
              />
            </div>

            {inspectedTable ? (
              <TableInspectorDrawer
                connId={connId}
                database={selectedDatabase}
                table={inspectedTable}
                canExportSql={capabilities.sqlFileImportExport}
                canViewIndexes={capabilities.indexManagement}
                canViewDdl={
                  capabilities.schemaManagement && databaseType !== "sqlserver"
                }
                onClose={closeInspector}
                onOpenData={(tableName) => {
                  setTableContentActiveTab("data");
                  void selectTable(connId, selectedDatabase, tableName);
                }}
                onOpenStructure={(tableName) => {
                  setTableContentActiveTab("structure");
                  void selectTable(connId, selectedDatabase, tableName);
                }}
                onExportSql={exportTable}
              />
            ) : null}
          </div>
        </TabsContent>

        {/* 切走后保留实例，切回时不必重新加载 */}
        {capabilities.routineManagement ? (
          <TabsContent
            value="routines"
            forceMount
            className={`${tabContentClass} px-4 py-3.5`}
          >
            {listHeading("存储过程与函数")}
            <DeferredFeature
              active={activeTab === "routines"}
              loader={loadRoutineList}
              onClose={showTables}
            >
              {(Feature) => <Feature />}
            </DeferredFeature>
          </TabsContent>
        ) : null}
        {capabilities.eventManagement ? (
          <TabsContent
            value="events"
            forceMount
            className={`${tabContentClass} px-4 py-3.5`}
          >
            {listHeading("定时事件（EVENT）")}
            <DeferredFeature
              active={activeTab === "events"}
              loader={loadEventList}
              onClose={showTables}
            >
              {(Feature) => <Feature />}
            </DeferredFeature>
          </TabsContent>
        ) : null}
      </Tabs>

      {sessionInfoOpen ? (
        <SessionInfoDialog
          connId={connId}
          database={selectedDatabase}
          databaseType={databaseType}
          onClose={() => setSessionInfoOpen(false)}
        />
      ) : null}
      {dropConfirmOpen ? (
        <ConfirmDialog
          open
          title={`删除${noun}`}
          confirmLabel="删除"
          destructive
          onConfirm={() => void handleDropDatabase()}
          onCancel={() => setDropConfirmOpen(false)}
        >
          确定删除{noun}「{selectedDatabase}
          」吗？将删除其中所有表与数据，且不可恢复。
        </ConfirmDialog>
      ) : null}
      <DeferredFeature
        active={dataTaskOpen}
        loader={loadDataTaskPanel}
        onClose={() => setDataTaskOpen(false)}
        modal
      >
        {(Feature) => (
          <Feature
            open={dataTaskOpen}
            kind={dataTaskKind}
            seed={{
              source: {
                saved_connection_id: savedConnectionId ?? "",
                database: selectedDatabase,
              },
            }}
            onClose={() => setDataTaskOpen(false)}
          />
        )}
      </DeferredFeature>
      {createModalOpen ? (
        <CreateTableModal
          onCancel={() => setCreateModalOpen(false)}
          onSuccess={() => {
            setCreateModalOpen(false);
            toast.success("表创建成功");
          }}
          connId={connId}
          database={selectedDatabase}
          onCreateTable={createTable}
        />
      ) : null}
      {editDbModalOpen ? (
        <DatabaseEditModal
          database={selectedDatabase}
          connId={connId}
          onClose={() => setEditDbModalOpen(false)}
          onSuccess={() => {
            setEditDbModalOpen(false);
            void refresh(connId);
          }}
        />
      ) : null}
    </div>
  );
}
