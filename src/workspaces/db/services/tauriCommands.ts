import { Channel } from "@tauri-apps/api/core";
import {
  commands,
  type DbConnectionChange,
  type DbSaveConnectionResult,
  type SqlScriptSummary,
  type Value,
} from "../../../ipc/bindings";
import {
  getMetadataRequestGeneration,
  invalidateMetadataRequestScope,
  invalidateSqlCompletion,
  subscribeSqlCompletionInvalidation,
} from "../utils/sqlCompletionInvalidation";
import type {
  ConnectionConfig,
  ConnectionGroup,
  ConnectionInput,
  TestResult,
  DatabaseInfo,
  DatabaseTableList,
  DatabaseType,
  TableInfo,
  ColumnInfo,
  QueryResult,
  TablePageNavigation,
  TablePageResult,
  SqlExecuteResult,
  SqlCompletionMetadata,
  SessionInfo,
  RuntimeInfo,
  ImportSqlFileResult,
  PreviewSqlFileImportResult,
  ExportSqlFileResult,
  IndexInfo,
  CreateIndexRequest,
  TriggerInfo,
  CreateTriggerRequest,
  AlterColumnRequest,
  AddColumnRequest,
  CreateTableRequest,
  ForeignKeyInfo,
  SqlCompletionForeignKeyResult,
  AddForeignKeyRequest,
  RoutineInfo,
  EventInfo,
  DatabaseCompareEndpointRequest,
  DatabaseCompareResult,
  DatabaseSyncRequest,
  DatabaseSyncPreview,
  ExecuteDatabaseSyncRequest,
  DatabaseSyncExecutionResult,
  TerminalSshHostSummary,
} from "../types";

/** 单元格值来自查询结果的 JSON，原样回传给后端；这里只收窄静态类型。 */
type CellValues = Record<string, unknown>;
const cells = (values: CellValues) => values as Record<string, Value>;

function isNonTauriBrowserPreview(): boolean {
  if (typeof window === "undefined") return false;
  if (typeof process !== "undefined" && process.env?.VITEST) return false;
  return !("__TAURI_INTERNALS__" in window);
}

type SessionInfoCacheEntry = {
  value: SessionInfo;
  expiresAt: number;
};

const SESSION_INFO_CACHE_TTL_MS = 30_000;
const sessionInfoCache = new Map<string, SessionInfoCacheEntry>();
const sessionInfoInflight = new Map<string, Promise<SessionInfo>>();

function sessionInfoCacheKey(connId: string, database: string | null): string {
  return `${connId}::${database ?? ""}`;
}

/**
 * 读取终端工作台已保存的 SSH 主机摘要（不含明文密码/私钥口令）
 */
export async function listTerminalSshHosts(): Promise<TerminalSshHostSummary[]> {
  if (isNonTauriBrowserPreview()) return [];
  return commands.listConnectionSummaries();
}

/**
 * 测试数据库连接；保留的凭据由后端从已保存的配置中读取
 */
export async function testConnection(
  config: ConnectionInput
): Promise<TestResult> {
  return commands.dbTestConnection(config);
}

/**
 * 按已保存连接的 ID 建立数据库连接，返回运行时连接 ID 与所用的配置
 */
export async function connect(
  id: string
): Promise<{ connId: string; config: ConnectionConfig }> {
  const opened = await commands.connect(id);
  return { connId: opened.conn_id, config: opened.config as ConnectionConfig };
}

/** 将 UTF-8 文本写入用户选择的绝对路径 */
export async function writeTextFile(
  path: string,
  contents: string
): Promise<void> {
  await commands.writeTextFile(path, contents);
}

/** 通过 JSON 登记原始路径，返回一次性写入 ID；此时不创建文件。 */
export function prepareBinaryExport(path: string): Promise<string> {
  return commands.prepareBinaryExport(path);
}

/** 原始二进制请求体，头部只传 ASCII ID，避免路径编码和 Base64 副本。 */
export async function writeBinaryExport(
  exportId: string,
  bytes: ArrayBuffer
): Promise<void> {
  await commands.writeBinaryExport(bytes, {
    headers: { "x-db-connect-export-id": exportId },
  });
}

export async function cancelBinaryExport(exportId: string): Promise<void> {
  await commands.cancelBinaryExport(exportId);
}

export interface ReconnectResult {
  /** 已保存的配置；有差异而未重连时尚未生效 */
  config: ConnectionConfig;
  change: DbConnectionChange;
  reconnected: boolean;
}

/**
 * 已保存的配置有变化时重建连接并保留连接 ID；失败时原连接继续可用。
 * 新配置指向另一个数据库时，仅在 `allowTargetChange` 为 true 时重连。
 */
export async function reconnect(
  connId: string,
  allowTargetChange: boolean
): Promise<ReconnectResult> {
  const result = await commands.reconnect(connId, allowTargetChange);
  return { ...result, config: result.config as ConnectionConfig };
}

/**
 * 断开数据库连接
 */
export async function disconnect(connId: string): Promise<void> {
  await commands.disconnect(connId);
}

/**
 * 探测连接是否仍然可用（带超时，SELECT 1）。
 * 用于屏幕休眠 / 网络切换后恢复时检查连接是否已被对端掐断。
 * @returns true 表示存活；false 表示已失效或不存在
 */
export async function pingConnection(connId: string): Promise<boolean> {
  return commands.pingConnection(connId);
}

/**
 * 强制清理连接（不报错地移除底层资源）。
 * 用于连接已被对端 / 中间设备 / 系统休眠掐断、常规 disconnect 可能卡住的场景。
 */
export async function forceDisconnect(connId: string): Promise<void> {
  await commands.forceDisconnect(connId);
}

/**
 * 获取当前运行时信息（OS / WebKit 版本）
 */
export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (isNonTauriBrowserPreview()) {
    return {
      os_name: typeof navigator !== "undefined" ? navigator.platform || "browser" : "browser",
      os_version: "preview",
      webkit_version: null,
      arch: "unknown",
    };
  }
  return commands.getRuntimeInfo();
}

/**
 * 检查空闲超时并断开连接，减少凭据驻留时间
 * @returns true 表示已因空闲超时断开，false 表示未超时
 */
export async function checkIdleDisconnect(
  connId: string,
  idleTimeoutSecs: number
): Promise<boolean> {
  return commands.checkIdleDisconnect(connId, idleTimeoutSecs);
}

/**
 * 保存连接配置，返回连接 ID；不带 ID 时新建
 */
export async function saveConnection(
  config: ConnectionInput
): Promise<DbSaveConnectionResult> {
  return commands.dbSaveConnection(config);
}

/**
 * 获取所有已保存的连接配置（凭据只有是否已保存）
 */
export async function listSavedConnections(): Promise<ConnectionConfig[]> {
  if (isNonTauriBrowserPreview()) return [];
  // 后端对未设置的可选字段返回 null，前端类型用可选字段表示，二者在使用处等价。
  return (await commands.listSavedConnections()) as ConnectionConfig[];
}

/** 使用已保存连接临时加载可对比的数据库/schema */
export async function listCompareDatabases(
  savedConnectionId: string
): Promise<string[]> {
  return commands.listCompareDatabases(savedConnectionId);
}

/** 对比两个已保存连接的指定数据库/schema */
export async function compareDatabases(
  source: DatabaseCompareEndpointRequest,
  target: DatabaseCompareEndpointRequest
): Promise<DatabaseCompareResult> {
  // changed_fields 在 Rust 中为 String，取值固定为 ColumnChangedField。
  return (await commands.compareDatabases(source, target)) as DatabaseCompareResult;
}

/** 生成数据库结构同步预览计划 */
export const previewDatabaseSync = (request: DatabaseSyncRequest): Promise<DatabaseSyncPreview> =>
  commands.previewDatabaseSync(request);

/** 按后端重新校验后的计划执行数据库结构同步 */
export const executeDatabaseSync = (input: ExecuteDatabaseSyncRequest): Promise<DatabaseSyncExecutionResult> =>
  commands.executeDatabaseSync(input) as Promise<DatabaseSyncExecutionResult>;

/** 获取连接分组 */
export async function listConnectionGroups(): Promise<ConnectionGroup[]> {
  if (isNonTauriBrowserPreview()) return [];
  return commands.listConnectionGroups();
}

/** 创建连接分组 */
export async function createConnectionGroup(
  name: string
): Promise<ConnectionGroup> {
  return commands.createConnectionGroup(name);
}

/** 重命名连接分组 */
export async function renameConnectionGroup(
  id: string,
  name: string
): Promise<void> {
  await commands.renameConnectionGroup(id, name);
}

/** 删除连接分组；组内连接回到未分组 */
export async function deleteConnectionGroup(id: string): Promise<void> {
  await commands.deleteConnectionGroup(id);
}

/** 设置连接分组折叠状态 */
export async function setConnectionGroupCollapsed(
  id: string,
  collapsed: boolean
): Promise<void> {
  await commands.setConnectionGroupCollapsed(id, collapsed);
}

/** 按指定顺序重新排列连接分组 */
export async function reorderConnectionGroups(ids: string[]): Promise<void> {
  await commands.reorderConnectionGroups(ids);
}

/** 移动连接到分组并保存新的全局连接顺序 */
export async function moveConnectionToGroup(
  connectionId: string,
  groupId: string | null,
  orderedIds: string[]
): Promise<void> {
  await commands.moveConnectionToGroup(connectionId, groupId, orderedIds);
}

/**
 * 删除已保存的连接配置
 */
export async function deleteSavedConnection(id: string): Promise<void> {
  await commands.deleteSavedConnection(id);
}

/**
 * 按指定顺序重新排列连接（自定义显示顺序）
 */
export async function reorderConnections(ids: string[]): Promise<void> {
  await commands.dbReorderConnections(ids);
}

// ==================== 应用偏好（列设置等） ====================

/**
 * 获取表列设置（持久化到 Rust 端文件，关闭程序后仍保留）
 */
export async function getTableColumnSettings(): Promise<string | null> {
  if (isNonTauriBrowserPreview()) return null;
  return commands.getTableColumnSettings();
}

/**
 * 保存表列设置
 */
export async function saveTableColumnSettings(value: string): Promise<void> {
  await commands.saveTableColumnSettings(value);
}

/**
 * 删除表列设置（用于 clearStorage）
 */
export async function deleteTableColumnSettings(): Promise<void> {
  await commands.deleteTableColumnSettings();
}

// ==================== 数据库浏览 ====================

/**
 * 获取数据库列表
 */
export async function listDatabases(connId: string): Promise<string[]> {
  return commands.listDatabases(connId);
}

/**
 * 获取数据库信息 (字符集/排序规则)
 */
export async function getDatabaseInfo(
  connId: string,
  database: string
): Promise<DatabaseInfo> {
  return commands.getDatabaseInfo(connId, database);
}

/**
 * 修改数据库字符集和排序规则
 */
export async function alterDatabaseCharset(
  connId: string,
  database: string,
  characterSet: string,
  collation: string
): Promise<void> {
  await commands.alterDatabaseCharset(connId, database, characterSet, collation);
}

/**
 * 创建数据库（指定字符集和排序规则）
 */
export async function createDatabase(
  connId: string,
  name: string,
  characterSet: string,
  collation: string
): Promise<void> {
  await commands.createDatabase(connId, name, characterSet, collation);
}

/**
 * 删除数据库（不可恢复；服务端拒绝系统库）
 */
export async function dropDatabase(
  connId: string,
  database: string
): Promise<void> {
  await commands.dropDatabase(connId, database);
}

/**
 * 重命名数据库 (创建新库 -> 迁移表 -> 删除旧库)
 */
export async function renameDatabase(
  connId: string,
  oldName: string,
  newName: string,
  characterSet: string,
  collation: string
): Promise<void> {
  await commands.renameDatabase(connId, oldName, newName, characterSet, collation);
}

/**
 * 重命名表
 */
export async function renameTable(
  connId: string,
  database: string,
  oldName: string,
  newName: string
): Promise<void> {
  await commands.renameTable(connId, database, oldName, newName);
}

/**
 * 修改表引擎
 */
export async function alterTableEngine(
  connId: string,
  database: string,
  table: string,
  engine: string
): Promise<void> {
  await commands.alterTableEngine(connId, database, table, engine);
}

/**
 * 获取表的主键列信息
 */
export async function getPrimaryKeys(
  connId: string,
  database: string,
  table: string
): Promise<string[]> {
  return commands.getPrimaryKeys(connId, database, table);
}

/**
 * 修改列定义
 */
export async function alterColumn(
  connId: string,
  database: string,
  table: string,
  request: AlterColumnRequest
): Promise<void> {
  await commands.alterColumn(connId, database, table, request);
}

/**
 * 新增列
 */
export async function addColumn(
  connId: string,
  database: string,
  table: string,
  request: AddColumnRequest
): Promise<void> {
  await commands.addColumn(connId, database, table, request);
}

/** 仅生成新增列 SQL，不执行 DDL。 */
export async function previewAddColumn(
  connId: string,
  database: string,
  table: string,
  request: AddColumnRequest
): Promise<string[]> {
  return commands.previewAddColumn(connId, database, table, request);
}

/** 读取当前元数据，预览修改列及主键的完整 SQL。 */
export async function previewAlterColumn(
  connId: string,
  database: string,
  table: string,
  request: AlterColumnRequest
): Promise<string[]> {
  return commands.previewAlterColumn(connId, database, table, request);
}

/** 预览表重命名与引擎调整；engine 为 null 时不修改引擎。 */
export async function previewTableProperties(
  connId: string,
  database: string,
  table: string,
  newName: string,
  engine: string | null
): Promise<string[]> {
  return commands.previewTableProperties(connId, database, table, newName, engine);
}

/** 仅生成新建表 SQL，不执行 DDL。 */
export async function previewCreateTable(
  connId: string,
  database: string,
  request: CreateTableRequest
): Promise<string[]> {
  return commands.previewCreateTable(connId, database, request);
}

/**
 * 新建表
 */
export async function createTable(
  connId: string,
  database: string,
  request: CreateTableRequest
): Promise<void> {
  await commands.createTable(connId, database, request);
}

/**
 * 删除表
 */
export async function dropTable(
  connId: string,
  database: string,
  table: string
): Promise<void> {
  await commands.dropTable(connId, database, table);
}

/**
 * 清空表（TRUNCATE TABLE）
 */
export async function truncateTable(
  connId: string,
  database: string,
  table: string
): Promise<void> {
  await commands.truncateTable(connId, database, table);
}

/**
 * 删除列
 */
export async function dropColumn(
  connId: string,
  database: string,
  table: string,
  columnName: string
): Promise<void> {
  await commands.dropColumn(connId, database, table, columnName);
}

/**
 * 获取指定数据库的表列表
 */
type MetadataRequest = {
  connId: string;
  databases: string[];
  promise: Promise<DatabaseTableList[]>;
};
const metadataRequests = new Map<string, MetadataRequest>();

function clearMetadataRequests(connId: string, database?: string): void {
  for (const [key, request] of metadataRequests) {
    if (
      request.connId === connId &&
      (database === undefined || request.databases.includes(database))
    ) {
      metadataRequests.delete(key);
    }
  }
}

subscribeSqlCompletionInvalidation((event) =>
  clearMetadataRequests(event.connId, event.database ?? undefined)
);

export function invalidateMetadataRequests(
  connId: string,
  database?: string
): void {
  invalidateMetadataRequestScope(connId, database);
  clearMetadataRequests(connId, database);
}

export async function invalidateTableMetadataCache(
  connId: string,
  database?: string,
  table?: string
): Promise<void> {
  invalidateMetadataRequests(connId, database);
  await commands.invalidateTableMetadataCache(connId, database ?? null, table ?? null);
}

export async function listTablesBatch(
  connId: string,
  databases: string[]
): Promise<DatabaseTableList[]> {
  const requested = [...new Set(databases)];
  if (requested.length === 0) return [];
  if (requested.length > 256) throw new Error("一次最多读取 256 个数据库目录");
  const normalized = [...requested].sort();
  const generation = getMetadataRequestGeneration(connId, normalized);
  const key = JSON.stringify([connId, normalized, generation]);
  let request = metadataRequests.get(key);
  if (!request) {
    const promise = commands.listTablesBatch(connId, normalized);
    request = { connId, databases: normalized, promise };
    metadataRequests.set(key, request);
  }
  try {
    const result = await request.promise;
    const byDatabase = new Map(result.map((entry) => [entry.database, entry]));
    return requested.map((database) => {
      const entry = byDatabase.get(database);
      if (!entry) throw new Error(`目录批量响应缺少数据库：${database}`);
      return entry;
    });
  } finally {
    if (metadataRequests.get(key) === request) metadataRequests.delete(key);
  }
}

export async function listTables(
  connId: string,
  database: string
): Promise<TableInfo[]> {
  return (await listTablesBatch(connId, [database]))[0].tables;
}

/**
 * 获取表结构 (列信息)
 */
export async function getTableStructure(
  connId: string,
  database: string,
  table: string
): Promise<ColumnInfo[]> {
  return commands.getTableStructure(connId, database, table);
}

/**
 * 批量获取 SQL 补全元数据（数据库/schema、表、列）
 */
export async function getSqlCompletionMetadata(
  connId: string,
  database: string | null
): Promise<SqlCompletionMetadata> {
  return commands.getSqlCompletionMetadata(connId, database);
}

/**
 * 获取表的 CREATE TABLE/CREATE VIEW 语句
 */
export async function getTableDefinition(
  connId: string,
  database: string,
  table: string
): Promise<string> {
  return commands.getTableDefinition(connId, database, table);
}

// ==================== 索引管理 ====================

/**
 * 获取指定表的索引列表
 */
export async function listIndexes(
  connId: string,
  database: string,
  table: string
): Promise<IndexInfo[]> {
  return commands.listIndexes(connId, database, table);
}

/**
 * 创建索引
 */
export async function createIndex(
  connId: string,
  database: string,
  table: string,
  request: CreateIndexRequest
): Promise<void> {
  await commands.createIndex(connId, database, table, request);
  invalidateSqlCompletion({ connId, database, reason: "schema-change" });
}

/** 用新定义替换已有索引；失败时保留旧索引。 */
export async function rebuildIndex(
  connId: string,
  database: string,
  table: string,
  originalName: string,
  request: CreateIndexRequest
): Promise<void> {
  await commands.rebuildIndex(connId, database, table, originalName, request);
  invalidateSqlCompletion({ connId, database, reason: "schema-change" });
}

/** 预览新增或修改索引的 SQL，不执行变更。 */
export async function previewIndex(
  connId: string,
  database: string,
  table: string,
  request: CreateIndexRequest,
  originalName: string | null = null
): Promise<string[]> {
  return commands.previewIndex(connId, database, table, request, originalName);
}

/**
 * 删除索引
 */
export async function deleteIndex(
  connId: string,
  database: string,
  table: string,
  indexName: string
): Promise<void> {
  await commands.deleteIndex(connId, database, table, indexName);
  invalidateSqlCompletion({ connId, database, reason: "schema-change" });
}

// ==================== 触发器管理 ====================

/**
 * 获取触发器列表 (可按表名筛选)
 */
export async function listTriggers(
  connId: string,
  database: string,
  table?: string
): Promise<TriggerInfo[]> {
  return commands.listTriggers(connId, database, table ?? null);
}

/**
 * 获取触发器的完整 CREATE 语句
 */
export async function getTriggerDefinition(
  connId: string,
  database: string,
  triggerName: string,
  table?: string
): Promise<string> {
  return commands.getTriggerDefinition(connId, database, triggerName, table ?? null);
}

/**
 * 创建触发器
 */
export async function createTrigger(
  connId: string,
  database: string,
  table: string,
  request: CreateTriggerRequest
): Promise<void> {
  await commands.createTrigger(connId, database, table, request);
}

/** 用新定义替换已有触发器；失败时保留旧触发器。 */
export async function rebuildTrigger(
  connId: string,
  database: string,
  table: string,
  originalName: string,
  request: CreateTriggerRequest
): Promise<void> {
  await commands.rebuildTrigger(connId, database, table, originalName, request);
}

/** 预览新增或修改触发器的 SQL，不执行变更。 */
export async function previewTrigger(
  connId: string,
  database: string,
  table: string,
  request: CreateTriggerRequest,
  originalName: string | null = null
): Promise<string[]> {
  return commands.previewTrigger(connId, database, table, request, originalName);
}

/**
 * 删除触发器
 */
export async function dropTrigger(
  connId: string,
  database: string,
  triggerName: string,
  table?: string
): Promise<void> {
  await commands.dropTrigger(connId, database, triggerName, table ?? null);
}

// ==================== 外键 ====================

export async function getSqlCompletionForeignKeys(
  connId: string,
  database: string | null
): Promise<SqlCompletionForeignKeyResult> {
  // 后端保证 unsupported 时 foreignKeys 为空数组。
  return (await commands.getSqlCompletionForeignKeys(connId, database)) as SqlCompletionForeignKeyResult;
}

export async function listForeignKeys(
  connId: string,
  database: string,
  table: string
): Promise<ForeignKeyInfo[]> {
  return commands.listForeignKeys(connId, database, table);
}

export async function addForeignKey(
  connId: string,
  database: string,
  table: string,
  request: AddForeignKeyRequest
): Promise<void> {
  await commands.addForeignKey(connId, database, table, request);
}

export async function dropForeignKey(
  connId: string,
  database: string,
  table: string,
  constraintName: string
): Promise<void> {
  await commands.dropForeignKey(connId, database, table, constraintName);
}

// ==================== 存储过程与函数 ====================

export async function listRoutines(
  connId: string,
  database: string,
  routineType: string | null
): Promise<RoutineInfo[]> {
  return commands.listRoutines(connId, database, routineType);
}

export async function getRoutineDefinition(
  connId: string,
  database: string,
  routineName: string,
  routineType: string,
  identityArguments?: string | null
): Promise<string> {
  return commands.getRoutineDefinition(connId, database, routineName, routineType, identityArguments ?? null);
}

export async function dropRoutine(
  connId: string,
  database: string,
  routineName: string,
  routineType: string,
  identityArguments?: string | null
): Promise<void> {
  await commands.dropRoutine(connId, database, routineName, routineType, identityArguments ?? null);
}

// ==================== 事件 ====================

export async function listEvents(
  connId: string,
  database: string
): Promise<EventInfo[]> {
  return commands.listEvents(connId, database);
}

export async function getEventDefinition(
  connId: string,
  database: string,
  eventName: string
): Promise<string> {
  return commands.getEventDefinition(connId, database, eventName);
}

export async function dropEvent(
  connId: string,
  database: string,
  eventName: string
): Promise<void> {
  await commands.dropEvent(connId, database, eventName);
}

export async function setEventEnabled(
  connId: string,
  database: string,
  eventName: string,
  enabled: boolean
): Promise<void> {
  await commands.setEventEnabled(connId, database, eventName, enabled);
}

// ==================== 数据 CRUD ====================

/**
 * 查询表总行数 (用于分页，可与 queryTableData skipCount 配合实现数据与数量分离请求以加快首屏)
 */
export async function queryTableCount(
  connId: string,
  database: string,
  table: string,
  whereClause?: string,
  executionId?: string
): Promise<number> {
  return commands.queryTableCount(connId, database, table, whereClause ?? null, executionId ?? null);
}

/** 表数据视图排序字段（顺序即 ORDER BY 优先级） */
export type TableSortField = {
  column: string;
  order: "ASC" | "DESC";
};

/**
 * 查询表数据 (分页)
 * @param selectColumns 可选的列列表，传入时仅查询指定列（后端自动合并主键列）；为空时使用 SELECT *
 * @param skipCount 为 true 时跳过 COUNT 查询以加快首屏显示，total 返回 0，可配合 queryTableCount 单独获取数量
 * @param navigation 仅相邻按钮翻页时传入；跳页和当前页重载省略，由后端重建游标
 */
export async function queryTableData(
  connId: string,
  database: string,
  table: string,
  page: number,
  pageSize: number,
  sortFields: TableSortField[] | undefined,
  whereClause?: string,
  selectColumns?: string[],
  skipCount?: boolean,
  navigation?: TablePageNavigation,
  executionId?: string
): Promise<TablePageResult> {
  // pagination.mode / sort_order 在 Rust 中为 String，取值固定为前端声明的字面量。
  return commands.queryTableData(
    connId,
    database,
    table,
    page,
    pageSize,
    sortFields && sortFields.length > 0 ? sortFields : null,
    whereClause ?? null,
    selectColumns ?? null,
    skipCount ?? null,
    navigation ?? null,
    executionId ?? null,
  ) as Promise<TablePageResult>;
}

/** 中断由 executionId 标识的表数据或总数查询。 */
export async function cancelTableQuery(
  connId: string,
  executionId: string
): Promise<boolean> {
  return commands.cancelTableQuery(connId, executionId);
}

/**
 * 按主键批量查询完整值，用于编辑、复制和导出。
 * MySQL 可用 selectColumns 只读取所需列（自动补齐主键）；省略时读取完整行。
 */
export async function queryFullRows(
  connId: string,
  database: string,
  table: string,
  primaryKeyColumn: string,
  primaryKeyValues: unknown[],
  primaryKeys?: Record<string, unknown>[],
  selectColumns?: string[]
): Promise<QueryResult> {
  return commands.queryFullRows(
    connId,
    database,
    table,
    primaryKeyColumn,
    primaryKeyValues as Value[],
    primaryKeys?.map(cells) ?? null,
    selectColumns ?? null,
  );
}

/**
 * 插入一行数据
 */
export async function insertRow(
  connId: string,
  database: string,
  table: string,
  values: Record<string, unknown>
): Promise<number> {
  return commands.insertRow(connId, database, table, cells(values));
}

/**
 * 更新一行数据 (根据主键定位)
 */
export async function updateRow(
  connId: string,
  database: string,
  table: string,
  primaryKeys: Record<string, unknown>,
  updates: Record<string, unknown>
): Promise<number> {
  return commands.updateRow(connId, database, table, cells(primaryKeys), cells(updates));
}

/** 批量更新的单行：主键定位 + 待更新列 */
export interface RowUpdate {
  primaryKeys: Record<string, unknown>;
  updates: Record<string, unknown>;
}

/**
 * 在单个事务中批量更新多行：任一行失败则整批回滚（不会发生部分提交）。
 * @returns 受影响的总行数
 */
export async function batchUpdateRows(
  connId: string,
  database: string,
  table: string,
  rows: RowUpdate[]
): Promise<number> {
  return commands.batchUpdateRows(
    connId,
    database,
    table,
    rows.map(({ primaryKeys, updates }) => ({
      primary_keys: cells(primaryKeys),
      updates: cells(updates),
    })),
  );
}

/**
 * 批量删除行 (根据主键)
 */
export async function deleteRows(
  connId: string,
  database: string,
  table: string,
  primaryKeys: Record<string, unknown>[]
): Promise<number> {
  return commands.deleteRows(connId, database, table, primaryKeys.map(cells));
}

// ==================== SQL 编辑器 ====================

/**
 * 执行单条 SQL 语句。
 * @param executionId 可选执行令牌；传入后可用 {@link cancelQuery} 取消运行中的查询。
 */
export async function executeSql(
  connId: string,
  database: string | null,
  sql: string,
  executionId?: string
): Promise<SqlExecuteResult> {
  return commands.executeSql(connId, database, sql, executionId ?? null);
}

/**
 * 在同一个数据库会话中依次执行多条语句，遇到错误即停止；未提交的事务在结束时回滚。
 * @param onResult 每条语句成功后按顺序回调，同一条语句有多个结果时，除最后一个外 `has_more` 为真；
 * 返回的 Promise 完成前，全部结果均已回调
 */
export async function executeSqlScript(
  connId: string,
  database: string | null,
  statements: string[],
  executionId: string,
  onResult: (result: SqlExecuteResult) => void
): Promise<SqlScriptSummary> {
  // invoke 可先于 Channel 的消息完成，因此按已回传的结果数等待。
  let received = 0;
  let expected = Infinity;
  let settle = () => {};
  const delivered = new Promise<void>((resolve) => {
    settle = resolve;
  });
  const channel = new Channel<SqlExecuteResult>((result) => {
    onResult(result);
    received += 1;
    if (received >= expected) settle();
  });
  const summary = await commands.executeSqlScript(
    connId,
    database,
    statements,
    executionId,
    channel
  );
  expected = summary.completed;
  if (received < expected) await delivered;
  return summary;
}

/**
 * 停止 {@link executeSqlScript}：不再执行后续语句，执行中的语句不受影响。
 */
export async function stopSqlScript(
  connId: string,
  executionId: string
): Promise<boolean> {
  return commands.stopSqlScript(connId, executionId);
}

/**
 * 取消由 {@link executeSqlScript} 或 {@link executeSql} 以相同 executionId 登记的运行中查询。
 * @returns 是否成功发起取消（查询可能已结束则为 false）
 */
export async function cancelQuery(
  connId: string,
  executionId: string
): Promise<boolean> {
  return commands.cancelQuery(connId, executionId);
}

/**
 * 当前会话信息（版本、连接 ID、只读状态等）
 */
export async function getSessionInfo(
  connId: string,
  database: string | null
): Promise<SessionInfo> {
  return commands.getSessionInfo(connId, database);
}

/**
 * 当前会话信息（短时缓存 + 并发去重）
 */
export async function getSessionInfoCached(
  connId: string,
  database: string | null,
  options?: { force?: boolean; ttlMs?: number }
): Promise<SessionInfo> {
  const key = sessionInfoCacheKey(connId, database);
  const ttlMs = options?.ttlMs ?? SESSION_INFO_CACHE_TTL_MS;
  const now = Date.now();

  if (!options?.force) {
    const cached = sessionInfoCache.get(key);
    if (cached && cached.expiresAt > now) return cached.value;
    const inflight = sessionInfoInflight.get(key);
    if (inflight) return inflight;
  }

  const req = getSessionInfo(connId, database)
    .then((info) => {
      sessionInfoCache.set(key, {
        value: info,
        expiresAt: Date.now() + Math.max(0, ttlMs),
      });
      return info;
    })
    .finally(() => {
      sessionInfoInflight.delete(key);
    });

  sessionInfoInflight.set(key, req);
  return req;
}

/** 失效会话信息缓存；传 connId 时仅清该连接 */
export function invalidateSessionInfoCache(connId?: string): void {
  if (!connId) {
    sessionInfoCache.clear();
    sessionInfoInflight.clear();
    return;
  }
  const prefix = `${connId}::`;
  for (const key of sessionInfoCache.keys()) {
    if (key.startsWith(prefix)) sessionInfoCache.delete(key);
  }
  for (const key of sessionInfoInflight.keys()) {
    if (key.startsWith(prefix)) sessionInfoInflight.delete(key);
  }
}

/**
 * 对 SQL 执行 EXPLAIN / EXPLAIN ANALYZE（行数上限与 execute_sql 一致）
 */
export async function explainSql(
  connId: string,
  database: string | null,
  sql: string,
  analyze: boolean
): Promise<SqlExecuteResult> {
  return commands.explainSql(connId, database, sql, analyze);
}

/**
 * 读取本地 UTF-8 SQL 文件并预检高危语句，不执行任何 SQL。
 */
export async function previewSqlFileImport(
  databaseType: DatabaseType | null | undefined,
  filePath: string
): Promise<PreviewSqlFileImportResult> {
  return commands.previewSqlFileImport(databaseType ?? null, filePath);
}

/**
 * 从本地 UTF-8 SQL 文件依次执行语句（当前连接与可选默认库）
 * @param transactional 为 true 时在单个事务中执行，失败或中断时整体回滚
 */
export async function importSqlFile(
  connId: string,
  database: string | null,
  filePath: string,
  importId?: string,
  transactional?: boolean
): Promise<ImportSqlFileResult> {
  return commands.importSqlFile(connId, database, filePath, importId ?? null, transactional ?? null);
}

/** 请求中断指定的 SQL 文件导入任务。 */
export async function cancelSqlImport(importId: string): Promise<boolean> {
  return commands.cancelSqlImport(importId);
}

/**
 * 将整库或指定表导出为 .sql 文件，可选导出表数据。
 */
export async function exportDatabaseToFile(
  connId: string,
  database: string,
  filePath: string,
  includeData: boolean,
  maxRowsPerTable: number,
  exportId?: string,
  tableName?: string
): Promise<ExportSqlFileResult> {
  return commands.exportDatabaseToFile(
    connId,
    database,
    filePath,
    includeData,
    maxRowsPerTable,
    exportId ?? null,
    tableName ?? null,
  );
}

/**
 * 请求取消指定的整库或单表 SQL 文件导出任务。
 */
export async function cancelSqlExport(exportId: string): Promise<boolean> {
  return commands.cancelSqlExport(exportId);
}
