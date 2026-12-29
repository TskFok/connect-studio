use super::{
    database_info_without_charset, unsupported, validate_column, DatabaseAdapter, DatabaseCharset,
    DdlFuture, EVENT_UNSUPPORTED,
};
use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::postgres::PostgresPoolHandle;
use crate::db_ws::db::schema_compare::{NameKeys, SchemaNames, TableSnapshot};
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::table_query::TableQueryGuard;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::db::{
    postgres, postgres_ddl, postgres_objects, schema_compare, schema_sync, sql_export, sql_import,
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

const POSTGRES_CHARSET_UNSUPPORTED: &str =
    "PostgreSQL schema 不支持修改字符集/排序规则，请通过数据库（cluster）级别配置";
const POSTGRES_ENGINE_UNSUPPORTED: &str = "PostgreSQL 不支持修改存储引擎";
const POSTGRES_COLUMN_PLACEMENT_UNSUPPORTED: &str =
    "PostgreSQL 不支持调整列顺序，请通过新增列后逐列迁移数据来实现";

fn validate_postgres_alter_column(request: &AlterColumnRequest) -> Result<(), String> {
    validate_column(DatabaseType::Postgres, &request.column_type, &request.extra)?;
    // PostgreSQL 不支持像 MySQL 那样的 FIRST/AFTER 列重排。
    if request.column_placement.is_some() {
        return Err(POSTGRES_COLUMN_PLACEMENT_UNSUPPORTED.to_string());
    }
    Ok(())
}

pub struct PostgresDatabaseAdapter {
    handle: PostgresPoolHandle,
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

    fn name_keys<'a>(&'a self, _names: &'a SchemaNames) -> DdlFuture<'a, NameKeys> {
        Box::pin(ready(Ok(schema_compare::postgres::NAME_KEYS)))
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
            validate_column(self.database_type(), &request.column_type, &request.extra)?;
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
        validate_column(self.database_type(), &request.column_type, &request.extra)?;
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
                .rebuild_index_sqls(database, table, original_name, request)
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

    fn rebuild_index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(postgres_objects::rebuild_index_sqls(
            &self.handle.pool,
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
