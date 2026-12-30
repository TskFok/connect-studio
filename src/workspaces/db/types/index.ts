/**
 * 数据库工作台使用的类型。
 *
 * 与 Rust 通信的类型一律来自生成的绑定：后端返回的数据用 `_Serialize` 形态，
 * 提交给后端的数据用 `_Deserialize` 形态。绑定不能直接使用时在此派生并注明原因，
 * 不要重新手写字段；字段说明见 src-tauri/src/db_ws/models/types.rs。
 */
import type {
  DbConnection_Deserialize,
  SecretInput,
  SecretStatus,
  TablePageNavigation as TablePageNavigationIpc,
} from "../../../ipc/bindings";
import type { Narrow } from "../../../ipc/narrow";

// ==================== 后端返回 ====================

export type {
  ColumnDiff_Serialize as ColumnDiff,
  ColumnInfo_Serialize as ColumnInfo,
  ColumnSnapshot_Serialize as ColumnSnapshot,
  CompareEndpointInfo,
  ConnectionSummary_Serialize as TerminalSshHostSummary,
  DatabaseCompareResult_Serialize as DatabaseCompareResult,
  DatabaseInfo,
  DatabaseSyncExecutionResult_Serialize as DatabaseSyncExecutionResult,
  DatabaseSyncExecutionStatus,
  DatabaseSyncOperation,
  DatabaseSyncOperationKind,
  DatabaseSyncPreview,
  DatabaseSyncProgress,
  DatabaseSyncRisk,
  DatabaseTableList_Serialize as DatabaseTableList,
  DatabaseType,
  EventInfo_Serialize as EventInfo,
  ExportSqlFileResult,
  ForeignKeyInfo,
  IndexColumnInfo_Serialize as IndexColumnInfo,
  IndexInfo_Serialize as IndexInfo,
  PreviewSqlFileImportResult,
  QueryResult,
  RoutineInfo_Serialize as RoutineInfo,
  RuntimeInfo_Serialize as RuntimeInfo,
  SchemaDiffStatus,
  SessionInfo_Serialize as SessionInfo,
  SqlCompletionForeignKey,
  SqlCompletionForeignKeyResult,
  SqlCompletionMetadata_Serialize as SqlCompletionMetadata,
  SqlExecuteResult_Serialize as SqlExecuteResult,
  TableDiff_Serialize as TableDiff,
  TableInfo_Serialize as TableInfo,
  TestResult,
  TriggerInfo_Serialize as TriggerInfo,
} from "../../../ipc/bindings";

// 以下返回值的部分字段可能为 null，界面对 null 与缺省一视同仁，测试数据也常省略这些字段，
// 因此使用字段可省略的 `_Deserialize` 形态。字段改名、删除或改类型仍会在编译时报错。
export type {
  DbConnectionGroup_Deserialize as ConnectionGroup,
  ImportSqlFileResult_Deserialize as ImportSqlFileResult,
  TablePagination_Deserialize as TablePageInfo,
  /** 完整行加载使用 QueryResult；MySQL 表浏览的大字段单元格可能为 DeferredFieldValue 预览标记。 */
  TablePageResult_Deserialize as TablePageResult,
} from "../../../ipc/bindings";

type SavedConnection = DbConnection_Deserialize<SecretStatus>;
type SecretField = "password" | "ssl_pkcs12_password";

/**
 * 已保存的数据库连接配置；凭据只有是否已保存，原文不会传到前端。
 *
 * 凭据状态在绑定中必填，这里同样改为可省略，缺省表示未保存。
 */
export type ConnectionConfig = Omit<SavedConnection, SecretField> &
  Partial<Pick<SavedConnection, SecretField>>;

// ==================== 提交给后端 ====================

export type {
  AddColumnRequest_Deserialize as AddColumnRequest,
  AddForeignKeyRequest,
  AlterColumnPlacement,
  AlterColumnRequest_Deserialize as AlterColumnRequest,
  CreateIndexColumn_Deserialize as CreateIndexColumn,
  CreateIndexRequest_Deserialize as CreateIndexRequest,
  CreateTableColumnDef_Deserialize as CreateTableColumnDef,
  CreateTableRequest_Deserialize as CreateTableRequest,
  CreateTriggerRequest,
  DatabaseCompareEndpointRequest,
  DatabaseSyncRequest,
  ExecuteDatabaseSyncRequest,
} from "../../../ipc/bindings";

/** 表单提交的连接配置；凭据为保留、替换或清空 */
export type ConnectionInput = DbConnection_Deserialize<SecretInput>;

/** 表浏览导航；游标由后端生成，前端不解码。`direction` 在 Rust 中为 String，只有这两个取值有效。 */
export type TablePageNavigation = Narrow<
  TablePageNavigationIpc,
  { direction: "next" | "previous" }
>;

// ==================== 只属于前端的类型 ====================

/** 活跃连接信息 */
export interface ActiveConnection {
  /** 连接 ID (由后端生成) */
  connId: string;
  /** 连接配置 */
  config: ConnectionConfig;
  /**
   * 与 `SessionInfo.grant_write_capable` 一致；false 时界面按只读灰显（与连接项「只读连接」叠加）。
   * 未从服务端拉取前为 undefined。
   */
  sessionGrantWriteCapable?: boolean;
}
