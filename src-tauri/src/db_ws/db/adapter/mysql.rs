use super::{validate_column, DatabaseAdapter, DatabaseCharset, DdlFuture};
use crate::db_ws::db::batch_update::RowUpdate;
use crate::db_ws::db::schema_compare::{NameKeys, SchemaNames, TableSnapshot};
use crate::db_ws::db::schema_sync::{SyncDialect, TableSyncMetadata};
use crate::db_ws::db::sql_execution::{ScriptOutcome, SqlExecution, SqlScript};
use crate::db_ws::db::sql_export::{SqlExportFile, SqlExportOptions, SqlExportSummary};
use crate::db_ws::db::sql_import::{SqlImportRequest, TxRunOutcome};
use crate::db_ws::db::table_query::TableQueryGuard;
use crate::db_ws::db::table_request::{FullRowsRequest, TableDataRequest};
use crate::db_ws::db::{
    mysql_ddl, mysql_metadata, mysql_objects, mysql_routines, mysql_rows, mysql_sql,
    mysql_table_data, mysql_triggers, schema_compare, schema_sync, sql_export, sql_import,
};
use crate::db_ws::models::types::{
    AddColumnRequest, AddForeignKeyRequest, AlterColumnRequest, ColumnInfo, CreateIndexRequest,
    CreateTableRequest, CreateTriggerRequest, DatabaseInfo, DatabaseTableList, DatabaseType,
    EventInfo, ForeignKeyInfo, IndexInfo, QueryResult, RoutineInfo, SessionInfo,
    SqlCompletionForeignKeyResult, SqlCompletionMetadata, SqlExecuteResult, TablePageResult,
    TriggerInfo,
};
use futures_util::future::{ready, BoxFuture};
use mysql_async::Pool;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashMap};

pub struct MySqlDatabaseAdapter {
    pool: Pool,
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

    fn name_keys<'a>(&'a self, names: &'a SchemaNames) -> DdlFuture<'a, NameKeys> {
        Box::pin(schema_compare::mysql::load_name_keys(&self.pool, names))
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
            validate_column(self.database_type(), &request.column_type, &request.extra)?;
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
            validate_column(self.database_type(), &request.column_type, &request.extra)?;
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
        validate_column(self.database_type(), &request.column_type, &request.extra)?;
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
            validate_column(self.database_type(), &request.column_type, &request.extra)?;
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
            let sql = mysql_objects::rebuild_index_sql(
                &self.pool,
                database,
                table,
                original_name,
                request,
            )
            .await?;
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

    fn rebuild_index_sqls<'a>(
        &'a self,
        database: &'a str,
        table: &'a str,
        original_name: &'a str,
        request: &'a CreateIndexRequest,
    ) -> DdlFuture<'a, Vec<String>> {
        Box::pin(async move {
            // MySQL 的 DDL 会隐式提交，因此重建只有一条语句。
            let sql = mysql_objects::rebuild_index_sql(
                &self.pool,
                database,
                table,
                original_name,
                request,
            )
            .await?;
            Ok(vec![sql])
        })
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
