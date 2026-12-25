import type { DatabaseType } from "../types";
import { normalizeDatabaseType } from "./connectionConfig";

/**
 * 各引擎的功能是否可用。引擎专属的 SQL 语法、数据类型和表单选项不属于能力，仍由各自的方言代码处理。
 */
export interface DatabaseCapabilities {
  /** 引擎显示名，用于“XX 暂不支持……”一类提示。 */
  databaseLabel: string;
  sqlEditor: boolean;
  /** 主动取消执行中 SQL 的方式，用于停止按钮提示；null 表示不支持取消。 */
  queryCancellation: string | null;
  /** EXPLAIN ANALYZE：始终可用、取决于服务器版本，或不支持。 */
  explainAnalyze: "always" | "byVersion" | "never";
  /**
   * 是否允许「database/schema 级别」的可视化管理（创建/删除/重命名/编辑属性）。
   * MySQL 对应 database，PostgreSQL 对应 schema；具体名词由 `databaseObjectNoun` 给出。
   */
  databaseManagement: boolean;
  tableBrowsing: boolean;
  /** 能否更新和删除表格中的行。 */
  tableDataEditing: boolean;
  /** 能否在表格中新增行。ClickHouse 只能新增，不能更新或删除。 */
  tableRowInsertion: boolean;
  /** 能否新建、清空和删除表；修改已有表见 `tableStructureEditing`。 */
  schemaManagement: boolean;
  /** 结构面板能否修改表：全部可改、不能修改已有列的定义，或整体只读。 */
  tableStructureEditing: "full" | "exceptColumnDefinition" | "none";
  /** 能否查看建表语句。 */
  tableDdl: boolean;
  routineManagement: boolean;
  /** 能否在例程列表中删除例程。 */
  routineDeletion: boolean;
  /**
   * 是否展示定时事件（EVENT）管理。仅 MySQL 支持，PostgreSQL 无等价物。
   */
  eventManagement: boolean;
  triggerManagement: boolean;
  indexManagement: boolean;
  /** 是否展示外键；能否新增和删除见 `foreignKeyEditing`。 */
  foreignKeyManagement: boolean;
  foreignKeyEditing: boolean;
  sqlFileImportExport: boolean;
  /** 导入 SQL 文件时能否整体事务回滚。 */
  transactionalSqlImport: boolean;
  savedSql: boolean;
  favoriteTables: boolean;
  /**
   * 是否在 UI 中展示并允许编辑字符集/排序规则。MySQL 允许，PostgreSQL 在 schema 级别不存在该属性。
   */
  charsetAndCollation: boolean;
  /** 是否在 UI 中展示并允许编辑存储引擎。仅 MySQL。 */
  storageEngine: boolean;
  /**
   * 是否允许拖拽改列顺序。MySQL 支持 MODIFY ... AFTER；PostgreSQL 原生不支持改列顺序。
   */
  columnReordering: boolean;
  /**
   * UI 上的"数据库对象"名词，单数形式。MySQL → "数据库"，PostgreSQL → "schema"。
   * 用于按钮提示、Modal 标题等文案统一替换。
   */
  databaseObjectNoun: string;
}

const MYSQL_CAPABILITIES: DatabaseCapabilities = {
  databaseLabel: "MySQL",
  sqlEditor: true,
  queryCancellation: "KILL QUERY",
  explainAnalyze: "byVersion",
  databaseManagement: true,
  tableBrowsing: true,
  tableDataEditing: true,
  tableRowInsertion: true,
  schemaManagement: true,
  tableStructureEditing: "full",
  tableDdl: true,
  routineManagement: true,
  routineDeletion: true,
  eventManagement: true,
  triggerManagement: true,
  indexManagement: true,
  foreignKeyManagement: true,
  foreignKeyEditing: true,
  sqlFileImportExport: true,
  transactionalSqlImport: true,
  savedSql: true,
  favoriteTables: true,
  charsetAndCollation: true,
  storageEngine: true,
  columnReordering: true,
  databaseObjectNoun: "数据库",
};

const POSTGRES_CAPABILITIES: DatabaseCapabilities = {
  databaseLabel: "PostgreSQL",
  sqlEditor: true,
  queryCancellation: "发送取消请求",
  explainAnalyze: "always",
  // 阶段四：PostgreSQL 支持 schema/table/column 管理（DDL），但语义为 schema 而非 database
  databaseManagement: true,
  tableBrowsing: true,
  tableDataEditing: true,
  tableRowInsertion: true,
  schemaManagement: true,
  tableStructureEditing: "full",
  tableDdl: true,
  // 阶段五：PostgreSQL 支持函数/过程、触发器、索引、外键管理
  routineManagement: true,
  routineDeletion: true,
  // PostgreSQL 无定时事件（EVENT）等价物，明确不展示
  eventManagement: false,
  triggerManagement: true,
  indexManagement: true,
  foreignKeyManagement: true,
  foreignKeyEditing: true,
  sqlFileImportExport: true,
  transactionalSqlImport: true,
  savedSql: true,
  favoriteTables: true,
  // PostgreSQL schema 级别不暴露字符集/排序规则；这些在 PG 是 database（cluster）级别
  charsetAndCollation: false,
  // PostgreSQL 无存储引擎概念
  storageEngine: false,
  // PostgreSQL ALTER COLUMN 不支持 FIRST/AFTER，原生无法重排列；
  // 在 UI 上禁用拖拽避免误以为可改，保留只读结构展示。
  columnReordering: false,
  databaseObjectNoun: "schema",
};

const SQLITE_CAPABILITIES: DatabaseCapabilities = {
  databaseLabel: "SQLite",
  sqlEditor: true,
  queryCancellation: "中断语句",
  explainAnalyze: "never",
  databaseManagement: false,
  tableBrowsing: true,
  tableDataEditing: true,
  tableRowInsertion: true,
  schemaManagement: true,
  tableStructureEditing: "exceptColumnDefinition",
  tableDdl: true,
  routineManagement: false,
  routineDeletion: false,
  eventManagement: false,
  triggerManagement: true,
  indexManagement: true,
  foreignKeyManagement: true,
  foreignKeyEditing: false,
  sqlFileImportExport: true,
  transactionalSqlImport: true,
  savedSql: true,
  favoriteTables: true,
  charsetAndCollation: false,
  storageEngine: false,
  columnReordering: false,
  databaseObjectNoun: "database",
};

const SQLSERVER_CAPABILITIES: DatabaseCapabilities = {
  databaseLabel: "SQL Server",
  sqlEditor: true,
  queryCancellation: null,
  explainAnalyze: "never",
  databaseManagement: true,
  tableBrowsing: true,
  tableDataEditing: true,
  tableRowInsertion: true,
  schemaManagement: true,
  tableStructureEditing: "full",
  tableDdl: false,
  routineManagement: true,
  routineDeletion: false,
  eventManagement: false,
  triggerManagement: true,
  indexManagement: true,
  foreignKeyManagement: true,
  foreignKeyEditing: true,
  sqlFileImportExport: true,
  transactionalSqlImport: true,
  savedSql: true,
  favoriteTables: true,
  charsetAndCollation: false,
  storageEngine: false,
  columnReordering: false,
  databaseObjectNoun: "schema",
};

const CLICKHOUSE_CAPABILITIES: DatabaseCapabilities = {
  databaseLabel: "ClickHouse",
  sqlEditor: true,
  queryCancellation: null,
  explainAnalyze: "never",
  databaseManagement: true,
  tableBrowsing: true,
  tableDataEditing: false,
  tableRowInsertion: true,
  schemaManagement: true,
  tableStructureEditing: "none",
  tableDdl: true,
  routineManagement: false,
  routineDeletion: false,
  eventManagement: false,
  triggerManagement: false,
  indexManagement: false,
  foreignKeyManagement: false,
  foreignKeyEditing: false,
  sqlFileImportExport: true,
  transactionalSqlImport: false,
  savedSql: true,
  favoriteTables: true,
  charsetAndCollation: false,
  storageEngine: false,
  columnReordering: false,
  databaseObjectNoun: "数据库",
};

export function getDatabaseCapabilities(
  databaseType: DatabaseType | string | null | undefined
): DatabaseCapabilities {
  const normalized = normalizeDatabaseType(databaseType);
  if (normalized === "postgres") return POSTGRES_CAPABILITIES;
  if (normalized === "sqlite") return SQLITE_CAPABILITIES;
  if (normalized === "sqlserver") return SQLSERVER_CAPABILITIES;
  if (normalized === "clickhouse") return CLICKHOUSE_CAPABILITIES;
  return MYSQL_CAPABILITIES;
}
