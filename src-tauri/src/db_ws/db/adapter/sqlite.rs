use super::{unsupported, DatabaseAdapter, DatabaseCharset, DdlFuture, EVENT_UNSUPPORTED};
use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::connection::DatabasePoolHandle;
use crate::db_ws::db::schema_compare::{NameKeys, SchemaNames, TableSnapshot};
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::sql_utils::validate_sql_input;
use crate::db_ws::db::table_query::TableQueryGuard;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::db::{schema_compare, schema_sync, sql_export, sql_import, sqlite};
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnRequest, ColumnInfo, CreateIndexRequest,
    CreateTableRequest, CreateTriggerRequest, DatabaseInfo, DatabaseTableList, DatabaseType,
    EventInfo, ForeignKeyInfo, IndexInfo, QueryResult, RoutineInfo, SessionInfo,
    SqlCompletionForeignKeyResult, SqlCompletionMetadata, SqlExecuteResult, TablePageResult,
    TriggerInfo,
};
use deadpool_sqlite::Pool as SqlitePool;
use futures_util::future::{ready, BoxFuture};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

const SQLITE_FOREIGN_KEY_WRITE_UNSUPPORTED: &str =
    "SQLite 暂不支持通过当前入口新增或删除外键，请通过重建表结构完成该操作";
const SQLITE_ALTER_COLUMN_UNSUPPORTED: &str =
    "SQLite 暂不支持修改列定义，请通过新建表迁移数据完成该操作";

pub struct SqliteDatabaseAdapter {
    pool: SqlitePool,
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

    fn name_keys<'a>(&'a self, _names: &'a SchemaNames) -> DdlFuture<'a, NameKeys> {
        Box::pin(ready(Ok(schema_compare::sqlite::NAME_KEYS)))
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
                .rebuild_index_sqls(database, table, original_name, request)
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

    fn rebuild_index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(sqlite::rebuild_index_sqls(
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
