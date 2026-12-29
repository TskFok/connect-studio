mod clickhouse;
mod mysql;
mod postgres;
mod sqlite;
mod sqlserver;

pub use clickhouse::ClickHouseDatabaseAdapter;
pub use mysql::MySqlDatabaseAdapter;
pub use postgres::PostgresDatabaseAdapter;
pub use sqlite::SqliteDatabaseAdapter;
pub use sqlserver::SqlServerDatabaseAdapter;

use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::schema_compare::{NameKeys, SchemaNames, TableSnapshot};
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sql_utils::{validate_column_extra, validate_column_type};
use crate::db_ws::db::table_query::{QueryCancellation, TableQueryGuard};
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnRequest, ColumnInfo, CreateIndexRequest,
    CreateTableRequest, CreateTriggerRequest, DatabaseInfo, DatabaseTableList, DatabaseType,
    EventInfo, ForeignKeyInfo, IndexInfo, QueryResult, RoutineInfo, SessionInfo,
    SqlCompletionForeignKeyResult, SqlCompletionMetadata, SqlExecuteResult, TableInfo,
    TablePageResult, TriggerInfo,
};
use futures_util::future::{ready, BoxFuture};
use parking_lot::Mutex;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// 适配器异步方法的返回类型；读取元数据的方法同样使用。
pub type DdlFuture<'a, T = ()> = BoxFuture<'a, Result<T, String>>;

/// 建库/改库时指定的字符集与排序规则。只有 MySQL 使用，其他引擎忽略或拒绝。
#[derive(Clone, Copy)]
pub struct DatabaseCharset<'a> {
    pub character_set: &'a str,
    pub collation: &'a str,
}

/// 各数据库引擎的统一入口，目前覆盖连接探活，库、表、列等目录信息的读取，
/// 库、表、列、索引、外键和触发器的增删改及其 SQL 预览，索引、外键和触发器的查询，
/// 存储过程、函数和定时事件的管理，结构对比与同步，表数据的读取与增删改，
/// SQL 编辑器的执行、取消、执行计划和会话信息，以及 SQL 脚本的导入导出。
///
/// 「库」在 PostgreSQL / SQL Server 下指 schema。所有引擎相关的方法都没有默认实现：
/// 不支持的操作必须由该引擎明确返回错误，新增引擎时遗漏会直接编译失败。
pub trait DatabaseAdapter: Send + Sync {
    fn database_type(&self) -> DatabaseType;

    /// 带超时的存活探测；连接失败、查询失败或超时都返回 `false`。
    fn ping(&self) -> BoxFuture<'_, bool>;

    /// 关闭整个连接池，共用该池的其他适配器随之失效。MySQL 会等待已借出的连接归还。
    /// SQL Server 与 ClickHouse 的客户端没有关闭接口，随最后一个引用释放。
    fn close(&self) -> DdlFuture<'_, ()>;

    fn list_databases<'a>(&'a self) -> DdlFuture<'a, Vec<String>>;

    /// 按请求顺序返回各库的表和视图，没有表的库也会保留。
    /// MySQL 与 SQLite 遇到不存在或无权访问的库会让整批失败，其余引擎返回空的一组。
    fn list_tables_batch<'a>(
        &'a self,
        databases: &'a [String],
    ) -> DdlFuture<'a, Vec<DatabaseTableList>>;

    fn table_structure<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ColumnInfo>>;

    /// 未指定库时只返回库列表。
    fn sql_completion_metadata<'a>(
        &'a self,
        database: Option<&'a str>,
    ) -> DdlFuture<'a, SqlCompletionMetadata>;

    /// 建表或建视图语句。
    fn table_definition<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, String>;

    /// 库的字符集和排序规则；没有这两个属性的 PostgreSQL schema 与 ClickHouse 返回空字符串。
    fn database_info<'a>(&'a self, database: &'a str) -> DdlFuture<'a, DatabaseInfo>;

    /// 编辑数据时用来定位行的列；SQL Server 没有主键时可以是唯一索引的列。
    fn primary_keys<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, Vec<String>>;

    fn list_tables<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableInfo>> {
        Box::pin(async move {
            let databases = [database.to_string()];
            let mut groups = self.list_tables_batch(&databases).await?;
            Ok(groups.remove(0).tables)
        })
    }

    /// 结构对比用的字段快照。
    fn schema_snapshot<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableSnapshot>>;

    /// 本库判断 `names` 中哪些名称相同的规则；对比和同步使用目标端的规则。
    /// 取决于服务器设置的引擎读取失败时必须返回错误，不能退回其他规则。
    fn name_keys<'a>(&'a self, names: &'a SchemaNames) -> DdlFuture<'a, NameKeys>;

    /// 对比字段顺序与生成同步计划的规则。
    fn sync_dialect(&self) -> &'static dyn SyncDialect;

    /// 生成同步计划所需的引擎专有元数据，键为表名。
    fn sync_metadata<'a>(
        &'a self,
        database: &'a str,
    ) -> DdlFuture<'a, BTreeMap<String, TableSyncMetadata>>;

    /// 执行同步计划中的一条语句，不额外包事务；计划逐条记录进度，失败时已执行的语句不回滚。
    fn execute_sync_statement<'a>(&'a self, sql: &'a str) -> DdlFuture<'a>;

    fn create_database<'a>(&'a self, name: &'a str, charset: DatabaseCharset<'a>) -> DdlFuture<'a>;

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a>;

    /// 重命名不是原子操作的引擎，每提交一步就用受影响的库名调用 `on_committed`，
    /// 使调用方在后续步骤失败时也能清理已过期的元数据。
    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        charset: DatabaseCharset<'a>,
        on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a>;

    fn alter_database_charset<'a>(
        &'a self,
        database: &'a str,
        charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a>;

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a>;

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a>;

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a>;

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a>;

    fn alter_table_engine<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        engine: &'a str,
    ) -> DdlFuture<'a>;

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a>;

    /// 修改列不是原子操作的引擎，在列定义提交后、执行后续语句前调用 `on_committed`，
    /// 使调用方在后续语句失败时也能清理已过期的元数据。
    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a>;

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a>;

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String>;

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String>;

    fn alter_table_engine_sql(
        &self,
        database: &str,
        table: &str,
        engine: &str,
    ) -> Result<String, String>;

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String>;

    /// 修改列的预览依赖当前列定义或主键，可能需要读取数据库元数据，但不执行 DDL。
    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>>;

    fn list_indexes<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<IndexInfo>>;

    fn create_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a>;

    /// 执行 `rebuild_index_sqls` 给出的语句；任一步失败时保留旧索引。
    fn rebuild_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a>;

    fn drop_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a>;

    fn create_index_sqls(
        &self,
        database: &str,
        table: &str,
        request: &CreateIndexRequest,
    ) -> Result<Vec<String>, String>;

    /// 约束对应的索引须按约束删除，因此预览可能需要读取数据库元数据，但不执行 DDL。
    fn drop_index_sql<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, String>;

    /// 用 `request` 替换索引 `original_name` 的全部语句，包括删除旧索引。
    ///
    /// 编辑表单只能表达名称、类型、方法、列、排序和注释，原索引的其他属性须从数据库读出并保留。
    /// 先校验请求，再读取元数据；执行时须整体成功或失败。
    fn rebuild_index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a, Vec<String>>;

    /// 本表作为子表 (outgoing) 或作为父表被引用 (incoming) 的外键。
    fn list_foreign_keys<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ForeignKeyInfo>>;

    /// 与所选库相邻的全部外键，供 SQL JOIN 补全使用；不支持的引擎返回相应状态而不是错误。
    fn sql_completion_foreign_keys<'a>(
        &'a self,
        namespace: &'a str,
    ) -> DdlFuture<'a, SqlCompletionForeignKeyResult>;

    fn add_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddForeignKeyRequest,
    ) -> DdlFuture<'a>;

    fn drop_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        constraint_name: &'a str,
    ) -> DdlFuture<'a>;

    fn list_triggers<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<TriggerInfo>>;

    fn trigger_definition<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a, String>;

    fn create_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a>;

    /// 执行 `trigger_sqls` 给出的重建语句；失败时保留旧触发器，无法放进事务的 MySQL 改为恢复旧定义。
    fn rebuild_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a>;

    /// PostgreSQL 的触发器名称只在表内唯一，未指定表时按名称查找；其他引擎忽略 `table`。
    fn drop_trigger<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a>;

    /// 触发器新增或重建预览：重建时先删除旧触发器，但先完成 CREATE 校验。
    /// MySQL 重建须读取旧触发器的会话设置，不执行 DDL。
    fn trigger_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>>;

    /// `routine_type` 为 PROCEDURE 或 FUNCTION，留空时两者都列出。
    fn list_routines<'a>(
        &'a self,
        database: &'a str,
        routine_type: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<RoutineInfo>>;

    /// `identity_arguments` 只有 PostgreSQL 使用，用于区分重载。
    fn routine_definition<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a, String>;

    fn drop_routine<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a>;

    /// 定时事件只有 MySQL 支持。
    fn list_events<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<EventInfo>>;

    fn event_definition<'a>(
        &'a self,
        database: &'a str,
        event_name: &'a str,
    ) -> DdlFuture<'a, String>;

    fn drop_event<'a>(&'a self, database: &'a str, event_name: &'a str) -> DdlFuture<'a>;

    fn set_event_enabled<'a>(
        &'a self,
        database: &'a str,
        event_name: &'a str,
        enabled: bool,
    ) -> DdlFuture<'a>;

    /// 满足条件的总行数，`where_clause` 不含 `WHERE` 关键字。
    fn query_table_count<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        where_clause: Option<String>,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, u64>;

    /// 一页表数据。只有 MySQL 与 PostgreSQL 返回游标和实际执行的语句，其他引擎按页号取数。
    fn query_table_data<'a>(
        &'a self,
        request: &'a TableDataRequest,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, TablePageResult>;

    /// 按主键读取完整行，不经过分页预览。
    fn query_full_rows<'a>(&'a self, request: FullRowsRequest) -> DdlFuture<'a, QueryResult>;

    /// 在同一个会话中依次执行 SQL 编辑器的语句，`read_only` 为真时由引擎拒绝写语句。
    /// 结束时（包括出错和取消）回滚遗留的事务，会话状态不得留给连接池的下一个使用者。
    /// `Err` 表示没有执行任何语句，语句自身的错误在 `ScriptOutcome` 中返回。
    /// `execution` 是可取消执行的登记入口，何时登记由引擎决定，结束后登记项必须失效。
    /// SQLite 与 SQL Server 忽略 `database`。ClickHouse 的 HTTP 接口没有会话，语句之间互不影响。
    fn execute_script<'a>(
        &'a self,
        script: &'a SqlScript,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, ScriptOutcome>;

    /// 执行单条语句并返回它的结果；有多个结果时返回最后一个。
    fn execute_sql<'a>(
        &'a self,
        database: Option<&'a str>,
        sql: &'a str,
        read_only: bool,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, SqlExecuteResult> {
        Box::pin(async move {
            let result = Arc::new(Mutex::new(None));
            let sink = result.clone();
            let script = SqlScript {
                database: database.map(str::to_string),
                statements: vec![sql.to_string()],
                read_only,
                on_result: Arc::new(move |result| *sink.lock() = Some(result)),
                stop: QueryCancellation::default(),
            };
            let outcome = self.execute_script(&script, execution).await?;
            if let Some(error) = outcome.error {
                return Err(error);
            }
            let result = result.lock().take();
            let mut result = result.ok_or_else(|| "语句没有返回执行结果".to_string())?;
            if let Some(notice) = outcome.transaction.notice() {
                result.message = format!("{}；{notice}", result.message);
            }
            Ok(result)
        })
    }

    /// 取消由 `execute_script` 登记的执行。没有登记时，MySQL 会保留这次取消并返回 `true`，
    /// SQL Server 报告不支持，其他引擎返回 `false`。
    fn cancel_query<'a>(&'a self, execution: SqlExecution<'a>) -> DdlFuture<'a, bool>;

    /// 执行计划，不得改变数据。SQLite 的 EXPLAIN 不执行语句且每次只编译一条，SQL Server 在 SHOWPLAN
    /// 模式下不执行，ClickHouse 的 EXPLAIN 只能执行查询且拒绝多条语句，因此只有 MySQL 与 PostgreSQL
    /// 需要检查 `read_only` 并拒绝多条语句；PostgreSQL 的 ANALYZE 会真正执行语句，执行后回滚。
    fn explain_sql<'a>(
        &'a self,
        database: Option<&'a str>,
        sql: &'a str,
        analyze: bool,
        read_only: bool,
    ) -> DdlFuture<'a, SqlExecuteResult>;

    /// 会话与服务器信息。`read_only` 是客户端的只读设置，MySQL 与 PostgreSQL 只报告服务器状态。
    fn session_info<'a>(
        &'a self,
        database: Option<&'a str>,
        read_only: bool,
    ) -> DdlFuture<'a, SessionInfo>;

    /// 新增一行，返回影响行数；ClickHouse 不报告影响行数，成功时固定返回 1。
    /// 新增一行。未提供的列由数据库取默认值，`values` 为空时全部取默认值。
    fn insert_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        values: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64>;

    fn update_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: HashMap<String, JsonValue>,
        updates: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64>;

    /// 在单个事务中更新多行，任一行失败整批回滚。目标行不存在时跳过，
    /// 只有修改定位键时才要求每一行都存在。返回实际命中的目标行数，新旧值相同的行也计入，
    /// 调用方据此判断是否有行被跳过。
    fn batch_update_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        rows: Vec<RowUpdate>,
    ) -> DdlFuture<'a, u64>;

    /// 按主键删除，返回实际删除的行数；目标行不存在时跳过。
    fn delete_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: Vec<HashMap<String, JsonValue>>,
    ) -> DdlFuture<'a, u64>;

    /// 把整库或单表导出为 SQL 脚本，返回前写完并刷新 `file`。
    /// 被取消时连接在返回前清理完毕；`file` 的内容不完整，由调用方丢弃。
    fn export_sql<'a>(
        &'a self,
        options: SqlExportOptions<'a>,
        file: SqlExportFile,
    ) -> DdlFuture<'a, SqlExportSummary>;

    /// 在打开脚本之前检查引擎是否支持请求的导入方式。
    fn validate_sql_import(&self, transactional: bool) -> Result<(), String>;

    /// 执行脚本。非事务导入中语句失败后继续执行；被取消时连接在返回前清理完毕。
    fn import_sql<'a>(&'a self, request: SqlImportRequest) -> DdlFuture<'a, TxRunOutcome>;

    /// 表属性预览：先重命名，再对新表名修改引擎。
    fn table_properties_sqls(
        &self,
        database: &str,
        table: &str,
        new_name: &str,
        engine: Option<&str>,
    ) -> Result<Vec<String>, String> {
        if new_name.trim().is_empty() {
            return Err("表名不能为空".to_string());
        }
        let mut sqls = Vec::new();
        if table != new_name {
            sqls.push(self.rename_table_sql(database, table, new_name)?);
        }
        if let Some(engine) = engine {
            sqls.push(self.alter_table_engine_sql(database, new_name, engine)?);
        }
        Ok(sqls)
    }

    /// 索引新增或重建预览。
    fn index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        match original_name {
            None => Box::pin(ready(self.create_index_sqls(database, table, request))),
            Some(name) => self.rebuild_index_sqls(database, table, name, request),
        }
    }
}

const EVENT_UNSUPPORTED: &str = "当前数据库类型不支持 EVENT 管理";

fn unsupported<'a, T: Send + 'a>(message: impl Into<String>) -> DdlFuture<'a, T> {
    Box::pin(ready(Err(message.into())))
}

/// PostgreSQL 的字符集和排序规则属于整个数据库而不是 schema，ClickHouse 没有库级设置；
/// 返回空字符串占位，前端按引擎能力不展示这两个字段。
fn database_info_without_charset(database: &str) -> DatabaseInfo {
    DatabaseInfo {
        name: database.to_string(),
        character_set: String::new(),
        collation: String::new(),
    }
}

fn validate_column(
    database_type: DatabaseType,
    column_type: &str,
    extra: &str,
) -> Result<(), String> {
    validate_column_type(database_type, column_type)?;
    validate_column_extra(extra)
}
