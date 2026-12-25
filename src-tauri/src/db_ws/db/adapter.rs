use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::clickhouse::{self, ClickHousePoolHandle};
use crate::db_ws::db::connection::DatabasePoolHandle;
use crate::db_ws::db::postgres::PostgresPoolHandle;
use crate::db_ws::db::schema_compare::TableSnapshot;
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{self, SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{self, SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sql_utils::{
    validate_column_extra, validate_column_type, validate_sql_input,
};
use crate::db_ws::db::sqlserver::{self, SqlServerPool};
use crate::db_ws::db::table_query::{QueryCancellation, TableQueryGuard};
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::db::{
    clickhouse_ddl, mysql_ddl, mysql_metadata, mysql_objects, mysql_routines, mysql_rows,
    mysql_sql, mysql_table_data, mysql_triggers, postgres, postgres_ddl, postgres_objects,
    schema_compare, schema_sync, sqlite, sqlserver_ddl, sqlserver_objects,
};
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnRequest, ColumnInfo, CreateIndexColumn,
    CreateIndexRequest, CreateTableRequest, CreateTriggerRequest, DatabaseInfo, DatabaseTableList,
    DatabaseType, EventInfo, ForeignKeyInfo, IndexInfo, QueryResult, RoutineInfo, SessionInfo,
    SqlCompletionForeignKeyResult, SqlCompletionMetadata, SqlExecuteResult, TableInfo,
    TablePageResult, TriggerInfo,
};
use deadpool_sqlite::Pool as SqlitePool;
use futures_util::future::{ready, BoxFuture};
use mysql_async::Pool;
use parking_lot::Mutex;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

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

    /// 执行 `index_sqls` 给出的重建语句；任一步失败时保留旧索引。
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

    /// 部分（筛选）索引的 `WHERE` 条件；编辑请求不含该条件，重建时须原样保留。
    fn index_predicate<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, Option<String>>;

    /// 索引的 `INCLUDE (...)` 子句；与 `WHERE` 条件一样不在编辑请求中，重建时须原样保留。
    /// 已改为键列的列不再列出。默认返回 `None`，适用于没有 `INCLUDE` 列的引擎。
    fn index_include_clause<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _index_name: &'a str,
        _key_columns: &'a [CreateIndexColumn],
    ) -> DdlFuture<'a, Option<String>> {
        Box::pin(ready(Ok(None)))
    }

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

    /// 索引新增或重建预览：重建时先删除旧索引。
    /// 先完成 CREATE 校验，再读取删除旧索引所需的元数据。
    /// 执行时须整体成功或失败，因此无法把多条 DDL 放进事务的 MySQL 改用单条语句。
    fn index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            let mut sqls = self.create_index_sqls(database, table, request)?;
            if let Some(name) = original_name {
                let drop_sql = self.drop_index_sql(database, table, name).await?;
                if let Some(include) = self
                    .index_include_clause(database, table, name, &request.columns)
                    .await?
                {
                    sqls[0].push_str(&format!(" {include}"));
                }
                if let Some(predicate) = self.index_predicate(database, table, name).await? {
                    sqls[0].push_str(&format!(" WHERE {predicate}"));
                }
                sqls.insert(0, drop_sql);
            }
            Ok(sqls)
        })
    }
}

const POSTGRES_CHARSET_UNSUPPORTED: &str =
    "PostgreSQL schema 不支持修改字符集/排序规则，请通过数据库（cluster）级别配置";
const POSTGRES_ENGINE_UNSUPPORTED: &str = "PostgreSQL 不支持修改存储引擎";
const SQLSERVER_CHARSET_UNSUPPORTED: &str = "SQL Server 暂不支持修改数据库字符集/排序规则";
const SQLITE_FOREIGN_KEY_WRITE_UNSUPPORTED: &str =
    "SQLite 暂不支持通过当前入口新增或删除外键，请通过重建表结构完成该操作";
const SQLSERVER_DROP_ROUTINE_UNSUPPORTED: &str =
    "SQL Server 存储过程/函数当前仅支持列表和定义查看，请使用 SQL 编辑器执行删除";
const EVENT_UNSUPPORTED: &str = "当前数据库类型不支持 EVENT 管理";
const CLICKHOUSE_ROW_MUTATION_UNSUPPORTED: &str = "ClickHouse 暂不支持表格行级更新/删除，请使用 SQL 编辑器执行明确的 ALTER TABLE ... UPDATE/DELETE mutation";
const CLICKHOUSE_CHARSET_UNSUPPORTED: &str = "ClickHouse 不支持修改数据库字符集/排序规则";
const CLICKHOUSE_ENGINE_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板修改表引擎，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const POSTGRES_COLUMN_PLACEMENT_UNSUPPORTED: &str =
    "PostgreSQL 不支持调整列顺序，请通过新增列后逐列迁移数据来实现";
const SQLITE_ALTER_COLUMN_UNSUPPORTED: &str =
    "SQLite 暂不支持修改列定义，请通过新建表迁移数据完成该操作";
const CLICKHOUSE_ADD_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板新增列，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板修改列定义或列顺序，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_DROP_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板删除列，请使用 SQL 编辑器执行明确的 ALTER TABLE";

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

fn validate_column(column_type: &str, extra: &str) -> Result<(), String> {
    validate_column_type(column_type)?;
    validate_column_extra(extra)
}

fn validate_postgres_alter_column(request: &AlterColumnRequest) -> Result<(), String> {
    validate_column(&request.column_type, &request.extra)?;
    // PostgreSQL 不支持像 MySQL 那样的 FIRST/AFTER 列重排。
    if request.column_placement.is_some() {
        return Err(POSTGRES_COLUMN_PLACEMENT_UNSUPPORTED.to_string());
    }
    Ok(())
}

pub struct MySqlDatabaseAdapter {
    pool: Pool,
}

pub struct PostgresDatabaseAdapter {
    handle: PostgresPoolHandle,
}

pub struct SqliteDatabaseAdapter {
    pool: SqlitePool,
}

pub struct SqlServerDatabaseAdapter {
    pool: SqlServerPool,
}

pub struct ClickHouseDatabaseAdapter {
    handle: ClickHousePoolHandle,
}

impl MySqlDatabaseAdapter {
    pub fn new(pool: Pool) -> Self {
        Self { pool }
    }
}

impl DatabaseAdapter for MySqlDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::MySql
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(mysql_metadata::ping_pool(&self.pool))
    }

    fn close(&self) -> DdlFuture<'_, ()> {
        Box::pin(async {
            self.pool
                .clone()
                .disconnect()
                .await
                .map_err(|e| format!("断开连接失败: {}", e))
        })
    }

    fn list_databases<'a>(&'a self) -> DdlFuture<'a, Vec<String>> {
        Box::pin(mysql_metadata::list_databases(&self.pool))
    }

    fn list_tables_batch<'a>(
        &'a self,
        databases: &'a [String],
    ) -> DdlFuture<'a, Vec<DatabaseTableList>> {
        Box::pin(mysql_metadata::list_tables_batch(&self.pool, databases))
    }

    fn table_structure<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ColumnInfo>> {
        Box::pin(mysql_metadata::get_table_structure(
            &self.pool, database, table,
        ))
    }

    fn sql_completion_metadata<'a>(
        &'a self,
        database: Option<&'a str>,
    ) -> DdlFuture<'a, SqlCompletionMetadata> {
        Box::pin(mysql_metadata::get_sql_completion_metadata(
            &self.pool,
            database.map(str::to_string),
        ))
    }

    fn table_definition<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, String> {
        Box::pin(mysql_metadata::get_table_definition(
            &self.pool, database, table,
        ))
    }

    fn database_info<'a>(&'a self, database: &'a str) -> DdlFuture<'a, DatabaseInfo> {
        Box::pin(mysql_metadata::get_database_info(&self.pool, database))
    }

    fn primary_keys<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, Vec<String>> {
        Box::pin(mysql_metadata::fetch_primary_keys(
            &self.pool, database, table,
        ))
    }

    fn schema_snapshot<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableSnapshot>> {
        Box::pin(schema_compare::mysql::load_snapshot(&self.pool, database))
    }

    fn sync_dialect(&self) -> &'static dyn SyncDialect {
        &schema_sync::mysql::MySqlSyncDialect
    }

    fn sync_metadata<'a>(
        &'a self,
        database: &'a str,
    ) -> DdlFuture<'a, BTreeMap<String, TableSyncMetadata>> {
        Box::pin(schema_sync::mysql::load_metadata(&self.pool, database))
    }

    fn execute_sync_statement<'a>(&'a self, sql: &'a str) -> DdlFuture<'a> {
        Box::pin(schema_sync::mysql::execute_statement(&self.pool, sql))
    }

    fn create_database<'a>(&'a self, name: &'a str, charset: DatabaseCharset<'a>) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::create_database(
            &self.pool,
            name,
            charset.character_set,
            charset.collation,
        ))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::drop_database(&self.pool, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        charset: DatabaseCharset<'a>,
        on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::rename_database(
            &self.pool,
            old_name,
            new_name,
            charset.character_set,
            charset.collation,
            on_committed,
        ))
    }

    fn alter_database_charset<'a>(
        &'a self,
        database: &'a str,
        charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::alter_database_charset(
            &self.pool,
            database,
            charset.character_set,
            charset.collation,
        ))
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        engine: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::alter_table_engine(
            &self.pool, database, table, engine,
        ))
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            mysql_ddl::add_column(&self.pool, database, table, request).await
        })
    }

    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            mysql_ddl::alter_column(&self.pool, database, table, request, on_committed).await
        })
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_ddl::drop_column(&self.pool, database, table, column))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![mysql_ddl::build_create_table_sql(database, request)?])
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(mysql_ddl::build_rename_table_sql(
            database, old_name, new_name,
        ))
    }

    fn alter_table_engine_sql(
        &self,
        database: &str,
        table: &str,
        engine: &str,
    ) -> Result<String, String> {
        mysql_ddl::build_alter_table_engine_sql(database, table, engine)
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        validate_column(&request.column_type, &request.extra)?;
        Ok(vec![mysql_ddl::build_add_column_sql(
            database, table, request,
        )])
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            mysql_ddl::preview_alter_column(&self.pool, database, table, request).await
        })
    }

    fn list_indexes<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<IndexInfo>> {
        Box::pin(mysql_objects::list_indexes(&self.pool, database, table))
    }

    fn create_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_objects::create_index(
            &self.pool, database, table, request,
        ))
    }

    fn rebuild_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            // MySQL 的 DDL 会隐式提交，因此重建只有一条语句。
            let sql =
                mysql_objects::build_rebuild_index_sql(database, table, original_name, request)?;
            mysql_ddl::run_sql(&self.pool, sql, "修改索引失败").await
        })
    }

    fn drop_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_objects::drop_index(
            &self.pool, database, table, index_name,
        ))
    }

    fn create_index_sqls(
        &self,
        database: &str,
        table: &str,
        request: &CreateIndexRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![mysql_objects::build_create_index_sql(
            database, table, request,
        )?])
    }

    fn drop_index_sql<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(ready(mysql_objects::build_drop_index_sql(
            database, table, index_name,
        )))
    }

    fn index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(ready(match original_name {
            None => self.create_index_sqls(database, table, request),
            Some(name) => mysql_objects::build_rebuild_index_sql(database, table, name, request)
                .map(|sql| vec![sql]),
        }))
    }

    fn index_predicate<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _index_name: &'a str,
    ) -> DdlFuture<'a, Option<String>> {
        // MySQL 没有部分索引。
        Box::pin(ready(Ok(None)))
    }

    fn list_foreign_keys<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ForeignKeyInfo>> {
        Box::pin(mysql_objects::list_foreign_keys(
            &self.pool, database, table,
        ))
    }

    fn sql_completion_foreign_keys<'a>(
        &'a self,
        namespace: &'a str,
    ) -> DdlFuture<'a, SqlCompletionForeignKeyResult> {
        Box::pin(async move {
            mysql_objects::list_sql_completion_foreign_keys(&self.pool, namespace)
                .await
                .map(SqlCompletionForeignKeyResult::ready)
        })
    }

    fn add_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddForeignKeyRequest,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_objects::add_foreign_key(
            &self.pool, database, table, request,
        ))
    }

    fn drop_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        constraint_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_objects::drop_foreign_key(
            &self.pool,
            database,
            table,
            constraint_name,
        ))
    }

    fn list_triggers<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<TriggerInfo>> {
        Box::pin(mysql_triggers::list_triggers(&self.pool, database, table))
    }

    fn trigger_definition<'a>(
        &'a self,
        database: &'a str,
        _table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(mysql_triggers::get_trigger_definition(
            &self.pool,
            database,
            trigger_name,
        ))
    }

    fn create_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_triggers::create_trigger(
            &self.pool, database, table, request,
        ))
    }

    fn rebuild_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_triggers::rebuild_trigger(
            &self.pool,
            database,
            table,
            original_name,
            request,
        ))
    }

    fn drop_trigger<'a>(
        &'a self,
        database: &'a str,
        _table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_triggers::drop_trigger(
            &self.pool,
            database,
            trigger_name,
        ))
    }

    fn trigger_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            match original_name {
                None => mysql_triggers::build_create_trigger_sql(database, table, request)
                    .map(|sql| vec![sql]),
                Some(name) => {
                    mysql_triggers::preview_rebuild_trigger(
                        &self.pool, database, table, name, request,
                    )
                    .await
                }
            }
        })
    }

    fn list_routines<'a>(
        &'a self,
        database: &'a str,
        routine_type: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<RoutineInfo>> {
        Box::pin(mysql_routines::list_routines(
            &self.pool,
            database,
            routine_type,
        ))
    }

    fn routine_definition<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a, String> {
        Box::pin(mysql_routines::get_routine_definition(
            &self.pool,
            database,
            routine_name,
            routine_type,
        ))
    }

    fn drop_routine<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_routines::drop_routine(
            &self.pool,
            database,
            routine_name,
            routine_type,
        ))
    }

    fn list_events<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<EventInfo>> {
        Box::pin(mysql_routines::list_events(&self.pool, database))
    }

    fn event_definition<'a>(
        &'a self,
        database: &'a str,
        event_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(mysql_routines::get_event_definition(
            &self.pool, database, event_name,
        ))
    }

    fn drop_event<'a>(&'a self, database: &'a str, event_name: &'a str) -> DdlFuture<'a> {
        Box::pin(mysql_routines::drop_event(&self.pool, database, event_name))
    }

    fn set_event_enabled<'a>(
        &'a self,
        database: &'a str,
        event_name: &'a str,
        enabled: bool,
    ) -> DdlFuture<'a> {
        Box::pin(mysql_routines::set_event_enabled(
            &self.pool, database, event_name, enabled,
        ))
    }

    fn query_table_count<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        where_clause: Option<String>,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, u64> {
        Box::pin(mysql_table_data::query_table_count(
            &self.pool,
            database,
            table,
            where_clause,
            &query.cancellation,
        ))
    }

    fn query_table_data<'a>(
        &'a self,
        request: &'a TableDataRequest,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, TablePageResult> {
        Box::pin(mysql_table_data::query_table_data(
            &self.pool,
            request,
            &query.cancellation,
        ))
    }

    fn query_full_rows<'a>(&'a self, request: FullRowsRequest) -> DdlFuture<'a, QueryResult> {
        Box::pin(mysql_table_data::query_full_rows(&self.pool, request))
    }

    fn execute_script<'a>(
        &'a self,
        script: &'a SqlScript,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, ScriptOutcome> {
        Box::pin(mysql_sql::execute_script(&self.pool, script, execution))
    }

    fn cancel_query<'a>(&'a self, execution: SqlExecution<'a>) -> DdlFuture<'a, bool> {
        Box::pin(
            execution
                .mysql_queries
                .cancel(execution.connection, execution.id),
        )
    }

    fn explain_sql<'a>(
        &'a self,
        database: Option<&'a str>,
        sql: &'a str,
        analyze: bool,
        read_only: bool,
    ) -> DdlFuture<'a, SqlExecuteResult> {
        Box::pin(mysql_sql::explain_sql(
            &self.pool, database, sql, analyze, read_only,
        ))
    }

    fn session_info<'a>(
        &'a self,
        database: Option<&'a str>,
        _read_only: bool,
    ) -> DdlFuture<'a, SessionInfo> {
        Box::pin(mysql_sql::get_session_info(&self.pool, database))
    }

    fn insert_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        values: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(mysql_rows::insert_row(&self.pool, database, table, values))
    }

    fn update_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: HashMap<String, JsonValue>,
        updates: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(mysql_rows::update_row(
            &self.pool,
            database,
            table,
            primary_keys,
            updates,
        ))
    }

    fn batch_update_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        rows: Vec<RowUpdate>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(mysql_rows::batch_update_rows(
            &self.pool, database, table, rows,
        ))
    }

    fn delete_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: Vec<HashMap<String, JsonValue>>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(mysql_rows::delete_rows(
            &self.pool,
            database,
            table,
            primary_keys,
        ))
    }

    fn export_sql<'a>(
        &'a self,
        options: SqlExportOptions<'a>,
        file: SqlExportFile,
    ) -> DdlFuture<'a, SqlExportSummary> {
        Box::pin(sql_export::mysql::export(&self.pool, options, file))
    }

    fn validate_sql_import(&self, _transactional: bool) -> Result<(), String> {
        Ok(())
    }

    fn import_sql<'a>(&'a self, request: SqlImportRequest) -> DdlFuture<'a, TxRunOutcome> {
        Box::pin(sql_import::mysql::import(&self.pool, request))
    }
}

impl PostgresDatabaseAdapter {
    pub fn new(handle: PostgresPoolHandle) -> Self {
        Self { handle }
    }
}

impl DatabaseAdapter for PostgresDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::Postgres
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(postgres::ping_pool(&self.handle.pool))
    }

    fn close(&self) -> DdlFuture<'_, ()> {
        Box::pin(async {
            self.handle.pool.close();
            Ok(())
        })
    }

    fn list_databases<'a>(&'a self) -> DdlFuture<'a, Vec<String>> {
        Box::pin(postgres::list_schemas(&self.handle.pool))
    }

    fn list_tables_batch<'a>(
        &'a self,
        databases: &'a [String],
    ) -> DdlFuture<'a, Vec<DatabaseTableList>> {
        Box::pin(postgres::list_tables_batch(&self.handle.pool, databases))
    }

    fn table_structure<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ColumnInfo>> {
        Box::pin(postgres::get_table_structure(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn sql_completion_metadata<'a>(
        &'a self,
        database: Option<&'a str>,
    ) -> DdlFuture<'a, SqlCompletionMetadata> {
        Box::pin(postgres::get_sql_completion_metadata(
            &self.handle.pool,
            database.map(str::to_string),
        ))
    }

    fn table_definition<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, String> {
        Box::pin(postgres_ddl::get_table_definition(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn database_info<'a>(&'a self, database: &'a str) -> DdlFuture<'a, DatabaseInfo> {
        Box::pin(ready(Ok(database_info_without_charset(database))))
    }

    fn primary_keys<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, Vec<String>> {
        Box::pin(postgres::fetch_primary_keys(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn schema_snapshot<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableSnapshot>> {
        Box::pin(schema_compare::postgres::load_snapshot(
            &self.handle.pool,
            database,
        ))
    }

    fn sync_dialect(&self) -> &'static dyn SyncDialect {
        &schema_sync::postgres::PostgresSyncDialect
    }

    fn sync_metadata<'a>(
        &'a self,
        database: &'a str,
    ) -> DdlFuture<'a, BTreeMap<String, TableSyncMetadata>> {
        Box::pin(schema_sync::postgres::load_metadata(
            &self.handle.pool,
            database,
        ))
    }

    fn execute_sync_statement<'a>(&'a self, sql: &'a str) -> DdlFuture<'a> {
        Box::pin(schema_sync::postgres::execute_statement(
            &self.handle.pool,
            sql,
        ))
    }

    fn create_database<'a>(
        &'a self,
        name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::create_schema(&self.handle.pool, name))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::drop_schema(&self.handle.pool, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::rename_schema(
            &self.handle.pool,
            old_name,
            new_name,
        ))
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(POSTGRES_CHARSET_UNSUPPORTED)
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::create_table(
            &self.handle.pool,
            database,
            request,
        ))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::drop_table(&self.handle.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::truncate_table(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::rename_table(
            &self.handle.pool,
            database,
            old_name,
            new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(POSTGRES_ENGINE_UNSUPPORTED)
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        // PostgreSQL 总是在末尾添加列，`after_column` 不生效。
        Box::pin(async move {
            validate_column(&request.column_type, &request.extra)?;
            postgres_ddl::add_column(&self.handle.pool, database, table, request).await
        })
    }

    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_postgres_alter_column(request)?;
            postgres_ddl::alter_column(&self.handle.pool, database, table, request).await
        })
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_ddl::drop_column(
            &self.handle.pool,
            database,
            table,
            column,
        ))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        let (create, after) = postgres_ddl::build_create_table_sqls(database, request)?;
        Ok(std::iter::once(create).chain(after).collect())
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(postgres_ddl::build_rename_table_sql(
            database, old_name, new_name,
        ))
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(POSTGRES_ENGINE_UNSUPPORTED.to_string())
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        validate_column(&request.column_type, &request.extra)?;
        Ok(postgres_ddl::build_add_column_sqls(
            database, table, request,
        ))
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_postgres_alter_column(request)?;
            postgres_ddl::preview_alter_column(&self.handle.pool, database, table, request).await
        })
    }

    fn list_indexes<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<IndexInfo>> {
        Box::pin(postgres_objects::list_indexes(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn create_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::create_index(
            &self.handle.pool,
            database,
            table,
            request,
        ))
    }

    fn rebuild_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            let sqls = self
                .index_sqls(database, table, request, Some(original_name))
                .await?;
            postgres_ddl::run_sqls(&self.handle.pool, "修改索引", &sqls).await
        })
    }

    fn drop_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::drop_index(
            &self.handle.pool,
            database,
            table,
            index_name,
        ))
    }

    fn create_index_sqls(
        &self,
        database: &str,
        table: &str,
        request: &CreateIndexRequest,
    ) -> Result<Vec<String>, String> {
        postgres_objects::build_create_index_sqls(database, table, request)
    }

    fn drop_index_sql<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(postgres_objects::preview_drop_index(
            &self.handle.pool,
            database,
            table,
            index_name,
        ))
    }

    fn index_predicate<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, Option<String>> {
        Box::pin(postgres_objects::index_predicate(
            &self.handle.pool,
            database,
            table,
            index_name,
        ))
    }

    fn index_include_clause<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
        key_columns: &'a [CreateIndexColumn],
    ) -> DdlFuture<'a, Option<String>> {
        Box::pin(postgres_objects::index_include_clause(
            &self.handle.pool,
            database,
            table,
            index_name,
            key_columns,
        ))
    }

    fn list_foreign_keys<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ForeignKeyInfo>> {
        Box::pin(postgres_objects::list_foreign_keys(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn sql_completion_foreign_keys<'a>(
        &'a self,
        namespace: &'a str,
    ) -> DdlFuture<'a, SqlCompletionForeignKeyResult> {
        Box::pin(async move {
            postgres_objects::list_sql_completion_foreign_keys(&self.handle.pool, namespace)
                .await
                .map(SqlCompletionForeignKeyResult::ready)
        })
    }

    fn add_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddForeignKeyRequest,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::add_foreign_key(
            &self.handle.pool,
            database,
            table,
            request,
        ))
    }

    fn drop_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        constraint_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::drop_foreign_key(
            &self.handle.pool,
            database,
            table,
            constraint_name,
        ))
    }

    fn list_triggers<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<TriggerInfo>> {
        Box::pin(postgres_objects::list_triggers(
            &self.handle.pool,
            database,
            table,
        ))
    }

    fn trigger_definition<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(postgres_objects::get_trigger_definition(
            &self.handle.pool,
            database,
            table,
            trigger_name,
        ))
    }

    fn create_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::create_trigger(
            &self.handle.pool,
            database,
            table,
            request,
        ))
    }

    fn rebuild_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            let sqls = self
                .trigger_sqls(database, table, request, Some(original_name))
                .await?;
            postgres_ddl::run_sqls(&self.handle.pool, "修改触发器", &sqls).await
        })
    }

    fn drop_trigger<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::drop_trigger(
            &self.handle.pool,
            database,
            table,
            trigger_name,
        ))
    }

    fn trigger_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            postgres_objects::validate_trigger_params(request)?;
            let create_sql = postgres_objects::build_create_trigger_sql(database, table, request);
            let mut sqls = Vec::new();
            if let Some(name) = original_name {
                sqls.push(postgres_objects::build_drop_trigger_sql(
                    database, table, name,
                )?);
            }
            sqls.push(create_sql);
            Ok(sqls)
        })
    }

    fn list_routines<'a>(
        &'a self,
        database: &'a str,
        routine_type: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<RoutineInfo>> {
        Box::pin(postgres_objects::list_routines(
            &self.handle.pool,
            database,
            routine_type,
        ))
    }

    fn routine_definition<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a, String> {
        Box::pin(postgres_objects::get_routine_definition(
            &self.handle.pool,
            database,
            routine_name,
            routine_type,
            identity_arguments,
        ))
    }

    fn drop_routine<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a> {
        Box::pin(postgres_objects::drop_routine(
            &self.handle.pool,
            database,
            routine_name,
            routine_type,
            identity_arguments,
        ))
    }

    fn list_events<'a>(&'a self, _database: &'a str) -> DdlFuture<'a, Vec<EventInfo>> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn event_definition<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn drop_event<'a>(&'a self, _database: &'a str, _event_name: &'a str) -> DdlFuture<'a> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn set_event_enabled<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
        _enabled: bool,
    ) -> DdlFuture<'a> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn query_table_count<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        where_clause: Option<String>,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, u64> {
        Box::pin(postgres::query_table_count(
            &self.handle,
            database,
            table,
            where_clause,
            &query.cancellation,
        ))
    }

    fn query_table_data<'a>(
        &'a self,
        request: &'a TableDataRequest,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, TablePageResult> {
        Box::pin(postgres::query_table_data(
            &self.handle,
            request,
            &query.cancellation,
        ))
    }

    fn query_full_rows<'a>(&'a self, request: FullRowsRequest) -> DdlFuture<'a, QueryResult> {
        Box::pin(async move {
            let FullRowsRequest {
                database,
                table,
                primary_key_column,
                primary_key_values,
                primary_keys,
                ..
            } = request;
            let pool = &self.handle.pool;
            match primary_keys {
                Some(keys) => {
                    postgres::query_full_rows_by_primary_keys(pool, &database, &table, keys).await
                }
                None => {
                    postgres::query_full_rows(
                        pool,
                        &database,
                        &table,
                        &primary_key_column,
                        primary_key_values,
                    )
                    .await
                }
            }
        })
    }

    fn execute_script<'a>(
        &'a self,
        script: &'a SqlScript,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, ScriptOutcome> {
        Box::pin(postgres::execute_script(&self.handle, script, execution))
    }

    fn cancel_query<'a>(&'a self, execution: SqlExecution<'a>) -> DdlFuture<'a, bool> {
        Box::pin(execution.cancel_running())
    }

    fn explain_sql<'a>(
        &'a self,
        database: Option<&'a str>,
        sql: &'a str,
        analyze: bool,
        read_only: bool,
    ) -> DdlFuture<'a, SqlExecuteResult> {
        Box::pin(postgres::explain_sql(
            &self.handle,
            database,
            sql,
            analyze,
            read_only,
        ))
    }

    fn session_info<'a>(
        &'a self,
        database: Option<&'a str>,
        _read_only: bool,
    ) -> DdlFuture<'a, SessionInfo> {
        Box::pin(postgres::get_session_info(&self.handle.pool, database))
    }

    fn insert_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        values: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(postgres::insert_row(
            &self.handle.pool,
            database,
            table,
            values,
        ))
    }

    fn update_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: HashMap<String, JsonValue>,
        updates: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(postgres::update_row(
            &self.handle.pool,
            database,
            table,
            primary_keys,
            updates,
        ))
    }

    fn batch_update_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        rows: Vec<RowUpdate>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(postgres::batch_update_rows(
            &self.handle.pool,
            database,
            table,
            rows,
        ))
    }

    fn delete_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: Vec<HashMap<String, JsonValue>>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(postgres::delete_rows(
            &self.handle.pool,
            database,
            table,
            primary_keys,
        ))
    }

    fn export_sql<'a>(
        &'a self,
        options: SqlExportOptions<'a>,
        file: SqlExportFile,
    ) -> DdlFuture<'a, SqlExportSummary> {
        Box::pin(sql_export::postgres::export(&self.handle, options, file))
    }

    fn validate_sql_import(&self, _transactional: bool) -> Result<(), String> {
        Ok(())
    }

    fn import_sql<'a>(&'a self, request: SqlImportRequest) -> DdlFuture<'a, TxRunOutcome> {
        Box::pin(sql_import::postgres::import(&self.handle, request))
    }
}

impl SqliteDatabaseAdapter {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

impl DatabaseAdapter for SqliteDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::Sqlite
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(sqlite::ping_pool(&self.pool))
    }

    fn close(&self) -> DdlFuture<'_, ()> {
        Box::pin(sqlite::close_pool(&self.pool))
    }

    fn list_databases<'a>(&'a self) -> DdlFuture<'a, Vec<String>> {
        Box::pin(sqlite::list_databases(&self.pool))
    }

    fn list_tables_batch<'a>(
        &'a self,
        databases: &'a [String],
    ) -> DdlFuture<'a, Vec<DatabaseTableList>> {
        Box::pin(sqlite::list_tables_batch(&self.pool, databases))
    }

    fn table_structure<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ColumnInfo>> {
        Box::pin(sqlite::get_table_structure(&self.pool, database, table))
    }

    fn sql_completion_metadata<'a>(
        &'a self,
        database: Option<&'a str>,
    ) -> DdlFuture<'a, SqlCompletionMetadata> {
        Box::pin(sqlite::get_sql_completion_metadata(
            &self.pool,
            database.map(str::to_string),
        ))
    }

    fn table_definition<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::sqlite_unsupported_error())
    }

    fn database_info<'a>(&'a self, _database: &'a str) -> DdlFuture<'a, DatabaseInfo> {
        unsupported(DatabasePoolHandle::sqlite_unsupported_error())
    }

    fn primary_keys<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, Vec<String>> {
        Box::pin(sqlite::get_primary_keys(&self.pool, database, table))
    }

    fn schema_snapshot<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableSnapshot>> {
        Box::pin(schema_compare::sqlite::load_snapshot(&self.pool, database))
    }

    fn sync_dialect(&self) -> &'static dyn SyncDialect {
        &schema_sync::sqlite::SqliteSyncDialect
    }

    fn sync_metadata<'a>(
        &'a self,
        database: &'a str,
    ) -> DdlFuture<'a, BTreeMap<String, TableSyncMetadata>> {
        Box::pin(schema_sync::sqlite::load_metadata(&self.pool, database))
    }

    fn execute_sync_statement<'a>(&'a self, sql: &'a str) -> DdlFuture<'a> {
        Box::pin(schema_sync::sqlite::execute_statement(&self.pool, sql))
    }

    fn create_database<'a>(
        &'a self,
        _name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn drop_database<'a>(&'a self, _database: &'a str) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn rename_database<'a>(
        &'a self,
        _old_name: &'a str,
        _new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlite::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlite::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::add_column(&self.pool, database, table, request))
    }

    fn alter_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        unsupported(SQLITE_ALTER_COLUMN_UNSUPPORTED)
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::drop_column(&self.pool, database, table, column))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![sqlite::build_create_table_sql(database, request)?])
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(sqlite::build_rename_table_sql(database, old_name, new_name))
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(DatabasePoolHandle::sqlite_write_unsupported_error())
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![sqlite::build_add_column_sql(
            database, table, request,
        )?])
    }

    fn alter_column_sqls<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        unsupported(SQLITE_ALTER_COLUMN_UNSUPPORTED)
    }

    fn list_indexes<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<IndexInfo>> {
        Box::pin(sqlite::list_indexes(&self.pool, database, table))
    }

    fn create_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::create_index(&self.pool, database, table, request))
    }

    fn rebuild_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            let sqls = self
                .index_sqls(database, table, request, Some(original_name))
                .await?;
            sqlite::execute_ddl_transaction(&self.pool, "修改索引", sqls).await
        })
    }

    fn drop_index<'a>(
        &'a self,
        database: &'a str,
        _table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::delete_index(&self.pool, database, index_name))
    }

    fn create_index_sqls(
        &self,
        database: &str,
        table: &str,
        request: &CreateIndexRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![sqlite::build_sqlite_create_index_sql(
            database, table, request,
        )?])
    }

    fn drop_index_sql<'a>(
        &'a self,
        database: &'a str,
        _table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(ready(sqlite::build_drop_index_sql(database, index_name)))
    }

    fn index_predicate<'a>(
        &'a self,
        database: &'a str,
        _table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, Option<String>> {
        Box::pin(sqlite::index_predicate(&self.pool, database, index_name))
    }

    fn list_foreign_keys<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ForeignKeyInfo>> {
        Box::pin(sqlite::list_foreign_keys(&self.pool, database, table))
    }

    fn sql_completion_foreign_keys<'a>(
        &'a self,
        namespace: &'a str,
    ) -> DdlFuture<'a, SqlCompletionForeignKeyResult> {
        Box::pin(async move {
            sqlite::list_sql_completion_foreign_keys(&self.pool, namespace)
                .await
                .map(SqlCompletionForeignKeyResult::ready)
        })
    }

    fn add_foreign_key<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AddForeignKeyRequest,
    ) -> DdlFuture<'a> {
        unsupported(SQLITE_FOREIGN_KEY_WRITE_UNSUPPORTED)
    }

    fn drop_foreign_key<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _constraint_name: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(SQLITE_FOREIGN_KEY_WRITE_UNSUPPORTED)
    }

    fn list_triggers<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<TriggerInfo>> {
        Box::pin(sqlite::list_triggers(&self.pool, database, table))
    }

    fn trigger_definition<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(sqlite::get_trigger_definition(
            &self.pool,
            database,
            trigger_name,
            table,
        ))
    }

    fn create_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::create_trigger(&self.pool, database, table, request))
    }

    fn rebuild_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            let sqls = self
                .trigger_sqls(database, table, request, Some(original_name))
                .await?;
            sqlite::execute_ddl_transaction(&self.pool, "修改触发器", sqls).await
        })
    }

    fn drop_trigger<'a>(
        &'a self,
        database: &'a str,
        _table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlite::drop_trigger(&self.pool, database, trigger_name))
    }

    fn trigger_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            let create_sql = sqlite::build_sqlite_create_trigger_sql(database, table, request)?;
            let mut sqls = Vec::new();
            if let Some(name) = original_name {
                sqls.push(sqlite::build_drop_trigger_sql(database, name)?);
            }
            sqls.push(create_sql);
            Ok(sqls)
        })
    }

    fn list_routines<'a>(
        &'a self,
        _database: &'a str,
        _routine_type: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<RoutineInfo>> {
        unsupported(DatabasePoolHandle::sqlite_unsupported_error())
    }

    fn routine_definition<'a>(
        &'a self,
        _database: &'a str,
        _routine_name: &'a str,
        _routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::sqlite_unsupported_error())
    }

    fn drop_routine<'a>(
        &'a self,
        _database: &'a str,
        _routine_name: &'a str,
        _routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlite_unsupported_error())
    }

    fn list_events<'a>(&'a self, _database: &'a str) -> DdlFuture<'a, Vec<EventInfo>> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn event_definition<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn drop_event<'a>(&'a self, _database: &'a str, _event_name: &'a str) -> DdlFuture<'a> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn set_event_enabled<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
        _enabled: bool,
    ) -> DdlFuture<'a> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn query_table_count<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        where_clause: Option<String>,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlite::query_table_count(
            &self.pool,
            database,
            table,
            where_clause,
            &query.cancellation,
        ))
    }

    fn query_table_data<'a>(
        &'a self,
        request: &'a TableDataRequest,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, TablePageResult> {
        Box::pin(async move {
            sqlite::query_table_data(&self.pool, request, &query.cancellation)
                .await
                .map(Into::into)
        })
    }

    fn query_full_rows<'a>(&'a self, request: FullRowsRequest) -> DdlFuture<'a, QueryResult> {
        Box::pin(async move {
            let FullRowsRequest {
                database,
                table,
                primary_key_column,
                primary_key_values,
                primary_keys,
                ..
            } = request;
            match primary_keys {
                Some(keys) => {
                    sqlite::query_full_rows_by_primary_keys(&self.pool, &database, &table, keys)
                        .await
                }
                None => {
                    sqlite::query_full_rows(
                        &self.pool,
                        &database,
                        &table,
                        &primary_key_column,
                        primary_key_values,
                    )
                    .await
                }
            }
        })
    }

    fn execute_script<'a>(
        &'a self,
        script: &'a SqlScript,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, ScriptOutcome> {
        Box::pin(sqlite::execute_script(&self.pool, script, execution))
    }

    fn cancel_query<'a>(&'a self, execution: SqlExecution<'a>) -> DdlFuture<'a, bool> {
        Box::pin(execution.cancel_running())
    }

    fn explain_sql<'a>(
        &'a self,
        _database: Option<&'a str>,
        sql: &'a str,
        analyze: bool,
        _read_only: bool,
    ) -> DdlFuture<'a, SqlExecuteResult> {
        Box::pin(async move {
            validate_sql_input(sql)?;
            sqlite::explain_sql_on_pool(&self.pool, sql, analyze, Instant::now()).await
        })
    }

    fn session_info<'a>(
        &'a self,
        database: Option<&'a str>,
        read_only: bool,
    ) -> DdlFuture<'a, SessionInfo> {
        Box::pin(sqlite::get_session_info(
            &self.pool,
            database.map(str::to_string),
            None,
            read_only,
        ))
    }

    fn insert_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        values: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlite::insert_row(&self.pool, database, table, values))
    }

    fn update_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: HashMap<String, JsonValue>,
        updates: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlite::update_row(
            &self.pool,
            database,
            table,
            primary_keys,
            updates,
        ))
    }

    fn batch_update_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        rows: Vec<RowUpdate>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlite::batch_update_rows(&self.pool, database, table, rows))
    }

    fn delete_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: Vec<HashMap<String, JsonValue>>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlite::delete_rows(
            &self.pool,
            database,
            table,
            primary_keys,
        ))
    }

    fn export_sql<'a>(
        &'a self,
        options: SqlExportOptions<'a>,
        file: SqlExportFile,
    ) -> DdlFuture<'a, SqlExportSummary> {
        Box::pin(sql_export::sqlite::export(&self.pool, options, file))
    }

    fn validate_sql_import(&self, _transactional: bool) -> Result<(), String> {
        Ok(())
    }

    fn import_sql<'a>(&'a self, request: SqlImportRequest) -> DdlFuture<'a, TxRunOutcome> {
        Box::pin(sql_import::sqlite::import(&self.pool, request))
    }
}

impl SqlServerDatabaseAdapter {
    pub fn new(pool: SqlServerPool) -> Self {
        Self { pool }
    }
}

impl DatabaseAdapter for SqlServerDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::SqlServer
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(sqlserver::ping_pool(&self.pool))
    }

    fn close(&self) -> DdlFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn list_databases<'a>(&'a self) -> DdlFuture<'a, Vec<String>> {
        Box::pin(sqlserver::list_schemas(&self.pool))
    }

    fn list_tables_batch<'a>(
        &'a self,
        databases: &'a [String],
    ) -> DdlFuture<'a, Vec<DatabaseTableList>> {
        Box::pin(sqlserver::list_tables_batch(&self.pool, databases))
    }

    fn table_structure<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ColumnInfo>> {
        Box::pin(sqlserver::get_table_structure(&self.pool, database, table))
    }

    fn sql_completion_metadata<'a>(
        &'a self,
        database: Option<&'a str>,
    ) -> DdlFuture<'a, SqlCompletionMetadata> {
        Box::pin(sqlserver::get_sql_completion_metadata(
            &self.pool,
            database.map(str::to_string),
        ))
    }

    fn table_definition<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::sqlserver_unsupported_error())
    }

    fn database_info<'a>(&'a self, _database: &'a str) -> DdlFuture<'a, DatabaseInfo> {
        unsupported(DatabasePoolHandle::sqlserver_unsupported_error())
    }

    fn primary_keys<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, Vec<String>> {
        Box::pin(sqlserver::fetch_edit_locator(&self.pool, database, table))
    }

    fn schema_snapshot<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableSnapshot>> {
        Box::pin(schema_compare::sqlserver::load_snapshot(
            &self.pool, database,
        ))
    }

    fn sync_dialect(&self) -> &'static dyn SyncDialect {
        &schema_sync::sqlserver::SqlServerSyncDialect
    }

    fn sync_metadata<'a>(
        &'a self,
        database: &'a str,
    ) -> DdlFuture<'a, BTreeMap<String, TableSyncMetadata>> {
        Box::pin(schema_sync::sqlserver::load_metadata(&self.pool, database))
    }

    fn execute_sync_statement<'a>(&'a self, sql: &'a str) -> DdlFuture<'a> {
        Box::pin(schema_sync::sqlserver::execute_statement(&self.pool, sql))
    }

    fn create_database<'a>(
        &'a self,
        name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::create_schema(&self.pool, name))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::drop_schema(&self.pool, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::rename_schema(&self.pool, old_name, new_name))
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(SQLSERVER_CHARSET_UNSUPPORTED)
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::create_table(&self.pool, database, request))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::drop_table(&self.pool, database, table))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::truncate_table(&self.pool, database, table))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::rename_table(
            &self.pool, database, old_name, new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::sqlserver_write_unsupported_error())
    }

    fn add_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column_type(&request.column_type)?;
            sqlserver_ddl::add_column(&self.pool, database, table, request).await
        })
    }

    fn alter_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            validate_column_type(&request.column_type)?;
            sqlserver_ddl::alter_column(&self.pool, database, table, request).await
        })
    }

    fn drop_column<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        column: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_ddl::drop_column(
            &self.pool, database, table, column,
        ))
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        let (create, after) = sqlserver_ddl::build_create_table_sqls(database, request)?;
        Ok(std::iter::once(create).chain(after).collect())
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        Ok(sqlserver_ddl::build_rename_table_sql(
            database, old_name, new_name,
        ))
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(DatabasePoolHandle::sqlserver_write_unsupported_error())
    }

    fn add_column_sqls(
        &self,
        database: &str,
        table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        validate_column_type(&request.column_type)?;
        sqlserver_ddl::build_add_column_sqls(database, table, request)
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_column_type(&request.column_type)?;
            sqlserver_ddl::preview_alter_column(&self.pool, database, table, request).await
        })
    }

    fn list_indexes<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<IndexInfo>> {
        Box::pin(sqlserver_objects::list_indexes(&self.pool, database, table))
    }

    fn create_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_objects::create_index(
            &self.pool, database, table, request,
        ))
    }

    fn rebuild_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            let sqls = self
                .index_sqls(database, table, request, Some(original_name))
                .await?;
            sqlserver_ddl::run_sqls(&self.pool, "修改索引失败", &sqls).await
        })
    }

    fn drop_index<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_objects::drop_index(
            &self.pool, database, table, index_name,
        ))
    }

    fn create_index_sqls(
        &self,
        database: &str,
        table: &str,
        request: &CreateIndexRequest,
    ) -> Result<Vec<String>, String> {
        sqlserver_objects::build_create_index_sqls(database, table, request)
    }

    fn drop_index_sql<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(sqlserver_objects::preview_drop_index(
            &self.pool, database, table, index_name,
        ))
    }

    fn index_predicate<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
    ) -> DdlFuture<'a, Option<String>> {
        Box::pin(sqlserver_objects::index_predicate(
            &self.pool, database, table, index_name,
        ))
    }

    fn index_include_clause<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        index_name: &'a str,
        key_columns: &'a [CreateIndexColumn],
    ) -> DdlFuture<'a, Option<String>> {
        Box::pin(sqlserver_objects::index_include_clause(
            &self.pool,
            database,
            table,
            index_name,
            key_columns,
        ))
    }

    fn list_foreign_keys<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ForeignKeyInfo>> {
        Box::pin(sqlserver_objects::list_foreign_keys(
            &self.pool, database, table,
        ))
    }

    fn sql_completion_foreign_keys<'a>(
        &'a self,
        namespace: &'a str,
    ) -> DdlFuture<'a, SqlCompletionForeignKeyResult> {
        Box::pin(async move {
            sqlserver_objects::list_sql_completion_foreign_keys(&self.pool, namespace)
                .await
                .map(SqlCompletionForeignKeyResult::ready)
        })
    }

    fn add_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AddForeignKeyRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_objects::add_foreign_key(
            &self.pool, database, table, request,
        ))
    }

    fn drop_foreign_key<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        constraint_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_objects::drop_foreign_key(
            &self.pool,
            database,
            table,
            constraint_name,
        ))
    }

    fn list_triggers<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<TriggerInfo>> {
        Box::pin(sqlserver_objects::list_triggers(
            &self.pool, database, table,
        ))
    }

    fn trigger_definition<'a>(
        &'a self,
        database: &'a str,
        table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a, String> {
        Box::pin(sqlserver_objects::get_trigger_definition(
            &self.pool,
            database,
            table,
            trigger_name,
        ))
    }

    fn create_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_objects::create_trigger(
            &self.pool, database, table, request,
        ))
    }

    fn rebuild_trigger<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        Box::pin(async move {
            let sqls = self
                .trigger_sqls(database, table, request, Some(original_name))
                .await?;
            sqlserver_ddl::run_sqls(&self.pool, "修改触发器失败", &sqls).await
        })
    }

    fn drop_trigger<'a>(
        &'a self,
        database: &'a str,
        _table: Option<&'a str>,
        trigger_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(sqlserver_objects::drop_trigger(
            &self.pool,
            database,
            trigger_name,
        ))
    }

    fn trigger_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a CreateTriggerRequest,
        original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            let Some(name) = original_name else {
                return Ok(vec![sqlserver_objects::build_create_trigger_sql(
                    database, table, request,
                )?]);
            };
            // 重建时语句体取自原定义，不再套用新建时的 BEGIN ... END。
            let create_sql =
                sqlserver_objects::build_replacement_trigger_sql(database, table, request)?;
            Ok(vec![
                sqlserver_objects::build_drop_trigger_sql(database, name)?,
                create_sql,
            ])
        })
    }

    fn list_routines<'a>(
        &'a self,
        database: &'a str,
        routine_type: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<RoutineInfo>> {
        Box::pin(sqlserver_objects::list_routines(
            &self.pool,
            database,
            routine_type,
        ))
    }

    fn routine_definition<'a>(
        &'a self,
        database: &'a str,
        routine_name: &'a str,
        routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a, String> {
        Box::pin(sqlserver_objects::get_routine_definition(
            &self.pool,
            database,
            routine_name,
            routine_type,
        ))
    }

    fn drop_routine<'a>(
        &'a self,
        _database: &'a str,
        _routine_name: &'a str,
        _routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a> {
        unsupported(SQLSERVER_DROP_ROUTINE_UNSUPPORTED)
    }

    fn list_events<'a>(&'a self, _database: &'a str) -> DdlFuture<'a, Vec<EventInfo>> {
        unsupported(sqlserver_objects::sqlserver_events_unsupported())
    }

    fn event_definition<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(sqlserver_objects::sqlserver_events_unsupported())
    }

    fn drop_event<'a>(&'a self, _database: &'a str, _event_name: &'a str) -> DdlFuture<'a> {
        unsupported(sqlserver_objects::sqlserver_events_unsupported())
    }

    fn set_event_enabled<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
        _enabled: bool,
    ) -> DdlFuture<'a> {
        unsupported(sqlserver_objects::sqlserver_events_unsupported())
    }

    fn query_table_count<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        where_clause: Option<String>,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlserver::query_table_count(
            &self.pool,
            database,
            table,
            where_clause,
            &query.cancellation,
        ))
    }

    fn query_table_data<'a>(
        &'a self,
        request: &'a TableDataRequest,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, TablePageResult> {
        Box::pin(async move {
            sqlserver::query_table_data(&self.pool, request, &query.cancellation)
                .await
                .map(Into::into)
        })
    }

    fn query_full_rows<'a>(&'a self, request: FullRowsRequest) -> DdlFuture<'a, QueryResult> {
        Box::pin(async move {
            let FullRowsRequest {
                database,
                table,
                primary_key_column,
                primary_key_values,
                primary_keys,
                ..
            } = request;
            match primary_keys {
                Some(keys) => {
                    sqlserver::query_full_rows_by_primary_keys(&self.pool, &database, &table, keys)
                        .await
                }
                None => {
                    sqlserver::query_full_rows(
                        &self.pool,
                        &database,
                        &table,
                        &primary_key_column,
                        primary_key_values,
                    )
                    .await
                }
            }
        })
    }

    fn execute_script<'a>(
        &'a self,
        script: &'a SqlScript,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, ScriptOutcome> {
        Box::pin(sqlserver::execute_script(&self.pool, script, execution))
    }

    fn cancel_query<'a>(&'a self, execution: SqlExecution<'a>) -> DdlFuture<'a, bool> {
        Box::pin(async move {
            if execution.cancel_running().await? {
                return Ok(true);
            }
            Err(sqlserver::CANCEL_UNSUPPORTED.to_string())
        })
    }

    fn explain_sql<'a>(
        &'a self,
        _database: Option<&'a str>,
        sql: &'a str,
        analyze: bool,
        _read_only: bool,
    ) -> DdlFuture<'a, SqlExecuteResult> {
        Box::pin(async move {
            validate_sql_input(sql)?;
            sqlserver::explain_sql_on_pool(&self.pool, sql, analyze, Instant::now()).await
        })
    }

    fn session_info<'a>(
        &'a self,
        database: Option<&'a str>,
        read_only: bool,
    ) -> DdlFuture<'a, SessionInfo> {
        Box::pin(sqlserver::get_session_info(
            &self.pool,
            database.map(str::to_string),
            read_only,
        ))
    }

    fn insert_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        values: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlserver::insert_row(&self.pool, database, table, values))
    }

    fn update_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: HashMap<String, JsonValue>,
        updates: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlserver::update_row(
            &self.pool,
            database,
            table,
            primary_keys,
            updates,
        ))
    }

    fn batch_update_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        rows: Vec<RowUpdate>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlserver::batch_update_rows(
            &self.pool, database, table, rows,
        ))
    }

    fn delete_rows<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        primary_keys: Vec<HashMap<String, JsonValue>>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(sqlserver::delete_rows(
            &self.pool,
            database,
            table,
            primary_keys,
        ))
    }

    fn export_sql<'a>(
        &'a self,
        options: SqlExportOptions<'a>,
        file: SqlExportFile,
    ) -> DdlFuture<'a, SqlExportSummary> {
        Box::pin(sql_export::sqlserver::export(&self.pool, options, file))
    }

    fn validate_sql_import(&self, _transactional: bool) -> Result<(), String> {
        Ok(())
    }

    fn import_sql<'a>(&'a self, request: SqlImportRequest) -> DdlFuture<'a, TxRunOutcome> {
        Box::pin(sql_import::sqlserver::import(&self.pool, request))
    }
}

impl ClickHouseDatabaseAdapter {
    pub fn new(handle: ClickHousePoolHandle) -> Self {
        Self { handle }
    }
}

impl DatabaseAdapter for ClickHouseDatabaseAdapter {
    fn database_type(&self) -> DatabaseType {
        DatabaseType::ClickHouse
    }

    fn ping(&self) -> BoxFuture<'_, bool> {
        Box::pin(clickhouse::ping_pool(&self.handle.client))
    }

    fn close(&self) -> DdlFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn list_databases<'a>(&'a self) -> DdlFuture<'a, Vec<String>> {
        Box::pin(clickhouse::list_databases(&self.handle.client))
    }

    fn list_tables_batch<'a>(
        &'a self,
        databases: &'a [String],
    ) -> DdlFuture<'a, Vec<DatabaseTableList>> {
        Box::pin(clickhouse::list_tables_batch(
            &self.handle.client,
            databases,
        ))
    }

    fn table_structure<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
    ) -> DdlFuture<'a, Vec<ColumnInfo>> {
        Box::pin(clickhouse::get_table_structure(
            &self.handle.client,
            database,
            table,
        ))
    }

    fn sql_completion_metadata<'a>(
        &'a self,
        database: Option<&'a str>,
    ) -> DdlFuture<'a, SqlCompletionMetadata> {
        Box::pin(clickhouse::get_sql_completion_metadata(
            &self.handle.client,
            database.map(str::to_string),
        ))
    }

    fn table_definition<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn database_info<'a>(&'a self, database: &'a str) -> DdlFuture<'a, DatabaseInfo> {
        Box::pin(ready(Ok(database_info_without_charset(database))))
    }

    fn primary_keys<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a, Vec<String>> {
        Box::pin(clickhouse::fetch_primary_keys(
            &self.handle.client,
            database,
            table,
        ))
    }

    fn schema_snapshot<'a>(&'a self, database: &'a str) -> DdlFuture<'a, Vec<TableSnapshot>> {
        Box::pin(schema_compare::clickhouse::load_snapshot(
            &self.handle.client,
            database,
        ))
    }

    fn sync_dialect(&self) -> &'static dyn SyncDialect {
        &schema_sync::clickhouse::ClickHouseSyncDialect
    }

    fn sync_metadata<'a>(
        &'a self,
        database: &'a str,
    ) -> DdlFuture<'a, BTreeMap<String, TableSyncMetadata>> {
        Box::pin(schema_sync::clickhouse::load_metadata(
            &self.handle.client,
            database,
        ))
    }

    fn execute_sync_statement<'a>(&'a self, sql: &'a str) -> DdlFuture<'a> {
        Box::pin(schema_sync::clickhouse::execute_statement(
            &self.handle.client,
            sql,
        ))
    }

    fn create_database<'a>(
        &'a self,
        name: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::create_database(&self.handle.client, name))
    }

    fn drop_database<'a>(&'a self, database: &'a str) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::drop_database(&self.handle.client, database))
    }

    fn rename_database<'a>(
        &'a self,
        old_name: &'a str,
        new_name: &'a str,
        _charset: DatabaseCharset<'a>,
        _on_committed: &'a (dyn Fn(&str) + Send + Sync),
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::rename_database(
            &self.handle.client,
            old_name,
            new_name,
        ))
    }

    fn alter_database_charset<'a>(
        &'a self,
        _database: &'a str,
        _charset: DatabaseCharset<'a>,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_CHARSET_UNSUPPORTED)
    }

    fn create_table<'a>(
        &'a self,
        database: &'a str,
        request: &'a CreateTableRequest,
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::create_table(
            &self.handle.client,
            database,
            request,
        ))
    }

    fn drop_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::drop_table(
            &self.handle.client,
            database,
            table,
        ))
    }

    fn truncate_table<'a>(&'a self, database: &'a str, table: &'a str) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::truncate_table(
            &self.handle.client,
            database,
            table,
        ))
    }

    fn rename_table<'a>(
        &'a self,
        database: &'a str,
        old_name: &'a str,
        new_name: &'a str,
    ) -> DdlFuture<'a> {
        Box::pin(clickhouse_ddl::rename_table(
            &self.handle.client,
            database,
            old_name,
            new_name,
        ))
    }

    fn alter_table_engine<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _engine: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_ENGINE_UNSUPPORTED)
    }

    fn add_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AddColumnRequest,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_ADD_COLUMN_UNSUPPORTED)
    }

    fn alter_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
        _on_committed: &'a (dyn Fn() + Send + Sync),
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED)
    }

    fn drop_column<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _column: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(CLICKHOUSE_DROP_COLUMN_UNSUPPORTED)
    }

    fn create_table_sqls(
        &self,
        database: &str,
        request: &CreateTableRequest,
    ) -> Result<Vec<String>, String> {
        Ok(vec![clickhouse_ddl::build_create_table_sql(
            database, request,
        )?])
    }

    fn rename_table_sql(
        &self,
        database: &str,
        old_name: &str,
        new_name: &str,
    ) -> Result<String, String> {
        clickhouse_ddl::build_rename_table_sql(database, old_name, new_name)
    }

    fn alter_table_engine_sql(
        &self,
        _database: &str,
        _table: &str,
        _engine: &str,
    ) -> Result<String, String> {
        Err(CLICKHOUSE_ENGINE_UNSUPPORTED.to_string())
    }

    fn add_column_sqls(
        &self,
        _database: &str,
        _table: &str,
        request: &AddColumnRequest,
    ) -> Result<Vec<String>, String> {
        // 预览先报告列类型错误，执行则直接提示不支持。
        validate_column_type(&request.column_type)?;
        Err(CLICKHOUSE_ADD_COLUMN_UNSUPPORTED.to_string())
    }

    fn alter_column_sqls<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        unsupported(CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED)
    }

    fn list_indexes<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
    ) -> DdlFuture<'a, Vec<IndexInfo>> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn create_index<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn rebuild_index<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _original_name: &'a str,
        _request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn drop_index<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _index_name: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn create_index_sqls(
        &self,
        _database: &str,
        _table: &str,
        _request: &CreateIndexRequest,
    ) -> Result<Vec<String>, String> {
        Err(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn drop_index_sql<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _index_name: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn index_predicate<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _index_name: &'a str,
    ) -> DdlFuture<'a, Option<String>> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn list_foreign_keys<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
    ) -> DdlFuture<'a, Vec<ForeignKeyInfo>> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn sql_completion_foreign_keys<'a>(
        &'a self,
        _namespace: &'a str,
    ) -> DdlFuture<'a, SqlCompletionForeignKeyResult> {
        Box::pin(ready(Ok(SqlCompletionForeignKeyResult::unsupported())))
    }

    fn add_foreign_key<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a AddForeignKeyRequest,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn drop_foreign_key<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _constraint_name: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn list_triggers<'a>(
        &'a self,
        _database: &'a str,
        _table: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<TriggerInfo>> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn trigger_definition<'a>(
        &'a self,
        _database: &'a str,
        _table: Option<&'a str>,
        _trigger_name: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn create_trigger<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn rebuild_trigger<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _original_name: &'a str,
        _request: &'a CreateTriggerRequest,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn drop_trigger<'a>(
        &'a self,
        _database: &'a str,
        _table: Option<&'a str>,
        _trigger_name: &'a str,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn trigger_sqls<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _request: &'a CreateTriggerRequest,
        _original_name: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<String>> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn list_routines<'a>(
        &'a self,
        _database: &'a str,
        _routine_type: Option<&'a str>,
    ) -> DdlFuture<'a, Vec<RoutineInfo>> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn routine_definition<'a>(
        &'a self,
        _database: &'a str,
        _routine_name: &'a str,
        _routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a, String> {
        unsupported(DatabasePoolHandle::clickhouse_unsupported_error())
    }

    fn drop_routine<'a>(
        &'a self,
        _database: &'a str,
        _routine_name: &'a str,
        _routine_type: &'a str,
        _identity_arguments: Option<&'a str>,
    ) -> DdlFuture<'a> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
    }

    fn list_events<'a>(&'a self, _database: &'a str) -> DdlFuture<'a, Vec<EventInfo>> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn event_definition<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
    ) -> DdlFuture<'a, String> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn drop_event<'a>(&'a self, _database: &'a str, _event_name: &'a str) -> DdlFuture<'a> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn set_event_enabled<'a>(
        &'a self,
        _database: &'a str,
        _event_name: &'a str,
        _enabled: bool,
    ) -> DdlFuture<'a> {
        unsupported(EVENT_UNSUPPORTED)
    }

    fn query_table_count<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        where_clause: Option<String>,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, u64> {
        Box::pin(async move {
            let client = &self.handle.client;
            let where_clause = where_clause.as_deref();
            // 能被取消的查询才附加 query_id，以便取消时终止服务器上的查询。
            if query.is_registered() {
                clickhouse::query_table_count_cancellable(
                    client,
                    database,
                    table,
                    where_clause,
                    &query.cancellation,
                )
                .await
            } else {
                clickhouse::query_table_count(client, database, table, where_clause).await
            }
        })
    }

    fn query_table_data<'a>(
        &'a self,
        request: &'a TableDataRequest,
        query: &'a TableQueryGuard,
    ) -> DdlFuture<'a, TablePageResult> {
        Box::pin(async move {
            let client = &self.handle.client;
            let result = if query.is_registered() {
                clickhouse::query_table_data_cancellable(client, request, &query.cancellation).await
            } else {
                clickhouse::query_table_data(client, request).await
            };
            result.map(Into::into)
        })
    }

    fn query_full_rows<'a>(&'a self, request: FullRowsRequest) -> DdlFuture<'a, QueryResult> {
        Box::pin(async move {
            clickhouse::query_full_rows(
                &self.handle.client,
                &request.database,
                &request.table,
                &request.primary_key_column,
                request.primary_key_values,
                request.primary_keys,
            )
            .await
        })
    }

    fn execute_script<'a>(
        &'a self,
        script: &'a SqlScript,
        execution: Option<SqlExecution<'a>>,
    ) -> DdlFuture<'a, ScriptOutcome> {
        Box::pin(clickhouse::execute_script(
            &self.handle.client,
            script,
            execution,
        ))
    }

    fn cancel_query<'a>(&'a self, execution: SqlExecution<'a>) -> DdlFuture<'a, bool> {
        Box::pin(execution.cancel_running())
    }

    fn explain_sql<'a>(
        &'a self,
        database: Option<&'a str>,
        sql: &'a str,
        _analyze: bool,
        _read_only: bool,
    ) -> DdlFuture<'a, SqlExecuteResult> {
        Box::pin(clickhouse::explain_sql(&self.handle.client, database, sql))
    }

    fn session_info<'a>(
        &'a self,
        database: Option<&'a str>,
        read_only: bool,
    ) -> DdlFuture<'a, SessionInfo> {
        Box::pin(clickhouse::get_session_info(
            &self.handle.client,
            database,
            read_only,
        ))
    }

    fn insert_row<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        values: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        Box::pin(clickhouse::insert_row(
            &self.handle.client,
            database,
            table,
            values,
        ))
    }

    fn update_row<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _primary_keys: HashMap<String, JsonValue>,
        _updates: HashMap<String, JsonValue>,
    ) -> DdlFuture<'a, u64> {
        unsupported(CLICKHOUSE_ROW_MUTATION_UNSUPPORTED)
    }

    fn batch_update_rows<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _rows: Vec<RowUpdate>,
    ) -> DdlFuture<'a, u64> {
        unsupported(CLICKHOUSE_ROW_MUTATION_UNSUPPORTED)
    }

    fn delete_rows<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _primary_keys: Vec<HashMap<String, JsonValue>>,
    ) -> DdlFuture<'a, u64> {
        unsupported(CLICKHOUSE_ROW_MUTATION_UNSUPPORTED)
    }

    fn export_sql<'a>(
        &'a self,
        options: SqlExportOptions<'a>,
        file: SqlExportFile,
    ) -> DdlFuture<'a, SqlExportSummary> {
        Box::pin(sql_export::clickhouse::export(
            &self.handle.client,
            options,
            file,
        ))
    }

    fn validate_sql_import(&self, transactional: bool) -> Result<(), String> {
        sql_import::clickhouse::reject_transactional(transactional)
    }

    fn import_sql<'a>(&'a self, request: SqlImportRequest) -> DdlFuture<'a, TxRunOutcome> {
        Box::pin(sql_import::clickhouse::import(&self.handle.client, request))
    }
}
