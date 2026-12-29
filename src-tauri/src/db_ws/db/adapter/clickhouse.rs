use super::{
    database_info_without_charset, unsupported, DatabaseAdapter, DatabaseCharset, DdlFuture,
    EVENT_UNSUPPORTED,
};
use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::clickhouse::ClickHousePoolHandle;
use crate::db_ws::db::connection::DatabasePoolHandle;
use crate::db_ws::db::schema_compare::{NameKeys, SchemaNames, TableSnapshot};
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sql_utils::validate_column_type;
use crate::db_ws::db::table_query::TableQueryGuard;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::db::{
    clickhouse, clickhouse_ddl, schema_compare, schema_sync, sql_export, sql_import,
};
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnRequest, ColumnInfo, CreateIndexRequest,
    CreateTableRequest, CreateTriggerRequest, DatabaseInfo, DatabaseTableList, DatabaseType,
    EventInfo, ForeignKeyInfo, IndexInfo, QueryResult, RoutineInfo, SessionInfo,
    SqlCompletionForeignKeyResult, SqlCompletionMetadata, SqlExecuteResult, TablePageResult,
    TriggerInfo,
};
use futures_util::future::{ready, BoxFuture};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};

const CLICKHOUSE_ROW_MUTATION_UNSUPPORTED: &str = "ClickHouse 暂不支持表格行级更新/删除，请使用 SQL 编辑器执行明确的 ALTER TABLE ... UPDATE/DELETE mutation";
const CLICKHOUSE_CHARSET_UNSUPPORTED: &str = "ClickHouse 不支持修改数据库字符集/排序规则";
const CLICKHOUSE_ENGINE_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板修改表引擎，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_ADD_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板新增列，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_ALTER_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板修改列定义或列顺序，请使用 SQL 编辑器执行明确的 ALTER TABLE";
const CLICKHOUSE_DROP_COLUMN_UNSUPPORTED: &str =
    "ClickHouse 暂不支持通过表结构面板删除列，请使用 SQL 编辑器执行明确的 ALTER TABLE";

pub struct ClickHouseDatabaseAdapter {
    handle: ClickHousePoolHandle,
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

    fn name_keys<'a>(&'a self, _names: &'a SchemaNames) -> DdlFuture<'a, NameKeys> {
        Box::pin(ready(Ok(schema_compare::clickhouse::NAME_KEYS)))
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
        validate_column_type(self.database_type(), &request.column_type)?;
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

    fn rebuild_index_sqls<'a>(
        &'a self,
        _database: &'a str,
        _table: &'a str,
        _original_name: &'a str,
        _request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        unsupported(DatabasePoolHandle::clickhouse_write_unsupported_error())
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
