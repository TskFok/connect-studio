// databaseStore 的状态与 action 类型，供各切片共享。
import type {
  AddColumnRequest,
  AlterColumnRequest,
  ColumnInfo,
  CreateTableRequest,
  DatabaseInfo,
  TableInfo,
  SqlExecuteResult,
} from "../../types";
import {
  type ConnectionDatabaseState,
  type OpenTabEntry,
  type OpenTableEntry,
  type SqlStatementResult,
  type TableSearchState,
  type ViewMode,
} from "../databaseStoreState";
import type { StoreApi } from "zustand";

export interface DatabaseState {
  /** 当前激活的 connId（来自 connectionStore） */
  activeConnId: string | null;
  /** 按 connId 分桶的连接状态 */
  connectionStates: Record<string, ConnectionDatabaseState>;
  /** 当前视图的数据库列表（= connectionStates[activeConnId]?.databases） */
  databases: string[];
  /** 当前视图的表列表 */
  tables: Record<string, TableInfo[]>;
  /** 当前视图的选中数据库 */
  selectedDatabase: string | null;
  /** 当前视图的选中表 */
  selectedTable: string | null;
  /** 当前表的列结构 */
  tableStructure: ColumnInfo[] | null;
  /** 当前表信息 */
  selectedTableInfo: TableInfo | null;
  /** 树加载状态 */
  treeLoading: boolean;
  /** 表结构加载状态 */
  structureLoading: boolean;
  /** 表结构加载错误 */
  structureError: string | null;
  /** 当前视图的展开节点 key */
  expandedKeys: string[];
  /** 数据库排序方式 */
  databaseSortOrder: "asc" | "desc";
  /** 表排序方式 */
  tableSortOrder: "asc" | "desc";
  /** 表内容区当前激活的 tab */
  tableContentActiveTab: string;
  /** 打开的多个表（tab 列表） */
  openTables: OpenTableEntry[];
  /** 当前激活的表 tab 索引 */
  activeTableTabIndex: number;
  /** 打开的标签页（表 + SQL） */
  openTabs: OpenTabEntry[];
  /** 当前激活的 tab 索引 */
  activeTabIndex: number;
  /** SQL 标签页内容 */
  sqlTabContents: Record<string, string>;
  sqlTabResults: ConnectionDatabaseState["sqlTabResults"];
  sqlTabExecuteNonce: Record<string, number>;
  /** SQL 标签页运行中的执行状态：id -> { executionId }（存在即执行中，切换标签不丢失） */
  sqlTabExecutions: Record<string, { executionId: string | null }>;
  /** 右侧内容区视图模式：overview=数据库概览，tab=激活标签内容 */
  viewMode: ViewMode;
  /** 按 database|table 缓存的表信息（用于 Tab 图标等） */
  tableInfos: Record<string, TableInfo>;
  /** 当前编辑的数据库信息 */
  databaseInfo: DatabaseInfo | null;
  /** 数据库信息加载状态 */
  databaseInfoLoading: boolean;

  // Actions
  loadDatabases: (
    connId: string,
    defaultDatabase?: string | null
  ) => Promise<void>;
  loadTables: (connId: string, database: string) => Promise<void>;
  selectDatabase: (connId: string, database: string) => Promise<void>;
  selectTable: (
    connId: string,
    database: string,
    table: string
  ) => Promise<void>;
  /** 打开表或切换到已打开的表（不关闭之前的表） */
  openOrSwitchToTable: (
    connId: string,
    database: string,
    table: string
  ) => Promise<void>;
  /** 仅建立并激活表标签；元数据由内容区在激活后按需加载。 */
  openTableTabs: (connId: string, entries: OpenTableEntry[]) => void;
  ensureTableMetadata: (
    connId: string,
    database: string,
    table: string
  ) => Promise<void>;
  /** 切换到指定索引的表 tab */
  switchTableTab: (connId: string, index: number) => void;
  /** 关闭指定索引的表 tab */
  closeTableTab: (connId: string, index: number) => void;
  /** 打开新的 SQL 标签页，可选传入初始 SQL 内容 */
  openSqlTab: (connId: string, initialContent?: string) => void;
  /** 切换到指定索引的 tab（表或 SQL） */
  switchTab: (connId: string, index: number) => void;
  /** 关闭指定索引的 tab */
  closeTab: (connId: string, index: number) => void;
  /** 更新 SQL 标签页内容 */
  setSqlTabContent: (connId: string, tabId: string, content: string) => void;
  /** 更新 SQL 标签页执行所用的数据库，null 表示不指定 */
  setSqlTabDatabase: (
    connId: string,
    tabId: string,
    database: string | null
  ) => void;
  /** 更新 SQL 标签页执行结果 */
  setSqlTabResult: (
    connId: string,
    tabId: string,
    result: SqlExecuteResult | null,
    error: string | null,
    executedSqlList: string[],
    statementResults?: SqlStatementResult[]
  ) => void;
  /** 切换指定 SQL 标签页当前展示的语句结果。 */
  setSqlTabActiveResult: (connId: string, tabId: string, index: number) => void;
  /** 请求指定 SQL 标签页在当前连接下一次执行编辑器内容（编辑器内防抖监听） */
  requestSqlTabExecute: (connId: string, tabId: string) => void;
  /** 原子消费仍待执行的请求，避免新挂载漏执行或重新挂载重复执行；返回是否应执行。 */
  consumeSqlTabExecute: (
    connId: string,
    tabId: string,
    nonce: number
  ) => boolean;
  /**
   * 标记 SQL 标签页的运行中执行状态。
   * execution 非空表示执行中（executionId 供取消查询使用）；传 null 表示执行结束。
   */
  setSqlTabExecution: (
    connId: string,
    tabId: string,
    execution: { executionId: string | null } | null
  ) => void;
  loadDatabaseInfo: (connId: string, database: string) => Promise<void>;
  createDatabase: (
    connId: string,
    name: string,
    characterSet: string,
    collation: string
  ) => Promise<void>;
  editDatabase: (
    connId: string,
    database: string,
    characterSet: string,
    collation: string
  ) => Promise<void>;
  renameDatabase: (
    connId: string,
    oldName: string,
    newName: string,
    characterSet: string,
    collation: string
  ) => Promise<void>;
  /** 删除数据库并清理本地打开的该库表标签与缓存 */
  dropDatabase: (connId: string, database: string) => Promise<void>;
  renameTable: (
    connId: string,
    database: string,
    oldName: string,
    newName: string
  ) => Promise<void>;
  alterTableEngine: (
    connId: string,
    database: string,
    table: string,
    engine: string
  ) => Promise<void>;
  alterColumn: (
    connId: string,
    database: string,
    table: string,
    request: AlterColumnRequest
  ) => Promise<void>;
  addColumn: (
    connId: string,
    database: string,
    table: string,
    request: AddColumnRequest
  ) => Promise<void>;
  dropColumn: (
    connId: string,
    database: string,
    table: string,
    columnName: string
  ) => Promise<void>;
  createTable: (
    connId: string,
    database: string,
    request: CreateTableRequest
  ) => Promise<void>;
  dropTable: (connId: string, database: string, table: string) => Promise<void>;
  truncateTable: (
    connId: string,
    database: string,
    table: string
  ) => Promise<void>;
  refresh: (connId: string) => Promise<void>;
  setExpandedKeys: (keys: string[]) => void;
  setDatabaseSortOrder: (order: "asc" | "desc") => void;
  setTableSortOrder: (order: "asc" | "desc") => void;
  setTableSearch: (
    connId: string,
    database: string,
    search: Partial<TableSearchState>
  ) => void;
  setTableContentActiveTab: (tab: string) => void;
  /** 切换到指定连接，恢复其缓存状态 */
  switchToConnection: (connId: string) => void;
  /** 移除连接的缓存状态（断开时调用） */
  removeConnectionState: (connId: string) => void;
  reset: () => void;
}

export type DatabaseSet = StoreApi<DatabaseState>["setState"];
export type DatabaseGet = StoreApi<DatabaseState>["getState"];
/** 按功能拆分的 store 切片：只负责 DatabaseState 中列出的那部分 action。 */
export type DatabaseSlice<K extends keyof DatabaseState> = (
  set: DatabaseSet,
  get: DatabaseGet
) => Pick<DatabaseState, K>;
