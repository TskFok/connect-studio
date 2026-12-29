use super::{unsupported, DatabaseAdapter, DatabaseCharset, DdlFuture};
use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::connection::DatabasePoolHandle;
use crate::db_ws::db::schema_compare::{NameKeys, SchemaNames, TableSnapshot};
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sql_utils::{validate_column_type, validate_sql_input};
use crate::db_ws::db::sqlserver::SqlServerPool;
use crate::db_ws::db::table_query::TableQueryGuard;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::db::{
    schema_compare, schema_sync, sql_export, sql_import, sqlserver, sqlserver_ddl,
    sqlserver_objects,
};
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnRequest, ColumnInfo, CreateIndexRequest,
    CreateTableRequest, CreateTriggerRequest, DatabaseInfo, DatabaseTableList, DatabaseType,
    EventInfo, ForeignKeyInfo, IndexInfo, QueryResult, RoutineInfo, SessionInfo,
    SqlCompletionForeignKeyResult, SqlCompletionMetadata, SqlExecuteResult, TablePageResult,
    TriggerInfo,
};
use futures_util::future::BoxFuture;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

const SQLSERVER_CHARSET_UNSUPPORTED: &str = "SQL Server 暂不支持修改数据库字符集/排序规则";
const SQLSERVER_DROP_ROUTINE_UNSUPPORTED: &str =
    "SQL Server 存储过程/函数当前仅支持列表和定义查看，请使用 SQL 编辑器执行删除";

pub struct SqlServerDatabaseAdapter {
    pool: SqlServerPool,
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

    fn name_keys<'a>(&'a self, names: &'a SchemaNames) -> DdlFuture<'a, NameKeys> {
        Box::pin(schema_compare::sqlserver::load_name_keys(&self.pool, names))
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
            validate_column_type(self.database_type(), &request.column_type)?;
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
            validate_column_type(self.database_type(), &request.column_type)?;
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
        validate_column_type(self.database_type(), &request.column_type)?;
        sqlserver_ddl::build_add_column_sqls(database, table, request)
    }

    fn alter_column_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        request: &'a AlterColumnRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            validate_column_type(self.database_type(), &request.column_type)?;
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
                .rebuild_index_sqls(database, table, original_name, request)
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

    fn rebuild_index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(sqlserver_objects::rebuild_index_sqls(
            &self.pool,
            database,
            table,
            original_name,
            request,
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
